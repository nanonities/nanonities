//! `n8s sidebar`: the list on the left of the workspace.
//!
//! The conversations (`flow.rs`), the one the user wrote in last on top, each
//! with its state on a second line: first those that work, ask or did not
//! start, then what finished, then the stopped and closed ones. Activity moves nothing: it only changes the
//! mark and the second line. It
//! rereads the store and tmux every second and holds no state of its own
//! beyond the cursor, whether it has the keyboard and an input being typed.
//! It also writes which chat is selected, for the other
//! panes. The title bar and the selected row light up only while this pane
//! has the keyboard: otherwise moving here changes nothing visible.
//!
//! It is a picker: a letter filters the list, `↑↓` preview, `esc` goes back to
//! where the user came from. The shortcuts (`keys.rs`) act on the chat under
//! the cursor; asked for from the right side, on the one shown there.

use crate::app::create;
use crate::app::ctx::Ctx;
use crate::app::finished::Finished;
use crate::app::headless::CONFIRM;
use crate::app::home_pane::{self, Told};
use crate::app::monitor::{Reading, Sampler};
use crate::app::net::Watched;
use crate::app::rows::{Item, gather, heads, speaks};
use crate::app::run;
use crate::app::submit;
use crate::app::target;
use crate::domain::keys::{Keys, Verb};
use crate::domain::nitty::State;
use crate::domain::search::{self, Doc, Field, Hit};
use crate::domain::text::{self, cut};
use crate::domain::visits::Visits;
use crate::store::selected;
use crate::store::topics::{Id, Topics};
use crate::ui::keys::{Asked, Bar, Fresh, asked, tip};
use crate::ui::menu::{Item as Entry, Menu, Picked};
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
/// A chat shown this long, with the keyboard, is one the user stopped at.
const STOP: Duration = Duration::from_secs(1);
/// The mark of a running session with network traffic, one per `FRAME`.
const MOVING: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const FRAME: Duration = Duration::from_millis(100);

/// The mark of a chat with jobs in the background, one per `TURN` frames.
const TURNING: [&str; 4] = ["◐", "◓", "◑", "◒"];
const TURN: usize = 4;

/// The rows of "Recent chats" and of "Closed chats", the newest line on top;
/// what finished and stays (`finished.rs`) ends the first, the last to finish
/// at the bottom. The state a row shows decides its section (`Item::current`).
fn sections(rows: &[Item]) -> [Vec<usize>; 2] {
    let (mut live, done): (Vec<usize>, _) = heads(rows).into_iter().partition(|k| speaks(rows, &rows[*k]).current());
    // Stable: what did not finish keeps its order, before the rest.
    live.sort_by_key(|k| {
        let s = speaks(rows, &rows[*k]);
        s.finished().then_some((s.kept, s.id))
    });
    [live, done]
}

/// The rows of both sections in one list, as the cursor walks them.
pub fn listed(rows: &[Item]) -> Vec<usize> {
    sections(rows).concat()
}

/// Writes the status bar's two lines into tmux: the shown nitty's on the
/// main pane, the global one on the session. Only what changed is sent.
pub fn publish(ctx: &Ctx, rows: &[Item], sent: &mut (String, String, String)) -> Result<()> {
    let Some(ws) = ctx.tmux.workspace()? else { return Ok(()) };
    let now = crate::domain::clock::seconds();
    // tmux reads `#` in a border line as a format.
    let line = rows
        .iter()
        .find(|r| r.shown)
        .map(|r| crate::ui::stats::nitty_line(&r.stats, now).replace('#', ""))
        .unwrap_or_default();
    if (ws.main.as_str(), line.as_str()) != (sent.0.as_str(), sent.1.as_str()) {
        ctx.tmux.set(&ws.main, crate::app::tmux::STATS, &line)?;
        sent.0 = ws.main.clone();
        sent.1 = line;
    }
    let all: Vec<crate::app::rows::Row> = rows.iter().map(|r| r.stats.clone()).collect();
    let global = crate::ui::stats::global_line(&all, now);
    if global != sent.2 {
        ctx.tmux.set_session(crate::app::tmux::GLOBAL, &global)?;
        sent.2 = global;
    }
    Ok(())
}

/// The sidebar's foot: averages over every nitty, and cache reads per day.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Foot {
    pub turns: f64,
    pub peak: u64,
    /// The last days, today's last; one without any is 0.
    pub per_day: Vec<u64>,
}

pub fn foot(rows: &[Item], days: u32, now: u64) -> Option<Foot> {
    use crate::ui::stats;
    let all = || rows.iter().filter_map(|r| r.stats.usage.as_ref());
    let counted = stats::counted(all());
    if counted.is_empty() {
        return None;
    }
    let turns: Vec<u64> = counted.iter().map(|u| u64::from(u.turns)).collect();
    let peak: Vec<u64> = counted.iter().map(|u| u.peak).collect();
    Some(Foot {
        turns: stats::average(&turns),
        peak: stats::average(&peak) as u64,
        per_day: stats::sent(all(), &stats::days(now, days))
            .iter()
            .map(|s| s.cache_read)
            .collect(),
    })
}

/// What a key asks for; `perform` does it.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    None,
    /// Shows the nitty in the main area and gives it the keyboard.
    Show(u32),
    /// Shows the nitty in the main area; the keyboard stays where it is.
    Preview(u32),
    /// For the timeline: an answer to what the chats ask, or what only it has.
    Sign(Verb, usize),
    /// The right side gets the keyboard.
    Pane,
    /// Back to the chat and the input the user came from.
    Leave,
    /// The menu, in the timeline when it is there.
    Menu,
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
    /// Opens or closes the statistics, in the map's place.
    Stats,
    /// Reads the texts and opens the filter with this in it.
    Search(String),
    /// Closes; in the middle of a turn, only when asked twice.
    Close(u32),
    Continue(u32),
    Detach,
    /// The waiting subject cut stays in this session; a new prompt about to
    /// be split stays one chat.
    Stay(Option<u32>),
    /// To the harness's own screen of the chat, or back; `now` cuts a running
    /// turn.
    Screen {
        id: Option<u32>,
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

/// What the right side shows.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Place {
    Chat(u32),
    New { other: bool },
}

/// Where the user was, and the cursor then.
type Origin = (Place, Option<u32>);

/// A filter being typed. The lists' scroll is left alone, so esc finds them as
/// they were.
#[derive(Debug, Default)]
struct Search {
    /// Every chat's texts, read when it opened.
    docs: Vec<Doc>,
    hits: Vec<Hit>,
    /// The chosen hit.
    at: usize,
    /// The first line of the hits shown.
    offset: usize,
    /// The lists' own `offset` when it opened.
    lists: usize,
    /// The conversation shown then: not among the recent ones, which are to go
    /// to another.
    from: Option<u32>,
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
    pub keys: Keys,
    /// The menu, while the timeline is not there to show it.
    menu: Option<Menu>,
    /// What is typed here was asked for on the right side: its end gives the
    /// keyboard back.
    guest: bool,
    /// The keyboard goes back once the action is done.
    give_back: bool,
    /// Where `esc` goes: what was shown when this pane got the keyboard, and
    /// the one before, for a menu that was opened from here and left.
    origin: Option<Origin>,
    before: Option<Option<Origin>>,
    /// The chats the user stopped at, and the one shown since when.
    visits: Visits,
    stop: Option<(u32, Instant)>,
    /// A line waits to go to a new chat.
    waits: bool,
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
    /// Where it was last drawn.
    foot_at: Rect,
    /// The tokens of context where a row warns and where the budget cut
    /// falls.
    pub budget: (u64, u64),
    /// The chats outside a turn whose session has network traffic now.
    pub moving: BTreeSet<u32>,
    /// What each chat at work does now (`monitor.rs`).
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
            keys: Keys::default(),
            menu: None,
            guest: false,
            give_back: false,
            origin: None,
            before: None,
            visits: Visits::default(),
            stop: None,
            waits: false,
            focused: false,
            offset: 0,
            list_top: 0,
            lines: Vec::new(),
            map: false,
            button: Rect::default(),
            foot: None,
            foot_at: Rect::default(),
            budget: (
                crate::domain::config::BudgetCfg::WARN,
                crate::domain::config::BudgetCfg::CUT,
            ),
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
        (self.input, self.menu, self.origin) = (None, None, None);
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

    /// This pane has the keyboard now, or not; `at` is what the right side
    /// shows.
    fn focus(&mut self, on: bool, at: impl FnOnce() -> Option<Place>) {
        if on && !self.focused {
            let now = at().map(|p| (p, self.cursor));
            self.before = Some(std::mem::replace(&mut self.origin, now));
        }
        if !on && self.focused && self.searching() {
            self.end_search();
        }
        self.focused = on;
    }

    /// Counts the chat shown, once the user has stopped at it.
    fn stops(&mut self, rows: &[Item], now: Instant) {
        let Some(r) = rows.iter().find(|r| r.shown && !self.focused) else {
            self.stop = None;
            return;
        };
        match self.stop {
            Some((id, since)) if id == r.id => {
                if now.duration_since(since) >= STOP {
                    self.visits.seen(r.flow, r.id);
                }
            }
            _ => self.stop = Some((r.id, now)),
        }
    }

    pub fn key(&mut self, key: KeyEvent, rows: &[Item], now: Instant) -> Action {
        if key.kind == KeyEventKind::Release {
            return Action::None;
        }
        let typing = self
            .input
            .as_ref()
            .is_some_and(|i| i.kind != Kind::Search || !i.text.is_empty());
        if let Some(a) = asked(&self.keys, &key, typing && self.menu.is_none()) {
            if !a.sign {
                self.before = None;
            }
            // The same key closes the menu, another one acts at once.
            if let Some(m) = self.menu.take()
                && a.verb == Verb::Menu
            {
                return self.picked(&m, Picked::Closed, rows, now);
            }
            let named = self.input.is_some() && !self.searching();
            if named && !a.sign && a.verb != Verb::Pane {
                return Action::None;
            }
            return self.act(a, rows, now);
        }
        self.before = None;
        if let Some(mut m) = self.menu.take() {
            let p = m.key(&key);
            if p == Picked::Nothing {
                self.menu = Some(m);
                return Action::None;
            }
            return self.picked(&m, p, rows, now);
        }
        if self.searching() {
            match key.code {
                KeyCode::Esc => {
                    self.end_search();
                    return Action::Leave;
                }
                KeyCode::Down => return self.step(rows, 1),
                KeyCode::Up => return self.step(rows, -1),
                KeyCode::Enter => {
                    let Some(id) = self.hit() else { return Action::None };
                    self.end_search();
                    self.cursor = Some(id);
                    return Action::Show(id);
                }
                _ => {}
            }
        }
        if let Some(input) = &mut self.input {
            match key.code {
                KeyCode::Esc => {
                    self.input = None;
                    if std::mem::take(&mut self.guest) {
                        return Action::Leave;
                    }
                }
                // An empty move is a new topic, an empty rename the first title.
                KeyCode::Enter => {
                    let input = self.input.take().expect("input");
                    self.give_back = std::mem::take(&mut self.guest);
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
                KeyCode::Char(' ') if input.kind == Kind::Search && input.text.is_empty() => {}
                KeyCode::Char(c) if types(&key) => input.text.push(c),
                _ => return Action::None,
            }
            self.find(rows);
            return Action::None;
        }
        self.status.clear();
        match key.code {
            KeyCode::Down => self.step(rows, 1),
            KeyCode::Up => self.step(rows, -1),
            KeyCode::Enter | KeyCode::Right => self.selected(rows).map_or(Action::None, |s| Action::Show(s.id)),
            KeyCode::Esc => Action::Leave,
            KeyCode::Char('/') if types(&key) => Action::Search(String::new()),
            KeyCode::Char(c) if types(&key) && c != ' ' => Action::Search(c.to_string()),
            _ => Action::None,
        }
    }

    /// Does what a shortcut, the menu or the right side asks for.
    fn act(&mut self, a: Asked, rows: &[Item], now: Instant) -> Action {
        self.status.clear();
        if a.sign && a.verb == Verb::Pane {
            if let Some(b) = self.before.take() {
                self.origin = b;
            }
            return Action::None;
        }
        let shown = rows.iter().find(|r| r.shown);
        // A hit is not under the lists' cursor until it is acted on.
        let on_chat = matches!(
            a.verb,
            Verb::Close | Verb::Continue | Verb::Screen | Verb::Move | Verb::Rename
        );
        let leaves = matches!(
            a.verb,
            Verb::Pane | Verb::New | Verb::Harness | Verb::Back | Verb::Forward | Verb::Waiting
        );
        if self.searching() && (on_chat || leaves) {
            let hit = self.hit();
            self.end_search();
            if on_chat {
                self.cursor = hit;
            }
        }
        if a.sign && on_chat {
            // Nothing is under it in a new prompt.
            self.cursor = shown.map(|r| r.id);
        } else if a.sign && shown.is_some() {
            self.cursor = shown.map(|r| r.id);
        }
        let sel = self.selected(rows).cloned();
        if on_chat && sel.is_none() && a.verb != Verb::Screen {
            self.status = "no chat here".into();
            self.give_back = a.sign && matches!(a.verb, Verb::Move | Verb::Rename);
            return Action::None;
        }
        match (a.verb, sel) {
            (
                Verb::Yes
                | Verb::No
                | Verb::YesChat
                | Verb::YesAll
                | Verb::YesKind
                | Verb::AutoOff
                | Verb::Option
                | Verb::View
                | Verb::List
                | Verb::Mode,
                _,
            ) => return Action::Sign(a.verb, a.i),
            (Verb::Pane, _) => return Action::Pane,
            (Verb::Menu, _) => {
                self.menu_back(a.sign);
                return Action::Menu;
            }
            (Verb::Up, _) => return self.step(rows, -1),
            (Verb::Down, _) => return self.step(rows, 1),
            (Verb::Back, _) => match self.visits.back(shown.map(|r| r.flow)) {
                Some(id) => return Action::Preview(id),
                None => self.status = "no chat before this one".into(),
            },
            (Verb::Forward, _) => match self.visits.forward() {
                Some(id) => return Action::Preview(id),
                None => self.status = "no chat after this one".into(),
            },
            (Verb::Waiting, _) => match self.next_waiting(rows) {
                Some(id) => return Action::Preview(id),
                None => self.status = "no other chat waits for you".into(),
            },
            (Verb::Find, _) => {
                self.guest = a.sign;
                return Action::Search(String::new());
            }
            (Verb::New, _) => return Action::Compose { other: false },
            (Verb::Harness, _) => return Action::Compose { other: true },
            (Verb::Map, _) => return Action::Map,
            (Verb::Stats, _) => return Action::Stats,
            (Verb::Quit, _) => return Action::Detach,
            (Verb::Stay, _) => return Action::Stay(self.cursor),
            (Verb::Screen, s) => {
                let again = self.pending_r.take().is_some_and(|at| now.duration_since(at) < CONFIRM);
                return Action::Screen {
                    id: s.map(|s| s.id),
                    now: again,
                };
            }
            (Verb::Close, Some(s)) => return Action::Close(s.id),
            (Verb::Continue, Some(s)) if s.state != State::Closed => self.status = format!("{} is not closed", s.id),
            (Verb::Continue, Some(s)) if s.has_return => return Action::Continue(s.id),
            (Verb::Continue, Some(s)) => self.status = format!("{} closed without a return", s.id),
            (Verb::Move, Some(s)) => {
                let label = if s.parent.is_none() {
                    "to topic (empty: new)"
                } else {
                    "(empty: top level)"
                };
                self.input = Some(self.fresh(Kind::Move(s.id), &format!("Move {} {label}", s.id)));
                self.guest = a.sign;
            }
            (Verb::Rename, Some(s)) => match s.topic {
                Some((topic, title)) => {
                    let mut input = self.fresh(Kind::Rename(topic), "Rename topic");
                    input.text = title;
                    self.input = Some(input);
                    self.guest = a.sign;
                }
                None => {
                    self.status = format!("{} has no topic", s.id);
                    self.give_back = a.sign;
                }
            },
            (Verb::Close | Verb::Continue | Verb::Move | Verb::Rename, None) => {}
        }
        Action::None
    }

    /// The next conversation that waits for the user, after the shown one.
    fn next_waiting(&self, rows: &[Item]) -> Option<u32> {
        let list = listed(rows);
        let shown = rows.iter().find(|r| r.shown).map(|r| r.flow);
        let here = list.iter().position(|k| Some(rows[*k].flow) == shown);
        let from = here.map_or(0, |i| i + 1);
        (0..list.len())
            .map(|i| &rows[list[(from + i) % list.len()]])
            .filter(|r| Some(r.flow) != shown)
            .map(|r| speaks(rows, r))
            .find(|r| matches!(r.mark(), "!" | "◆"))
            .map(|r| r.id)
    }

    /// The menu as this pane shows it; `back`: the right side asked for it.
    fn menu_back(&mut self, back: bool) {
        let first = if self.waits {
            vec![Entry::new(&self.keys, Verb::Stay)]
        } else {
            Vec::new()
        };
        self.menu = Some(Menu::new(&self.keys, first, back));
    }

    /// What a key or a click in the menu came to. A choice acts on the chat
    /// shown.
    fn picked(&mut self, m: &Menu, p: Picked, rows: &[Item], now: Instant) -> Action {
        match p {
            Picked::Nothing => Action::None,
            Picked::Closed if m.back => Action::Leave,
            Picked::Closed => Action::None,
            // From the right side, this one is the other pane.
            Picked::Do(Verb::Pane, _) if m.back => Action::None,
            Picked::Do(Verb::Pane, _) => Action::Pane,
            Picked::Do(verb, i) => {
                let action = self.act(Asked { verb, i, sign: true }, rows, now);
                let typed = matches!(action, Action::Search(_)) || self.input.is_some();
                self.guest &= m.back;
                self.give_back = m.back && !typed;
                action
            }
        }
    }

    /// The keys useful now, for the key bar.
    fn tips(&self) -> Vec<String> {
        let own = |all: &[&str]| all.iter().map(|t| Some(t.to_string())).collect::<Vec<_>>();
        let t = |v, what: &str| tip(&self.keys, v, what);
        let mut out;
        if self.menu.is_some() {
            out = own(&["↑↓ choose", "↵ do it", "esc back"]);
        } else if self.searching() {
            out = own(&["↑↓ choose", "↵ open", "esc back"]);
            out.push(t(Verb::Close, "close"));
        } else if self.input.is_some() {
            out = own(&["↵ ok", "esc cancel"]);
        } else {
            out = own(&["↑↓ choose", "↵ open", "esc back", "a letter filters"]);
            out.extend([t(Verb::Close, "close"), t(Verb::Menu, "all keys")]);
        }
        out.into_iter().flatten().collect()
    }

    /// Pasted text goes into the input as it is, newlines and all.
    pub fn paste(&mut self, text: &str, rows: &[Item]) {
        if let Some(input) = &mut self.input {
            input.text.push_str(&text.replace("\r\n", "\n").replace('\r', "\n"));
        }
        self.find(rows);
    }

    fn hit(&self) -> Option<u32> {
        self.search.hits.get(self.search.at).map(|h| h.id)
    }

    fn searching(&self) -> bool {
        self.input.as_ref().is_some_and(|i| i.kind == Kind::Search)
    }

    /// Opens the filter over `docs` with `text` in it; one that is open is
    /// emptied.
    fn start_search(&mut self, docs: Vec<Doc>, text: &str, rows: &[Item]) {
        let mut input = self.fresh(Kind::Search, "Find");
        input.text = text.to_string();
        let lists = if self.searching() {
            self.search.lists
        } else {
            self.offset
        };
        self.input = Some(input);
        self.search = Search {
            docs,
            lists,
            from: rows.iter().find(|r| r.shown).map(|r| r.flow),
            ..Search::default()
        };
        self.find(rows);
    }

    fn end_search(&mut self) {
        self.input = None;
        self.guest = false;
        self.offset = std::mem::take(&mut self.search).lists;
    }

    /// What the filter finds as typed so far, the first one chosen; the recent
    /// chats without a text.
    fn find(&mut self, rows: &[Item]) {
        if let Some(input) = self.input.as_mut().filter(|i| i.kind == Kind::Search) {
            // One line: a pasted newline is a space.
            input.text = input.text.replace('\n', " ");
            self.search.hits = if input.text.trim().is_empty() {
                let from = self.search.from;
                let recent = listed(rows).into_iter().map(|k| &rows[k]);
                recent.filter(|r| Some(r.flow) != from).map(recent_hit).collect()
            } else {
                search::search(&self.search.docs, &input.text, EXCERPT)
            };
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

    /// Moves the cursor, among what a filter found too, and shows the nitty it
    /// lands on.
    pub fn step(&mut self, rows: &[Item], by: isize) -> Action {
        if self.searching() {
            let last = self.search.hits.len().saturating_sub(1);
            self.search.at = self.search.at.saturating_add_signed(by).min(last);
            let shown = |id| rows.iter().any(|r| r.id == id && r.shown);
            return match self.hit() {
                Some(id) if !shown(id) => Action::Preview(id),
                _ => Action::None,
            };
        }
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

    fn wheel(&mut self, rows: &[Item], by: isize) -> Action {
        if let Some(m) = &mut self.menu {
            m.step(by);
            return Action::None;
        }
        if self.input.is_some() && !self.searching() {
            return Action::None;
        }
        self.step(rows, by)
    }

    /// A click anywhere: the map's button, the foot, else a row.
    fn click_at(&mut self, x: u16, y: u16, rows: &[Item]) -> Action {
        if let Some(m) = self.menu.take()
            && let Some(p) = m.click(x, y)
        {
            if p == Picked::Nothing {
                self.menu = Some(m);
                return Action::None;
            }
            return self.picked(&m, p, rows, Instant::now());
        }
        if self.button.contains((x, y).into()) {
            Action::Map
        } else if self.foot_at.contains((x, y).into()) {
            Action::Stats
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

/// Whether the key types a character.
fn types(key: &KeyEvent) -> bool {
    !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
}

/// A row of the filter while nothing is typed.
fn recent_hit(r: &Item) -> Hit {
    Hit {
        id: r.id,
        title: r.title.clone(),
        field: Field::Title,
        excerpt: String::new(),
    }
}

/// What the right side shows now.
fn place(ctx: &Ctx) -> Result<Option<Place>> {
    if home_pane::in_main(ctx)? {
        return Ok(target::target(&ctx.store).map(|t| match t {
            target::Target::Chat(id) => Place::Chat(id),
            target::Target::New { other } => Place::New { other },
        }));
    }
    let main = ctx.tmux.workspace()?.map(|w| w.main);
    let pane = ctx.tmux.panes()?.into_iter().find(|p| Some(&p.id) == main.as_ref());
    Ok(pane.map(|p| p.nitty.map_or(Place::New { other: false }, Place::Chat)))
}

/// Gives the right side the keyboard.
fn select_main(ctx: &Ctx) -> Result<()> {
    match ctx.tmux.workspace()? {
        Some(ws) => ctx.tmux.select(&ws.main),
        None => Ok(()),
    }
}

/// The key that keeps a line in its chat, whichever pane has the screen.
fn stay_key(keys: &Keys) -> String {
    keys.on_screen("stay").unwrap_or_else(|| keys.label(Verb::Stay))
}

/// What the text typed to move a chat asks for: `>42` goes under chat 42.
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
        2 + text::wrap(&format!("{}▏", i.text), width)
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
        vec![Line::from("↵ open  ↑↓ choose  esc back")]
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
    app.foot_at = foot;
    if let Some(ft) = app.foot.as_ref().filter(|_| foot_height > 0) {
        let [gap, text, spark] =
            Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Length(1)]).areas(foot);
        let _ = gap;
        let avg = format!(
            "per chat: {:.1} turns · peak {}",
            ft.turns,
            crate::harness::usage::tokens(ft.peak)
        );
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
    if let Some(m) = &mut app.menu {
        m.draw(f, list);
    } else if app.searching() {
        draw_hits(f, app, rows, list);
    } else {
        draw_rows(f, app, rows, list);
    }
    if let Some(i) = &app.input {
        let mut text = vec![Line::from(""), Line::from(i.label.clone().bold())];
        let typed = text::wrap(&format!("{}▏", i.text), input.width.max(1) as usize);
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
    let now = crate::domain::clock::seconds();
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
    let all = app.input.as_ref().is_some_and(|i| i.text.trim().is_empty());
    let count = match app.search.hits.len() {
        0 => "NOTHING FOUND".to_string(),
        _ if all => " RECENT CHATS".to_string(),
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

fn load_topics(ctx: &Ctx) -> Result<(Vec<crate::domain::nitty::Nitty>, Topics)> {
    let above = ctx
        .launch_settings()
        .map_or(crate::domain::config::ShiftCfg::JOIN_ABOVE, |s| s.join_above);
    crate::store::topics::load_synced(&ctx.store, above)
}

/// The topic typed: its number or shared name, else the first whose title holds the text,
/// ignoring case.
pub fn find_topic(topics: &Topics, all: &[crate::domain::nitty::Nitty], text: &str) -> Option<Id> {
    if let Some(c) = text.parse().ok().and_then(|id| topics.get(&id)) {
        return Some(c.id.clone());
    }
    let text = text.to_lowercase();
    let holds = |c: &&crate::store::topics::Topic| Topics::title(c, all).to_lowercase();
    let exact = topics.list.iter().find(|c| holds(c) == text);
    exact
        .or_else(|| topics.list.iter().find(|c| holds(c).contains(&text)))
        .map(|c| c.id.clone())
}

/// Does what a key asked for.
fn perform(ctx: &Ctx, app: &mut App, action: Action, rows: &[Item]) -> Result<()> {
    match action {
        Action::None => {}
        // First the time: the timeline reads it once it sees the choice. The
        // arrows only step, as Alt+Shift+↑/↓ there, and leave no time.
        Action::Show(id) => {
            ctx.store.opened(id)?;
            run::show(ctx, id, true)?;
        }
        Action::Preview(id) => drop(run::show(ctx, id, false)?),
        Action::Sign(verb, i) => {
            if home_pane::in_main(ctx)?
                && let Some(ws) = ctx.tmux.workspace()?
            {
                ctx.tmux.sign(&ws.main, verb, i)?;
            } else {
                app.status = "Only in the timeline; this chat has its own screen.".into();
            }
        }
        Action::Pane => select_main(ctx)?,
        Action::Leave => {
            // A second esc, pressed to be sure, would interrupt the turn there.
            ctx.tmux.hold_esc()?;
            let Some((to, cursor)) = app.origin.filter(|o| place(ctx).ok().flatten() != Some(o.0)) else {
                return select_main(ctx);
            };
            match to {
                Place::Chat(id) => drop(run::show(ctx, id, true)?),
                Place::New { other } if ctx.launch_settings()?.headless => {
                    home_pane::show(ctx, target::Target::New { other }, true)?;
                }
                Place::New { .. } => run::compose(ctx, false)?,
            }
            app.cursor = cursor;
        }
        Action::Menu => {
            // It has the answers, and more room.
            if home_pane::in_main(ctx)?
                && let Some(ws) = ctx.tmux.workspace()?
            {
                app.menu = None;
                ctx.tmux.select(&ws.main)?;
                ctx.tmux.sign(&ws.main, Verb::Menu, 0)?;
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
            crate::app::moves::to(&ctx.store, id, parent)?;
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
            app.map = crate::ui::band::toggle_map(&ctx.store)?;
            app.status = if app.map && !home_pane::in_main(ctx)? {
                "The map is on; it shows above the timeline only.".into()
            } else {
                String::new()
            };
        }
        Action::Stats => {
            let open = crate::ui::band::toggle_stats(&ctx.store)?;
            app.status = if open && !home_pane::in_main(ctx)? {
                "The statistics are open; they show above the timeline only.".into()
            } else {
                String::new()
            };
        }
        Action::Search(text) => app.start_search(ctx.store.docs()?, &text, rows),
        Action::Close(id) => {
            let told = submit::ask_close(ctx, id);
            let flow = |id| rows.iter().find(|r| r.id == id).map(|r| r.flow);
            if matches!(told, Told::Closed(_))
                && let Some((Place::Chat(from), _)) = app.origin
                && flow(from) == flow(id)
            {
                app.origin = None;
            }
            app.status = told.says();
        }
        Action::Continue(id) => {
            let n = create::continue_from(&ctx.store, id, None)?;
            app.cursor = Some(n.id);
            run::show(ctx, n.id, true)?;
        }
        Action::Screen { id, now } => {
            use crate::app::submit::Toggled;
            // One that a filter found is not shown yet.
            if let Some(id) = id
                && place(ctx)? != Some(Place::Chat(id))
            {
                run::show(ctx, id, false)?;
            }
            app.status = match crate::app::submit::toggle(ctx, id, now)? {
                Toggled::Busy => {
                    app.pending_r = Some(Instant::now());
                    format!("A turn is running; {} again cuts it.", app.keys.label(Verb::Screen))
                }
                Toggled::Off => "`headless` is off: each chat has its own screen.".into(),
                Toggled::Screen => {
                    let key = app.keys.on_screen("screen");
                    let key = key.unwrap_or_else(|| app.keys.label(Verb::Screen));
                    format!("Its own screen; {key} goes back.")
                }
                Toggled::Timeline => String::new(),
            };
        }
        Action::Detach => ctx.tmux.detach()?,
        Action::Stay(id) => {
            // The chat that takes the line now: the last reread may be older.
            // The line may be another's of its conversation.
            let id = home_pane::shown(ctx)?.or(id);
            let flow = |id: u32| rows.iter().find(|r| r.id == id).map(|r| r.flow);
            let waiting = crate::app::shift::waiting_ids(&ctx.store)?;
            let one = |want: &dyn Fn(u32) -> bool| waiting.iter().map(|w| w.0).find(|w| want(*w));
            let id = id.map(|id| one(&|w| w == id).or(one(&|w| flow(w) == flow(id))).unwrap_or(id));
            if let Some(one) = crate::app::shift::keep_new(ctx)? {
                app.status = format!("{one}: one chat for the whole prompt.");
            } else if let Some(id) = id
                && crate::app::shift::stay(ctx, id)?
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
        0 if works => crate::app::monitor::harness_of(pane),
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
    let mut idle = crate::app::idle::Idle::default();
    let mut finished: Option<Finished> = None;
    let mut memory = crate::app::idle::Memory::default();
    let mut rows = Vec::new();
    let mut loaded: Option<Instant> = None;
    let mut sent = (String::new(), String::new(), String::new());
    let mut selected: Option<Option<u32>> = None;
    let mut sampler = Sampler::start();
    let mut watched: Vec<Watched> = Vec::new();
    let started = Instant::now();
    let mut began: Option<u64> = None;
    let mut fresh = Fresh::default();
    let mut bar = Bar::default();
    loop {
        if let Some(wrong) = fresh.read(ctx) {
            app.status = wrong;
        }
        if app.keys != fresh.keys {
            app.keys = fresh.keys.clone();
        }
        let start = target::started(&ctx.store).map(|s| s.at);
        if start != began {
            began = start;
            // One that starts over in the middle keeps the chat shown.
            let new = matches!(target::target(&ctx.store), Some(target::Target::New { .. }));
            if new && ctx.launch_settings().is_ok_and(|s| s.headless) {
                app.begin();
                loaded = None;
            }
        }
        if loaded.is_none_or(|t| t.elapsed() >= REFRESH) {
            let mut gathered = false;
            match gather(ctx) {
                Ok(r) => (rows, gathered) = (r, true),
                Err(e) => app.status = format!("{e:#}"),
            }
            if let (Ok(s), true) = (&settings, gathered) {
                let kept = finished.get_or_insert_with(|| Finished::load(&ctx.store, &rows));
                let now = crate::domain::clock::seconds();
                if let Err(e) = kept.tick(&ctx.store, &mut rows, ctx.tmux.last_key(), s.finished, now) {
                    app.status = format!("{e:#}");
                }
            }
            app.foot = foot(&rows, 30, crate::domain::clock::seconds());
            app.locks = crate::app::lock::waiting(&ctx.store);
            watched = rows.iter().filter_map(watch).collect();
            memory.fill(&mut rows);
            if let Err(e) = publish(ctx, &rows, &mut sent) {
                app.status = format!("{e:#}");
            }
            if let Ok(on) = ctx.tmux.this_pane_active() {
                app.focus(on, || place(ctx).ok().flatten());
            }
            loaded = Some(Instant::now());
            app.settle(&rows);
            let key = stay_key(&app.keys);
            let new_waits = crate::app::shift::new_waits(&ctx.store);
            let ids = crate::app::shift::waiting_ids(&ctx.store).unwrap_or_default();
            app.waits = new_waits || !ids.is_empty();
            if app.status.is_empty() && new_waits {
                app.status = format!("New prompt: a chat per subject; {key} keeps one.");
            }
            if app.status.is_empty()
                && let Some((id, budget)) = ids.first()
            {
                app.status = if *budget {
                    format!("{id}: over budget, handoff first; {key} stays here.")
                } else {
                    format!("{id}: new subject; {key} stays here.")
                };
            }
        }
        app.stops(&rows, Instant::now());
        bar.show(ctx, &app.tips());
        sampler.tick(&watched, &ctx.store);
        app.moving.clone_from(&sampler.traffic);
        app.readings.clone_from(&sampler.readings);
        app.map = crate::ui::band::has_map(&ctx.store);
        app.frame = (started.elapsed().as_millis() / FRAME.as_millis()) as usize;
        terminal.draw(|f| draw(f, &mut app, &rows, &project))?;
        if selected != Some(app.cursor) {
            match selected::select(&ctx.store, app.cursor) {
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
                    right = asked(&app.keys, &k, true).is_some_and(|a| a.sign);
                    // What is shown may have changed there since the last reread.
                    if right && let Ok(at) = place(ctx) {
                        if let Some(Place::Chat(id)) = at
                            && !rows.iter().any(|r| r.id == id)
                            && let Ok(all) = gather(ctx)
                        {
                            rows = all;
                        }
                        for r in &mut rows {
                            r.shown = at == Some(Place::Chat(r.id));
                        }
                    }
                    action = app.key(k, &rows, Instant::now());
                }
                Event::Mouse(m) => match m.kind {
                    MouseEventKind::Down(MouseButton::Left) => action = app.click_at(m.column, m.row, &rows),
                    MouseEventKind::ScrollDown => action = app.wheel(&rows, 1),
                    MouseEventKind::ScrollUp => action = app.wheel(&rows, -1),
                    _ => {}
                },
                Event::Paste(s) => app.paste(&s, &rows),
                // The window may have lost it, not this pane.
                Event::FocusGained | Event::FocusLost => {
                    if let Ok(on) = ctx.tmux.this_pane_active() {
                        app.focus(on, || place(ctx).ok().flatten());
                    }
                }
                _ => {}
            }
        }
        // The answer to what was typed for the right side is told there too.
        let give_back = std::mem::take(&mut app.give_back);
        right |= give_back;
        // A close tells it itself.
        right &= !matches!(action, Action::Close(_));
        let tell = |app: &App| {
            if right && !app.status.is_empty() {
                let _ = home_pane::tell(ctx, &Told::Note(app.status.clone()));
            }
        };
        if give_back && action == Action::None {
            let _ = select_main(ctx);
        }
        if action == Action::None {
            tell(&app);
            if let Some(done) = crate::app::shift::split_new(ctx).transpose() {
                app.status = done.map_or_else(
                    |e| format!("{e:#}"),
                    |new| format!("new prompt opened {}.", ids_of(&new)),
                );
                loaded = None;
            }
            if let Ok(due) = crate::app::shift::due(&ctx.store) {
                for (id, _, budget) in due {
                    let done = if budget {
                        crate::app::shift::ask_handoff(ctx, id)
                            .map(|()| format!("{id}: over budget; writing its handoff."))
                    } else {
                        crate::app::shift::commit(ctx, id)
                            .map(|new| format!("{id}: new subject opened {}.", ids_of(&new)))
                    };
                    app.status = done.unwrap_or_else(|e| format!("{e:#}"));
                    loaded = None;
                }
            }
            if let Ok(ready) = crate::app::shift::handoffs_ready(&ctx.store) {
                for id in ready {
                    app.status = match crate::app::shift::commit_handoff(ctx, id) {
                        Ok(child) => format!("{id}: handed off to {child}."),
                        Err(e) => format!("{e:#}"),
                    };
                    loaded = None;
                }
            }
            match crate::app::feedback::offered(ctx) {
                Ok(None) => {}
                Ok(Some(id)) => app.status = format!("{id}: a draft of feedback about n8s."),
                Err(e) => app.status = format!("feedback: {e:#}"),
            }
            if let Ok(ready) = crate::app::closing::builds_ready(&ctx.store) {
                for id in ready {
                    app.status = match crate::app::closing::start_build(ctx, id) {
                        Ok(child) => format!("{id} closed; {child} builds it."),
                        Err(e) => format!("{id}: the build did not start: {e:#}"),
                    };
                    loaded = None;
                }
            }
            if let Ok(ready) = crate::app::relay::ready(&ctx.store) {
                for id in ready {
                    app.status = match crate::app::relay::start(ctx, id) {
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
                    .tick(ctx, &rows, &app.moving, s.idle, crate::domain::clock::seconds())
                    .is_ok_and(|ended| !ended.is_empty())
            {
                loaded = None;
            }
        }
        if action != Action::None {
            if let Err(e) = perform(ctx, &mut app, action, &rows) {
                app.status = format!("{e:#}");
            }
            if give_back {
                let _ = select_main(ctx);
            }
            tell(&app);
            loaded = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::rows::tests::item;
    use crate::domain::activity::Run;
    use crate::domain::text::wide;
    use crate::harness::driver::{Call, Job};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Modifier;

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn enter() -> KeyEvent {
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
    }

    fn alt(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn code(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    /// Asked for on the right side.
    fn sign(v: Verb) -> KeyEvent {
        key(v.sign())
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
        assert_eq!(app.key(alt('x'), &rows, Instant::now()), Action::None);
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
        for (c, verb, i) in [
            ('y', Verb::Yes, 0),
            ('a', Verb::YesChat, 0),
            ('A', Verb::YesAll, 0),
            ('n', Verb::No, 0),
            ('g', Verb::YesKind, 0),
            ('o', Verb::AutoOff, 0),
            ('l', Verb::List, 0),
            ('v', Verb::View, 0),
            ('m', Verb::Mode, 0),
            ('1', Verb::Option, 0),
            ('9', Verb::Option, 8),
        ] {
            assert_eq!(app.key(alt(c), &rows, t), Action::Sign(verb, i));
        }
        assert_eq!(app.key(alt('M'), &rows, t), Action::Map);
        app.key(alt('t'), &rows, t);
        assert_eq!(app.key(alt('y'), &rows, t), Action::None, "while a topic is typed here");
        assert_eq!(app.key(code(KeyCode::Tab), &rows, t), Action::Pane);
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
        // What finished and stays ends the list, the last to finish at the
        // bottom, whether its process still runs or not.
        (rows[0].waiting, rows[0].kept) = (true, Some(1_002));
        done(&mut rows[1]);
        rows[1].kept = Some(1_001);
        assert_eq!(split(&rows), [vec![4, 5, 6, 7, 8, 2, 1], vec![]]);
        rows[1].kept = Some(1_003);
        assert_eq!(split(&rows)[0], [4, 5, 6, 7, 8, 1, 2]);
        // Stopped in the middle of a turn, it goes down at once.
        rows[1].waiting = false;
        assert_eq!(split(&rows), [vec![4, 5, 6, 7, 8, 1], vec![2]]);
        // A new line brings it to the top.
        (rows[0].waiting, rows[0].wrote) = (false, 200);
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
    fn the_foot_has_one_decimal_keeps_empty_days_and_opens_the_statistics() {
        use crate::harness::usage::{Sent, Usage};
        let now = crate::domain::clock::parse("2026-12-22T12:00:00Z").unwrap();
        let mut rows: Vec<Item> = (1..=3).map(|i| item(i, None, 1, State::Open, u64::from(i))).collect();
        assert_eq!(foot(&rows, 30, now), None);
        for (r, (turns, back)) in rows.iter_mut().zip([(1, 0), (2, 0), (1, 3)]) {
            let sent = Sent {
                cache_read: 10,
                ..Sent::default()
            };
            r.stats.usage = Some(Usage {
                window: 200_000,
                turns,
                peak: 80_000,
                hours: [(now - back * 86_400, sent)].into(),
                ..Usage::default()
            });
        }
        let ft = foot(&rows, 5, now).unwrap();
        assert_eq!(ft.per_day, [0, 10, 0, 0, 20]);
        let mut app = App {
            foot: Some(ft),
            ..App::default()
        };
        let s = screen(&mut app, &rows, 14);
        assert_eq!(s[12].trim_end(), "per chat: 1.3 turns · peak 80k");
        assert_eq!(s[13].trim_end(), " ▄  █");
        assert_eq!(
            (app.click_at(0, 12, &rows), app.click_at(29, 13, &rows)),
            (Action::Stats, Action::Stats)
        );
        assert_ne!(app.click_at(0, 10, &rows), Action::Stats);
        // While something is typed there is no foot.
        app.input = Some(Input {
            kind: Kind::Search,
            label: String::new(),
            text: String::new(),
        });
        screen(&mut app, &rows, 14);
        assert_ne!(app.click_at(0, 13, &rows), Action::Stats);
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
            crate::app::monitor::plain(&rows[0].live_says(None, now, 26)),
            "bg: Run the tests · 4m 10s"
        );
        rows[0].jobs.push(job("b"));
        assert_eq!(
            crate::app::monitor::plain(&rows[0].live_says(None, now, 26)),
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
            format!("finished · {}", crate::domain::clock::local(now - 7300, now))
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
            since: crate::domain::clock::seconds() - 80,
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
            since: crate::domain::clock::seconds(),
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
    fn the_new_prompt_is_on_the_right_and_its_topic_is_told_once() {
        let t = Instant::now();
        let mut app = App::default();
        app.settle(&[]);
        assert!(app.input.is_none(), "the first prompt is written in the main area");
        assert_eq!(app.key(ctrl('n'), &[], t), Action::Compose { other: false });
        let mut rows = vec![item(1, None, 1, State::Open, 0)];
        rows[0].shown = true;
        rows[0].topic = Some((Id::Local(1), "rust".into()));
        app.settle(&rows);
        assert_eq!((app.cursor, app.status.as_str()), (Some(1), "1 → # rust"));
        assert_eq!(app.key(alt('h'), &rows, t), Action::Compose { other: true });
        app.settle(&rows);
        assert_eq!(app.status, "");
    }

    #[test]
    fn a_chat_moves_and_its_topic_is_renamed() {
        let mut rows = vec![item(1, None, 1, State::Open, 0), item(2, Some(1), 2, State::Open, 0)];
        rows[0].topic = Some((Id::Local(3), "rust".into()));
        let t = Instant::now();
        let mut app = App {
            cursor: Some(1),
            ..App::default()
        };
        app.key(alt('t'), &rows, t);
        assert_eq!(
            app.key(enter(), &rows, t),
            Action::Move {
                id: 1,
                to: String::new()
            }
        );
        app.key(alt('e'), &rows, t);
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
        app.key(alt('t'), &rows, t);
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
            app.key(alt('t'), &rows, t);
            app.paste(typed, &rows);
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
        assert_eq!(app.key(code(KeyCode::Up), &rows, t), Action::None, "at the top");
        assert_eq!(app.key(code(KeyCode::Down), &rows, t), Action::Preview(2));
        assert_eq!(app.key(code(KeyCode::Down), &rows, t), Action::None, "at the end");
        assert_eq!(app.key(alt('c'), &rows, t), Action::None);
        rows[1].has_return = true;
        assert_eq!(app.key(alt('c'), &rows, t), Action::Continue(2));
        assert_eq!(app.key(enter(), &rows, t), Action::Show(2));

        rows.push(item(3, Some(1), 2, State::Open, 3));
        rows[2].shown = true;
        app.settle(&rows);
        assert_eq!(app.cursor, Some(3), "a cut's reply takes the cursor");
        app.key(code(KeyCode::Down), &rows, t);
        app.settle(&rows);
        assert_eq!(app.cursor, Some(1), "and it stays where the user moves it");
    }

    #[test]
    fn a_sign_acts_on_the_shown_chat_and_a_key_on_the_one_under_the_cursor() {
        let mut rows = vec![item(1, None, 1, State::Open, 0), item(2, Some(1), 2, State::Open, 0)];
        rows[1].shown = true;
        let t = Instant::now();
        let mut app = App {
            cursor: Some(1),
            ..App::default()
        };
        assert_eq!(app.key(alt('x'), &rows, t), Action::Close(1));
        assert_eq!(app.key(sign(Verb::Close), &rows, t), Action::Close(2));
        assert_eq!(app.cursor, Some(2));
        assert_eq!(app.key(sign(Verb::New), &rows, t), Action::Compose { other: false });
        // A key never types a letter of its own, nor leaves what is typed.
        app.cursor = Some(1);
        app.key(alt('t'), &rows, t);
        app.key(key('h'), &rows, t);
        for c in [alt('x'), ctrl('n'), ctrl('k'), alt('h')] {
            assert_eq!(app.key(c, &rows, t), Action::None);
        }
        app.key(key('?'), &rows, t);
        assert_eq!(app.input.take().unwrap().text, "h?");

        rows[1].state = State::Closed;
        rows[1].has_return = true;
        app.cursor = Some(1);
        assert_eq!(app.key(sign(Verb::Continue), &rows, t), Action::Continue(2));
        // In a new prompt no chat is meant.
        rows[1].shown = false;
        assert_eq!(app.key(sign(Verb::Continue), &rows, t), Action::None);
        assert_eq!(app.status, "no chat here");

        // Twice cuts the turn, whichever pane asked.
        rows[0].shown = true;
        app.cursor = Some(1);
        app.pending_r = Some(t);
        for now in [true, false] {
            assert_eq!(app.key(alt('r'), &rows, t), Action::Screen { id: Some(1), now });
        }
    }

    #[test]
    fn what_the_right_side_has_typed_here_gives_the_keyboard_back() {
        let mut rows = vec![item(1, None, 1, State::Open, 0)];
        rows[0].shown = true;
        rows[0].topic = Some((Id::Local(3), "rust".into()));
        let t = Instant::now();
        let mut app = App {
            cursor: Some(1),
            ..App::default()
        };
        let esc = code(KeyCode::Esc);
        app.key(sign(Verb::Rename), &rows, t);
        assert_eq!(app.key(esc, &rows, t), Action::Leave);
        app.key(alt('e'), &rows, t);
        assert_eq!(app.key(esc, &rows, t), Action::None, "it only cancels");
        assert_eq!(app.key(esc, &rows, t), Action::Leave);
        app.key(sign(Verb::Move), &rows, t);
        app.key(enter(), &rows, t);
        assert!(std::mem::take(&mut app.give_back));
        app.key(alt('t'), &rows, t);
        app.key(enter(), &rows, t);
        assert!(!app.give_back);
    }

    #[test]
    fn the_menu_acts_and_goes_back_to_who_opened_it() {
        let mut rows = vec![item(1, None, 1, State::Open, 0), item(2, None, 1, State::Open, 1)];
        rows[0].shown = true;
        let t = Instant::now();
        let mut app = App {
            cursor: Some(1),
            ..App::default()
        };
        let (esc, mark, down) = (code(KeyCode::Esc), key('?'), code(KeyCode::Down));
        assert_eq!(app.key(mark, &rows, t), Action::Menu);
        assert!(screen(&mut app, &rows, 24)[1].contains("new chat"));
        assert_eq!(app.key(esc, &rows, t), Action::None);
        app.key(mark, &rows, t);
        app.key(mark, &rows, t);
        assert!(app.menu.is_none(), "the same key closes it");
        app.key(sign(Verb::Menu), &rows, t);
        assert_eq!(app.key(esc, &rows, t), Action::Leave);

        app.key(mark, &rows, t);
        app.key(down, &rows, t);
        assert_eq!(app.key(enter(), &rows, t), Action::Close(1));
        assert!(!app.give_back);
        app.key(sign(Verb::Menu), &rows, t);
        app.key(down, &rows, t);
        assert_eq!(app.key(enter(), &rows, t), Action::Close(1));
        assert!(app.give_back);
        // A shortcut acts at once.
        app.key(mark, &rows, t);
        assert_eq!(app.key(alt('m'), &rows, t), Action::Sign(Verb::Mode, 0));
        assert!(app.menu.is_none());

        app.waits = true;
        app.key(mark, &rows, t);
        assert_eq!(app.key(enter(), &rows, t), Action::Stay(Some(1)), "first what waits");
    }

    #[test]
    fn back_forward_and_the_next_that_waits() {
        let mut rows: Vec<Item> = (1..=4).map(|i| item(i, None, 1, State::Open, u64::from(i))).collect();
        let t = Instant::now();
        let mut app = App::default();
        let show = |rows: &mut Vec<Item>, id| rows.iter_mut().for_each(|r| r.shown = r.id == id);
        let long = t + STOP;
        for id in [1, 2, 3] {
            show(&mut rows, id);
            app.stops(&rows, t);
            app.stops(&rows, long);
        }
        // One only passed by does not count, nor one seen from here.
        show(&mut rows, 4);
        app.stops(&rows, t);
        app.focused = true;
        app.stops(&rows, long);
        app.stops(&rows, long + STOP);
        let arrow = |c| KeyEvent::new(c, KeyModifiers::ALT);
        assert_eq!(app.key(arrow(KeyCode::Left), &rows, t), Action::Preview(3));
        show(&mut rows, 3);
        assert_eq!(app.key(sign(Verb::Back), &rows, t), Action::Preview(2));
        show(&mut rows, 2);
        assert_eq!(app.key(arrow(KeyCode::Right), &rows, t), Action::Preview(3));
        show(&mut rows, 3);
        assert_eq!(app.key(arrow(KeyCode::Right), &rows, t), Action::None);
        assert_eq!(app.status, "no chat after this one");

        // Listed 4, 3, 2, 1; shown is 3.
        assert_eq!(app.key(alt('w'), &rows, t), Action::None);
        assert_eq!(app.status, "no other chat waits for you");
        for id in [1, 4] {
            let r = &mut rows[id - 1];
            (r.run, r.waiting, r.asks) = (Run::Running, true, id == 1);
            r.question = Some("which?".into());
        }
        assert_eq!(app.key(alt('w'), &rows, t), Action::Preview(1));
        show(&mut rows, 1);
        assert_eq!(app.key(sign(Verb::Waiting), &rows, t), Action::Preview(4), "around");
    }

    #[test]
    fn esc_goes_back_to_where_the_user_came_from() {
        let mut app = App {
            cursor: Some(1),
            ..App::default()
        };
        app.focus(true, || Some(Place::Chat(1)));
        app.focus(true, || panic!("it has the keyboard already"));
        assert_eq!(app.origin, Some((Place::Chat(1), Some(1))));
        // A menu in the timeline, opened from here and left, changes nothing.
        app.cursor = Some(2);
        app.focus(false, || None);
        app.focus(true, || Some(Place::Chat(2)));
        app.key(sign(Verb::Pane), &[], Instant::now());
        assert_eq!(app.origin, Some((Place::Chat(1), Some(1))));
        app.focus(false, || None);
        app.focus(true, || Some(Place::New { other: false }));
        assert_eq!(app.origin, Some((Place::New { other: false }, Some(2))));
    }

    #[test]
    fn a_changed_shortcut_acts_and_the_old_one_does_not() {
        let own = [("close".to_string(), "M-q".to_string())].into();
        let rows = vec![item(1, None, 1, State::Open, 0)];
        let mut app = App {
            cursor: Some(1),
            keys: Keys::new(&own, &BTreeMap::new(), "F2").unwrap(),
            ..App::default()
        };
        let t = Instant::now();
        assert_eq!(app.key(alt('x'), &rows, t), Action::None);
        assert_eq!(app.key(alt('q'), &rows, t), Action::Close(1));
        assert!(app.tips().contains(&"alt+q close".to_string()));
        assert_eq!(app.tips().last().unwrap(), "? all keys");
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
        app.key(code(KeyCode::Up), &rows, t);
        app.key(code(KeyCode::Up), &rows, t);
        let lists = screen(&mut app, &rows, 16);
        assert_ne!(before, lists);

        assert_eq!(app.key(key('/'), &rows, t), Action::Search(String::new()));
        assert_eq!(app.key(key('j'), &rows, t), Action::Search("j".into()));
        app.start_search(docs(), "j", &rows);
        screen(&mut app, &rows, 16);
        for c in ['o', 'k', 'e'] {
            assert_eq!(app.key(key(c), &rows, t), Action::None);
        }
        let s = screen(&mut app, &rows, 16);
        assert_eq!(s[1].trim_end(), "10 FOUND");
        assert!(
            s[2].starts_with("›t19") && s[3].starts_with("  seed …out jokes, long eno…"),
            "{s:?}"
        );
        for _ in 0..30 {
            app.key(code(KeyCode::Down), &rows, t);
        }
        assert_eq!(app.key(code(KeyCode::Up), &rows, t), Action::Preview(3));
        app.key(code(KeyCode::Down), &rows, t);
        let s = screen(&mut app, &rows, 16);
        assert!(
            s.iter().any(|l| l.starts_with("›t1 ")),
            "the chosen one stays in view: {s:?}"
        );
        app.settle(&rows);
        assert_eq!(app.key(code(KeyCode::Esc), &rows, t), Action::Leave);
        assert_eq!(screen(&mut app, &rows, 16), lists);
        assert_eq!(app.cursor, Some(14));

        // Enter shows the chosen chat, a closed one too;
        // with nothing found it does nothing.
        app.start_search(docs(), "", &rows);
        app.paste("jokes\n", &rows);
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
        app.start_search(docs(), "", &rows);
        app.paste("jokes", &rows);
        screen(&mut app, &rows, 16);
        assert_eq!(app.click(1, &rows), Action::None);
        assert_eq!(app.click(5, &rows), Action::Show(17));
        assert!(app.input.is_none());

        // Empty: the recent ones, without the one shown; a blank is not typed.
        let mut rows = rows;
        rows[19].shown = true;
        app.start_search(docs(), "", &rows);
        app.key(key(' '), &rows, t);
        let s = screen(&mut app, &rows, 16);
        assert!(s[1].starts_with(" RECENT") && s[2].starts_with("›t19"), "{s:?}");
        // What acts on a chat takes the one chosen, and ends the filter.
        assert_eq!(app.key(alt('x'), &rows, t), Action::Close(19));
        assert_eq!((app.cursor, app.input.is_none()), (Some(19), true));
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
