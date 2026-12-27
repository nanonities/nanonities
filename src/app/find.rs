//! What `n8s find` looks through, and in which order: the chats shown above
//! this one, those its line was typed in, its topic, then the rest.

use crate::app::conversation::said;
use crate::domain::find::{Found, Source, find, passages};
use crate::domain::nitty::{Nitty, NittyId};
use crate::store::Store;
use crate::store::embedding::{self, Alike};
use crate::store::flow::before;
use crate::store::topics::Topics;
use anyhow::Result;

/// The chats to look in from `me`, which is left out: its session has it.
fn order<'a>(all: &'a [Nitty], topics: &Topics, me: Option<NittyId>) -> Vec<&'a Nitty> {
    let me = me.and_then(|id| all.iter().find(|n| n.id == id));
    let get = |id: &NittyId| all.iter().find(|n| n.id == *id);
    let topic = |n: &Nitty| {
        topics
            .of(n.ancestors.first().copied().unwrap_or(n.id))
            .map(|t| t.id.clone())
    };
    let mine = me.and_then(topic);
    let mut newest: Vec<&Nitty> = all.iter().collect();
    newest.sort_by_key(|n| std::cmp::Reverse((n.last_write(), n.id)));
    let (same, rest): (Vec<&Nitty>, Vec<&Nitty>) = newest.into_iter().partition(|n| mine.is_some() && topic(n) == mine);
    let above = me.into_iter().flat_map(|n| n.ancestors.iter().rev().filter_map(get));
    let typed = me.map(|n| before(all, n)).unwrap_or_default();
    let mut out: Vec<&Nitty> = Vec::new();
    for n in above.chain(typed).chain(same).chain(rest) {
        if me.is_none_or(|m| m.id != n.id) && !out.iter().any(|o| o.id == n.id) {
            out.push(n);
        }
    }
    out
}

/// What was said in a chat, by the user and by the harness, and its return.
fn source(store: &Store, n: &Nitty) -> Source {
    let mut texts = said(store, n);
    texts.extend(n.read_return().ok().flatten());
    Source {
        id: n.id,
        title: n.title.clone(),
        passages: texts.iter().flat_map(|t| passages(t)).collect(),
    }
}

/// The passages for `query`, from the chat `me` if it is called in one.
pub fn run(store: &Store, me: Option<NittyId>, query: &str) -> Result<Vec<Found>> {
    let all = store.all()?;
    let topics = Topics::load(store)?;
    let sources: Vec<Source> = order(&all, &topics, me).into_iter().map(|n| source(store, n)).collect();
    // Without the model the words are enough. No passage is waited for: those
    // not known yet are for the next search.
    let scores = |texts: &[String]| match embedding::scores(query, texts, 0, embedding::FOR_A_LINE) {
        Alike::Scores(s) => Some(s),
        Alike::Later | Alike::Never => None,
    };
    Ok(find(&sources, query, scores))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::create::create_from;
    use crate::store::topics::{Id, Topic};

    #[test]
    fn above_then_where_it_was_typed_then_the_topic_then_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let new = |parent: Option<u32>, from: Option<u32>| {
            let seed = format!("teal {}", store.all().unwrap().len());
            create_from(&store, parent.map(NittyId), "t", &seed, from.map(NittyId))
                .unwrap()
                .id
        };
        new(None, None); // 1: the top chat
        new(Some(1), None); // 2: shown above
        new(None, None); // 3: elsewhere, and typed in
        new(None, None); // 4: another in the topic
        new(None, None); // 5: elsewhere
        new(Some(1), None); // 6: a sibling, so of the topic
        let me = new(Some(2), Some(3)); // 7
        let mut topics = Topics::default();
        topics.list.push(Topic {
            id: Id::Local(1),
            title: None,
            nitties: vec![NittyId(1), NittyId(4)],
        });
        topics.save(&store).unwrap();
        for id in [4, 6, 3, 5] {
            std::thread::sleep(std::time::Duration::from_millis(2));
            store.wrote(&store.get(NittyId(id)).unwrap()).unwrap();
        }
        let all = store.all().unwrap();
        let ids = |me| order(&all, &topics, me).iter().map(|n| n.id.0).collect::<Vec<_>>();
        assert_eq!(ids(Some(me)), [2, 1, 3, 6, 4, 5]);
        assert_eq!(ids(None)[..4], [5, 3, 6, 4], "outside a chat: the newest first");
        let found = run(&store, Some(me), "teal").unwrap();
        assert_eq!(found.iter().map(|f| f.id.0).collect::<Vec<_>>(), [2, 1, 3, 6, 4]);
    }
}
