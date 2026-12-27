//! The two sections as trees, drawn downwards. A conversation has one entry;
//! where a chat splits, it has an entry of its own, the heading, with its
//! branches indented under it. A tree is in one section and has one place
//! there: it stays in "Recent chats" while any of its conversations is due
//! there. The branches that are due below by themselves are folded meanwhile.
//!
//! The end of a conversation can have one chat under it, when the user wrote
//! in it again: these are two entries, one after the other, not indented.

use crate::app::rows::{Item, speaks, voice};
use crate::domain::activity::midturn;
use crate::domain::nitty::{NittyId, State};
use crate::ui::map::{Kids, kin};
use std::collections::{BTreeMap, BTreeSet};

/// The most levels of indentation: deeper splits stay at the last one.
const DEEPEST: usize = 2;

/// Which folds of closed branches are open.
#[derive(Clone, Copy)]
pub(super) enum Folds<'a> {
    All,
    /// Those of these headings, and those that hold this chat.
    Some(&'a BTreeSet<NittyId>, Option<NittyId>),
}

/// How many conversations are under a heading.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Counts {
    pub all: usize,
    pub done: usize,
    pub asks: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Entry {
    /// The row it opens: the latest of a conversation.
    pub k: usize,
    /// The row it is named after: the first of a conversation. A heading keeps
    /// its own title.
    pub first: usize,
    /// The rows it stands for.
    pub of: Vec<usize>,
    /// Of a chat that splits.
    pub under: Option<Counts>,
    /// It is a conversation: more than the start of those under it.
    own: bool,
    /// All of it is closed; of a heading, all under it too.
    pub closed: bool,
}

impl Entry {
    pub fn holds(&self, rows: &[Item], id: NittyId) -> bool {
        self.of.iter().any(|k| rows[*k].id == id)
    }

    pub fn shown(&self, rows: &[Item]) -> bool {
        self.of.iter().any(|k| rows[*k].shown)
    }

    /// The chat whose state it shows. What a chat's last turn ended with was
    /// left behind when it split.
    pub fn voice<'a>(&self, rows: &'a [Item]) -> Option<&'a Item> {
        let v = voice(self.of.iter().map(|k| &rows[*k]), &rows[self.k]);
        (self.own || midturn(v.mark())).then_some(v)
    }

    fn counts(&self, rows: &[Item]) -> Counts {
        let mark = self.voice(rows).filter(|_| self.own).map(Item::mark);
        let done = rows[self.k].state == State::Closed || matches!(mark, Some("✓" | "↩"));
        Counts {
            all: usize::from(self.own),
            done: usize::from(self.own && done),
            asks: usize::from(matches!(mark, Some("!" | "◆"))),
        }
    }
}

/// What the cursor stops at.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum What {
    Chat(Entry),
    /// The branches of a heading that are over, and how many conversations they
    /// are: the closed ones, and in "Recent chats" all with nothing due there.
    Fold {
        of: NittyId,
        count: usize,
        open: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Stop {
    pub what: What,
    /// By level of indentation, whether more comes on it below this one.
    pub rails: Vec<bool>,
}

impl Stop {
    pub fn entry(&self) -> Option<&Entry> {
        match &self.what {
            What::Chat(e) => Some(e),
            What::Fold { .. } => None,
        }
    }

    pub fn folds(&self, heading: NittyId) -> bool {
        matches!(self.what, What::Fold { of, .. } if of == heading)
    }
}

struct Trees<'a> {
    rows: &'a [Item],
    folds: Folds<'a>,
    at: BTreeMap<NittyId, usize>,
    kids: Kids,
    /// By the entry's id: the rows it stands for.
    seats: BTreeMap<NittyId, Vec<usize>>,
    /// By row: its entry's id.
    seat: Vec<NittyId>,
    /// By row: whether its conversation is due in "Recent chats".
    due: Vec<bool>,
}

/// A branch as laid out: its stops with their level, and its conversations.
#[derive(Default)]
struct Branch {
    stops: Vec<(usize, What)>,
    counts: Counts,
    closed: bool,
    /// It goes in its heading's fold.
    folded: bool,
    /// The rows of its entries, those in a fold too.
    rows: Vec<usize>,
}

impl<'a> Trees<'a> {
    fn new(rows: &'a [Item], folds: Folds<'a>) -> (Trees<'a>, Vec<NittyId>) {
        let (kids, roots) = kin(rows.iter().map(|r| (r.id, r.parent)));
        let mut out = Trees {
            rows,
            folds,
            at: rows.iter().enumerate().map(|(k, r)| (r.id, k)).collect(),
            kids,
            seats: BTreeMap::new(),
            seat: Vec::new(),
            due: rows.iter().map(|r| speaks(rows, r).current()).collect(),
        };
        out.seat = rows.iter().map(|r| out.seat_of(r)).collect();
        for (k, seat) in out.seat.iter().enumerate() {
            out.seats.entry(*seat).or_default().push(k);
        }
        (out, roots)
    }

    fn under(&self, id: NittyId) -> &[NittyId] {
        self.kids.get(&id).map_or(&[], Vec::as_slice)
    }

    /// The chat that has the entry `r` is in: the next one down that splits or
    /// ends a conversation.
    fn seat_of(&self, r: &Item) -> NittyId {
        let mut id = r.id;
        loop {
            match self.under(id) {
                [one] if self.rows[self.at[&id]].flow != id => id = *one,
                [] => return self.rows[self.at[&id]].flow,
                _ => return id,
            }
        }
    }

    /// The branch that starts with chat `id`, at a level. An entry already
    /// laid out is not in it. `recent`: its tree is in "Recent chats".
    fn branch(&self, id: NittyId, level: usize, recent: bool, met: &mut BTreeSet<NittyId>) -> Branch {
        let seat = self.seat[self.at[&id]];
        if !met.insert(seat) {
            return Branch {
                closed: true,
                folded: true,
                ..Branch::default()
            };
        }
        let of = self.seats[&seat].clone();
        let splits = self.under(seat).len() > 1;
        let last = of
            .iter()
            .copied()
            .max_by_key(|k| (self.rows[*k].wrote, self.rows[*k].id));
        let k = last.filter(|_| !splits).unwrap_or(self.at[&seat]);
        let first = of
            .iter()
            .copied()
            .min_by_key(|k| (self.rows[*k].level, self.rows[*k].id));
        let mut entry = Entry {
            k,
            first: first.filter(|_| !splits).unwrap_or(k),
            own: !splits || self.rows[k].flow == seat,
            closed: of.iter().all(|k| self.rows[*k].state == State::Closed),
            of,
            under: None,
        };
        let below = if splits { (level + 1).min(DEEPEST) } else { level };
        let (folded, live): (Vec<Branch>, Vec<Branch>) = self
            .under(seat)
            .iter()
            .map(|c| self.branch(*c, below, recent, met))
            .partition(|b| splits && b.folded);
        let mut counts = Counts::default();
        let mut out = Branch::default();
        out.rows.push(k);
        for b in live.iter().chain(&folded) {
            counts.all += b.counts.all;
            counts.done += b.counts.done;
            counts.asks += b.counts.asks;
            out.rows.extend(&b.rows);
        }
        let all_closed = entry.closed && live.iter().chain(&folded).all(|b| b.closed);
        entry.closed = if splits { all_closed } else { entry.closed };
        entry.under = splits.then_some(counts);
        let own = entry.counts(self.rows);
        out.closed = all_closed;
        out.folded = all_closed || (recent && !out.rows.iter().any(|k| self.due[*k]));
        out.counts = Counts {
            all: counts.all + own.all,
            done: counts.done + own.done,
            asks: counts.asks + own.asks,
        };
        out.stops.push((level, What::Chat(entry)));
        out.stops.extend(live.into_iter().flat_map(|b| b.stops));
        let count = folded.iter().map(|b| b.counts.all).sum();
        if count > 0 {
            let holds = |id: &NittyId| {
                let seat = self.at.get(id).map(|k| self.seat[*k]);
                folded
                    .iter()
                    .any(|b| b.rows.iter().any(|k| Some(self.seat[*k]) == seat))
            };
            let open = match self.folds {
                Folds::All => true,
                Folds::Some(open, cursor) => open.contains(&seat) || cursor.as_ref().is_some_and(holds),
            };
            out.stops.push((below, What::Fold { of: seat, count, open }));
            if open {
                out.stops.extend(folded.into_iter().flat_map(|b| b.stops));
            }
        }
        out
    }
}

/// The trees of "Recent chats" and of "Closed chats". First those with a chat
/// that works, or cannot go on without the user; then, as among them, the one
/// with the latest message on top.
pub(super) fn sections(rows: &[Item], folds: Folds) -> [Vec<Vec<Stop>>; 2] {
    let (trees, roots) = Trees::new(rows, folds);
    let mut met = BTreeSet::new();
    let mut out = [Vec::new(), Vec::new()];
    for root in roots {
        // What is folded depends on the section, which all its chats decide.
        let recent = trees.branch(root, 0, true, &mut met.clone());
        let section = usize::from(!recent.rows.iter().any(|k| trees.due[*k]));
        let tree = trees.branch(root, 0, section == 0, &mut met);
        let Some(first) = tree.rows.first() else { continue };
        let spoken = || tree.rows.iter().map(|k| speaks(rows, &rows[*k]));
        let latest = tree
            .rows
            .iter()
            .flat_map(|k| &trees.seats[&trees.seat[*k]])
            .map(|k| rows[*k].latest())
            .max();
        let place = (spoken().any(|s| midturn(s.mark())), latest, rows[*first].id);
        out[section].push((place, railed(tree.stops)));
    }
    out.map(|mut s| {
        s.sort_by_key(|t| std::cmp::Reverse(t.0));
        s.into_iter().map(|t| t.1).collect()
    })
}

fn railed(stops: Vec<(usize, What)>) -> Vec<Stop> {
    let levels: Vec<usize> = stops.iter().map(|s| s.0).collect();
    let more = |i: usize, level: usize| levels[i + 1..].iter().find(|l| **l <= level) == Some(&level);
    let rails = |i: usize| (1..=levels[i]).map(|level| more(i, level)).collect();
    stops
        .into_iter()
        .enumerate()
        .map(|(i, (_, what))| Stop { what, rails: rails(i) })
        .collect()
}
