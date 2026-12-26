//! Writing a new prompt: what the main area shows when no chat does.
//!
//! `n8s pane` without an id runs this. Enter starts a chat from what was
//! typed and shows it here instead. Showing a chat ends this pane, so the
//! text is kept in `.nanonities/draft` until it is sent.

use crate::app::ctx::Ctx;
use crate::app::run;
use crate::app::submit;
use crate::app::target::Target;
use crate::domain::harness::Harness;
use crate::domain::keys::{Keys, Verb};
use crate::domain::slash::{self, Own};
use crate::store::Store;
use crate::store::selected;
use crate::ui::keys::{Bar, Fresh, asked, pass, tip};
use anyhow::{Result, bail};
use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

/// The prompt not sent yet, under `.nanonities/`.
pub const DRAFT: &str = "draft";
/// How long the pane waits for a key before it draws again.
const REDRAW: Duration = Duration::from_millis(100);

fn draft_path(store: &Store) -> PathBuf {
    store.dir().join(DRAFT)
}

#[derive(Debug, Clone, PartialEq)]
pub enum EditorAction {
    None,
    /// Starts a chat with the text.
    Send,
    /// Back to the selected chat; the draft stays.
    Leave,
}

#[derive(Debug, Default)]
pub struct Editor {
    text: Vec<char>,
    /// Where the next character goes.
    at: usize,
    pub(crate) default_harness: Harness,
    /// The other harness was chosen.
    other: bool,
    error: String,
    pub(crate) focused: bool,
}

/// One line of the input on screen: its characters, each with its place in
/// the text, and the places the cursor has in it.
struct Row {
    cells: Vec<(char, usize)>,
    start: usize,
    end: usize,
}

impl Editor {
    pub fn new(text: &str, default_harness: Harness, other: bool) -> Editor {
        let text: Vec<char> = text.chars().collect();
        Editor {
            at: text.len(),
            text,
            default_harness,
            other,
            ..Editor::default()
        }
    }

    pub fn text(&self) -> String {
        self.text.iter().collect()
    }

    /// The harness Enter starts, and the one it can switch to.
    fn harnesses(&self) -> (Harness, Harness) {
        let default = self.default_harness;
        let second = default.other();
        if self.other {
            (second, default)
        } else {
            (default, second)
        }
    }

    /// The harness to ask for: none for the configured default.
    fn chosen(&self) -> Option<Harness> {
        self.other.then(|| self.harnesses().0)
    }

    /// The text, taken out of the input.
    pub(crate) fn take(&mut self) -> String {
        self.at = 0;
        std::mem::take(&mut self.text).into_iter().collect()
    }

    /// Puts back a text that could not be sent, before what is there.
    pub(crate) fn restore(&mut self, text: &str) {
        let now = self.take();
        self.insert(text);
        if !now.is_empty() {
            self.insert("\n");
            self.insert(&now);
        }
    }

    /// The text in lines of `width`, broken at spaces where there is one. The
    /// cursor takes no part: moving it breaks no line elsewhere.
    fn rows(&self, width: usize) -> Vec<Row> {
        let width = width.max(1);
        let mut out = Vec::new();
        let mut start = 0;
        loop {
            let end = self.text[start..]
                .iter()
                .position(|c| *c == '\n')
                .map_or(self.text.len(), |i| start + i);
            let mut rest: Vec<(char, usize)> = Vec::new();
            for (i, c) in self.text.iter().enumerate().take(end).skip(start) {
                match *c {
                    '\t' => rest.extend([(' ', i); 4]),
                    c => rest.push((c, i)),
                }
            }
            let mut from = start;
            while rest.len() > width {
                let space = rest[..=width].iter().rposition(|c| self.text[c.1] == ' ');
                let (last, next) = match space {
                    Some(i) if i > 0 => (rest[i].1, i + 1),
                    // Not in the middle of a tab.
                    _ => {
                        let i = (1..=width).rev().find(|i| rest[*i].1 != rest[i - 1].1).unwrap_or(4);
                        let i = i.min(rest.len());
                        (rest[i - 1].1, i)
                    }
                };
                let after = rest.split_off(next);
                if space.is_some_and(|i| i > 0) {
                    rest.pop();
                }
                out.push(Row {
                    cells: std::mem::replace(&mut rest, after),
                    start: from,
                    end: last,
                });
                from = last + 1;
            }
            out.push(Row {
                cells: rest,
                start: from,
                end,
            });
            if end == self.text.len() {
                return out;
            }
            start = end + 1;
        }
    }

    /// The cursor's row, and its column there.
    fn place(&self, rows: &[Row]) -> (usize, usize) {
        let row = rows
            .iter()
            .position(|r| (r.start..=r.end).contains(&self.at))
            .unwrap_or(0);
        (row, rows[row].cells.iter().filter(|c| c.1 < self.at).count())
    }

    /// The text in lines of `width`, and the cursor's row, whose line is one
    /// longer.
    pub(crate) fn lines(&self, width: usize) -> (Vec<String>, usize) {
        let rows = self.rows(width);
        let (row, column) = self.place(&rows);
        let mut lines: Vec<String> = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            let mut line: Vec<char> = r.cells.iter().map(|c| c.0).collect();
            if i == row {
                line.insert(column, '▏');
            }
            lines.push(line.into_iter().collect());
        }
        (lines, row)
    }

    /// To the line above or below, in the same column. False when the text has
    /// one line only: the key is for something else then.
    pub(crate) fn step(&mut self, by: isize, width: usize) -> bool {
        let rows = self.rows(width);
        let (row, column) = self.place(&rows);
        if let Some(to) = row.checked_add_signed(by).and_then(|r| rows.get(r)) {
            self.at = to.cells.get(column).map_or(to.end, |c| c.1);
        }
        rows.len() > 1
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub(crate) fn insert(&mut self, text: &str) {
        let new: Vec<char> = text.replace("\r\n", "\n").replace('\r', "\n").chars().collect();
        let n = new.len();
        self.text.splice(self.at..self.at, new);
        self.at += n;
    }

    /// Where the word before the cursor starts.
    fn word_start(&self) -> usize {
        let mut i = self.at;
        while i > 0 && self.text[i - 1].is_whitespace() {
            i -= 1;
        }
        while i > 0 && !self.text[i - 1].is_whitespace() {
            i -= 1;
        }
        i
    }

    pub fn key(&mut self, key: KeyEvent) -> EditorAction {
        if key.kind == KeyEventKind::Release {
            return EditorAction::None;
        }
        self.error.clear();
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Enter if alt || ctrl || key.modifiers.contains(KeyModifiers::SHIFT) => self.insert("\n"),
            KeyCode::Char('j') if ctrl => self.insert("\n"),
            KeyCode::Enter if self.text().trim().is_empty() => {}
            KeyCode::Enter => return EditorAction::Send,
            KeyCode::Esc => return EditorAction::Leave,
            KeyCode::Left => self.at = self.at.saturating_sub(1),
            KeyCode::Right => self.at = (self.at + 1).min(self.text.len()),
            KeyCode::Home => self.at = 0,
            KeyCode::End => self.at = self.text.len(),
            KeyCode::Char('a') if ctrl => self.at = 0,
            KeyCode::Char('e') if ctrl => self.at = self.text.len(),
            KeyCode::Char('u') if ctrl => {
                self.text.clear();
                self.at = 0;
            }
            KeyCode::Char('w') if ctrl => {
                let from = self.word_start();
                self.text.drain(from..self.at);
                self.at = from;
            }
            KeyCode::Backspace if self.at > 0 => {
                self.at -= 1;
                self.text.remove(self.at);
            }
            KeyCode::Delete if self.at < self.text.len() => drop(self.text.remove(self.at)),
            KeyCode::Char(c) if !ctrl && !alt => self.insert(&c.to_string()),
            _ => {}
        }
        EditorAction::None
    }
}

pub fn draw(f: &mut Frame, ed: &Editor, keys: &Keys) {
    let area = f.area();
    let (lines, row) = ed.lines(usize::from(area.width.saturating_sub(6)));
    let most = area.height.saturating_sub(4).max(3);
    let height = u16::try_from(lines.len() + 2).unwrap_or(most).min(most);
    let [input, help, error] =
        Layout::vertical([Constraint::Length(height), Constraint::Length(2), Constraint::Min(0)]).areas(area);

    let (now, other) = ed.harnesses();
    let room = usize::from(height.saturating_sub(2));
    // The cursor's line stays in view.
    let skip = (row + 1).saturating_sub(room);
    let body: Vec<Line> = lines
        .into_iter()
        .enumerate()
        .skip(skip)
        .take(room)
        .map(|(i, l)| Line::from(format!(" {} {l}", if i == 0 { ">" } else { " " })))
        .collect();
    let edge = if ed.focused {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().dark_gray()
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(edge)
        .title_bottom(format!(" New prompt · {now} "));
    f.render_widget(Paragraph::new(body).block(block), input);
    let hint = vec![
        Line::from(format!("  ↵ start {now}   alt+↵ new line   esc back to the chat")),
        Line::from(format!("  {}: {other} instead", keys.label(Verb::Harness))),
    ];
    f.render_widget(Paragraph::new(hint).dark_gray(), help);
    if !ed.error.is_empty() {
        f.render_widget(
            Paragraph::new(ed.error.clone()).wrap(Wrap { trim: true }).yellow(),
            error,
        );
    }
}

/// Starts a chat from the text and shows it, which ends this pane. Returns
/// only when tmux has not ended it yet, or when the text holds several
/// subjects: then the sidebar opens their chats a second later.
fn send(ctx: &Ctx, ed: &mut Editor) -> Result<()> {
    let text = ed.text();
    let target = Target::New { other: ed.other };
    let done = match slash::own(&text) {
        // It is a new chat already.
        Some((Own::Clear, rest)) => {
            let rest = rest.to_string();
            ed.take();
            ed.insert(&rest);
            fs::write(draft_path(&ctx.store), rest)?;
            return Ok(());
        }
        Some((Own::Close, _)) => bail!("no chat to close here"),
        Some((Own::Help, _)) => pass(ctx, Verb::Menu, 0).map(|()| true)?,
        _ => submit::popup(ctx, target, &text)?,
    };
    if done {
        let _ = fs::remove_file(draft_path(&ctx.store));
        ed.take();
        return Ok(());
    }
    let mut kept = false;
    let sent = crate::app::shift::new_prompt(ctx, &text, ed.chosen(), || {
        // Sending it again would make a second chat.
        let _ = fs::remove_file(draft_path(&ctx.store));
        kept = true;
    });
    if kept {
        ed.take();
    }
    if sent?.is_none() {
        ed.error = "several subjects: each opens a chat; esc keeps one chat".into();
    }
    Ok(())
}

/// Shows the chat selected in the sidebar, if there is one.
fn leave(ctx: &Ctx) -> Result<()> {
    let id = fs::read_to_string(selected::selected_path(&ctx.store))
        .ok()
        .and_then(|s| s.trim().parse().ok());
    match id {
        Some(id) => run::show(ctx, id, true).map(drop),
        None => Ok(()),
    }
}

/// Does what a shortcut asks for: here, or in the left pane.
fn act(ctx: &Ctx, ed: &mut Editor, verb: Verb, i: usize) -> Result<()> {
    match verb {
        Verb::Harness => {
            ed.other = !ed.other;
            Ok(())
        }
        // It is here already.
        Verb::New => Ok(()),
        _ => pass(ctx, verb, i),
    }
}

/// The pane's loop.
pub fn run(ctx: &Ctx, other: bool) -> Result<()> {
    let draft = fs::read_to_string(draft_path(&ctx.store)).unwrap_or_default();
    let default = ctx.default_harness().unwrap_or_default();
    let mut ed = Editor::new(&draft, default, other);
    ed.focused = ctx.tmux.this_pane_active().unwrap_or(true);
    let mut terminal = ratatui::init();
    let _ = execute!(std::io::stdout(), event::EnableFocusChange, event::EnableBracketedPaste);
    let mut fresh = Fresh::default();
    let mut bar = Bar::default();
    loop {
        if let Some(wrong) = fresh.read(ctx) {
            ed.error = wrong;
        }
        let keys = &fresh.keys;
        let tips = [
            (Verb::Pane, "left pane"),
            (Verb::Find, "find"),
            (Verb::Harness, "harness"),
        ];
        let menu = tip(keys, Verb::Menu, "all keys").filter(|_| ed.is_empty());
        let tips = tips.iter().filter_map(|(v, what)| tip(keys, *v, what)).chain(menu);
        bar.show(ctx, &tips.collect::<Vec<_>>());
        terminal.draw(|f| draw(f, &ed, keys))?;
        // Never wait for a key without redrawing: this pane starts in a hidden
        // window and moves to the smaller main area right away, and crossterm
        // misses a resize that comes before its first poll. The first draw
        // would stay garbled until the next key; a redraw checks the size.
        if !event::poll(REDRAW)? {
            continue;
        }
        let before = ed.text();
        let width = usize::from(terminal.size()?.width.saturating_sub(6));
        let action = match event::read()? {
            Event::Key(k) if let Some(a) = asked(keys, &k, !ed.is_empty()) => {
                ed.error.clear();
                if let Err(e) = act(ctx, &mut ed, a.verb, a.i) {
                    ed.error = format!("{e:#}");
                }
                EditorAction::None
            }
            Event::Key(k) if k.code == KeyCode::Up && k.kind != KeyEventKind::Release => {
                ed.step(-1, width);
                EditorAction::None
            }
            Event::Key(k) if k.code == KeyCode::Down && k.kind != KeyEventKind::Release => {
                ed.step(1, width);
                EditorAction::None
            }
            // A prompt that is about to be split stays one chat.
            Event::Key(k) if k.code == KeyCode::Esc && crate::app::shift::new_waits(&ctx.store) => {
                if let Err(e) = pass(ctx, Verb::Stay, 0) {
                    ed.error = format!("{e:#}");
                }
                EditorAction::None
            }
            Event::Key(k) => ed.key(k),
            Event::Paste(s) => {
                ed.insert(&s);
                EditorAction::None
            }
            Event::FocusGained => {
                ed.focused = true;
                EditorAction::None
            }
            Event::FocusLost => {
                ed.focused = false;
                EditorAction::None
            }
            _ => EditorAction::None,
        };
        let done = match action {
            EditorAction::None if ed.text() != before => {
                fs::write(draft_path(&ctx.store), ed.text()).map_err(Into::into)
            }
            EditorAction::None => Ok(()),
            EditorAction::Send => send(ctx, &mut ed),
            EditorAction::Leave => leave(ctx),
        };
        if let Err(e) = done {
            ed.error = format!("{e:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn press(ed: &mut Editor, code: KeyCode, m: KeyModifiers) -> EditorAction {
        ed.key(KeyEvent::new(code, m))
    }

    #[test]
    fn edits_at_the_cursor_and_sends() {
        let mut ed = Editor::new("", Harness::Pi, false);
        assert_eq!(
            press(&mut ed, KeyCode::Enter, KeyModifiers::NONE),
            EditorAction::None,
            "nothing to send"
        );
        ed.insert("hello wrld\r\nmore");
        for _ in 0..8 {
            press(&mut ed, KeyCode::Left, KeyModifiers::NONE);
        }
        press(&mut ed, KeyCode::Char('o'), KeyModifiers::NONE);
        assert_eq!(ed.text(), "hello world\nmore");
        press(&mut ed, KeyCode::End, KeyModifiers::NONE);
        press(&mut ed, KeyCode::Char('w'), KeyModifiers::CONTROL);
        press(&mut ed, KeyCode::Backspace, KeyModifiers::NONE);
        press(&mut ed, KeyCode::Enter, KeyModifiers::ALT);
        press(&mut ed, KeyCode::Char('x'), KeyModifiers::NONE);
        assert_eq!(ed.text(), "hello world\nx");
        assert_eq!(press(&mut ed, KeyCode::Enter, KeyModifiers::NONE), EditorAction::Send);
        assert_eq!(press(&mut ed, KeyCode::Esc, KeyModifiers::NONE), EditorAction::Leave);
        assert_eq!(ed.text(), "hello world\nx", "leaving keeps the text");
    }

    #[test]
    fn the_harness_is_the_configured_one_or_the_other() {
        for (other, chosen) in [(true, Some(Harness::Claude)), (false, None)] {
            assert_eq!(Editor::new("", Harness::Pi, other).chosen(), chosen);
        }
        assert_eq!(Editor::new("", Harness::Claude, true).chosen(), Some(Harness::Pi));
    }

    #[test]
    fn up_and_down_walk_the_lines_and_never_get_stuck() {
        let mut ed = Editor::new("one line only", Harness::Pi, false);
        assert!(!ed.step(-1, 20) && !ed.step(1, 20));
        // Broken at a space, in a long word, at a tab, and at newlines.
        let mut ed = Editor::new("aaa bbb ccc\nabcdefghijklmnop\n\n\tx\nend", Harness::Pi, false);
        let mut seen = Vec::new();
        for _ in 0..12 {
            let (lines, row) = ed.lines(8);
            assert!(lines.iter().all(|l| l.chars().count() <= 9), "{lines:?}");
            seen.push(row);
            assert!(ed.step(-1, 8));
        }
        assert_eq!(seen[..8], [6, 5, 4, 3, 2, 1, 0, 0]);
        for want in 1..=6 {
            ed.step(1, 8);
            assert_eq!(ed.lines(8).1, want);
        }
        // The same column, or the end of a shorter line.
        let mut ed = Editor::new("abcdef\nab\nabcdef", Harness::Pi, false);
        ed.step(-1, 20);
        assert_eq!(ed.lines(20).0[1], "ab▏");
        ed.step(-1, 20);
        assert_eq!(ed.lines(20).0[0], "ab▏cdef");
    }

    #[test]
    fn a_long_prompt_keeps_the_cursor_in_view() {
        let mut ed = Editor::new(&"line\n".repeat(30), Harness::Pi, false);
        ed.insert("the end");
        let mut term = Terminal::new(TestBackend::new(60, 12)).unwrap();
        let mut shown = |ed: &Editor| {
            term.draw(|f| draw(f, ed, &Keys::default())).unwrap();
            term.backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect::<String>()
        };
        let s = shown(&ed);
        assert!(
            s.contains("New prompt · pi") && s.contains("the end▏") && s.contains("start pi"),
            "{s}"
        );
        press(&mut ed, KeyCode::Home, KeyModifiers::NONE);
        assert!(shown(&ed).contains("> ▏line"));
    }
}
