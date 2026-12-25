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

mod draw;
mod input;
mod perform;
mod run;
#[cfg(test)]
mod tests;

pub use self::run::run;

use crate::app::monitor::Reading;
use crate::app::rows::{Item, heads, speaks};
use crate::domain::nitty::NittyId;
use crate::domain::search::{self, Doc, Hit};
use crate::store::topics::Id;
use ratatui::layout::Rect;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

/// A search hit's excerpt: what fits after `  return ` in 30 columns.
const EXCERPT: usize = 21;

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
    pub fn start_empty(&mut self) {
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
        self.announce(rows);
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

    fn searching(&self) -> bool {
        self.input.as_ref().is_some_and(|i| i.kind == Kind::Search)
    }

    /// Opens the search input over `docs`.
    fn start_search(&mut self, docs: Vec<Doc>) {
        self.input = Some(self.new_input(Kind::Search, "Search"));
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

    fn new_input(&self, kind: Kind, label: &str) -> Input {
        Input {
            kind,
            label: label.to_string(),
            text: String::new(),
        }
    }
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

/// Where a chat went, on one line of the sidebar.
fn went(id: NittyId, topic: &str) -> String {
    let mut short: String = topic.chars().take(20).collect();
    if short.len() < topic.len() {
        short.push('…');
    }
    format!("{id} → # {short}")
}
