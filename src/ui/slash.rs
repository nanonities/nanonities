//! The list of slash commands over the input while one is typed: n8s's own
//! (`domain/slash.rs`) and those the harness said it has.

use crate::domain::harness::Harness;
use crate::domain::slash::{self, Slash};
use crate::domain::text::visible;
use crate::harness::commands;
use crate::store::Store;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

/// The most commands on screen.
const ROWS: usize = 8;
/// The widest column of names.
const NAMES: usize = 32;

#[derive(Default)]
pub(crate) struct Suggestions {
    pi: Vec<Slash>,
    claude: Vec<Slash>,
    codex: Vec<Slash>,
    chosen: usize,
    /// It was chosen with the arrows.
    pub(crate) moved: bool,
    /// Closed with esc, until another command is begun.
    closed: bool,
    /// As last drawn: where it is, and the first one shown.
    area: Rect,
    top: usize,
}

impl Suggestions {
    /// What the harnesses have now, when `line` asks for it.
    pub(crate) fn load(&mut self, store: &Store, line: &str) {
        if line.starts_with('/') {
            self.pi = commands::load(store, Harness::Pi);
            self.claude = commands::load(store, Harness::Claude);
            self.codex = commands::load(store, Harness::Codex);
        }
    }

    pub(crate) fn matching(&self, harness: Harness, own_only: bool, line: &str) -> Vec<Slash> {
        if self.closed {
            return Vec::new();
        }
        let theirs = match harness {
            Harness::Pi => &self.pi,
            Harness::Claude => &self.claude,
            Harness::Codex => &self.codex,
        };
        slash::matching(slash::all(theirs, own_only), line)
    }

    /// The input holds another text now.
    pub(crate) fn typed(&mut self, line: &str) {
        (self.chosen, self.moved) = (0, false);
        self.closed &= line.starts_with('/');
    }

    pub(crate) fn close(&mut self) {
        self.closed = true;
    }

    /// The chosen one of `len`: the list may have become shorter.
    pub(crate) fn at(&self, len: usize) -> usize {
        self.chosen.min(len.saturating_sub(1))
    }

    /// From the last to the first, and back.
    pub(crate) fn step(&mut self, by: isize, len: usize) {
        if len > 0 {
            self.chosen = (self.at(len) as isize + by).rem_euclid(len as isize) as usize;
            self.moved = true;
        }
    }

    pub(crate) fn holds(&self, x: u16, y: u16) -> bool {
        self.area.contains((x, y).into())
    }

    /// The one on this row of the screen.
    pub(crate) fn click(&self, y: u16) -> Option<usize> {
        let row = y.checked_sub(self.area.y + 1)?;
        Some(self.top + usize::from(row))
    }

    /// At the lower end of `over`, as high as it needs.
    pub(crate) fn draw(&mut self, f: &mut Frame, over: Rect, all: &[Slash]) {
        let rows = all.len().min(ROWS).min(usize::from(over.height).saturating_sub(1));
        if rows == 0 {
            self.area = Rect::default();
            return;
        }
        let height = rows as u16 + 1;
        self.area = Rect {
            y: over.bottom() - height,
            height,
            ..over
        };
        let at = self.at(all.len());
        self.top = (at + 1).saturating_sub(rows);
        let width = usize::from(over.width);
        let shown = &all[self.top..self.top + rows];
        let name = |s: &Slash| -> String {
            let hint = if s.hint.is_empty() {
                String::new()
            } else {
                format!(" {}", s.hint)
            };
            visible(&format!("/{}{hint}", s.name)).take(NAMES).collect()
        };
        let wide = all.iter().map(|s| name(s).chars().count()).max().unwrap_or(0);
        let title = format!("── commands · {} of {} ", at + 1, all.len());
        let mut lines = vec![Line::from(format!("{title:─<width$}")).cyan()];
        for (i, s) in shown.iter().enumerate() {
            let mark = if s.screen { "needs its own screen" } else { "" };
            let mark = match (mark, s.what.is_empty()) {
                ("", _) => String::new(),
                (m, true) => m.to_string(),
                (m, false) => format!("{m} · "),
            };
            // The rest is cut at the edge.
            let what: String = visible(s.what.lines().next().unwrap_or_default()).collect();
            let line = Line::from(vec![
                Span::raw(format!(" {:<wide$}  ", name(s))).cyan(),
                Span::raw(mark).yellow(),
                Span::raw(what),
            ]);
            lines.push(if self.top + i == at { line.reversed() } else { line });
        }
        f.render_widget(Clear, self.area);
        f.render_widget(Paragraph::new(lines), self.area);
    }
}
