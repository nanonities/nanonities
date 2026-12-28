//! What a key or a click does to the state, and what it asks for (`Action`).

use super::Home;
use super::asks::offered;
use crate::app::fallback::{Choice, Offer};
use crate::app::target::Target;
use crate::domain::activity::Doing;
use crate::domain::harness::Harness;
use crate::domain::keys::Verb;
use crate::domain::nitty::{NittyId, State};
use crate::domain::slash::{self, Own, Slash};
use crate::harness::drive::Request;
use crate::harness::driver::Answer;
use crate::ui::compose::EditorAction;
use crate::ui::keys::asked_typing;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, MouseButton, MouseEvent, MouseEventKind};
use std::time::Instant;

const WHEEL: isize = 3;

/// What a key or a click asks for.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Action {
    None,
    Send(String),
    /// The same after the hint about a cold cache.
    Anyway(String),
    /// Goes on with this chat in a new one, which gets the line.
    Continue(NittyId, String),
    /// For the chats' drivers.
    Tell(Vec<(NittyId, Request)>),
    /// These kinds of command are approved for good, and this ask with them.
    Approve(Vec<String>, NittyId, Request),
    /// The input's target becomes this chat, and the keyboard goes there.
    Focus(NittyId),
    /// The same for a chat the user opens: the time is kept, and with it the
    /// chat's place at the bottom.
    Open(NittyId),
    /// As [`Action::Focus`]; the keyboard stays where it is.
    Step(NittyId),
    /// The user's answer: whether to switch to the other harness.
    Fallback(Offer, Choice),
    /// Turns auto mode on or off.
    Mode,
    /// Shows or hides the map.
    Map,
    /// Opens or closes the statistics.
    Stats,
    /// A `✕`, or its key: closes the chat.
    Close(NittyId),
    /// The input is for a new chat, and has the keyboard.
    New(Option<Harness>),
    /// The same, and this line opens it.
    Start(String),
    /// The line about to be moved to a new chat stays.
    KeepHere,
    /// The left pane does it.
    Pass(Verb, usize),
    /// The menu was opened from the left pane: the keyboard goes back there.
    Back,
}

impl Action {
    /// The chat that becomes the input's target.
    pub(super) fn chosen(&self) -> Option<NittyId> {
        match self {
            Action::Focus(id) | Action::Open(id) | Action::Step(id) => Some(*id),
            _ => None,
        }
    }
}

/// What a click on a line above the input does.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum AskButton {
    Answer(Answer),
    /// Yes to all until the turn ends; in every running chat, if `true`.
    Auto(bool),
    /// Yes to this kind of command from now on.
    Lasting,
    /// Opens or closes the full text.
    Full,
    /// Opens or closes the list of what waits.
    List,
    /// Whether to switch to the other harness.
    Switch(Choice),
    /// The input writes to the chat that asks.
    Write(NittyId),
}

impl Home {
    pub(super) fn event(&mut self, e: Event, now: Instant) -> Action {
        let before = self.editor.text();
        let action = self.does(e, now);
        let after = self.editor.text();
        if after != before {
            self.suggestions.typed(&after);
            if self.entered.take().is_some() {
                self.status.clear();
            }
        }
        action
    }

    fn does(&mut self, e: Event, now: Instant) -> Action {
        match e {
            Event::Key(k) => return self.key(k, now),
            Event::Mouse(m) => return self.mouse(m, now),
            Event::Paste(s) => self.editor.insert(&s),
            Event::FocusGained => self.editor.focused = true,
            Event::FocusLost => self.editor.focused = false,
            Event::Resize(..) => {}
        }
        Action::None
    }

    /// A chat is chosen with a click: its conversation goes to the bottom.
    pub(super) fn open(&mut self, id: NittyId) -> Action {
        self.app.touch(id);
        self.set_target(Target::Chat(id));
        Action::Open(id)
    }

    /// The chat whose `✕` is there, on its heading or on the input box.
    pub(super) fn close_button_at(&self, x: u16, y: u16) -> Option<NittyId> {
        let boxed = self
            .close_button
            .filter(|(at, _)| at.contains((x, y).into()))
            .map(|c| c.1);
        // Under the full text, the timeline's headings are not on screen.
        boxed.or_else(|| {
            self.app
                .close_button_at(x, y.checked_sub(self.band())?)
                .filter(|_| !self.covered())
        })
    }

    /// To the chat above or below, as the timeline has them.
    /// It stays in its place, or each step would go back and forth between
    /// the same two.
    pub(super) fn step(&mut self, by: isize) -> Action {
        let at = if let Target::Chat(id) = self.destination() {
            Some(id)
        } else {
            None
        };
        let Some(id) = self.app.neighbour(at, by) else {
            return Action::None;
        };
        self.set_target(Target::Chat(id));
        Action::Step(id)
    }

    pub(super) fn answer(&mut self, answer: Answer, now: Instant) -> Action {
        let Some(key) = self.current(now) else {
            return Action::None;
        };
        let (chat, id) = (key.0, key.1.clone());
        self.settle(key, now);
        Action::Tell(vec![(chat, Request::Answer { id, answer })])
    }

    /// Yes to all that this chat asks until its turn ends, or that every
    /// chat running now does. The one on screen gets its yes too, even if it is
    /// always asked: it was asked. The next such one is asked again.
    pub(super) fn auto(&mut self, all: bool, now: Instant) -> Action {
        if self.permission().is_none() {
            return Action::None;
        }
        let Some(key) = self.current(now) else {
            return Action::None;
        };
        let running = self
            .known
            .iter()
            .filter(|(id, k)| **id == key.0 || (all && k.driven_busy()));
        let mut out: Vec<(NittyId, Request)> = running.map(|(id, _)| (*id, Request::Auto(true))).collect();
        out.push((
            key.0,
            Request::Answer {
                id: key.1.clone(),
                answer: Answer::Allow,
            },
        ));
        self.settle(key, now);
        Action::Tell(out)
    }

    /// Ends every auto-yes.
    pub(super) fn auto_off(&mut self) -> Action {
        let on: Vec<_> = self
            .known
            .iter()
            .filter(|(_, k)| k.auto())
            .map(|(id, _)| (*id, Request::Auto(false)))
            .collect();
        if on.is_empty() {
            return Action::None;
        }
        self.status = "auto-yes is off".into();
        Action::Tell(on)
    }

    /// Yes to this kind of command, in every chat, from now on.
    pub(super) fn lasting(&mut self, now: Instant) -> Action {
        let Some((_, a)) = self.permission() else {
            return Action::None;
        };
        let kinds = offered(a).to_vec();
        if kinds.is_empty() {
            self.status = format!(
                "this one cannot be approved for good: {} or {}",
                self.label(Verb::Yes),
                self.label(Verb::No)
            );
            return Action::None;
        }
        let Some(key) = self.current(now) else {
            return Action::None;
        };
        let (chat, id) = (key.0, key.1.clone());
        self.settle(key, now);
        self.status = format!(
            "approved in every chat: {} (n8s approvals lists them)",
            told_kinds(&kinds)
        );
        Action::Approve(
            kinds,
            chat,
            Request::Answer {
                id,
                answer: Answer::Allow,
            },
        )
    }

    /// A reply to the model's question on screen; the last one sends them.
    pub(super) fn reply(&mut self, text: String, now: Instant) -> Action {
        if self.current(now).is_none() {
            return Action::None;
        }
        let Some(count) = self.ask().map(|(_, a)| a.questions.len()) else {
            return Action::None;
        };
        let Some((_, _, replies)) = &mut self.asked else {
            return Action::None;
        };
        replies.push(text);
        if replies.len() < count {
            return Action::None;
        }
        let replies = std::mem::take(replies);
        self.answer(Answer::Replies(replies), now)
    }

    pub(super) fn key(&mut self, k: KeyEvent, now: Instant) -> Action {
        if k.kind == KeyEventKind::Release {
            return Action::None;
        }
        self.report = None;
        if k.code == KeyCode::Esc && self.entered.take().is_some() {
            self.status.clear();
        }
        if self.suggests(&k) {
            return Action::None;
        }
        if let Some(a) = asked_typing(&self.keys, &k, !self.editor.is_empty() && self.menu.is_none()) {
            // The same key closes the menu, another one acts at once.
            return match self.menu.take() {
                Some(open) if a.verb == Verb::Menu => {
                    if open.menu.back {
                        Action::Back
                    } else {
                        Action::None
                    }
                }
                _ => self.act(a.verb, a.i, a.sign, now),
            };
        }
        if let Some(open) = &mut self.menu {
            let p = open.menu.key(&k);
            return self.picked(p, now);
        }
        match k.code {
            // Between the lines of the input, when it has several.
            KeyCode::Up | KeyCode::Down => {
                let by = if k.code == KeyCode::Up { -1 } else { 1 };
                if self.covered() || !self.editor.step(by, self.typed) {
                    self.scroll(by);
                }
            }
            KeyCode::PageUp => self.scroll(-self.page()),
            KeyCode::PageDown => self.scroll(self.page()),
            // Meant for what is open, not for the turn.
            KeyCode::Esc if self.list.is_some() => self.list = None,
            KeyCode::Esc if self.reading() => self.full = None,
            KeyCode::Esc if self.stays() => {
                self.held_since = None;
                self.new_waits = false;
                self.held.clear();
                return Action::KeepHere;
            }
            KeyCode::Esc if self.busy() => {
                let Target::Chat(id) = self.destination() else {
                    return Action::None;
                };
                self.status = "interrupting…".into();
                return Action::Tell(vec![(id, Request::Interrupt)]);
            }
            KeyCode::Esc => {
                self.status.clear();
                let Some(id) = self.app.last_chat() else {
                    return Action::None;
                };
                self.set_target(Target::Chat(id));
                return Action::Focus(id);
            }
            // Enter alone starts a chat that was only proposed.
            KeyCode::Enter if self.editor.text().trim().is_empty() && k.modifiers.is_empty() => {
                if !self.sending && self.chat().is_some_and(|k| k.nitty.state() == State::Proposed) {
                    return Action::Send(String::new());
                }
            }
            _ => {
                if self.editor.key(k) == EditorAction::Send {
                    let text = self.editor.text();
                    let own = slash::own(&text);
                    if let Some((own @ (Own::Clear | Own::Close | Own::Help), rest)) = own {
                        return self.own(own, rest, now);
                    }
                    // A command of n8s answers no question.
                    if self.typing().is_some() && own.is_none() {
                        // Not taken: what was typed is not lost.
                        if self.current(now).is_none() {
                            return Action::None;
                        }
                        let text = self.editor.take();
                        return self.reply(text, now);
                    }
                    if self.sending {
                        self.entered = Some(super::Entered {
                            text,
                            to: self.destination(),
                            due: false,
                        });
                        self.status = "goes after the line before it, which is still on its way".into();
                        return Action::None;
                    }
                    let again = self.cold_here().is_some();
                    let text = self.editor.take();
                    return if again {
                        Action::Anyway(text)
                    } else {
                        Action::Send(text)
                    };
                }
            }
        }
        Action::None
    }

    /// A command of n8s that this pane does itself.
    fn own(&mut self, own: Own, rest: &str, now: Instant) -> Action {
        if own == Own::Clear && !rest.is_empty() && self.sending {
            self.status = "the line before this one is still on its way".into();
            return Action::None;
        }
        self.editor.take();
        match own {
            Own::Clear if !rest.is_empty() => {
                self.set_target(Target::New { on: None });
                Action::Start(rest.to_string())
            }
            Own::Clear => self.act(Verb::New, 0, false, now),
            Own::Close => self.act(Verb::Close, 0, false, now),
            _ => self.act(Verb::Menu, 0, false, now),
        }
    }

    /// The commands the list shows; none: it is not open.
    pub(super) fn listed(&self) -> Vec<Slash> {
        let line = self.editor.text();
        if self.covered() || !line.starts_with('/') {
            return Vec::new();
        }
        let default = self.editor.default_harness;
        let harness = match self.destination() {
            Target::New { on } => on.unwrap_or(default),
            Target::Chat(id) => self.known.get(&id).and_then(|k| k.nitty.harness()).unwrap_or(default),
        };
        self.suggestions.matching(harness, self.typing().is_some(), &line)
    }

    /// Whether the open list takes the key.
    fn suggests(&mut self, k: &KeyEvent) -> bool {
        if !k.modifiers.is_empty() {
            return false;
        }
        let all = self.listed();
        let Some(at) = all.get(self.suggestions.at(all.len())) else {
            return false;
        };
        match k.code {
            KeyCode::Up => self.suggestions.step(-1, all.len()),
            KeyCode::Down => self.suggestions.step(1, all.len()),
            KeyCode::Tab => self.complete(&at.name),
            KeyCode::Esc => self.suggestions.close(),
            // One chosen with the arrows is sent; else what was typed is.
            KeyCode::Enter if self.suggestions.moved => {
                self.editor.take();
                self.editor.insert(&format!("/{}", at.name));
                return false;
            }
            _ => return false,
        }
        true
    }

    fn complete(&mut self, name: &str) {
        self.editor.take();
        self.editor.insert(&format!("/{name} "));
    }

    pub(super) fn mouse(&mut self, m: MouseEvent, now: Instant) -> Action {
        if self.suggestions.holds(m.column, m.row) {
            let all = self.listed();
            match m.kind {
                MouseEventKind::ScrollUp => self.suggestions.step(-1, all.len()),
                MouseEventKind::ScrollDown => self.suggestions.step(1, all.len()),
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(s) = self.suggestions.click(m.row).and_then(|i| all.get(i)) {
                        self.complete(&s.name);
                    }
                }
                _ => {}
            }
            return Action::None;
        }
        if let Some(open) = &mut self.menu {
            match m.kind {
                MouseEventKind::ScrollUp => open.menu.step(-1),
                MouseEventKind::ScrollDown => open.menu.step(1),
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(p) = open.menu.click(m.column, m.row) {
                        return self.picked(p, now);
                    }
                    self.menu = None;
                }
                _ => {}
            }
            if self.menu.is_some() {
                return Action::None;
            }
        }
        let mapped = self.map.holds(m.column, m.row);
        let counted = self.stats.holds(m.column, m.row);
        match m.kind {
            MouseEventKind::ScrollUp if mapped => self.map.scroll(-WHEEL),
            MouseEventKind::ScrollDown if mapped => self.map.scroll(WHEEL),
            MouseEventKind::ScrollUp if counted => self.stats.scroll(-WHEEL),
            MouseEventKind::ScrollDown if counted => self.stats.scroll(WHEEL),
            MouseEventKind::Down(MouseButton::Left) if mapped || counted => {
                let id = if mapped {
                    self.map.click(m.column, m.row)
                } else {
                    self.stats.click(m.column, m.row)
                };
                let Some(id) = id else {
                    return Action::None;
                };
                (self.full, self.list) = (None, None);
                return self.open(id);
            }
            MouseEventKind::ScrollUp => self.scroll(-WHEEL),
            MouseEventKind::ScrollDown => self.scroll(WHEEL),
            MouseEventKind::Drag(MouseButton::Left) => drop(self.app.drag(m.row)),
            MouseEventKind::Up(_) => self.app.release(),
            MouseEventKind::Down(MouseButton::Left) if self.close_button_at(m.column, m.row).is_some() => {
                return self
                    .close_button_at(m.column, m.row)
                    .map_or(Action::None, Action::Close);
            }
            MouseEventKind::Down(MouseButton::Left) => match self.ask_rows.iter().find(|(y, _)| *y == m.row).cloned() {
                Some((_, AskButton::Answer(answer))) => return self.answer(answer, now),
                Some((_, AskButton::Auto(all))) => return self.auto(all, now),
                Some((_, AskButton::Lasting)) => return self.lasting(now),
                Some((_, AskButton::Switch(choice))) => return self.choose(choice, now),
                Some((_, AskButton::Full)) => self.toggle_full(),
                Some((_, AskButton::List)) => self.toggle_list(),
                Some((_, AskButton::Write(id))) => return self.open(id),
                None if self.list.is_some() => {
                    if let Some((_, key)) = self.list_rows.iter().rfind(|(y, _)| *y == m.row).cloned() {
                        (self.picked, self.list) = (Some(key), None);
                        self.sync(now);
                    }
                }
                // The timeline is not on screen.
                None if self.reading() => {}
                None if self.app.press(m.column, m.row) => {}
                None => return self.click(m.row.saturating_sub(self.band())),
            },
            _ => {}
        }
        Action::None
    }

    pub(super) fn click(&mut self, y: u16) -> Action {
        // A folded line opens at the bottom, a heading stays where it is. But a
        // chat that waits for an answer shows what it asks, at its end.
        let folded = self.app.folded_at(y);
        let Some(mut id) = self.app.click(y) else {
            return Action::None;
        };
        let asks = |id: &NittyId| self.known.get(id).is_some_and(|k| k.doing() == Doing::Asks);
        if !asks(&id)
            && let Some(other) = self.known.keys().find(|o| self.app.flows.together(**o, id) && asks(o))
        {
            id = *other;
        }
        if asks(&id) {
            self.app.go_to(id);
            self.pick(id);
        }
        self.target = Some(Target::Chat(id));
        self.status.clear();
        self.report = None;
        if folded { Action::Open(id) } else { Action::Focus(id) }
    }
}

/// `cargo test …, ls …`.
pub(super) fn told_kinds(kinds: &[String]) -> String {
    kinds.iter().map(|k| format!("`{k} …`")).collect::<Vec<_>>().join(", ")
}
