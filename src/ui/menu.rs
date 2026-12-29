//! The `?` menu: every action, with its shortcut, chosen with `↑↓` and `↵`.
//!
//! What a chat waits for comes first. The items are those of the moment it
//! opened: a choice never moves under the cursor.

use crate::domain::keys::{Keys, Verb};
use crate::domain::text::truncate;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind};
use ratatui::layout::Rect;
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

/// What is always there, in groups.
const GROUPS: [&[Verb]; 3] = [
    &[
        Verb::New,
        Verb::Close,
        Verb::Continue,
        Verb::Harness,
        Verb::Screen,
        Verb::Move,
        Verb::Rename,
        Verb::Undo,
    ],
    &[
        Verb::Pane,
        Verb::Up,
        Verb::Down,
        Verb::Back,
        Verb::Forward,
        Verb::Waiting,
        Verb::Find,
    ],
    &[Verb::Mode, Verb::Map, Verb::Stats, Verb::Bar, Verb::Quit],
];

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub verb: Verb,
    /// Which answer, of [`Verb::Option`].
    pub i: usize,
    says: String,
    key: String,
}

impl Item {
    pub fn new(keys: &Keys, verb: Verb) -> Item {
        Item {
            verb,
            i: 0,
            says: verb.says().into(),
            key: keys.key(verb).unwrap_or_default(),
        }
    }

    /// One of the answers to the model's question.
    pub fn option(keys: &Keys, i: usize, says: &str) -> Item {
        Item {
            verb: Verb::Option,
            i,
            says: says.into(),
            key: keys.option(i).unwrap_or_default(),
        }
    }
}

/// What a key or a click came to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Picked {
    Nothing,
    /// It closes with nothing chosen.
    Closed,
    Do(Verb, usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Menu {
    /// None is a blank line between two groups.
    items: Vec<Option<Item>>,
    at: usize,
    /// The first line shown, and where and how many were last drawn.
    top: usize,
    area: Rect,
    /// It was opened from the other pane: leaving it goes back there.
    pub back: bool,
}

impl Menu {
    /// `first`: what the chats wait for, and what only the moment allows.
    pub fn new(keys: &Keys, first: Vec<Item>, back: bool) -> Menu {
        let mut items: Vec<Option<Item>> = Vec::new();
        let rest = GROUPS
            .iter()
            .map(|g| g.iter().map(|v| Item::new(keys, *v)).collect::<Vec<_>>());
        for group in std::iter::once(first).chain(rest).filter(|g| !g.is_empty()) {
            if !items.is_empty() {
                items.push(None);
            }
            items.extend(group.into_iter().map(Some));
        }
        Menu {
            items,
            at: 0,
            top: 0,
            area: Rect::default(),
            back,
        }
    }

    pub fn step(&mut self, by: isize) {
        let mut to = self.at;
        while let Some(next) = to.checked_add_signed(by.signum()).filter(|i| *i < self.items.len()) {
            to = next;
            if self.items[to].is_some() {
                self.at = to;
                return;
            }
        }
    }

    fn pick(&self, at: usize) -> Picked {
        match self.items.get(at) {
            Some(Some(i)) => Picked::Do(i.verb, i.i),
            _ => Picked::Nothing,
        }
    }

    pub fn key(&mut self, k: &KeyEvent) -> Picked {
        if k.kind == KeyEventKind::Release {
            return Picked::Nothing;
        }
        match k.code {
            KeyCode::Up => self.step(-1),
            KeyCode::Down => self.step(1),
            KeyCode::Enter => return self.pick(self.at),
            KeyCode::Esc => return Picked::Closed,
            _ => {}
        }
        Picked::Nothing
    }

    /// A click; none outside of the menu.
    pub fn click(&self, x: u16, y: u16) -> Option<Picked> {
        self.area
            .contains((x, y).into())
            .then(|| self.pick(self.top + usize::from(y - self.area.y)))
    }

    pub fn draw(&mut self, f: &mut Frame, area: Rect) {
        self.area = area;
        let height = usize::from(area.height);
        self.top = self.top.max((self.at + 1).saturating_sub(height)).min(self.at);
        self.top = self.top.min(self.items.len().saturating_sub(height));
        let width = usize::from(area.width);
        let wide = |s: &str| Span::raw(s.to_string()).width();
        // The keys in a column of their own, near the words in a wide pane.
        let shown = self.items.iter().flatten();
        let keys = shown.clone().map(|i| wide(&i.key)).max().unwrap_or(0);
        let says = shown.map(|i| wide(&i.says)).max().unwrap_or(0);
        let says = says.min(width.saturating_sub(keys + 4));
        let lines: Vec<Line> = self
            .items
            .iter()
            .enumerate()
            .skip(self.top)
            .take(height)
            .map(|(n, item)| {
                let Some(i) = item else { return Line::default() };
                let here = n == self.at;
                let text = truncate(&i.says, says);
                let pad = " ".repeat(says.saturating_sub(wide(&text)) + 2);
                let line = Line::from(vec![
                    Span::raw(if here { "› " } else { "  " }),
                    Span::raw(text + &pad),
                    if here {
                        Span::raw(i.key.clone())
                    } else {
                        i.key.clone().cyan()
                    },
                ]);
                if here {
                    line.style(Style::default().reversed())
                } else {
                    line
                }
            })
            .collect();
        f.render_widget(Paragraph::new(lines), area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyModifiers;

    fn press(m: &mut Menu, code: KeyCode) -> Picked {
        m.key(&KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn everything_is_there_and_answers_come_first() {
        let keys = Keys::default();
        let first = vec![Item::new(&keys, Verb::Yes), Item::option(&keys, 2, "a third one")];
        let mut m = Menu::new(&keys, first, false);
        assert_eq!(press(&mut m, KeyCode::Up), Picked::Nothing);
        assert_eq!(press(&mut m, KeyCode::Enter), Picked::Do(Verb::Yes, 0));
        press(&mut m, KeyCode::Down);
        assert_eq!(press(&mut m, KeyCode::Enter), Picked::Do(Verb::Option, 2));
        press(&mut m, KeyCode::Down);
        assert_eq!(
            press(&mut m, KeyCode::Enter),
            Picked::Do(Verb::New, 0),
            "over the blank line"
        );
        assert_eq!(press(&mut m, KeyCode::Esc), Picked::Closed);

        // In the narrow left pane, scrolled to the end, and clicked.
        let mut term = Terminal::new(TestBackend::new(30, 8)).unwrap();
        let mut shown = |m: &mut Menu| {
            term.draw(|f| m.draw(f, f.area())).unwrap();
            let b = term.backend().buffer().clone();
            (0..8)
                .map(|y| (0..30).map(|x| b[(x, y)].symbol()).collect::<String>())
                .collect::<Vec<_>>()
        };
        let s = shown(&mut m);
        assert!(s[0].contains("yes, this time") && s[0].contains("alt+y"), "{s:?}");
        assert!(s[1].contains("alt+3") && s[3].contains("ctrl+n"), "{s:?}");
        assert_eq!(m.click(3, 1), Some(Picked::Do(Verb::Option, 2)));
        assert_eq!(m.click(3, 2), Some(Picked::Nothing));
        assert_eq!(m.click(3, 9), None);
        for _ in 0..40 {
            press(&mut m, KeyCode::Down);
        }
        assert_eq!(press(&mut m, KeyCode::Enter), Picked::Do(Verb::Quit, 0));
        let s = shown(&mut m);
        assert!(s[7].contains("leave n8s"), "{s:?}");
        assert_eq!(m.click(0, 7), Some(Picked::Do(Verb::Quit, 0)));
    }
}
