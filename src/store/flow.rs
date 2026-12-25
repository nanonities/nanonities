//! Conversations ("The tree", c): the path from a top chat down to one end
//! of the tree, named by the end's id. Siblings share the chats above them,
//! which are shown in each of their conversations; for all else (its state,
//! where the next line goes) a chat is in exactly one, [`Flows::of`].
//!
//! A chat also knows the one its line was typed in (`from`), which can be
//! anywhere in the tree and only says what the new chat goes on from.

use crate::domain::nitty::{Nitty, NittyId, State};
use std::collections::BTreeMap;

/// How the seed of a chat that came out of another one starts; the id
/// follows.
const SEEDS: [&str; 3] = [
    "New subject, from nitty ",
    "Continues nitty ",
    "The user said yes to building what nitty ",
];

/// The chat this one came from. A chat made before `from` was stored says it
/// in its seed. Always an older one, so there are no circles.
pub fn from(n: &Nitty) -> Option<NittyId> {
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
    n.from.or_else(told).filter(|f| *f < n.id)
}

/// The conversations, and which one each chat counts for.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Flows {
    /// By end: the chats from the top one down to it.
    paths: BTreeMap<NittyId, Vec<NittyId>>,
    /// By chat: itself if it is an end, else the end below it that the user
    /// wrote in last.
    of: BTreeMap<NittyId, NittyId>,
}

impl Flows {
    /// An end is a chat nothing was started under, or one the user wrote in
    /// after that: it goes on by itself. A proposal has no session yet, so
    /// it continues nothing.
    pub fn new<'a>(all: impl IntoIterator<Item = &'a Nitty>) -> Flows {
        let all: BTreeMap<NittyId, &Nitty> = all.into_iter().map(|n| (n.id, n)).collect();
        // By chat: when the last one under it was made.
        let mut child: BTreeMap<NittyId, u64> = BTreeMap::new();
        for n in all.values().filter(|n| n.state() != State::Proposed) {
            if let Some(up) = n.parent() {
                let last = child.entry(up).or_default();
                *last = n.born().max(*last);
            }
        }
        let mut out = Flows::default();
        // By chat above an end: the last line in an end under it, and that end.
        let mut below: BTreeMap<NittyId, (u64, NittyId)> = BTreeMap::new();
        for n in all.values() {
            let wrote = n.last_write();
            if child.get(&n.id).is_some_and(|c| wrote <= *c) {
                continue;
            }
            let mut path: Vec<NittyId> = n.ancestors.iter().copied().filter(|a| all.contains_key(a)).collect();
            if n.state() != State::Proposed {
                for up in &path {
                    let last = below.entry(*up).or_insert((wrote, n.id));
                    *last = (wrote, n.id).max(*last);
                }
            }
            path.push(n.id);
            out.paths.insert(n.id, path);
        }
        for id in all.keys() {
            let end = if out.paths.contains_key(id) {
                *id
            } else {
                below.get(id).map_or(*id, |b| b.1)
            };
            out.of.insert(*id, end);
        }
        out
    }

    /// The conversation a chat counts for: its end, where the next line goes.
    pub fn of(&self, id: NittyId) -> NittyId {
        self.of.get(&id).copied().unwrap_or(id)
    }

    /// The chats shown in the conversation that ends with `end`, top first.
    pub fn path(&self, end: NittyId) -> Vec<NittyId> {
        self.paths.get(&end).cloned().unwrap_or_else(|| vec![end])
    }

    pub fn together(&self, a: NittyId, b: NittyId) -> bool {
        self.of(a) == self.of(b)
    }
}

/// The chats `n` came from, nearest first.
pub(crate) fn before<'a>(all: &'a [Nitty], n: &Nitty) -> Vec<&'a Nitty> {
    let mut out = Vec::new();
    let mut next = from(n);
    while let Some(c) = next.and_then(|id| all.iter().find(|c| c.id == id)) {
        out.push(c);
        next = from(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::create;
    use crate::domain::harness::Harness;
    use crate::domain::nitty::Session;
    use crate::store::Store;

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
            assert_eq!(
                from(&store.create(None, "t", seed).unwrap()),
                want.map(NittyId),
                "{seed}"
            );
        }
    }

    fn open(store: &Store, id: NittyId) {
        let session = format!("s{id}").parse().unwrap();
        store.start(id, Session::on(Harness::Claude, session)).unwrap();
    }

    /// A started chat, a moment after the one before.
    fn chat(store: &Store, parent: Option<NittyId>, title: &str) -> NittyId {
        std::thread::sleep(std::time::Duration::from_millis(2));
        let n = store.create(parent, title, title).unwrap();
        open(store, n.id);
        n.id
    }

    #[test]
    fn siblings_are_two_conversations_that_share_what_is_above_them() {
        let (_d, store) = store();
        let top = chat(&store, None, "top");
        let (a, b) = (chat(&store, Some(top), "a"), chat(&store, Some(top), "b"));
        let under = chat(&store, Some(a), "under a");
        let f = || Flows::new(&store.all().unwrap());
        assert_eq!([top, a, b, under].map(|id| f().of(id)), [under, under, b, under]);
        assert_eq!((f().path(under), f().path(b)), (vec![top, a, under], vec![top, b]));
        assert!(!f().together(a, b));
        // The next line typed at the top chat goes where the last one went.
        let again = |id| {
            std::thread::sleep(std::time::Duration::from_millis(2));
            store.wrote(&store.get(id).unwrap()).unwrap();
        };
        again(b);
        assert_eq!((f().of(top), f().of(a)), (b, under));
        // Written in again, a chat goes on by itself.
        again(top);
        assert_eq!([top, a, b].map(|id| f().of(id)), [top, under, b]);
        assert_eq!(f().path(top), [top]);
        // Until something new comes under it.
        let new = chat(&store, Some(top), "new");
        assert_eq!(f().of(top), new);
        // A proposal does not go on from its parent.
        store.create(Some(new), "later", "later").unwrap();
        assert_eq!((f().of(new), f().of(NittyId(new.0 + 1))), (new, NittyId(new.0 + 1)));
    }

    #[test]
    fn where_the_line_was_typed_does_not_matter() {
        let (_d, store) = store();
        chat(&store, None, "one");
        chat(&store, None, "elsewhere");
        let two = create::create_from(&store, Some(NittyId(2)), "two", "two", Some(NittyId(1))).unwrap();
        open(&store, two.id);
        let f = Flows::new(&store.all().unwrap());
        assert_eq!([1, 2, 3].map(|id| f.of(NittyId(id)).0), [1, 3, 3]);
        assert_eq!(
            from(&store.get(NittyId(3)).unwrap()),
            Some(NittyId(1)),
            "stored, and read back"
        );
        assert!(
            !std::fs::read_to_string(store.get(NittyId(1)).unwrap().file(crate::domain::nitty::NITTY))
                .unwrap()
                .contains("from")
        );
    }

    #[test]
    fn a_chat_of_before_the_time_was_kept_continues_its_parent() {
        let (_d, store) = store();
        chat(&store, None, "one");
        let two = chat(&store, Some(NittyId(1)), "two");
        std::fs::remove_file(store.get(two).unwrap().file(crate::domain::nitty::BORN)).unwrap();
        assert_eq!(Flows::new(&store.all().unwrap()).of(NittyId(1)), two);
    }
}
