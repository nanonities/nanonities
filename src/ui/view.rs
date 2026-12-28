//! `n8s view`: every chat's prompts, read-only.
//!
//! A column of collapsed prompts, one per nitty, flat as in Slack, each
//! indented by its depth (at most 3 steps, then `↳N`). Enter opens one in
//! place: it moves flush left at full width under a breadcrumb line
//! (`# topic › 4 › 9 › 17`) and shows every prompt and reply of its
//! session, tool calls folded to one line. Esc or `←` folds it back. One
//! thread is open at a time. Nothing is sent to any session yet.

use crate::domain::entry::Entry;
use crate::domain::nitty::NittyId;
use crate::domain::nitty::{Nitty, State};
use crate::harness::thread;
use crate::store::Store;
use crate::store::topics::Topics;
use anyhow::Result;
use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: NittyId,
    pub level: usize,
    pub title: String,
    pub closed: bool,
    /// The topic's title, then the ids below it down to this nitty.
    pub crumb: String,
    /// The title of the topic it is in, on the topic's first row only:
    /// a heading is drawn above it.
    pub heading: Option<String>,
}

/// A row's indent: a topic's heading is `# `; at most 3 steps below it,
/// deeper rows also carry `↳N`, N the depth.
fn indent(level: usize) -> String {
    match level {
        1 => "# ".to_string(),
        l if l <= 4 => "  ".repeat(l - 1),
        l => format!("      ↳{l} "),
    }
}

/// Tree order, oldest first, as a conversation reads. With `topics`,
/// top-level nitties are grouped by topic, oldest topic first, and the
/// breadcrumb starts at the topic.
pub fn rows(all: &[Nitty], topics: Option<&Topics>) -> Vec<Row> {
    let top_of = |n: &Nitty| n.ancestors.first().copied().unwrap_or(n.id);
    let topic_of = |n: &Nitty| {
        topics.and_then(|ch| {
            let top = top_of(n);
            ch.list
                .iter()
                .position(|c| c.nitties.contains(&top))
                .map(|k| (k, &ch.list[k]))
        })
    };
    let mut sorted: Vec<&Nitty> = all.iter().collect();
    sorted.sort_by_key(|n| {
        // A topic's nitties together, in the order they joined it.
        let group = topic_of(n).map_or((1, 0, top_of(n)), |(k, c)| {
            (
                0,
                k,
                NittyId(c.nitties.iter().position(|t| *t == top_of(n)).unwrap_or(0) as u32),
            )
        });
        (group, [n.ancestors.as_slice(), &[n.id]].concat())
    });
    let mut last: Option<&crate::store::topics::Id> = None;
    sorted
        .iter()
        .map(|n| {
            let in_topic = topic_of(n);
            let (mut crumb, heading) = match in_topic {
                Some((_, c)) => {
                    let title = Topics::title(c, all);
                    let first = last != Some(&c.id);
                    last = Some(&c.id);
                    let mut crumb = format!("# {title}");
                    for id in n.ancestors.iter().copied().chain([n.id]) {
                        crumb.push_str(&format!(" › {id}"));
                    }
                    (crumb, first.then_some(title))
                }
                None => {
                    last = None;
                    let topic = top_of(n);
                    let title = all
                        .iter()
                        .find(|c| c.id == topic)
                        .map_or(String::new(), |c| c.title.clone());
                    (format!("# {title}"), None)
                }
            };
            if in_topic.is_none() {
                for id in n
                    .ancestors
                    .iter()
                    .skip(1)
                    .copied()
                    .chain((!n.ancestors.is_empty()).then_some(n.id))
                {
                    crumb.push_str(&format!(" › {id}"));
                }
            }
            let level = n.level() + usize::from(in_topic.is_some());
            Row {
                id: n.id,
                level,
                title: n.title.clone(),
                closed: n.state() == State::Closed,
                crumb,
                heading,
            }
        })
        .collect()
}

#[derive(Debug, Default)]
pub struct App {
    pub cursor: usize,
    /// The open thread, and its first line on screen.
    pub open: Option<NittyId>,
    pub scroll: usize,
    /// Scroll to the end at the next draw.
    pub to_end: bool,
    pub quit: bool,
}

impl App {
    pub fn key(&mut self, key: KeyEvent, rows: &[Row], page: usize) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        if self.open.is_some() {
            match key.code {
                KeyCode::Esc | KeyCode::Left | KeyCode::Char('h') => self.open = None,
                KeyCode::Down | KeyCode::Char('j') => self.scroll += 1,
                KeyCode::Up | KeyCode::Char('k') => self.scroll = self.scroll.saturating_sub(1),
                KeyCode::PageDown | KeyCode::Char(' ') => self.scroll += page,
                KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(page),
                KeyCode::Char('g') => self.scroll = 0,
                KeyCode::Char('G') => self.to_end = true,
                KeyCode::Char('q') => self.quit = true,
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.cursor = (self.cursor + 1).min(rows.len().saturating_sub(1)),
            KeyCode::Up | KeyCode::Char('k') => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => {
                if let Some(r) = rows.get(self.cursor) {
                    self.open = Some(r.id);
                    self.to_end = true;
                }
            }
            KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
            _ => {}
        }
    }
}

/// Wraps `text` to `width` columns, by characters, keeping its lines.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for line in text.lines() {
        let chars: Vec<char> = line.chars().collect();
        if chars.is_empty() {
            out.push(String::new());
        }
        for chunk in chars.chunks(width) {
            out.push(chunk.iter().collect());
        }
    }
    out
}

/// The open thread as screen lines.
pub fn thread_lines(entries: &[Entry], width: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for e in entries {
        match e {
            Entry::User(t) => {
                out.push(Line::from(""));
                for l in wrap(t, width.saturating_sub(2)) {
                    out.push(Line::from(vec![Span::raw("› ").dark_gray(), Span::raw(l).bold()]));
                }
            }
            Entry::Assistant(t) => {
                out.push(Line::from(""));
                out.extend(wrap(t, width).into_iter().map(Line::from));
            }
            Entry::Tool(t) => {
                let t: String = t.chars().take(width.saturating_sub(2)).collect();
                out.push(Line::from(format!("⚙ {t}")).dark_gray());
            }
        }
    }
    out
}

pub fn draw(f: &mut Frame, app: &mut App, rows: &[Row], thread: &[Entry]) {
    let area = f.area();
    let [body, keys] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);
    let hint = Style::default().dark_gray();
    let Some(open) = app.open.and_then(|id| rows.iter().find(|r| r.id == id)) else {
        let height = body.height as usize;
        let mut all: Vec<Line> = Vec::new();
        let mut at = 0;
        for (i, r) in rows.iter().enumerate() {
            if let Some(h) = &r.heading {
                all.push(Line::from(format!("# {h}")).bold());
            }
            let mut style = if r.closed {
                Style::default().dark_gray()
            } else {
                Style::default()
            };
            if i == app.cursor {
                style = style.reversed();
                at = all.len();
            }
            all.push(Line::from(Span::styled(
                format!("{}{}", indent(r.level), r.title),
                style,
            )));
        }
        let top = at.saturating_sub(height.saturating_sub(1));
        let lines: Vec<Line> = all.into_iter().skip(top).take(height).collect();
        f.render_widget(Paragraph::new(lines), body);
        f.render_widget(
            Paragraph::new("↑↓ move   ↵/→ open the thread   q quit").style(hint),
            keys,
        );
        return;
    };
    let [crumb, text] = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(body);
    f.render_widget(Paragraph::new(open.crumb.clone()).bold(), crumb);
    let lines = thread_lines(thread, text.width as usize);
    let last = lines.len().saturating_sub(text.height as usize);
    if app.to_end {
        app.scroll = last;
        app.to_end = false;
    }
    app.scroll = app.scroll.min(last);
    let shown: Vec<Line> = lines.into_iter().skip(app.scroll).take(text.height as usize).collect();
    f.render_widget(Paragraph::new(shown), text);
    f.render_widget(
        Paragraph::new("↑↓ scroll   esc/← fold back   g/G top/end   q quit").style(hint),
        keys,
    );
}

pub fn run(store: &Store, join_above: f32) -> Result<()> {
    let mut terminal = ratatui::init();
    let result = (|| -> Result<()> {
        let mut app = App::default();
        let mut loaded: Option<Instant> = None;
        let (mut rows, mut thread) = (Vec::new(), Vec::new());
        while !app.quit {
            if loaded.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
                let all = store.all()?;
                let topics =
                    crate::store::topics::sync(store, &all, join_above, crate::store::embedding::FOR_A_SCREEN).ok();
                rows = self::rows(&all, topics.as_ref());
                thread = app
                    .open
                    .and_then(|id| all.iter().find(|n| n.id == id))
                    .map(|n| thread::of(&store.root, n))
                    .unwrap_or_default();
                loaded = Some(Instant::now());
            }
            terminal.draw(|f| draw(f, &mut app, &rows, &thread))?;
            if event::poll(Duration::from_millis(200))?
                && let Event::Key(k) = event::read()?
            {
                let was = app.open;
                let page = terminal.size()?.height.saturating_sub(3) as usize;
                app.key(k, &rows, page);
                if app.open != was {
                    loaded = None;
                }
            }
        }
        Ok(())
    })();
    ratatui::restore();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, ratatui::crossterm::event::KeyModifiers::NONE)
    }

    #[test]
    fn a_thread_opens_flush_left_under_its_breadcrumb_and_folds_back() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        store.create(None, "topic", "").unwrap();
        store.create(Some(NittyId(1)), "message", "").unwrap();
        for p in 2..=5 {
            store
                .create(Some(NittyId(p)), &format!("reply {}", p + 1), "the seed")
                .unwrap();
        }
        let rows = rows(&store.all().unwrap(), None);
        assert_eq!(
            rows.iter().map(|r| r.id).collect::<Vec<_>>(),
            [NittyId(1), NittyId(2), NittyId(3), NittyId(4), NittyId(5), NittyId(6)]
        );
        assert_eq!(rows[0].crumb, "# topic");
        assert_eq!(rows[5].crumb, "# topic › 2 › 3 › 4 › 5 › 6");

        let mut app = App {
            cursor: 5,
            ..App::default()
        };
        let mut term = Terminal::new(TestBackend::new(40, 8)).unwrap();
        term.draw(|f| draw(f, &mut app, &rows, &[])).unwrap();
        let line = |t: &Terminal<TestBackend>, y: u16| {
            (0..40)
                .map(|x| t.backend().buffer()[(x, y)].symbol().to_string())
                .collect::<String>()
        };
        assert!(line(&term, 5).starts_with("      ↳6 reply 6"), "{:?}", line(&term, 5));

        app.key(key(KeyCode::Enter), &rows, 5);
        assert_eq!(app.open, Some(NittyId(6)));
        let entries = [
            Entry::User("the seed".into()),
            Entry::Tool("Bash: Build it".into()),
            Entry::Assistant("Done.".into()),
        ];
        term.draw(|f| draw(f, &mut app, &rows, &entries)).unwrap();
        assert_eq!(line(&term, 0).trim_end(), "# topic › 2 › 3 › 4 › 5 › 6");
        let all: String = (1..7).map(|y| line(&term, y)).collect::<Vec<_>>().join("\n");
        assert!(
            all.contains("› the seed") && all.contains("⚙ Bash: Build it") && all.contains("Done."),
            "{all}"
        );
        app.key(key(KeyCode::Esc), &rows, 5);
        assert_eq!((app.open, app.cursor, app.quit), (None, 5, false));
    }

    #[test]
    fn long_lines_wrap() {
        assert_eq!(wrap("abcdef\n\nxy", 4), ["abcd", "ef", "", "xy"]);
    }

    #[test]
    fn topics_head_their_nitties_and_start_the_breadcrumb() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        store.create(None, "rust parser", "").unwrap();
        store.create(None, "pasta", "").unwrap();
        store.create(None, "rust lexer", "").unwrap();
        store.create(Some(NittyId(1)), "errors", "").unwrap();
        let list = vec![
            crate::store::topics::Topic {
                id: crate::store::topics::Id::Local(1),
                title: None,
                nitties: vec![NittyId(1), NittyId(3)],
            },
            crate::store::topics::Topic {
                id: crate::store::topics::Id::Local(2),
                title: Some("Food".into()),
                nitties: vec![NittyId(2)],
            },
        ];
        let ch = Topics { list };
        let rows = rows(&store.all().unwrap(), Some(&ch));
        assert_eq!(
            rows.iter().map(|r| r.id).collect::<Vec<_>>(),
            [NittyId(1), NittyId(4), NittyId(3), NittyId(2)]
        );
        assert_eq!(
            rows.iter().map(|r| r.heading.as_deref()).collect::<Vec<_>>(),
            [Some("rust parser"), None, None, Some("Food")]
        );
        assert_eq!(rows[1].crumb, "# rust parser › 1 › 4");
        assert_eq!(rows[3].crumb, "# Food › 2");

        let mut app = App {
            cursor: 3,
            ..App::default()
        };
        let mut term = Terminal::new(TestBackend::new(30, 8)).unwrap();
        term.draw(|f| draw(f, &mut app, &rows, &[])).unwrap();
        let line = |y: u16| {
            (0..30)
                .map(|x| term.backend().buffer()[(x, y)].symbol().to_string())
                .collect::<String>()
        };
        assert_eq!(line(0).trim_end(), "# rust parser");
        assert_eq!(line(1).trim_end(), "  rust parser");
        assert_eq!(line(2).trim_end(), "    errors");
        assert_eq!(line(4).trim_end(), "# Food");
        assert_eq!(line(5).trim_end(), "  pasta");
    }
}
