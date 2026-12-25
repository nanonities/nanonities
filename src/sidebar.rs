//! `n8s sidebar`: the list on the left of the workspace.
//!
//! The conversations (`flow.rs`), the one the user wrote in last on top, each
//! with its state on a second line: first those that work, ask or did not
//! start, then the finished, stopped and closed ones. Activity moves nothing: it only changes the
//! mark and the second line. It
//! rereads the store and tmux every second and holds no state of its own
//! beyond the cursor, whether it has the keyboard and an input being typed.
//! It also writes which chat is selected, for the other
//! panes. The title bar and the selected row light up only while this pane
//! has the keyboard: otherwise moving here changes nothing visible.

use crate::activity::{Parts, Reading, Sampler, Watched};
use crate::drive::{Call, Job};
use crate::headless::{self, CONFIRM, Told};
use crate::nitty::{ASKING, Nitty, RETURN, State, WAITING};
use crate::prompt;
use crate::run::{self, Ctx};
use crate::search::{self, Doc, Field, Hit};
use crate::timeline::cut;
use crate::topics::{Id, Topics};
use anyhow::Result;
use ratatui::crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::{Frame, crossterm::execute};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

const REFRESH: Duration = Duration::from_secs(1);
/// How many lines the chats waiting for a lock may take. A starting value.
const LOCK_LINES: usize = 3;
/// A search hit's excerpt: what fits after `  return ` in 30 columns.
const EXCERPT: usize = 21;
/// The mark of a running session with network traffic, one per `FRAME`.
const MOVING: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const FRAME: Duration = Duration::from_millis(100);

/// The mark of a chat with jobs in the background, one per `TURN` frames.
const TURNING: [&str; 4] = ["◐", "◓", "◑", "◒"];
const TURN: usize = 4;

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
    /// What runs in the background, when its turn ended and it asks nothing.
    pub jobs: Vec<Job>,
    /// The tool calls of its turn that run now.
    pub calls: Vec<Call>,
    /// The harness's process, if its driver said it.
    pub harness: u32,
    /// What it asks: inside a turn, or at the end of its last reply.
    pub question: Option<String>,
    /// When it began to run, or its turn ended, in seconds since the epoch;
    /// 0 when no turn did.
    pub since: u64,
    /// In the main area.
    pub shown: bool,
    /// Context fraction, 0–100: a claude transcript's, or a pi turn's.
    pub usage: Option<u8>,
    /// The tokens of context it holds, for the color of `usage`.
    pub held: u64,
    /// The numbers for the status bar and the sidebar's foot.
    pub stats: crate::stats::Row,
    /// The topic its top-level nitty is in: its id and title.
    pub topic: Option<(Id, String)>,
    /// Its conversation: the id of the first chat of it.
    pub flow: u32,
}

impl Item {
    pub fn mark(&self) -> &'static str {
        match (self.state, self.run) {
            (State::Proposed, _) => "○",
            (State::Open, Run::Running) if self.asks => "!",
            // Before the return: a build waits for them.
            (State::Open, Run::Running) if !self.jobs.is_empty() => "◐",
            _ if self.has_return => "↩",
            (State::Open, Run::Running) if self.waiting && self.question.is_some() => "◆",
            (State::Open, Run::Running) if self.waiting => "✓",
            (State::Open, Run::Running) => "●",
            (State::Open, _) => "◌",
            (State::Closed, _) => " ",
        }
    }

    /// Its state in words, for the line under the title. `now` in seconds
    /// since the epoch.
    fn says(&self, now: u64) -> String {
        match (self.state, self.run) {
            (State::Proposed, _) => "not started".into(),
            (State::Closed, _) => "closed".into(),
            _ if self.waiting => match &self.question {
                Some(q) => format!("asks: {q}"),
                None if self.asks => "waits for your answer".into(),
                None if self.since == 0 && self.run == Run::Running => "waiting for you".into(),
                None if self.since == 0 => "stopped".into(),
                None => format!("finished · {}", crate::clock::local(self.since, now)),
            },
            (State::Open, Run::Running) if !self.jobs.is_empty() => {
                crate::activity::jobs_say(&self.jobs, None, now, usize::MAX)
            }
            (State::Open, Run::Running) => match now.saturating_sub(self.since) {
                0..60 => "running".into(),
                s @ 60..3600 => format!("running · {} min", s / 60),
                s @ 3600..86_400 => format!("running · {} h", s / 3600),
                s => format!("running · {} d", s / 86_400),
            },
            (State::Open, _) => "stopped".into(),
        }
    }
}

impl Item {
    /// In a turn, or with jobs in the background: something other than the
    /// user has to move.
    fn works(&self) -> bool {
        self.state == State::Open && self.run == Run::Running && !self.waiting
    }

    /// The line under the title in `room` columns, live while the chat works.
    fn live_says(&self, r: Option<&Reading>, now: u64, room: usize) -> Parts {
        let live = match self.works() {
            true if self.jobs.is_empty() => crate::activity::turn_says(&self.calls, r, now, room),
            true => Some(vec![(crate::activity::jobs_say(&self.jobs, r, now, room), false)]),
            false => None,
        };
        live.unwrap_or_else(|| vec![(self.says(now), false)])
    }

    /// Whether its row is in "Recent chats": it works, needs the user or did
    /// not start. What is finished, stopped or closed is below.
    fn current(&self) -> bool {
        match self.state {
            State::Proposed => true,
            State::Closed => false,
            // As in `says`: a turn that ended without a question is finished.
            State::Open if self.waiting => {
                self.asks || self.question.is_some() || (self.since == 0 && self.run == Run::Running)
            }
            State::Open => self.run == Run::Running,
        }
    }
}

/// The chat whose state stands for the whole conversation of `r`, its latest
/// one: the most urgent, else `r`. An older one counts only in the middle of
/// a turn: a question its last turn ended with was left behind.
fn speaks<'a>(rows: &'a [Item], r: &'a Item) -> &'a Item {
    rows.iter()
        .filter(|o| o.flow == r.flow && (o.id == r.id || midturn(o.mark())))
        .max_by_key(|o| (urgency(o.mark()), o.id == r.id, o.wrote))
        .unwrap_or(r)
}

/// Whether a chat with this mark works, or cannot go on without the user.
pub(crate) fn midturn(mark: &str) -> bool {
    matches!(mark, "!" | "●" | "◐")
}

/// How much a mark matters among those of one conversation: what cannot go on
/// without the user, what works, what asks, what has jobs in the background,
/// what is finished, then the rest. In one chat the jobs come before the
/// question; those of another chat do not hide it.
pub(crate) fn urgency(mark: &str) -> usize {
    ["!", "●", "◆", "◐", "✓", "○", "◌", "↩"]
        .iter()
        .rev()
        .position(|m| *m == mark)
        .map_or(0, |i| i + 1)
}

/// The rows of "Recent chats" and of "Closed chats", the newest line on top: of
/// each conversation the chat the user wrote in last. The state its row shows
/// decides the section (`Item::current`).
fn sections(rows: &[Item]) -> [Vec<usize>; 2] {
    let when = |k: usize| (rows[k].wrote, rows[k].id);
    let mut heads: BTreeMap<u32, usize> = BTreeMap::new();
    for (k, row) in rows.iter().enumerate() {
        let head = heads.entry(row.flow).or_insert(k);
        if when(k) > when(*head) {
            *head = k;
        }
    }
    let mut heads: Vec<usize> = heads.into_values().collect();
    heads.sort_by_key(|k| std::cmp::Reverse(when(*k)));
    let (live, done) = heads.into_iter().partition(|k| speaks(rows, &rows[*k]).current());
    [live, done]
}

/// The rows of both sections in one list, as the cursor walks them.
pub fn listed(rows: &[Item]) -> Vec<usize> {
    sections(rows).concat()
}

/// How long after claude's hook its question may take to be on screen.
const DRAWN: Duration = Duration::from_secs(3);

/// Whether claude, in its own screen, waits for an answer in the middle of a
/// turn. The hook tells that a question opens; no hook tells that it was
/// answered, so the screen does: claude's input is back.
fn asking(ctx: &Ctx, n: &Nitty, pane: &str) -> bool {
    let file = n.file(ASKING);
    let Ok(since) = std::fs::metadata(&file).and_then(|m| m.modified()) else {
        return false;
    };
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
    let by_id: BTreeMap<u32, _> = panes
        .iter()
        .filter(|p| p.role == "nitty")
        .filter_map(|p| Some((p.nitty?, p)))
        .collect();
    let above = ctx
        .launch_settings()
        .map_or(crate::config::ShiftCfg::JOIN_ABOVE, |s| s.join_above);
    let (all, topics) = crate::topics::load_synced(&ctx.store, above)?;
    let flows = crate::flow::Flows::new(&all);
    let topic_of = |n: &crate::nitty::Nitty| {
        let top = n.ancestors.first().copied().unwrap_or(n.id);
        topics
            .of(top)
            .map(|c| (c.id.clone(), crate::topics::Topics::title(c, &all)))
    };
    Ok(all
        .iter()
        .map(|n| {
            let pane = by_id.get(&n.id);
            let running = pane.is_some_and(|p| p.state == "running" && !p.dead);
            let run = match n.meta.state {
                State::Open if running => Run::Running,
                State::Open => Run::Ended,
                _ => Run::None,
            };
            let usage = crate::usage::of(&ctx.store.root, n);
            let live = (n.meta.state == State::Open && crate::drive::driven(n)).then(|| crate::drive::Live::load(n));
            let ask = live.as_ref().and_then(|l| l.asks.first());
            let asks = ask.is_some() || pane.is_some_and(|p| run == Run::Running && asking(ctx, n, &p.id));
            let ended = std::fs::metadata(n.file(WAITING)).ok();
            let jobs = live
                .as_ref()
                .filter(|l| !asks && !l.busy)
                .map(|l| l.jobs.clone())
                .unwrap_or_default();
            let (calls, harness) = live.as_ref().map_or((Vec::new(), 0), |l| (l.calls.clone(), l.harness));
            let wrote = n.last_write();
            let question = match ask {
                Some(a) => Some(
                    a.questions
                        .first()
                        .map_or(if a.wants.is_empty() { &a.title } else { &a.wants }, |q| &q.text)
                        .clone(),
                ),
                None if !asks && jobs.is_empty() && ended.is_some() && n.meta.state == State::Open => {
                    crate::thread::question(&ctx.store.root, n)
                }
                None => None,
            };
            let since = match &ended {
                // Not empty: no turn ended (`RESUMED`).
                Some(m) if m.len() > 0 => 0,
                Some(m) => m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs()),
                None => live
                    .as_ref()
                    .filter(|l| l.busy)
                    .and_then(|l| crate::clock::parse(&l.since))
                    .unwrap_or(wrote / 1000),
            };
            let mut item = Item {
                id: n.id,
                parent: n.parent(),
                level: n.level(),
                title: n.meta.title.clone(),
                state: n.meta.state,
                run,
                pid: pane.filter(|_| run == Run::Running).and_then(|p| p.pid),
                has_return: std::fs::metadata(n.file(RETURN)).is_ok_and(|m| m.len() > 0),
                wrote,
                waiting: asks || (jobs.is_empty() && ended.is_some()),
                asks,
                jobs,
                calls,
                harness,
                question,
                since,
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
        .collect())
}

/// Writes the status bar's two lines into tmux: the shown nitty's on the
/// main pane, the global one on the session. Only what changed is sent.
pub fn publish(ctx: &Ctx, rows: &[Item], sent: &mut (String, String, String)) -> Result<()> {
    let Some(ws) = ctx.tmux.workspace()? else { return Ok(()) };
    let now = crate::clock::seconds();
    // tmux reads `#` in a border line as a format.
    let line = rows
        .iter()
        .find(|r| r.shown)
        .map(|r| crate::stats::nitty_line(&r.stats, now).replace('#', ""))
        .unwrap_or_default();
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
    Compose {
        other: bool,
    },
    /// Moves a chat to the topic named; empty for a new one.
    Move {
        id: u32,
        to: String,
    },
    /// Moves a chat or a reply under another one; to the top without one.
    MoveUnder {
        id: u32,
        parent: Option<u32>,
    },
    Rename {
        topic: Id,
        title: String,
    },
    /// Shows or hides the map above the timeline.
    Map,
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
    Screen {
        now: bool,
    },
}

/// What the input being typed is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Move(u32),
    Rename(Id),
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
    /// The nitty that each line of the list as last drawn selects; none on a
    /// heading or a blank line.
    lines: Vec<Option<u32>>,
    /// The map is on, and where its button was last drawn.
    pub map: bool,
    button: Rect,
    /// Averages and cache reads per day, when any nitty has numbers.
    pub foot: Option<Foot>,
    /// The tokens of context where a row warns and where the budget cut
    /// falls.
    pub budget: (u64, u64),
    /// The chats outside a turn whose session has network traffic now.
    pub moving: BTreeSet<u32>,
    /// What each chat at work does now (`activity.rs`).
    pub readings: BTreeMap<u32, Reading>,
    /// Which of `MOVING` is drawn; it only grows.
    pub frame: usize,
    /// The chats waiting for a lock (`n8s lock`), and the lock's name.
    pub locks: Vec<(u32, String)>,
}

impl Default for App {
    fn default() -> Self {
        App {
            cursor: None,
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
            map: false,
            button: Rect::default(),
            foot: None,
            budget: (crate::config::BudgetCfg::WARN, crate::config::BudgetCfg::CUT),
            moving: BTreeSet::new(),
            readings: BTreeMap::new(),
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

    /// The cursor's place in the list: that of its conversation.
    fn position(&self, rows: &[Item], list: &[usize]) -> Option<usize> {
        let flow = self.selected(rows)?.flow;
        list.iter().position(|k| rows[*k].flow == flow)
    }

    /// `n8s` started empty (The composer, point 20).
    pub fn begin(&mut self) {
        (self.cursor, self.offset) = (None, 0);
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
                    let Some(id) = self.search.hits.get(self.search.at).map(|h| h.id) else {
                        return Action::None;
                    };
                    self.end_search();
                    self.cursor = Some(id);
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
                        Kind::Rename(topic) => Action::Rename {
                            topic,
                            title: input.text.trim().to_string(),
                        },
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
            KeyCode::Char('m') => {
                if let Some(s) = sel {
                    let label = if s.parent.is_none() {
                        "to topic (empty: new)"
                    } else {
                        "(empty: top level)"
                    };
                    self.input = Some(self.fresh(Kind::Move(s.id), &format!("Move {} {label}", s.id)));
                }
            }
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
        self.search = Search {
            docs,
            lists: self.offset,
            ..Search::default()
        };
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
        Input {
            kind,
            label: label.to_string(),
            text: String::new(),
        }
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
        let list = listed(rows);
        // None is selected: the first one is.
        let at = self.position(rows, &list);
        let to = at.map_or(0, |i| i.saturating_add_signed(by).min(list.len().saturating_sub(1)));
        let Some(&k) = list.get(to) else { return Action::None };
        if at == Some(to) {
            return Action::None;
        }
        self.cursor = Some(rows[k].id);
        if at.is_some() && rows[k].shown {
            Action::None
        } else {
            Action::Preview(rows[k].id)
        }
    }

    /// A click anywhere: the map's button, else a row.
    fn click_at(&mut self, x: u16, y: u16, rows: &[Item]) -> Action {
        if self.button.contains((x, y).into()) {
            Action::Map
        } else {
            self.click(y, rows)
        }
    }

    /// A click on a row: select it and show it.
    pub fn click(&mut self, row: u16, rows: &[Item]) -> Action {
        let Some(i) = row.checked_sub(self.list_top).map(|r| r as usize) else {
            return Action::None;
        };
        match self.lines.get(i).copied().flatten() {
            Some(id) if (self.input.is_none() || self.searching()) && rows.iter().any(|r| r.id == id) => {
                if self.searching() {
                    self.end_search();
                }
                self.cursor = Some(id);
                Action::Show(id)
            }
            _ => Action::None,
        }
    }
}

/// Whether Alt with this key is for the timeline (`home.rs`) whichever pane
/// has the keyboard: it answers what the chats ask, or is
/// alt+m or alt+shift+m.
fn answers(c: char, shift: bool) -> bool {
    match c.to_ascii_lowercase() {
        'a' | 'v' | 'm' => true,
        'y' | 'n' | 'g' | 'o' | 'l' | '1'..='9' => !shift,
        _ => false,
    }
}

/// What the text typed after `m` asks for: `>42` goes under chat 42.
/// Otherwise a chat goes to the topic named, empty for a new one; a reply
/// has no topic of its own, and empty takes it to the top level.
fn move_typed(id: u32, reply: bool, text: &str) -> Result<Action, String> {
    if let Some(under) = text.strip_prefix('>') {
        let parent = under
            .trim()
            .parse()
            .map_err(|_| format!("no chat \"{}\": type its number", under.trim()))?;
        return Ok(Action::MoveUnder {
            id,
            parent: Some(parent),
        });
    }
    match (reply, text) {
        (false, _) => Ok(Action::Move {
            id,
            to: text.to_string(),
        }),
        (true, "") => Ok(Action::MoveUnder { id, parent: None }),
        (true, _) => Err(format!("{id} is a reply: >42 puts it under chat 42.")),
    }
}

fn ids_of(ids: &[u32]) -> String {
    ids.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
}

/// The title of a nitty made from a typed message: its first line, cut.
pub fn title_of(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("untitled");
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
        2 + prompt::wrap(&format!("{}▏", i.text), width)
            .len()
            .min(area.height as usize / 2) as u16
    });
    let foot_height = if app.foot.is_some() && app.input.is_none() {
        3
    } else {
        0
    };
    // Only what is typed here has its keys here; the rest is on the key bar
    // (`tmux.conf`).
    let help = if app.searching() {
        vec![Line::from("↵ show  ↑↓ choose  esc back")]
    } else if let Some(i) = &app.input {
        let mut help = vec![Line::from("↵ ok   esc cancel")];
        if matches!(i.kind, Kind::Move(_)) {
            help.push(Line::from(">42 under chat 42"));
        }
        help
    } else {
        Vec::new()
    };
    let [head, list, input, locks, status, foot, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(input_height),
        Constraint::Length(app.locks.len().min(LOCK_LINES) as u16),
        Constraint::Length(if app.status.is_empty() { 0 } else { 2 }),
        Constraint::Length(foot_height),
        Constraint::Length(help.len() as u16),
    ])
    .areas(area);
    if let Some(ft) = app.foot.as_ref().filter(|_| foot_height > 0) {
        let [gap, text, spark] =
            Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Length(1)]).areas(foot);
        let _ = gap;
        let avg = format!("avg {} turns · peak {}", ft.turns, crate::usage::tokens(ft.peak));
        f.render_widget(Paragraph::new(avg).dark_gray(), text);
        let days = ft
            .per_day
            .iter()
            .rev()
            .take(spark.width as usize)
            .rev()
            .copied()
            .collect::<Vec<u64>>();
        f.render_widget(ratatui::widgets::Sparkline::default().data(&days).dark_gray(), spark);
    }
    let bar = if app.focused {
        Style::default().bold().reversed()
    } else {
        Style::default().dim()
    };
    let mark = if app.focused { "\u{258c} " } else { "  " };
    // How many chats cannot go on: first of all, whatever is scrolled.
    let blocked = match rows.iter().filter(|r| r.mark() == "!").count() {
        0 => String::new(),
        n => format!(" ! {n} "),
    };
    let [name, count] = Layout::horizontal([Constraint::Min(0), Constraint::Length(blocked.len() as u16)]).areas(head);
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(format!("{mark}{project}"), bar))).style(bar),
        name,
    );
    f.render_widget(
        Paragraph::new(blocked).style(Style::default().red().bold().reversed()),
        count,
    );
    app.button = Rect::default();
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
    f.render_widget(
        Paragraph::new(lock_lines(&app.locks, locks.width as usize)).yellow(),
        locks,
    );
    if !app.status.is_empty() {
        f.render_widget(
            Paragraph::new(app.status.clone()).wrap(Wrap { trim: true }).yellow(),
            status,
        );
    }
    let hint = if app.focused {
        Style::default().dim()
    } else {
        Style::default().dark_gray()
    };
    f.render_widget(Paragraph::new(help).style(hint), keys);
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
        Line::from(
            text.chars()
                .take(width.saturating_sub(1))
                .chain(['…'])
                .collect::<String>(),
        )
    };
    locks.iter().enumerate().take(LOCK_LINES).map(line).collect()
}

/// The headings of the two sections; a section without chats has none.
const HEADINGS: [&str; 2] = [" RECENT CHATS", " CLOSED CHATS"];

/// The button at the right end of the first heading: a switch for the map.
const SWITCH: [&str; 2] = ["map ○─ ", "map ─● "];

/// One line of the list.
#[derive(Clone, Copy)]
enum Slot {
    Heading(&'static str),
    Blank,
    /// A conversation's place in the list, and which of its two lines.
    Entry(usize, usize),
}

fn draw_rows(f: &mut Frame, app: &mut App, rows: &[Item], area: Rect) {
    let parts = sections(rows);
    let mut slots: Vec<Slot> = Vec::new();
    let mut before = 0;
    for (part, heading) in parts.iter().zip(HEADINGS).filter(|(p, _)| !p.is_empty()) {
        if !slots.is_empty() {
            slots.push(Slot::Blank);
        }
        slots.push(Slot::Heading(heading));
        for i in before..before + part.len() {
            slots.extend([Slot::Blank, Slot::Entry(i, 0), Slot::Entry(i, 1)]);
        }
        before += part.len();
    }
    let list = parts.concat();
    let height = area.height as usize;
    let cursor = app.position(rows, &list);
    if let Some(top) = slots
        .iter()
        .position(|s| matches!(s, Slot::Entry(i, 0) if Some(*i) == cursor))
    {
        // Both its lines in view; with the first of a section, the heading too.
        let from = if matches!(slots[top - 2], Slot::Heading(_)) {
            top - 2
        } else {
            top
        };
        app.offset = app.offset.max((top + 2).saturating_sub(height)).min(from);
    }
    app.offset = app.offset.min(slots.len().saturating_sub(height));
    app.list_top = area.y;
    let width = area.width as usize;
    let now = crate::clock::seconds();
    app.lines.clear();
    let mut lines: Vec<Line> = Vec::new();
    for slot in slots.into_iter().skip(app.offset).take(height) {
        let (id, line) = match slot {
            Slot::Heading(text) => (None, Line::from(text.bold())),
            Slot::Blank => (None, Line::default()),
            Slot::Entry(i, part) => {
                let k = list[i];
                let [title, state] = draw_entry(app, rows, k, cursor == Some(i), width, now);
                (Some(rows[k].id), if part == 0 { title } else { state })
            }
        };
        app.lines.push(id);
        lines.push(line);
    }
    f.render_widget(Paragraph::new(lines), area);
    // The first line of the list is a heading, unless there are no chats.
    if app.offset == 0 && !rows.is_empty() {
        let text = Span::raw(SWITCH[usize::from(app.map)]);
        let wide = (text.width() as u16).min(area.width);
        app.button = Rect {
            x: area.right() - wide,
            width: wide,
            height: 1,
            ..area
        }
        .intersection(area);
        let style = if app.map {
            Style::default().cyan().bold()
        } else {
            Style::default().dark_gray()
        };
        f.render_widget(Paragraph::new(text.style(style)), app.button);
    }
}

/// The two lines of the conversation whose latest chat is `rows[k]`.
fn draw_entry(app: &App, rows: &[Item], k: usize, selected: bool, width: usize, now: u64) -> [Line<'static>; 2] {
    let r = &rows[k];
    let wide = |s: &str| Span::raw(s.to_string()).width();
    let whole: Vec<&Item> = rows.iter().filter(|o| o.flow == r.flow).collect();
    let speaks = speaks(rows, r);
    let mut style = Style::default();
    if whole.iter().all(|r| r.state == State::Closed) {
        style = style.dark_gray();
    }
    if whole.iter().any(|r| r.shown) {
        style = style.add_modifier(Modifier::BOLD);
    }
    let mut under = Style::default().dark_gray();
    // Reversed only while the keyboard is here. Always reversing
    // looks the same after alt+shift+left as before it.
    if selected && app.focused {
        style = style.add_modifier(Modifier::REVERSED);
        under = under.add_modifier(Modifier::REVERSED);
    }
    let (warn, cut_at) = app.budget;
    let meter = match r.usage {
        Some(_) if cut_at > 0 && r.held >= cut_at => style.red(),
        Some(_) if r.held >= warn => style.yellow(),
        _ => style,
    };
    // Traffic turns the running mark; the others say something of
    // their own, so they keep their shape and only take the color.
    let moves = |r: &Item| match app.readings.get(&r.id) {
        Some(now) if r.works() => now.moves(&r.calls, &r.jobs),
        _ => app.moving.contains(&r.id),
    };
    let moving = whole.iter().any(|r| moves(r));
    let (mark, tint) = match speaks.mark() {
        "!" => ("!", style.red().bold()),
        "●" if moves(speaks) => (MOVING[app.frame % MOVING.len()], style.cyan()),
        // It rests when its jobs do; without a reading it always turns.
        "◐" if moves(speaks) || !app.readings.contains_key(&speaks.id) => (
            TURNING[app.frame / TURN % TURNING.len()],
            if moving { style.cyan() } else { style },
        ),
        m if moving => (m, style.cyan()),
        "✓" => ("✓", style.dim()),
        m => (m, style),
    };
    let lead = if selected { "›" } else { " " };
    let usage = r.usage.map(|p| format!(" {p}%")).unwrap_or_default();
    let fit = |text: &str, room: usize| {
        let text = cut(text, room);
        let pad = " ".repeat(room.saturating_sub(wide(&text)));
        text + &pad
    };
    let title = fit(&r.title, width.saturating_sub(wide(lead) + 2 + usage.len()));
    let blank = " ".repeat(wide(lead) + 2);
    let room = width.saturating_sub(blank.len());
    let mut state = speaks.live_says(app.readings.get(&speaks.id), now, room);
    // Only a line of one piece may be too long, or cut words of the user.
    if let [(text, _)] = &mut state[..]
        && wide(text) > room
    {
        *text = fit(text, room);
    } else {
        let used: usize = state.iter().map(|p| wide(&p.0)).sum();
        state.push((" ".repeat(room.saturating_sub(used)), false));
    }
    let state = state.into_iter().map(|(text, lit)| {
        let lit = if lit { under.not_dim().cyan() } else { under };
        Span::styled(text, lit)
    });
    [
        Line::from(vec![
            Span::styled(lead, style),
            Span::styled(mark, tint),
            Span::styled(format!(" {title}"), style),
            Span::styled(usage, meter),
        ]),
        Line::from_iter(std::iter::once(Span::styled(blank, under)).chain(state)),
    ]
}

/// What a search found, in place of the lists: a row per chat, and under it
/// where it matched when that is not the title.
fn draw_hits(f: &mut Frame, app: &mut App, rows: &[Item], area: Rect) {
    let width = area.width as usize;
    let height = area.height as usize;
    let cut = |s: &str, room: usize| -> String {
        if s.chars().count() <= room {
            s.to_string()
        } else {
            s.chars().take(room.saturating_sub(1)).chain(['…']).collect()
        }
    };
    let count = match app.search.hits.len() {
        0 => "NOTHING FOUND".to_string(),
        n => format!("{n} FOUND"),
    };
    let mut all: Vec<(Option<u32>, Line)> = vec![(None, Line::from(count.bold()))];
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
        let to = Some(h.id);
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
    let above = ctx
        .launch_settings()
        .map_or(crate::config::ShiftCfg::JOIN_ABOVE, |s| s.join_above);
    crate::topics::load_synced(&ctx.store, above)
}

/// The topic typed: its number or shared name, else the first whose title holds the text,
/// ignoring case.
pub fn find_topic(topics: &Topics, all: &[crate::nitty::Nitty], text: &str) -> Option<Id> {
    if let Some(c) = text.parse().ok().and_then(|id| topics.get(&id)) {
        return Some(c.id.clone());
    }
    let text = text.to_lowercase();
    let holds = |c: &&crate::topics::Topic| Topics::title(c, all).to_lowercase();
    let exact = topics.list.iter().find(|c| holds(c) == text);
    exact
        .or_else(|| topics.list.iter().find(|c| holds(c).contains(&text)))
        .map(|c| c.id.clone())
}

/// Does what a key asked for.
fn perform(ctx: &Ctx, app: &mut App, action: Action) -> Result<()> {
    match action {
        Action::None => {}
        // First the time: the timeline reads it once it sees the choice. The
        // arrows only step, as Alt+Shift+↑/↓ there, and leave no time.
        Action::Show(id) => {
            ctx.store.opened(id)?;
            run::show(ctx, id, true)?;
        }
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
                && let Some(id) = ctx
                    .tmux
                    .panes()?
                    .into_iter()
                    .find(|p| p.id == ws.main)
                    .and_then(|p| p.nitty)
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
            if let Some(c) = topics.get(&now) {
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
            topics.rename(&ctx.store, &topic, &title)?;
        }
        Action::Map => {
            app.map = crate::map::toggle(&ctx.store)?;
            app.status = if app.map && !headless::in_main(ctx)? {
                "The map is on; it shows above the timeline only.".into()
            } else {
                String::new()
            };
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
    let _ = execute!(
        std::io::stdout(),
        event::EnableMouseCapture,
        event::EnableFocusChange,
        event::EnableBracketedPaste
    );
    let result = event_loop(ctx, &mut terminal);
    let _ = execute!(
        std::io::stdout(),
        event::DisableMouseCapture,
        event::DisableFocusChange,
        event::DisableBracketedPaste
    );
    ratatui::restore();
    result
}

/// What to sample of a chat whose harness runs.
fn watch(r: &Item) -> Option<Watched> {
    let pane = r.pid?;
    let works = r.works();
    let harness = match r.harness {
        0 if works => crate::activity::harness_of(pane),
        h => h,
    };
    Some(Watched {
        id: r.id,
        pane,
        harness,
        works,
    })
}

fn event_loop(ctx: &Ctx, terminal: &mut ratatui::DefaultTerminal) -> Result<()> {
    let project = ctx
        .store
        .root
        .file_name()
        .map_or("nanonities".into(), |n| n.to_string_lossy().into_owned());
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
    let mut sampler = Sampler::start();
    let mut watched: Vec<Watched> = Vec::new();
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
            watched = rows.iter().filter_map(watch).collect();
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
        sampler.tick(&watched, &ctx.store);
        app.moving.clone_from(&sampler.traffic);
        app.readings.clone_from(&sampler.readings);
        app.map = crate::map::is_on(&ctx.store);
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
        if event::poll(sampler.due(&watched).clamp(Duration::from_millis(10), FRAME))? {
            match event::read()? {
                Event::Key(k) => {
                    right = k.modifiers.contains(KeyModifiers::ALT) && app.input.is_none();
                    if right {
                        app.status.clear();
                    }
                    action = app.key(k, &rows, Instant::now());
                }
                Event::Mouse(m) => match m.kind {
                    MouseEventKind::Down(MouseButton::Left) => action = app.click_at(m.column, m.row, &rows),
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
                app.status = done.map_or_else(
                    |e| format!("{e:#}"),
                    |new| format!("new prompt opened {}.", ids_of(&new)),
                );
                loaded = None;
            }
            if let Ok(due) = crate::shift::due(&ctx.store) {
                for (id, _, budget) in due {
                    let done = if budget {
                        crate::shift::ask_handoff(ctx, id).map(|()| format!("{id}: over budget; writing its handoff."))
                    } else {
                        crate::shift::commit(ctx, id).map(|new| format!("{id}: new subject opened {}.", ids_of(&new)))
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
            match crate::feedback::offered(ctx) {
                Ok(None) => {}
                Ok(Some(id)) => app.status = format!("{id}: a draft of feedback about n8s."),
                Err(e) => app.status = format!("feedback: {e:#}"),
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
            if let Ok(ready) = crate::relay::ready(&ctx.store) {
                for id in ready {
                    app.status = match crate::relay::start(ctx, id) {
                        Ok(child) => format!("{id}: over budget; {child} goes on."),
                        Err(e) => format!("{id}: the relay did not start: {e:#}"),
                    };
                    loaded = None;
                }
            }
            // Last, so that nothing above is still pending. The row's mark
            // tells which ended.
            if let Ok(s) = &settings
                && idle
                    .tick(ctx, &rows, &app.moving, s.idle, crate::clock::seconds())
                    .is_ok_and(|ended| !ended.is_empty())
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
    use crate::map::wide;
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
            jobs: Vec::new(),
            calls: Vec::new(),
            harness: 0,
            question: None,
            since: 0,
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

    /// The list's ids.
    fn ids(rows: &[Item]) -> Vec<u32> {
        listed(rows).into_iter().map(|k| rows[k].id).collect()
    }

    fn screen(app: &mut App, rows: &[Item], height: u16) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(30, height)).unwrap();
        term.draw(|f| draw(f, app, rows, "proj")).unwrap();
        (0..height)
            .map(|y| {
                (0..30)
                    .map(|x| term.backend().buffer()[(x, y)].symbol().to_string())
                    .collect()
            })
            .collect()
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
        let mut app = App {
            cursor: Some(1),
            ..App::default()
        };
        let t = Instant::now();
        for c in "yangolmv19".chars() {
            assert_eq!(
                app.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT), &rows, t),
                Action::Answer(format!("M-{c}"))
            );
        }
        assert_eq!(app.key(alt('A'), &rows, t), Action::Answer("M-A".into()));
        assert_eq!(
            app.key(alt('N'), &rows, t),
            Action::Compose { other: false },
            "alt+shift+n is still the new prompt"
        );
        app.key(key('m'), &rows, t);
        assert_eq!(
            app.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::ALT), &rows, t),
            Action::None,
            "while something is typed here"
        );
    }

    #[test]
    fn the_list_follows_the_users_writing_and_has_no_limit() {
        let rows: Vec<Item> = [(1, 10), (2, 99), (3, 20), (4, 50)]
            .map(|(id, wrote)| item(id, None, 1, State::Open, wrote))
            .into();
        assert_eq!(ids(&rows), [2, 4, 3, 1]);
        let many: Vec<Item> = (1..=20).map(|i| item(i, None, 1, State::Open, u64::from(i))).collect();
        assert_eq!(ids(&many).len(), 20);
        assert!(ids(&[]).is_empty());
    }

    #[test]
    fn closed_conversations_have_their_own_section_below() {
        let mut rows: Vec<Item> = [(1, 90), (2, 10), (3, 20), (4, 30), (5, 80)]
            .map(|(id, wrote)| item(id, None, 1, State::Open, wrote))
            .into();
        // 5 is a later chat of 2's.
        rows[4].flow = 2;
        (rows[4].state, rows[2].state) = (State::Closed, State::Closed);
        assert_eq!(ids(&rows), [1, 5, 4, 3], "2 is open, so its conversation is");
        let s = screen(&mut App::default(), &rows, 24);
        assert!(
            s[12].starts_with(" CLOSED CHATS") && s[14].starts_with("   t3"),
            "{s:?}"
        );

        // Nothing open, or nothing closed: one heading.
        rows.iter_mut().for_each(|r| r.state = State::Closed);
        let s = screen(&mut App::default(), &rows, 24);
        assert!(
            s[1].starts_with(" CLOSED CHATS") && !s.iter().any(|l| l.contains("RECENT")),
            "{s:?}"
        );
        rows.iter_mut().for_each(|r| r.state = State::Open);
        assert!(
            !screen(&mut App::default(), &rows, 24)
                .iter()
                .any(|l| l.contains("CLOSED"))
        );

        // The section's first one brings its heading into view, coming up.
        let mut rows: Vec<Item> = (1..=20)
            .map(|i| {
                item(
                    i,
                    None,
                    1,
                    if i <= 10 { State::Closed } else { State::Open },
                    u64::from(i),
                )
            })
            .collect();
        rows[0].wrote = 0;
        let mut app = App {
            cursor: Some(1),
            ..App::default()
        };
        screen(&mut app, &rows, 11);
        app.cursor = Some(10);
        let s = screen(&mut app, &rows, 11);
        assert!(s[1].starts_with(" CLOSED CHATS") && s[3].starts_with("›  t10"), "{s:?}");
        assert_eq!(
            (app.click(1, &rows), app.click(3, &rows)),
            (Action::None, Action::Show(10))
        );
    }

    #[test]
    fn only_what_works_asks_or_did_not_start_is_recent() {
        // Apart, so that each is a row; the newest first.
        let mut rows: Vec<Item> = (1..=8)
            .map(|i| item(i, None, 1, State::Open, 100 - u64::from(i)))
            .collect();
        let done = |r: &mut Item| (r.waiting, r.since) = (true, 1_000);
        done(&mut rows[0]);
        rows[1].run = Run::Ended;
        (rows[2].state, rows[2].run) = (State::Closed, Run::None);
        done(&mut rows[3]);
        // It asks, and still does when its process ended.
        (rows[3].question, rows[3].run) = (Some("red?".into()), Run::Ended);
        // "waiting for you": no turn ended.
        rows[4].waiting = true;
        (rows[5].state, rows[5].run) = (State::Proposed, Run::None);
        done(&mut rows[7]);
        rows[7].asks = true;
        let split = |rows: &[Item]| sections(rows).map(|s| s.into_iter().map(|k| rows[k].id).collect::<Vec<_>>());
        assert_eq!(split(&rows), [vec![4, 5, 6, 7, 8], vec![1, 2, 3]]);
        // The state the row shows decides: 1 works on in an older chat of 3's.
        rows[2].flow = 1;
        assert_eq!(split(&rows)[1], [1, 2]);
        rows[0].waiting = false;
        assert_eq!(split(&rows), [vec![1, 4, 5, 6, 7, 8], vec![2]]);
        // Resumed, then its process ended: it waits for nothing.
        rows[4].run = Run::Ended;
        assert_eq!(split(&rows), [vec![1, 4, 6, 7, 8], vec![2, 5]]);
    }

    #[test]
    fn a_stopped_older_chat_does_not_speak_for_its_conversation() {
        // 1 still asks and 2 was resumed; both stopped. 3, the latest, closed.
        let mut rows = vec![
            item(1, None, 1, State::Open, 10),
            item(2, None, 1, State::Open, 20),
            item(3, None, 1, State::Closed, 30),
        ];
        for r in &mut rows {
            r.flow = 1;
        }
        for r in &mut rows[..2] {
            (r.waiting, r.run) = (true, Run::Ended);
        }
        rows[0].question = Some("red?".into());
        assert!(sections(&rows)[0].is_empty());
        assert_eq!(screen(&mut App::default(), &rows, 12)[4].trim_end(), "   closed");
    }

    #[test]
    fn a_click_on_either_line_selects_and_a_long_list_scrolls() {
        let rows: Vec<Item> = (1..=20).map(|i| item(i, None, 1, State::Open, u64::from(i))).collect();
        // The title bar, then 10 lines of the list.
        let mut app = App {
            cursor: Some(20),
            ..App::default()
        };
        let s = screen(&mut app, &rows, 11);
        assert!(
            s[1].starts_with(" RECENT CHATS") && s[2].trim().is_empty() && s[3].starts_with("›● t20"),
            "{s:?}"
        );
        for (y, want) in [
            (0, None),
            (1, None),
            (2, None),
            (3, Some(20)),
            (4, Some(20)),
            (5, None),
            (6, Some(19)),
            (7, Some(19)),
            (8, None),
        ] {
            assert_eq!(app.click(y, &rows), want.map_or(Action::None, Action::Show), "line {y}");
        }
        assert_eq!(app.cursor, Some(19));
        // Down to the last one, both its lines in view all the way, and back.
        for (by, ends) in [(1, 1), (-1, 20)] {
            for _ in 0..25 {
                app.step(&rows, by);
                let s = screen(&mut app, &rows, 11);
                let y = s.iter().position(|l| l.starts_with('›')).expect("the cursor");
                assert!(
                    s[y].contains(&format!("t{} ", app.cursor.unwrap()))
                        && s.get(y + 1).is_some_and(|l| l.starts_with("   running")),
                    "{s:?}"
                );
                // Scrolled, the lines still select what they show.
                let id = app.cursor.unwrap();
                assert_eq!(
                    (app.click(y as u16 + 1, &rows), app.cursor),
                    (Action::Show(id), Some(id))
                );
            }
            assert_eq!(app.cursor, Some(ends));
        }
        assert!(screen(&mut app, &rows, 11)[1].starts_with(" RECENT CHATS"));
    }

    #[test]
    fn the_button_beside_the_first_heading_turns_the_map_on_and_off() {
        let rows: Vec<Item> = (1..=20).map(|i| item(i, None, 1, State::Open, u64::from(i))).collect();
        let mut app = App {
            cursor: Some(20),
            ..App::default()
        };
        assert!(screen(&mut app, &rows, 11)[1].ends_with(" map ○─ "));
        assert_eq!(
            (
                app.click_at(22, 1, &rows),
                app.click_at(23, 1, &rows),
                app.click_at(29, 1, &rows)
            ),
            (Action::None, Action::Map, Action::Map)
        );
        assert_eq!(app.click_at(25, 3, &rows), Action::Show(20));
        app.map = true;
        assert!(screen(&mut app, &rows, 11)[1].ends_with(" map ─● "));
        // Scrolled away with its heading, it takes no click.
        app.cursor = Some(1);
        assert!(!screen(&mut app, &rows, 11).join("").contains("map"));
        assert_ne!(app.click_at(25, 1, &rows), Action::Map);
        // Without chats there is no heading to stand beside.
        assert!(!screen(&mut App::default(), &[], 11).join("").contains("map"));
    }

    #[test]
    fn jobs_in_the_background_show_with_their_time_and_stay_on_top() {
        let now = 1_798_000_000;
        let job = |name: &str| Job {
            name: name.into(),
            since: now - 250,
            shell: true,
        };
        let mut rows = vec![item(1, None, 1, State::Open, 5), item(2, None, 1, State::Open, 9)];
        rows[0].jobs = vec![job("Run the tests")];
        rows[0].has_return = true;
        assert_eq!(
            (rows[0].mark(), rows[0].says(now).as_str()),
            ("◐", "in background: Run the tests · 4m 10s")
        );
        assert_eq!(
            crate::activity::plain(&rows[0].live_says(None, now, 26)),
            "bg: Run the tests · 4m 10s"
        );
        rows[0].jobs.push(job("b"));
        assert_eq!(
            crate::activity::plain(&rows[0].live_says(None, now, 26)),
            "bg: Run the t… +1 · 4m 10s"
        );
        assert_eq!(sections(&rows), [vec![1, 0], vec![]]);
        // An ask comes first.
        rows[0].asks = true;
        assert_eq!(rows[0].mark(), "!");
        rows[0].asks = false;
        // The mark turns.
        let mut app = App::default();
        let first = screen(&mut app, &rows, 20).join("\n");
        app.frame += TURN;
        let then = screen(&mut app, &rows, 20).join("\n");
        assert!(
            first.contains("◐ t1") && then.contains("◓ t1") && first.contains("bg: "),
            "{first}\n{then}"
        );
        // Of an earlier chat of a conversation: over a finished one, not
        // over its question.
        rows[1].flow = 1;
        rows[1].waiting = true;
        assert_eq!(speaks(&rows, &rows[1]).id, 1);
        rows[1].question = Some("which?".into());
        assert_eq!(speaks(&rows, &rows[1]).id, 2);
    }

    #[test]
    fn the_second_line_says_the_state() {
        let now = 1_798_000_000;
        let mut i = item(1, None, 1, State::Open, 0);
        i.since = now - 30;
        assert_eq!(i.says(now), "running");
        i.since = now - 200;
        assert_eq!(i.says(now), "running · 3 min");
        i.since = now - 7300;
        assert_eq!(i.says(now), "running · 2 h");
        i.waiting = true;
        assert_eq!(
            i.says(now),
            format!("finished · {}", crate::clock::local(now - 7300, now))
        );
        i.since = 0;
        assert_eq!(i.says(now), "waiting for you", "no turn ended");
        i.run = Run::Ended;
        assert_eq!(i.says(now), "stopped");
        i.run = Run::Running;
        i.question = Some("which view first?".into());
        assert_eq!(i.says(now), "asks: which view first?");
        // Its process ended: the question is still there.
        i.run = Run::Ended;
        assert_eq!((i.mark(), i.says(now).as_str()), ("◌", "asks: which view first?"));
        i.state = State::Closed;
        assert_eq!(i.says(now), "closed");
        // Cut to the width.
        i = item(1, None, 1, State::Open, 0);
        (i.waiting, i.question) = (true, Some("which of the three views do you want first?".into()));
        let s = screen(&mut App::default(), &[i], 8);
        assert_eq!(
            (s[3].trim_end(), s[4].as_str()),
            (" ◆ t1", "   asks: which of the three v…")
        );
    }

    #[test]
    fn a_conversation_is_one_recent_row_with_its_most_urgent_mark() {
        // 1, 2, 3 in a row, under different parents; 4 from a new prompt.
        let mut rows = vec![
            item(1, None, 1, State::Open, 10),
            item(2, Some(4), 2, State::Open, 20),
            item(3, None, 1, State::Open, 30),
            item(4, None, 1, State::Open, 25),
        ];
        for r in &mut rows[..3] {
            (r.flow, r.waiting) = (1, true);
        }
        rows[3].waiting = true;
        assert_eq!(ids(&rows), [3, 4]);
        let line = |rows: &[Item], y: usize| screen(&mut App::default(), rows, 24)[y].trim_end().to_string();
        assert_eq!((line(&rows, 3).as_str(), line(&rows, 6).as_str()), (" ✓ t3", " ✓ t4"));
        assert!((8..24).all(|y| line(&rows, y).is_empty()), "nothing below them");
        // The second line is of the chat that has the mark.
        // A question that an older one ended with was left behind.
        rows[0].question = Some("blue?".into());
        assert_eq!(
            (line(&rows, 3).as_str(), line(&rows, 4).as_str()),
            (" ✓ t3", "   waiting for you")
        );
        rows[2].question = Some("red?".into());
        assert_eq!(
            (line(&rows, 3).as_str(), line(&rows, 4).as_str()),
            (" ◆ t3", "   asks: red?")
        );
        rows[1].waiting = false;
        assert!(line(&rows, 3).starts_with(" ● t3") && line(&rows, 4).starts_with("   running"));
        rows[0].asks = true;
        assert_eq!(
            (line(&rows, 3).as_str(), line(&rows, 4).as_str()),
            (" ! t3", "   asks: blue?")
        );
        assert_eq!(line(&rows, 6), " ✓ t4", "4 is another conversation");
        // The cursor on an older chat of it is on its row.
        let s = screen(
            &mut App {
                cursor: Some(1),
                ..App::default()
            },
            &rows,
            24,
        );
        assert!(s[3].starts_with("›! t3"), "{s:?}");
    }

    #[test]
    fn chats_waiting_for_a_lock_have_a_line_each() {
        let rows = vec![item(1, None, 1, State::Open, 0)];
        let mut app = App {
            locks: vec![(1, "db".into())],
            ..App::default()
        };
        let has = |s: &[String], t: &str| s.iter().any(|l| l.trim_end() == t);
        assert!(has(&screen(&mut app, &rows, 20), "1: waiting for lock db"));
        app.locks = (1..=5).map(|i| (i, "db".into())).collect();
        let s = screen(&mut app, &rows, 20);
        assert!(
            has(&s, "2: waiting for lock db") && has(&s, "3 more wait for a lock"),
            "{s:?}"
        );
        app.locks.clear();
        assert!(!screen(&mut app, &rows, 20).iter().any(|l| l.contains("lock")));
    }

    #[test]
    fn marks() {
        let mut i = item(1, None, 1, State::Open, 0);
        assert_eq!(i.mark(), "●");
        i.waiting = true;
        assert_eq!(i.mark(), "✓", "its turn ended without a question");
        i.question = Some("which?".into());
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
        let mut rows = vec![
            item(1, None, 1, State::Open, 0),
            item(2, None, 1, State::Open, 0),
            item(3, None, 1, State::Open, 0),
        ];
        (rows[1].waiting, rows[1].question) = (true, Some("which?".into()));
        let mut app = App {
            moving: BTreeSet::from([1, 2]),
            ..App::default()
        };
        let marks = |app: &mut App| -> Vec<String> {
            let lines = screen(app, &rows, 20);
            (1..=3)
                .map(|i| {
                    lines
                        .iter()
                        .rfind(|l| l.contains(&format!("t{i}")))
                        .unwrap()
                        .chars()
                        .nth(1)
                        .unwrap()
                        .to_string()
                })
                .collect()
        };
        assert_eq!(marks(&mut app), [MOVING[0], "◆", "●"]);
        app.frame = 11;
        assert_eq!(marks(&mut app), [MOVING[1], "◆", "●"]);
    }

    #[test]
    fn a_chat_at_work_says_what_moves_and_its_mark_rests_with_it() {
        let mut rows = vec![item(1, None, 1, State::Open, 5)];
        let mut app = App::default();
        // The two lines of the row, the first from its mark on.
        let row = |app: &mut App, rows: &[Item]| {
            let s = screen(app, rows, 8);
            assert!(s.iter().all(|l| wide(l) <= 30), "{s:?}");
            let at = s.iter().position(|l| l.contains("t1")).unwrap();
            let mark = s[at].chars().nth(1).unwrap().to_string();
            (mark, s[at + 1].trim().to_string())
        };
        let streams = Reading {
            sent: 41_000,
            received: 840,
            receiving: true,
            ..Reading::default()
        };
        app.readings.insert(1, streams.clone());
        assert_eq!(
            row(&mut app, &rows),
            (MOVING[0].into(), "model  ↑ 41 KB  ↓ 840 B/s".into())
        );
        let quiet = Reading {
            still: 14_000,
            ..Reading::default()
        };
        app.readings.insert(1, quiet.clone());
        assert_eq!(row(&mut app, &rows), ("●".into(), "model  quiet 14 s".into()));
        // A command: the time stays whole, and the mark follows its use.
        rows[0].calls = vec![Call {
            id: "a".into(),
            name: "Bash: cargo test --all-features".into(),
            since: crate::clock::seconds() - 80,
        }];
        let (mark, says) = row(&mut app, &rows);
        assert_eq!(mark, "●");
        assert!(says.contains("… · 1m 2") && says.ends_with(" · idle"), "{says}");
        app.readings.insert(
            1,
            Reading {
                cpu: 340,
                ..quiet.clone()
            },
        );
        let (mark, says) = row(&mut app, &rows);
        assert_eq!(mark, MOVING[0]);
        assert!(says.contains("… · 1m 2") && says.ends_with(" · cpu 340%"), "{says}");
        // A background job rests too.
        rows[0].calls.clear();
        rows[0].jobs = vec![Job {
            name: "Serve".into(),
            since: crate::clock::seconds(),
            shell: true,
        }];
        app.readings.insert(1, quiet);
        app.frame = TURN;
        assert_eq!(row(&mut app, &rows).0, "◐");
        app.readings.get_mut(&1).unwrap().cpu = 3;
        assert_eq!(row(&mut app, &rows).0, "◓");
        // A question or an end keeps its words.
        rows[0].jobs.clear();
        (rows[0].waiting, rows[0].question) = (true, Some("which?".into()));
        assert_eq!(row(&mut app, &rows), ("◆".into(), "asks: which?".into()));
    }

    #[test]
    fn a_blocked_chat_is_red_and_counted_on_top() {
        let mut rows: Vec<Item> = (1..=3).map(|i| item(i, None, 1, State::Open, 0)).collect();
        let mut app = App::default();
        assert_eq!(screen(&mut app, &rows, 20)[0].trim_end(), "  proj");
        (rows[0].waiting, rows[0].asks) = (true, true);
        (rows[2].waiting, rows[2].asks) = (true, true);
        (rows[1].waiting, rows[1].question) = (true, Some("which?".into()));
        let mut term = Terminal::new(TestBackend::new(30, 20)).unwrap();
        term.draw(|f| draw(f, &mut app, &rows, "proj")).unwrap();
        let b = term.backend().buffer();
        let line = |y: u16| (0..30).map(|x| b[(x, y)].symbol()).collect::<String>();
        assert!(line(0).ends_with(" ! 2 "), "{:?}", line(0));
        let marks: Vec<_> = [3, 6, 9].map(|y| (b[(1, y)].symbol().to_string(), b[(1, y)].fg)).into();
        let red = ratatui::style::Color::Red;
        assert_eq!(
            marks.iter().filter(|m| **m == ("!".to_string(), red)).count(),
            2,
            "{marks:?}"
        );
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
        rows[0].topic = Some((Id::Local(1), "rust".into()));
        app.settle(&rows);
        assert_eq!((app.cursor, app.status.as_str()), (Some(1), "1 → # rust"));
        assert_eq!(
            app.key(key('N'), &rows, t),
            Action::None,
            "there is no new topic by hand"
        );
        app.settle(&rows);
        assert_eq!(app.status, "");
    }

    #[test]
    fn m_moves_a_chat_and_t_renames_its_topic() {
        let mut rows = vec![item(1, None, 1, State::Open, 0), item(2, Some(1), 2, State::Open, 0)];
        rows[0].topic = Some((Id::Local(3), "rust".into()));
        let t = Instant::now();
        let mut app = App {
            cursor: Some(1),
            ..App::default()
        };
        app.key(key('m'), &rows, t);
        assert_eq!(
            app.key(enter(), &rows, t),
            Action::Move {
                id: 1,
                to: String::new()
            }
        );
        assert_eq!(app.key(key('r'), &rows, t), Action::None);
        assert!(
            app.input.is_none(),
            "r only opens a harness's own screen, with alt+shift"
        );
        app.key(key('t'), &rows, t);
        assert_eq!(app.input.as_ref().unwrap().text, "rust");
        app.key(key('y'), &rows, t);
        assert_eq!(
            app.key(enter(), &rows, t),
            Action::Rename {
                topic: Id::Local(3),
                title: "rusty".into()
            }
        );
        app.cursor = Some(2);
        app.key(key('m'), &rows, t);
        assert_eq!(app.key(enter(), &rows, t), Action::MoveUnder { id: 2, parent: None });
        for (id, typed, want) in [
            (2, ">1", Action::MoveUnder { id: 2, parent: Some(1) }),
            (
                1,
                "> 42",
                Action::MoveUnder {
                    id: 1,
                    parent: Some(42),
                },
            ),
            (
                1,
                "rust",
                Action::Move {
                    id: 1,
                    to: "rust".into(),
                },
            ),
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
    fn the_cursor_walks_the_list_and_follows_a_new_shown_nitty() {
        let mut rows = vec![item(1, None, 1, State::Open, 1), item(2, Some(1), 2, State::Closed, 2)];
        let t = Instant::now();
        let mut app = App::default();
        app.settle(&rows);
        // 1, then 2 among the closed ones.
        assert_eq!(app.cursor, Some(1));
        assert_eq!(app.key(key('k'), &rows, t), Action::None, "at the top");
        assert_eq!(app.key(key('j'), &rows, t), Action::Preview(2));
        assert_eq!(app.key(key('j'), &rows, t), Action::None, "at the end");
        assert_eq!(app.key(key('c'), &rows, t), Action::None);
        rows[1].has_return = true;
        assert_eq!(app.key(key('c'), &rows, t), Action::Continue(2));
        assert_eq!(app.key(enter(), &rows, t), Action::Show(2));

        rows.push(item(3, Some(1), 2, State::Open, 3));
        rows[2].shown = true;
        app.settle(&rows);
        assert_eq!(app.cursor, Some(3), "a cut's reply takes the cursor");
        app.key(key('j'), &rows, t);
        app.settle(&rows);
        assert_eq!(app.cursor, Some(1), "and it stays where the user moves it");
    }

    #[test]
    fn alt_shift_keys_act_on_the_shown_nitty() {
        let mut rows = vec![item(1, None, 1, State::Open, 0), item(2, Some(1), 2, State::Open, 0)];
        rows[1].shown = true;
        let t = Instant::now();
        let mut app = App {
            cursor: Some(1),
            ..App::default()
        };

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
    fn the_meter_warns_then_marks_the_cut() {
        let mut rows = vec![
            item(1, None, 1, State::Open, 3),
            item(2, None, 1, State::Open, 2),
            item(3, None, 1, State::Open, 1),
        ];
        // By tokens, not by the percent: the last one has a 1M window.
        (rows[0].usage, rows[0].held) = (Some(30), 60_000);
        (rows[1].usage, rows[1].held) = (Some(40), 80_000);
        (rows[2].usage, rows[2].held) = (Some(21), 210_000);
        let mut app = App {
            budget: (70_000, 100_000),
            ..App::default()
        };
        let mut term = Terminal::new(TestBackend::new(30, 16)).unwrap();
        term.draw(|f| draw(f, &mut app, &rows, "proj")).unwrap();
        let color = |y: u16| term.backend().buffer()[(26, y)].style().fg;
        use ratatui::style::Color::{Red, Reset, Yellow};
        assert_eq!((color(3), color(6), color(9)), (Some(Reset), Some(Yellow), Some(Red)));
    }

    #[test]
    fn search_filters_while_typing_and_esc_leaves_the_lists_as_they_were() {
        let t = Instant::now();
        let code = |c| KeyEvent::new(c, KeyModifiers::NONE);
        let rows: Vec<Item> = (1..=20)
            .map(|i| {
                item(
                    i,
                    None,
                    1,
                    if i == 3 { State::Closed } else { State::Open },
                    u64::from(i),
                )
            })
            .collect();
        let docs = || -> Vec<Doc> {
            let seed = |i| {
                if i % 2 == 1 {
                    "about jokes, long enough to be cut"
                } else {
                    ""
                }
            };
            (1..=20).map(|i| Doc::new(i, &format!("t{i}"), seed(i), "")).collect()
        };
        let mut app = App {
            cursor: Some(12),
            focused: true,
            ..App::default()
        };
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
        assert!(
            s[2].starts_with("›t19") && s[3].starts_with("  seed …out jokes, long eno…"),
            "{s:?}"
        );
        for _ in 0..30 {
            assert_eq!(app.key(code(KeyCode::Down), &rows, t), Action::None);
        }
        let s = screen(&mut app, &rows, 16);
        assert!(
            s.iter().any(|l| l.starts_with("›t1 ")),
            "the chosen one stays in view: {s:?}"
        );
        app.settle(&rows);
        assert_eq!(app.key(code(KeyCode::Esc), &rows, t), Action::None);
        assert_eq!(screen(&mut app, &rows, 16), lists);
        assert_eq!(app.cursor, Some(14));

        // Enter shows the chosen chat, a closed one too;
        // with nothing found it does nothing.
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
        assert_eq!((app.cursor, app.input.is_none()), (Some(3), true));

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
    fn renders_the_open_chats_then_the_closed_ones() {
        let mut rows = vec![
            item(1, None, 1, State::Closed, 1),
            item(2, Some(1), 2, State::Open, 3),
            item(3, None, 1, State::Proposed, 2),
        ];
        rows[0].topic = Some((Id::Local(1), "rust".into()));
        (rows[1].shown, rows[1].usage) = (true, Some(12));
        let mut app = App {
            cursor: Some(2),
            focused: true,
            ..App::default()
        };
        let mut term = Terminal::new(TestBackend::new(30, 18)).unwrap();
        term.draw(|f| draw(f, &mut app, &rows, "proj")).unwrap();
        let line = |y: u16| {
            (0..30)
                .map(|x| term.backend().buffer()[(x, y)].symbol().to_string())
                .collect::<String>()
        };
        let style = |y: u16| term.backend().buffer()[(3, y)].style();
        let has = |y: u16, m: Modifier| style(y).add_modifier.contains(m);
        assert!(
            line(0).starts_with('\u{258c}') && line(0).contains("proj"),
            "{:?}",
            line(0)
        );
        assert_eq!(line(1), " RECENT CHATS          map ○─ ");
        assert!(
            line(3).starts_with("›● t2") && line(3).ends_with(" 12%"),
            "{:?}",
            line(3)
        );
        assert!(line(4).starts_with("   running"), "{:?}", line(4));
        assert_eq!((line(6).trim_end(), line(7).trim_end()), (" ○ t3", "   not started"));
        assert_eq!(
            (line(9).trim_end(), line(11).trim_end(), line(12).trim_end()),
            (" CLOSED CHATS", "   t1", "   closed")
        );
        assert!(
            (13..18).chain([2, 5, 8, 10]).all(|y| line(y).trim().is_empty()),
            "no topics; the keys are on the key bar"
        );
        assert!(
            has(3, Modifier::BOLD) && !has(6, Modifier::BOLD),
            "the open chat is bold"
        );
        assert!(has(3, Modifier::REVERSED) && has(4, Modifier::REVERSED) && !has(6, Modifier::REVERSED));
        assert_eq!(style(11).fg, Some(ratatui::style::Color::DarkGray), "closed");
    }
}
