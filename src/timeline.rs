//! `n8s timeline`: every chat in one scroll, in the order the user wrote
//! (The composer, point 1), read-only, above the main area.
//!
//! A turn is one line of the user and all that followed it. Each conversation
//! (`flow.rs`) is one block, under a divider that names it, placed by its last
//! turn; inside it nothing tells its chats apart (point 18), and their turns
//! stand in the order the user wrote. A chat still running above the last
//! block folds its running turn to a live line. The pane follows the chat
//! the sidebar selects, and a new turn scrolls to the end. A click on a
//! divider gives that chat the keyboard, in the main area; what is typed
//! here goes to the main area too.
//!
//! Once a turn has its answer, the steps to it (tool calls, and what the
//! harness said between them) hide behind one grey line; a click shows them.
//!
//! With `headless` on, `home.rs` draws the same scroll as an accordion (The
//! composer, point 12): a conversation that is not open is one line, and a
//! scroll bar stands on the right edge. There the conversations stand by when
//! the user last opened them (point 21).

use crate::flow::Flows;
use crate::harness::{CLOSING_PREFIX, HANDOFF_PREFIX};
use crate::nitty::{Nitty, State, Store, WAITING, without_header};
use crate::prompt::{prompt_of, selected_path, wrap};
use crate::run::{self, Ctx};
use crate::sidebar::{midturn, urgency};
use crate::thread::{self, Entry};
use crate::topics::Topics;
use anyhow::Result;
use ratatui::Frame;
use ratatui::crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

const REFRESH: Duration = Duration::from_secs(1);
/// More tool calls in a row than this fold to a count and the last one.
const TOOLS: usize = 3;
const WHEEL: usize = 3;
/// What n8s writes of itself in a chat; what follows it is another answer.
const ASKED: &str = "n8s asked for";
/// Closes the chat whose heading, or input box, it stands on.
pub(crate) const CROSS: &str = " ✕ ";
/// Its columns, all of which take the click.
pub(crate) const CROSS_WIDTH: u16 = 3;

/// A line of the user, and what followed it.
#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    pub at: String,
    pub prompt: String,
    pub entries: Vec<Entry>,
}

/// What a chat is doing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Doing {
    /// In the middle of a turn.
    Running,
    /// Stopped in the middle of a turn: a permission, or a question.
    Asks,
    /// Its turn ended, and jobs it started still run.
    Background,
    /// Its turn ended with a question.
    Waiting,
    /// Its turn ended without one.
    Finished,
    /// Open, without a process.
    Ended,
    Closed,
}

impl Doing {
    /// The mark, as in the sidebar, and the words after a folded prompt.
    pub(crate) fn says(self) -> (&'static str, &'static str) {
        match self {
            Doing::Running => ("●", "running"),
            Doing::Asks => ("!", "waits for your answer"),
            Doing::Background => ("◐", "in background"),
            Doing::Waiting => ("◆", "waiting for you"),
            Doing::Finished => ("✓", "finished"),
            Doing::Ended => ("◌", ""),
            Doing::Closed => (" ", "closed"),
        }
    }
}

/// What a divider or a folded line says of a chat.
#[derive(Debug, Clone, PartialEq)]
pub struct Chat {
    pub title: String,
    pub parent: Option<u32>,
    pub topic: Option<String>,
    pub doing: Doing,
    /// What it waits for an answer to, whole: shown at its block's end.
    pub asks: Vec<String>,
    /// What it asks is answered with a yes until its turn ends.
    pub auto: bool,
}

impl Chat {
    pub(crate) fn of(n: &Nitty, all: &[Nitty], topics: &Topics, doing: Doing) -> Chat {
        let top = n.ancestors.first().copied().unwrap_or(n.id);
        let topic = topics.of(top).map(|t| Topics::title(t, all));
        Chat {
            title: n.meta.title.clone(),
            parent: n.parent(),
            topic,
            doing,
            asks: Vec::new(),
            auto: false,
        }
    }
}

/// What the user wrote, without what n8s put around it.
pub(crate) fn clean(n: &Nitty, text: &str) -> String {
    let text = crate::notice::strip(text);
    if !text.starts_with("[nanonities] nitty ") {
        return text.trim().to_string();
    }
    // The first message: the header, the seed, then what was added to it. The
    // header may hold the seed's words too.
    let added = without_header(text)
        .strip_prefix(n.seed.as_str())
        .unwrap_or_default()
        .trim();
    let prompt = prompt_of(n);
    if added.is_empty() {
        prompt.to_string()
    } else {
        format!("{prompt}\n\n{added}")
    }
}

/// A chat's turns. Without entries, its seed alone.
pub fn turns(n: &Nitty, entries: Vec<(String, Entry)>) -> Vec<Turn> {
    let start = |at: String| Turn {
        at,
        prompt: prompt_of(n).to_string(),
        entries: Vec::new(),
    };
    let mut out: Vec<Turn> = Vec::new();
    for (at, e) in entries {
        let e = match e {
            Entry::User(t) if t.starts_with(CLOSING_PREFIX) => Entry::Tool(format!("{ASKED} the return")),
            Entry::User(t) if t.starts_with(HANDOFF_PREFIX) => Entry::Tool(format!("{ASKED} a handoff")),
            Entry::User(t) if t.starts_with("[Request interrupted") => Entry::Tool("interrupted".into()),
            Entry::User(t) => {
                out.push(Turn {
                    at,
                    prompt: clean(n, &t),
                    entries: Vec::new(),
                });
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

/// What a click on a line does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Divider,
    /// The live line of a folded turn.
    Live,
    /// The one line of a conversation that is not open.
    Folded,
    /// What an open chat waits for an answer to.
    Asks,
    /// Stands for the steps of an answered turn.
    Steps,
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
    wrap(prompt, width.saturating_sub(2))
        .into_iter()
        .map(|l| Line::from(vec![Span::raw("› ").cyan(), Span::raw(l).bold()]))
        .collect()
}

fn tool_line(text: &str, width: usize) -> Line<'static> {
    Line::from(format!(
        "⚙ {}",
        text.chars().take(width.saturating_sub(2)).collect::<String>()
    ))
    .dark_gray()
}

/// Which entries were only steps to an answer: the tool calls, and what was
/// said between them. None where no answer followed, as after an interrupt.
/// Text of more than one line stays: it may be an answer that the chat gave
/// before it went on working.
fn steps(entries: &[Entry]) -> Vec<bool> {
    let asked = |e: &Entry| matches!(e, Entry::Tool(s) if s.starts_with(ASKED));
    let mut out = Vec::new();
    for part in entries.chunk_by(|_, b| !asked(b)) {
        let answered = matches!(part.last(), Some(Entry::Assistant(_)));
        out.extend(part.iter().enumerate().map(|(i, e)| {
            answered
                && i + 1 < part.len()
                && match e {
                    Entry::Tool(_) => true,
                    Entry::Assistant(s) => !s.trim().contains('\n'),
                    Entry::User(_) => false,
                }
        }));
    }
    out
}

/// How a turn shows its steps.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Steps {
    /// It still runs: as they come.
    Live,
    Hidden,
    /// Hidden, and opened by a click.
    Opened,
}

/// A turn's lines, and which of them stands for its steps.
fn body(t: &Turn, width: usize, show: Steps) -> (Vec<Line<'static>>, Option<usize>) {
    let mut out = prompt_lines(&t.prompt, width);
    let hide = if show == Steps::Live {
        vec![false; t.entries.len()]
    } else {
        steps(&t.entries)
    };
    let count = hide.iter().filter(|h| **h).count();
    let toggle = (count > 0).then(|| {
        let mark = if show == Steps::Opened { "▾" } else { "▸" };
        out.push(Line::from(format!("{mark} {count} step{}", if count == 1 { "" } else { "s" })).dark_gray());
        out.len() - 1
    });
    let shown: Vec<&Entry> = t
        .entries
        .iter()
        .zip(hide)
        .filter(|(_, h)| !h || show == Steps::Opened)
        .map(|(e, _)| e)
        .collect();
    for run in shown.chunk_by(|a, b| matches!((a, b), (Entry::Tool(_), Entry::Tool(_)))) {
        out.push(Line::from(""));
        match run {
            [Entry::User(s) | Entry::Assistant(s)] => out.extend(wrap(s, width).into_iter().map(Line::from)),
            tools => {
                let all: Vec<&str> = tools
                    .iter()
                    .filter_map(|e| if let Entry::Tool(s) = e { Some(s.as_str()) } else { None })
                    .collect();
                if all.len() > TOOLS && show != Steps::Opened {
                    out.push(tool_line(&format!("{} tool calls, the last one:", all.len()), width));
                    out.push(tool_line(all[all.len() - 1], width));
                } else {
                    out.extend(all.into_iter().map(|s| tool_line(s, width)));
                }
            }
        }
    }
    (out, toggle)
}

/// `── 50 · new chat · # topic · title ─────`, and `✕` at the end if `cross`.
fn divider(id: u32, chat: &Chat, width: usize, cross: bool) -> Line<'static> {
    let end = if cross { CROSS } else { "" };
    let width = width.saturating_sub(end.chars().count());
    let what = chat
        .parent
        .map_or("new chat".to_string(), |p| format!("new chat, reply to {p}"));
    // A topic without a name of its own has its first chat's title.
    let topic = chat.topic.as_ref().filter(|t| **t != chat.title).map(|t| {
        let short: String = t.chars().take(24).collect();
        format!(
            " · # {}{}",
            short.trim_end(),
            if t.chars().count() > 24 { "…" } else { "" }
        )
    });
    let head = format!(
        "── {id} · {what}{}{}",
        topic.unwrap_or_default(),
        if chat.auto { " · auto-yes" } else { "" }
    );
    let mut text: String = format!("{head} · {}", chat.title)
        .chars()
        .take(width.saturating_sub(3))
        .collect();
    text.push(' ');
    let fill = width.saturating_sub(Span::raw(text.as_str()).width());
    text.push_str(&"─".repeat(fill));
    text.push_str(end);
    Line::from(text).cyan().bold()
}

/// `text` on one line of at most `width` columns, cut with `…`.
pub(crate) fn cut(text: &str, width: usize) -> String {
    let (mut out, mut used) = (String::new(), 0);
    for (i, word) in text.split_whitespace().enumerate() {
        for c in (i > 0).then_some(' ').into_iter().chain(word.chars()) {
            used += Span::raw(c.to_string()).width();
            if used > width {
                while Span::raw(out.as_str()).width() + 1 > width && out.pop().is_some() {}
                return if width == 0 {
                    out
                } else {
                    format!("{}…", out.trim_end())
                };
            }
            out.push(c);
        }
    }
    out
}

/// `● 49 · the prompt, cut…  running`: the state stands on the right.
fn folded(id: u32, chat: &Chat, prompt: &str, width: usize) -> Line<'static> {
    let (mark, state) = chat.doing.says();
    let state = if chat.auto {
        format!("{state} · auto-yes")
    } else {
        state.to_string()
    };
    let head = format!("{mark} {id} · ");
    let used =
        Span::raw(head.as_str()).width() + Span::raw(state.as_str()).width() + if state.is_empty() { 0 } else { 2 };
    let prompt = cut(prompt, width.saturating_sub(used));
    let gap = " "
        .repeat(width.saturating_sub(used + Span::raw(prompt.as_str()).width()) + if state.is_empty() { 0 } else { 2 });
    let calls = matches!(chat.doing, Doing::Running | Doing::Background | Doing::Asks);
    let tone = match chat.doing {
        Doing::Asks => Style::default().red().bold(),
        Doing::Running | Doing::Background => Style::default().yellow(),
        _ => Style::default().dark_gray(),
    };
    Line::from(vec![
        Span::styled(head, if calls { tone } else { Style::default().cyan() }),
        Span::raw(prompt),
        Span::raw(gap),
        Span::styled(state, tone),
    ])
}

/// Grows whenever a turn does: also while its last reply is being written.
fn weight(t: &Turn) -> usize {
    t.entries
        .iter()
        .map(|e| {
            1 + match e {
                Entry::User(s) | Entry::Assistant(s) | Entry::Tool(s) => s.len(),
            }
        })
        .sum()
}

/// The wrapped bodies: for each turn, the width, the weight and the steps
/// they were made with, and the line that stands for the steps. A transcript
/// only grows.
type Bodies = HashMap<Key, ((usize, usize, Steps), Rc<Vec<Line<'static>>>, Option<usize>)>;

#[derive(Default)]
pub struct App {
    pub turns: BTreeMap<u32, Rc<Vec<Turn>>>,
    pub chats: BTreeMap<u32, Chat>,
    /// The chat in the main area, where the user's next line goes.
    pub target: Option<u32>,
    /// Running chats shown in full above the last block.
    pub unfolded: BTreeSet<u32>,
    /// Answered turns whose steps a click opened.
    steps: BTreeSet<Key>,
    /// Which chats are one conversation.
    pub flows: Flows,
    /// The chats whose conversations are here, the others being hidden whole;
    /// none hides nothing (The composer, point 20).
    pub visible: Option<BTreeSet<u32>>,
    /// Conversations fold to one line; those in `open` do not.
    pub accordion: bool,
    pub open: BTreeSet<u32>,
    /// When the user last opened each chat or wrote in it ([`Nitty::last_open`]);
    /// one that is not here counts from its last line.
    pub opened: BTreeMap<u32, String>,
    pub rows: Vec<Row>,
    bodies: Bodies,
    width: usize,
    /// The first row on screen.
    pub top: usize,
    /// Stays at the end as it grows.
    pub follow: bool,
    height: usize,
    last: Option<Key>,
    /// The next draw shows the end of this chat's last turn.
    to_end: Option<u32>,
    /// The scroll bar's column, as last drawn.
    bar: Rect,
    /// The bar is held: the row of the press, and `top` then.
    grab: Option<(u16, usize)>,
}

impl App {
    fn is_open(&self, id: u32) -> bool {
        !self.accordion || self.open.contains(&self.flows.of(id))
    }

    /// Whether the conversation of `id` is not shown at all.
    pub(crate) fn hidden(&self, id: u32) -> bool {
        self.visible
            .as_ref()
            .is_some_and(|v| !v.iter().any(|o| self.flows.together(*o, id)))
    }

    /// Brings a hidden conversation in.
    pub(crate) fn bring(&mut self, id: u32) {
        if let Some(v) = &mut self.visible {
            v.insert(id);
        }
    }

    /// Whether nothing is shown, though there are conversations.
    pub(crate) fn all_hidden(&self) -> bool {
        self.rows.is_empty() && self.turns.keys().any(|id| self.hidden(*id))
    }

    /// The conversations shown.
    fn blocks(&self) -> Vec<Vec<Key>> {
        self.all_blocks().into_iter().filter(|b| !self.hidden(b[0].0)).collect()
    }

    /// The conversations, by when the user last opened them or wrote in them:
    /// the turns of all their chats, in the order of the user's lines.
    fn all_blocks(&self) -> Vec<Vec<Key>> {
        let mut all: BTreeMap<u32, Vec<Key>> = BTreeMap::new();
        for (id, turns) in self.turns.iter().filter(|(id, _)| self.chats.contains_key(id)) {
            all.entry(self.flows.of(*id))
                .or_default()
                .extend((0..turns.len()).map(|k| (*id, k)));
        }
        let at = |k: &Key| self.turns[&k.0][k.1].at.as_str();
        let mut out: Vec<Vec<Key>> = all.into_values().filter(|b| !b.is_empty()).collect();
        for block in &mut out {
            block.sort_by(|a, b| at(a).cmp(at(b)));
        }
        let last = |b: &[Key]| {
            let end = b[b.len() - 1];
            let time = |k: &Key| self.opened.get(&k.0).map_or(at(k), String::as_str);
            (b.iter().map(time).max().unwrap_or_default().to_string(), end.0)
        };
        out.sort_by_cached_key(|b| last(b));
        out
    }

    /// The user opened a chat just now, or writes in it: its conversation
    /// goes to the bottom with the next layout.
    pub(crate) fn touch(&mut self, id: u32) {
        self.opened.insert(id, crate::clock::now_ms());
    }

    /// The conversation of `id` as one chat, for its folded line: the chat
    /// that takes the next line, doing what is most urgent in any.
    fn merged(&self, id: u32) -> Option<(u32, Chat)> {
        let latest = Some(self.flows.latest(id))
            .filter(|l| self.chats.contains_key(l))
            .unwrap_or(id);
        let mut out = self.chats.get(&latest)?.clone();
        for c in self
            .chats
            .iter()
            .filter(|(i, _)| self.flows.together(**i, id))
            .map(|(_, c)| c)
        {
            out.auto |= c.auto;
            // A question an older one ended with was left behind.
            if midturn(c.doing.says().0) && urgency(c.doing.says().0) > urgency(out.doing.says().0) {
                out.doing = c.doing;
            }
        }
        Some((latest, out))
    }

    /// Opens a chat's block, if it was folded.
    pub(crate) fn unfold(&mut self, id: u32) {
        if self.accordion && self.open.insert(self.flows.of(id)) {
            self.layout(self.width);
        }
    }

    /// Folds a chat's block: all of it closed.
    pub(crate) fn fold(&mut self, id: u32) {
        if self.open.remove(&self.flows.of(id)) {
            self.layout(self.width);
        }
    }

    /// The chat whose heading's `✕` is there.
    pub(crate) fn cross(&self, x: u16, y: u16) -> Option<u32> {
        let row = self
            .rows
            .get(self.top + usize::from(y))
            .filter(|_| usize::from(y) < self.height)?;
        let from = self.width.checked_sub(usize::from(CROSS_WIDTH))?;
        (self.accordion && row.kind == Kind::Divider && (from..self.width).contains(&usize::from(x)))
            .then_some(row.key.0)
    }

    /// The user wrote, or chose a chat: every other conversation folds.
    pub(crate) fn fold_all_but(&mut self, id: Option<u32>) {
        self.open = id.map(|id| self.flows.of(id)).into_iter().collect();
        self.layout(self.width);
    }

    /// The chat that takes the next line `by` blocks below this one (above,
    /// if negative). Without one, as for a new prompt, the count starts under
    /// the last block. The hidden ones are above all that is shown.
    pub(crate) fn neighbour(&self, id: Option<u32>, by: isize) -> Option<u32> {
        let mut blocks = self.all_blocks();
        blocks.sort_by_key(|b| !self.hidden(b[0].0));
        let at = id
            .and_then(|id| blocks.iter().position(|b| self.flows.together(b[0].0, id)))
            .unwrap_or(blocks.len());
        let id = blocks.get(at.checked_add_signed(by)?)?[0].0;
        self.merged(id).map(|m| m.0)
    }

    /// Rebuilds the rows. The turn at the top of the screen stays there
    /// when something above it folds or grows.
    pub fn layout(&mut self, width: usize) {
        let anchor = self.rows.get(self.top).map(|r| r.key);
        let into = anchor.map_or(0, |k| {
            self.rows[..self.top].iter().rev().take_while(|r| r.key == k).count()
        });
        let under = anchor.map_or(0, |k| self.rows[self.top..].iter().take_while(|r| r.key == k).count());
        let same_width = width == self.width;
        let blocks = self.blocks();
        let last = blocks.last().and_then(|b| b.last()).copied();
        let mut rows = Vec::new();
        // The block before was open: a folded line keeps its distance.
        let mut apart = false;
        // Each turn, whether its block starts with it, and the block's end.
        let mut shown: Vec<(Key, bool, Key)> = Vec::new();
        for block in &blocks {
            let (first, end) = (block[0], block[block.len() - 1]);
            if self.is_open(first.0) {
                shown.extend(block.iter().map(|k| (*k, *k == first, end)));
            } else {
                shown.push((first, true, end));
            }
        }
        for (key, first, end) in shown {
            let (id, k) = key;
            let turns = &self.turns[&id];
            let turn = &turns[k];
            let chat = &self.chats[&id];
            let open = self.is_open(id);
            if !open {
                let Some((id, chat)) = self.merged(id) else { continue };
                let turns = &self.turns[&id];
                let key = (id, turns.len() - 1);
                if apart {
                    rows.push(Row {
                        key,
                        kind: Kind::Body,
                        text: Text::Own(Line::from("")),
                    });
                }
                rows.push(Row {
                    key,
                    kind: Kind::Folded,
                    text: Text::Own(folded(id, &chat, &turns[0].prompt, width)),
                });
                apart = false;
                continue;
            }
            apart = true;
            let mut own = |kind, line| {
                rows.push(Row {
                    key,
                    kind,
                    text: Text::Own(line),
                })
            };
            own(Kind::Body, Line::from(""));
            if first {
                let auto = self.merged(id).is_some_and(|(_, c)| c.auto);
                own(
                    Kind::Divider,
                    divider(id, &Chat { auto, ..chat.clone() }, width, self.accordion),
                );
                own(Kind::Body, Line::from(""));
            }
            let live = !self.accordion && chat.doing == Doing::Running && k + 1 == turns.len() && Some(key) != last;
            if live && !self.unfolded.contains(&id) {
                for l in prompt_lines(&turn.prompt, width) {
                    own(Kind::Body, l);
                }
                let now = match turn.entries.last() {
                    Some(Entry::User(s) | Entry::Assistant(s)) => s.lines().next_back().unwrap_or_default(),
                    Some(Entry::Tool(s)) => s,
                    None => "thinking",
                };
                let text: String = format!("● running: {now}")
                    .chars()
                    .take(width.saturating_sub(18))
                    .collect();
                own(
                    Kind::Live,
                    Line::from(vec![
                        Span::raw(text).yellow(),
                        Span::raw("  click to unfold").dark_gray(),
                    ]),
                );
                continue;
            }
            let steps = match chat.doing {
                Doing::Running | Doing::Asks if k + 1 == turns.len() => Steps::Live,
                _ if self.steps.contains(&key) => Steps::Opened,
                _ => Steps::Hidden,
            };
            let made = (width, weight(turn), steps);
            let (lines, toggle) = match self.bodies.get(&key) {
                Some((with, lines, toggle)) if *with == made => (lines.clone(), *toggle),
                _ => {
                    let (lines, toggle) = body(turn, width, steps);
                    let lines = Rc::new(lines);
                    self.bodies.insert(key, (made, lines.clone(), toggle));
                    (lines, toggle)
                }
            };
            rows.extend((0..lines.len()).map(|i| Row {
                key,
                kind: if toggle == Some(i) { Kind::Steps } else { Kind::Body },
                text: Text::Body(lines.clone(), i),
            }));
            for asks in chat.asks.iter().filter(|_| k + 1 == turns.len()) {
                let own = |line| Row {
                    key,
                    kind: Kind::Asks,
                    text: Text::Own(line),
                };
                rows.push(own(Line::from("")));
                rows.extend(wrap(asks, width).into_iter().enumerate().map(|(i, l)| {
                    own(if i == 0 {
                        Line::from(l).red().bold()
                    } else {
                        Line::from(l)
                    })
                }));
            }
            // Something is written above the end: it says so where it is.
            if self.accordion && chat.doing == Doing::Running && k + 1 == turns.len() && key != end {
                rows.push(Row {
                    key,
                    kind: Kind::Body,
                    text: Text::Own(Line::from("● still running").yellow()),
                });
            }
            if live {
                rows.push(Row {
                    key,
                    kind: Kind::Live,
                    text: Text::Own(Line::from("● running  click to fold").yellow()),
                });
            }
        }
        self.rows = rows;
        self.width = width;
        if let Some(at) = anchor.and_then(|k| self.rows.iter().position(|r| r.key == k)) {
            let len = self.rows[at..].iter().take_while(|r| Some(r.key) == anchor).count();
            // Its steps went: the answer, at its end, is what stays in place.
            let into = if same_width && len < into + under {
                len.saturating_sub(under)
            } else {
                into
            };
            self.top = at + into.min(len - 1);
        } else if let Some(at) = anchor.and_then(|k| self.rows.iter().position(|r| self.flows.together(r.key.0, k.0))) {
            // Its conversation folded.
            self.top = at;
        }
        // The user wrote somewhere: that is where they look. Not when it is
        // folded: they went elsewhere since.
        if last != self.last {
            self.last = last;
            self.follow |= last.is_some_and(|k| self.is_open(k.0));
        }
    }

    fn end(&self) -> usize {
        self.rows.len().saturating_sub(self.height)
    }

    pub fn scroll(&mut self, by: isize) {
        self.top = self.top.saturating_add_signed(by).min(self.end());
        self.follow = self.top == self.end();
    }

    /// Scrolls to the last turn of a chat, which opens. In the accordion, to
    /// its end: that is where it goes on, or waits for an answer.
    pub fn go_to(&mut self, id: u32) {
        self.unfold(id);
        if self.last.is_some_and(|k| k.0 == id) {
            self.follow = true;
        } else if self.accordion {
            self.to_end = Some(id);
            self.follow = false;
        } else if let Some(k) = self.turns.get(&id).map(|t| (id, t.len() - 1))
            && let Some(at) = self.rows.iter().position(|r| r.key == k)
        {
            self.top = at;
            self.follow = false;
        }
    }

    /// Whether the folded line of a conversation is there.
    pub(crate) fn folded_at(&self, y: u16) -> bool {
        usize::from(y) < self.height
            && self
                .rows
                .get(self.top + usize::from(y))
                .is_some_and(|r| r.kind == Kind::Folded)
    }

    /// The chat to give the keyboard to, if the click was on its divider or
    /// its folded line. In the accordion every other chat folds. A folded line
    /// opens at the bottom, where the view follows it; a heading stays under
    /// the mouse if it can.
    pub fn click(&mut self, y: u16) -> Option<u32> {
        let at = self.top + usize::from(y);
        let row = self.rows.get(at).filter(|_| usize::from(y) < self.height)?;
        let (id, kind) = (row.key.0, row.kind);
        match kind {
            Kind::Divider | Kind::Asks | Kind::Folded => {
                if kind == Kind::Folded {
                    self.touch(id);
                    self.fold_all_but(Some(id));
                    self.follow = true;
                } else if self.accordion && self.open.len() > 1 {
                    let first = |a: &App| a.rows.iter().position(|r| a.flows.together(r.key.0, id)).unwrap_or(0);
                    let into = at - first(self);
                    self.fold_all_but(Some(id));
                    self.top = (first(self) + into).saturating_sub(usize::from(y)).min(self.end());
                    self.follow = self.top >= self.end();
                }
                // The heading is the conversation's: where its next line goes.
                if kind == Kind::Divider {
                    return self.merged(id).map(|m| m.0);
                }
                return Some(id);
            }
            Kind::Live => {
                if !self.unfolded.remove(&id) {
                    self.unfolded.insert(id);
                }
                self.layout(self.width);
            }
            Kind::Steps => {
                let (key, top) = (row.key, self.top);
                if !self.steps.remove(&key) {
                    self.steps.insert(key);
                }
                self.layout(self.width);
                // Only what is under the click moved.
                self.top = top.min(self.end());
                self.follow = self.top == self.end();
            }
            Kind::Body => {}
        }
        None
    }

    pub fn draw(&mut self, f: &mut Frame) {
        let [text, foot] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(f.area());
        self.draw_text(f, text);
        let below = self.below();
        let more = if below > 0 {
            format!(" ↓ {below} more lines ")
        } else {
            String::new()
        };
        let to = match self.target {
            Some(id) => format!("→ {id} · {}", self.chats.get(&id).map_or("", |c| c.title.as_str())),
            None => "→ new prompt".to_string(),
        };
        let room = usize::from(foot.width).saturating_sub(more.chars().count());
        let to: String = to.chars().take(room).collect();
        let [left, right] =
            Layout::horizontal([Constraint::Min(0), Constraint::Length(more.chars().count() as u16)]).areas(foot);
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
        if let Some(id) = self.to_end.take()
            && let Some(at) = self.rows.iter().rposition(|r| r.key.0 == id)
        {
            // A turn that fits is shown from its start.
            let key = self.rows[at].key;
            let start = self.rows.iter().position(|r| r.key == key).unwrap_or(at);
            self.top = start.max((at + 1).saturating_sub(self.height));
        }
        self.top = if self.follow {
            self.end()
        } else {
            self.top.min(self.end())
        };
        let shown: Vec<Line> = self
            .rows
            .iter()
            .skip(self.top)
            .take(self.height)
            .map(Row::line)
            .collect();
        f.render_widget(Paragraph::new(shown), text);
    }

    /// The same, with a scroll bar in the last column whenever there is
    /// more than fits. The column is kept free either way, so the text does
    /// not wrap anew when the bar comes.
    pub(crate) fn draw_with_bar(&mut self, f: &mut Frame, area: Rect) {
        let [text, bar] = Layout::horizontal([Constraint::Min(0), Constraint::Length(1)]).areas(area);
        self.draw_text(f, text);
        self.bar = bar;
        if self.end() > 0 {
            // ratatui counts the places the top can have, not the rows.
            let mut state = ScrollbarState::new(self.end() + 1)
                .position(self.top)
                .viewport_content_length(self.height);
            let look = Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(None)
                .end_symbol(None)
                .track_symbol(Some("│"))
                .track_style(Style::default().dark_gray())
                .thumb_symbol("█")
                .thumb_style(Style::default().cyan());
            f.render_stateful_widget(look, bar, &mut state);
        }
    }

    /// A press on the scroll bar; false when it was elsewhere. On the thumb
    /// it only takes hold; beside it, the thumb comes there first.
    pub(crate) fn press(&mut self, x: u16, y: u16) -> bool {
        if self.end() == 0 || !self.bar.contains((x, y).into()) {
            return false;
        }
        let (row, height, rows) = (usize::from(y - self.bar.y), self.height, self.rows.len());
        // The thumb's first and last row, rounded as ratatui does.
        let place = |line: usize| (line * height + rows / 2) / rows;
        let first = place(self.top).min(height - 1);
        if !(first..place(self.top + height).max(first + 1)).contains(&row) {
            self.jump((row * rows / height).saturating_sub(height / 2), row);
        }
        self.grab = Some((y, self.top));
        true
    }

    /// The mouse moved with the bar held; false when it is not.
    pub(crate) fn drag(&mut self, y: u16) -> bool {
        let Some((from, top)) = self.grab else { return false };
        let by = (y as isize - from as isize) * self.rows.len() as isize / self.height.max(1) as isize;
        self.jump(top.saturating_add_signed(by), usize::from(y.saturating_sub(self.bar.y)));
        true
    }

    pub(crate) fn release(&mut self) {
        self.grab = None;
    }

    /// Puts `top` there; the ends of the bar are the ends of the scroll.
    fn jump(&mut self, top: usize, row: usize) {
        let top = match row {
            0 => 0,
            r if r + 1 >= self.height => self.end(),
            _ => top,
        };
        self.top = top.min(self.end());
        self.follow = self.top == self.end();
    }
}

/// A transcript's size and time when it was read, and its turns.
type Seen = (u64, Option<SystemTime>, Rc<Vec<Turn>>);

/// The transcripts as last read: a file is read again only when its size or
/// time changed.
#[derive(Default)]
pub(crate) struct Reader {
    /// Slash commands and what they printed are part of the story.
    pub(crate) commands: bool,
    paths: HashMap<u32, PathBuf>,
    seen: HashMap<u32, Seen>,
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
        let entries = if self.commands && claude {
            thread::claude_entries(&text, true)
        } else {
            thread::timed(n, &text)
        };
        let turns = Rc::new(turns(n, entries));
        self.seen.insert(n.id, (stamp.0, stamp.1, turns.clone()));
        turns
    }

    /// Reads the store and tmux into the app; lays it out if it changed.
    fn load(&mut self, ctx: &Ctx, app: &mut App) -> Result<()> {
        let panes = ctx.tmux.panes()?;
        let main = ctx.tmux.workspace()?.map(|w| w.main);
        app.target = panes
            .iter()
            .find(|p| Some(&p.id) == main.as_ref())
            .and_then(|p| p.nitty);
        let all = ctx.store.all()?;
        // Read only: the sidebar puts new chats in their topic.
        let topics = Topics::load(&ctx.store).unwrap_or_default();
        let flows = Flows::new(all.iter().filter(|n| n.meta.state != State::Proposed));
        let (mut chats, mut turns) = (BTreeMap::new(), BTreeMap::new());
        for n in all.iter().filter(|n| n.meta.state != State::Proposed) {
            let live = panes
                .iter()
                .any(|p| p.nitty == Some(n.id) && p.state == "running" && !p.dead);
            chats.insert(
                n.id,
                Chat::of(
                    n,
                    &all,
                    &topics,
                    if live && !n.file(WAITING).exists() {
                        Doing::Running
                    } else {
                        Doing::Ended
                    },
                ),
            );
            turns.insert(n.id, self.turns(&ctx.store, n));
        }
        let same = chats == app.chats
            && flows == app.flows
            && turns.len() == app.turns.len()
            && turns
                .iter()
                .all(|(id, t)| app.turns.get(id).is_some_and(|o| Rc::ptr_eq(o, t)));
        if !same {
            app.chats = chats;
            app.flows = flows;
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
    let _ = execute!(
        std::io::stdout(),
        event::EnableMouseCapture,
        event::EnableBracketedPaste
    );
    let result = event_loop(ctx, &mut terminal);
    let _ = execute!(
        std::io::stdout(),
        event::DisableMouseCapture,
        event::DisableBracketedPaste
    );
    ratatui::restore();
    result
}

fn event_loop(ctx: &Ctx, terminal: &mut ratatui::DefaultTerminal) -> Result<()> {
    let selected = || {
        std::fs::read_to_string(selected_path(&ctx.store))
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
    };
    let mut app = App {
        follow: true,
        ..App::default()
    };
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

    /// `at` is before any real time, so that opening a chat now is later.
    fn turn(at: &str, prompt: &str, reply: &str) -> Turn {
        Turn {
            at: format!("1{at}"),
            prompt: prompt.into(),
            entries: vec![Entry::Assistant(reply.into())],
        }
    }

    fn chat(title: &str, running: bool) -> Chat {
        Chat {
            title: title.into(),
            parent: None,
            topic: Some("n8s".into()),
            doing: if running { Doing::Running } else { Doing::Waiting },
            asks: Vec::new(),
            auto: false,
        }
    }

    fn app(turns: Vec<(u32, Vec<Turn>)>, running: &[u32]) -> App {
        let chats = turns
            .iter()
            .map(|(id, _)| (*id, chat(&format!("chat {id}"), running.contains(id))))
            .collect();
        App {
            turns: turns.into_iter().map(|(id, t)| (id, Rc::new(t))).collect(),
            chats,
            follow: true,
            ..App::default()
        }
    }

    fn text(app: &App) -> Vec<String> {
        app.rows
            .iter()
            .map(|r| r.line().to_string())
            .filter(|l| !l.is_empty())
            .collect()
    }

    #[test]
    fn each_chat_is_one_block_placed_by_its_last_line() {
        let mut a = app(
            vec![
                (1, vec![turn("T1", "a", "A"), turn("T2", "b", "B")]),
                (2, vec![turn("T3", "c", "C")]),
            ],
            &[],
        );
        a.layout(44);
        let t = text(&a);
        assert!(t[0].starts_with("── 1 · new chat · # n8s · chat 1 ──"), "{t:?}");
        assert_eq!(t[1..5], ["› a", "A", "› b", "B"]);
        assert!(t[5].starts_with("── 2 · new chat"), "{t:?}");
        assert_eq!(t[6..], ["› c", "C"]);
        assert!(
            a.rows
                .iter()
                .filter(|r| r.kind == Kind::Divider)
                .all(|r| r.line().width() == 44)
        );
        // Writing in chat 1 moves it, whole, to the bottom.
        a.turns.insert(
            1,
            Rc::new(vec![turn("T1", "a", "A"), turn("T2", "b", "B"), turn("T4", "d", "D")]),
        );
        a.layout(44);
        let t = text(&a);
        assert!(t[0].starts_with("── 2 ·") && t[3].starts_with("── 1 ·"), "{t:?}");
        assert_eq!(t[4..], ["› a", "A", "› b", "B", "› d", "D"]);
        assert_eq!(
            (
                a.neighbour(Some(1), -1),
                a.neighbour(Some(1), 1),
                a.neighbour(Some(2), -1)
            ),
            (Some(2), None, None)
        );
        assert_eq!(
            (a.neighbour(None, -1), a.neighbour(None, 1)),
            (Some(1), None),
            "from a new prompt"
        );
    }

    #[test]
    fn hidden_conversations_are_reached_from_above_the_latest_first() {
        let block = |id: u32| (id, vec![turn(&format!("T{id}"), &format!("p{id}"), "r")]);
        let mut a = accordion((1..=4).map(block).collect(), &[]);
        a.visible = Some(BTreeSet::new());
        a.layout(40);
        assert!(a.rows.is_empty() && a.all_hidden() && a.last_chat().is_none());
        assert_eq!((a.neighbour(None, -1), a.neighbour(None, 1)), (Some(4), None));
        // An older one was chosen: the hidden ones are above it.
        a.bring(2);
        a.layout(40);
        assert!(
            text(&a).len() == 1 && text(&a)[0].contains("2 · p2") && !a.all_hidden(),
            "{:?}",
            text(&a)
        );
        assert_eq!(
            (a.neighbour(None, -1), a.neighbour(Some(2), -1), a.neighbour(Some(2), 1)),
            (Some(2), Some(4), None)
        );
        a.bring(4);
        assert_eq!((a.neighbour(Some(4), -1), a.neighbour(Some(2), -1)), (Some(2), Some(3)));
    }

    #[test]
    fn a_conversation_is_hidden_or_shown_whole() {
        let mut a = one_flow(true, &[1], &[]);
        a.visible = Some([2].into());
        a.layout(44);
        let t = text(&a);
        assert!(
            t[0].starts_with("── 1 ·")
                && t[1..]
                    == [
                        "› one",
                        "ONE",
                        "› two",
                        "TWO",
                        "› one again",
                        "AGAIN",
                        "› three",
                        "THREE"
                    ],
            "{t:?}"
        );
        assert!(a.hidden(9) && !a.hidden(3));
    }

    fn accordion(turns: Vec<(u32, Vec<Turn>)>, open: &[u32]) -> App {
        App {
            accordion: true,
            open: open.iter().copied().collect(),
            ..app(turns, &[1])
        }
    }

    #[test]
    fn a_folded_chat_is_one_line_that_a_click_opens_at_the_bottom() {
        let long = "many words\nof a prompt that goes on and on";
        let mut a = accordion(
            vec![
                (1, vec![turn("T1", long, "A"), turn("T2", "b", "B")]),
                (2, vec![turn("T3", "c", "C")]),
                (3, vec![turn("T4", "d", "D")]),
            ],
            &[3],
        );
        a.chats.get_mut(&2).unwrap().doing = Doing::Asks;
        a.layout(40);
        a.height = 20;
        let t = text(&a);
        assert_eq!(t[0], "● 1 · many words of a prompt t…  running");
        assert_eq!(t[1], "! 2 · c            waits for your answer");
        assert!(t[2].starts_with("── 3 ·"), "{t:?}");
        assert_eq!(a.rows[2].line().to_string(), "", "an open chat keeps its distance");
        // Opened, it is under 3, which folds.
        assert_eq!((a.folded_at(1), a.folded_at(4), a.click(1)), (true, false, Some(2)));
        assert!(text(&a)[1].starts_with("◆ 3 · d"), "{:?}", text(&a));
        assert_eq!((a.rows[3].kind, a.rows[3].key.0, a.follow), (Kind::Divider, 2, true));
        assert!(text(&a).contains(&"C".to_string()) && !text(&a).contains(&"D".to_string()));
        // The heading ends with its ✕, in columns 37 to 39.
        assert!(
            a.rows[3].line().to_string().ends_with("─ ✕ ") && a.rows[3].line().width() == 40,
            "{}",
            a.rows[3].line()
        );
        assert_eq!(
            [(36, 3), (37, 3), (39, 3), (40, 3), (38, 0), (38, 4)].map(|(x, y)| a.cross(x, y)),
            [None, Some(2), Some(2), None, None, None]
        );
        a.fold(2);
        assert_eq!(
            (a.rows[2].kind, a.rows[2].key.0, a.cross(38, 2)),
            (Kind::Folded, 2, None)
        );
        a.unfold(2);
        // The user writes in 2: the others fold.
        a.fold_all_but(Some(2));
        let t = text(&a);
        assert!(t.contains(&"C".to_string()) && !t.contains(&"D".to_string()), "{t:?}");
        assert!(t[1].starts_with("◆ 3 · d"), "{t:?}");
        a.go_to(1);
        assert!(
            text(&a).contains(&"of a prompt that goes on and on".to_string())
                || text(&a).iter().any(|l| l.contains("goes on")),
            "open, the whole prompt"
        );
    }

    #[test]
    fn a_clicked_heading_stays_under_the_mouse_when_one_above_folds() {
        let long = "x\n".repeat(50);
        let mut a = accordion(
            vec![
                (1, vec![turn("T1", "a", &long)]),
                (2, vec![turn("T2", "b", &long)]),
                (3, vec![turn("T3", "c", &long)]),
            ],
            &[1, 2],
        );
        a.layout(40);
        a.height = 10;
        let at = |a: &App, id, kind| a.rows.iter().position(|r| r.key.0 == id && r.kind == kind).unwrap();
        a.top = at(&a, 2, Kind::Divider) - 1;
        assert_eq!(a.click(1), Some(2));
        assert_eq!((a.open.clone(), at(&a, 2, Kind::Divider) - a.top), ([2].into(), 1));
        assert!(
            a.opened.is_empty() && text(&a).last().unwrap().starts_with("◆ 3"),
            "it was open: it does not move"
        );
    }

    #[test]
    fn conversations_stand_by_when_they_were_last_opened() {
        let mut a = accordion(
            (1..=4)
                .map(|id| (id, vec![turn(&format!("T{id}"), "p", "r")]))
                .collect(),
            &[],
        );
        let order = |a: &App| a.blocks().iter().map(|b| b[0].0).collect::<Vec<_>>();
        assert_eq!(order(&a), [1, 2, 3, 4], "no saved time: by the last line");
        // As read from the store: opened, or written in before it was opened.
        a.opened = [(1, "1T5".to_string()), (3, "1T3".into())].into();
        a.layout(40);
        assert_eq!((order(&a), a.last_chat()), (vec![2, 3, 4, 1], Some(1)));
        // What runs or replies does not move, nor does a line that waited its
        // turn in the background.
        a.chats.get_mut(&3).unwrap().doing = Doing::Asks;
        a.turns
            .insert(3, Rc::new(vec![turn("T3", "p", "r"), turn("T9", "waited", "r")]));
        a.follow = false;
        a.layout(40);
        assert_eq!((order(&a), a.follow), (vec![2, 3, 4, 1], false));
        a.touch(2);
        a.layout(40);
        assert_eq!(order(&a), [3, 4, 1, 2]);
        assert!(!a.follow, "it is folded: nobody looks there");
        // Any chat of a conversation moves all of it.
        let mut a = one_flow(true, &[], &[]);
        assert_eq!(order(&a), [9, 1]);
        a.touch(9);
        assert_eq!(order(&a), [1, 9]);
        a.opened.insert(2, "9".into());
        assert_eq!(order(&a), [9, 1]);
    }

    #[test]
    fn going_to_a_chat_shows_its_end_with_all_it_asks() {
        let mut a = accordion(
            vec![
                (1, vec![turn("T1", "a", &"x\n".repeat(50))]),
                (2, vec![turn("T2", "b", &"y\n".repeat(50))]),
            ],
            &[2],
        );
        let chat = a.chats.get_mut(&1).unwrap();
        (chat.doing, chat.auto) = (Doing::Asks, true);
        chat.asks = vec!["! waits for your answer: Tea?\n  1  Tea".into()];
        a.follow = true;
        let mut term = Terminal::new(TestBackend::new(60, 10)).unwrap();
        let mut draw = |a: &mut App| {
            term.draw(|f| a.draw_with_bar(f, f.area())).unwrap();
            let b = term.backend().buffer();
            (0..10)
                .map(|y| {
                    (0..59)
                        .map(|x| b[(x, y)].symbol())
                        .collect::<String>()
                        .trim_end()
                        .to_string()
                })
                .collect::<Vec<_>>()
        };
        draw(&mut a);
        assert!(
            text(&a)[0].starts_with("! 1 · a") && text(&a)[0].ends_with("waits for your answer · auto-yes"),
            "{:?}",
            text(&a)[0]
        );
        a.go_to(1);
        let s = draw(&mut a);
        assert_eq!(s[7..], ["", "! waits for your answer: Tea?", "  1  Tea"], "{s:?}");
        assert_eq!(
            (a.click(9), a.click(3)),
            (Some(1), None),
            "a click on it aims the input"
        );
        assert!(text(&a)[0].contains(" · auto-yes · chat 1 ─"));
        // It stays where the user scrolls to.
        a.scroll(-3);
        let top = a.top;
        draw(&mut a);
        assert_eq!(a.top, top);
    }

    /// Chats 1, 2, 3 of one conversation, with 9 beside it. 1 was written in
    /// before and after 2, as when it kept a part of a split line.
    fn one_flow(accordion: bool, open: &[u32], running: &[u32]) -> App {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        for from in [None, Some(1), Some(2)] {
            store.create_from(None, "t", "t", from).unwrap();
        }
        let turns = vec![
            (1, vec![turn("T1", "one", "ONE"), turn("T3", "one again", "AGAIN")]),
            (2, vec![turn("T2", "two", "TWO")]),
            (3, vec![turn("T4", "three", "THREE")]),
            (9, vec![turn("T2b", "other", "OTHER")]),
        ];
        let flows = Flows::new(&store.all().unwrap());
        App {
            accordion,
            open: open.iter().copied().collect(),
            flows,
            ..app(turns, running)
        }
    }

    #[test]
    fn a_conversation_is_one_flow_without_a_divider_inside() {
        let mut a = one_flow(true, &[1, 9], &[]);
        a.layout(44);
        a.height = 40;
        let t = text(&a);
        assert!(
            t[0].starts_with("── 9 · new chat") && t[3].starts_with("── 1 · new chat"),
            "{t:?}"
        );
        assert_eq!(
            t[4..],
            [
                "› one",
                "ONE",
                "› two",
                "TWO",
                "› one again",
                "AGAIN",
                "› three",
                "THREE"
            ]
        );
        // Any of its chats stands for it.
        assert_eq!(
            (a.neighbour(Some(2), -1), a.neighbour(Some(9), 1), a.neighbour(None, -1)),
            (Some(9), Some(3), Some(3))
        );
        let heading = a.rows.iter().rposition(|r| r.kind == Kind::Divider).unwrap() as u16;
        assert_eq!((a.cross(42, heading), a.click(heading)), (Some(1), Some(3)));
        assert_eq!(a.open, [1].into(), "the other conversation folds");
        a.fold(2);
        assert_eq!(
            text(&a).last().unwrap().trim_end(),
            "◆ 3 · three                  waiting for you"
        );
        a.fold_all_but(Some(1));
        assert_eq!(a.open, [1].into());
        a.go_to(2);
        assert!(!a.follow && a.to_end == Some(2), "to its part of the flow");
        // The read-only pane has the same flow.
        let mut a = one_flow(false, &[], &[]);
        a.layout(44);
        assert_eq!(a.rows.iter().filter(|r| r.kind == Kind::Divider).count(), 2);
    }

    #[test]
    fn a_clicked_conversation_of_several_chats_opens_at_the_bottom() {
        let mut a = one_flow(true, &[9], &[]);
        a.turns.insert(9, Rc::new(vec![turn("T0", "other", &"x\n".repeat(50))]));
        a.layout(44);
        a.height = 6;
        // The folded line has the latest chat's id, the heading the first one's.
        let at = a.rows.iter().position(|r| r.kind == Kind::Folded).unwrap();
        assert_eq!(a.rows[at].key.0, 3);
        a.top = at - 1;
        assert_eq!((a.click(1), a.open.clone(), a.follow), (Some(3), [1].into(), true));
        assert_eq!(
            (a.rows[0].kind, a.rows[0].key.0, a.last_chat()),
            (Kind::Folded, 9, Some(3))
        );
    }

    #[test]
    fn an_older_chat_goes_on_in_its_own_place() {
        let mut a = one_flow(true, &[1], &[2]);
        a.layout(44);
        let t = text(&a);
        let at = |t: &[String], s: &str| t.iter().position(|l| l == s).unwrap_or_else(|| panic!("{s}: {t:?}"));
        assert_eq!(at(&t, "● still running"), at(&t, "TWO") + 1);
        a.chats.get_mut(&2).unwrap().asks = vec!["! waits".into()];
        a.chats.get_mut(&2).unwrap().doing = Doing::Asks;
        a.layout(44);
        assert_eq!(at(&text(&a), "! waits"), at(&text(&a), "TWO") + 1);
        a.fold_all_but(None);
        assert!(text(&a).last().unwrap().starts_with("! 3 · three"), "{:?}", text(&a));
    }

    #[test]
    fn a_prompt_is_cut_by_columns() {
        assert_eq!(
            (cut("a  b\nc", 5), cut("abcdef", 5), cut("abc", 0)),
            ("a b c".into(), "abcd…".into(), String::new())
        );
        assert_eq!(cut("日本語", 5), "日本…");
        assert_eq!(cut("日本語", 4), "日…");
        let f = folded(7, &chat("t", true), &"日本語".repeat(20), 30);
        assert!(f.width() <= 30, "{f}");
    }

    #[test]
    fn the_scroll_bar_is_there_when_needed_and_moves_the_text() {
        let mut a = accordion(vec![(1, vec![turn("T1", "a", "x")])], &[1]);
        a.follow = true;
        let mut term = Terminal::new(TestBackend::new(20, 10)).unwrap();
        let mut draw = |a: &mut App| {
            term.draw(|f| a.draw_with_bar(f, f.area())).unwrap();
            let b = term.backend().buffer();
            (0..10).map(|y| b[(19, y)].symbol().to_string()).collect::<String>()
        };
        assert_eq!(draw(&mut a), " ".repeat(10));
        assert!(!a.press(19, 3), "no bar, no hold");
        a.turns.insert(1, Rc::new(vec![turn("T1", "a", &"x\n".repeat(195))]));
        a.relayout();
        let rows = a.rows.len();
        assert!(rows > 190);
        assert_eq!(draw(&mut a), "│││││││││█", "follows the end");
        assert!(a.rows.iter().all(|r| r.line().width() <= 19));
        // Elsewhere is not the bar.
        assert!(!a.press(18, 3) && !a.drag(5));
        // A press beside the thumb brings it there; the ends are the ends.
        assert!(a.press(19, 5));
        assert_eq!(draw(&mut a), "│││││█││││");
        assert!(!a.follow);
        assert!(a.drag(0));
        assert_eq!((a.top, draw(&mut a)), (0, "█│││││││││".into()));
        assert!(a.drag(9));
        assert_eq!((a.top, a.follow), (rows - 10, true));
        a.release();
        assert!(!a.drag(2));
        // A press on the thumb does not move the text.
        a.scroll(-50);
        let (top, at) = (a.top, draw(&mut a).chars().position(|c| c == '█').unwrap() as u16);
        assert!(a.press(19, at));
        assert_eq!(a.top, top);
        assert!(a.drag(at - 1) && a.top < top);
    }

    #[test]
    fn a_running_chat_above_the_last_folds_to_a_live_line() {
        let mut a = app(
            vec![
                (1, vec![turn("T1", "a", "long\nstory")]),
                (2, vec![turn("T2", "b", "B")]),
            ],
            &[1, 2],
        );
        a.layout(40);
        assert!(
            text(&a).contains(&"● running: story  click to unfold".to_string()),
            "{:?}",
            text(&a)
        );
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
        let mut a = app(
            vec![
                (1, vec![turn("T1", "a", &long(20))]),
                (2, vec![turn("T2", "b", &long(20))]),
            ],
            &[],
        );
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
        a.turns.insert(
            1,
            Rc::new(vec![Turn {
                entries: vec![Entry::Assistant(long(20)), Entry::Assistant(long(9))],
                ..turn("T1", "a", "")
            }]),
        );
        a.layout(40);
        assert_eq!((a.rows[a.top].key, a.rows.len() - a.top, a.follow), (key, line, false));
        // The user writes: to the end.
        a.turns
            .insert(1, Rc::new(vec![turn("T1", "a", "A"), turn("T3", "c", "C")]));
        a.layout(40);
        assert!(a.follow);
    }

    #[test]
    fn a_prompt_is_what_the_user_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let n = store
            .create(None, "t", "New subject, from nitty 1 \"x\".\nParent: /p\n\nthe line")
            .unwrap();
        let user = |t: &str| ("T".to_string(), Entry::User(t.to_string()));
        let first = format!("{}\n\nand more", store.first_message(&n));
        let t = turns(
            &n,
            vec![
                user(&first),
                user(&format!("{CLOSING_PREFIX} x")),
                user("go on\n\n[n8s notice] `AGENTS.md` changed"),
            ],
        );
        assert_eq!(
            t.iter().map(|t| t.prompt.as_str()).collect::<Vec<_>>(),
            ["the line\n\nand more", "go on"]
        );
        assert_eq!(t[0].entries, [Entry::Tool("n8s asked for the return".into())]);
        assert_eq!(turns(&n, Vec::new())[0].prompt, "the line");
        let on = store
            .create_from(
                None,
                "u",
                "New subject, from nitty 1 \"t\".\nParent: /p\n\nthe line",
                Some(1),
            )
            .unwrap();
        let first = store.first_message(&on);
        assert!(first.contains("  > the line\n"), "{first}");
        assert_eq!(
            clean(&on, &format!("{first}\n\nand more")),
            "the line\n\nand more",
            "what was written before is not shown"
        );
        let same = store.create(None, "short", "short").unwrap();
        assert_eq!(clean(&same, &store.first_message(&same)), "short");
    }

    #[test]
    fn many_tool_calls_fold_to_a_count() {
        let tools = |n: usize| Turn {
            at: String::new(),
            prompt: "p".into(),
            entries: (1..=n).map(|i| Entry::Tool(format!("t{i}"))).collect(),
        };
        assert_eq!(body(&tools(3), 40, Steps::Live).0.len(), 5);
        let many: Vec<String> = body(&tools(9), 40, Steps::Live).0.iter().map(Line::to_string).collect();
        assert_eq!(many, ["› p", "", "⚙ 9 tool calls, the last one:", "⚙ t9"]);
    }

    /// A turn that says and does some things before its answer.
    fn worked(at: &str, prompt: &str) -> Turn {
        let entries = vec![
            Entry::Assistant("I look first.".into()),
            Entry::Tool("Bash: ls".into()),
            Entry::Tool("Read: a".into()),
            Entry::Assistant("The\nanswer.".into()),
        ];
        Turn {
            at: at.into(),
            prompt: prompt.into(),
            entries,
        }
    }

    #[test]
    fn the_steps_hide_once_the_answer_is_there() {
        let mut a = accordion(vec![(1, vec![worked("T1", "a"), worked("T2", "b")])], &[1]);
        a.height = 30;
        a.layout(40);
        let whole = ["I look first.", "⚙ Bash: ls", "⚙ Read: a", "The", "answer."];
        assert_eq!(text(&a)[1..5], ["› a", "▸ 3 steps", "The", "answer."]);
        assert_eq!(text(&a)[5..], [&["› b"], &whole[..]].concat(), "still running");
        a.chats.get_mut(&1).unwrap().doing = Doing::Asks;
        a.layout(40);
        assert!(text(&a).contains(&"⚙ Read: a".to_string()));
        a.chats.get_mut(&1).unwrap().doing = Doing::Finished;
        a.layout(40);
        assert_eq!(text(&a)[5..], ["› b", "▸ 3 steps", "The", "answer."]);
        // A click shows them, another hides them again.
        let at = a.rows.iter().position(|r| r.kind == Kind::Steps).unwrap() as u16;
        assert_eq!(a.click(at), None);
        assert_eq!(text(&a)[1..8], [&["› a", "▾ 3 steps"], &whole[..]].concat());
        a.click(at);
        assert_eq!(text(&a)[1..5], ["› a", "▸ 3 steps", "The", "answer."]);
    }

    #[test]
    fn only_steps_to_an_answer_hide() {
        let (say, tool) = (|s: &str| Entry::Assistant(s.into()), |s: &str| Entry::Tool(s.into()));
        assert_eq!(steps(&[say("a"), tool("t"), tool("interrupted")]), [false; 3]);
        assert_eq!(
            steps(&[say("1. one\n2. two"), tool("t"), say("Recorded.")]),
            [false, true, false]
        );
        assert_eq!(
            steps(&[
                tool("t"),
                say("Yes."),
                tool("n8s asked for the return"),
                tool("t"),
                say("ret")
            ]),
            [true, false, true, true, false]
        );
        assert_eq!(steps(&[]), [false; 0]);
    }

    #[test]
    fn the_answer_being_read_stays_in_place_when_the_steps_hide() {
        let mut t = worked("T1", "a");
        t.entries[3] = Entry::Assistant((0..30).map(|i| format!("l{i}\n")).collect());
        let mut a = accordion(vec![(1, vec![t])], &[1]);
        a.height = 5;
        a.layout(40);
        a.top = a.rows.iter().position(|r| r.line().to_string() == "l9").unwrap();
        a.chats.get_mut(&1).unwrap().doing = Doing::Finished;
        a.layout(40);
        assert_eq!(a.rows[a.top].line().to_string(), "l9");
    }
}
