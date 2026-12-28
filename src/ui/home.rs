//! `n8s home`: the right side of the workspace when `headless` is on: the
//! timeline of all chats, and under it one input that names its target.
//!
//! The timeline is an accordion of conversations: only the one the input
//! writes to is open. A line the user sends folds every other one, and so
//! does choosing one, with a click, with alt+↑/↓ or in the left pane. A
//! line goes to the conversation's end, whichever of its chats was chosen; a
//! subject cut placed under it goes on in the same flow.
//!
//! The conversation comes from the transcripts, as in the timeline alone; the
//! turn that runs now comes from its driver (`drive.json`), which has a reply
//! while it is written.
//!
//! What the harnesses ask is one queue over all chats, shown above the input
//! one at a time, the oldest first, whichever chat the input names. It is
//! answered with Alt keys, so that no typed line can allow anything; a typed
//! line answers a question only when the input's title says so. A permission
//! is asked in plain words, with what would be done on one line; alt+v opens
//! all of it in the timeline's place, over the answers, and alt+l the list of
//! all that waits. `?` opens the menu of all actions there (`menu.rs`). What is
//! answered without the user, under auto-yes or a lasting approval, is up to
//! each chat's driver. The keys are those of `domain/keys.rs`, which can be
//! changed.
//!
//! alt+shift+m shows the map (`map.rs`) in a band above the timeline;
//! `/` lists the slash commands over the input (`slash.rs`), and
//! a click on the left pane's small graph shows the statistics (`stats_box.rs`) there.

mod actions;
mod asks;
mod draw;
mod input;
mod known;
mod load;
mod run;
#[cfg(test)]
mod tests;

pub use self::run::run;

use self::actions::Opened;
use self::asks::Key;
use self::input::AskButton;
use self::known::ChatSnapshot;
use crate::app::fallback::Offer;
use crate::app::home_pane::Report;
use crate::app::monitor;
use crate::app::submit::Sent;
use crate::app::target::Target;
use crate::domain::keys::Keys;
use crate::domain::nitty::{NittyId, State};
use crate::harness::drive::Live;
use crate::ui::compose::Editor;
use crate::ui::map::Map;
use crate::ui::slash::Suggestions;
use crate::ui::stats_box::StatsBox;
use crate::ui::timeline;
use anyhow::Result;
use ratatui::layout::Rect;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Instant;

#[derive(Default)]
pub struct Home {
    app: timeline::App,
    editor: Editor,
    /// None: the last block's chat. The chat that was chosen; the line goes
    /// where [`Home::destination`] says.
    target: Option<Target>,
    /// The end the target stood for when it was chosen. A chat above siblings
    /// is in several conversations, and one that goes on elsewhere does not
    /// take the next line.
    pin: Option<(NittyId, NittyId)>,
    /// When a line was held for a new chat.
    held_since: Option<Instant>,
    known: BTreeMap<NittyId, ChatSnapshot>,
    /// What the chats at work do now, as the sidebar read it.
    readings: BTreeMap<NittyId, monitor::Reading>,
    usage: HashMap<NittyId, u8>,
    status: String,
    /// claude's permission mode in this project, as configured.
    mode: Option<String>,
    /// What a close or another key came to, from either pane, until the
    /// next key or click here.
    report: Option<(Report, Instant)>,
    /// The `✕` of the input box, and the chat it closes.
    close_button: Option<(Rect, NittyId)>,
    /// The ask on screen, since when, and the replies to its first questions.
    asked: Option<(Key, Instant, Vec<String>)>,
    /// Answered, and not taken off by their drivers yet.
    answered: BTreeSet<Key>,
    /// The ask the user went to: it goes before older ones.
    picked: Option<Key>,
    /// Whether to switch to the other harness, and since when it is on screen.
    offer: Option<(Offer, Instant)>,
    /// Until when new chats start on the other harness.
    switched: Option<u64>,
    /// A yes to the switch is on its way: it is not asked meanwhile.
    switching: bool,
    /// A line is being judged and sent.
    sending: bool,
    /// Enter was pressed on the next line meanwhile: it goes after that one.
    entered: Option<Entered>,
    /// The chat whose cache is cold, and the tokens a line would send again:
    /// the line is back in the input, and the next enter sends it anyway.
    cold: Option<(NittyId, u64)>,
    /// A line was sent since the start.
    wrote: bool,
    ask_rows: Vec<(u16, AskButton)>,
    /// The ask whose full text is open, and its first line on screen.
    full: Option<(Key, usize)>,
    /// The list of all that waits is open: its first line on screen.
    list: Option<usize>,
    /// Where each ask of the list is on screen.
    list_rows: Vec<(u16, Key)>,
    /// The lines of what is open in the timeline's place, and how many are
    /// on screen, as last drawn.
    size: (usize, usize),
    map: Map,
    /// In the map's band, never together with it.
    stats: StatsBox,
    /// The last draw had the rows for the band.
    tall: bool,
    keys: Keys,
    menu: Option<Opened>,
    /// The slash commands, over the input while one is typed.
    suggestions: Suggestions,
    /// The columns of the input's text, as last drawn.
    typed: usize,
    /// A new prompt waits to be split, and the chats with a line that waits:
    /// both can still stay.
    new_waits: bool,
    held: Vec<NittyId>,
}

/// A line entered while the one before it was on its way.
struct Entered {
    text: String,
    to: Target,
    /// The line before it has arrived.
    due: bool,
}

const NOT_SENT: &str = "not sent yet: ↵ sends it";

impl Home {
    /// Where the next line goes: a conversation's latest chat. A proposal is
    /// chosen to be started.
    fn destination(&self) -> Target {
        match self.target.or(self.app.last_chat().map(Target::Chat)) {
            Some(Target::Chat(id)) if self.known.get(&id).is_none_or(|k| k.nitty.state() != State::Proposed) => {
                Target::Chat(self.end(id))
            }
            t => t.unwrap_or(Target::New { on: None }),
        }
    }

    /// The end of the conversation the target `id` stands for.
    fn end(&self, id: NittyId) -> NittyId {
        let now = self.app.flows.of(id);
        match self.pin {
            // Written in again, the target is an end itself.
            Some((of, end)) if of == id && now != id => self.app.flows.of(end),
            _ => now,
        }
    }

    fn pin(&mut self) {
        self.pin = match self.target {
            Some(Target::Chat(id)) => Some((id, self.end(id))),
            _ => None,
        };
    }

    fn chat(&self) -> Option<&ChatSnapshot> {
        match self.destination() {
            Target::Chat(id) => self.known.get(&id),
            Target::New { .. } => None,
        }
    }

    fn live(&self) -> Option<&Live> {
        self.chat()?.live.as_ref()
    }

    fn busy(&self) -> bool {
        self.live().is_some_and(|l| l.busy)
    }

    /// Scrolls what is above the input: what is open there, or the timeline.
    fn scroll(&mut self, by: isize) {
        let reading = self.reading();
        let top = match (&mut self.list, &mut self.full) {
            (Some(top), _) => top,
            (None, Some((_, top))) if reading => top,
            _ => return self.app.scroll(by),
        };
        let (lines, height) = self.size;
        *top = top.saturating_add_signed(by).min(lines.saturating_sub(height));
    }

    fn page(&self) -> isize {
        if self.covered() {
            self.size.1.saturating_sub(1).max(1) as isize
        } else {
            self.app.page()
        }
    }

    /// The rows the map or the statistics take from the top.
    fn band(&self) -> u16 {
        self.map.height() + self.stats.height()
    }

    /// `n8s` started again while this pane was running: nothing is shown, but
    /// for what the chats ask. The text in the input stays.
    fn start_empty(&mut self) {
        self.set_target(Target::New { on: None });
        self.app.visible = Some(BTreeSet::new());
        self.app.fold_all_but(None);
        (self.full, self.list, self.picked, self.menu) = (None, None, None, None);
        self.wrote = false;
    }

    /// The hint about a cold cache, while the line it is for is in the input.
    fn cold_here(&self) -> Option<(NittyId, u64)> {
        self.cold
            .filter(|c| self.destination() == Target::Chat(c.0) && !self.editor.text().trim().is_empty())
    }

    /// The input's target, chosen by the user or by the sidebar, or moved by
    /// a subject cut, which stays in its conversation.
    fn set_target(&mut self, t: Target) {
        self.target = Some(t);
        self.status.clear();
        self.report = None;
        self.held_since = None;
        self.cold = None;
        // Chosen again, it stands for where the last line went.
        self.pin = None;
        self.pin();
        if let Target::Chat(id) = t {
            self.app.bring(id);
            self.app.fold_all_but(Some(id));
            self.app.go_to(id);
            self.pick(id);
        } else {
            self.app.follow = true;
        }
    }

    /// Something was told, here or in the left pane.
    fn reported(&mut self, report: Report, now: Instant) {
        if let Report::Closed(id) = report
            && !self
                .known
                .values()
                .any(|k| k.nitty.state() == State::Open && self.app.flows.together(k.nitty.id, id))
        {
            self.app.fold(id);
        }
        self.report = Some((report, now));
    }

    /// A line leaves the input: every chat folds but the one it is for.
    fn sent(&mut self) {
        self.sending = true;
        self.entered = None;
        self.wrote = true;
        self.report = None;
        self.held_since = None;
        self.cold = None;
        self.status.clear();
        let id = if let Target::Chat(id) = self.destination() {
            Some(id)
        } else {
            None
        };
        // An older chat was chosen to be read: now the user is at the end.
        self.target = id.map(Target::Chat).or(self.target);
        if let Some(id) = id {
            self.app.touch(id);
        }
        self.app.fold_all_but(id);
        self.app.follow = true;
    }

    /// What became of the line that was on its way.
    fn arrived(&mut self, text: &str, sent: Result<Sent>, now: Instant) {
        self.sending = false;
        self.held_since = matches!(sent, Ok(Sent::NewSubject)).then_some(now);
        // Only after a line that went to a chat is it clear where the next goes.
        let went = match sent {
            Ok(Sent::Here) => Some(None),
            Ok(Sent::New(id)) => Some(Some(id)),
            _ => None,
        };
        self.status = match sent {
            Ok(Sent::Here | Sent::New(_) | Sent::NewSubject | Sent::Popup) => String::new(),
            Ok(Sent::Cold(id, tokens)) => {
                self.editor.restore(text);
                self.cold = Some((id, tokens));
                String::new()
            }
            Ok(Sent::Split) => "several subjects: each opens a chat; esc keeps one chat".into(),
            Ok(Sent::Budget) => "over budget: a handoff first, then a new chat; esc keeps it here".into(),
            Ok(Sent::Screen(id)) => format!("{id} has its own screen; the line is typed there"),
            Err(e) => {
                // Not lost: back in the input, before what was typed since.
                self.editor.restore(text);
                format!("{e:#}")
            }
        };
        match (went, &mut self.entered) {
            (Some(new), Some(e)) => {
                e.to = new.map_or(e.to, Target::Chat);
                e.due = true;
            }
            (None, Some(_)) => self.not_sent(),
            (_, None) => {}
        }
    }

    /// The line entered while another was on its way, once that has arrived
    /// and the target was read again. It stays in the input if it was changed,
    /// if the user went elsewhere, or if a question came that it would answer.
    fn entered_due(&mut self) -> Option<String> {
        let e = self.entered.take_if(|e| e.due)?;
        if self.editor.text() == e.text && self.destination() == e.to && self.typing().is_none() {
            return Some(self.editor.take());
        }
        self.entered = Some(e);
        self.not_sent();
        None
    }

    /// Forgets the enter, and says so if its line still waits in the input.
    fn not_sent(&mut self) {
        if let Some(e) = self.entered.take()
            && self.status.is_empty()
            && self.editor.text() == e.text
        {
            self.status = NOT_SENT.into();
        }
    }
}
