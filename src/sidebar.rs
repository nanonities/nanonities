//! `n8s sidebar`: the list on the left of the workspace.
//!
//! Two lists: the conversations (`flow.rs`) the user wrote in last, a row
//! each, and every chat under its topic. In the second one nothing moves: topics and chats are in
//! creation order, replies under their chat; activity is only a mark. It
//! rereads the store and tmux every second and holds no state of its own
//! beyond the cursor, whether it has the keyboard and an input being typed.
//! It also writes which chat is selected, for the other
//! panes. The title bar and the selected row light up only while this pane
//! has the keyboard: otherwise moving here changes nothing visible.

use crate::nitty::{ASKING, Nitty, RETURN, State, WAITING};
use crate::prompt;
use crate::headless::{self, CONFIRM, Told};
use crate::run::{self, Ctx};
use crate::search::{self, Doc, Field, Hit};
use crate::topics::Topics;
use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::{Frame, crossterm::execute};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

/// The keys that work from both sides, as both tell them.
pub const HINT: [&str; 7] = ["alt+shift: n new", "x close", "c continue", "h harness", "s stay", "r own screen", "←→↑↓"];
const REFRESH: Duration = Duration::from_secs(1);
/// How many conversations "Recent chats" holds. A starting value.
pub const RECENT: usize = 7;
/// How many lines the chats waiting for a lock may take. A starting value.
const LOCK_LINES: usize = 3;
const INDENT_STEPS: usize = 3;
/// A search hit's excerpt: what fits after `  return ` in 30 columns.
const EXCERPT: usize = 21;
/// The mark of a running session with network traffic, one per `FRAME`.
const MOVING: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const FRAME: Duration = Duration::from_millis(100);

/// Whether a nitty's harness runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Run {
    Running,
    /// Open, and its harness is not running.
    Ended,
    /// Proposed or closed: no session expected.
    None,
}

/// One nitty as the sidebar sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: u32,
    pub parent: Option<u32>,
    pub level: usize,
    pub title: String,
    pub state: State,
    pub run: Run,
    /// Its pane's process, while its harness runs.
    pub pid: Option<u32>,
    pub has_return: bool,
    /// When the user last wrote in it, in milliseconds since the epoch.
    pub wrote: u64,
    /// It waits for the user: its turn ended, or it asks something.
    pub waiting: bool,
    /// It stopped in the middle of a turn: it cannot go on without an answer.
    pub asks: bool,
    /// In the main area.
    pub shown: bool,
    /// Context fraction, 0–100: a claude transcript's, or a pi turn's.
    pub usage: Option<u8>,
    /// The tokens of context it holds, for the color of `usage`.
    pub held: u64,
    /// The numbers for the status bar and the sidebar's foot.
    pub stats: crate::stats::Row,
    /// The topic its top-level nitty is in: its id and title.
    pub topic: Option<(u32, String)>,
    /// Its conversation: the id of the first chat of it.
    pub flow: u32,
}

impl Item {
    pub fn mark(&self) -> &'static str {
        match (self.state, self.run) {
            (State::Proposed, _) => "○",
            (State::Open, Run::Running) if self.asks => "!",
            _ if self.has_return => "↩",
            (State::Open, Run::Running) if self.waiting => "◆",
            (State::Open, Run::Running) => "●",
            (State::Open, _) => "◌",
            (State::Closed, _) => " ",
        }
    }
}

/// How much a mark matters among those of one conversation: what cannot go on
/// without the user, what works, what waits for the next line, then the rest.
fn urgency(mark: &str) -> usize {
    ["!", "●", "◆", "○", "◌", "↩"].iter().rev().position(|m| *m == mark).map_or(0, |i| i + 1)
}

/// Tree order: topics in creation order, chats in creation order (the
/// newest at the bottom), each reply under its chat. Nothing here depends
/// on activity.
pub fn order(mut items: Vec<Item>) -> Vec<Item> {
    items.sort_by_key(|i| i.id);
    let group = |i: &Item| i.topic.as_ref().map_or((1, i.id), |(c, _)| (0, *c));
    fn place(parent: u32, items: &[Item], out: &mut Vec<Item>) {
        for i in items.iter().filter(|i| i.parent == Some(parent)) {
            out.push(i.clone());
            place(i.id, items, out);
        }
    }
    let mut tops: Vec<&Item> = items.iter().filter(|i| i.parent.is_none()).collect();
    tops.sort_by_key(|i| (group(i), i.id));
    let mut out = Vec::with_capacity(items.len());
    for top in tops {
        out.push(top.clone());
        place(top.id, &items, &mut out);
    }
    out
}

/// The rows of "Recent chats": of each conversation the chat the user wrote
/// in last, newest first.
pub fn recent(rows: &[Item]) -> Vec<usize> {
    let mut at: Vec<usize> = (0..rows.len()).collect();
    at.sort_by_key(|&k| Reverse((rows[k].wrote, rows[k].id)));
    let mut seen = BTreeSet::new();
    at.retain(|&k| seen.insert(rows[k].flow));
    at.truncate(RECENT);
    at
}

/// A selectable line: whether it is under "Recent chats", and its row.
type Pos = (bool, usize);

/// Every selectable line, top to bottom.
fn positions(rows: &[Item]) -> Vec<Pos> {
    recent(rows).into_iter().map(|k| (true, k)).chain((0..rows.len()).map(|k| (false, k))).collect()
}

/// How long after claude's hook its question may take to be on screen.
const DRAWN: Duration = Duration::from_secs(3);

/// Whether claude, in its own screen, waits for an answer in the middle of a
/// turn. The hook tells that a question opens; no hook tells that it was
/// answered, so the screen does: claude's input is back.
fn asking(ctx: &Ctx, n: &Nitty, pane: &str) -> bool {
    let file = n.file(ASKING);
    let Ok(since) = std::fs::metadata(&file).and_then(|m| m.modified()) else { return false };
    if !ctx.tmux.capture(pane).is_ok_and(|s| crate::idle::claude_has_input(&s)) {
        return true;
    }
    if since.elapsed().is_ok_and(|t| t > DRAWN) {
        let _ = std::fs::remove_file(file);
    }
    false
}

/// Reads the store and tmux.
pub fn gather(ctx: &Ctx) -> Result<Vec<Item>> {
    let panes = ctx.tmux.panes()?;
    let main = ctx.tmux.workspace()?.map(|w| w.main);
    let target = crate::headless::shown(ctx)?;
    let by_id: BTreeMap<u32, _> = panes.iter().filter(|p| p.role == "nitty").filter_map(|p| Some((p.nitty?, p))).collect();
    let above = ctx.launch_settings().map_or(crate::config::ShiftCfg::JOIN_ABOVE, |s| s.join_above);
    let (all, topics) = crate::topics::load_synced(&ctx.store, above)?;
    let flows = crate::flow::Flows::new(&all);
    let topic_of = |n: &crate::nitty::Nitty| {
        let top = n.ancestors.first().copied().unwrap_or(n.id);
        topics.of(top).map(|c| (c.id, crate::topics::Topics::title(c, &all)))
    };
    let items = all
        .iter()
        .map(|n| {
            let pane = by_id.get(&n.id);
            let running = pane.is_some_and(|p| p.state == "running" && !p.dead);
            let run = match n.meta.state {
                State::Open if running => Run::Running,
                State::Open => Run::Ended,
                _ => Run::None,
            };
            let usage = crate::usage::of(&ctx.store.root, &n);
            let asks = crate::headless::asks(n) || pane.is_some_and(|p| run == Run::Running && asking(ctx, n, &p.id));
            let mut item = Item {
                id: n.id,
                parent: n.parent(),
                level: n.level(),
                title: n.meta.title.clone(),
                state: n.meta.state,
                run,
                pid: pane.filter(|_| run == Run::Running).and_then(|p| p.pid),
                has_return: std::fs::metadata(n.file(RETURN)).is_ok_and(|m| m.len() > 0),
                wrote: n.last_write(),
                waiting: asks || n.file(WAITING).exists(),
                asks,
                shown: pane.is_some_and(|p| Some(&p.id) == main.as_ref()) || target == Some(n.id),
                usage: usage.as_ref().and_then(|u| u.percent()),
                held: usage.as_ref().map_or(0, |u| u.held()),
                stats: crate::stats::Row {
                    live: run == Run::Running,
                    open: n.meta.state == State::Open,
                    waiting: false,
                    harness: n.meta.harness.clone(),
                    llm: n.meta.llm.clone(),
                    usage,
                    memory: 0,
                },
                topic: topic_of(n),
                flow: flows.of(n.id),
            };
            item.stats.waiting = item.mark() == "◆";
            item
        })
        .collect();
    Ok(order(items))
}

/// Writes the status bar's two lines into tmux: the shown nitty's on the
/// main pane, the global one on the session. Only what changed is sent.
pub fn publish(ctx: &Ctx, rows: &[Item], sent: &mut (String, String, String)) -> Result<()> {
    let Some(ws) = ctx.tmux.workspace()? else { return Ok(()) };
    let now = crate::clock::seconds();
    // tmux reads `#` in a border line as a format.
    let line = rows.iter().find(|r| r.shown).map(|r| crate::stats::nitty_line(&r.stats, now).replace('#', "")).unwrap_or_default();
    if (ws.main.as_str(), line.as_str()) != (sent.0.as_str(), sent.1.as_str()) {
        ctx.tmux.set(&ws.main, crate::tmux::STATS, &line)?;
        sent.0 = ws.main.clone();
        sent.1 = line;
    }
    let all: Vec<crate::stats::Row> = rows.iter().map(|r| r.stats.clone()).collect();
    let global = crate::stats::global_line(&all, &crate::clock::today());
    if global != sent.2 {
        ctx.tmux.set_session(crate::tmux::GLOBAL, &global)?;
        sent.2 = global;
    }
    Ok(())
}

/// The sidebar's foot: averages over every nitty, and cache reads per day.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Foot {
    pub turns: u32,
    pub peak: u64,
    pub per_day: Vec<u64>,
}

pub fn foot(rows: &[Item], days: usize) -> Option<Foot> {
    let all: Vec<crate::stats::Row> = rows.iter().map(|r| r.stats.clone()).collect();
    let (turns, peak) = crate::stats::averages(&all)?;
    let per_day = crate::stats::per_day(&all, days).into_iter().map(|(_, n)| n).collect();
    Some(Foot { turns, peak, per_day })
}

/// What a key asks for; `perform` does it.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    None,
    /// Shows the nitty in the main area and gives it the keyboard.
    Show(u32),
    /// Shows the nitty in the main area; the keyboard stays where it is.
    Preview(u32),
    /// An answer to what the chats ask, as a tmux key for the timeline.
    Answer(String),
    /// The new prompt, in the main area; `other` toggles its harness.
    Compose { other: bool },
    /// Moves a chat to the topic named; empty for a new one.
    Move { id: u32, to: String },
    /// Moves a chat or a reply under another one; to the top without one.
    MoveUnder { id: u32, parent: Option<u32> },
    Rename { topic: u32, title: String },
    /// Reads the texts and opens the search input.
    Search,
    /// Closes; in the middle of a turn, only when asked twice.
    Close(u32),
    Continue(u32),
    Detach,
    /// The waiting subject cut stays in this session; a new prompt about to
    /// be split stays one chat.
    Stay(Option<u32>),
    /// To the harness's own screen of the shown chat, or back; `now` cuts a
    /// running turn.
    Screen { now: bool },
}

/// What the input being typed is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Move(u32),
    Rename(u32),
    Search,
}

/// A search being typed. The lists' cursor and scroll are left alone, so
/// esc finds them as they were.
#[derive(Debug, Default)]
struct Search {
    /// Every chat's texts, read when the search opened.
    docs: Vec<Doc>,
    hits: Vec<Hit>,
    /// The chosen hit.
    at: usize,
    /// The first line of the hits shown.
    offset: usize,
    /// The lists' own `offset` when the search opened.
    lists: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    pub kind: Kind,
    pub label: String,
    pub text: String,
}

#[derive(Debug)]
pub struct App {
    pub cursor: Option<u32>,
    /// The cursor is under "Recent chats".
    pub in_recent: bool,
    /// The nitty in the main area at the last reread.
    last_shown: Option<u32>,
    /// `n8s` started empty: no row is selected until one is chosen.
    empty: bool,
    /// It did just now: what the next reread finds shown is of before.
    fresh: bool,
    /// The newest chat known when the sidebar started, or whose topic the
    /// status line told since.
    told: Option<u32>,
    pub input: Option<Input>,
    /// What the input finds, while it is a search.
    search: Search,
    pending_r: Option<Instant>,
    pub status: String,
    /// This pane has the keyboard. The title bar and the selected row
    /// light up only then.
    pub focused: bool,
    /// The first row shown, and where the rows start on screen.
    offset: usize,
    list_top: u16,
    /// What each line of the list as last drawn selects: whether it is a
    /// recent one, and the nitty; none on a heading.
    lines: Vec<Option<(bool, u32)>>,
    /// Averages and cache reads per day, when any nitty has numbers.
    pub foot: Option<Foot>,
    /// The tokens of context where a row warns and where the budget cut
    /// falls.
    pub budget: (u64, u64),
    /// The nitties whose session has network traffic now (`net.rs`).
    pub moving: BTreeSet<u32>,
    /// Which of `MOVING` is drawn; it only grows.
    pub frame: usize,
    /// The chats waiting for a lock (`n8s lock`), and the lock's name.
    pub locks: Vec<(u32, String)>,
}

impl Default for App {
    fn default() -> Self {
        App {
            cursor: None,
            in_recent: false,
            last_shown: None,
            empty: false,
            fresh: false,
            told: None,
            input: None,
            search: Search::default(),
            pending_r: None,
            status: String::new(),
            focused: false,
            offset: 0,
            list_top: 0,
            lines: Vec::new(),
            foot: None,
            budget: (crate::config::BudgetCfg::WARN, crate::config::BudgetCfg::CUT),
            moving: BTreeSet::new(),
            frame: 0,
            locks: Vec::new(),
        }
    }
}

impl App {
    fn index(&self, rows: &[Item]) -> Option<usize> {
        let id = self.cursor?;
        rows.iter().position(|r| r.id == id)
    }

    fn selected<'a>(&self, rows: &'a [Item]) -> Option<&'a Item> {
        self.index(rows).map(|i| &rows[i])
    }

    /// The cursor's line among `all`: in its own list, else in the other
    /// (a chat that left "Recent chats").
    fn position(&self, rows: &[Item], all: &[Pos]) -> Option<usize> {
        let k = self.index(rows)?;
        all.iter().position(|p| *p == (self.in_recent, k)).or_else(|| all.iter().position(|p| p.1 == k))
    }

    /// `n8s` started empty (The composer, point 20).
    pub fn begin(&mut self) {
        (self.cursor, self.in_recent, self.offset) = (None, false, 0);
        (self.empty, self.fresh) = (true, true);
        self.status.clear();
    }

    /// Keeps the cursor on a row, and moves it to the nitty in the main
    /// area when that changed by itself (a cut opened a reply).
    pub fn settle(&mut self, rows: &[Item]) {
        let shown = rows.iter().find(|r| r.shown).map(|r| r.id);
        if std::mem::take(&mut self.fresh) {
            self.last_shown = shown;
        }
        let moved = shown != self.last_shown && shown.is_some() && shown != self.cursor;
        self.last_shown = shown;
        let none = self.empty && self.cursor.is_none();
        if moved || (self.index(rows).is_none() && !none) {
            self.cursor = shown.or_else(|| rows.first().map(|r| r.id));
            self.in_recent = self.index(rows).is_some_and(|k| recent(rows).contains(&k));
        }
        self.tell(rows);
    }

    /// Says once where a new chat went.
    fn tell(&mut self, rows: &[Item]) {
        let Some(told) = self.told else {
            self.told = Some(rows.iter().map(|r| r.id).max().unwrap_or(0));
            return;
        };
        if let Some(r) = rows.iter().find(|r| r.shown && r.parent.is_none() && r.id > told)
            && let Some((_, topic)) = &r.topic
        {
            self.told = Some(r.id);
            if self.status.is_empty() {
                self.status = went(r.id, topic);
            }
        }
    }

    pub fn key(&mut self, key: KeyEvent, rows: &[Item], now: Instant) -> Action {
        if key.kind == KeyEventKind::Release {
            return Action::None;
        }
        if key.modifiers.contains(KeyModifiers::ALT)
            && let KeyCode::Char(c) = key.code
        {
            // Before the shifted keys: alt+n is an answer, alt+shift+n a new prompt.
            let shift = key.modifiers.contains(KeyModifiers::SHIFT) || c.is_ascii_uppercase();
            if self.input.is_none() && answers(c, shift) {
                self.status.clear();
                let c = if shift { c.to_ascii_uppercase() } else { c };
                return Action::Answer(format!("M-{c}"));
            }
            return self.global(c.to_ascii_lowercase(), rows, now);
        }
        if self.searching() {
            match key.code {
                KeyCode::Esc => {
                    self.end_search();
                    return Action::None;
                }
                KeyCode::Down => {
                    self.search.at = (self.search.at + 1).min(self.search.hits.len().saturating_sub(1));
                    return Action::None;
                }
                KeyCode::Up => {
                    self.search.at = self.search.at.saturating_sub(1);
                    return Action::None;
                }
                KeyCode::Enter => {
                    let Some(id) = self.search.hits.get(self.search.at).map(|h| h.id) else { return Action::None };
                    self.end_search();
                    // Its one place is under its topic.
                    self.cursor = Some(id);
                    self.in_recent = false;
                    return Action::Show(id);
                }
                _ => {}
            }
        }
        if let Some(input) = &mut self.input {
            match key.code {
                KeyCode::Esc => self.input = None,
                // An empty move is a new topic, an empty rename the first title.
                KeyCode::Enter => {
                    let input = self.input.take().expect("input");
                    return match input.kind {
                        Kind::Move(id) => {
                            let reply = rows.iter().any(|r| r.id == id && r.parent.is_some());
                            move_typed(id, reply, input.text.trim()).unwrap_or_else(|e| {
                                self.status = e;
                                Action::None
                            })
                        }
                        Kind::Rename(topic) => Action::Rename { topic, title: input.text.trim().to_string() },
                        Kind::Search => Action::None,
                    };
                }
                KeyCode::Backspace => drop(input.text.pop()),
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => input.text.clear(),
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => input.text.push(c),
                _ => {}
            }
            self.find();
            return Action::None;
        }
        self.status.clear();
        let sel = self.selected(rows).cloned();
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => return self.step(rows, 1),
            KeyCode::Up | KeyCode::Char('k') => return self.step(rows, -1),
            KeyCode::Enter | KeyCode::Right => return sel.map_or(Action::None, |s| Action::Show(s.id)),
            KeyCode::Char('n') => return Action::Compose { other: false },
            KeyCode::Char('m') => match sel {
                Some(s) => {
                    let label = if s.parent.is_none() { "to topic (empty: new)" } else { "(empty: top level)" };
                    self.input = Some(self.fresh(Kind::Move(s.id), &format!("Move {} {label}", s.id)));
                }
                None => {}
            },
            KeyCode::Char('t') => {
                if let Some((topic, title)) = sel.and_then(|s| s.topic) {
                    let mut input = self.fresh(Kind::Rename(topic), "Rename topic");
                    input.text = title;
                    self.input = Some(input);
                }
            }
            KeyCode::Char('x') => return sel.map_or(Action::None, |s| Action::Close(s.id)),
            KeyCode::Char('c') => match sel {
                Some(s) if s.state == State::Closed && s.has_return => return Action::Continue(s.id),
                Some(s) if s.state == State::Closed => self.status = format!("{} closed without a return", s.id),
                Some(s) => self.status = format!("{} is not closed", s.id),
                None => {}
            },
            KeyCode::Char('/') => return Action::Search,
            KeyCode::Char('q') => return Action::Detach,
            _ => {}
        }
        Action::None
    }

    /// Pasted text goes into the input as it is, newlines and all.
    pub fn paste(&mut self, text: &str) {
        if let Some(input) = &mut self.input {
            input.text.push_str(&text.replace("\r\n", "\n").replace('\r', "\n"));
        }
        self.find();
    }

    fn searching(&self) -> bool {
        self.input.as_ref().is_some_and(|i| i.kind == Kind::Search)
    }

    /// Opens the search input over `docs`.
    fn start_search(&mut self, docs: Vec<Doc>) {
        self.input = Some(self.fresh(Kind::Search, "Search"));
        self.search = Search { docs, lists: self.offset, ..Search::default() };
    }

    fn end_search(&mut self) {
        self.input = None;
        self.offset = std::mem::take(&mut self.search).lists;
    }

    /// The hits of the search as typed so far, the first one chosen.
    fn find(&mut self) {
        if let Some(input) = self.input.as_mut().filter(|i| i.kind == Kind::Search) {
            // One line: a pasted newline is a space.
            input.text = input.text.replace('\n', " ");
            self.search.hits = search::search(&self.search.docs, &input.text, EXCERPT);
            (self.search.at, self.search.offset) = (0, 0);
        }
    }

    fn fresh(&self, kind: Kind, label: &str) -> Input {
        Input { kind, label: label.to_string(), text: String::new() }
    }

    /// Alt+Shift+n, x, c, h, s, which tmux sends here from either pane.
    /// Alt+Shift+h toggles the new prompt's harness between pi and claude;
    /// when it is not shown, it opens on the other harness.
    fn global(&mut self, c: char, rows: &[Item], now: Instant) -> Action {
        if c == 's' {
            return Action::Stay(rows.iter().find(|r| r.shown).map(|r| r.id).or(self.cursor));
        }
        if c == 'r' && self.input.is_none() {
            self.status.clear();
            let again = self.pending_r.take().is_some_and(|at| now.duration_since(at) < CONFIRM);
            return Action::Screen { now: again };
        }
        if c == 'h' && self.input.is_none() {
            self.status.clear();
            return Action::Compose { other: true };
        }
        if self.input.is_some() || !matches!(c, 'n' | 'x' | 'c') {
            return Action::None;
        }
        if let Some(shown) = rows.iter().find(|r| r.shown) {
            self.cursor = Some(shown.id);
        }
        self.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE), rows, now)
    }

    /// Moves the cursor and shows the nitty it lands on.
    pub fn step(&mut self, rows: &[Item], by: isize) -> Action {
        let all = positions(rows);
        let Some(i) = self.position(rows, &all) else {
            // None is selected: the first one is.
            let Some(&(in_recent, k)) = all.first() else { return Action::None };
            (self.in_recent, self.cursor) = (in_recent, Some(rows[k].id));
            return Action::Preview(rows[k].id);
        };
        let j = (i as isize + by).clamp(0, all.len() as isize - 1) as usize;
        let (in_recent, k) = all[j];
        self.in_recent = in_recent;
        self.cursor = Some(rows[k].id);
        if j == i || rows[k].shown || all[i].1 == k { Action::None } else { Action::Preview(rows[k].id) }
    }

    /// A click on a row: select it and show it.
    pub fn click(&mut self, row: u16, rows: &[Item]) -> Action {
        let Some(i) = row.checked_sub(self.list_top).map(|r| r as usize) else { return Action::None };
        match self.lines.get(i).copied().flatten() {
            Some((in_recent, id)) if (self.input.is_none() || self.searching()) && rows.iter().any(|r| r.id == id) => {
                if self.searching() {
                    self.end_search();
                }
                self.cursor = Some(id);
                self.in_recent = in_recent;
                Action::Show(id)
            }
            _ => Action::None,
        }
    }
}

/// Whether Alt with this key is for the timeline (`home.rs`) whichever pane
/// has the keyboard: it answers what the chats ask, or is alt+m.
fn answers(c: char, shift: bool) -> bool {
    match c.to_ascii_lowercase() {
        'a' | 'v' => true,
        'y' | 'n' | 'g' | 'o' | 'l' | 'm' | '1'..='9' => !shift,
        _ => false,
    }
}

/// What the text typed after `m` asks for: `>42` goes under chat 42.
/// Otherwise a chat goes to the topic named, empty for a new one; a reply
/// has no topic of its own, and empty takes it to the top level.
fn move_typed(id: u32, reply: bool, text: &str) -> Result<Action, String> {
    if let Some(under) = text.strip_prefix('>') {
        let parent = under.trim().parse().map_err(|_| format!("no chat \"{}\": type its number", under.trim()))?;
        return Ok(Action::MoveUnder { id, parent: Some(parent) });
    }
    match (reply, text) {
        (false, _) => Ok(Action::Move { id, to: text.to_string() }),
        (true, "") => Ok(Action::MoveUnder { id, parent: None }),
        (true, _) => Err(format!("{id} is a reply: >42 puts it under chat 42.")),
    }
}

fn ids_of(ids: &[u32]) -> String {
    ids.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
}

/// The title of a nitty made from a typed message: its first line, cut.
pub fn title_of(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("untitled");
    if line.chars().count() <= 60 {
        return line.to_string();
    }
    let cut: String = line.chars().take(59).collect();
    format!("{}…", cut.trim_end())
}

pub fn draw(f: &mut Frame, app: &mut App, rows: &[Item], project: &str) {
    let area = f.area();
    let input_height = app.input.as_ref().map_or(0, |i| {
        let width = area.width.max(1) as usize;
        2 + prompt::wrap(&format!("{}▏", i.text), width).len().min(area.height as usize / 2) as u16
    });
    let foot_height = if app.foot.is_some() && app.input.is_none() { 3 } else { 0 };
    let [head, list, input, locks, status, foot, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(input_height),
        Constraint::Length(app.locks.len().min(LOCK_LINES) as u16),
        Constraint::Length(if app.status.is_empty() { 0 } else { 2 }),
        Constraint::Length(foot_height),
        Constraint::Length(6),
    ])
    .areas(area);
    if let Some(ft) = app.foot.as_ref().filter(|_| foot_height > 0) {
        let [gap, text, spark] = Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Length(1)]).areas(foot);
        let _ = gap;
        let avg = format!("avg {} turns · peak {}", ft.turns, crate::usage::tokens(ft.peak));
        f.render_widget(Paragraph::new(avg).dark_gray(), text);
        let days = ft.per_day.iter().rev().take(spark.width as usize).rev().copied().collect::<Vec<u64>>();
        f.render_widget(ratatui::widgets::Sparkline::default().data(&days).dark_gray(), spark);
    }
    let bar = if app.focused { Style::default().bold().reversed() } else { Style::default().dim() };
    let mark = if app.focused { "\u{258c} " } else { "  " };
    // How many chats cannot go on: first of all, whatever is scrolled.
    let blocked = match rows.iter().filter(|r| r.mark() == "!").count() {
        0 => String::new(),
        n => format!(" ! {n} "),
    };
    let [name, count] = Layout::horizontal([Constraint::Min(0), Constraint::Length(blocked.len() as u16)]).areas(head);
    f.render_widget(Paragraph::new(Line::from(Span::styled(format!("{mark}{project}"), bar))).style(bar), name);
    f.render_widget(Paragraph::new(blocked).style(Style::default().red().bold().reversed()), count);
    if app.searching() && app.input.as_ref().is_some_and(|i| !i.text.trim().is_empty()) {
        draw_hits(f, app, rows, list);
    } else {
        draw_rows(f, app, rows, list);
    }
    if let Some(i) = &app.input {
        let mut text = vec![Line::from(""), Line::from(i.label.clone().bold())];
        let typed = prompt::wrap(&format!("{}▏", i.text), input.width.max(1) as usize);
        // The end of a long input stays in view.
        let skip = typed.len().saturating_sub(input.height.saturating_sub(2) as usize);
        text.extend(typed.into_iter().skip(skip).map(Line::from));
        f.render_widget(Paragraph::new(text), input);
    }
    f.render_widget(Paragraph::new(lock_lines(&app.locks, locks.width as usize)).yellow(), locks);
    if !app.status.is_empty() {
        f.render_widget(Paragraph::new(app.status.clone()).wrap(Wrap { trim: true }).yellow(), status);
    }
    let help = if app.searching() {
        vec![Line::from("↵ show  ↑↓ choose  esc back")]
    } else if let Some(i) = &app.input {
        let mut help = vec![Line::from("↵ ok   esc cancel")];
        if matches!(i.kind, Kind::Move(_)) {
            help.push(Line::from(">42 under chat 42"));
        }
        help
    } else {
        let own = ["↵/→ show  n new prompt", "x close  c continue  q quit", "m move  t topic  / search"];
        own.into_iter().map(Line::from).chain(hint_lines(30).into_iter().map(Line::from)).collect()
    };
    let hint = if app.focused { Style::default().dim() } else { Style::default().dark_gray() };
    f.render_widget(Paragraph::new(help).style(hint), keys);
}

/// [`HINT`] in lines of at most `width` columns, no key apart from its word.
fn hint_lines(width: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in HINT {
        match out.last_mut().filter(|l| l.chars().count() + 2 + part.chars().count() <= width) {
            Some(l) => *l = format!("{l}  {part}"),
            None => out.push(part.to_string()),
        }
    }
    out
}

/// One line per chat waiting for a lock; the last one counts the rest.
fn lock_lines(locks: &[(u32, String)], width: usize) -> Vec<Line<'static>> {
    let line = |(k, (id, name)): (usize, &(u32, String))| {
        let text = if k + 1 == LOCK_LINES && locks.len() > LOCK_LINES {
            format!("{} more wait for a lock", locks.len() - k)
        } else {
            format!("{id}: waiting for lock {name}")
        };
        if text.chars().count() <= width {
            return Line::from(text);
        }
        Line::from(text.chars().take(width.saturating_sub(1)).chain(['…']).collect::<String>())
    };
    locks.iter().enumerate().take(LOCK_LINES).map(line).collect()
}

/// A row's indent under its topic's heading: at most `INDENT_STEPS` steps;
/// deeper rows also carry `↳N`, N the depth.
pub fn indent(level: usize) -> String {
    if level <= INDENT_STEPS { "  ".repeat(level) } else { format!("{}↳{level} ", "  ".repeat(INDENT_STEPS)) }
}

enum Drawn<'a> {
    Title(&'a str),
    Separator,
    Topic(&'a str),
    Row(Pos),
}

fn draw_rows(f: &mut Frame, app: &mut App, rows: &[Item], area: Rect) {
    let mut all: Vec<Drawn> = Vec::new();
    if !rows.is_empty() {
        all.push(Drawn::Title("Recent chats"));
        all.extend(recent(rows).into_iter().map(|k| Drawn::Row((true, k))));
        all.push(Drawn::Separator);
        all.push(Drawn::Title("Chats by topic"));
    }
    let mut last: Option<u32> = None;
    for (k, r) in rows.iter().enumerate() {
        if r.parent.is_none()
            && let Some((c, title)) = &r.topic
            && last != Some(*c)
        {
            all.push(Drawn::Topic(title));
            last = Some(*c);
        }
        all.push(Drawn::Row((false, k)));
    }
    let height = area.height as usize;
    let selectable = positions(rows);
    let cursor = app.position(rows, &selectable).map(|i| selectable[i]);
    let at = cursor.and_then(|c| all.iter().position(|d| matches!(d, Drawn::Row(p) if *p == c))).unwrap_or(0);
    // Keep the headings above the cursor's row in view.
    let mut at_top = at;
    while at_top > 0 && !matches!(all[at_top - 1], Drawn::Row(_) | Drawn::Separator) {
        at_top -= 1;
    }
    if at_top < app.offset {
        app.offset = at_top;
    } else if height > 0 && at >= app.offset + height {
        app.offset = at + 1 - height;
    }
    app.offset = app.offset.min(all.len().saturating_sub(height));
    app.list_top = area.y;
    let width = area.width as usize;
    let shown: Vec<&Drawn> = all.iter().skip(app.offset).take(height).collect();
    app.lines = shown.iter().map(|d| if let Drawn::Row((r, k)) = d { Some((*r, rows[*k].id)) } else { None }).collect();
    let cut = |s: String| s.chars().take(width).collect::<String>();
    let lines: Vec<Line> = shown
        .into_iter()
        .map(|d| {
            let pos = match d {
                Drawn::Title(t) => return Line::from(Span::styled(cut(t.to_uppercase()), Style::default().bold())),
                Drawn::Separator => return Line::from(Span::styled("─".repeat(width), Style::default().dark_gray())),
                Drawn::Topic(t) => return Line::from(Span::styled(cut(format!(" # {t}")), Style::default().bold())),
                Drawn::Row(pos) => *pos,
            };
            let r = &rows[pos.1];
            // A recent row stands for its whole conversation.
            let whole: Vec<&Item> = if pos.0 { rows.iter().filter(|o| o.flow == r.flow).collect() } else { vec![r] };
            let selected = Some(pos) == cursor;
            let lead = if selected { "›" } else { " " };
            let indent = if pos.0 { "  ".to_string() } else { indent(r.level) };
            let usage = r.usage.map(|p| format!(" {p}%")).unwrap_or_default();
            let room = width.saturating_sub(lead.chars().count() + indent.chars().count() + usage.chars().count() + 2);
            let mut title: String = r.title.chars().take(room).collect();
            if r.title.chars().count() > room && room > 0 {
                title = title.chars().take(room - 1).chain(['…']).collect();
            }
            let pad = room.saturating_sub(title.chars().count());
            title.push_str(&" ".repeat(pad));
            let mut style = Style::default();
            if whole.iter().all(|r| r.state == State::Closed) {
                style = style.dark_gray();
            }
            // Bold in both lists.
            if whole.iter().any(|r| r.shown) {
                style = style.add_modifier(Modifier::BOLD);
            }
            // Reversed only while the keyboard is here. Always reversing
            // looks the same after alt+shift+left as before it.
            if selected && app.focused {
                style = style.add_modifier(Modifier::REVERSED);
            }
            let (warn, cut) = app.budget;
            let meter = match r.usage {
                Some(_) if cut > 0 && r.held >= cut => style.red(),
                Some(_) if r.held >= warn => style.yellow(),
                _ => style,
            };
            // Traffic turns the running mark; the others say something of
            // their own, so they keep their shape and only take the color.
            let moving = whole.iter().any(|r| app.moving.contains(&r.id));
            let (mark, tint) = match whole.iter().map(|r| r.mark()).max_by_key(|m| urgency(m)).unwrap_or(" ") {
                "!" => ("!", style.red().bold()),
                "●" if moving => (MOVING[app.frame % MOVING.len()], style.cyan()),
                m if moving => (m, style.cyan()),
                m => (m, style),
            };
            Line::from(vec![
                Span::styled(format!("{lead}{indent}{title}"), style),
                Span::styled(usage, meter),
                Span::styled(format!(" {mark}"), tint),
            ])
        })
        .collect();
    f.render_widget(Paragraph::new(lines), area);
}

/// What a search found, in place of the lists: a row per chat, and under it
/// where it matched when that is not the title.
fn draw_hits(f: &mut Frame, app: &mut App, rows: &[Item], area: Rect) {
    let width = area.width as usize;
    let height = area.height as usize;
    let cut = |s: &str, room: usize| -> String {
        if s.chars().count() <= room { s.to_string() } else { s.chars().take(room.saturating_sub(1)).chain(['…']).collect() }
    };
    let count = match app.search.hits.len() {
        0 => "NOTHING FOUND".to_string(),
        n => format!("{n} FOUND"),
    };
    let mut all: Vec<(Option<(bool, u32)>, Line)> = vec![(None, Line::from(count.bold()))];
    // The chosen hit's lines; the first hit keeps the heading in view.
    let (mut top, mut end) = (0, 1);
    for (i, h) in app.search.hits.iter().enumerate() {
        let chosen = i == app.search.at;
        if chosen && i > 0 {
            top = all.len();
        }
        let row = rows.iter().find(|r| r.id == h.id);
        let mut style = Style::default();
        if row.is_some_and(|r| r.state == State::Closed) {
            style = style.dark_gray();
        }
        if row.is_some_and(|r| r.shown) {
            style = style.add_modifier(Modifier::BOLD);
        }
        if chosen && app.focused {
            style = style.add_modifier(Modifier::REVERSED);
        }
        let lead = if chosen { "›" } else { " " };
        let room = width.saturating_sub(3);
        let line = format!("{lead}{:<room$} {}", cut(&h.title, room), row.map_or(" ", Item::mark));
        let to = Some((false, h.id));
        all.push((to, Line::from(Span::styled(line, style))));
        if h.field != Field::Title {
            let under = cut(&format!("  {} {}", h.field.name(), h.excerpt), width);
            all.push((to, Line::from(under.dark_gray())));
        }
        if chosen {
            end = all.len();
        }
    }
    let s = &mut app.search;
    if end > s.offset + height {
        s.offset = end - height;
    }
    s.offset = s.offset.min(top);
    app.list_top = area.y;
    let (lines, drawn): (Vec<_>, Vec<_>) = all.into_iter().skip(s.offset).take(height).unzip();
    app.lines = lines;
    f.render_widget(Paragraph::new(drawn), area);
}

/// Where a chat went, on one line of the sidebar.
fn went(id: u32, topic: &str) -> String {
    let mut short: String = topic.chars().take(20).collect();
    if short.len() < topic.len() {
        short.push('…');
    }
    format!("{id} → # {short}")
}

fn load_topics(ctx: &Ctx) -> Result<(Vec<crate::nitty::Nitty>, Topics)> {
    let above = ctx.launch_settings().map_or(crate::config::ShiftCfg::JOIN_ABOVE, |s| s.join_above);
    crate::topics::load_synced(&ctx.store, above)
}

/// The topic typed: its number, else the first whose title holds the text,
/// ignoring case.
pub fn find_topic(topics: &Topics, all: &[crate::nitty::Nitty], text: &str) -> Option<u32> {
    if let Some(c) = text.parse().ok().and_then(|id| topics.get(id)) {
        return Some(c.id);
    }
    let text = text.to_lowercase();
    let holds = |c: &&crate::topics::Topic| Topics::title(c, all).to_lowercase();
    let exact = topics.list.iter().find(|c| holds(c) == text);
    exact.or_else(|| topics.list.iter().find(|c| holds(c).contains(&text))).map(|c| c.id)
}

/// Does what a key asked for.
fn perform(ctx: &Ctx, app: &mut App, action: Action) -> Result<()> {
    match action {
        Action::None => {}
        Action::Show(id) => drop(run::show(ctx, id, true)?),
        Action::Preview(id) => drop(run::show(ctx, id, false)?),
        Action::Answer(key) => {
            if headless::in_main(ctx)?
                && let Some(ws) = ctx.tmux.workspace()?
            {
                ctx.tmux.keys(&ws.main, &[&key])?;
            }
        }
        Action::Compose { other } => {
            // Esc there goes back to the selected chat: the one shown now,
            // which the last reread may not have seen yet.
            if let Some(ws) = ctx.tmux.workspace()?
                && let Some(id) = ctx.tmux.panes()?.into_iter().find(|p| p.id == ws.main).and_then(|p| p.nitty)
            {
                app.cursor = Some(id);
            }
            run::compose(ctx, other)?;
        }
        Action::Move { id, to } => {
            let (all, mut topics) = load_topics(ctx)?;
            let named = if to.is_empty() {
                None
            } else {
                let Some(c) = find_topic(&topics, &all, &to) else {
                    app.status = format!("no topic like \"{to}\"");
                    return Ok(());
                };
                Some(c)
            };
            let now = topics.move_to(id, named)?;
            topics.save(&ctx.store)?;
            if let Some(c) = topics.get(now) {
                app.status = went(id, &Topics::title(c, &all));
            }
        }
        Action::MoveUnder { id, parent } => {
            crate::moves::to(&ctx.store, id, parent)?;
            app.status = match parent {
                Some(p) => format!("{id} → under {p}"),
                None => format!("{id} → top level"),
            };
        }
        Action::Rename { topic, title } => {
            let (_, mut topics) = load_topics(ctx)?;
            topics.rename(topic, &title)?;
            topics.save(&ctx.store)?;
        }
        Action::Search => app.start_search(ctx.store.docs()?),
        Action::Close(id) => app.status = headless::ask_close(ctx, id).says(),
        Action::Continue(id) => {
            let n = ctx.store.continue_from(id, None)?;
            app.cursor = Some(n.id);
            run::show(ctx, n.id, true)?;
        }
        Action::Screen { now } => {
            use crate::headless::Toggled;
            // The chat shown now: the last reread may be older.
            let id = crate::headless::shown(ctx)?;
            app.status = match crate::headless::toggle(ctx, id, now)? {
                Toggled::Busy => {
                    app.pending_r = Some(Instant::now());
                    "A turn is running; alt+shift+r again cuts it.".into()
                }
                Toggled::Off => "`headless` is off: each chat has its own screen.".into(),
                Toggled::Screen => "Its own screen; alt+shift+r goes back.".into(),
                Toggled::Timeline => String::new(),
            };
        }
        Action::Detach => ctx.tmux.detach()?,
        Action::Stay(id) => {
            // The chat that takes the line now: the last reread may be older.
            let id = headless::shown(ctx)?.or(id);
            if let Some(one) = crate::shift::keep_new(ctx)? {
                app.status = format!("{one}: one chat for the whole prompt.");
            } else if let Some(id) = id
                && crate::shift::stay(ctx, id)?
            {
                app.status = format!("{id}: staying in this session.");
            }
        }
    }
    Ok(())
}

pub fn run(ctx: &Ctx) -> Result<()> {
    let mut terminal = ratatui::init();
    let _ = execute!(std::io::stdout(), event::EnableMouseCapture, event::EnableFocusChange, event::EnableBracketedPaste);
    let result = event_loop(ctx, &mut terminal);
    let _ = execute!(std::io::stdout(), event::DisableMouseCapture, event::DisableFocusChange, event::DisableBracketedPaste);
    ratatui::restore();
    result
}

fn event_loop(ctx: &Ctx, terminal: &mut ratatui::DefaultTerminal) -> Result<()> {
    let project = ctx.store.root.file_name().map_or("nanonities".into(), |n| n.to_string_lossy().into_owned());
    let mut app = App::default();
    let settings = ctx.launch_settings();
    if let Ok(s) = &settings {
        app.budget = (s.budget_warn, s.budget_cut);
    }
    let mut idle = crate::idle::Idle::default();
    let mut memory = crate::idle::Memory::default();
    let mut rows = Vec::new();
    let mut loaded: Option<Instant> = None;
    let mut sent = (String::new(), String::new(), String::new());
    let mut selected: Option<Option<u32>> = None;
    let mut net = crate::net::Net::default();
    let started = Instant::now();
    let mut began: Option<u64> = None;
    loop {
        let start = headless::started(&ctx.store).map(|s| s.at);
        if start != began {
            began = start;
            // One that starts over in the middle keeps the chat shown.
            let new = matches!(headless::target(&ctx.store), Some(headless::Target::New { .. }));
            if new && ctx.launch_settings().is_ok_and(|s| s.headless) {
                app.begin();
                loaded = None;
            }
        }
        if loaded.is_none_or(|t| t.elapsed() >= REFRESH) {
            match gather(ctx) {
                Ok(r) => rows = r,
                Err(e) => app.status = format!("{e:#}"),
            }
            app.foot = foot(&rows, 30);
            app.locks = crate::lock::waiting(&ctx.store);
            app.moving = net.moving(&rows.iter().filter_map(|r| Some((r.pid?, r.id))).collect());
            memory.fill(&mut rows);
            if let Err(e) = publish(ctx, &rows, &mut sent) {
                app.status = format!("{e:#}");
            }
            if let Ok(on) = ctx.tmux.this_pane_active() {
                app.focused = on;
            }
            loaded = Some(Instant::now());
            app.settle(&rows);
            if app.status.is_empty() && crate::shift::new_waits(&ctx.store) {
                app.status = "New prompt: a chat per subject; alt+shift+s keeps one.".into();
            }
            if app.status.is_empty()
                && let Ok(ids) = crate::shift::waiting_ids(&ctx.store)
                && let Some((id, budget)) = ids.first()
            {
                app.status = if *budget {
                    format!("{id}: over budget, handoff first; alt+shift+s stays here.")
                } else {
                    format!("{id}: new subject; alt+shift+s stays here.")
                };
            }
        }
        app.frame = (started.elapsed().as_millis() / FRAME.as_millis()) as usize;
        terminal.draw(|f| draw(f, &mut app, &rows, &project))?;
        if selected != Some(app.cursor) {
            match prompt::select(&ctx.store, app.cursor) {
                Ok(()) => selected = Some(app.cursor),
                Err(e) => app.status = format!("{e:#}"),
            }
        }
        let mut action = Action::None;
        // Asked from the right side: what comes of it is told there too.
        let mut right = false;
        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(k) => {
                    right = k.modifiers.contains(KeyModifiers::ALT) && app.input.is_none();
                    if right {
                        app.status.clear();
                    }
                    action = app.key(k, &rows, Instant::now());
                }
                Event::Mouse(m) => match m.kind {
                    MouseEventKind::Down(MouseButton::Left) => action = app.click(m.row, &rows),
                    MouseEventKind::ScrollDown if app.input.is_none() => action = app.step(&rows, 1),
                    MouseEventKind::ScrollUp if app.input.is_none() => action = app.step(&rows, -1),
                    _ => {}
                },
                Event::Paste(s) => app.paste(&s),
                Event::FocusGained => app.focused = true,
                Event::FocusLost => app.focused = false,
                _ => {}
            }
        }
        // A close tells it itself.
        right &= !matches!(action, Action::Close(_));
        let tell = |app: &App| {
            if right && !app.status.is_empty() {
                let _ = headless::tell(ctx, &Told::Note(app.status.clone()));
            }
        };
        if action == Action::None {
            tell(&app);
            if let Some(done) = crate::shift::split_new(ctx).transpose() {
                app.status = done.map_or_else(|e| format!("{e:#}"), |new| format!("new prompt opened {}.", ids_of(&new)));
                loaded = None;
            }
            if let Ok(due) = crate::shift::due(&ctx.store) {
                for (id, _, budget) in due {
                    let done = if budget {
                        crate::shift::ask_handoff(ctx, id).map(|()| format!("{id}: over budget; writing its handoff."))
                    } else {
                        crate::shift::commit(ctx, id).map(|new| {
                            format!("{id}: new subject opened {}.", ids_of(&new))
                        })
                    };
                    app.status = done.unwrap_or_else(|e| format!("{e:#}"));
                    loaded = None;
                }
            }
            if let Ok(ready) = crate::shift::handoffs_ready(&ctx.store) {
                for id in ready {
                    app.status = match crate::shift::commit_handoff(ctx, id) {
                        Ok(child) => format!("{id}: handed off to {child}."),
                        Err(e) => format!("{e:#}"),
                    };
                    loaded = None;
                }
            }
            if let Ok(ready) = crate::closing::builds_ready(&ctx.store) {
                for id in ready {
                    app.status = match crate::closing::start_build(ctx, id) {
                        Ok(child) => format!("{id} closed; {child} builds it."),
                        Err(e) => format!("{id}: the build did not start: {e:#}"),
                    };
                    loaded = None;
                }
            }
            // Last, so that nothing above is still pending. The row's mark
            // tells which ended.
            if let Ok(s) = &settings
                && idle.tick(ctx, &rows, &app.moving, s.idle, crate::clock::seconds()).is_ok_and(|ended| !ended.is_empty())
            {
                loaded = None;
            }
        }
        if action != Action::None {
            if let Err(e) = perform(ctx, &mut app, action) {
                app.status = format!("{e:#}");
            }
            tell(&app);
            loaded = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Modifier;

    fn item(id: u32, parent: Option<u32>, level: usize, state: State, wrote: u64) -> Item {
        Item {
            id,
            parent,
            level,
            title: format!("t{id}"),
            state,
            run: if state == State::Open { Run::Running } else { Run::None },
            pid: None,
            has_return: false,
            wrote,
            waiting: false,
            asks: false,
            shown: false,
            usage: None,
            held: 0,
            stats: crate::stats::Row::default(),
            topic: None,
            flow: id,
        }
    }

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn enter() -> KeyEvent {
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
    }

    fn alt(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT | KeyModifiers::SHIFT)
    }

    fn ids(rows: &[Item]) -> Vec<u32> {
        rows.iter().map(|r| r.id).collect()
    }

    fn screen(app: &mut App, rows: &[Item], height: u16) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(30, height)).unwrap();
        term.draw(|f| draw(f, app, rows, "proj")).unwrap();
        (0..height).map(|y| (0..30).map(|x| term.backend().buffer()[(x, y)].symbol().to_string()).collect()).collect()
    }

    #[test]
    fn after_an_empty_start_no_row_is_selected_until_one_is_chosen() {
        let mut rows = vec![item(1, None, 1, State::Open, 10), item(2, None, 1, State::Open, 20)];
        rows[0].shown = true;
        let mut app = App::default();
        app.settle(&rows);
        assert_eq!(app.cursor, Some(1));
        app.begin();
        // The last reread before the timeline changed, then the ones after.
        app.settle(&rows);
        rows[0].shown = false;
        app.settle(&rows);
        app.settle(&rows);
        assert_eq!(app.cursor, None);
        assert!(!screen(&mut app, &rows, 24).iter().any(|l| l.starts_with('›')));
        assert_eq!(app.key(key('x'), &rows, Instant::now()), Action::None);
        assert_eq!(app.step(&rows, 1), Action::Preview(2), "the first row");
        app.begin();
        app.settle(&rows);
        // Chosen on the right side.
        rows[0].shown = true;
        app.settle(&rows);
        assert_eq!(app.cursor, Some(1));
    }

    #[test]
    fn answers_go_to_the_timeline_from_here_too() {
        let rows = vec![item(1, None, 1, State::Open, 10)];
        let mut app = App { cursor: Some(1), ..App::default() };
        let t = Instant::now();
        for c in "yangolmv19".chars() {
            assert_eq!(app.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT), &rows, t), Action::Answer(format!("M-{c}")));
        }
        assert_eq!(app.key(alt('A'), &rows, t), Action::Answer("M-A".into()));
        assert_eq!(app.key(alt('N'), &rows, t), Action::Compose { other: false }, "alt+shift+n is still the new prompt");
        app.key(key('m'), &rows, t);
        assert_eq!(app.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::ALT), &rows, t), Action::None, "while something is typed here");
    }

    #[test]
    fn topics_keep_creation_order_recent_follows_the_users_writing() {
        let mut items = vec![
            item(1, None, 1, State::Closed, 10),
            item(2, None, 1, State::Open, 99),
            item(3, None, 1, State::Open, 20),
            item(4, Some(1), 2, State::Open, 50),
            item(5, Some(1), 2, State::Open, 1),
        ];
        items[0].topic = Some((1, "rust".into()));
        items[1].topic = Some((2, "cooking".into()));
        items[2].topic = Some((1, "rust".into()));
        let rows = order(items);
        assert_eq!(ids(&rows), [1, 4, 5, 3, 2], "closed rows stay in place; activity sorts nothing");
        let recent: Vec<u32> = recent(&rows).into_iter().map(|k| rows[k].id).collect();
        assert_eq!(recent, [2, 4, 3, 1, 5]);
        let many: Vec<Item> = (1..=20).map(|i| item(i, None, 1, State::Open, u64::from(i))).collect();
        assert_eq!(super::recent(&many).len(), RECENT);
    }

    #[test]
    fn a_conversation_is_one_recent_row_with_its_most_urgent_mark() {
        // 1, 2, 3 in a row, under different parents; 4 from a new prompt.
        let mut rows = vec![item(1, None, 1, State::Open, 10), item(2, Some(4), 2, State::Open, 20), item(3, None, 1, State::Open, 30), item(4, None, 1, State::Open, 25)];
        for r in &mut rows[..3] {
            (r.flow, r.waiting) = (1, true);
        }
        rows[3].waiting = true;
        let rows = order(rows);
        assert_eq!(recent(&rows).into_iter().map(|k| rows[k].id).collect::<Vec<_>>(), [3, 4]);
        let last = |rows: &[Item], y: usize| screen(&mut App::default(), rows, 24)[y].trim_end().to_string();
        assert!(last(&rows, 2).contains("t3") && last(&rows, 2).ends_with('◆'), "{}", last(&rows, 2));
        assert!(last(&rows, 4).starts_with('─'), "two rows, then every chat");
        assert_eq!((6..14).filter(|y| last(&rows, *y).contains(" t")).count(), 4);
        let mut busy = rows.clone();
        let at = |rows: &[Item], id| rows.iter().position(|r| r.id == id).unwrap();
        let (one, two) = (at(&rows, 1), at(&rows, 2));
        busy[two].waiting = false;
        assert!(last(&busy, 2).ends_with('●'));
        busy[one].asks = true;
        assert!(last(&busy, 2).contains("t3") && last(&busy, 2).ends_with('!'));
        assert!(last(&busy, 3).ends_with('◆'), "4 is another conversation");
    }

    #[test]
    fn chats_waiting_for_a_lock_have_a_line_each() {
        let rows = vec![item(1, None, 1, State::Open, 0)];
        let mut app = App { locks: vec![(1, "db".into())], ..App::default() };
        let has = |s: &[String], t: &str| s.iter().any(|l| l.trim_end() == t);
        assert!(has(&screen(&mut app, &rows, 20), "1: waiting for lock db"));
        app.locks = (1..=5).map(|i| (i, "db".into())).collect();
        let s = screen(&mut app, &rows, 20);
        assert!(has(&s, "2: waiting for lock db") && has(&s, "3 more wait for a lock"), "{s:?}");
        app.locks.clear();
        assert!(!screen(&mut app, &rows, 20).iter().any(|l| l.contains("lock")));
    }

    #[test]
    fn marks() {
        let mut i = item(1, None, 1, State::Open, 0);
        assert_eq!(i.mark(), "●");
        i.waiting = true;
        assert_eq!(i.mark(), "◆");
        i.asks = true;
        assert_eq!(i.mark(), "!");
        i.has_return = true;
        assert_eq!(i.mark(), "!", "it still cannot go on");
        i.has_return = false;
        i.run = Run::Ended;
        assert_eq!(i.mark(), "◌");
        i.has_return = true;
        assert_eq!(i.mark(), "↩");
        i.state = State::Proposed;
        assert_eq!(i.mark(), "○");
    }

    #[test]
    fn traffic_turns_the_running_mark_and_only_colors_the_others() {
        let mut rows = vec![item(1, None, 1, State::Open, 0), item(2, None, 1, State::Open, 0), item(3, None, 1, State::Open, 0)];
        rows[1].waiting = true;
        let mut app = App { moving: BTreeSet::from([1, 2]), ..App::default() };
        let marks = |app: &mut App| -> Vec<String> {
            let lines = screen(app, &rows, 20);
            (1..=3).map(|i| lines.iter().rfind(|l| l.contains(&format!("t{i}"))).unwrap().trim_end().chars().last().unwrap().to_string()).collect()
        };
        assert_eq!(marks(&mut app), [MOVING[0], "◆", "●"]);
        app.frame = 11;
        assert_eq!(marks(&mut app), [MOVING[1], "◆", "●"]);
    }

    #[test]
    fn a_blocked_chat_is_red_and_counted_on_top() {
        let mut rows: Vec<Item> = (1..=3).map(|i| item(i, None, 1, State::Open, 0)).collect();
        let mut app = App::default();
        assert_eq!(screen(&mut app, &rows, 20)[0].trim_end(), "  proj");
        (rows[0].waiting, rows[0].asks) = (true, true);
        (rows[2].waiting, rows[2].asks) = (true, true);
        rows[1].waiting = true;
        let mut term = Terminal::new(TestBackend::new(30, 20)).unwrap();
        term.draw(|f| draw(f, &mut app, &rows, "proj")).unwrap();
        let b = term.backend().buffer();
        let line = |y: u16| (0..30).map(|x| b[(x, y)].symbol()).collect::<String>();
        assert!(line(0).ends_with(" ! 2 "), "{:?}", line(0));
        let last = |y: u16| (0..30).rev().map(|x| &b[(x, y)]).find(|c| c.symbol() != " ").map(|c| (c.symbol().to_string(), c.fg)).unwrap();
        let marks: Vec<_> = (2..=4).map(last).collect();
        let red = ratatui::style::Color::Red;
        assert_eq!(marks.iter().filter(|m| **m == ("!".to_string(), red)).count(), 2, "{marks:?}");
        assert!(marks.iter().any(|m| m.0 == "◆" && m.1 != red));
    }

    #[test]
    fn n_asks_for_the_new_prompt_and_its_topic_is_told_once() {
        let t = Instant::now();
        let mut app = App::default();
        app.settle(&[]);
        assert!(app.input.is_none(), "the first prompt is written in the main area");
        assert_eq!(app.key(key('n'), &[], t), Action::Compose { other: false });
        let mut rows = vec![item(1, None, 1, State::Open, 0)];
        rows[0].shown = true;
        rows[0].topic = Some((1, "rust".into()));
        app.settle(&rows);
        assert_eq!((app.cursor, app.status.as_str()), (Some(1), "1 → # rust"));
        assert_eq!(app.key(key('N'), &rows, t), Action::None, "there is no new topic by hand");
        app.settle(&rows);
        assert_eq!(app.status, "");
    }

    #[test]
    fn m_moves_a_chat_and_t_renames_its_topic() {
        let mut rows = order(vec![item(1, None, 1, State::Open, 0), item(2, Some(1), 2, State::Open, 0)]);
        rows[0].topic = Some((3, "rust".into()));
        let t = Instant::now();
        let mut app = App { cursor: Some(1), ..App::default() };
        app.key(key('m'), &rows, t);
        assert_eq!(app.key(enter(), &rows, t), Action::Move { id: 1, to: String::new() });
        assert_eq!(app.key(key('r'), &rows, t), Action::None);
        assert!(app.input.is_none(), "r only opens a harness's own screen, with alt+shift");
        app.key(key('t'), &rows, t);
        assert_eq!(app.input.as_ref().unwrap().text, "rust");
        app.key(key('y'), &rows, t);
        assert_eq!(app.key(enter(), &rows, t), Action::Rename { topic: 3, title: "rusty".into() });
        app.cursor = Some(2);
        app.key(key('m'), &rows, t);
        assert_eq!(app.key(enter(), &rows, t), Action::MoveUnder { id: 2, parent: None });
        for (id, typed, want) in [
            (2, ">1", Action::MoveUnder { id: 2, parent: Some(1) }),
            (1, "> 42", Action::MoveUnder { id: 1, parent: Some(42) }),
            (1, "rust", Action::Move { id: 1, to: "rust".into() }),
            (2, "rust", Action::None),
            (1, ">x", Action::None),
        ] {
            app.cursor = Some(id);
            app.key(key('m'), &rows, t);
            app.paste(typed);
            assert_eq!(app.key(enter(), &rows, t), want, "{typed}");
            assert_eq!(app.status.is_empty(), want != Action::None, "{typed}");
        }
    }

    #[test]
    fn the_cursor_walks_both_lists_and_follows_a_new_shown_nitty() {
        let mut rows = vec![item(1, None, 1, State::Open, 1), item(2, Some(1), 2, State::Closed, 2)];
        let t = Instant::now();
        let mut app = App::default();
        app.settle(&rows);
        // Recent: 2, 1. Then by topic: 1, 2.
        assert_eq!((app.cursor, app.in_recent), (Some(1), true));
        assert_eq!(app.key(key('k'), &rows, t), Action::Preview(2));
        assert_eq!(app.key(key('k'), &rows, t), Action::None, "at the top");
        app.key(key('j'), &rows, t);
        assert_eq!(app.key(key('j'), &rows, t), Action::None, "the same nitty, in the other list");
        assert_eq!((app.cursor, app.in_recent), (Some(1), false));
        assert_eq!(app.key(key('j'), &rows, t), Action::Preview(2));
        assert_eq!(app.key(key('c'), &rows, t), Action::None);
        rows[1].has_return = true;
        assert_eq!(app.key(key('c'), &rows, t), Action::Continue(2));
        assert_eq!(app.key(enter(), &rows, t), Action::Show(2));

        rows.push(item(3, Some(1), 2, State::Open, 3));
        rows[2].shown = true;
        app.settle(&rows);
        assert_eq!((app.cursor, app.in_recent), (Some(3), true), "a cut's reply takes the cursor");
        app.key(key('j'), &rows, t);
        app.settle(&rows);
        assert_eq!(app.cursor, Some(2), "and it stays where the user moves it");
    }

    #[test]
    fn alt_shift_keys_act_on_the_shown_nitty() {
        let mut rows = vec![item(1, None, 1, State::Open, 0), item(2, Some(1), 2, State::Open, 0)];
        rows[1].shown = true;
        let t = Instant::now();
        let mut app = App { cursor: Some(1), ..App::default() };

        assert_eq!(app.key(alt('N'), &rows, t), Action::Compose { other: false });
        assert_eq!(app.key(alt('H'), &rows, t), Action::Compose { other: true });
        // Alt never types, nor leaves an input being typed.
        app.cursor = Some(1);
        app.key(key('m'), &rows, t);
        app.key(key('h'), &rows, t);
        for c in ['N', 'X', 'H'] {
            assert_eq!(app.key(alt(c), &rows, t), Action::None);
        }
        assert_eq!(app.input.take().unwrap().text, "h");

        app.cursor = Some(1);
        assert_eq!(app.key(alt('X'), &rows, t), Action::Close(2));
        app.cursor = Some(1);
        assert_eq!(app.key(key('x'), &rows, t), Action::Close(1));

        rows[1].state = State::Closed;
        rows[1].has_return = true;
        app.cursor = Some(1);
        assert_eq!(app.key(alt('C'), &rows, t), Action::Continue(2));
        assert_eq!(app.key(alt('Q'), &rows, t), Action::None);
    }

    #[test]
    fn the_indent_stops_at_three_steps_then_shows_the_depth() {
        assert_eq!(indent(1), "  ");
        assert_eq!(indent(3), "      ");
        assert_eq!(indent(5), "      ↳5 ");
        assert_eq!(indent(17), "      ↳17 ");
    }

    #[test]
    fn the_meter_warns_then_marks_the_cut() {
        let mut rows = vec![item(1, None, 1, State::Open, 3), item(2, None, 1, State::Open, 2), item(3, None, 1, State::Open, 1)];
        // By tokens, not by the percent: the last one has a 1M window.
        (rows[0].usage, rows[0].held) = (Some(30), 60_000);
        (rows[1].usage, rows[1].held) = (Some(40), 80_000);
        (rows[2].usage, rows[2].held) = (Some(21), 210_000);
        let mut app = App { budget: (70_000, 100_000), ..App::default() };
        let mut term = Terminal::new(TestBackend::new(30, 16)).unwrap();
        term.draw(|f| draw(f, &mut app, &rows, "proj")).unwrap();
        let color = |y: u16| term.backend().buffer()[(26, y)].style().fg;
        use ratatui::style::Color::{Red, Reset, Yellow};
        assert_eq!((color(2), color(3), color(4)), (Some(Reset), Some(Yellow), Some(Red)));
    }

    #[test]
    fn search_filters_while_typing_and_esc_leaves_the_lists_as_they_were() {
        let t = Instant::now();
        let code = |c| KeyEvent::new(c, KeyModifiers::NONE);
        let rows: Vec<Item> = (1..=20).map(|i| item(i, None, 1, if i == 3 { State::Closed } else { State::Open }, u64::from(i))).collect();
        let docs = || -> Vec<Doc> {
            let seed = |i| if i % 2 == 1 { "about jokes, long enough to be cut" } else { "" };
            (1..=20).map(|i| Doc::new(i, &format!("t{i}"), seed(i), "")).collect()
        };
        let mut app = App { cursor: Some(12), focused: true, ..App::default() };
        let before = screen(&mut app, &rows, 16);
        // Scrolled up by hand, so the cursor is not on the last line.
        app.key(key('k'), &rows, t);
        app.key(key('k'), &rows, t);
        let lists = screen(&mut app, &rows, 16);
        assert_ne!(before, lists);

        assert_eq!(app.key(key('/'), &rows, t), Action::Search);
        app.start_search(docs());
        screen(&mut app, &rows, 16);
        for c in ['j', 'o', 'k', 'e'] {
            assert_eq!(app.key(key(c), &rows, t), Action::None);
        }
        let s = screen(&mut app, &rows, 16);
        assert_eq!(s[1].trim_end(), "10 FOUND");
        assert!(s[2].starts_with("›t19") && s[3].starts_with("  seed …out jokes, long eno…"), "{s:?}");
        for _ in 0..30 {
            assert_eq!(app.key(code(KeyCode::Down), &rows, t), Action::None);
        }
        let s = screen(&mut app, &rows, 16);
        assert!(s.iter().any(|l| l.starts_with("›t1 ")), "the chosen one stays in view: {s:?}");
        app.settle(&rows);
        assert_eq!(app.key(code(KeyCode::Esc), &rows, t), Action::None);
        assert_eq!(screen(&mut app, &rows, 16), lists);
        assert_eq!(app.cursor, Some(10));

        // Enter shows the chosen chat, a closed one too, at its place under
        // its topic; with nothing found it does nothing.
        app.start_search(docs());
        app.paste("jokes\n");
        for _ in 0..8 {
            app.key(code(KeyCode::Down), &rows, t);
        }
        app.key(key('x'), &rows, t);
        assert_eq!(app.key(enter(), &rows, t), Action::None);
        assert!(screen(&mut app, &rows, 16)[1].starts_with("NOTHING FOUND"));
        app.key(code(KeyCode::Backspace), &rows, t);
        for _ in 0..8 {
            app.key(code(KeyCode::Down), &rows, t);
        }
        assert_eq!(app.key(enter(), &rows, t), Action::Show(3));
        assert_eq!((app.cursor, app.in_recent, app.input.is_none()), (Some(3), false, true));

        // A click on a hit, on either of its lines, shows it.
        app.start_search(docs());
        app.paste("jokes");
        screen(&mut app, &rows, 16);
        assert_eq!(app.click(1, &rows), Action::None);
        assert_eq!(app.click(5, &rows), Action::Show(17));
        assert!(app.input.is_none());
    }

    #[test]
    fn titles_are_the_first_line_cut() {
        assert_eq!(title_of("\n  Fix the build  \nmore"), "Fix the build");
        let long = "a".repeat(80);
        assert_eq!(title_of(&long).chars().count(), 60);
    }

    #[test]
    fn renders_recent_chats_above_the_topics() {
        let mut items = vec![
            item(1, None, 1, State::Open, 1),
            item(2, Some(1), 2, State::Open, 3),
            item(3, None, 1, State::Proposed, 2),
        ];
        items[0].topic = Some((1, "rust".into()));
        items[2].topic = Some((2, "cooking".into()));
        let mut rows = order(items);
        rows[1].shown = true;
        let mut app = App { cursor: Some(2), in_recent: true, focused: true, ..App::default() };
        let mut term = Terminal::new(TestBackend::new(30, 18)).unwrap();
        term.draw(|f| draw(f, &mut app, &rows, "proj")).unwrap();
        let line = |y: u16| (0..30).map(|x| term.backend().buffer()[(x, y)].symbol().to_string()).collect::<String>();
        let bold = |y: u16| term.backend().buffer()[(3, y)].style().add_modifier.contains(Modifier::BOLD);
        assert!(line(0).starts_with('\u{258c}') && line(0).contains("proj"), "{:?}", line(0));
        assert_eq!(line(1).trim_end(), "RECENT CHATS");
        assert!(line(2).starts_with("\u{203a}  t2"), "{:?}", line(2));
        assert!(line(3).starts_with("   t3") && line(3).trim_end().ends_with('\u{25cb}'), "{:?}", line(3));
        assert!(line(4).starts_with("   t1"), "{:?}", line(4));
        assert!(line(5).starts_with('─'));
        assert_eq!(line(6).trim_end(), "CHATS BY TOPIC");
        assert_eq!(line(7).trim_end(), " # rust");
        assert!(line(8).starts_with("   t1"), "{:?}", line(8));
        assert!(line(9).starts_with("     t2"), "{:?}", line(9));
        assert_eq!(line(10).trim_end(), " # cooking");
        assert!(line(11).starts_with("   t3"), "{:?}", line(11));
        assert!(bold(2) && bold(9), "the open chat is bold in both lists");
        assert!(!bold(4) && !bold(8));
        assert!(line(12).contains("n new prompt") && line(14).contains("t topic"));
        assert_eq!([line(15), line(16), line(17)].map(|l| l.trim_end().to_string()), ["alt+shift: n new  x close", "c continue  h harness  s stay", "r own screen  ←→↑↓"]);
        // A click on a heading does nothing; on a row it shows that nitty.
        assert_eq!(app.click(7, &rows), Action::None);
        assert_eq!(app.click(11, &rows), Action::Show(3));
        assert!(!app.in_recent);
        let s = screen(&mut app, &rows, 18);
        assert!(s[11].starts_with("›  t3"), "{:?}", s[11]);
    }
}
