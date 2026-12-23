//! `n8s timeline`: every chat in one scroll, in the order the user wrote
//! (The composer, point 1), read-only, above the main area.
//!
//! A turn is one line of the user and all that followed it. Turns of all
//! chats are sorted by time; where the chat changes, a divider names it, so
//! a cut continues below instead of replacing the screen. Turns never move.
//! A chat still running above the last turn folds to a live line. The pane
//! follows the chat the sidebar selects, and a new turn scrolls to the end.
//! A click on a divider gives that chat the keyboard, in the main area;
//! what is typed here goes to the main area too.

use crate::harness::{CLOSING_PREFIX, HANDOFF_PREFIX};
use crate::nitty::{Nitty, State, Store, WAITING};
use crate::promptbox::{prompt_of, selected_path, wrap};
use crate::run::{self, Ctx};
use crate::thread::{self, Entry};
use crate::topics::Topics;
use anyhow::Result;
use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

const REFRESH: Duration = Duration::from_secs(1);
/// More tool calls in a row than this fold to a count and the last one.
const TOOLS: usize = 3;
const WHEEL: usize = 3;

/// A line of the user, and what followed it.
#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    pub at: String,
    pub prompt: String,
    pub entries: Vec<Entry>,
}

/// What a divider says of a chat.
#[derive(Debug, Clone, PartialEq)]
pub struct Chat {
    pub title: String,
    pub parent: Option<u32>,
    pub topic: Option<String>,
    /// In the middle of a turn.
    pub running: bool,
}

impl Chat {
    pub(crate) fn of(n: &Nitty, all: &[Nitty], topics: &Topics, running: bool) -> Chat {
        let top = n.ancestors.first().copied().unwrap_or(n.id);
        let topic = topics.of(top).map(|t| Topics::title(t, all));
        Chat { title: n.meta.title.clone(), parent: n.parent(), topic, running }
    }
}

/// What the user wrote, without what n8s put around it.
pub(crate) fn clean(n: &Nitty, text: &str) -> String {
    let text = crate::notice::strip(text);
    if !text.starts_with("[nanonities] nitty ") {
        return text.trim().to_string();
    }
    // The first message: the header, the seed, then what was added to it.
    let added = text.split_once(n.seed.as_str()).map_or("", |(_, a)| a.trim());
    let prompt = prompt_of(n);
    if added.is_empty() { prompt.to_string() } else { format!("{prompt}\n\n{added}") }
}

/// A chat's turns. Without entries, its seed alone.
pub fn turns(n: &Nitty, entries: Vec<(String, Entry)>) -> Vec<Turn> {
    let start = |at: String| Turn { at, prompt: prompt_of(n).to_string(), entries: Vec::new() };
    let mut out: Vec<Turn> = Vec::new();
    for (at, e) in entries {
        let e = match e {
            Entry::User(t) if t.starts_with(CLOSING_PREFIX) => Entry::Tool("n8s asked for the return".into()),
            Entry::User(t) if t.starts_with(HANDOFF_PREFIX) => Entry::Tool("n8s asked for a handoff".into()),
            Entry::User(t) if t.starts_with("[Request interrupted") => Entry::Tool("interrupted".into()),
            Entry::User(t) => {
                out.push(Turn { at, prompt: clean(n, &t), entries: Vec::new() });
                continue;
            }
            e => e,
        };
        if out.is_empty() {
            out.push(start(at));
        }
        out.last_mut().expect("a turn").entries.push(e);
    }
    if out.is_empty() {
        out.push(start(n.meta.created.clone()));
    }
    out
}

/// One turn of one chat: the chat's id, and which of its turns.
pub type Key = (u32, usize);

/// Every turn, in the order the user wrote.
pub fn order(chats: &BTreeMap<u32, Rc<Vec<Turn>>>) -> Vec<Key> {
    let mut keys: Vec<Key> = chats.iter().flat_map(|(id, t)| (0..t.len()).map(|k| (*id, k))).collect();
    keys.sort_by(|a, b| (&chats[&a.0][a.1].at, a).cmp(&(&chats[&b.0][b.1].at, b)));
    keys
}

/// What a click on a line does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Divider,
    /// The live line of a folded turn.
    Live,
    Body,
}

#[derive(Debug, Clone)]
enum Text {
    Own(Line<'static>),
    /// A line of a turn's body, which is wrapped once.
    Body(Rc<Vec<Line<'static>>>, usize),
}

#[derive(Debug, Clone)]
pub struct Row {
    pub key: Key,
    pub kind: Kind,
    text: Text,
}

impl Row {
    fn line(&self) -> Line<'static> {
        match &self.text {
            Text::Own(l) => l.clone(),
            Text::Body(b, i) => b[*i].clone(),
        }
    }
}

fn prompt_lines(prompt: &str, width: usize) -> Vec<Line<'static>> {
    wrap(prompt, width.saturating_sub(2)).into_iter().map(|l| Line::from(vec![Span::raw("› ").cyan(), Span::raw(l).bold()])).collect()
}

fn tool_line(text: &str, width: usize) -> Line<'static> {
    Line::from(format!("⚙ {}", text.chars().take(width.saturating_sub(2)).collect::<String>())).dark_gray()
}

fn body(t: &Turn, width: usize) -> Vec<Line<'static>> {
    let mut out = prompt_lines(&t.prompt, width);
    for run in t.entries.chunk_by(|a, b| matches!((a, b), (Entry::Tool(_), Entry::Tool(_)))) {
        out.push(Line::from(""));
        match run {
            [Entry::User(s) | Entry::Assistant(s)] => out.extend(wrap(s, width).into_iter().map(Line::from)),
            tools => {
                let all: Vec<&str> = tools.iter().filter_map(|e| if let Entry::Tool(s) = e { Some(s.as_str()) } else { None }).collect();
                if all.len() > TOOLS {
                    out.push(tool_line(&format!("{} tool calls, the last one:", all.len()), width));
                    out.push(tool_line(all[all.len() - 1], width));
                } else {
                    out.extend(all.into_iter().map(|s| tool_line(s, width)));
                }
            }
        }
    }
    out
}

/// `── 50 · new chat · # topic · title ─────`.
fn divider(id: u32, chat: &Chat, first: bool, width: usize) -> Line<'static> {
    let what = match (first, chat.parent) {
        (true, None) => "new chat".to_string(),
        (true, Some(p)) => format!("new chat, reply to {p}"),
        (false, _) => "continued".to_string(),
    };
    // A topic without a name of its own has its first chat's title.
    let topic = chat.topic.as_ref().filter(|t| **t != chat.title).map(|t| {
        let short: String = t.chars().take(24).collect();
        format!(" · # {}{}", short.trim_end(), if t.chars().count() > 24 { "…" } else { "" })
    });
    let head = format!("── {id} · {what}{}", topic.unwrap_or_default());
    let mut text: String = format!("{head} · {}", chat.title).chars().take(width.saturating_sub(3)).collect();
    text.push(' ');
    let fill = width.saturating_sub(Span::raw(text.as_str()).width());
    text.push_str(&"─".repeat(fill));
    let line = Line::from(text);
    if first { line.cyan().bold() } else { line.cyan() }
}

/// Grows whenever a turn does: also while its last reply is being written.
fn weight(t: &Turn) -> usize {
    t.entries.iter().map(|e| 1 + match e { Entry::User(s) | Entry::Assistant(s) | Entry::Tool(s) => s.len() }).sum()
}

/// The wrapped bodies: for each turn, the width and the weight they were
/// made with. A transcript only grows.
type Bodies = HashMap<Key, (usize, usize, Rc<Vec<Line<'static>>>)>;

#[derive(Default)]
pub struct App {
    pub turns: BTreeMap<u32, Rc<Vec<Turn>>>,
    pub chats: BTreeMap<u32, Chat>,
    /// The chat in the main area, where the user's next line goes.
    pub target: Option<u32>,
    /// Running chats shown in full above the last turn.
    pub unfolded: BTreeSet<u32>,
    pub rows: Vec<Row>,
    bodies: Bodies,
    width: usize,
    /// The first row on screen.
    pub top: usize,
    /// Stays at the end as it grows.
    pub follow: bool,
    height: usize,
    last: Option<Key>,
}

impl App {
    /// Rebuilds the rows. The turn at the top of the screen stays there
    /// when something above it folds or grows.
    pub fn layout(&mut self, width: usize) {
        let anchor = self.rows.get(self.top).map(|r| r.key);
        let into = anchor.map_or(0, |k| self.rows[..self.top].iter().rev().take_while(|r| r.key == k).count());
        let keys = order(&self.turns);
        let last = keys.last().copied();
        let mut rows = Vec::new();
        let mut before: Option<u32> = None;
        for key in keys {
            let (id, k) = key;
            let turns = &self.turns[&id];
            let turn = &turns[k];
            let Some(chat) = self.chats.get(&id) else { continue };
            let mut own = |kind, line| rows.push(Row { key, kind, text: Text::Own(line) });
            own(Kind::Body, Line::from(""));
            if before != Some(id) {
                own(Kind::Divider, divider(id, chat, k == 0, width));
                own(Kind::Body, Line::from(""));
            }
            before = Some(id);
            let live = chat.running && k + 1 == turns.len() && Some(key) != last;
            if live && !self.unfolded.contains(&id) {
                for l in prompt_lines(&turn.prompt, width) {
                    own(Kind::Body, l);
                }
                let now = match turn.entries.last() {
                    Some(Entry::User(s) | Entry::Assistant(s)) => s.lines().next_back().unwrap_or_default(),
                    Some(Entry::Tool(s)) => s,
                    None => "thinking",
                };
                let text: String = format!("● running: {now}").chars().take(width.saturating_sub(18)).collect();
                own(Kind::Live, Line::from(vec![Span::raw(text).yellow(), Span::raw("  click to unfold").dark_gray()]));
                continue;
            }
            let lines = match self.bodies.get(&key) {
                Some((w, n, lines)) if (*w, *n) == (width, weight(turn)) => lines.clone(),
                _ => {
                    let lines = Rc::new(body(turn, width));
                    self.bodies.insert(key, (width, weight(turn), lines.clone()));
                    lines
                }
            };
            rows.extend((0..lines.len()).map(|i| Row { key, kind: Kind::Body, text: Text::Body(lines.clone(), i) }));
            if live {
                rows.push(Row { key, kind: Kind::Live, text: Text::Own(Line::from("● running  click to fold").yellow()) });
            }
        }
        self.rows = rows;
        self.width = width;
        if let Some(at) = anchor.and_then(|k| self.rows.iter().position(|r| r.key == k)) {
            let len = self.rows[at..].iter().take_while(|r| Some(r.key) == anchor).count();
            self.top = at + into.min(len - 1);
        }
        // The user wrote somewhere: that is where they look.
        if last != self.last {
            self.last = last;
            self.follow = true;
        }
    }

    fn end(&self) -> usize {
        self.rows.len().saturating_sub(self.height)
    }

    pub fn scroll(&mut self, by: isize) {
        self.top = self.top.saturating_add_signed(by).min(self.end());
        self.follow = self.top == self.end();
    }

    /// Scrolls to the last turn of a chat.
    pub fn go_to(&mut self, id: u32) {
        if self.last.is_some_and(|k| k.0 == id) {
            self.follow = true;
        } else if let Some(k) = self.turns.get(&id).map(|t| (id, t.len() - 1))
            && let Some(at) = self.rows.iter().position(|r| r.key == k)
        {
            self.top = at;
            self.follow = false;
        }
    }

    /// The chat to give the keyboard to, if the click was on its divider.
    pub fn click(&mut self, y: u16) -> Option<u32> {
        let row = self.rows.get(self.top + usize::from(y)).filter(|_| usize::from(y) < self.height)?;
        let id = row.key.0;
        match row.kind {
            Kind::Divider => return Some(id),
            Kind::Live => {
                if !self.unfolded.remove(&id) {
                    self.unfolded.insert(id);
                }
                self.layout(self.width);
            }
            Kind::Body => {}
        }
        None
    }

    pub fn draw(&mut self, f: &mut Frame) {
        let [text, foot] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(f.area());
        self.draw_text(f, text);
        let below = self.below();
        let more = if below > 0 { format!(" ↓ {below} more lines ") } else { String::new() };
        let to = match self.target {
            Some(id) => format!("→ {id} · {}", self.chats.get(&id).map_or("", |c| c.title.as_str())),
            None => "→ new prompt".to_string(),
        };
        let room = usize::from(foot.width).saturating_sub(more.chars().count());
        let to: String = to.chars().take(room).collect();
        let [left, right] = Layout::horizontal([Constraint::Min(0), Constraint::Length(more.chars().count() as u16)]).areas(foot);
        f.render_widget(Paragraph::new(to).style(Style::default().cyan().bold()), left);
        f.render_widget(Paragraph::new(more).yellow(), right);
    }

    /// The lines under the last one on screen.
    pub(crate) fn below(&self) -> usize {
        self.rows.len().saturating_sub(self.top + self.height)
    }

    /// The last turn's chat.
    pub(crate) fn last_chat(&self) -> Option<u32> {
        self.last.map(|k| k.0)
    }

    pub(crate) fn page(&self) -> isize {
        self.height.saturating_sub(2) as isize
    }

    pub(crate) fn relayout(&mut self) {
        self.layout(self.width);
    }

    /// The scroll alone, in `text`.
    pub(crate) fn draw_text(&mut self, f: &mut Frame, text: Rect) {
        self.height = usize::from(text.height);
        if self.width != usize::from(text.width) {
            self.layout(usize::from(text.width));
        }
        self.top = if self.follow { self.end() } else { self.top.min(self.end()) };
        let shown: Vec<Line> = self.rows.iter().skip(self.top).take(self.height).map(Row::line).collect();
        f.render_widget(Paragraph::new(shown), text);
    }
}

/// The transcripts as last read: a file is read again only when its size or
/// time changed.
#[derive(Default)]
pub(crate) struct Reader {
    /// Slash commands and what they printed are part of the story.
    pub(crate) commands: bool,
    paths: HashMap<u32, PathBuf>,
    seen: HashMap<u32, (u64, Option<SystemTime>, Rc<Vec<Turn>>)>,
}

impl Reader {
    fn path(&mut self, store: &Store, n: &Nitty) -> Option<PathBuf> {
        if let Some(p) = self.paths.get(&n.id) {
            return Some(p.clone());
        }
        let path = thread::path_of(&store.root, n)?;
        self.paths.insert(n.id, path.clone());
        Some(path)
    }

    pub(crate) fn turns(&mut self, store: &Store, n: &Nitty) -> Rc<Vec<Turn>> {
        let path = self.path(store, n);
        let meta = path.as_ref().and_then(|p| std::fs::metadata(p).ok());
        let stamp = meta.map_or((0, None), |m| (m.len(), m.modified().ok()));
        if let Some((len, time, turns)) = self.seen.get(&n.id)
            && (*len, *time) == stamp
        {
            return turns.clone();
        }
        let text = path.and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let claude = n.meta.harness.as_deref() == Some("claude");
        let entries = if self.commands && claude { thread::claude_entries(&text, true) } else { thread::timed(n, &text) };
        let turns = Rc::new(turns(n, entries));
        self.seen.insert(n.id, (stamp.0, stamp.1, turns.clone()));
        turns
    }

    /// Reads the store and tmux into the app; lays it out if it changed.
    fn load(&mut self, ctx: &Ctx, app: &mut App) -> Result<()> {
        let panes = ctx.tmux.panes()?;
        let main = ctx.tmux.workspace()?.map(|w| w.main);
        app.target = panes.iter().find(|p| Some(&p.id) == main.as_ref()).and_then(|p| p.nitty);
        let all = ctx.store.all()?;
        // Read only: the sidebar puts new chats in their topic.
        let topics = Topics::load(&ctx.store).unwrap_or_default();
        let (mut chats, mut turns) = (BTreeMap::new(), BTreeMap::new());
        for n in all.iter().filter(|n| n.meta.state != State::Proposed) {
            let live = panes.iter().any(|p| p.nitty == Some(n.id) && p.state == "running" && !p.dead);
            chats.insert(n.id, Chat::of(n, &all, &topics, live && !n.file(WAITING).exists()));
            turns.insert(n.id, self.turns(&ctx.store, n));
        }
        let same = chats == app.chats && turns.len() == app.turns.len() && turns.iter().all(|(id, t)| app.turns.get(id).is_some_and(|o| Rc::ptr_eq(o, t)));
        if !same {
            app.chats = chats;
            app.turns = turns;
            app.layout(app.width);
        }
        Ok(())
    }
}

/// What a key does here: scrolls, or goes to the main area.
fn key(ctx: &Ctx, app: &mut App, k: KeyEvent) -> Result<()> {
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
fn to_main(ctx: &Ctx, then: impl Fn(&str) -> Result<()>) -> Result<()> {
    if let Some(ws) = ctx.tmux.workspace()? {
        ctx.tmux.select(&ws.main)?;
        then(&ws.main)?;
    }
    Ok(())
}

pub fn run(ctx: &Ctx) -> Result<()> {
    let mut terminal = ratatui::init();
    let _ = execute!(std::io::stdout(), event::EnableMouseCapture, event::EnableBracketedPaste);
    let result = event_loop(ctx, &mut terminal);
    let _ = execute!(std::io::stdout(), event::DisableMouseCapture, event::DisableBracketedPaste);
    ratatui::restore();
    result
}

fn event_loop(ctx: &Ctx, terminal: &mut ratatui::DefaultTerminal) -> Result<()> {
    let selected = || std::fs::read_to_string(selected_path(&ctx.store)).ok().and_then(|s| s.trim().parse::<u32>().ok());
    let mut app = App { follow: true, ..App::default() };
    let mut reader = Reader::default();
    let mut at = selected();
    let mut loaded: Option<Instant> = None;
    loop {
        let now = selected();
        if now != at || loaded.is_none_or(|t| t.elapsed() >= REFRESH) {
            // A failed read shows the last one; the next may succeed.
            let _ = reader.load(ctx, &mut app);
            loaded = Some(Instant::now());
            if now != at
                && let Some(id) = now
            {
                app.go_to(id);
            }
            at = now;
        }
        terminal.draw(|f| app.draw(f))?;
        let mut wait = Duration::from_millis(100);
        // All that is queued, then one draw: the wheel sends many events.
        while event::poll(wait)? {
            wait = Duration::ZERO;
            // tmux may refuse, for a pane that just went away.
            match event::read()? {
                Event::Key(k) if k.kind != KeyEventKind::Release => drop(key(ctx, &mut app, k)),
                Event::Paste(s) => drop(to_main(ctx, |main| ctx.tmux.paste(main, &s))),
                Event::Mouse(m) => match m.kind {
                    MouseEventKind::ScrollUp => app.scroll(-(WHEEL as isize)),
                    MouseEventKind::ScrollDown => app.scroll(WHEEL as isize),
                    MouseEventKind::Down(MouseButton::Left) => {
                        if let Some(id) = app.click(m.row)
                            && run::show(ctx, id, true).is_ok()
                        {
                            // The sidebar will select it: stay where the click was.
                            at = Some(id);
                            let until = Instant::now() + REFRESH * 2;
                            while selected() != at && Instant::now() < until {
                                std::thread::sleep(Duration::from_millis(50));
                            }
                            loaded = None;
                        }
                    }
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
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn turn(at: &str, prompt: &str, reply: &str) -> Turn {
        Turn { at: at.into(), prompt: prompt.into(), entries: vec![Entry::Assistant(reply.into())] }
    }

    fn chat(title: &str, running: bool) -> Chat {
        Chat { title: title.into(), parent: None, topic: Some("n8s".into()), running }
    }

    fn app(turns: Vec<(u32, Vec<Turn>)>, running: &[u32]) -> App {
        let chats = turns.iter().map(|(id, _)| (*id, chat(&format!("chat {id}"), running.contains(id)))).collect();
        App { turns: turns.into_iter().map(|(id, t)| (id, Rc::new(t))).collect(), chats, follow: true, ..App::default() }
    }

    fn text(app: &App) -> Vec<String> {
        app.rows.iter().map(|r| r.line().to_string()).filter(|l| !l.is_empty()).collect()
    }

    #[test]
    fn chats_interleave_by_time_with_a_divider_at_each_change() {
        let mut a = app(vec![(1, vec![turn("T1", "a", "A"), turn("T2", "b", "B"), turn("T4", "d", "D")]), (2, vec![turn("T3", "c", "C")])], &[]);
        a.layout(44);
        let t = text(&a);
        assert!(t[0].starts_with("── 1 · new chat · # n8s · chat 1 ──"), "{t:?}");
        assert_eq!(t[1..5], ["› a", "A", "› b", "B"]);
        assert!(t[5].starts_with("── 2 · new chat"), "{t:?}");
        assert_eq!(t[6..8], ["› c", "C"]);
        assert!(t[8].starts_with("── 1 · continued"), "{t:?}");
        assert_eq!(t[9..], ["› d", "D"]);
        assert!(a.rows.iter().filter(|r| r.kind == Kind::Divider).all(|r| r.line().width() == 44));
    }

    #[test]
    fn a_running_chat_above_the_last_folds_to_a_live_line() {
        let mut a = app(vec![(1, vec![turn("T1", "a", "long\nstory")]), (2, vec![turn("T2", "b", "B")])], &[1, 2]);
        a.layout(40);
        assert!(text(&a).contains(&"● running: story  click to unfold".to_string()), "{:?}", text(&a));
        assert!(!text(&a).contains(&"long".to_string()));
        assert!(text(&a).contains(&"B".to_string()), "the last one is shown in full");
        a.height = 20;
        let y = a.rows.iter().position(|r| r.kind == Kind::Live).unwrap();
        assert_eq!(a.click(y as u16), None);
        assert!(text(&a).contains(&"long".to_string()));
        let y = a.rows.iter().position(|r| r.kind == Kind::Divider).unwrap();
        assert_eq!(a.click(y as u16), Some(1));
    }

    #[test]
    fn the_screen_stays_while_reading_and_follows_a_new_turn() {
        let long = |n: usize| "x\n".repeat(n);
        let mut a = app(vec![(1, vec![turn("T1", "a", &long(20))]), (2, vec![turn("T2", "b", &long(20))])], &[]);
        let mut term = Terminal::new(TestBackend::new(40, 11)).unwrap();
        term.draw(|f| a.draw(f)).unwrap();
        assert_eq!(a.top, a.rows.len() - 10);
        a.go_to(1);
        assert_eq!((a.top, a.follow), (0, false));
        a.go_to(2);
        term.draw(|f| a.draw(f)).unwrap();
        assert_eq!(a.top, a.rows.len() - 10);
        // Chat 1 grows above: the same line stays at the top.
        a.scroll(-2);
        let (key, line) = (a.rows[a.top].key, a.rows.len() - a.top);
        a.turns.insert(1, Rc::new(vec![Turn { entries: vec![Entry::Assistant(long(20)), Entry::Assistant(long(9))], ..turn("T1", "a", "") }]));
        a.layout(40);
        assert_eq!((a.rows[a.top].key, a.rows.len() - a.top, a.follow), (key, line, false));
        // The user writes: to the end.
        a.turns.insert(1, Rc::new(vec![turn("T1", "a", "A"), turn("T3", "c", "C")]));
        a.layout(40);
        assert!(a.follow);
    }

    #[test]
    fn a_prompt_is_what_the_user_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let n = store.create(None, "t", "New subject, from nitty 1 \"x\".\nParent: /p\n\nthe line").unwrap();
        let user = |t: &str| ("T".to_string(), Entry::User(t.to_string()));
        let first = format!("{}\n\nand more", store.first_message(&n));
        let t = turns(&n, vec![user(&first), user(&format!("{CLOSING_PREFIX} x")), user("go on\n\n[n8s notice] `AGENTS.md` changed")]);
        assert_eq!(t.iter().map(|t| t.prompt.as_str()).collect::<Vec<_>>(), ["the line\n\nand more", "go on"]);
        assert_eq!(t[0].entries, [Entry::Tool("n8s asked for the return".into())]);
        assert_eq!(turns(&n, Vec::new())[0].prompt, "the line");
    }

    #[test]
    fn many_tool_calls_fold_to_a_count() {
        let tools = |n: usize| Turn { at: String::new(), prompt: "p".into(), entries: (1..=n).map(|i| Entry::Tool(format!("t{i}"))).collect() };
        assert_eq!(body(&tools(3), 40).len(), 5);
        let many: Vec<String> = body(&tools(9), 40).iter().map(Line::to_string).collect();
        assert_eq!(many, ["› p", "", "⚙ 9 tool calls, the last one:", "⚙ t9"]);
    }
}
