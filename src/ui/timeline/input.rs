//! What a key, a click or the scroll bar does to the state.

use super::layout::Kind;
use super::{App, CLOSE_WIDTH};
use crate::domain::nitty::NittyId;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// What a key asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    None,
    /// The keyboard goes to the main area.
    Main,
    /// The same, and this is typed there.
    Type(char),
}

impl App {
    /// The chat whose heading's `✕` is there.
    pub(crate) fn close_button_at(&self, x: u16, y: u16) -> Option<NittyId> {
        let row = self
            .rows
            .get(self.top + usize::from(y))
            .filter(|_| usize::from(y) < self.height)?;
        let from = self.width.checked_sub(usize::from(CLOSE_WIDTH))?;
        (self.accordion && row.kind == Kind::Divider && (from..self.width).contains(&usize::from(x)))
            .then_some(row.conv)
    }

    /// Whether the folded line of a conversation is there.
    pub(crate) fn folded_at(&self, y: u16) -> bool {
        usize::from(y) < self.height
            && self
                .rows
                .get(self.top + usize::from(y))
                .is_some_and(|r| r.kind == Kind::Folded)
    }

    /// The chat to give the keyboard to, if the click was on its divider or
    /// its folded line. In the accordion every other chat folds. A folded line
    /// opens at the bottom, where the view follows it; a heading stays under
    /// the mouse if it can.
    pub fn click(&mut self, y: u16) -> Option<NittyId> {
        let at = self.top + usize::from(y);
        let row = self.rows.get(at).filter(|_| usize::from(y) < self.height)?;
        let (id, conv, kind) = (row.key.0, row.conv, row.kind);
        match kind {
            Kind::Divider | Kind::Asks | Kind::Folded => {
                if kind == Kind::Folded {
                    self.touch(conv);
                    self.fold_all_but(Some(conv));
                    self.follow = true;
                } else if self.accordion && self.open.len() > 1 {
                    let first = |a: &App| a.rows.iter().position(|r| r.conv == conv).unwrap_or(0);
                    let into = at - first(self);
                    self.fold_all_but(Some(conv));
                    self.top = (first(self) + into).saturating_sub(usize::from(y)).min(self.end());
                    self.follow = self.top >= self.end();
                }
                // The heading is the conversation's: where its next line goes.
                return Some(if kind == Kind::Asks { id } else { conv });
            }
            Kind::Live => {
                if !self.unfolded.remove(&id) {
                    self.unfolded.insert(id);
                }
                self.layout(self.width);
            }
            Kind::Steps | Kind::Task => {
                let (key, top) = (row.key, self.top);
                let opened = if kind == Kind::Task {
                    &mut self.tasks
                } else {
                    &mut self.steps
                };
                if !opened.remove(&key) {
                    opened.insert(key);
                }
                self.layout(self.width);
                // Only what is under the click moved.
                self.top = top.min(self.end());
                self.follow = self.top == self.end();
            }
            Kind::Body => {}
        }
        None
    }

    /// A press on the scroll bar; false when it was elsewhere. On the thumb
    /// it only takes hold; beside it, the thumb comes there first.
    pub(crate) fn press(&mut self, x: u16, y: u16) -> bool {
        if self.end() == 0 || !self.bar.contains((x, y).into()) {
            return false;
        }
        let (row, height, rows) = (usize::from(y - self.bar.y), self.height, self.rows.len());
        // The thumb's first and last row, rounded as ratatui does.
        let place = |line: usize| (line * height + rows / 2) / rows;
        let first = place(self.top).min(height - 1);
        if !(first..place(self.top + height).max(first + 1)).contains(&row) {
            self.jump((row * rows / height).saturating_sub(height / 2), row);
        }
        self.grab = Some((y, self.top));
        true
    }

    /// The mouse moved with the bar held; false when it is not.
    pub(crate) fn drag(&mut self, y: u16) -> bool {
        let Some((from, top)) = self.grab else { return false };
        let by = (y as isize - from as isize) * self.rows.len() as isize / self.height.max(1) as isize;
        self.jump(top.saturating_add_signed(by), usize::from(y.saturating_sub(self.bar.y)));
        true
    }

    pub(crate) fn release(&mut self) {
        self.grab = None;
    }

    /// Puts `top` there; the ends of the bar are the ends of the scroll.
    fn jump(&mut self, top: usize, row: usize) {
        let top = match row {
            0 => 0,
            r if r + 1 >= self.height => self.end(),
            _ => top,
        };
        self.top = top.min(self.end());
        self.follow = self.top == self.end();
    }

    /// Scrolls, or goes to the main area.
    pub(super) fn key(&mut self, k: KeyEvent) -> Action {
        let page = self.height.saturating_sub(2) as isize;
        match k.code {
            _ if k.kind == KeyEventKind::Release => {}
            KeyCode::Up => self.scroll(-1),
            KeyCode::Down => self.scroll(1),
            KeyCode::PageUp => self.scroll(-page),
            KeyCode::PageDown => self.scroll(page),
            KeyCode::Home => self.scroll(isize::MIN + 1),
            KeyCode::End => self.follow = true,
            KeyCode::Esc | KeyCode::Enter => return Action::Main,
            KeyCode::Char(c) if !k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                return Action::Type(c);
            }
            _ => {}
        }
        Action::None
    }
}
