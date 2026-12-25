//! `n8s sidebar`: the list on the left of the workspace.
//!
//! The conversations (`flow.rs`), the one the user wrote in last on top, each
//! with its state on a second line: first those that work, ask or did not
//! start, then what finished, then the stopped and closed ones. Activity
//! moves nothing: it only changes the mark and the second line. It rereads
//! the store and tmux every second and holds no state of its own beyond the
//! cursor, whether it has the keyboard and an input being typed. It also
//! writes which chat is selected, for the other panes. The title bar and the
//! selected row light up only while this pane has the keyboard: otherwise
//! moving here changes nothing visible.
//!
//! It is a picker: a letter filters the list, `↑↓` preview, `esc` goes back to
//! where the user came from. The shortcuts (`ui/keys.rs`) act on the chat under
//! the cursor; asked for from the right side, on the one shown there.

mod actions;
mod draw;
mod input;
mod perform;
mod run;
#[cfg(test)]
mod tests;

pub use self::run::run;

use crate::app::monitor::Reading;
use crate::app::rows::{Item, heads, speaks};
use crate::domain::keys::Keys;
use crate::domain::nitty::NittyId;
use crate::domain::search::{self, Doc, Field, Hit};
use crate::domain::visits::Visits;
use crate::store::topics::Id;
use crate::ui::menu::Menu;
use ratatui::layout::Rect;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

/// A search hit's excerpt: what fits after `  return ` in 30 columns.
const EXCERPT: usize = 21;
/// A chat shown this long, with the keyboard, is one the user stopped at.
const STOP: Duration = Duration::from_secs(1);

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

/// What the input being typed is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Move(NittyId),
    Rename(Id),
    Search,
}

/// What the right side shows.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Place {
    Chat(NittyId),
    New { other: bool },
}

/// Where the user was, and the cursor then.
type Origin = (Place, Option<NittyId>);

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
    from: Option<NittyId>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    pub kind: Kind,
    pub label: String,
    pub text: String,
}

#[derive(Debug)]
pub struct App {
    pub cursor: Option<NittyId>,
    /// The nitty in the main area at the last reread.
    last_shown: Option<NittyId>,
    /// `n8s` started empty: no row is selected until one is chosen.
    empty: bool,
    /// It did just now: what the next reread finds shown is of before.
    fresh: bool,
    /// The newest chat known when the sidebar started, or whose topic the
    /// status line announced since.
    announced: Option<NittyId>,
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
    stop: Option<(NittyId, Instant)>,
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
    lines: Vec<Option<NittyId>>,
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
    pub moving: BTreeSet<NittyId>,
    /// What each chat at work does now (`monitor.rs`).
    pub readings: BTreeMap<NittyId, Reading>,
    /// Which of `MOVING` is drawn; it only grows.
    pub frame: usize,
    /// The chats waiting for a lock (`n8s lock`), and the lock's name.
    pub locks: Vec<(NittyId, String)>,
}

impl Default for App {
    fn default() -> Self {
        App {
            cursor: None,
            last_shown: None,
            empty: false,
            fresh: false,
            announced: None,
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

    /// `n8s` started empty.
    pub fn start_empty(&mut self) {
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
        self.announce(rows);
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

    /// Says once where a new chat went.
    fn announce(&mut self, rows: &[Item]) {
        let Some(newest) = self.announced else {
            self.announced = Some(rows.iter().map(|r| r.id).max().unwrap_or(NittyId(0)));
            return;
        };
        if let Some(r) = rows.iter().find(|r| r.shown && r.parent.is_none() && r.id > newest)
            && let Some((_, topic)) = &r.topic
        {
            self.announced = Some(r.id);
            if self.status.is_empty() {
                self.status = went(r.id, topic);
            }
        }
    }

    fn hit(&self) -> Option<NittyId> {
        self.search.hits.get(self.search.at).map(|h| h.id)
    }

    fn searching(&self) -> bool {
        self.input.as_ref().is_some_and(|i| i.kind == Kind::Search)
    }

    /// Opens the filter over `docs` with `text` in it; one that is open is
    /// emptied.
    fn start_search(&mut self, docs: Vec<Doc>, text: &str, rows: &[Item]) {
        let mut input = self.new_input(Kind::Search, "Find");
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

    fn new_input(&self, kind: Kind, label: &str) -> Input {
        Input {
            kind,
            label: label.to_string(),
            text: String::new(),
        }
    }
}

/// Where a chat went, on one line of the sidebar.
fn went(id: NittyId, topic: &str) -> String {
    let mut short: String = topic.chars().take(20).collect();
    if short.len() < topic.len() {
        short.push('…');
    }
    format!("{id} → # {short}")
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
