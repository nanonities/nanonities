//! A new chat that comes out of another one, and the first message of a
//! chat's session.

use crate::domain::kind::Kind;
use crate::domain::nitty::NittyId;
use crate::domain::nitty::{Nitty, RETURN, State};
use crate::store::Store;
use anyhow::{Context, Result, bail};
use std::fs;

/// A new talk, for a chat that came out of chat `from`: it goes on with
/// that conversation, so what was said there is written down for it.
pub fn create_from(
    store: &Store,
    parent: Option<NittyId>,
    title: &str,
    seed: &str,
    from: Option<NittyId>,
) -> Result<Nitty> {
    create_kind(store, parent, title, seed, from, Kind::Talk)
}

/// The same, of a kind other than a talk.
pub fn create_kind(
    store: &Store,
    parent: Option<NittyId>,
    title: &str,
    seed: &str,
    from: Option<NittyId>,
    kind: Kind,
) -> Result<Nitty> {
    let n = store.create_kind(parent, title, seed, from, kind)?;
    if from.is_some() {
        // Without the files the chat still starts, with less to read.
        crate::app::conversation::write(store, &n).ok();
    }
    Ok(n)
}

/// Continue: a new nitty seeded with a closed nitty's return, as its
/// child.
pub fn continue_from(store: &Store, id: NittyId, title: Option<&str>) -> Result<Nitty> {
    let n = store.get(id)?;
    if n.state() != State::Closed {
        bail!("nitty {id} is not closed");
    }
    let ret = n
        .read_return()?
        .with_context(|| format!("nitty {id} closed without a return"))?;
    let title = title
        .map(str::to_string)
        .unwrap_or_else(|| format!("{} (continued)", n.title));
    create_from(store, Some(n.id), &title, &continued(&n, &ret), Some(n.id))
}

fn continued(n: &Nitty, ret: &str) -> String {
    format!("Continues nitty {} \"{}\". Its return:\n\n{ret}", n.id, n.title)
}

/// The same with a line of the user, which the new chat answers; it has the
/// kind of the one before.
pub(crate) fn continue_with(store: &Store, id: NittyId, line: &str) -> Result<Nitty> {
    let n = store.get(id)?;
    let ret = n.read_return()?.with_context(|| format!("nitty {id} has no return"))?;
    let seed = format!(
        "{}\n\n{}\n\n{}",
        continued(&n, ret.trim_end()),
        crate::domain::prompt::LINE,
        line.trim()
    );
    let title = format!("{} (continued)", n.title);
    create_kind(store, Some(n.id), &title, &seed, Some(n.id), n.kind.clone())
}

/// The first user message of a nitty's session: a fixed header, then the
/// seed. The header never starts with `@`, which pi reads as a file, and
/// ends at the first blank line ([`without_header`]).
pub fn first_message(store: &Store, n: &Nitty) -> String {
    let mut out = format!(
        "[nanonities] nitty {}: {}\nReturn file: {}\n",
        n.id,
        n.title,
        n.file(RETURN).display()
    );
    let kinds: Vec<_> = crate::domain::kind::files(&n.kind)
        .iter()
        .map(|f| store.root.join(f))
        .filter(|p| p.exists())
        .collect();
    if !kinds.is_empty() {
        out.push_str("Read first, the project's rules for this kind of nitty:\n");
        for k in kinds {
            out.push_str(&format!("- {}\n", k.display()));
        }
    }
    let mut whole = None;
    let mut sections = String::new();
    // The topic's file, and nothing of the chats above: the parent link gives
    // no context. Only a talk reads the topic's file whole.
    if let Some(rel) = crate::store::topics::agents_of(store, n) {
        let path = store.root.join(rel);
        let text = if n.kind.is_talk() {
            String::new()
        } else {
            fs::read_to_string(&path).unwrap_or_default()
        };
        let headings = crate::domain::kind::headings(&text);
        if !headings.is_empty() {
            sections = format!(
                "The topic's file, {}: read only the sections you need. They start at these lines:\n",
                path.display()
            );
            for (line, heading) in headings {
                sections.push_str(&format!("- {line}: {heading}\n"));
            }
        } else if path.exists() {
            whole = Some(path);
        }
    }
    if let Some(path) = whole {
        out.push_str(&format!("Read first, the topic's file:\n- {}\n", path.display()));
    }
    out.push_str(&sections);
    // Not in the seed, which placement and titles are made from.
    out.push_str(&crate::app::conversation::summary(store, n));
    out.push('\n');
    out.push_str(&n.seed);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::harness::Harness;
    use crate::domain::nitty::Session;
    use crate::domain::nitty::without_header;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        (dir, store)
    }

    #[test]
    fn continue_is_a_child_at_any_depth() {
        let (_d, store) = store();
        for (parent, title) in [(None, "a"), (Some(1), "b"), (Some(2), "c")] {
            let n = store.create(parent.map(NittyId), title, "").unwrap();
            store
                .start(n.id, Session::on(Harness::Pi, "S".parse().unwrap()))
                .unwrap();
            fs::write(n.file(RETURN), format!("return of {title}")).unwrap();
            store.close(n.id).unwrap();
        }
        let next = continue_from(&store, NittyId(1), None).unwrap();
        assert_eq!(
            (next.parent(), next.title.as_str()),
            (Some(NittyId(1)), "a (continued)")
        );
        assert!(next.seed.ends_with("return of a"));
        let next = continue_from(&store, NittyId(3), Some("c2")).unwrap();
        assert_eq!((next.parent(), next.level()), (Some(NittyId(3)), 4));
        let deeper = store.create(Some(next.id), "d", "").unwrap();
        let read = store.get(deeper.id).unwrap();
        assert_eq!(
            (read.level(), read.ancestors),
            (5, vec![NittyId(1), NittyId(2), NittyId(3), next.id])
        );
    }

    #[test]
    fn the_first_message_points_to_the_topics_file_and_to_no_parents() {
        let (_d, store) = store();
        store.create(None, "topic", "").unwrap();
        store.create(Some(NittyId(1)), "message", "").unwrap();
        let reply = store.create(Some(NittyId(2)), "reply", "Do the thing.").unwrap();
        for above in ["1", "1/2"] {
            fs::write(store.nitties_dir().join(above).join("AGENTS.md"), "summary").unwrap();
        }
        let m = first_message(&store, &reply);
        assert!(m.starts_with("[nanonities] nitty 3: reply\nReturn file: "));
        assert!(m.contains("nitties/1/2/3/return.md\n"));
        assert!(!m.contains("AGENTS.md"), "{m}");
        assert!(m.ends_with("\n\nDo the thing."));
        assert!(!m.contains("nanonities/topics/"), "no topic file yet");
        assert!(!m.contains("goes on from"), "a parent is not where it came from");
        assert_eq!(without_header(&m), "Do the thing.");
        assert_eq!(without_header("a line\n\nand more"), "a line\n\nand more");

        let mut ch = crate::store::topics::Topics::default();
        ch.list.push(crate::store::topics::Topic {
            id: crate::store::topics::Id::Local(7),
            title: None,
            nitties: vec![NittyId(1)],
        });
        ch.save(&store).unwrap();
        let file = store.root.join("nanonities/topics/7/AGENTS.md");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "topic decisions").unwrap();
        let m = first_message(&store, &reply);
        assert!(m.contains("topics/7/AGENTS.md\n"), "{m}");
        assert_eq!(m.matches("AGENTS.md").count(), 1, "{m}");
    }

    #[test]
    fn the_first_message_gives_each_kind_its_files() {
        let (_d, store) = store();
        let of = |kind: &str| {
            store
                .create_kind(None, kind, "Do it.", None, kind.parse().unwrap())
                .unwrap()
        };
        let (talk, task, docs) = (of("talk"), of("task"), of("docs"));
        for n in [&talk, &task, &docs] {
            assert_eq!(first_message(&store, n).lines().count(), 4, "nothing to read");
        }
        let mut t = crate::store::topics::Topics::default();
        t.list.push(crate::store::topics::Topic {
            id: crate::store::topics::Id::Local(7),
            title: None,
            nitties: vec![NittyId(1), NittyId(2), NittyId(3)],
        });
        t.save(&store).unwrap();
        let topic = store.root.join("nanonities/topics/7/AGENTS.md");
        fs::create_dir_all(topic.parent().unwrap()).unwrap();
        fs::write(&topic, "# All\n\ntext\n\n## Build\n").unwrap();
        let sections = format!(
            "The topic's file, {}: read only the sections you need. They start at these lines:\n- 1: # All\n- 5: ## Build\n",
            topic.display()
        );
        let kinds = store.root.join(crate::domain::kind::DIR);
        let whole = format!("Read first, the topic's file:\n- {}\n", topic.display());
        assert!(first_message(&store, &talk).contains(&whole));
        assert!(first_message(&store, &task).contains(&sections), "without kind files");
        fs::create_dir_all(&kinds).unwrap();
        for k in ["talk", "task", "docs"] {
            fs::write(kinds.join(format!("{k}.md")), k).unwrap();
        }
        let given = |n: &Nitty| {
            let m = first_message(&store, n);
            assert_eq!(without_header(&m), "Do it.");
            let of = |k: &&str| m.contains(&format!("- {}\n", kinds.join(format!("{k}.md")).display()));
            (
                ["talk", "task", "docs"].into_iter().filter(of).collect::<Vec<_>>(),
                m.contains(&whole),
                m.contains(&sections),
            )
        };
        assert_eq!(given(&talk), (vec!["talk"], true, false));
        assert_eq!(given(&task), (vec!["task"], false, true));
        assert_eq!(given(&docs), (vec!["task", "docs"], false, true));
        // Without sections there is nothing to choose from.
        fs::write(&topic, "one line").unwrap();
        assert_eq!(given(&task), (vec!["task"], true, false));
    }
}
