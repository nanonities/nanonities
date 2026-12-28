//! `n8s timeline`: every chat in one scroll, in the order the user wrote,
//! read-only, above the main area.
//!
//! A turn is one line of the user and all that followed it. Each conversation
//! (`flow.rs`) is one block, under a divider that names it, placed by its
//! last turn: the chats from the top one down to its end, with nothing that
//! tells them apart. What stands above two siblings is repeated in the block
//! of each. A chat still running above the last block folds its running turn
//! to a live line. The pane follows the chat the sidebar selects, and a new
//! turn scrolls to the end. A click on a divider gives that chat the
//! keyboard, in the main area; what is typed here goes to the main area too.
//!
//! Once a turn has its answer, the steps to it (tool calls, and what the
//! harness said between them) hide behind one grey line; a click shows them.
//! A task that n8s wrote hides the same way as soon as the chat works on it.
//!
//! With `headless` on, `home.rs` draws the same scroll as an accordion: a
//! conversation that is not open is one line, and a scroll bar stands on the
//! right edge. There the conversations stand by when the user last opened
//! them.

mod draw;
mod input;
mod layout;
mod reader;
mod run;
#[cfg(test)]
mod tests;

pub(crate) use self::reader::Reader;
pub use self::run::run;

use self::layout::{Bodies, Row};
use crate::domain::activity::{Doing, midturn, urgency};
use crate::domain::clock::Timestamp;
use crate::domain::nitty::{Nitty, NittyId};
use crate::domain::prompt::is_task;
use crate::domain::turn::Turn;
use crate::store::flow::Flows;
use crate::store::topics::Topics;
use ratatui::layout::Rect;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// Closes the chat whose heading, or input box, it stands on.
pub(crate) const CLOSE: &str = " ✕ ";

/// Its columns, all of which take the click.
pub(crate) const CLOSE_WIDTH: u16 = 3;

/// What a divider or a folded line says of a chat.
#[derive(Debug, Clone, PartialEq)]
pub struct Chat {
    pub title: String,
    pub parent: Option<NittyId>,
    pub topic: Option<String>,
    pub doing: Doing,
    /// What it waits for an answer to, whole: shown at its block's end.
    pub asks: Vec<String>,
    /// What it asks is answered with a yes until its turn ends.
    pub auto: bool,
    /// Its first prompt is a task that n8s wrote.
    pub task: bool,
}
impl Chat {
    pub(crate) fn of(n: &Nitty, all: &[Nitty], topics: &Topics, doing: Doing) -> Chat {
        let top = n.ancestors.first().copied().unwrap_or(n.id);
        let topic = topics.of(top).map(|t| Topics::title(t, all));
        Chat {
            title: n.title.clone(),
            parent: n.parent(),
            topic,
            doing,
            asks: Vec::new(),
            auto: false,
            task: is_task(n),
        }
    }
}

/// One turn of one chat: the chat's id, and which of its turns.
pub type Key = (NittyId, usize);

/// A conversation's turns, and its end.
type Block = (NittyId, Vec<Key>);

#[derive(Default)]
pub struct App {
    pub turns: BTreeMap<NittyId, Rc<Vec<Turn>>>,
    pub chats: BTreeMap<NittyId, Chat>,
    /// The chat in the main area, where the user's next line goes.
    pub target: Option<NittyId>,
    /// Running chats shown in full above the last block.
    pub unfolded: BTreeSet<NittyId>,
    /// Answered turns whose steps a click opened.
    steps: BTreeSet<Key>,
    /// Tasks n8s wrote that a click opened.
    tasks: BTreeSet<Key>,
    /// Which chats are one conversation.
    pub flows: Flows,
    /// The chats whose conversations are here, the others being hidden whole;
    /// none hides nothing.
    pub visible: Option<BTreeSet<NittyId>>,
    /// Conversations fold to one line; those in `open` do not.
    pub accordion: bool,
    pub open: BTreeSet<NittyId>,
    /// When the user last opened each chat or wrote in it ([`Nitty::last_open`]);
    /// one that is not here counts from its last line.
    pub opened: BTreeMap<NittyId, Timestamp>,
    pub rows: Vec<Row>,
    bodies: Bodies,
    width: usize,
    /// The first row on screen.
    pub top: usize,
    /// Stays at the end as it grows.
    pub follow: bool,
    height: usize,
    last: Option<Key>,
    /// The next draw shows the end of this chat's last turn.
    to_end: Option<NittyId>,
    /// The scroll bar's column, as last drawn.
    bar: Rect,
    /// The bar is held: the row of the press, and `top` then.
    grab: Option<(u16, usize)>,
}
impl App {
    fn is_open(&self, id: NittyId) -> bool {
        !self.accordion || self.open.contains(&self.flows.of(id))
    }

    /// Whether the conversation of `id` is not shown at all.
    pub(crate) fn hidden(&self, id: NittyId) -> bool {
        self.visible
            .as_ref()
            .is_some_and(|v| !v.iter().any(|o| self.flows.together(*o, id)))
    }

    /// The conversations as they are now. One that went on stays open.
    pub(crate) fn set_flows(&mut self, flows: Flows) {
        self.open = self.open.iter().map(|id| flows.of(*id)).collect();
        self.flows = flows;
    }

    /// Brings a hidden conversation in.
    pub(crate) fn bring(&mut self, id: NittyId) {
        if let Some(v) = &mut self.visible {
            v.insert(id);
        }
    }

    /// Whether nothing is shown, though there are conversations.
    pub(crate) fn all_hidden(&self) -> bool {
        self.rows.is_empty() && self.turns.keys().any(|id| self.hidden(*id))
    }

    /// The conversations shown.
    fn blocks(&self) -> Vec<Block> {
        self.all_blocks().into_iter().filter(|b| !self.hidden(b.0)).collect()
    }

    /// The conversations, by when the user last opened them or wrote in them:
    /// all the turns of the top chat, then those of the next one.
    fn all_blocks(&self) -> Vec<Block> {
        let ends = self.chats.keys().filter(|id| self.flows.of(**id) == **id);
        let mut out: Vec<Block> = ends
            .map(|end| {
                let path = self
                    .flows
                    .path(*end)
                    .into_iter()
                    .filter(|id| self.chats.contains_key(id));
                let turns = |id| (0..self.turns.get(&id).map_or(0, |t| t.len())).map(move |k| (id, k));
                (*end, path.flat_map(turns).collect())
            })
            .filter(|b: &Block| !b.1.is_empty())
            .collect();
        // A chat above siblings counts for one of them, or all would move.
        out.sort_by_cached_key(|(end, turns)| {
            let own = turns.iter().filter(|k| self.flows.of(k.0) == *end);
            let time = |k: &Key| {
                let line = self.turns[&k.0][k.1].at;
                self.opened.get(&k.0).copied().or(line)
            };
            (own.map(time).max().flatten(), *end)
        });
        out
    }

    /// The user opened a chat just now, or writes in it: its conversation
    /// goes to the bottom with the next layout.
    pub(crate) fn touch(&mut self, id: NittyId) {
        self.opened.insert(id, Timestamp::now());
    }

    /// The conversation of `id` as one chat, for its folded line: the chat
    /// that takes the next line, doing what is most urgent in any.
    fn merged(&self, id: NittyId) -> Option<(NittyId, Chat)> {
        let latest = Some(self.flows.of(id))
            .filter(|l| self.chats.contains_key(l))
            .unwrap_or(id);
        let mut out = self.chats.get(&latest)?.clone();
        for c in self
            .chats
            .iter()
            .filter(|(i, _)| self.flows.together(**i, id))
            .map(|(_, c)| c)
        {
            out.auto |= c.auto;
            // A question an older one ended with was left behind.
            if midturn(c.doing.says().0) && urgency(c.doing.says().0) > urgency(out.doing.says().0) {
                out.doing = c.doing;
            }
        }
        Some((latest, out))
    }

    /// Opens a chat's block, if it was folded.
    pub(crate) fn unfold(&mut self, id: NittyId) {
        if self.accordion && self.open.insert(self.flows.of(id)) {
            self.layout(self.width);
        }
    }

    /// Folds a chat's block: all of it closed.
    pub(crate) fn fold(&mut self, id: NittyId) {
        if self.open.remove(&self.flows.of(id)) {
            self.layout(self.width);
        }
    }

    /// The user wrote, or chose a chat: every other conversation folds.
    pub(crate) fn fold_all_but(&mut self, id: Option<NittyId>) {
        self.open = id.map(|id| self.flows.of(id)).into_iter().collect();
        self.layout(self.width);
    }

    /// The chat that takes the next line `by` blocks below this one (above,
    /// if negative). Without one, as for a new prompt, the count starts under
    /// the last block. The hidden ones are above all that is shown.
    pub(crate) fn neighbour(&self, id: Option<NittyId>, by: isize) -> Option<NittyId> {
        let mut blocks = self.all_blocks();
        blocks.sort_by_key(|b| !self.hidden(b.0));
        let at = id
            .and_then(|id| blocks.iter().position(|b| b.0 == self.flows.of(id)))
            .unwrap_or(blocks.len());
        let id = blocks.get(at.checked_add_signed(by)?)?.0;
        self.merged(id).map(|m| m.0)
    }

    fn end(&self) -> usize {
        self.rows.len().saturating_sub(self.height)
    }

    pub fn scroll(&mut self, by: isize) {
        self.top = self.top.saturating_add_signed(by).min(self.end());
        self.follow = self.top == self.end();
    }

    /// Scrolls to the last turn of a chat, which opens. In the accordion, to
    /// its end: that is where it goes on, or waits for an answer.
    pub fn go_to(&mut self, id: NittyId) {
        self.unfold(id);
        if self.last.is_some_and(|k| k.0 == id) {
            self.follow = true;
        } else if self.accordion {
            self.to_end = Some(id);
            self.follow = false;
        } else if let Some(k) = self.turns.get(&id).map(|t| (id, t.len() - 1))
            && let Some(at) = self.rows.iter().position(|r| r.key == k && r.conv == self.flows.of(id))
        {
            self.top = at;
            self.follow = false;
        }
    }

    /// The lines under the last one on screen.
    pub(crate) fn below(&self) -> usize {
        self.rows.len().saturating_sub(self.top + self.height)
    }

    /// The last turn's chat.
    pub(crate) fn last_chat(&self) -> Option<NittyId> {
        self.last.map(|k| k.0)
    }

    pub(crate) fn page(&self) -> isize {
        self.height.saturating_sub(2) as isize
    }

    pub(crate) fn relayout(&mut self) {
        self.layout(self.width);
    }
}
