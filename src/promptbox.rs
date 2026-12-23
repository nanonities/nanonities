//! The prompt box: a pane across the top of the workspace showing the full
//! prompt of the selected chat.
//!
//! The sidebar writes the selected nitty's id to `.nanonities/selected` and
//! sizes the pane to the prompt, up to a third of the window; `n8s
//! prompt-box`, which runs in the pane, draws it and scrolls it.

use crate::nitty::{Nitty, Store};
use crate::run::Ctx;
use crate::topics::Topics;
use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, MouseEventKind};
use ratatui::crossterm::execute;
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Paragraph};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The selected nitty's id, under `.nanonities/`.
pub const SELECTED: &str = "selected";
/// The box's height with nothing to show: the borders and one line.
pub const MIN_HEIGHT: u16 = 3;

pub fn selected_path(store: &Store) -> PathBuf {
    store.dir().join(SELECTED)
}

/// What the user wrote to start a chat: its seed, without the header a
/// subject cut or a split puts before the line.
pub fn prompt_of(n: &Nitty) -> &str {
    if n.seed.starts_with("New subject, from nitty ")
        && let Some((_, line)) = n.seed.split_once("\n\n")
    {
        return line;
    }
    if let Some(line) = n.seed.strip_prefix(crate::split::NOTE) {
        return line.trim_start();
    }
    &n.seed
}

/// `text` in lines of at most `width` characters, broken at spaces where
/// there is one.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for line in text.split('\n') {
        let mut rest: Vec<char> = line.replace('\t', "    ").chars().collect();
        while rest.len() > width {
            let (end, next) = match rest[..=width].iter().rposition(|c| *c == ' ') {
                Some(i) if i > 0 => (i, i + 1),
                _ => (width, width),
            };
            out.push(rest[..end].iter().collect());
            rest.drain(..next);
        }
        out.push(rest.into_iter().collect());
    }
    out
}

/// The rows the box takes for `text` in a window of this size: all of it,
/// up to a third of the height.
pub fn height_for(text: &str, width: u16, window_height: u16) -> u16 {
    let inner = usize::from(width.saturating_sub(4));
    let lines = if text.is_empty() { 1 } else { wrap(text, inner).len() };
    let most = (window_height / 3).max(MIN_HEIGHT);
    u16::try_from(lines + 2).unwrap_or(most).clamp(MIN_HEIGHT, most)
}

/// The sidebar's side: what the box was last told.
#[derive(Debug, Default)]
pub struct Shown {
    id: Option<Option<u32>>,
}

impl Shown {
    /// Checks the box again at the next update.
    pub fn stale(&mut self) {
        self.id = None;
    }

    /// Tells the box which nitty is selected, and fits its height.
    pub fn update(&mut self, ctx: &Ctx, id: Option<u32>) -> Result<()> {
        if self.id == Some(id) {
            return Ok(());
        }
        self.id = Some(id);
        let text = id.map(|i| i.to_string()).unwrap_or_default();
        let path = selected_path(&ctx.store);
        if fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
            fs::write(&path, text)?;
        }
        let Some(pane) = ctx.tmux.workspace()?.and_then(|w| w.prompt) else { return Ok(()) };
        let (width, height, now) = ctx.tmux.sizes(&pane)?;
        let prompt = id.and_then(|i| ctx.store.get(i).ok()).map(|n| prompt_of(&n).to_string()).unwrap_or_default();
        let want = height_for(&prompt, width, height);
        if want != now {
            ctx.tmux.resize_height(&pane, want)?;
        }
        Ok(())
    }
}

/// What the box shows: its title and the prompt.
fn load(store: &Store, id: u32) -> Option<(String, String)> {
    let all = store.all().ok()?;
    let n = all.iter().find(|n| n.id == id)?;
    let top = n.ancestors.first().copied().unwrap_or(n.id);
    let title = match Topics::load(store).ok().as_ref().and_then(|t| t.of(top)) {
        Some(t) => format!(" {id} · {} ", Topics::title(t, &all)),
        None => format!(" {id} "),
    };
    Some((title, prompt_of(n).to_string()))
}

/// `n8s prompt-box`: the pane's loop.
pub fn run(store: &Store) -> Result<()> {
    let mut terminal = ratatui::init();
    let _ = execute!(std::io::stdout(), event::EnableMouseCapture);
    let mut id: Option<u32> = None;
    let mut shown: Option<(String, String)> = None;
    let mut loaded = Instant::now();
    let mut scroll = 0usize;
    loop {
        let now = fs::read_to_string(selected_path(store)).ok().and_then(|s| s.trim().parse().ok());
        if now != id || loaded.elapsed() >= Duration::from_secs(1) {
            if now != id {
                scroll = 0;
            }
            id = now;
            shown = id.and_then(|i| load(store, i));
            loaded = Instant::now();
        }
        terminal.draw(|f| {
            let area = f.area();
            let (title, text) = shown.clone().unwrap_or_default();
            let lines = wrap(&text, usize::from(area.width.saturating_sub(4)));
            let room = usize::from(area.height.saturating_sub(2));
            scroll = scroll.min(lines.len().saturating_sub(room));
            let mut block = Block::bordered().border_type(BorderType::Rounded).title(title);
            if scroll + room < lines.len() {
                block = block.title_bottom(format!(" {} more lines: scroll ", lines.len() - scroll - room));
            }
            let body: Vec<Line> = lines.into_iter().skip(scroll).take(room).map(|l| Line::from(format!(" {l}"))).collect();
            f.render_widget(Paragraph::new(body).block(block), area);
        })?;
        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(k) if k.kind != KeyEventKind::Release => match k.code {
                    KeyCode::Down | KeyCode::Char('j') => scroll += 1,
                    KeyCode::Up | KeyCode::Char('k') => scroll = scroll.saturating_sub(1),
                    _ => {}
                },
                Event::Mouse(m) => match m.kind {
                    MouseEventKind::ScrollDown => scroll += 1,
                    MouseEventKind::ScrollUp => scroll = scroll.saturating_sub(1),
                    _ => {}
                },
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompt_is_the_users_line() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let a = store.create(None, "t", "New subject, from nitty 1 \"x\".\nParent: /p\n\nthe line\n\nand more").unwrap();
        assert_eq!(prompt_of(&a), "the line\n\nand more");
        let b = store.create(None, "t", "a prompt\n\nin two parts").unwrap();
        assert_eq!(prompt_of(&b), "a prompt\n\nin two parts");
    }

    #[test]
    fn wraps_at_spaces_and_sizes_up_to_a_third() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("abcdefgh\nx", 3), ["abc", "def", "gh", "x"]);
        assert_eq!(wrap("", 3), [""]);
        assert_eq!(height_for("", 80, 30), 3);
        assert_eq!(height_for("a\nb\nc", 80, 30), 5);
        assert_eq!(height_for(&"a\n".repeat(40), 80, 30), 10);
    }
}
