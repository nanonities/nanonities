//! Conversations (The composer, points 18 and 19): the chats whose lines
//! were typed one after the other, whatever their place in the tree. A chat
//! knows the one its line was typed in (`from`); chats linked this way are
//! one conversation, named by its first chat's id, also when the chat left
//! still waits for an answer.
//!
//! A new chat starts with what the user wrote in the ones before it, and
//! with the paths of their conversations, written as Markdown when it is
//! created. No model is called.

use crate::nitty::Nitty;
use crate::store::{Store, replace};
use crate::text::cut;
use crate::thread::{self, Entry};
use crate::timeline::{Turn, turns};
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
const SEEDS: [&str; 3] = [
    "New subject, from nitty ",
    "Continues nitty ",
    "The user said yes to building what nitty ",
];

/// The chat this one came from. A chat made before `from` was stored says it
/// in its seed. Always an older one, so there are no circles.
pub fn from(n: &Nitty) -> Option<u32> {
    let told = || {
        let line = n.seed.lines().next()?;
        SEEDS.iter().find_map(|s| {
            line.strip_prefix(s)?
                .split(' ')
                .next()?
                .trim_end_matches(',')
                .parse()
                .ok()
        })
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
}

impl Flows {
    pub fn new<'a>(all: impl IntoIterator<Item = &'a Nitty>) -> Flows {
        let mut all: Vec<&Nitty> = all.into_iter().collect();
        all.sort_by_key(|n| n.id);
        let mut out = Flows::default();
        let mut wrote: BTreeMap<u32, u64> = BTreeMap::new();
        for n in all {
            let first = from(n).and_then(|f| out.first.get(&f).copied()).unwrap_or(n.id);
            out.first.insert(n.id, first);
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
    turns(
        n,
        thread::read(&store.root, n)
            .map(|(t, _)| thread::timed(n, &t))
            .unwrap_or_default(),
    )
}

/// A chat's prompts and replies as Markdown, without tool calls.
fn markdown(store: &Store, n: &Nitty, before: Option<&Nitty>) -> String {
    let mut out = format!("# Chat {}: {}\n", n.id, n.meta.title);
    if let Some(b) = before {
        out.push_str(&format!(
            "\nIt goes on from chat {}: {}\n",
            b.id,
            b.file(CONVERSATION).display()
        ));
    }
    let mut said = false;
    for t in turns_of(store, n) {
        out.push_str(&format!("\n## The user, {}\n\n{}\n", t.at, t.prompt.trim()));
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
    use crate::create;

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
            (
                "Continues nitty 1 \"x\", whose context went over budget. Its handoff:\n\nh",
                Some(1),
            ),
            (
                "The user said yes to building what nitty 4 \"x\" settled. Its return:\n\nr",
                Some(4),
            ),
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
        let two = create::create_from(
            &store,
            Some(2),
            "two",
            "New subject, from nitty 1 \"one\".\nParent: /p\n\ntwo",
            Some(1),
        )
        .unwrap();
        let three = create::create_from(&store, None, "three", "three", Some(two.id)).unwrap();
        let f = Flows::new(&store.all().unwrap());
        assert_eq!([1, 2, 3, 4].map(|id| f.of(id)), [1, 2, 1, 1]);
        assert_eq!((f.latest(1), f.latest(2)), (three.id, 2));
        // Written in again, an older one takes the next line.
        std::thread::sleep(std::time::Duration::from_millis(2));
        store.wrote(&store.get(1).unwrap()).unwrap();
        assert_eq!(Flows::new(&store.all().unwrap()).latest(three.id), 1);
        // Stored, and read back.
        assert_eq!(store.get(4).unwrap().meta.from, Some(3));
        assert!(
            !std::fs::read_to_string(store.get(1).unwrap().file(crate::nitty::NITTY))
                .unwrap()
                .contains("from")
        );
    }

    #[test]
    fn a_chat_an_older_n8s_marked_apart_is_in_the_same_conversation() {
        let (_d, store) = store();
        store.create(None, "one", "").unwrap();
        let mut two = create::create_from(&store, None, "two", "two", Some(1)).unwrap();
        two.meta.apart = true;
        store.save(&two).unwrap();
        assert!(store.get(2).unwrap().meta.apart, "the file can still be read");
        create::create_from(&store, None, "three", "three", Some(2)).unwrap();
        let f = Flows::new(&store.all().unwrap());
        assert_eq!([1, 2, 3].map(|id| f.of(id)), [1, 1, 1]);
        assert_eq!(
            f.latest(1),
            3,
            "the next line goes to the newest chat, not to the old question"
        );
        assert!(summary(&store, &two).contains("single conversation"));
    }

    #[test]
    fn a_long_chain_is_cut_and_the_files_lead_on() {
        let (_d, store) = store();
        store.create(None, "first", "word ".repeat(400).trim()).unwrap();
        for i in 2..=40 {
            create::create_from(&store, None, &format!("chat {i}"), &"word ".repeat(400), Some(i - 1)).unwrap();
        }
        let n = store.get(40).unwrap();
        let s = summary(&store, &n);
        assert!(s.len() < SUMMARY_MAX + 1000 && !s.contains("\n\n"), "{}", s.len());
        assert!(
            s.contains("- 39 \"chat 39\": ")
                && s.contains(" earlier: each file names the one before it\n")
                && !s.contains("- 1 \""),
            "{s}"
        );
        let text = std::fs::read_to_string(store.get(2).unwrap().file(CONVERSATION)).unwrap();
        assert!(
            text.contains("It goes on from chat 1: ") && text.contains("nitties/1/conversation.md\n"),
            "{text}"
        );
    }
}
