//! What a key, a click or the scroll bar does to the state.

use super::layout::Kind;
use super::{App, CROSS_WIDTH};
use crate::app::ctx::Ctx;
use crate::domain::nitty::NittyId;
use anyhow::Result;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

impl App {
    /// The chat whose heading's `✕` is there.
    pub(crate) fn cross(&self, x: u16, y: u16) -> Option<NittyId> {
        let row = self
            .rows
            .get(self.top + usize::from(y))
            .filter(|_| usize::from(y) < self.height)?;
        let from = self.width.checked_sub(usize::from(CROSS_WIDTH))?;
        (self.accordion && row.kind == Kind::Divider && (from..self.width).contains(&usize::from(x)))
            .then_some(row.key.0)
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
        let (id, kind) = (row.key.0, row.kind);
        match kind {
            Kind::Divider | Kind::Asks | Kind::Folded => {
                if kind == Kind::Folded {
                    self.touch(id);
                    self.fold_all_but(Some(id));
                    self.follow = true;
                } else if self.accordion && self.open.len() > 1 {
                    let first = |a: &App| a.rows.iter().position(|r| a.flows.together(r.key.0, id)).unwrap_or(0);
                    let into = at - first(self);
                    self.fold_all_but(Some(id));
                    self.top = (first(self) + into).saturating_sub(usize::from(y)).min(self.end());
                    self.follow = self.top >= self.end();
                }
                // The heading is the conversation's: where its next line goes.
                if kind == Kind::Divider {
                    return self.merged(id).map(|m| m.0);
                }
                return Some(id);
            }
            Kind::Live => {
                if !self.unfolded.remove(&id) {
                    self.unfolded.insert(id);
                }
                self.layout(self.width);
            }
            Kind::Steps => {
                let (key, top) = (row.key, self.top);
                if !self.steps.remove(&key) {
                    self.steps.insert(key);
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
}

/// What a key does here: scrolls, or goes to the main area.
pub(super) fn key(ctx: &Ctx, app: &mut App, k: KeyEvent) -> Result<()> {
    let page = app.height.saturating_sub(2) as isize;
    match k.code {
        KeyCode::Up => app.scroll(-1),
        KeyCode::Down => app.scroll(1),
        KeyCode::PageUp => app.scroll(-page),
        KeyCode::PageDown => app.scroll(page),
        KeyCode::Home => app.scroll(isize::MIN + 1),
        KeyCode::End => app.follow = true,
        KeyCode::Esc | KeyCode::Enter => to_main(ctx, |_| Ok(()))?,
        KeyCode::Char(c) if !k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
            to_main(ctx, |main| ctx.tmux.literal(main, &c.to_string()))?;
        }
        _ => {}
    }
    Ok(())
}

/// Gives the keyboard to the main area, then `then` with its pane.
pub(super) fn to_main(ctx: &Ctx, then: impl Fn(&str) -> Result<()>) -> Result<()> {
    if let Some(ws) = ctx.tmux.workspace()? {
        ctx.tmux.select(&ws.main)?;
        then(&ws.main)?;
    }
    Ok(())
}
