//! The rows of the scroll: what each turn, divider and folded line looks like.

use super::{App, CLOSE, Chat, Key};
use crate::domain::activity::Doing;
use crate::domain::entry::Entry;
use crate::domain::nitty::NittyId;
use crate::domain::text::{truncate, wrap};
use crate::domain::turn::{ASKED, Turn};
use crate::ui::markdown;
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use std::collections::HashMap;
use std::rc::Rc;

/// More tool calls in a row than this fold to a count and the last one.
const TOOLS: usize = 3;

/// A task of more rows than this hides once the chat works on it.
const TASK: usize = 2;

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
    /// Stands for the task that n8s wrote.
    Task,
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
    /// The conversation whose block it is in: a chat with siblings under it
    /// is in several.
    pub conv: NittyId,
    pub kind: Kind,
    text: Text,
}
impl Row {
    pub(super) fn line(&self) -> Line<'static> {
        match &self.text {
            Text::Own(l) => l.clone(),
            Text::Body(b, i) => b[*i].clone(),
        }
    }
}

/// A box needs this many columns.
const BOX: usize = 12;

/// The user's own words, in a box like the one they are typed in, but darker.
fn boxed(prompt: &str, width: usize) -> Vec<Line<'static>> {
    if width < BOX {
        return prompt_lines(prompt, width);
    }
    let room = width - 6;
    let edge = |l: &str, r: &str| Line::from(format!("{l}{}{r}", "─".repeat(width - 2))).dark_gray();
    let mut out = vec![edge("╭", "╮")];
    out.extend(wrap(prompt, room).into_iter().enumerate().map(|(i, l)| {
        let text = Span::raw(l).gray();
        let pad = " ".repeat(room.saturating_sub(text.width()));
        Line::from(vec![
            Span::raw(if i == 0 { "│ › " } else { "│   " }).dark_gray(),
            text,
            Span::raw(format!("{pad} │")).dark_gray(),
        ])
    }));
    out.push(edge("╰", "╯"));
    out
}

fn prompt_lines(prompt: &str, width: usize) -> Vec<Line<'static>> {
    wrap(prompt, width.saturating_sub(2))
        .into_iter()
        .map(|l| Line::from(vec![Span::raw("› ").dark_gray(), Span::raw(l).gray()]))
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
pub(super) fn steps(entries: &[Entry]) -> Vec<bool> {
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
pub(super) enum Steps {
    /// It still runs: as they come.
    Live,
    Hidden,
    /// Hidden, and opened by a click.
    Opened,
}

/// How a turn shows its prompt.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Prompt {
    /// The user's own: always whole, in a box.
    Own,
    /// A task that n8s wrote: hidden once something follows it.
    Task,
    /// The same, opened by a click.
    Opened,
}

/// The lines of a turn's prompt, and whether the first one stands for the task.
fn prompt(t: &Turn, width: usize, show: Prompt) -> (Vec<Line<'static>>, bool) {
    if show == Prompt::Own {
        return (boxed(&t.prompt, width), false);
    }
    let mut lines = prompt_lines(&t.prompt, width);
    if t.entries.is_empty() || lines.len() <= TASK {
        return (lines, false);
    }
    let count = lines.len();
    if show == Prompt::Opened {
        lines.insert(0, Line::from(format!("▾ {count} task lines")).dark_gray());
    } else {
        lines = vec![Line::from(format!("▸ {count} task lines · click to expand")).dark_gray()];
    }
    (lines, true)
}

/// A turn's lines, and which of them a click opens or hides.
pub(super) fn body(t: &Turn, width: usize, show: Steps, task: Prompt) -> (Vec<Line<'static>>, Vec<(usize, Kind)>) {
    let (mut out, folds) = prompt(t, width, task);
    let mut toggles = Vec::new();
    if folds {
        toggles.push((0, Kind::Task));
    }
    let hide = if show == Steps::Live {
        vec![false; t.entries.len()]
    } else {
        steps(&t.entries)
    };
    let count = hide.iter().filter(|h| **h).count();
    if count > 0 {
        let mark = if show == Steps::Opened { "▾" } else { "▸" };
        out.push(Line::from(format!("{mark} {count} step{}", if count == 1 { "" } else { "s" })).dark_gray());
        toggles.push((out.len() - 1, Kind::Steps));
    }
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
            [Entry::User(s)] => out.extend(wrap(s, width).into_iter().map(Line::from)),
            [Entry::Assistant(s)] => out.extend(markdown::lines(s, width)),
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
    (out, toggles)
}

/// `── 50 · new chat · # topic · title ─────`, and `✕` at the end if `closable`.
fn divider(id: NittyId, chat: &Chat, width: usize, closable: bool) -> Line<'static> {
    let end = if closable { CLOSE } else { "" };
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

/// `● 49 · the prompt, cut…  running`: the state stands on the right.
pub(super) fn folded(id: NittyId, chat: &Chat, prompt: &str, width: usize) -> Line<'static> {
    let (mark, state) = chat.doing.says();
    let state = if chat.auto {
        format!("{state} · auto-yes")
    } else {
        state.to_string()
    };
    let head = format!("{mark} {id} · ");
    let used =
        Span::raw(head.as_str()).width() + Span::raw(state.as_str()).width() + if state.is_empty() { 0 } else { 2 };
    let prompt = truncate(prompt, width.saturating_sub(used));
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

/// The wrapped bodies: for each turn, the width, the weight, the steps and the
/// prompt they were made with, and the lines that take a click. A transcript
/// only grows.
pub(super) type Bodies = HashMap<
    Key,
    (
        (usize, usize, Steps, Prompt),
        Rc<Vec<Line<'static>>>,
        Vec<(usize, Kind)>,
    ),
>;
impl App {
    /// Rebuilds the rows. The turn at the top of the screen stays there
    /// when something above it folds or grows.
    pub fn layout(&mut self, width: usize) {
        let place = |r: &Row| (r.conv, r.key);
        let anchor = self.rows.get(self.top).map(place);
        let into = anchor.map_or(0, |k| {
            self.rows[..self.top].iter().rev().take_while(|r| place(r) == k).count()
        });
        let under = anchor.map_or(0, |k| {
            self.rows[self.top..].iter().take_while(|r| place(r) == k).count()
        });
        // The conversation may have gone on under another chat since.
        let anchor = anchor.map(|(conv, key)| (self.flows.of(conv), key));
        let same_width = width == self.width;
        let blocks = self.blocks();
        let last = blocks.last().and_then(|b| b.1.last()).copied();
        let mut rows = Vec::new();
        // The block before was open: a folded line keeps its distance.
        let mut apart = false;
        // Each turn with its block's conversation, whether the block starts
        // with it, and the block's end.
        let mut shown: Vec<(NittyId, Key, bool, Key)> = Vec::new();
        for (conv, block) in &blocks {
            let (first, end) = (block[0], block[block.len() - 1]);
            if self.is_open(*conv) {
                shown.extend(block.iter().map(|k| (*conv, *k, *k == first, end)));
            } else {
                shown.push((*conv, first, true, end));
            }
        }
        for (conv, key, first, end) in shown {
            let (id, k) = key;
            let turns = &self.turns[&id];
            let turn = &turns[k];
            let chat = &self.chats[&id];
            if !self.is_open(conv) {
                let Some((id, chat)) = self.merged(conv) else { continue };
                let turns = &self.turns[&id];
                let key = (id, turns.len() - 1);
                if apart {
                    rows.push(Row {
                        key,
                        conv,
                        kind: Kind::Body,
                        text: Text::Own(Line::from("")),
                    });
                }
                rows.push(Row {
                    key,
                    conv,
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
                    conv,
                    kind,
                    text: Text::Own(line),
                })
            };
            own(Kind::Body, Line::from(""));
            if first {
                let auto = self.merged(conv).is_some_and(|(_, c)| c.auto);
                own(
                    Kind::Divider,
                    divider(id, &Chat { auto, ..chat.clone() }, width, self.accordion),
                );
                own(Kind::Body, Line::from(""));
            }
            let live = !self.accordion && chat.doing == Doing::Running && k + 1 == turns.len() && Some(key) != last;
            let task = match chat.task && k == 0 {
                false => Prompt::Own,
                true if self.tasks.contains(&key) => Prompt::Opened,
                true => Prompt::Task,
            };
            if live && !self.unfolded.contains(&id) {
                let (lines, folds) = prompt(turn, width, task);
                for (i, l) in lines.into_iter().enumerate() {
                    own(if folds && i == 0 { Kind::Task } else { Kind::Body }, l);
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
            let made = (width, weight(turn), steps, task);
            let (lines, toggles) = match self.bodies.get(&key) {
                Some((with, lines, toggles)) if *with == made => (lines.clone(), toggles.clone()),
                _ => {
                    let (lines, toggles) = body(turn, width, steps, task);
                    let lines = Rc::new(lines);
                    self.bodies.insert(key, (made, lines.clone(), toggles.clone()));
                    (lines, toggles)
                }
            };
            rows.extend((0..lines.len()).map(|i| Row {
                key,
                conv,
                kind: toggles.iter().find(|t| t.0 == i).map_or(Kind::Body, |t| t.1),
                text: Text::Body(lines.clone(), i),
            }));
            // Above siblings, only in the conversation the chat counts for: an
            // answer goes there.
            let here = k + 1 == turns.len() && self.flows.of(id) == conv;
            for asks in chat.asks.iter().filter(|_| here) {
                let own = |line| Row {
                    key,
                    conv,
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
                    conv,
                    kind: Kind::Body,
                    text: Text::Own(Line::from("● still running").yellow()),
                });
            }
            if live {
                rows.push(Row {
                    key,
                    conv,
                    kind: Kind::Live,
                    text: Text::Own(Line::from("● running  click to fold").yellow()),
                });
            }
        }
        self.rows = rows;
        self.width = width;
        if let Some(at) = anchor.and_then(|k| self.rows.iter().position(|r| place(r) == k)) {
            let len = self.rows[at..].iter().take_while(|r| Some(place(r)) == anchor).count();
            // Its steps went: the answer, at its end, is what stays in place.
            let into = if same_width && len < into + under {
                len.saturating_sub(under)
            } else {
                into
            };
            self.top = at + into.min(len - 1);
        } else if let Some(at) = anchor.and_then(|k| self.rows.iter().position(|r| r.conv == k.0)) {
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
}
