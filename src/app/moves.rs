//! `n8s move`: a chat placed wrongly goes under another one, or to the top,
//! with its replies (Subject shift point 14). No session is changed.
//!
//! Folders nest as the tree, so a move renames the chat's folder. But a
//! session was told absolute paths when it started: its return file, in its
//! first message and in `N8S_RETURN`, beside which the hooks write; seeds
//! point to their parent's files. So the old path stays as a link to the new
//! folder, and everything written there arrives. The links are kept: a closed
//! chat that is reopened still knows its first path. The store skips them.

use crate::domain::nitty::Nitty;
use crate::domain::nitty::NittyId;
use crate::store::topics::{Topic, Topics};
use crate::store::{Store, log};
use anyhow::{Context, Result, bail};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

/// Moves chat `id` and its replies under `parent`, or to the top without
/// one, in the topic it was in. Returns the chat at its new place.
pub fn move_to(store: &Store, id: NittyId, parent: Option<NittyId>) -> Result<Nitty> {
    let _lock = store.lock()?;
    let n = store.get(id)?;
    let base = match parent {
        None => store.nitties_dir(),
        Some(p) => {
            let p = store.get(p)?;
            if p.id == id || p.ancestors.contains(&id) {
                bail!("chat {id} cannot go under itself or its own reply");
            }
            p.dir
        }
    };
    let place = |p: Option<NittyId>| p.map_or("the top level".to_string(), |p| format!("under {p}"));
    if n.parent() == parent {
        bail!(
            "chat {id} is already {}",
            parent.map_or("a top-level chat".to_string(), |p| format!("under {p}"))
        );
    }
    relocate(&n.dir, &base.join(id.to_string()))?;
    let moved = store.get(id)?;
    log(
        &moved,
        &format!("moved: from {} to {}", place(n.parent()), place(parent)),
        None,
    )?;

    let mut topics = Topics::load(store)?;
    if regroup(&mut topics, id, n.ancestors.first().copied(), parent.is_none()) {
        topics.save(store)?;
    }
    Ok(moved)
}

/// Renames the folder and leaves a link in its place.
fn relocate(from: &Path, to: &Path) -> Result<()> {
    // Back to a place it was in before: its own old link is there.
    if to.is_symlink() {
        fs::remove_file(to).with_context(|| format!("removing the link {}", to.display()))?;
    }
    fs::rename(from, to).with_context(|| format!("moving {} to {}", from.display(), to.display()))?;
    // Absolute: a relative link would break when the folder holding it moves.
    let linked = to.canonicalize().and_then(|target| symlink(target, from));
    if let Err(e) = linked {
        fs::rename(to, from)?;
        return Err(e).with_context(|| format!("linking {}", from.display()));
    }
    Ok(())
}

/// Only top-level chats are listed in a topic: one that became a reply
/// leaves it, a reply that became one joins the topic of `old_top`, the
/// chat it was under. Whether anything changed.
fn regroup(topics: &mut Topics, id: NittyId, old_top: Option<NittyId>, is_top: bool) -> bool {
    let before = topics.clone();
    if is_top {
        let joins = |t: &&mut Topic| old_top.is_some_and(|top| t.nitties.contains(&top));
        if let Some(t) = topics.list.iter_mut().find(joins) {
            t.nitties.push(id);
        }
    } else {
        for t in &mut topics.list {
            t.nitties.retain(|m| *m != id);
        }
        topics.prune();
    }
    *topics != before
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::nitty::{AGENTS, LOG, RETURN};

    /// 1 > 2 > 3, and 4 at the top.
    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        for (parent, title) in [(None, "a"), (Some(1), "b"), (Some(2), "c"), (None, "d")] {
            store.create(parent.map(NittyId), title, "").unwrap();
        }
        (dir, store)
    }

    fn tree(store: &Store) -> Vec<(NittyId, Vec<NittyId>)> {
        store.all().unwrap().into_iter().map(|n| (n.id, n.ancestors)).collect()
    }

    #[test]
    fn replies_go_along_and_every_old_path_still_arrives() {
        let (_d, store) = store();
        let olds: Vec<Nitty> = store.all().unwrap();
        // Out, elsewhere, under its own old reply, and back.
        for (id, parent) in [
            (2, Some(4)),
            (3, None),
            (2, Some(3)),
            (4, Some(2)),
            (1, Some(4)),
            (2, None),
            (2, Some(3)),
        ] {
            move_to(&store, NittyId(id), parent.map(NittyId)).unwrap();
            assert_eq!(tree(&store).len(), 4, "links are not chats: {:?}", tree(&store));
            for old in &olds {
                fs::write(old.file(RETURN), format!("{id} {}", old.id)).unwrap();
                let now = store.get(old.id).unwrap().read_return().unwrap();
                assert_eq!(now, Some(format!("{id} {}", old.id)));
            }
        }
        assert_eq!(
            tree(&store),
            [
                (NittyId(1), vec![NittyId(3), NittyId(2), NittyId(4)]),
                (NittyId(2), vec![NittyId(3)]),
                (NittyId(3), vec![]),
                (NittyId(4), vec![NittyId(3), NittyId(2)])
            ]
        );
        let log = fs::read_to_string(store.get(NittyId(2)).unwrap().file(LOG)).unwrap();
        assert!(
            log.contains("moved: from under 1 to under 4") && log.contains("moved: from under 3 to the top level"),
            "{log}"
        );
        assert_eq!(store.create(Some(NittyId(2)), "new", "").unwrap().id, NittyId(5));
    }

    #[test]
    fn wrong_moves_are_refused() {
        let (_d, store) = store();
        let before = tree(&store);
        for (id, parent) in [
            (1, Some(1)),
            (1, Some(3)),
            (9, Some(1)),
            (1, Some(9)),
            (2, Some(1)),
            (4, None),
        ] {
            assert!(
                move_to(&store, NittyId(id), parent.map(NittyId)).is_err(),
                "{id} {parent:?}"
            );
        }
        assert_eq!(tree(&store), before);
    }

    #[test]
    fn the_topic_follows() {
        let (_d, store) = store();
        let topic = |id, nitties| Topic {
            id: crate::store::topics::Id::Local(id),
            title: None,
            nitties,
        };
        Topics {
            list: vec![topic(1, vec![NittyId(1)]), topic(2, vec![NittyId(4)])],
        }
        .save(&store)
        .unwrap();
        move_to(&store, NittyId(3), None).unwrap();
        assert_eq!(
            Topics::load(&store).unwrap().list,
            [topic(1, vec![NittyId(1), NittyId(3)]), topic(2, vec![NittyId(4)])]
        );
        move_to(&store, NittyId(4), Some(NittyId(3))).unwrap();
        assert_eq!(
            Topics::load(&store).unwrap().list,
            [topic(1, vec![NittyId(1), NittyId(3)])]
        );
    }

    #[test]
    fn a_moved_parents_summary_is_not_news_but_the_new_parents_is() {
        let (_d, store) = store();
        fs::write(store.get(NittyId(2)).unwrap().file(AGENTS), "known\n").unwrap();
        fs::write(store.get(NittyId(4)).unwrap().file(AGENTS), "other\n").unwrap();
        crate::store::notice::snapshot(&store, &store.get(NittyId(3)).unwrap()).unwrap();
        move_to(&store, NittyId(2), Some(NittyId(4))).unwrap();
        let note = crate::store::notice::take(&store, &store.get(NittyId(3)).unwrap())
            .unwrap()
            .unwrap();
        assert!(note.contains("+other") && !note.contains("known"), "{note}");
        assert_eq!(
            crate::store::notice::take(&store, &store.get(NittyId(3)).unwrap()).unwrap(),
            None
        );
    }

    #[test]
    fn an_own_edit_right_after_a_move_is_not_noted() {
        let (_d, store) = store();
        let summary = |id| store.get(id).unwrap().file("AGENTS.md");
        std::fs::write(summary(NittyId(2)), "one\ntwo\n").unwrap();
        crate::store::notice::snapshot(&store, &store.get(NittyId(3)).unwrap()).unwrap();
        move_to(&store, NittyId(2), None).unwrap();
        std::fs::write(summary(NittyId(2)), "1\ntwo\n").unwrap();
        let edit = crate::store::notice::Edit::Replace(vec![("one".into(), "1".into(), false)]);
        crate::store::notice::own_edit(&store, &store.get(NittyId(3)).unwrap(), &summary(NittyId(2)), &edit).unwrap();
        assert_eq!(
            crate::store::notice::take(&store, &store.get(NittyId(3)).unwrap()).unwrap(),
            None
        );
    }
}
