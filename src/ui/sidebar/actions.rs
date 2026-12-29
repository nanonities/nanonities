//! What a shortcut, the menu or the right side asks for, whichever chat it is
//! about, and the shortcuts named on the key bar.

use super::input::Action;
use super::tree::{Folds, Stop};
use super::{App, Kind, stops};
use crate::app::headless::CONFIRM;
use crate::app::rows::Item;
use crate::domain::keys::Verb;
use crate::domain::nitty::{NittyId, State};
use crate::ui::keys::{Asked, tip};
use crate::ui::menu::{Item as Entry, Menu, Picked};
use std::time::Instant;

impl App {
    /// Tells the key that stops a line that waits, unless something else is told.
    pub(super) fn tell_waiting(&mut self, says: Option<String>) {
        if !self.is_unread() {
            self.status = says.clone().unwrap_or_default();
        }
        self.waiting = says;
    }

    /// Whether the status line tells what happened. That a line waits is no
    /// news: it may wait for days.
    pub(super) fn is_unread(&self) -> bool {
        !self.status.is_empty() && self.waiting.as_ref() != Some(&self.status)
    }

    /// Does what a shortcut, the menu or the right side asks for.
    pub(super) fn act(&mut self, a: Asked, rows: &[Item], now: Instant) -> Action {
        self.status.clear();
        if a.sign && a.verb == Verb::Pane {
            if let Some(b) = self.before.take() {
                self.origin = b;
            }
            return Action::None;
        }
        let shown = rows.iter().find(|r| r.shown);
        // A hit is not under the lists' cursor until it is acted on.
        let on_chat = matches!(
            a.verb,
            Verb::Close | Verb::Continue | Verb::Screen | Verb::Move | Verb::Rename
        );
        let leaves = matches!(
            a.verb,
            Verb::Pane | Verb::New | Verb::Harness | Verb::Back | Verb::Forward | Verb::Waiting
        );
        if self.searching() && (on_chat || leaves) {
            let hit = self.hit();
            self.end_search();
            if on_chat {
                self.cursor = hit;
            }
        }
        if a.sign && on_chat {
            // Nothing is under it in a new prompt.
            self.cursor = shown.map(|r| r.id);
        } else if a.sign && shown.is_some() {
            self.cursor = shown.map(|r| r.id);
        }
        if a.sign {
            self.at_fold = None;
        } else if on_chat && self.at_fold.is_some() {
            self.status = "closed chats: ↵ shows or hides them".into();
            return Action::None;
        }
        let sel = self.selected(rows).cloned();
        if on_chat && sel.is_none() && a.verb != Verb::Screen {
            self.status = "no chat here".into();
            self.give_back = a.sign && matches!(a.verb, Verb::Move | Verb::Rename);
            return Action::None;
        }
        match (a.verb, sel) {
            (
                Verb::Yes
                | Verb::No
                | Verb::Never
                | Verb::YesChat
                | Verb::YesAll
                | Verb::YesKind
                | Verb::AutoOff
                | Verb::Option
                | Verb::View
                | Verb::List
                | Verb::Mode,
                _,
            ) => return Action::Sign(a.verb, a.i),
            (Verb::Pane, _) => return Action::Pane,
            (Verb::Menu, _) => {
                self.menu_back(a.sign);
                return Action::Menu;
            }
            (Verb::Up, _) => return self.step(rows, -1),
            (Verb::Down, _) => return self.step(rows, 1),
            (Verb::Back, _) => match self.visits.back(shown.map(|r| r.flow)) {
                Some(id) => return Action::Preview(id),
                None => self.status = "no chat before this one".into(),
            },
            (Verb::Forward, _) => match self.visits.forward() {
                Some(id) => return Action::Preview(id),
                None => self.status = "no chat after this one".into(),
            },
            (Verb::Waiting, _) => match self.next_waiting(rows) {
                Some(id) => return Action::Preview(id),
                None => self.status = "no other chat waits for you".into(),
            },
            (Verb::Find, _) => {
                self.guest = a.sign;
                return Action::Search(String::new());
            }
            (Verb::New, _) => return Action::Compose { other: false },
            (Verb::Harness, _) => return Action::Compose { other: true },
            (Verb::Map, _) => return Action::Map,
            (Verb::Stats, _) => return Action::Stats,
            (Verb::Bar, _) => return Action::Hide(!self.hidden),
            (Verb::Undo, _) => return Action::Undo,
            (Verb::Quit, _) => return Action::Detach,
            (Verb::Stay, _) => return Action::KeepHere(self.cursor),
            (Verb::Screen, s) => {
                let again = self.pending_r.take().is_some_and(|at| now.duration_since(at) < CONFIRM);
                return Action::Screen {
                    id: s.map(|s| s.id),
                    now: again,
                };
            }
            (Verb::Close, Some(s)) => return Action::Close(s.id),
            (Verb::Continue, Some(s)) if s.state != State::Closed => self.status = format!("{} is not closed", s.id),
            (Verb::Continue, Some(s)) if s.has_return => return Action::Continue(s.id),
            (Verb::Continue, Some(s)) => self.status = format!("{} closed without a return", s.id),
            (Verb::Move, Some(s)) => {
                let label = if s.parent.is_none() {
                    "to topic (empty: new)"
                } else {
                    "(empty: top level)"
                };
                self.input = Some(self.new_input(Kind::Move(s.id), &format!("Move {} {label}", s.id)));
                self.guest = a.sign;
            }
            (Verb::Rename, Some(s)) => match s.topic {
                Some((topic, title)) => {
                    let mut input = self.new_input(Kind::Rename(topic), "Rename topic");
                    input.text = title;
                    self.input = Some(input);
                    self.guest = a.sign;
                }
                None => {
                    self.status = format!("{} has no topic", s.id);
                    self.give_back = a.sign;
                }
            },
            (Verb::Close | Verb::Continue | Verb::Move | Verb::Rename, None) => {}
        }
        Action::None
    }

    /// The next conversation that waits for the user, after the shown one.
    pub(super) fn next_waiting(&self, rows: &[Item]) -> Option<NittyId> {
        let list = stops(rows, Folds::All);
        let list: Vec<_> = list.iter().filter_map(Stop::entry).collect();
        let here = list.iter().position(|e| e.shown(rows));
        let from = here.map_or(0, |i| i + 1);
        (0..list.len())
            .map(|i| (from + i) % list.len())
            .filter(|i| Some(*i) != here)
            .filter_map(|i| list[i].voice(rows))
            .find(|r| matches!(r.mark(), "!" | "◆"))
            .map(|r| r.id)
    }

    /// The menu as this pane shows it; `back`: the right side asked for it.
    pub(super) fn menu_back(&mut self, back: bool) {
        let first = if self.waits {
            vec![Entry::new(&self.keys, Verb::Stay)]
        } else {
            Vec::new()
        };
        self.menu = Some(Menu::new(&self.keys, first, back));
    }

    /// What a key or a click in the menu came to. A choice acts on the chat
    /// shown.
    pub(super) fn picked(&mut self, m: &Menu, p: Picked, rows: &[Item], now: Instant) -> Action {
        match p {
            Picked::Nothing => Action::None,
            Picked::Closed if m.back => Action::Leave,
            Picked::Closed => Action::None,
            // From the right side, this one is the other pane.
            Picked::Do(Verb::Pane, _) if m.back => Action::None,
            Picked::Do(Verb::Pane, _) => Action::Pane,
            Picked::Do(verb, i) => {
                let action = self.act(Asked { verb, i, sign: true }, rows, now);
                let typed = matches!(action, Action::Search(_)) || self.input.is_some();
                self.guest &= m.back;
                self.give_back = m.back && !typed;
                action
            }
        }
    }

    /// The keys useful now, for the key bar.
    pub(super) fn tips(&self) -> Vec<String> {
        let own = |all: &[&str]| all.iter().map(|t| Some(t.to_string())).collect::<Vec<_>>();
        let t = |v, what: &str| tip(&self.keys, v, what);
        let mut out;
        if self.menu.is_some() {
            out = own(&["↑↓ choose", "↵ do it", "esc back"]);
        } else if self.searching() {
            let enter = if self.search.on_said { "↵ search" } else { "↵ open" };
            out = own(&["↑↓ choose", enter, "esc back"]);
            out.push(t(Verb::Close, "close"));
        } else if self.input.is_some() {
            out = own(&["↵ ok", "esc cancel"]);
        } else {
            out = own(&["↑↓ choose", "↵ open", "esc back", "a letter filters"]);
            out.extend([t(Verb::Close, "close"), t(Verb::Menu, "all keys")]);
        }
        out.into_iter().flatten().collect()
    }
}
