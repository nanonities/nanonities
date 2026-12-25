//! What a key or a click does to the state, and what it asks for (`Action`).

use super::{App, Kind, listed};
use crate::app::headless::CONFIRM;
use crate::app::rows::Item;
use crate::domain::nitty::{NittyId, State};
use crate::store::topics::Id;
use anyhow::Result;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use std::time::Instant;

/// What a key asks for; `perform` does it.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    None,
    /// Shows the nitty in the main area and gives it the keyboard.
    Show(NittyId),
    /// Shows the nitty in the main area; the keyboard stays where it is.
    Preview(NittyId),
    /// An answer to what the chats ask, as a tmux key for the timeline.
    Answer(String),
    /// The new prompt, in the main area; `other` toggles its harness.
    Compose {
        other: bool,
    },
    /// Moves a chat to the topic named; empty for a new one.
    Move {
        id: NittyId,
        to: String,
    },
    /// Moves a chat or a reply under another one; to the top without one.
    MoveUnder {
        id: NittyId,
        parent: Option<NittyId>,
    },
    Rename {
        topic: Id,
        title: String,
    },
    /// Shows or hides the map above the timeline.
    Map,
    /// Opens or closes the statistics, in the map's place.
    Stats,
    /// Reads the texts and opens the search input.
    Search,
    /// Closes; in the middle of a turn, only when asked twice.
    Close(NittyId),
    Continue(NittyId),
    Detach,
    /// The waiting subject cut stays in this session; a new prompt about to
    /// be split stays one chat.
    KeepHere(Option<NittyId>),
    /// To the harness's own screen of the shown chat, or back; `now` cuts a
    /// running turn.
    Screen {
        now: bool,
    },
}

impl App {
    /// Whether this may come from the right side: tmux sends the Alt keys
    /// here from either pane.
    pub(super) fn maybe_from_right(&self, e: &Event) -> bool {
        matches!(e, Event::Key(k) if k.modifiers.contains(KeyModifiers::ALT)) && self.input.is_none()
    }

    pub(super) fn event(&mut self, e: Event, rows: &[Item], now: Instant) -> Action {
        if self.maybe_from_right(&e) {
            self.status.clear();
        }
        match e {
            Event::Key(k) => return self.key(k, rows, now),
            Event::Mouse(m) => match m.kind {
                MouseEventKind::Down(MouseButton::Left) => return self.click_at(m.column, m.row, rows),
                MouseEventKind::ScrollDown if self.input.is_none() => return self.step(rows, 1),
                MouseEventKind::ScrollUp if self.input.is_none() => return self.step(rows, -1),
                _ => {}
            },
            Event::Paste(s) => self.paste(&s),
            Event::FocusGained => self.focused = true,
            Event::FocusLost => self.focused = false,
            Event::Resize(..) => {}
        }
        Action::None
    }

    pub fn key(&mut self, key: KeyEvent, rows: &[Item], now: Instant) -> Action {
        if key.kind == KeyEventKind::Release {
            return Action::None;
        }
        if key.modifiers.contains(KeyModifiers::ALT)
            && let KeyCode::Char(c) = key.code
        {
            // Before the shifted keys: alt+n is an answer, alt+shift+n a new prompt.
            let shift = key.modifiers.contains(KeyModifiers::SHIFT) || c.is_ascii_uppercase();
            if self.input.is_none() && answers(c, shift) {
                self.status.clear();
                let c = if shift { c.to_ascii_uppercase() } else { c };
                return Action::Answer(format!("M-{c}"));
            }
            return self.global(c.to_ascii_lowercase(), rows, now);
        }
        if self.searching() {
            match key.code {
                KeyCode::Esc => {
                    self.end_search();
                    return Action::None;
                }
                KeyCode::Down => {
                    self.search.at = (self.search.at + 1).min(self.search.hits.len().saturating_sub(1));
                    return Action::None;
                }
                KeyCode::Up => {
                    self.search.at = self.search.at.saturating_sub(1);
                    return Action::None;
                }
                KeyCode::Enter => {
                    let Some(id) = self.search.hits.get(self.search.at).map(|h| h.id) else {
                        return Action::None;
                    };
                    self.end_search();
                    self.cursor = Some(id);
                    return Action::Show(id);
                }
                _ => {}
            }
        }
        if let Some(input) = &mut self.input {
            match key.code {
                KeyCode::Esc => self.input = None,
                // An empty move is a new topic, an empty rename the first title.
                KeyCode::Enter => {
                    let input = self.input.take().expect("input");
                    return match input.kind {
                        Kind::Move(id) => {
                            let reply = rows.iter().any(|r| r.id == id && r.parent.is_some());
                            move_typed(id, reply, input.text.trim()).unwrap_or_else(|e| {
                                self.status = e;
                                Action::None
                            })
                        }
                        Kind::Rename(topic) => Action::Rename {
                            topic,
                            title: input.text.trim().to_string(),
                        },
                        Kind::Search => Action::None,
                    };
                }
                KeyCode::Backspace => drop(input.text.pop()),
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => input.text.clear(),
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => input.text.push(c),
                _ => {}
            }
            self.find();
            return Action::None;
        }
        self.status.clear();
        let sel = self.selected(rows).cloned();
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => return self.step(rows, 1),
            KeyCode::Up | KeyCode::Char('k') => return self.step(rows, -1),
            KeyCode::Enter | KeyCode::Right => return sel.map_or(Action::None, |s| Action::Show(s.id)),
            KeyCode::Char('n') => return Action::Compose { other: false },
            KeyCode::Char('m') => {
                if let Some(s) = sel {
                    let label = if s.parent.is_none() {
                        "to topic (empty: new)"
                    } else {
                        "(empty: top level)"
                    };
                    self.input = Some(self.new_input(Kind::Move(s.id), &format!("Move {} {label}", s.id)));
                }
            }
            KeyCode::Char('t') => {
                if let Some((topic, title)) = sel.and_then(|s| s.topic) {
                    let mut input = self.new_input(Kind::Rename(topic), "Rename topic");
                    input.text = title;
                    self.input = Some(input);
                }
            }
            KeyCode::Char('x') => return sel.map_or(Action::None, |s| Action::Close(s.id)),
            KeyCode::Char('c') => match sel {
                Some(s) if s.state == State::Closed && s.has_return => return Action::Continue(s.id),
                Some(s) if s.state == State::Closed => self.status = format!("{} closed without a return", s.id),
                Some(s) => self.status = format!("{} is not closed", s.id),
                None => {}
            },
            KeyCode::Char('/') => return Action::Search,
            KeyCode::Char('q') => return Action::Detach,
            _ => {}
        }
        Action::None
    }

    /// Pasted text goes into the input as it is, newlines and all.
    pub fn paste(&mut self, text: &str) {
        if let Some(input) = &mut self.input {
            input.text.push_str(&text.replace("\r\n", "\n").replace('\r', "\n"));
        }
        self.find();
    }

    /// Alt+Shift+n, x, c, h, s, which tmux sends here from either pane.
    /// Alt+Shift+h toggles the new prompt's harness between pi and claude;
    /// when it is not shown, it opens on the other harness.
    pub(super) fn global(&mut self, c: char, rows: &[Item], now: Instant) -> Action {
        if c == 's' {
            return Action::KeepHere(rows.iter().find(|r| r.shown).map(|r| r.id).or(self.cursor));
        }
        if c == 'r' && self.input.is_none() {
            self.status.clear();
            let again = self.pending_r.take().is_some_and(|at| now.duration_since(at) < CONFIRM);
            return Action::Screen { now: again };
        }
        if c == 'h' && self.input.is_none() {
            self.status.clear();
            return Action::Compose { other: true };
        }
        if self.input.is_some() || !matches!(c, 'n' | 'x' | 'c') {
            return Action::None;
        }
        if let Some(shown) = rows.iter().find(|r| r.shown) {
            self.cursor = Some(shown.id);
        }
        self.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE), rows, now)
    }

    /// Moves the cursor and shows the nitty it lands on.
    pub fn step(&mut self, rows: &[Item], by: isize) -> Action {
        let list = listed(rows);
        // None is selected: the first one is.
        let at = self.position(rows, &list);
        let to = at.map_or(0, |i| i.saturating_add_signed(by).min(list.len().saturating_sub(1)));
        let Some(&k) = list.get(to) else { return Action::None };
        if at == Some(to) {
            return Action::None;
        }
        self.cursor = Some(rows[k].id);
        if at.is_some() && rows[k].shown {
            Action::None
        } else {
            Action::Preview(rows[k].id)
        }
    }

    /// A click anywhere: the map's button, the foot, else a row.
    pub(super) fn click_at(&mut self, x: u16, y: u16, rows: &[Item]) -> Action {
        if self.button.contains((x, y).into()) {
            Action::Map
        } else if self.foot_at.contains((x, y).into()) {
            Action::Stats
        } else {
            self.click(y, rows)
        }
    }

    /// A click on a row: select it and show it.
    pub fn click(&mut self, row: u16, rows: &[Item]) -> Action {
        let Some(i) = row.checked_sub(self.list_top).map(|r| r as usize) else {
            return Action::None;
        };
        match self.lines.get(i).copied().flatten() {
            Some(id) if (self.input.is_none() || self.searching()) && rows.iter().any(|r| r.id == id) => {
                if self.searching() {
                    self.end_search();
                }
                self.cursor = Some(id);
                Action::Show(id)
            }
            _ => Action::None,
        }
    }
}

/// Whether Alt with this key is for the timeline (`home.rs`) whichever pane
/// has the keyboard: it answers what the chats ask, or is
/// alt+m or alt+shift+m.
fn answers(c: char, shift: bool) -> bool {
    match c.to_ascii_lowercase() {
        'a' | 'v' | 'm' => true,
        'y' | 'n' | 'g' | 'o' | 'l' | '1'..='9' => !shift,
        _ => false,
    }
}

/// What the text typed after `m` asks for: `>42` goes under chat 42.
/// Otherwise a chat goes to the topic named, empty for a new one; a reply
/// has no topic of its own, and empty takes it to the top level.
fn move_typed(id: NittyId, reply: bool, text: &str) -> Result<Action, String> {
    if let Some(under) = text.strip_prefix('>') {
        let parent = under
            .trim()
            .parse()
            .map_err(|_| format!("no chat \"{}\": type its number", under.trim()))?;
        return Ok(Action::MoveUnder {
            id,
            parent: Some(parent),
        });
    }
    match (reply, text) {
        (false, _) => Ok(Action::Move {
            id,
            to: text.to_string(),
        }),
        (true, "") => Ok(Action::MoveUnder { id, parent: None }),
        (true, _) => Err(format!("{id} is a reply: >42 puts it under chat 42.")),
    }
}
