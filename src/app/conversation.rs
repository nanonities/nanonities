//! What was said in a chat, for the ones that come out of it (`flow.rs`): a
//! new chat starts with what the user wrote in the ones before it, and with
//! the paths of their conversations, written as Markdown when it is created.
//! No model is called.

use crate::domain::entry::Entry;
use crate::domain::nitty::Nitty;
use crate::domain::text::truncate;
use crate::domain::turn::{Turn, turns};
use crate::harness::thread;
use crate::store::flow::before;
use crate::store::{Store, replace};
use anyhow::Result;

/// A chat's conversation, in its folder; written again each time a chat
/// comes out of it.
pub const CONVERSATION: &str = "conversation.md";

/// The summary in a first message, in bytes. The nearest chat is always in
/// it. A starting value, as the two below.
const SUMMARY_MAX: usize = 4000;

/// The last prompts of each chat that are in the summary, and the columns of
/// each.
const PROMPTS: usize = 8;

const PROMPT_WIDTH: usize = 200;

fn turns_of(store: &Store, n: &Nitty) -> Vec<Turn> {
    turns(
        n,
        thread::read(&store.root, n)
            .map(|(t, _)| thread::timed(n, &t))
            .unwrap_or_default(),
    )
}

/// A chat's prompts and replies as Markdown, without tool calls.
fn markdown(store: &Store, n: &Nitty, before: Option<&Nitty>) -> String {
    let mut out = format!("# Chat {}: {}\n", n.id, n.title);
    if let Some(b) = before {
        out.push_str(&format!(
            "\nIt goes on from chat {}: {}\n",
            b.id,
            b.file(CONVERSATION).display()
        ));
    }
    let mut said = false;
    for t in turns_of(store, n) {
        let at = t.at.map(|at| format!(", {at}")).unwrap_or_default();
        out.push_str(&format!("\n## The user{at}\n\n{}\n", t.prompt.trim()));
        let reply: Vec<&str> = t
            .entries
            .iter()
            .filter_map(|e| {
                if let Entry::Assistant(s) = e {
                    Some(s.trim())
                } else {
                    None
                }
            })
            .collect();
        if !reply.is_empty() {
            said = true;
            out.push_str(&format!("\n## The reply\n\n{}\n", reply.join("\n\n")));
        }
    }
    if !said {
        out.push_str("\nNo reply that n8s can read.\n");
        if let Ok(Some(ret)) = n.read_return() {
            out.push_str(&format!("\n## Its return\n\n{ret}\n"));
        }
    }
    out
}

/// Writes the conversation of every chat `n` came from, in their folders.
pub fn write(store: &Store, n: &Nitty) -> Result<()> {
    let all = store.all()?;
    let chain = before(&all, n);
    for (i, c) in chain.iter().enumerate() {
        replace(&c.file(CONVERSATION), &markdown(store, c, chain.get(i + 1).copied()))?;
    }
    Ok(())
}

/// What the first message says of the chats `n` came from: what the user
/// wrote there and where the rest is, nearest first. Empty for a chat from a
/// new prompt. No blank line: that is where the header ends.
pub fn summary(store: &Store, n: &Nitty) -> String {
    let all = store.all().unwrap_or_default();
    let chain = before(&all, n);
    if chain.is_empty() {
        return String::new();
    }
    let mut out = "This chat goes on from other sessions, nearest first; the user sees them and this one as a single conversation. What the user wrote there, shortened, and the whole conversation as a file:\n".to_string();
    for (i, c) in chain.iter().enumerate() {
        let file = c.file(CONVERSATION);
        let place = if file.exists() {
            format!(": {}", file.display())
        } else {
            String::new()
        };
        let mut entry = format!("- {} \"{}\"{place}\n", c.id, truncate(&c.title, PROMPT_WIDTH));
        let turns = turns_of(store, c);
        let left_out = turns.len().saturating_sub(PROMPTS);
        if left_out > 0 {
            entry.push_str(&format!("  ({left_out} earlier prompts are only in the file)\n"));
        }
        for t in &turns[left_out..] {
            entry.push_str(&format!("  > {}\n", truncate(&t.prompt, PROMPT_WIDTH)));
        }
        if i > 0 && out.len() + entry.len() > SUMMARY_MAX {
            out.push_str(&format!(
                "- {} earlier: each file names the one before it\n",
                chain.len() - i
            ));
            break;
        }
        out.push_str(&entry);
    }
    out.push_str("When the text below, or a later line of the user, refers to something you do not have (\"apply the colour I told you\"), read the nearest file, then the one before it, until you find it. Ask only when it is not there or still unclear. Otherwise leave the files unread.\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::create;
    use crate::domain::nitty::NITTY;
    use crate::domain::nitty::NittyId;
    use crate::store::flow::Flows;
    use std::fs;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        (dir, store)
    }

    #[test]
    fn a_chat_an_older_n8s_marked_apart_is_in_the_same_conversation() {
        let (_d, store) = store();
        store.create(None, "one", "").unwrap();
        let two = create::create_from(&store, None, "two", "two", Some(NittyId(1))).unwrap();
        let file = two.file(NITTY);
        let marked = fs::read_to_string(&file)
            .unwrap()
            .replace("from = 1", "from = 1\napart = true");
        assert!(marked.contains("apart"));
        fs::write(&file, marked).unwrap();
        create::create_from(&store, None, "three", "three", Some(NittyId(2))).unwrap();
        let f = Flows::new(&store.all().unwrap());
        assert_eq!([1, 2, 3].map(|id| f.of(NittyId(id)).0), [1, 1, 1]);
        assert_eq!(
            f.latest(NittyId(1)),
            NittyId(3),
            "the next line goes to the newest chat, not to the old question"
        );
        assert!(summary(&store, &two).contains("single conversation"));
    }

    #[test]
    fn a_long_chain_is_cut_and_the_files_lead_on() {
        let (_d, store) = store();
        store.create(None, "first", "word ".repeat(400).trim()).unwrap();
        for i in 2..=40 {
            create::create_from(
                &store,
                None,
                &format!("chat {i}"),
                &"word ".repeat(400),
                Some(NittyId(i - 1)),
            )
            .unwrap();
        }
        let n = store.get(NittyId(40)).unwrap();
        let s = summary(&store, &n);
        assert!(s.len() < SUMMARY_MAX + 1000 && !s.contains("\n\n"), "{}", s.len());
        assert!(
            s.contains("- 39 \"chat 39\": ")
                && s.contains(" earlier: each file names the one before it\n")
                && !s.contains("- 1 \""),
            "{s}"
        );
        let text = std::fs::read_to_string(store.get(NittyId(2)).unwrap().file(CONVERSATION)).unwrap();
        assert!(
            text.contains("It goes on from chat 1: ") && text.contains("nitties/1/conversation.md\n"),
            "{text}"
        );
    }
}
