//! What a key or a click does to the state, and what it asks for (`Act`).

use super::Home;
use super::asks::offered;
use crate::app::target::Target;
use crate::domain::activity::Doing;
use crate::domain::nitty::{NittyId, State};
use crate::harness::drive::Request;
use crate::harness::driver::Answer;
use crate::ui::compose::Action;
use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use std::time::Instant;

const WHEEL: isize = 3;

/// What a key or a click asks for.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Act {
    None,
    Send(String),
    /// For the chats' drivers.
    Tell(Vec<(NittyId, Request)>),
    /// These kinds of command are approved for good, and this ask with them.
    Approve(Vec<String>, NittyId, Request),
    /// The input's target becomes this chat, and the keyboard goes there.
    Aim(NittyId),
    /// The same for a chat the user opens: the time is kept, and with it the
    /// chat's place at the bottom.
    Open(NittyId),
    /// As [`Act::Aim`]; the keyboard stays where it is.
    Step(NittyId),
    /// Turns auto mode on or off.
    Mode,
    /// Shows or hides the map.
    Map,
    /// A `✕`: closes the chat.
    Close(NittyId),
}

impl Act {
    /// The chat that becomes the input's target.
    pub(super) fn chosen(&self) -> Option<NittyId> {
        match self {
            Act::Aim(id) | Act::Open(id) | Act::Step(id) => Some(*id),
            _ => None,
        }
    }
}

/// What a click on a line above the input does.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Hit {
    Answer(Answer),
    /// Yes to all until the turn ends; in every running chat, if `true`.
    Auto(bool),
    /// Yes to this kind of command from now on.
    Lasting,
    /// Opens or closes the full text.
    Full,
    /// Opens or closes the list of what waits.
    List,
    /// The input writes to the chat that asks.
    Write(NittyId),
}

impl Home {
    pub(super) fn event(&mut self, e: Event, now: Instant) -> Act {
        match e {
            Event::Key(k) => return self.key(k, now),
            Event::Mouse(m) => return self.mouse(m, now),
            Event::Paste(s) => self.editor.insert(&s),
            Event::FocusGained => self.editor.focused = true,
            Event::FocusLost => self.editor.focused = false,
            Event::Resize(..) => {}
        }
        Act::None
    }

    /// A chat is chosen with a click: its conversation goes to the bottom.
    pub(super) fn open(&mut self, id: NittyId) -> Act {
        self.app.touch(id);
        self.set(Target::Chat(id));
        Act::Open(id)
    }

    /// The chat whose `✕` is there, on its heading or on the input box.
    pub(super) fn cross(&self, x: u16, y: u16) -> Option<NittyId> {
        let boxed = self.cross.filter(|(at, _)| at.contains((x, y).into())).map(|c| c.1);
        // Under the full text, the timeline's headings are not on screen.
        boxed.or_else(|| {
            self.app
                .cross(x, y.checked_sub(self.band())?)
                .filter(|_| !self.covered())
        })
    }

    /// Alt+Shift+↑/↓: to the chat above or below, as the timeline has them.
    /// It stays in its place, or each step would go back and forth between
    /// the same two.
    pub(super) fn step(&mut self, by: isize) -> Act {
        let at = if let Target::Chat(id) = self.aim() {
            Some(id)
        } else {
            None
        };
        let Some(id) = self.app.neighbour(at, by) else {
            return Act::None;
        };
        self.set(Target::Chat(id));
        Act::Step(id)
    }

    pub(super) fn answer(&mut self, answer: Answer, now: Instant) -> Act {
        let Some(key) = self.current(now) else { return Act::None };
        let (chat, id) = (key.0, key.1.clone());
        self.settle(key, now);
        Act::Tell(vec![(chat, Request::Answer { id, answer })])
    }

    /// Yes to all that this chat asks until its turn ends, or that every
    /// chat running now does. The one on screen gets its yes too, even if it is
    /// always asked: it was asked. The next such one is asked again.
    pub(super) fn auto(&mut self, all: bool, now: Instant) -> Act {
        if self.permission().is_none() {
            return Act::None;
        }
        let Some(key) = self.current(now) else { return Act::None };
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
        Act::Tell(out)
    }

    /// Ends every auto-yes.
    fn auto_off(&mut self) -> Act {
        let on: Vec<_> = self
            .known
            .iter()
            .filter(|(_, k)| k.auto())
            .map(|(id, _)| (*id, Request::Auto(false)))
            .collect();
        if on.is_empty() {
            return Act::None;
        }
        self.status = "auto-yes is off".into();
        Act::Tell(on)
    }

    /// Yes to this kind of command, in every chat, from now on.
    fn lasting(&mut self, now: Instant) -> Act {
        let Some((_, a)) = self.permission() else {
            return Act::None;
        };
        let kinds = offered(a).to_vec();
        if kinds.is_empty() {
            self.status = "this one cannot be approved for good: alt+y or alt+n".into();
            return Act::None;
        }
        let Some(key) = self.current(now) else { return Act::None };
        let (chat, id) = (key.0, key.1.clone());
        self.settle(key, now);
        self.status = format!(
            "approved in every chat: {} (n8s approvals lists them)",
            told_kinds(&kinds)
        );
        Act::Approve(
            kinds,
            chat,
            Request::Answer {
                id,
                answer: Answer::Allow,
            },
        )
    }

    /// A reply to the model's question on screen; the last one sends them.
    pub(super) fn reply(&mut self, text: String, now: Instant) -> Act {
        if self.current(now).is_none() {
            return Act::None;
        }
        let Some(count) = self.ask().map(|(_, a)| a.questions.len()) else {
            return Act::None;
        };
        let Some((_, _, replies)) = &mut self.asked else {
            return Act::None;
        };
        replies.push(text);
        if replies.len() < count {
            return Act::None;
        }
        let replies = std::mem::take(replies);
        self.answer(Answer::Replies(replies), now)
    }

    pub(super) fn key(&mut self, k: KeyEvent, now: Instant) -> Act {
        if k.kind == KeyEventKind::Release {
            return Act::None;
        }
        self.report = None;
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let permission = self.permission().is_some();
        match k.code {
            KeyCode::Char('y') if alt && permission => return self.answer(Answer::Allow, now),
            KeyCode::Char(c @ ('a' | 'A')) if alt => {
                return self.auto(c == 'A' || k.modifiers.contains(KeyModifiers::SHIFT), now);
            }
            KeyCode::Char('g') if alt => return self.lasting(now),
            KeyCode::Char('o') if alt => return self.auto_off(),
            KeyCode::Char('m' | 'M')
                if alt && (k.code == KeyCode::Char('M') || k.modifiers.contains(KeyModifiers::SHIFT)) =>
            {
                return Act::Map;
            }
            KeyCode::Char('m') if alt => return Act::Mode,
            KeyCode::Char('l') if alt => self.toggle_list(),
            KeyCode::Char('n') if alt && self.ask().is_some() => return self.answer(Answer::Deny, now),
            KeyCode::Char('v' | 'V') if alt && permission => self.toggle_full(),
            KeyCode::Char(c @ '1'..='9') if alt => {
                let i = c as usize - '1' as usize;
                let label = self.question().and_then(|q| q.options.get(i)).map(|o| o.0.clone());
                return label.map_or(Act::None, |l| self.reply(l, now));
            }
            KeyCode::Up | KeyCode::Down if alt && k.modifiers.contains(KeyModifiers::SHIFT) => {
                return self.step(if k.code == KeyCode::Up { -1 } else { 1 });
            }
            KeyCode::Up => self.scroll(-1),
            KeyCode::Down => self.scroll(1),
            KeyCode::PageUp => self.scroll(-self.page()),
            KeyCode::PageDown => self.scroll(self.page()),
            // Meant for what is open, not for the turn.
            KeyCode::Esc if self.list.is_some() => self.list = None,
            KeyCode::Esc if self.reading() => self.full = None,
            KeyCode::Esc if self.busy() => {
                let Target::Chat(id) = self.aim() else { return Act::None };
                self.status = "interrupting…".into();
                return Act::Tell(vec![(id, Request::Interrupt)]);
            }
            KeyCode::Esc => {
                self.status.clear();
                let Some(id) = self.app.last_chat() else {
                    return Act::None;
                };
                self.set(Target::Chat(id));
                return Act::Aim(id);
            }
            // Only a new chat chooses its harness.
            KeyCode::Char('h' | 'H') if alt => {
                if let Target::New { other } = self.aim() {
                    self.target = Some(Target::New { other: !other });
                }
            }
            // Enter alone starts a chat that was only proposed.
            KeyCode::Enter if self.editor.text().trim().is_empty() && !alt => {
                if !self.sending && self.chat().is_some_and(|k| k.nitty.state() == State::Proposed) {
                    return Act::Send(String::new());
                }
            }
            _ => {
                if self.editor.key(k) == Action::Send {
                    // `/feedback` answers no question.
                    if self.typing().is_some() && crate::app::feedback::command(&self.editor.text()).is_none() {
                        // Not taken: what was typed is not lost.
                        if self.current(now).is_none() {
                            return Act::None;
                        }
                        let text = self.editor.take();
                        return self.reply(text, now);
                    }
                    if self.sending {
                        self.status = "the line before this one is still on its way".into();
                        return Act::None;
                    }
                    return Act::Send(self.editor.take());
                }
            }
        }
        Act::None
    }

    pub(super) fn mouse(&mut self, m: MouseEvent, now: Instant) -> Act {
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
                    return Act::None;
                };
                (self.full, self.list) = (None, None);
                return self.open(id);
            }
            MouseEventKind::ScrollUp => self.scroll(-WHEEL),
            MouseEventKind::ScrollDown => self.scroll(WHEEL),
            MouseEventKind::Drag(MouseButton::Left) => drop(self.app.drag(m.row)),
            MouseEventKind::Up(_) => self.app.release(),
            MouseEventKind::Down(MouseButton::Left) if self.cross(m.column, m.row).is_some() => {
                return self.cross(m.column, m.row).map_or(Act::None, Act::Close);
            }
            MouseEventKind::Down(MouseButton::Left) => match self.ask_rows.iter().find(|(y, _)| *y == m.row).cloned() {
                Some((_, Hit::Answer(answer))) => return self.answer(answer, now),
                Some((_, Hit::Auto(all))) => return self.auto(all, now),
                Some((_, Hit::Lasting)) => return self.lasting(now),
                Some((_, Hit::Full)) => self.toggle_full(),
                Some((_, Hit::List)) => self.toggle_list(),
                Some((_, Hit::Write(id))) => return self.open(id),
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
        Act::None
    }

    pub(super) fn click(&mut self, y: u16) -> Act {
        // A folded line opens at the bottom, a heading stays where it is. But a
        // chat that waits for an answer shows what it asks, at its end.
        let folded = self.app.folded_at(y);
        let Some(mut id) = self.app.click(y) else {
            return Act::None;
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
        if folded { Act::Open(id) } else { Act::Aim(id) }
    }
}

/// `cargo test …, ls …`.
pub(super) fn told_kinds(kinds: &[String]) -> String {
    kinds.iter().map(|k| format!("`{k} …`")).collect::<Vec<_>>().join(", ")
}
