//! Regrouping: whether each chat still sits in its best place, asked again
//! whenever the answer could have changed. A move changes only the place in
//! the list, never what a chat knows.
//!
//! A chat is judged by what the user wrote in it. It moves only for a clear
//! win, and never when it was placed by hand, is a build, goes on with its
//! parent, or was put back by the user once. Only a new chat that was placed
//! without its scores (`late.rs`) goes where they say, by the rule for a line.

use crate::app::alike::{Chat, Chats, Scored};
use crate::app::late::Late;
use crate::app::moves;
use crate::domain::classify;
use crate::domain::config::{Settings, ShiftCfg};
use crate::domain::kind::Kind;
use crate::domain::nitty::{LOG, Nitty, NittyId};
use crate::domain::text::words;
use crate::store::embedding::{self, Alike};
use crate::store::topics::{Id, Score, Topics};
use crate::store::{Store, notice};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::hash::{Hash, Hasher};
use std::time::Duration;

const FILE: &str = "regroup.json";
const LOCK: &str = "regroup.lock";
/// The user has neither typed nor navigated for so long, in seconds, before
/// chats move. A starting value, not measured.
pub const QUIET: u64 = 60;
/// The most a question waits. Texts not made yet are made meanwhile.
const FOR_A_CHECK: Duration = Duration::from_secs(5);

/// The places, as they are kept.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct State {
    /// What the last check that moved nothing saw.
    checked: Option<u64>,
    /// These stay where they are: put back, or placed in a topic by hand.
    pinned: BTreeSet<NittyId>,
    /// The parents each chat was taken from. It never goes back to one by
    /// itself, so the moves come to an end.
    left: BTreeMap<NittyId, Vec<Option<NittyId>>>,
    /// The chats that the user took from under each one: it does not go under
    /// them instead.
    apart: BTreeMap<NittyId, BTreeSet<NittyId>>,
    /// The moves made together last, which the key undoes.
    last: Vec<Moved>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Moved {
    chat: NittyId,
    from: Option<NittyId>,
    to: Option<NittyId>,
    /// Where it was listed, when it was a top-level chat.
    #[serde(default)]
    topic: Option<Listed>,
}

/// A place in a topic. Its title is kept, since an empty topic goes away.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Listed {
    topic: Id,
    title: Option<String>,
    at: usize,
    /// Nothing else was in it: it went away.
    alone: bool,
}

/// What a check came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Came {
    /// These chats moved.
    Moved(Vec<NittyId>),
    /// Every chat is in its best place: asking again helps only when something
    /// changes.
    Settled,
    /// It was turned off, or could not be loaded: nothing is known. The next
    /// try may load it.
    NoModel,
    /// Not all scores are there yet, the user is back, or another window is
    /// at it: ask again.
    Later,
}

/// Where a chat would go, and how alike it is to that place.
#[derive(Debug, Clone, PartialEq)]
struct Better {
    chat: NittyId,
    from: Option<NittyId>,
    to: Option<NittyId>,
    score: f32,
}

fn load(store: &Store) -> State {
    let text = fs::read_to_string(store.dir().join(FILE)).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

fn save(store: &Store, state: &State) -> Result<()> {
    Ok(crate::store::replace(
        &store.dir().join(FILE),
        &serde_json::to_string(state)?,
    )?)
}

fn open_lock(store: &Store) -> Result<File> {
    Ok(OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(store.dir().join(LOCK))?)
}

/// The user put `chat` in its place: it stays there.
pub fn pin(store: &Store, chat: NittyId) -> Result<()> {
    let lock = open_lock(store)?;
    lock.lock()?;
    let mut state = load(store);
    state.pinned.insert(chat);
    save(store, &state)
}

/// Checks every chat and moves those with a clearly better place. `may` is
/// asked right before the moves: the chats that must stay now, or none when
/// the user is at work.
pub fn check(store: &Store, s: &Settings, may: &dyn Fn() -> Option<BTreeSet<NittyId>>) -> Result<Came> {
    let score = |line: &str, texts: &[String]| embedding::scores(line, texts, 0, FOR_A_CHECK);
    check_by(store, &crate::app::shift::bars(s), &score, may)
}

fn check_by(store: &Store, cfg: &ShiftCfg, score: Score, may: &dyn Fn() -> Option<BTreeSet<NittyId>>) -> Result<Came> {
    let lock = open_lock(store)?;
    if lock.try_lock().is_err() {
        return Ok(Came::Later);
    }
    let mut state = load(store);
    let all = store.all()?;
    let chats = Chats::read(store)?;
    let seen = print(&chats, cfg);
    if state.checked == Some(seen) {
        return Ok(Came::Settled);
    }
    let better = match better(&all, &chats, &state, cfg, score) {
        Ok(better) => better,
        Err(Unknown::Later) => return Ok(Came::Later),
        Err(Unknown::Never) => return Ok(Came::NoModel),
    };
    let better: Vec<Better> = better
        .into_iter()
        .filter(|b| !all.iter().any(|n| n.id == b.chat && by_hand(n)))
        .collect();
    if better.is_empty() {
        state.checked = Some(seen);
        save(store, &state)?;
        return Ok(Came::Settled);
    }
    let Some(stay) = may() else { return Ok(Came::Later) };
    let mut moved = Vec::new();
    for b in better.iter().filter(|b| !stay.contains(&b.chat)) {
        // Another move may have made this one a circle, or the user moved it.
        if let Ok(m) = go(store, b.chat, b.from, b.to) {
            state.left.entry(m.chat).or_default().push(m.from);
            moved.push(m);
            // Kept at once: what moved can always be undone.
            state.last.clone_from(&moved);
            save(store, &state)?;
        }
        // Tried: from here it is judged like any other.
        if let Ok(n) = store.get(b.chat) {
            Late::done(&n);
        }
    }
    if moved.is_empty() {
        // Only chats that must stay now are left: when they are free, the
        // project has changed, or n8s starts again.
        return Ok(Came::Settled);
    }
    Ok(Came::Moved(moved.iter().map(|m| m.chat).collect()))
}

/// Puts back what moved together last, and keeps it there.
pub fn undo(store: &Store) -> Result<Vec<NittyId>> {
    let lock = open_lock(store)?;
    lock.lock()?;
    let mut state = load(store);
    let last = std::mem::take(&mut state.last);
    for m in &last {
        state.pinned.insert(m.chat);
        if let Some(to) = m.to {
            state.apart.entry(to).or_default().insert(m.chat);
        }
    }
    // First, so that no check takes them away again.
    save(store, &state)?;
    let mut back = Vec::new();
    for m in last.iter().rev() {
        // One moved again since stays where it was put.
        if go(store, m.chat, m.to, m.from).is_err() {
            continue;
        }
        back.push(m.chat);
        if let Some(l) = &m.topic {
            let _lock = store.lock()?;
            let mut topics = Topics::load(store)?;
            topics.put_back(m.chat, &l.topic, l.title.clone(), l.at, l.alone);
            topics.save(store)?;
        }
    }
    back.reverse();
    Ok(back)
}

/// One move, if the chat is still under `from`.
fn go(store: &Store, chat: NittyId, from: Option<NittyId>, to: Option<NittyId>) -> Result<Moved> {
    let topics = Topics::load(store)?;
    let topic = topics.of(chat).map(|t| Listed {
        topic: t.id.clone(),
        title: t.title.clone().filter(|_| !t.id.is_shared()),
        alone: t.nitties.len() == 1,
        at: t.nitties.iter().position(|n| *n == chat).unwrap_or_default(),
    });
    moves::regroup_to(store, chat, from, to)?;
    // The new topic's file is not news to a session.
    for n in store
        .all()?
        .iter()
        .filter(|n| n.id == chat || n.ancestors.contains(&chat))
    {
        notice::moved(store, n)?;
    }
    Ok(Moved { chat, from, to, topic })
}

/// All that a check depends on.
fn print(chats: &Chats, cfg: &ShiftCfg) -> u64 {
    let mut h = DefaultHasher::new();
    embedding::MODEL.hash(&mut h);
    format!("{cfg:?}").hash(&mut h);
    for c in chats.iter() {
        (c.id, &c.before, c.level, &c.title, &c.prompts).hash(&mut h);
    }
    h.finish()
}

enum Unknown {
    Later,
    Never,
}

/// Whether `n` never moves by itself. A chat that n8s moved once is not one
/// that goes on with its parent.
fn fixed(n: &Nitty, state: &State) -> bool {
    let goes_on = n.parent().is_some() && !n.seed.starts_with("New subject, from nitty ");
    n.kind != Kind::Talk || state.pinned.contains(&n.id) || (goes_on && !state.left.contains_key(&n.id))
}

/// Whether the user moved it: `n8s move` and the sidebar write it in its log.
fn by_hand(n: &Nitty) -> bool {
    fs::read_to_string(n.file(LOG)).is_ok_and(|log| {
        log.lines()
            .any(|l| l.starts_with("## ") && l.split_once("Z ").is_some_and(|(_, e)| e.starts_with(moves::BY_HAND)))
    })
}

/// The chats with a clearly better place, in the order to move them.
fn better(all: &[Nitty], chats: &Chats, state: &State, cfg: &ShiftCfg, score: Score) -> Result<Vec<Better>, Unknown> {
    let texts: Vec<(NittyId, String)> = chats
        .iter()
        .flat_map(|c| crate::app::alike::texts(c).map(|t| (c.id, t.trim().to_string())))
        .filter(|(_, t)| !t.is_empty())
        .collect();
    let said: Vec<String> = texts.iter().map(|(_, t)| t.clone()).collect();
    let Some(first) = said.first() else {
        return Ok(Vec::new());
    };
    let ask_of = |line: &str, texts: &[String]| match score(line, texts) {
        Alike::Scores(s) => s.into_iter().collect::<Option<Vec<f32>>>().ok_or(Unknown::Later),
        Alike::Later => Err(Unknown::Later),
        Alike::Never => Err(Unknown::Never),
    };
    let ask = |line: &str| ask_of(line, &said);
    // Has all the texts made, before the first chat is judged.
    ask(first)?;
    let mut out = Vec::new();
    for c in chats.iter() {
        let Some(n) = all.iter().find(|n| n.id == c.id) else {
            continue;
        };
        if let Some(late) = Late::of(n) {
            // One that was placed since keeps that place.
            if n.parent() == late.parent && !state.pinned.contains(&n.id) && !by_hand(n) {
                let q = late.question(n.id, chats);
                let scores = ask_of(late.line(), &q.texts)?;
                let scored = q.answered(scores.into_iter().map(Some).collect());
                let to = scored.as_ref().map_or(late.parent, |s| late.place(s, cfg));
                if to != late.parent {
                    let of = |s: &Scored| s.others.iter().find(|o| Some(o.0) == to).map(|o| o.1);
                    out.push(Better {
                        chat: n.id,
                        from: n.parent(),
                        to,
                        score: scored.as_ref().and_then(of).unwrap_or_default(),
                    });
                    continue;
                }
            }
            Late::done(n);
        }
        if fixed(n, state) {
            continue;
        }
        // For each line, its best match in each chat.
        let mut best: Vec<BTreeMap<NittyId, f32>> = Vec::new();
        for line in lines(c, cfg.min_words()) {
            let mut of = BTreeMap::new();
            for ((id, text), s) in texts.iter().zip(ask(line)?) {
                if text != line.trim() {
                    let b = of.entry(*id).or_insert(s);
                    *b = s.max(*b);
                }
            }
            best.push(of);
        }
        if !best.is_empty() {
            out.extend(place(n, all, chats, &best, state, cfg));
        }
    }
    // Under an older chat first: of two that are each other's best place, the
    // newer one moves, and the other then cannot.
    out.sort_by(|a: &Better, b| {
        let newer = |m: &Better| m.to > Some(m.chat);
        newer(a).cmp(&newer(b)).then(b.score.total_cmp(&a.score))
    });
    Ok(out)
}

/// The lines a chat is judged by: its title when nothing was written in it.
fn lines(c: &Chat, min_words: usize) -> Vec<&String> {
    let title = std::iter::once(&c.title).filter(|_| c.prompts.is_empty());
    title.chain(&c.subjects).filter(|l| words(l) >= min_words).collect()
}

/// A place clearly better than the one `n` has.
fn place(
    n: &Nitty,
    all: &[Nitty],
    chats: &Chats,
    best: &[BTreeMap<NittyId, f32>],
    state: &State,
    cfg: &ShiftCfg,
) -> Option<Better> {
    let below: BTreeSet<NittyId> = all
        .iter()
        .filter(|a| a.ancestors.contains(&n.id))
        .map(|a| a.id)
        .collect();
    // The mean over its lines of their best match there.
    let alike = |place: &BTreeSet<NittyId>| -> Option<f32> {
        let mut sum = 0.0;
        for line in best {
            let there = line
                .iter()
                .filter(|(id, _)| place.contains(id) && **id != n.id && !below.contains(id));
            sum += there.map(|(_, s)| *s).reduce(f32::max)?;
        }
        Some(sum / best.len() as f32)
    };
    let home = n.parent().and_then(|p| alike(&chats.conversation(p)));
    let from = crate::store::flow::from(n);
    let left = state.left.get(&n.id).map(Vec::as_slice).unwrap_or_default();
    let apart = state.apart.get(&n.id);
    // Shallow first, as `classify::place` wants them.
    let others: Vec<(NittyId, f32)> = chats
        .iter()
        .filter(|c| c.id != n.id && !below.contains(&c.id) && Some(c.id) != n.parent())
        .filter(|c| !left.contains(&Some(c.id)) && !apart.is_some_and(|a| a.contains(&c.id)))
        // Of two alike chats at the top, the newer one goes under the older.
        .filter(|c| n.parent().is_some() || c.id < n.id)
        .filter_map(|c| {
            let whole = chats.conversation(c.id);
            // It goes on with this one.
            if whole.contains(&n.id) {
                return None;
            }
            let place = if Some(c.id) == from {
                whole
            } else {
                BTreeSet::from([c.id])
            };
            Some((c.id, alike(&place)?))
        })
        .collect();
    let margin = cfg.regroup_margin();
    let move_to = |to, score| Better {
        chat: n.id,
        from: n.parent(),
        to,
        score,
    };
    match classify::place(&others, cfg.place_above()) {
        Some(to) => {
            let score = others.iter().find(|o| o.0 == to)?.1;
            // The top is as good as `place_above`. An older chat under a newer
            // one reads backwards: only for as clear a win.
            let clear = cfg.place_above() + margin;
            let over = home.map_or(clear, |h| h + margin);
            let over = if to > n.id { over.max(clear) } else { over };
            (score >= over).then(|| move_to(Some(to), score))
        }
        None => {
            let unlike = home.is_some_and(|h| h < cfg.regroup_top_below());
            (unlike && !left.contains(&None)).then(|| move_to(None, 0.0))
        }
    }
}

#[cfg(test)]
#[path = "regroup/tests.rs"]
mod tests;
