//! What a key or a click does to the state, and what it asks for (`Action`).

use super::{App, Kind, Spot, What};
use crate::app::rows::Item;
use crate::domain::keys::Verb;
use crate::domain::nitty::NittyId;
use crate::store::topics::Id;
use crate::ui::keys::asked;
use crate::ui::menu::Picked;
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
    /// For the timeline: an answer to what the chats ask, or what only it has.
    Sign(Verb, usize),
    /// The right side gets the keyboard.
    Pane,
    /// Back to the chat and the input the user came from.
    Leave,
    /// The menu, in the timeline when it is there.
    Menu,
    /// The new prompt, in the main area; `other` toggles its harness.
    Compose {
        other: bool,
    },
    /// Moves a chat to the topic named; empty for a new one.
    Move {
        id: NittyId,
        to: String,
    },
    /// Puts back the chats that n8s regrouped last.
    Undo,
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
    /// Hides the pane to a strip, or shows it again.
    Hide(bool),
    /// Opens or closes the statistics, in the map's place.
    Stats,
    /// Reads the texts and opens the filter with this in it.
    Search(String),
    /// Reads the transcripts too, and looks in them for what is typed.
    SearchSaid,
    /// Closes; in the middle of a turn, only when asked twice.
    Close(NittyId),
    Continue(NittyId),
    Detach,
    /// The waiting subject cut stays in this session; a new prompt about to
    /// be split stays one chat.
    KeepHere(Option<NittyId>),
    /// To the harness's own screen of the chat, or back; `now` cuts a running
    /// turn.
    Screen {
        id: Option<NittyId>,
        now: bool,
    },
}

impl App {
    pub(super) fn event(&mut self, e: Event, rows: &[Item], now: Instant) -> Action {
        match e {
            Event::Key(k) => return self.key(k, rows, now),
            // The strip is one button.
            Event::Mouse(m) if self.hidden => {
                if m.kind == MouseEventKind::Down(MouseButton::Left) {
                    return Action::Hide(false);
                }
            }
            Event::Mouse(m) => match m.kind {
                MouseEventKind::Down(MouseButton::Left) => return self.click_at(m.column, m.row, rows),
                MouseEventKind::ScrollDown => return self.wheel(rows, 1),
                MouseEventKind::ScrollUp => return self.wheel(rows, -1),
                _ => {}
            },
            Event::Paste(s) => self.paste(&s, rows),
            // The loop asks tmux which pane has the keyboard.
            Event::FocusGained | Event::FocusLost | Event::Resize(..) => {}
        }
        Action::None
    }

    pub fn key(&mut self, key: KeyEvent, rows: &[Item], now: Instant) -> Action {
        if key.kind == KeyEventKind::Release {
            return Action::None;
        }
        let typing = self
            .input
            .as_ref()
            .is_some_and(|i| i.kind != Kind::Search || !i.text.is_empty());
        if let Some(a) = asked(&self.keys, &key, typing && self.menu.is_none()) {
            if !a.sign {
                self.before = None;
            }
            // The same key closes the menu, another one acts at once.
            if let Some(m) = self.menu.take()
                && a.verb == Verb::Menu
            {
                return self.picked(&m, Picked::Closed, rows, now);
            }
            let named = self.input.is_some() && !self.searching();
            if named && !a.sign && a.verb != Verb::Pane {
                return Action::None;
            }
            return self.act(a, rows, now);
        }
        self.before = None;
        if let Some(mut m) = self.menu.take() {
            let p = m.key(&key);
            if p == Picked::Nothing {
                self.menu = Some(m);
                return Action::None;
            }
            return self.picked(&m, p, rows, now);
        }
        if self.searching() {
            match key.code {
                KeyCode::Esc => {
                    self.end_search();
                    return Action::Leave;
                }
                KeyCode::Down => return self.step(rows, 1),
                KeyCode::Up => return self.step(rows, -1),
                KeyCode::Enter if self.search.on_said => return Action::SearchSaid,
                KeyCode::Enter => {
                    let Some(id) = self.hit() else { return Action::None };
                    self.end_search();
                    self.cursor = Some(id);
                    return Action::Show(id);
                }
                _ => {}
            }
        }
        if let Some(input) = &mut self.input {
            match key.code {
                KeyCode::Esc => {
                    self.input = None;
                    if std::mem::take(&mut self.guest) {
                        return Action::Leave;
                    }
                }
                // An empty move is a new topic, an empty rename the first title.
                KeyCode::Enter => {
                    let input = self.input.take().expect("input");
                    self.give_back = std::mem::take(&mut self.guest);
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
                KeyCode::Char(' ') if input.kind == Kind::Search && input.text.is_empty() => {}
                KeyCode::Char(c) if types(&key) => input.text.push(c),
                _ => return Action::None,
            }
            self.find(rows);
            return Action::None;
        }
        self.status.clear();
        match key.code {
            KeyCode::Enter | KeyCode::Right if self.at_fold.is_some() => {
                self.at_fold.into_iter().for_each(|of| self.toggle_fold(of, rows));
                Action::None
            }
            KeyCode::Down => self.step(rows, 1),
            KeyCode::Up => self.step(rows, -1),
            KeyCode::Enter | KeyCode::Right => self.selected(rows).map_or(Action::None, |s| Action::Show(s.id)),
            KeyCode::Esc => Action::Leave,
            KeyCode::Char('/') if types(&key) => Action::Search(String::new()),
            KeyCode::Char(c) if types(&key) && c != ' ' => Action::Search(c.to_string()),
            _ => Action::None,
        }
    }

    /// Pasted text goes into the input as it is, newlines and all.
    pub fn paste(&mut self, text: &str, rows: &[Item]) {
        if let Some(input) = &mut self.input {
            input.text.push_str(&text.replace("\r\n", "\n").replace('\r', "\n"));
        }
        self.find(rows);
    }

    /// Moves the cursor, among what a filter found too, and shows the nitty it
    /// lands on.
    pub fn step(&mut self, rows: &[Item], by: isize) -> Action {
        if self.searching() {
            // The row for the conversations is above the first hit.
            let above = isize::from(self.search.said_row);
            let last = self.search.hits.len() as isize - 1;
            let now = if self.search.on_said {
                -1
            } else {
                self.search.at as isize
            };
            let to = now.saturating_add(by).min(last).max(-above);
            self.search.on_said = to < 0 && self.search.said_row;
            self.search.at = to.max(0) as usize;
            let shown = |id| rows.iter().any(|r| r.id == id && r.shown);
            return match self.hit() {
                Some(id) if !shown(id) => Action::Preview(id),
                _ => Action::None,
            };
        }
        let list = self.sections(rows).concat().concat();
        // None is selected: the first one is.
        let at = self.position(rows, &list);
        let to = at.map_or(0, |i| i.saturating_add_signed(by).min(list.len().saturating_sub(1)));
        let Some(stop) = list.get(to).filter(|_| at != Some(to)) else {
            return Action::None;
        };
        let k = match &stop.what {
            What::Fold { of, .. } => {
                self.at_fold = Some(*of);
                return Action::None;
            }
            What::Chat(e) => e.k,
        };
        self.at_fold = None;
        self.cursor = Some(rows[k].id);
        if at.is_some() && rows[k].shown {
            Action::None
        } else {
            Action::Preview(rows[k].id)
        }
    }

    fn wheel(&mut self, rows: &[Item], by: isize) -> Action {
        if let Some(m) = &mut self.menu {
            m.step(by);
            return Action::None;
        }
        if self.input.is_some() && !self.searching() {
            return Action::None;
        }
        self.step(rows, by)
    }

    /// A click anywhere: the button that hides the pane, the map's button, the graph, else a row.
    pub(super) fn click_at(&mut self, x: u16, y: u16, rows: &[Item]) -> Action {
        if self.hide.contains((x, y).into()) {
            return Action::Hide(true);
        }
        if let Some(m) = self.menu.take()
            && let Some(p) = m.click(x, y)
        {
            if p == Picked::Nothing {
                self.menu = Some(m);
                return Action::None;
            }
            return self.picked(&m, p, rows, Instant::now());
        }
        if self.button.contains((x, y).into()) {
            Action::Map
        } else if self.graph.contains((x, y).into()) {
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
            Some(Spot::Fold(of)) if self.input.is_none() => {
                self.toggle_fold(of, rows);
                Action::None
            }
            Some(Spot::Said) if self.searching() => Action::SearchSaid,
            Some(Spot::Chat(id)) if (self.input.is_none() || self.searching()) && rows.iter().any(|r| r.id == id) => {
                if self.searching() {
                    self.end_search();
                }
                (self.cursor, self.at_fold) = (Some(id), None);
                Action::Show(id)
            }
            _ => Action::None,
        }
    }
}

/// Whether the key types a character.
fn types(key: &KeyEvent) -> bool {
    !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
}

/// What the text typed to move a chat asks for: `>42` goes under chat 42.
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
