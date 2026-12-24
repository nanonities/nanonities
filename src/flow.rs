//! Conversations (The composer, points 18 and 19): the chats whose lines
//! were typed one after the other, whatever their place in the tree. A chat
//! knows the one its line was typed in (`from`); chats linked this way are
//! one conversation, named by its first chat's id. A chat marked `apart`
//! starts another one: the chat it came from still waits for an answer.
//!
//! A new chat starts with what the user wrote in the ones before it, and
//! with the paths of their conversations, written as Markdown when it is
//! created. No model is called.

use crate::nitty::{Nitty, Store, replace};
use crate::thread::{self, Entry};
use crate::timeline::{Turn, cut, turns};
use anyhow::Result;
use std::collections::BTreeMap;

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

/// How the seed of a chat that came out of another one starts; the id
/// follows.
const SEEDS: [&str; 3] = ["New subject, from nitty ", "Continues nitty ", "The user said yes to building what nitty "];

/// The chat this one came from. A chat made before `from` was stored says it
/// in its seed. Always an older one, so there are no circles.
pub fn from(n: &Nitty) -> Option<u32> {
    let told = || {
        let line = n.seed.lines().next()?;
        SEEDS.iter().find_map(|s| line.strip_prefix(s)?.split(' ').next()?.trim_end_matches(',').parse().ok())
    };
    n.meta.from.or_else(told).filter(|f| *f < n.id)
}

/// Which conversation each chat is in, and which chat of it takes the user's
/// next line.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Flows {
    first: BTreeMap<u32, u32>,
    /// By conversation: the chat the user wrote in last.
    latest: BTreeMap<u32, u32>,
    /// By conversation: the one it came out of. Always an older one.
    under: BTreeMap<u32, u32>,
}

impl Flows {
    pub fn new<'a>(all: impl IntoIterator<Item = &'a Nitty>) -> Flows {
        let mut all: Vec<&Nitty> = all.into_iter().collect();
        all.sort_by_key(|n| n.id);
        let mut out = Flows::default();
        let mut wrote: BTreeMap<u32, u64> = BTreeMap::new();
        for n in all {
            let first = from(n).filter(|_| !n.meta.apart).and_then(|f| out.first.get(&f).copied()).unwrap_or(n.id);
            out.first.insert(n.id, first);
            if first == n.id
                && let Some(f) = from(n).and_then(|f| out.first.get(&f).copied())
            {
                out.under.insert(first, f);
            }
            let at = n.last_write();
            if wrote.get(&first).is_none_or(|w| at >= *w) {
                wrote.insert(first, at);
                out.latest.insert(first, n.id);
            }
        }
        out
    }

    /// The conversation of a chat: its first chat's id.
    pub fn of(&self, id: u32) -> u32 {
        self.first.get(&id).copied().unwrap_or(id)
    }

    /// The conversation that the one of `id` came out of.
    pub fn under(&self, id: u32) -> Option<u32> {
        self.under.get(&self.of(id)).copied()
    }

    pub fn latest(&self, id: u32) -> u32 {
        self.latest.get(&self.of(id)).copied().unwrap_or(id)
    }

    pub fn together(&self, a: u32, b: u32) -> bool {
        self.of(a) == self.of(b)
    }
}

/// The chats `n` came from, nearest first.
fn before<'a>(all: &'a [Nitty], n: &Nitty) -> Vec<&'a Nitty> {
    let mut out = Vec::new();
    let mut next = from(n);
    while let Some(c) = next.and_then(|id| all.iter().find(|c| c.id == id)) {
        out.push(c);
        next = from(c);
    }
    out
}

fn turns_of(store: &Store, n: &Nitty) -> Vec<Turn> {
    turns(n, thread::read(&store.root, n).map(|(t, _)| thread::timed(n, &t)).unwrap_or_default())
}

/// A chat's prompts and replies as Markdown, without tool calls.
fn markdown(store: &Store, n: &Nitty, before: Option<&Nitty>) -> String {
    let mut out = format!("# Chat {}: {}\n", n.id, n.meta.title);
    if let Some(b) = before {
        out.push_str(&format!("\nIt goes on from chat {}: {}\n", b.id, b.file(CONVERSATION).display()));
    }
    let mut said = false;
    for t in turns_of(store, n) {
        out.push_str(&format!("\n## The user, {}\n\n{}\n", t.at, t.prompt.trim()));
        let reply: Vec<&str> = t.entries.iter().filter_map(|e| if let Entry::Assistant(s) = e { Some(s.trim()) } else { None }).collect();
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
    let seen = if n.meta.apart { "this one starts a new conversation for the user, since the nearest still waits for an answer there" } else { "the user sees them and this one as a single conversation" };
    let mut out = format!("This chat goes on from other sessions, nearest first; {seen}. What the user wrote there, shortened, and the whole conversation as a file:\n");
    for (i, c) in chain.iter().enumerate() {
        let file = c.file(CONVERSATION);
        let place = if file.exists() { format!(": {}", file.display()) } else { String::new() };
        let mut entry = format!("- {} \"{}\"{place}\n", c.id, cut(&c.meta.title, PROMPT_WIDTH));
        let turns = turns_of(store, c);
        let left_out = turns.len().saturating_sub(PROMPTS);
        if left_out > 0 {
            entry.push_str(&format!("  ({left_out} earlier prompts are only in the file)\n"));
        }
        for t in &turns[left_out..] {
            entry.push_str(&format!("  > {}\n", cut(&t.prompt, PROMPT_WIDTH)));
        }
        if i > 0 && out.len() + entry.len() > SUMMARY_MAX {
            out.push_str(&format!("- {} earlier: each file names the one before it\n", chain.len() - i));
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

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        (dir, store)
    }

    #[test]
    fn older_chats_say_in_their_seed_where_they_came_from() {
        let (_d, store) = store();
        for (seed, want) in [
            ("a prompt", None),
            ("New subject, from nitty 1 \"x\".\nParent: /p\n\nline", Some(1)),
            ("Continues nitty 2 \"x\". Its return:\n\nr", Some(2)),
            ("Continues nitty 1 \"x\", whose context went over budget. Its handoff:\n\nh", Some(1)),
            ("The user said yes to building what nitty 4 \"x\" settled. Its return:\n\nr", Some(4)),
            ("New subject, from nitty 99 \"x\".", None),
            ("about it\nNew subject, from nitty 1 \"x\".", None),
        ] {
            assert_eq!(from(&store.create(None, "t", seed).unwrap()), want, "{seed}");
        }
        let f = Flows::new(&store.all().unwrap());
        assert_eq!((1..=7).map(|id| f.of(id)).collect::<Vec<_>>(), [1, 1, 1, 1, 1, 6, 7]);
        assert_eq!((f.latest(1), f.latest(6)), (5, 6));
    }

    #[test]
    fn the_place_in_the_tree_does_not_matter() {
        let (_d, store) = store();
        store.create(None, "one", "").unwrap();
        store.create(None, "elsewhere", "").unwrap();
        let two = store.create_from(Some(2), "two", "New subject, from nitty 1 \"one\".\nParent: /p\n\ntwo", Some(1)).unwrap();
        let three = store.create_from(None, "three", "three", Some(two.id)).unwrap();
        let f = Flows::new(&store.all().unwrap());
        assert_eq!([1, 2, 3, 4].map(|id| f.of(id)), [1, 2, 1, 1]);
        assert_eq!((f.latest(1), f.latest(2)), (three.id, 2));
        // Written in again, an older one takes the next line.
        std::thread::sleep(std::time::Duration::from_millis(2));
        store.wrote(&store.get(1).unwrap()).unwrap();
        assert_eq!(Flows::new(&store.all().unwrap()).latest(three.id), 1);
        // Stored, and read back.
        assert_eq!(store.get(4).unwrap().meta.from, Some(3));
        assert!(!std::fs::read_to_string(store.get(1).unwrap().file(crate::nitty::NITTY)).unwrap().contains("from"));
    }

    #[test]
    fn a_chat_apart_starts_a_conversation_and_keeps_its_link() {
        let (_d, store) = store();
        store.create(None, "one", "").unwrap();
        store.create_from(None, "two", "two", Some(1)).unwrap();
        let three = store.create_in(None, "three", "three", Some(2), true).unwrap();
        store.create_from(None, "four", "four", Some(3)).unwrap();
        let f = Flows::new(&store.all().unwrap());
        assert_eq!([1, 2, 3, 4].map(|id| f.of(id)), [1, 1, 3, 3]);
        assert_eq!((f.latest(1), f.latest(3)), (2, 4), "the old one is written in at its own end");
        assert_eq!([1, 2, 3, 4].map(|id| f.under(id)), [None, None, Some(1), Some(1)]);
        let s = summary(&store, &three);
        assert!(s.contains("- 2 \"two\": ") && s.contains("- 1 \"one\": ") && !s.contains("single conversation"), "{s}");
        // Stored, and only when set.
        assert!(store.get(3).unwrap().meta.apart);
        assert!(!std::fs::read_to_string(store.get(2).unwrap().file(crate::nitty::NITTY)).unwrap().contains("apart"));
    }

    #[test]
    fn a_long_chain_is_cut_and_the_files_lead_on() {
        let (_d, store) = store();
        store.create(None, "first", "word ".repeat(400).trim()).unwrap();
        for i in 2..=40 {
            store.create_from(None, &format!("chat {i}"), &"word ".repeat(400), Some(i - 1)).unwrap();
        }
        let n = store.get(40).unwrap();
        let s = summary(&store, &n);
        assert!(s.len() < SUMMARY_MAX + 1000 && !s.contains("\n\n"), "{}", s.len());
        assert!(s.contains("- 39 \"chat 39\": ") && s.contains(" earlier: each file names the one before it\n") && !s.contains("- 1 \""), "{s}");
        let text = std::fs::read_to_string(store.get(2).unwrap().file(CONVERSATION)).unwrap();
        assert!(text.contains("It goes on from chat 1: ") && text.contains("nitties/1/conversation.md\n"), "{text}");
    }
}
