//! Conversations (The composer, points 18 and 19): the chats whose lines
//! were typed one after the other, whatever their place in the tree. A chat
//! knows the one its line was typed in (`from`); chats linked this way are
//! one conversation, named by its first chat's id, also when the chat left
//! still waits for an answer.

use crate::domain::nitty::Nitty;
use crate::domain::nitty::NittyId;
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

/// Which conversation each chat is in, and which chat of it takes the user's
/// next line.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Flows {
    first: BTreeMap<NittyId, NittyId>,
    /// By conversation: the chat the user wrote in last.
    latest: BTreeMap<NittyId, NittyId>,
}

impl Flows {
    pub fn new<'a>(all: impl IntoIterator<Item = &'a Nitty>) -> Flows {
        let mut all: Vec<&Nitty> = all.into_iter().collect();
        all.sort_by_key(|n| n.id);
        let mut out = Flows::default();
        let mut wrote: BTreeMap<NittyId, u64> = BTreeMap::new();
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
    pub fn of(&self, id: NittyId) -> NittyId {
        self.first.get(&id).copied().unwrap_or(id)
    }

    pub fn latest(&self, id: NittyId) -> NittyId {
        self.latest.get(&self.of(id)).copied().unwrap_or(id)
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
        let f = Flows::new(&store.all().unwrap());
        assert_eq!(
            (1..=7).map(|id| f.of(NittyId(id)).0).collect::<Vec<_>>(),
            [1, 1, 1, 1, 1, 6, 7]
        );
        assert_eq!((f.latest(NittyId(1)), f.latest(NittyId(6))), (NittyId(5), NittyId(6)));
    }

    #[test]
    fn the_place_in_the_tree_does_not_matter() {
        let (_d, store) = store();
        store.create(None, "one", "").unwrap();
        store.create(None, "elsewhere", "").unwrap();
        let two = create::create_from(
            &store,
            Some(NittyId(2)),
            "two",
            "New subject, from nitty 1 \"one\".\nParent: /p\n\ntwo",
            Some(NittyId(1)),
        )
        .unwrap();
        let three = create::create_from(&store, None, "three", "three", Some(two.id)).unwrap();
        let f = Flows::new(&store.all().unwrap());
        assert_eq!([1, 2, 3, 4].map(|id| f.of(NittyId(id)).0), [1, 2, 1, 1]);
        assert_eq!((f.latest(NittyId(1)), f.latest(NittyId(2))), (three.id, NittyId(2)));
        // Written in again, an older one takes the next line.
        std::thread::sleep(std::time::Duration::from_millis(2));
        store.wrote(&store.get(NittyId(1)).unwrap()).unwrap();
        assert_eq!(Flows::new(&store.all().unwrap()).latest(three.id), NittyId(1));
        // Stored, and read back.
        assert_eq!(store.get(NittyId(4)).unwrap().from, Some(NittyId(3)));
        assert!(
            !std::fs::read_to_string(store.get(NittyId(1)).unwrap().file(crate::domain::nitty::NITTY))
                .unwrap()
                .contains("from")
        );
    }
}
