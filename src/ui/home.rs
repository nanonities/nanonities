//! `n8s home`: the right side of the workspace when `headless` is on: the
//! timeline of all chats, and under it one input that names its target
//! (The composer, point 1).
//!
//! The timeline is an accordion (point 12) of conversations (point 18): only
//! the one the input writes to is open. A line the user sends folds every
//! other one, and so does choosing one, with a click, with Alt+Shift+↑/↓ or in
//! the left pane. A line goes to the conversation's end, whichever of its chats
//! was chosen; a subject cut placed under it goes on in the same flow.
//!
//! The conversation comes from the transcripts, as in the timeline alone; the
//! turn that runs now comes from its driver (`drive.json`), which has a reply
//! while it is written.
//!
//! What the harnesses ask is one queue over all chats (point 16), shown above
//! the input one at a time, the oldest first, whichever chat the input names.
//! It is answered with Alt keys, so that no typed line can allow anything; a
//! typed line answers a question only when the input's title says so. A
//! permission is asked in plain words, with what would be done on one line;
//! alt+v opens all of it in the timeline's place, over the answers, and alt+l
//! the list of all that waits. What is answered without the user, under
//! auto-yes or a lasting approval, is up to each chat's driver.
//!
//! Alt+Shift+m shows the map (`map.rs`) in a band above the timeline;
//! a click on the left pane's foot shows the statistics (`stats_box.rs`) there.

use crate::app::ctx::Ctx;
use crate::app::headless::CONFIRM;
use crate::app::home_pane::{self, Told};
use crate::app::mode;
use crate::app::monitor;
use crate::app::run;
use crate::app::submit::{self, Sent};
use crate::app::target::{self, Target};
use crate::domain::activity::Doing;
use crate::domain::clock::Timestamp;
use crate::domain::config;
use crate::domain::entry::Entry;
use crate::domain::harness::Harness;
use crate::domain::nitty::NittyId;
use crate::domain::nitty::{ASKING, Nitty, State, WAITING};
use crate::domain::text::{columns, visible, whole, wide, wrap};
use crate::domain::turn::{Turn, clean};
use crate::harness::approve;
use crate::harness::drive::{self, LIVE, Live, Request};
use crate::harness::driver::{self, Answer, Ask};
use crate::store::Store;
use crate::store::flow::Flows;
use crate::store::held::WAIT;
use crate::store::topics::Topics;
use crate::ui::band;
use crate::ui::compose::{self, Action, Editor};
use crate::ui::map::{self, Map};
use crate::ui::stats_box::{self, StatsBox};
use crate::ui::timeline::{self, CROSS, CROSS_WIDTH, Chat, Reader};
use anyhow::Result;
use ratatui::Frame;
use ratatui::crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

const REFRESH: Duration = Duration::from_secs(1);
/// Under the input while a cut waits.
const CUT: &str = "new context · alt+shift+s stay";
/// In the empty right side of a start.
const LAST: &str = "alt+shift+↑ last conversation";
const TICK: Duration = Duration::from_millis(100);
const WHEEL: isize = 3;
/// The most lines the model's description of a call gets.
const ABOUT: usize = 2;
/// The most lines of one of the model's questions.
const QUESTION: usize = 8;
/// An ask on screen for less than this takes no answer: the key was meant
/// for the one before it. A starting value.
const SEEN: Duration = Duration::from_millis(400);

/// The star of the progress line: it opens and closes, one shape per `TICK`.
const STAR: [&str; 10] = ["·", "✢", "✳", "✶", "✻", "✽", "✻", "✶", "✳", "✢"];
/// What a running turn is called, one word for the whole turn. They claim
/// nothing about what the harness does at the moment.
const WORDS: [&str; 10] = [
    "Weaving",
    "Brewing",
    "Pondering",
    "Tinkering",
    "Untangling",
    "Sketching",
    "Simmering",
    "Whittling",
    "Puzzling",
    "Kneading",
];
/// The columns between two passes of the light over the word.
const DARK: usize = 8;

/// What a key or a click asks for.
#[derive(Debug, Clone, PartialEq)]
enum Act {
    None,
    Send(String),
    /// For the chats' drivers.
    Tell(Vec<(NittyId, Request)>),
    /// These kinds of command are approved for good, and this ask with them.
    Approve(Vec<String>, NittyId, Request),
    /// The input's target becomes this chat, and the keyboard goes there.
    Aim(NittyId),
    /// The same for a chat the user opens: the time is kept, and with it the
    /// chat's place at the bottom.
    Open(NittyId),
    /// As [`Act::Aim`]; the keyboard stays where it is.
    Step(NittyId),
    /// Turns auto mode on or off.
    Mode,
    /// Shows or hides the map.
    Map,
    /// A `✕`: closes the chat.
    Close(NittyId),
}

/// What a click on a line above the input does.
#[derive(Debug, Clone, PartialEq)]
enum Hit {
    Answer(Answer),
    /// Yes to all until the turn ends; in every running chat, if `true`.
    Auto(bool),
    /// Yes to this kind of command from now on.
    Lasting,
    /// Opens or closes the full text.
    Full,
    /// Opens or closes the list of what waits.
    List,
    /// The input writes to the chat that asks.
    Write(NittyId),
}

/// One ask among all chats': the chat, the ask's id, and when it came.
type Key = (NittyId, String, Option<Timestamp>);

fn key_of(chat: NittyId, a: &Ask) -> Key {
    (chat, a.id.clone(), a.at)
}

/// One chat as last read: the nitty, its transcript's turns, whether its
/// harness runs, and, when it is driven, what its driver says.
struct Known {
    nitty: Nitty,
    base: Rc<Vec<Turn>>,
    driven: bool,
    screen: bool,
    /// Its harness asks something, in its own screen.
    asking: bool,
    waiting: bool,
    /// Its last reply ends with a question.
    question: bool,
    live: Option<Live>,
    stamp: Option<SystemTime>,
}

#[derive(Default)]
pub struct Home {
    app: timeline::App,
    editor: Editor,
    /// None: the last block's chat. The chat that was chosen; the line goes
    /// where [`Home::aim`] says.
    target: Option<Target>,
    /// The end the target stood for when it was chosen. A chat above siblings
    /// is in several conversations, and one that goes on elsewhere does not
    /// take the next line.
    pin: Option<(NittyId, NittyId)>,
    /// When a line was held for a new chat.
    cut: Option<Instant>,
    known: BTreeMap<NittyId, Known>,
    /// What the chats at work do now, as the sidebar read it.
    readings: BTreeMap<NittyId, monitor::Reading>,
    usage: HashMap<NittyId, u8>,
    status: String,
    /// claude's permission mode in this project, as configured.
    mode: Option<String>,
    /// What a close or an Alt+Shift key came to, from either pane, until the
    /// next key or click here.
    report: Option<(Told, Instant)>,
    /// The `✕` of the input box, and the chat it closes.
    cross: Option<(Rect, NittyId)>,
    /// The ask on screen, since when, and the replies to its first questions.
    asked: Option<(Key, Instant, Vec<String>)>,
    /// Answered, and not taken off by their drivers yet.
    answered: BTreeSet<Key>,
    /// The ask the user went to: it goes before older ones.
    picked: Option<Key>,
    /// A line is being judged and sent.
    sending: bool,
    /// A line was sent since the start.
    wrote: bool,
    ask_rows: Vec<(u16, Hit)>,
    /// The ask whose full text is open, and its first line on screen.
    full: Option<(Key, usize)>,
    /// The list of all that waits is open: its first line on screen.
    list: Option<usize>,
    /// Where each ask of the list is on screen.
    list_rows: Vec<(u16, Key)>,
    /// The lines of what is open in the timeline's place, and how many are
    /// on screen, as last drawn.
    size: (usize, usize),
    map: Map,
    /// In the map's band, never together with it.
    stats: StatsBox,
    /// The last draw had the rows for the band.
    tall: bool,
}

/// `text` on one line of at most `width` columns: whole if it fits, else cut
/// and followed by `note`.
fn one_line(text: &str, width: usize, note: &str) -> String {
    let room = width.saturating_sub(note.chars().count() + 1);
    // `kept`: the bytes that stay if it has to be cut.
    let (mut out, mut used, mut kept) = (String::new(), 0, 0);
    let marks = visible(text).flat_map(|c| if c == '\n' { " ⏎ ".chars().collect() } else { vec![c] });
    for c in marks {
        used += columns(c);
        if used > width {
            out.truncate(kept);
            return format!("{}…{note}", out.trim_end());
        }
        out.push(c);
        if used <= room {
            kept = out.len();
        }
    }
    out
}

/// `✻ Weaving… 1m 05s · 4 tool calls`, `word` being `Weaving…`: the star pulses and a light runs over
/// the word. `frame` counts `TICK`s.
fn progress(word: &str, note: &str, frame: usize) -> Line<'static> {
    let mut out = vec![Span::raw(format!("{} ", STAR[frame % STAR.len()])).yellow().bold()];
    // The light's middle: it comes in and goes out at the edges.
    let at = frame % (word.chars().count() + DARK);
    out.extend(word.chars().enumerate().map(|(i, c)| {
        let c = Span::raw(c.to_string());
        if (i + 1).abs_diff(at) <= 1 {
            c.light_yellow().bold()
        } else {
            c.yellow()
        }
    }));
    out.push(Span::raw(format!(" {note}")).dark_gray());
    Line::from(out)
}

impl Known {
    fn doing(&self) -> Doing {
        let live = self.live.as_ref();
        match self.nitty.state() {
            State::Closed => Doing::Closed,
            _ if self.asking || live.is_some_and(|l| !l.asks.is_empty()) => Doing::Asks,
            _ if live.is_some_and(|l| l.busy) || (self.screen && !self.waiting) => Doing::Running,
            _ if self.driven && live.is_some_and(|l| !l.jobs.is_empty()) => Doing::Background,
            _ if (self.driven || self.screen) && self.question => Doing::Waiting,
            _ if self.driven || self.screen => Doing::Finished,
            _ => Doing::Ended,
        }
    }
}

impl Known {
    fn asks(&self) -> &[Ask] {
        self.live.as_ref().map_or(&[], |l| &l.asks)
    }

    fn auto(&self) -> bool {
        self.live.as_ref().is_some_and(|l| l.auto)
    }

    /// What it waits for an answer to, for the end of its block: a question
    /// whole, with its options; a permission in short.
    fn waits_for(&self) -> Vec<String> {
        if self.asking {
            return vec!["! waits for your answer, in its own screen".into()];
        }
        let what = |a: &Ask| {
            if !a.questions.is_empty() {
                let each = a.questions.iter().map(|q| {
                    let options = q.options.iter().enumerate().map(|(i, (label, what))| {
                        let what = if what.is_empty() {
                            String::new()
                        } else {
                            format!(": {what}")
                        };
                        format!("\n  {}  {label}{what}", i + 1)
                    });
                    format!("{}{}", q.text.trim_end(), options.collect::<String>())
                });
                return each.collect::<Vec<_>>().join("\n");
            }
            match (a.wants.as_str(), a.about.lines().next().unwrap_or_default()) {
                ("", _) => a.title.clone(),
                (wants, "") => wants.to_string(),
                (wants, about) => format!("{wants} · {about}"),
            }
        };
        self.asks()
            .iter()
            .map(|a| visible(&format!("! waits for your answer: {}", what(a))).collect())
            .collect()
    }
}

/// The turns of a driven chat: the transcript's, and the running one as its
/// driver has it, which is ahead of the transcript.
fn overlay(n: &Nitty, base: &Rc<Vec<Turn>>, live: &Live) -> Rc<Vec<Turn>> {
    let mut turns = base.as_ref().clone();
    // A turn n8s asked for is not the user's: the transcript has it, folded.
    let own = |t: &&drive::LiveTurn| !t.prompt.trim_start().starts_with(crate::domain::prompt::HANDOFF_PREFIX);
    if let Some(t) = live.turn.as_ref().filter(own) {
        // No transcript yet: the seed alone stands for the first turn.
        if let [only] = &turns[..]
            && only.entries.is_empty()
            && only.at == Some(n.created)
        {
            turns.clear();
        }
        match turns.last_mut().filter(|last| last.at >= t.at) {
            Some(last) if t.entries.len() >= last.entries.len() => last.entries = t.entries.clone(),
            Some(_) => {}
            None => turns.push(Turn {
                at: t.at,
                prompt: clean(n, &t.prompt),
                entries: t.entries.clone(),
            }),
        }
    }
    Rc::new(turns)
}

impl Home {
    /// Where the next line goes: a conversation's latest chat. A proposal is
    /// chosen to be started.
    fn aim(&self) -> Target {
        match self.target.or(self.app.last_chat().map(Target::Chat)) {
            Some(Target::Chat(id)) if self.known.get(&id).is_none_or(|k| k.nitty.state() != State::Proposed) => {
                Target::Chat(self.end(id))
            }
            t => t.unwrap_or(Target::New { other: false }),
        }
    }

    /// The end of the conversation the target `id` stands for.
    fn end(&self, id: NittyId) -> NittyId {
        let now = self.app.flows.of(id);
        match self.pin {
            // Written in again, the target is an end itself.
            Some((of, end)) if of == id && now != id => self.app.flows.of(end),
            _ => now,
        }
    }

    fn pin(&mut self) {
        self.pin = match self.target {
            Some(Target::Chat(id)) => Some((id, self.end(id))),
            _ => None,
        };
    }

    fn chat(&self) -> Option<&Known> {
        match self.aim() {
            Target::Chat(id) => self.known.get(&id),
            Target::New { .. } => None,
        }
    }

    fn live(&self) -> Option<&Live> {
        self.chat()?.live.as_ref()
    }

    fn busy(&self) -> bool {
        self.live().is_some_and(|l| l.busy)
    }

    /// What every chat asks and nobody answered yet, the oldest first.
    fn queue(&self) -> Vec<(NittyId, &Ask)> {
        let all = self.known.iter().flat_map(|(id, k)| k.asks().iter().map(|a| (*id, a)));
        let mut all: Vec<_> = all.filter(|(id, a)| !self.answered.contains(&key_of(*id, a))).collect();
        all.sort_by_key(|(id, a)| (a.at, *id));
        all
    }

    /// The ask on screen, and its chat.
    fn ask(&self) -> Option<(NittyId, &Ask)> {
        let all = self.queue();
        let picked = self
            .picked
            .as_ref()
            .and_then(|p| all.iter().find(|(id, a)| key_of(*id, a) == *p));
        picked.or(all.first()).copied()
    }

    /// The permission on screen.
    fn permission(&self) -> Option<(NittyId, &Ask)> {
        self.ask().filter(|(_, a)| a.questions.is_empty())
    }

    /// Takes note of what is asked now, on screen from `now` if it is new.
    fn sync(&mut self, now: Instant) {
        let there: BTreeSet<Key> = self
            .known
            .iter()
            .flat_map(|(id, k)| k.asks().iter().map(|a| key_of(*id, a)))
            .collect();
        self.answered.retain(|k| there.contains(k));
        self.picked = self
            .picked
            .take()
            .filter(|k| there.contains(k) && !self.answered.contains(k));
        let key = self.ask().map(|(id, a)| key_of(id, a));
        if self.asked.as_ref().map(|a| &a.0) != key.as_ref() {
            self.asked = key.map(|k| (k, now, Vec::new()));
        }
        if self.queue().len() < 2 {
            self.list = None;
        }
    }

    /// The ask on screen, if it was there long enough to be read.
    fn current(&mut self, now: Instant) -> Option<Key> {
        self.sync(now);
        let (key, since, _) = self.asked.as_ref()?;
        if now.saturating_duration_since(*since) < SEEN {
            self.status = "this just came up: read it, then press again".into();
            return None;
        }
        Some(key.clone())
    }

    /// Puts what this chat asks, or another one of its conversation, before
    /// the rest: the user went there.
    fn pick(&mut self, chat: NittyId) {
        let all = self.queue();
        let near = all
            .iter()
            .find(|(id, _)| *id == chat)
            .or_else(|| all.iter().find(|(id, _)| self.app.flows.together(*id, chat)));
        if let Some(key) = near.map(|(id, a)| key_of(*id, a)) {
            self.picked = Some(key);
            self.sync(Instant::now());
        }
    }

    /// Whether the full text of the permission on screen is open. It closes
    /// with its ask.
    fn reading(&self) -> bool {
        self.permission()
            .is_some_and(|(id, a)| self.full.as_ref().is_some_and(|f| f.0 == key_of(id, a)))
    }

    /// Whether something else is in the timeline's place.
    fn covered(&self) -> bool {
        self.list.is_some() || self.reading()
    }

    fn toggle_full(&mut self) {
        let key = self
            .permission()
            .filter(|(_, a)| !a.detail.trim().is_empty())
            .map(|(id, a)| key_of(id, a));
        self.full = if self.reading() && self.list.is_none() {
            None
        } else {
            key.map(|k| (k, 0))
        };
        self.list = None;
    }

    fn toggle_list(&mut self) {
        self.list = if self.list.is_none() && self.queue().len() > 1 {
            Some(0)
        } else {
            None
        };
    }

    /// Scrolls what is above the input: what is open there, or the timeline.
    fn scroll(&mut self, by: isize) {
        let reading = self.reading();
        let top = match (&mut self.list, &mut self.full) {
            (Some(top), _) => top,
            (None, Some((_, top))) if reading => top,
            _ => return self.app.scroll(by),
        };
        let (lines, height) = self.size;
        *top = top.saturating_add_signed(by).min(lines.saturating_sub(height));
    }

    fn page(&self) -> isize {
        if self.covered() {
            self.size.1.saturating_sub(1).max(1) as isize
        } else {
            self.app.page()
        }
    }

    /// Reads the store, the transcripts and tmux.
    fn load(&mut self, ctx: &Ctx, reader: &mut Reader) -> Result<()> {
        let all = ctx.store.all()?;
        let panes = ctx.tmux.panes()?;
        let topics = Topics::load(&ctx.store).unwrap_or_default();
        let mut known = BTreeMap::new();
        self.stats.chats = all
            .iter()
            .filter_map(|n| {
                Some(stats_box::Counted {
                    id: n.id,
                    title: n.title.clone(),
                    usage: crate::harness::usage::of(&ctx.store.root, n)?,
                })
            })
            .collect();
        for n in &all {
            // A proposal is only there to be started.
            if n.state() == State::Proposed && self.target != Some(Target::Chat(n.id)) {
                continue;
            }
            let driven = drive::driven(n);
            let screen = !driven
                && panes
                    .iter()
                    .any(|p| p.nitty == Some(n.id) && p.state == "running" && !p.dead);
            let old = self.known.remove(&n.id);
            let (live, stamp) = old.filter(|_| driven).map_or((None, None), |k| (k.live, k.stamp));
            let live = if driven {
                live.or_else(|| Some(Live::default()))
            } else {
                Self::left(n)
            };
            let asking = screen && n.file(ASKING).exists();
            let waiting = n.file(WAITING).exists();
            let question =
                waiting && (driven || screen) && crate::harness::thread::question(&ctx.store.root, n).is_some();
            let k = Known {
                nitty: n.clone(),
                base: reader.turns(&ctx.store, n),
                driven,
                screen,
                asking,
                waiting,
                question,
                live,
                stamp,
            };
            if let Some(p) = crate::harness::usage::of(&ctx.store.root, n).and_then(|u| u.percent()) {
                self.usage.insert(n.id, p);
            }
            known.insert(n.id, k);
        }
        self.known = known;
        self.mode = ctx.launch_settings()?.permission_mode;
        self.app.chats = self
            .known
            .values()
            .map(|k| (k.nitty.id, Chat::of(&k.nitty, &all, &topics, k.doing())))
            .collect();
        self.app.turns.retain(|id, _| self.known.contains_key(id));
        self.app.set_flows(Flows::new(self.known.values().map(|k| &k.nitty)));
        self.pin();
        // The time of the last line is only for chats of before it was kept.
        let line = |k: &Known| k.base.last().and_then(|t| t.at);
        self.app.opened = self
            .known
            .values()
            .filter_map(|k| Some((k.nitty.id, k.nitty.last_open(line(k))?)))
            .collect();
        self.app.visible = target::started(&ctx.store).map(|s| self.since(&s));
        self.remap();
        self.poll(true);
        Ok(())
    }

    /// The chats of the map: all of them, also what a start hides.
    fn remap(&mut self) {
        let node = |n: &Nitty| map::Node {
            id: n.id,
            title: n.title.clone(),
            up: n.parent(),
            wrote: n.last_write(),
        };
        self.map.nodes = self.known.values().map(|k| node(&k.nitty)).collect();
    }

    /// The band as the store has it: the left pane changes it too.
    fn follow_band(&mut self, store: &Store) {
        let (map, stats) = (band::has_map(store), band::has_stats(store));
        if (map, stats) != (self.map.on, self.stats.is_open()) {
            self.map.on = map;
            self.stats.set_open(stats);
            self.status = match (map, stats) {
                (_, true) if !self.tall => "the statistics are open, and show when the window is higher".into(),
                (true, _) if !self.tall => "the map is on, and shows when the window is higher".into(),
                _ => String::new(),
            };
        }
    }

    /// The rows the map or the statistics take from the top.
    fn band(&self) -> u16 {
        self.map.height() + self.stats.height()
    }

    /// The chats written in or chosen since a start.
    fn since(&self, s: &target::Start) -> BTreeSet<NittyId> {
        let mut out = s.chosen.clone();
        out.extend(
            self.known
                .values()
                .filter(|k| k.nitty.last_write() >= s.at)
                .map(|k| k.nitty.id),
        );
        if let Some(Target::Chat(id)) = self.target {
            out.extend([id, self.end(id)]);
        }
        out
    }

    /// `n8s` started again while this pane was running: nothing is shown, but
    /// for what the chats ask. The text in the input stays.
    fn begin(&mut self) {
        self.set(Target::New { other: false });
        self.app.visible = Some(BTreeSet::new());
        self.app.fold_all_but(None);
        (self.full, self.list, self.picked) = (None, None, None);
        self.wrote = false;
    }

    /// What a process that ended left to tell: its note and what it did not
    /// send. Its turn is in the transcript.
    fn left(n: &Nitty) -> Option<Live> {
        let live = Live::load(n);
        (!live.note.is_empty() || !live.queue.is_empty()).then(|| Live {
            busy: false,
            turn: None,
            asks: Vec::new(),
            jobs: Vec::new(),
            calls: Vec::new(),
            ..live
        })
    }

    /// Reads what the drivers wrote since the last time. Lays the timeline
    /// out if anything changed.
    fn poll(&mut self, all: bool) {
        let mut changed = all;
        for (id, k) in &mut self.known {
            if k.nitty.state() != State::Open && !all {
                continue;
            }
            let stamp = fs::metadata(k.nitty.file(LIVE)).and_then(|m| m.modified()).ok();
            let fresh = stamp != k.stamp && stamp.is_some() && drive::driven(&k.nitty);
            if fresh {
                k.stamp = stamp;
                k.live = Some(Live::load(&k.nitty));
            }
            if !fresh && !all {
                continue;
            }
            changed = true;
            let turns = match &k.live {
                Some(l) if l.turn.is_some() => overlay(&k.nitty, &k.base, l),
                _ => k.base.clone(),
            };
            self.app.turns.insert(*id, turns);
            if let Some(c) = self.app.chats.get_mut(id) {
                c.doing = k.doing();
                c.asks = k.waits_for();
                c.auto = k.auto();
            }
        }
        if changed {
            self.app.relayout();
            // Where the user writes is never folded.
            if let Target::Chat(id) = self.aim() {
                self.app.unfold(id);
            }
        }
        self.sync(Instant::now());
    }

    /// The input's target, chosen by the user or by the sidebar, or moved by
    /// a subject cut, which stays in its conversation.
    fn set(&mut self, t: Target) {
        self.target = Some(t);
        self.status.clear();
        self.report = None;
        self.cut = None;
        // Chosen again, it stands for where the last line went.
        self.pin = None;
        self.pin();
        if let Target::Chat(id) = t {
            self.app.bring(id);
            self.app.fold_all_but(Some(id));
            self.app.go_to(id);
            self.pick(id);
        } else {
            self.app.follow = true;
        }
    }

    /// A chat is chosen with a click: its conversation goes to the bottom.
    fn open(&mut self, id: NittyId) -> Act {
        self.app.touch(id);
        self.set(Target::Chat(id));
        Act::Open(id)
    }

    /// Something was told, here or in the left pane.
    fn reported(&mut self, told: Told, now: Instant) {
        if let Told::Closed(id) = told
            && !self
                .known
                .values()
                .any(|k| k.nitty.state() == State::Open && self.app.flows.together(k.nitty.id, id))
        {
            self.app.fold(id);
        }
        self.report = Some((told, now));
    }

    /// The chat whose `✕` is there, on its heading or on the input box.
    fn cross(&self, x: u16, y: u16) -> Option<NittyId> {
        let boxed = self.cross.filter(|(at, _)| at.contains((x, y).into())).map(|c| c.1);
        // Under the full text, the timeline's headings are not on screen.
        boxed.or_else(|| {
            self.app
                .cross(x, y.checked_sub(self.band())?)
                .filter(|_| !self.covered())
        })
    }

    /// Alt+Shift+↑/↓: to the chat above or below, as the timeline has them.
    /// It stays in its place, or each step would go back and forth between
    /// the same two.
    fn step(&mut self, by: isize) -> Act {
        let at = if let Target::Chat(id) = self.aim() {
            Some(id)
        } else {
            None
        };
        let Some(id) = self.app.neighbour(at, by) else {
            return Act::None;
        };
        self.set(Target::Chat(id));
        Act::Step(id)
    }

    /// A line leaves the input: every chat folds but the one it is for.
    fn sent(&mut self) {
        self.sending = true;
        self.wrote = true;
        self.report = None;
        self.cut = None;
        self.status.clear();
        let id = if let Target::Chat(id) = self.aim() {
            Some(id)
        } else {
            None
        };
        // An older chat was chosen to be read: now the user is at the end.
        self.target = id.map(Target::Chat).or(self.target);
        if let Some(id) = id {
            self.app.touch(id);
        }
        self.app.fold_all_but(id);
        self.app.follow = true;
    }

    /// The ask is answered: the next one comes up, and starts anew.
    fn settle(&mut self, key: Key, now: Instant) {
        self.answered.insert(key);
        self.status.clear();
        self.sync(now);
    }

    fn answer(&mut self, answer: Answer, now: Instant) -> Act {
        let Some(key) = self.current(now) else { return Act::None };
        let (chat, id) = (key.0, key.1.clone());
        self.settle(key, now);
        Act::Tell(vec![(chat, Request::Answer { id, answer })])
    }

    /// Yes to all that this chat asks until its turn ends, or that every
    /// chat running now does. The one on screen gets its yes too, even if it is
    /// always asked: it was asked. The next such one is asked again.
    fn auto(&mut self, all: bool, now: Instant) -> Act {
        if self.permission().is_none() {
            return Act::None;
        }
        let Some(key) = self.current(now) else { return Act::None };
        let running = self
            .known
            .iter()
            .filter(|(id, k)| **id == key.0 || (all && k.driven && k.live.as_ref().is_some_and(|l| l.busy)));
        let mut out: Vec<(NittyId, Request)> = running.map(|(id, _)| (*id, Request::Auto(true))).collect();
        out.push((
            key.0,
            Request::Answer {
                id: key.1.clone(),
                answer: Answer::Allow,
            },
        ));
        self.settle(key, now);
        Act::Tell(out)
    }

    /// Ends every auto-yes.
    fn auto_off(&mut self) -> Act {
        let on: Vec<_> = self
            .known
            .iter()
            .filter(|(_, k)| k.auto())
            .map(|(id, _)| (*id, Request::Auto(false)))
            .collect();
        if on.is_empty() {
            return Act::None;
        }
        self.status = "auto-yes is off".into();
        Act::Tell(on)
    }

    /// Yes to this kind of command, in every chat, from now on.
    fn lasting(&mut self, now: Instant) -> Act {
        let Some((_, a)) = self.permission() else {
            return Act::None;
        };
        let kinds = offered(a).to_vec();
        if kinds.is_empty() {
            self.status = "this one cannot be approved for good: alt+y or alt+n".into();
            return Act::None;
        }
        let Some(key) = self.current(now) else { return Act::None };
        let (chat, id) = (key.0, key.1.clone());
        self.settle(key, now);
        self.status = format!(
            "approved in every chat: {} (n8s approvals lists them)",
            told_kinds(&kinds)
        );
        Act::Approve(
            kinds,
            chat,
            Request::Answer {
                id,
                answer: Answer::Allow,
            },
        )
    }

    /// A reply to the model's question on screen; the last one sends them.
    fn reply(&mut self, text: String, now: Instant) -> Act {
        if self.current(now).is_none() {
            return Act::None;
        }
        let Some(count) = self.ask().map(|(_, a)| a.questions.len()) else {
            return Act::None;
        };
        let Some((_, _, replies)) = &mut self.asked else {
            return Act::None;
        };
        replies.push(text);
        if replies.len() < count {
            return Act::None;
        }
        let replies = std::mem::take(replies);
        self.answer(Answer::Replies(replies), now)
    }

    /// The question on screen, of an ask that has some.
    fn question(&self) -> Option<&driver::Question> {
        self.ask()?.1.questions.get(self.asked.as_ref()?.2.len())
    }

    /// The chat whose question the next typed line answers: the input's own.
    /// Or that of the chat that was chosen, further up in its conversation.
    /// The input's title says so.
    fn typing(&self) -> Option<NittyId> {
        let (id, _) = self.ask().filter(|_| self.question().is_some())?;
        (self.aim() == Target::Chat(id) || self.target == Some(Target::Chat(id))).then_some(id)
    }

    fn tell(&self, all: &[(NittyId, Request)]) -> Result<()> {
        all.iter()
            .filter_map(|(id, r)| Some((self.known.get(id)?, r)))
            .try_for_each(|(k, r)| drive::request(&k.nitty.dir, r))
    }

    fn key(&mut self, k: KeyEvent, now: Instant) -> Act {
        if k.kind == KeyEventKind::Release {
            return Act::None;
        }
        self.report = None;
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let permission = self.permission().is_some();
        match k.code {
            KeyCode::Char('y') if alt && permission => return self.answer(Answer::Allow, now),
            KeyCode::Char(c @ ('a' | 'A')) if alt => {
                return self.auto(c == 'A' || k.modifiers.contains(KeyModifiers::SHIFT), now);
            }
            KeyCode::Char('g') if alt => return self.lasting(now),
            KeyCode::Char('o') if alt => return self.auto_off(),
            KeyCode::Char('m' | 'M')
                if alt && (k.code == KeyCode::Char('M') || k.modifiers.contains(KeyModifiers::SHIFT)) =>
            {
                return Act::Map;
            }
            KeyCode::Char('m') if alt => return Act::Mode,
            KeyCode::Char('l') if alt => self.toggle_list(),
            KeyCode::Char('n') if alt && self.ask().is_some() => return self.answer(Answer::Deny, now),
            KeyCode::Char('v' | 'V') if alt && permission => self.toggle_full(),
            KeyCode::Char(c @ '1'..='9') if alt => {
                let i = c as usize - '1' as usize;
                let label = self.question().and_then(|q| q.options.get(i)).map(|o| o.0.clone());
                return label.map_or(Act::None, |l| self.reply(l, now));
            }
            KeyCode::Up | KeyCode::Down if alt && k.modifiers.contains(KeyModifiers::SHIFT) => {
                return self.step(if k.code == KeyCode::Up { -1 } else { 1 });
            }
            KeyCode::Up => self.scroll(-1),
            KeyCode::Down => self.scroll(1),
            KeyCode::PageUp => self.scroll(-self.page()),
            KeyCode::PageDown => self.scroll(self.page()),
            // Meant for what is open, not for the turn.
            KeyCode::Esc if self.list.is_some() => self.list = None,
            KeyCode::Esc if self.reading() => self.full = None,
            KeyCode::Esc if self.busy() => {
                let Target::Chat(id) = self.aim() else { return Act::None };
                self.status = "interrupting…".into();
                return Act::Tell(vec![(id, Request::Interrupt)]);
            }
            KeyCode::Esc => {
                self.status.clear();
                let Some(id) = self.app.last_chat() else {
                    return Act::None;
                };
                self.set(Target::Chat(id));
                return Act::Aim(id);
            }
            // Only a new chat chooses its harness.
            KeyCode::Char('h' | 'H') if alt => {
                if let Target::New { other } = self.aim() {
                    self.target = Some(Target::New { other: !other });
                }
            }
            // Enter alone starts a chat that was only proposed.
            KeyCode::Enter if self.editor.text().trim().is_empty() && !alt => {
                if !self.sending && self.chat().is_some_and(|k| k.nitty.state() == State::Proposed) {
                    return Act::Send(String::new());
                }
            }
            _ => {
                if self.editor.key(k) == Action::Send {
                    // `/feedback` answers no question.
                    if self.typing().is_some() && crate::app::feedback::command(&self.editor.text()).is_none() {
                        // Not taken: what was typed is not lost.
                        if self.current(now).is_none() {
                            return Act::None;
                        }
                        let text = self.editor.take();
                        return self.reply(text, now);
                    }
                    if self.sending {
                        self.status = "the line before this one is still on its way".into();
                        return Act::None;
                    }
                    return Act::Send(self.editor.take());
                }
            }
        }
        Act::None
    }

    fn mouse(&mut self, m: MouseEvent, now: Instant) -> Act {
        let mapped = self.map.holds(m.column, m.row);
        let counted = self.stats.holds(m.column, m.row);
        match m.kind {
            MouseEventKind::ScrollUp if mapped => self.map.scroll(-WHEEL),
            MouseEventKind::ScrollDown if mapped => self.map.scroll(WHEEL),
            MouseEventKind::ScrollUp if counted => self.stats.scroll(-WHEEL),
            MouseEventKind::ScrollDown if counted => self.stats.scroll(WHEEL),
            MouseEventKind::Down(MouseButton::Left) if mapped || counted => {
                let id = if mapped {
                    self.map.click(m.column, m.row)
                } else {
                    self.stats.click(m.column, m.row)
                };
                let Some(id) = id else {
                    return Act::None;
                };
                (self.full, self.list) = (None, None);
                return self.open(id);
            }
            MouseEventKind::ScrollUp => self.scroll(-WHEEL),
            MouseEventKind::ScrollDown => self.scroll(WHEEL),
            MouseEventKind::Drag(MouseButton::Left) => drop(self.app.drag(m.row)),
            MouseEventKind::Up(_) => self.app.release(),
            MouseEventKind::Down(MouseButton::Left) if self.cross(m.column, m.row).is_some() => {
                return self.cross(m.column, m.row).map_or(Act::None, Act::Close);
            }
            MouseEventKind::Down(MouseButton::Left) => match self.ask_rows.iter().find(|(y, _)| *y == m.row).cloned() {
                Some((_, Hit::Answer(answer))) => return self.answer(answer, now),
                Some((_, Hit::Auto(all))) => return self.auto(all, now),
                Some((_, Hit::Lasting)) => return self.lasting(now),
                Some((_, Hit::Full)) => self.toggle_full(),
                Some((_, Hit::List)) => self.toggle_list(),
                Some((_, Hit::Write(id))) => return self.open(id),
                None if self.list.is_some() => {
                    if let Some((_, key)) = self.list_rows.iter().rfind(|(y, _)| *y == m.row).cloned() {
                        (self.picked, self.list) = (Some(key), None);
                        self.sync(now);
                    }
                }
                // The timeline is not on screen.
                None if self.reading() => {}
                None if self.app.press(m.column, m.row) => {}
                None => return self.click(m.row.saturating_sub(self.band())),
            },
            _ => {}
        }
        Act::None
    }

    fn click(&mut self, y: u16) -> Act {
        // A folded line opens at the bottom, a heading stays where it is. But a
        // chat that waits for an answer shows what it asks, at its end.
        let folded = self.app.folded_at(y);
        let Some(mut id) = self.app.click(y) else {
            return Act::None;
        };
        let asks = |id: &NittyId| self.known.get(id).is_some_and(|k| k.doing() == Doing::Asks);
        if !asks(&id)
            && let Some(other) = self.known.keys().find(|o| self.app.flows.together(**o, id) && asks(o))
        {
            id = *other;
        }
        if asks(&id) {
            self.app.go_to(id);
            self.pick(id);
        }
        self.target = Some(Target::Chat(id));
        self.status.clear();
        self.report = None;
        if folded { Act::Open(id) } else { Act::Aim(id) }
    }

    /// `→ title · claude 12% · running, esc interrupts`. No id: a conversation
    /// is shown under its end's, where the line goes.
    fn title(&self, harnesses: (Harness, Harness)) -> String {
        let (default, second) = harnesses;
        let k = match self.aim() {
            Target::New { other } => return format!(" → new chat · {} ", if other { second } else { default }),
            Target::Chat(id) => match self.known.get(&id) {
                Some(k) => k,
                None => return " → this chat ".into(),
            },
        };
        if let Some(asker) = self.typing().and_then(|id| self.known.get(&id)) {
            return format!(
                " → your answer to {}'s question · {} ",
                asker.nitty.id, asker.nitty.title
            );
        }
        let n = &k.nitty;
        let title: String = n.title.chars().take(40).collect();
        let harness = n.harness().unwrap_or(default);
        let used = self.usage.get(&n.id).map(|p| format!(" {p}%")).unwrap_or_default();
        let state = match n.state() {
            State::Proposed => " · ↵ starts it",
            State::Closed => " · closed, writing reopens it",
            State::Open if k.screen => " · in its own screen",
            State::Open if k.doing() == Doing::Asks => " · waits for your answer",
            State::Open if self.busy() => " · running, esc interrupts",
            State::Open => "",
        };
        let auto = if k.auto() { " · auto-yes (alt+o)" } else { "" };
        format!(" → {} · {harness}{used}{auto}{state} ", title.trim_end())
    }

    /// The lines above the input: what is asked, and the answers there are.
    fn ask_lines(&self, width: usize) -> Vec<(Line<'static>, Option<Hit>)> {
        let Some((id, a)) = self.ask() else { return Vec::new() };
        let mut out: Vec<(Line<'static>, Option<Hit>)> = Vec::new();
        let head = |l: String| {
            Line::from(vec![
                Span::raw(l.chars().take(1).collect::<String>()).red().bold(),
                Span::raw(l.chars().skip(1).collect::<String>()).yellow().bold(),
            ])
        };
        let waiting = self.queue().len();
        let count = (waiting > 1).then(|| {
            let keys = if self.list.is_some() {
                "alt+l closes the list"
            } else {
                "alt+l lists them"
            };
            (
                Line::from(format!("  {waiting} wait for an answer; {keys}")).dark_gray(),
                Some(Hit::List),
            )
        });
        if let Some(q) = self.question() {
            let at = self.asked.as_ref().map_or(0, |a| a.2.len()) + 1;
            let all = wrap(
                format!("! {id} asks ({at}/{}): {}", a.questions.len(), q.text).trim_end(),
                width,
            );
            let more = all.len().saturating_sub(QUESTION);
            out.extend(
                all.into_iter()
                    .take(QUESTION)
                    .enumerate()
                    .map(|(i, l)| (if i == 0 { head(l) } else { Line::from(l) }, None)),
            );
            if more > 0 {
                out.push((Line::from(format!("… {more} more lines")).yellow(), None));
            }
            out.extend(count);
            for (i, (label, what)) in q.options.iter().take(9).enumerate() {
                let line: String = format!("  alt+{}  {label}: {what}", i + 1)
                    .chars()
                    .take(width)
                    .collect();
                out.push((Line::from(line).cyan(), None));
            }
            if self.typing().is_some() {
                out.push((
                    Line::from("  or type an answer and ↵; alt+n no answer").dark_gray(),
                    None,
                ));
            } else {
                out.push((
                    Line::from("  click here to type an answer; alt+n no answer").dark_gray(),
                    Some(Hit::Write(id)),
                ));
            }
            return out;
        }
        let (says, short) = says(id, a);
        out.extend(
            whole(&says, width)
                .into_iter()
                .enumerate()
                .map(|(i, l)| (if i == 0 { head(l) } else { Line::from(l).yellow().bold() }, None)),
        );
        out.extend(count);
        let inner = width.saturating_sub(2);
        if !a.about.trim().is_empty() {
            let mut about = whole(&a.about, inner);
            if about.len() > ABOUT {
                about.truncate(ABOUT);
                about[ABOUT - 1] = one_line(&format!("{}{}", about[ABOUT - 1], "…".repeat(inner)), inner, "")
                    .trim_end_matches('…')
                    .trim_end()
                    .to_string()
                    + "…";
            }
            out.extend(about.into_iter().map(|l| (Line::from(format!("  {l}")), None)));
        }
        if !short.trim().is_empty() {
            let note = if self.reading() {
                " (alt+v closes)"
            } else {
                " (alt+v shows all)"
            };
            out.push((
                Line::from(format!("  {}", one_line(short, inner, note))).dark_gray(),
                Some(Hit::Full),
            ));
        }
        if let Some(why) = &a.always_asked {
            out.push((
                Line::from(one_line(&format!("  always asked: {why}"), width, "")).red(),
                None,
            ));
        }
        let mut offer = |text: String, hit: Hit| {
            out.extend(
                whole(&text, width)
                    .into_iter()
                    .map(|l| (Line::from(l).cyan(), Some(hit.clone()))),
            )
        };
        offer("  alt+y  yes, this time".into(), Hit::Answer(Answer::Allow));
        let (what, others) = (
            if a.always_asked.is_some() {
                "this and all else"
            } else {
                "all"
            },
            self.known
                .iter()
                .any(|(i, k)| *i != id && k.driven && k.live.as_ref().is_some_and(|l| l.busy)),
        );
        offer(
            format!("  alt+a  yes to {what} in {id}, until its turn ends"),
            Hit::Auto(false),
        );
        if others {
            offer(
                "  alt+shift+a  the same in every chat running now".into(),
                Hit::Auto(true),
            );
        }
        if !a.kinds.is_empty() {
            offer(
                format!("  alt+g  yes to {} in every chat, from now on", told_kinds(offered(a))),
                Hit::Lasting,
            );
        }
        offer("  alt+n  no".into(), Hit::Answer(Answer::Deny));
        if let Some(why) = &a.no_kind {
            out.extend(
                whole(&format!("  not offered for good: {why}"), width)
                    .into_iter()
                    .map(|l| (Line::from(l).dark_gray(), None)),
            );
        }
        out
    }

    /// The first line of what is open in the timeline's place; the rest of
    /// `area` is for its lines, of which there are `lines`.
    fn draw_head(&mut self, f: &mut Frame, area: Rect, title: String, lines: usize) -> Rect {
        let [head, body] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
        self.size = (lines, usize::from(body.height));
        // The window may have grown since the last scroll.
        self.scroll(0);
        let fill = "─".repeat(usize::from(head.width).saturating_sub(title.chars().count()));
        f.render_widget(Paragraph::new(Line::from(title + &fill).cyan().bold()), head);
        body
    }

    /// All that the permission on screen would do, in the timeline's place.
    fn draw_full(&mut self, f: &mut Frame, area: Rect) {
        let Some((id, a)) = self.permission() else { return };
        let lines = whole(&a.detail, usize::from(area.width));
        let body = self.draw_head(
            f,
            area,
            format!("── all that {id} asks for · ↑↓ scroll · alt+v closes "),
            lines.len(),
        );
        let top = self.full.as_ref().map_or(0, |f| f.1);
        let shown: Vec<Line> = lines
            .into_iter()
            .skip(top)
            .take(usize::from(body.height))
            .map(Line::from)
            .collect();
        f.render_widget(Paragraph::new(shown), body);
    }

    /// All that waits for an answer, in the timeline's place: two lines each.
    fn draw_list(&mut self, f: &mut Frame, area: Rect) {
        let width = usize::from(area.width);
        let mut lines: Vec<(Key, Line)> = Vec::new();
        for (id, a) in self.queue() {
            let (says, short) = match a.questions.first() {
                Some(q) => (format!("! {id} asks: {}", q.text), &a.about),
                None => says(id, a),
            };
            lines.push((key_of(id, a), Line::from(one_line(&says, width, "")).yellow()));
            let under = one_line(short, width.saturating_sub(2), "");
            lines.push((key_of(id, a), Line::from(format!("  {under}")).dark_gray()));
        }
        let title = format!(
            "── {} wait for an answer · click one to answer it now · alt+l closes ",
            lines.len() / 2
        );
        let body = self.draw_head(f, area, title, lines.len());
        let (keys, shown): (Vec<_>, Vec<_>) = lines
            .into_iter()
            .skip(self.list.unwrap_or(0))
            .take(usize::from(body.height))
            .unzip();
        self.list_rows = keys
            .into_iter()
            .enumerate()
            .map(|(i, k)| (body.y + i as u16, k))
            .collect();
        f.render_widget(Paragraph::new(shown), body);
    }

    /// The line under the input: what just happened, else what waits.
    fn told(&self) -> String {
        // "Again" holds only as long as it would be taken.
        if let Some((told, at)) = &self.report
            && !(matches!(told, Told::Running(_)) && at.elapsed() >= CONFIRM)
        {
            return told.says();
        }
        if self.cut.is_some_and(|at| at.elapsed() < WAIT) {
            return CUT.into();
        }
        if !self.status.is_empty() {
            return self.status.clone();
        }
        if let Some(l) = self.live() {
            let queued = l
                .queue
                .iter()
                .map(|q| q.lines().next().unwrap_or_default())
                .collect::<Vec<_>>()
                .join(" ⏎ ");
            match (l.note.is_empty(), queued.is_empty()) {
                (true, false) => return format!("next, when this turn ends: {queued}"),
                (false, false) => return format!("{} (not sent yet: {queued})", l.note),
                (false, true) => return l.note.clone(),
                _ => {}
            }
        }
        // Not in the queue: only its own screen takes the answer.
        let hidden = self.known.values().any(|k| k.asking && self.app.hidden(k.nitty.id));
        let own: Vec<String> = self
            .known
            .values()
            .filter(|k| k.asking)
            .map(|k| k.nitty.id.to_string())
            .collect();
        if !own.is_empty() {
            format!(
                "! waits for your answer in its own screen: {} ({})",
                own.join(", "),
                if hidden {
                    "choose it on the left"
                } else {
                    "click its line"
                }
            )
        } else {
            String::new()
        }
    }

    /// The line above the input while the chat it names works, in a turn or
    /// in the background, or while a line is on its way. None when it stopped to ask.
    /// Its end is what moves now, as in the sidebar; while nothing does, the
    /// star and the light rest. The names are cut to `width`, never a time.
    fn working(&self, millis: u128, width: usize) -> Option<Line<'static>> {
        let frame = (millis / TICK.as_millis()) as usize;
        if self.sending {
            return Some(progress("Sending…", "", frame));
        }
        let k = self.chat()?;
        let now = (millis / 1000) as u64;
        let reading = self.readings.get(&k.nitty.id);
        // Of a turn's calls, or of the jobs.
        let frame = |calls: &[driver::Call], jobs: &[driver::Job]| {
            if reading.is_none_or(|r| r.moves(calls, jobs)) {
                frame
            } else {
                0
            }
        };
        if k.doing() == Doing::Background {
            const LEAD: &str = "In background:";
            let jobs = &k.live.as_ref()?.jobs;
            let room = width.saturating_sub(LEAD.len() + 3);
            let says = monitor::jobs_name(jobs, reading, now, room);
            return Some(progress(LEAD, &says, frame(&[], jobs)));
        }
        let live = Some(k)
            .filter(|k| k.doing() == Doing::Running)?
            .live
            .as_ref()
            .filter(|l| l.busy)?;
        let turn = live.turn.as_ref();
        // A driver of an older build does not say since when.
        let since = live.since.or(turn.and_then(|t| t.at)).map(Timestamp::seconds);
        let word = WORDS[since.unwrap_or(0) as usize % WORDS.len()];
        let mut note: Vec<String> = since
            .map(|s| crate::domain::clock::lasted(now.saturating_sub(s)))
            .into_iter()
            .collect();
        match turn.map_or(0, |t| t.entries.iter().filter(|e| matches!(e, Entry::Tool(_))).count()) {
            0 => {}
            1 => note.push("1 tool call".into()),
            n => note.push(format!("{n} tool calls")),
        }
        let word = format!("{word}…");
        let used = wide(&word) + note.iter().map(|n| wide(n) + 3).sum::<usize>() + 3;
        note.extend(
            monitor::turn_says(&live.calls, reading, now, width.saturating_sub(used)).map(|p| monitor::plain(&p)),
        );
        Some(progress(&word, &note.join(" · "), frame(&live.calls, &[])))
    }

    fn draw(&mut self, f: &mut Frame, harnesses: (Harness, Harness)) {
        self.tall = band::fits(f.area());
        // The chat that was chosen, which may be further up than the one the
        // next line goes to.
        let open = self
            .target
            .or(Some(self.aim()))
            .and_then(|t| if let Target::Chat(id) = t { Some(id) } else { None });
        let chats = &self.app.chats;
        let area = self.map.draw(
            f,
            f.area(),
            &|id| chats.get(&id).map_or(Doing::Closed, |c| c.doing),
            open,
        );
        let area = self.stats.draw(f, area, crate::domain::clock::seconds());
        let width = usize::from(area.width);
        let asked = self.ask_lines(width);
        let (typed, row) = self.editor.lines(width.saturating_sub(6));
        let most = (area.height / 3).max(3);
        let height = u16::try_from(typed.len() + 2).unwrap_or(most).min(most);
        let millis = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        // In a very low window the text goes first.
        let working = self.working(millis, width).filter(|_| area.height > height + 5);
        let busy = u16::from(working.is_some());
        let ask_height = (asked.len() as u16).min(area.height.saturating_sub(height + 4 + busy));
        let [text, ask, work, input, foot] = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(ask_height),
            Constraint::Length(busy),
            Constraint::Length(height),
            Constraint::Length(1),
        ])
        .areas(area);
        if let Some(line) = working {
            f.render_widget(Paragraph::new(line), work);
        }
        if self.list.is_some() {
            self.draw_list(f, text);
        } else if self.reading() {
            self.draw_full(f, text);
        } else {
            self.app.draw_with_bar(f, text);
            if self.app.all_hidden() && !self.wrote {
                let last = Rect {
                    y: text.bottom().saturating_sub(1),
                    height: text.height.min(1),
                    ..text
                };
                f.render_widget(Paragraph::new(LAST).dark_gray(), last);
            }
        }
        // The answers are never the part that is cut off.
        let skip = asked.len().saturating_sub(usize::from(ask_height));
        self.ask_rows.clear();
        let mut lines = Vec::new();
        for (i, (line, hit)) in asked.into_iter().skip(skip).enumerate() {
            self.ask_rows.extend(hit.map(|h| (ask.y + i as u16, h)));
            lines.push(line);
        }
        f.render_widget(Paragraph::new(lines), ask);

        let room = usize::from(height.saturating_sub(2));
        let body: Vec<Line> = typed
            .into_iter()
            .enumerate()
            .skip((row + 1).saturating_sub(room))
            .take(room)
            .map(|(i, l)| Line::from(format!(" {} {l}", if i == 0 { ">" } else { " " })))
            .collect();
        let edge = if self.editor.focused {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default().dark_gray()
        };
        // A proposal has nothing to close.
        let closes = self
            .chat()
            .filter(|k| k.nitty.state() != State::Proposed)
            .map(|k| k.nitty.id);
        self.cross = closes.map(|id| {
            (
                Rect::new(input.right().saturating_sub(CROSS_WIDTH + 1), input.y, CROSS_WIDTH, 1),
                id,
            )
        });
        // On the lower edge; the cross stays on the upper one.
        let title: String = self.title(harnesses).chars().take(width.saturating_sub(4)).collect();
        let mut block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(edge)
            .title_bottom(title);
        if closes.is_some() {
            block = block.title_top(Line::from(CROSS).right_aligned());
        }
        f.render_widget(Paragraph::new(body).block(block), input);

        let below = match (self.list, &self.full) {
            (Some(top), _) => self.size.0.saturating_sub(top + self.size.1),
            (None, Some((_, top))) if self.reading() => self.size.0.saturating_sub(top + self.size.1),
            _ => self.app.below(),
        };
        let more = if below > 0 {
            format!(" ↓ {below} more lines ")
        } else {
            String::new()
        };
        let wide = more.chars().count() as u16;
        let mode = mode::name(self.mode.as_deref());
        let mode = Line::from(vec![
            Span::raw(" "),
            if mode == config::AUTO {
                mode.to_string().yellow()
            } else {
                mode.to_string().cyan()
            },
            " (alt+m)".dark_gray(),
        ]);
        let [left, middle, right] = Layout::horizontal([
            Constraint::Min(0),
            Constraint::Length(mode.width() as u16),
            Constraint::Length(wide),
        ])
        .areas(foot);
        f.render_widget(Paragraph::new(mode), middle);
        let told = self.told();
        let line = if told.is_empty() {
            Line::from("↵ send  alt+↵ new line").dark_gray()
        } else {
            Line::from(told.replace('\n', " ")).yellow()
        };
        f.render_widget(Paragraph::new(line), left);
        f.render_widget(Paragraph::new(more).yellow(), right);
    }
}

/// The kinds alt+g approves: only the new ones, if any is.
fn offered(a: &Ask) -> &[String] {
    if a.new_kinds.is_empty() { &a.kinds } else { &a.new_kinds }
}

/// `cargo test …, ls …`.
fn told_kinds(kinds: &[String]) -> String {
    kinds.iter().map(|k| format!("`{k} …`")).collect::<Vec<_>>().join(", ")
}

/// A permission in plain words, and what it is about on one line.
fn says(id: NittyId, a: &Ask) -> (String, &String) {
    match a.wants.as_str() {
        // An ask of an older build, or of an extension, has only a title.
        "" => (format!("! {id} asks: {}", a.title), &a.detail),
        wants => (format!("! {id} wants to {wants}. Allow it?"), &a.short),
    }
}

/// A line on its way: what was written, and what became of it.
type Way = Receiver<(String, Result<Sent>)>;

/// Judging may load the model, and starting takes a moment: not on the
/// thread that draws.
fn send(store: &Store, t: Target, text: String) -> Way {
    let (tx, rx) = mpsc::channel();
    let root = store.root.clone();
    std::thread::spawn(move || {
        let sent = Ctx::new(Store { root }).and_then(|ctx| submit::submit(&ctx, t, &text));
        let _ = tx.send((text, sent));
    });
    rx
}

/// Ending the process takes a moment: not on the thread that draws. What
/// came of it is told as for a close asked in the left pane.
fn close(store: &Store, id: NittyId) -> JoinHandle<()> {
    let root = store.root.clone();
    std::thread::spawn(move || {
        if let Ok(ctx) = Ctx::new(Store { root }) {
            submit::ask_close(&ctx, id);
        }
    })
}

pub fn run(ctx: &Ctx) -> Result<()> {
    let mut terminal = ratatui::init();
    let _ = execute!(
        std::io::stdout(),
        event::EnableMouseCapture,
        event::EnableBracketedPaste,
        event::EnableFocusChange
    );
    let result = event_loop(ctx, &mut terminal);
    let _ = execute!(
        std::io::stdout(),
        event::DisableMouseCapture,
        event::DisableBracketedPaste,
        event::DisableFocusChange
    );
    ratatui::restore();
    result
}

fn event_loop(ctx: &Ctx, terminal: &mut ratatui::DefaultTerminal) -> Result<()> {
    let default = ctx.default_harness().unwrap_or_default();
    let second = default.other();
    let draft = ctx.store.dir().join(compose::DRAFT);
    let mut home = Home {
        editor: Editor::new(&fs::read_to_string(&draft).unwrap_or_default(), default, false),
        ..Home::default()
    };
    home.app.follow = true;
    home.app.accordion = true;
    home.map.on = band::has_map(&ctx.store);
    home.stats.set_open(band::has_stats(&ctx.store));
    home.editor.focused = ctx.tmux.this_pane_active().unwrap_or(true);
    let mut reader = Reader::default();
    reader.commands = true;
    let mut told: Option<Target> = None;
    let mut loaded: Option<Instant> = None;
    let mut way: Option<Way> = None;
    let mut closing: Option<JoinHandle<()>> = None;
    let mut heard = home_pane::last_told(&ctx.store).map(|t| t.0);
    // A pane that starts over goes on with the start it finds.
    let start = || target::started(&ctx.store).map(|s| s.at);
    let mut began = start();
    loop {
        let at = start();
        if at != began {
            began = at;
            home.begin();
            // Read again below, as if just chosen here.
            (told, loaded) = (home.target, None);
        }
        // Before the target, which a close writes first.
        let news = home_pane::last_told(&ctx.store).filter(|t| Some(&t.0) != heard.as_ref());
        let now = target::target(&ctx.store);
        let moved = now != told;
        // Chosen here: it is in its place already.
        let here = now == home.target;
        if moved {
            told = now;
            home.target = now;
        }
        if moved || news.is_some() || loaded.is_none_or(|t| t.elapsed() >= REFRESH) {
            // A failed read shows the last one; the next may succeed.
            let _ = home.load(ctx, &mut reader);
            loaded = Some(Instant::now());
        } else {
            home.poll(false);
        }
        home.readings = monitor::load(&ctx.store);
        if moved
            && !here
            && let Some(t) = now
        {
            home.set(t);
        }
        if let Some((at, told)) = news {
            heard = Some(at);
            home.reported(told, Instant::now());
        }
        if let Some((text, sent)) = way.as_ref().and_then(|w| w.try_recv().ok()) {
            way = None;
            home.sending = false;
            loaded = None;
            home.cut = matches!(sent, Ok(Sent::Cut)).then(Instant::now);
            home.status = match sent {
                Ok(Sent::Here | Sent::New(_) | Sent::Cut | Sent::Feedback) => String::new(),
                Ok(Sent::Split) => "several subjects: each opens a chat; alt+shift+s keeps one chat".into(),
                Ok(Sent::Budget) => "over budget: a handoff first, then a new chat; alt+shift+s keeps it here".into(),
                Ok(Sent::Screen(id)) => format!("{id} has its own screen; the line is typed there"),
                Err(e) => {
                    // Not lost: back in the input, before what was typed since.
                    home.editor.restore(&text);
                    format!("{e:#}")
                }
            };
        }
        home.follow_band(&ctx.store);
        terminal.draw(|f| home.draw(f, (default, second)))?;
        let before = home.editor.text();
        let mut wait = TICK;
        while event::poll(wait)? {
            wait = Duration::ZERO;
            let act = match event::read()? {
                Event::Key(k) => home.key(k, Instant::now()),
                Event::Paste(s) => {
                    home.editor.insert(&s);
                    Act::None
                }
                Event::FocusGained => {
                    home.editor.focused = true;
                    Act::None
                }
                Event::FocusLost => {
                    home.editor.focused = false;
                    Act::None
                }
                Event::Mouse(m) => home.mouse(m, Instant::now()),
                _ => Act::None,
            };
            let chosen = if let Act::Aim(id) | Act::Open(id) | Act::Step(id) = act {
                Some(id)
            } else {
                None
            };
            let done = match act {
                Act::None => Ok(()),
                Act::Send(text) => {
                    home.sent();
                    way = Some(send(&ctx.store, home.aim(), text));
                    // The left pane follows; a stay is for the chat shown.
                    match home.aim() {
                        t @ Target::Chat(id) => ctx.store.opened(id).map_err(anyhow::Error::from).and_then(|()| {
                            if target::target(&ctx.store) == Some(t) {
                                Ok(())
                            } else {
                                target::set_target(&ctx.store, t)
                            }
                        }),
                        Target::New { .. } => Ok(()),
                    }
                }
                Act::Tell(all) => home.tell(&all),
                // Approved for good or not, this one was allowed.
                Act::Approve(kinds, id, r) => {
                    let saved = approve::add(&ctx.store, &kinds);
                    home.tell(&[(id, r)]).and(saved)
                }
                // A chat with a screen of its own is shown there.
                Act::Aim(id) => run::show(ctx, id, true).map(drop),
                Act::Open(id) => ctx
                    .store
                    .opened(id)
                    .map_err(anyhow::Error::from)
                    .and_then(|()| run::show(ctx, id, true))
                    .map(drop),
                Act::Step(id) => run::show(ctx, id, false).map(drop),
                Act::Mode => mode::toggle(ctx).and_then(|says| {
                    home.status = says;
                    home.mode = ctx.launch_settings()?.permission_mode;
                    Ok(())
                }),
                Act::Map => band::toggle_map(&ctx.store).map(|_| home.follow_band(&ctx.store)),
                Act::Close(id) => {
                    if closing.as_ref().is_none_or(JoinHandle::is_finished) {
                        closing = Some(close(&ctx.store, id));
                    }
                    Ok(())
                }
            };
            if let Err(e) = done {
                home.status = format!("{e:#}");
            }
            // Shown in its own screen, or not at all: the input stays with
            // the target both panes know.
            if chosen.is_some_and(|id| target::target(&ctx.store) != Some(Target::Chat(id))) {
                home.target = told;
            }
        }
        if home.editor.text() != before {
            let _ = fs::write(&draft, home.editor.text());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::nitty::Session;
    use crate::domain::turn;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn home(live: Live) -> (Home, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        store.create(None, "Parsers", "about parsers").unwrap();
        let n = store
            .start(NittyId(1), Session::on(Harness::Claude, "S".parse().unwrap()))
            .unwrap();
        let base = Rc::new(turn::turns(&n, Vec::new()));
        let doing = if live.busy { Doing::Running } else { Doing::Waiting };
        let mut h = Home {
            editor: Editor::new("", Harness::Claude, false),
            ..Home::default()
        };
        h.app.follow = true;
        h.app.accordion = true;
        h.app
            .chats
            .insert(NittyId(1), Chat::of(&n, &[], &Topics::default(), doing));
        h.app.turns.insert(NittyId(1), overlay(&n, &base, &live));
        h.known.insert(
            NittyId(1),
            Known {
                nitty: n,
                base,
                driven: true,
                screen: false,
                asking: false,
                waiting: false,
                question: false,
                live: Some(live),
                stamp: None,
            },
        );
        // Lays out.
        screen(&mut h);
        h.poll(true);
        (h, dir)
    }

    fn screen(h: &mut Home) -> String {
        let mut term = Terminal::new(TestBackend::new(70, 24)).unwrap();
        term.draw(|f| h.draw(f, (Harness::Claude, Harness::Pi))).unwrap();
        let b = term.backend().buffer();
        (0..24)
            .map(|y| {
                (0..70)
                    .map(|x| b[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
                    + "\n"
            })
            .collect()
    }

    fn tell(id: NittyId, r: Request) -> Act {
        Act::Tell(vec![(id, r)])
    }

    fn press(h: &mut Home, c: char, m: KeyModifiers) -> Act {
        h.key(KeyEvent::new(KeyCode::Char(c), m), Instant::now() + SEEN)
    }

    fn turn(entries: Vec<Entry>) -> Option<drive::LiveTurn> {
        Some(drive::LiveTurn {
            at: Some(Timestamp::now()),
            prompt: "about parsers".into(),
            entries,
        })
    }

    #[test]
    fn a_running_turn_is_shown_as_it_is_written() {
        let (mut h, _d) = home(Live {
            busy: true,
            turn: turn(vec![Entry::Assistant("They par".into())]),
            ..Live::default()
        });
        let s = screen(&mut h);
        assert!(
            s.contains("1 · new chat") && s.contains("› about parsers") && s.contains("They par"),
            "{s}"
        );
        assert_eq!(s.matches("› about parsers").count(), 1, "{s}");
        assert!(s.contains("→ Parsers · claude · running, esc interrupts"), "{s}");
        assert_eq!(
            h.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), Instant::now()),
            tell(NittyId(1), Request::Interrupt)
        );
    }

    #[test]
    fn background_jobs_have_a_moving_line_and_come_after_asks_and_turns() {
        let job = |name: &str, since| driver::Job {
            name: name.into(),
            since,
            shell: true,
        };
        let (mut h, _d) = home(Live {
            jobs: vec![job("Run the tests", 1_000)],
            ..Live::default()
        });
        let at = |h: &Home, ms: u128| h.working(1_000_000 + ms, 100).unwrap();
        assert_eq!(
            at(&h, 250_000).to_string().chars().skip(2).collect::<String>(),
            "In background: Run the tests · 4m 10s"
        );
        assert_ne!(at(&h, 250_000), at(&h, 250_100));
        assert!(at(&h, 251_000).to_string().ends_with("4m 11s"));
        assert!(screen(&mut h).contains("In background: Run the tests · "));
        let k = h.known.get_mut(&NittyId(1)).unwrap();
        // The last reply ended with a question: the jobs still come first.
        (k.waiting, k.question) = (true, true);
        assert_eq!(k.doing(), Doing::Background);
        k.live.as_mut().unwrap().busy = true;
        assert_eq!(k.doing(), Doing::Running);
        k.live.as_mut().unwrap().asks.push(Ask::default());
        assert_eq!(k.doing(), Doing::Asks);
        let live = k.live.as_mut().unwrap();
        (live.busy, live.asks) = (false, Vec::new());
        live.jobs = vec![job(&"long ".repeat(20), 1_000), job("b", 2_000)];
        assert!(at(&h, 5_000).to_string().ends_with("… +1 · 5s"), "{}", at(&h, 5_000));
        let k = h.known.get_mut(&NittyId(1)).unwrap();
        k.live.as_mut().unwrap().jobs.clear();
        assert_eq!(k.doing(), Doing::Waiting);
        // What a process that was killed left behind.
        k.live.as_mut().unwrap().jobs = vec![job("a", 1)];
        k.driven = false;
        assert_eq!(k.doing(), Doing::Ended);
    }

    #[test]
    fn a_running_turn_has_a_moving_line_above_the_input() {
        let since = Timestamp::at("2026-12-23T10:00:00Z");
        let live = Live {
            busy: true,
            since: Some(since),
            turn: turn(vec![Entry::Tool("a".into()), Entry::Tool("b".into())]),
            ..Live::default()
        };
        let (mut h, _d) = home(live);
        let start = u128::from(since.millis());
        let at = |h: &Home, ms: u128| h.working(start + ms, 100).unwrap();
        let line = at(&h, 65_000).to_string();
        assert!(line.ends_with("… 1m 05s · 2 tool calls"), "{line}");
        // The star moves, the light too, the word stays.
        let (a, b) = (at(&h, 65_000), at(&h, 65_100));
        assert_ne!(a.spans[0], b.spans[0]);
        assert_ne!(a.spans, at(&h, 66_000).spans, "same star, the light elsewhere");
        assert_eq!(
            a.to_string().chars().skip(1).collect::<String>(),
            b.to_string().chars().skip(1).collect::<String>()
        );
        let s = screen(&mut h);
        let rows: Vec<&str> = s.lines().collect();
        let row = rows
            .iter()
            .position(|l| l.contains("tool calls") && l.contains('…'))
            .expect("the line");
        assert!(rows[row + 1].starts_with('╭'), "{s}");

        // What moves now is at its end, and with nothing moving it rests.
        let mut now = monitor::Reading {
            sent: 41_000,
            received: 840,
            ..Default::default()
        };
        h.readings.insert(NittyId(1), now.clone());
        let line = at(&h, 65_000).to_string();
        assert!(line.ends_with("· model  ↑ 41 KB  ↓ 840 B/s"), "{line}");
        assert_ne!(at(&h, 65_000), at(&h, 65_100));
        now.still = 14_000;
        h.readings.insert(NittyId(1), now);
        assert!(at(&h, 65_000).to_string().ends_with(" · model  quiet 14 s"));
        assert_eq!(at(&h, 65_000), at(&h, 65_100));
        let live = h.known.get_mut(&NittyId(1)).unwrap().live.as_mut().unwrap();
        live.calls = vec![driver::Call {
            id: "a".into(),
            name: format!("Bash: {}", "long ".repeat(20)),
            since: (start / 1000) as u64,
        }];
        let line = at(&h, 65_000);
        assert!(line.to_string().ends_with("… · 1m 05s · idle"), "{line}");
        assert!(line.width() <= 100);

        let k = h.known.get_mut(&NittyId(1)).unwrap().live.as_mut().unwrap();
        k.busy = false;
        assert_eq!(h.working(start, 100), None);
        h.sending = true;
        assert!(h.working(start, 100).unwrap().to_string().contains("Sending…"));
        assert_eq!(
            [
                crate::domain::clock::lasted(9),
                crate::domain::clock::lasted(60),
                crate::domain::clock::lasted(7_380)
            ],
            ["9s", "1m 00s", "2h 03m"]
        );
    }

    #[test]
    fn the_transcript_wins_once_it_has_more() {
        let (h, _d) = home(Live::default());
        let n = &h.known[&NittyId(1)].nitty;
        let t = |at: u64, k: usize| Turn {
            at: Some(Timestamp::minute(at)),
            prompt: "p".into(),
            entries: vec![Entry::Tool("t".into()); k],
        };
        let live = |k: usize| Live {
            turn: Some(drive::LiveTurn {
                at: Some(Timestamp::minute(5)),
                prompt: "p".into(),
                entries: vec![Entry::Tool("l".into()); k],
            }),
            ..Live::default()
        };
        let shape = |base: Vec<Turn>, k| {
            overlay(n, &Rc::new(base), &live(k))
                .iter()
                .map(|t| t.entries.len())
                .collect::<Vec<_>>()
        };
        assert_eq!(shape(vec![t(1, 2)], 1), [2, 1], "not in the transcript yet");
        assert_eq!(shape(vec![t(1, 2), t(6, 1)], 3), [2, 3]);
        assert_eq!(shape(vec![t(1, 2), t(6, 4)], 3), [2, 4]);
        let mut asked = live(3);
        asked.turn.as_mut().unwrap().prompt = crate::domain::prompt::handoff_prompt(std::path::Path::new("/h"));
        assert_eq!(
            overlay(n, &Rc::new(vec![t(1, 2)]), &asked).len(),
            1,
            "n8s's own prompt is no turn of the user"
        );
    }

    #[test]
    fn a_permission_needs_an_alt_key_and_shows_all_it_would_do() {
        let ask = Ask {
            kinds: vec!["rm".into()],
            ..bash("rm -r build")
        };
        let (mut h, _d) = home(Live {
            busy: true,
            turn: turn(Vec::new()),
            asks: vec![ask],
            ..Live::default()
        });
        let s = screen(&mut h);
        assert!(s.contains("! 1 wants to run a command. Allow it?\n  Clean\n  $ rm -r build\n  alt+y") && s.contains("alt+a  yes to all in 1, until its turn ends\n  alt+g  yes to `rm …` in every chat, from now on\n  alt+n  no"), "{s}");
        assert_eq!(press(&mut h, 'y', KeyModifiers::NONE), Act::None);
        assert_eq!(h.editor.text(), "y", "a typed letter is text");
        let soon = h.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::ALT), Instant::now());
        assert_eq!(soon, Act::None, "not read yet");
        assert_eq!(
            press(&mut h, 'y', KeyModifiers::ALT),
            tell(
                NittyId(1),
                Request::Answer {
                    id: "R".into(),
                    answer: Answer::Allow
                }
            )
        );
        assert_eq!(press(&mut h, 'y', KeyModifiers::ALT), Act::None, "answered once");
    }

    #[test]
    fn alt_m_switches_the_mode_which_is_always_shown() {
        let (mut h, _d) = home(Live::default());
        let foot = |h: &mut Home| screen(h).lines().last().unwrap().to_string();
        assert!(foot(&mut h).ends_with(" asks (alt+m)"), "{}", foot(&mut h));
        h.mode = Some("auto".into());
        assert!(foot(&mut h).ends_with(" auto (alt+m)"));
        h.status = "something long to tell the user, which is more than what fits on it".into();
        assert!(foot(&mut h).ends_with(" auto (alt+m)"), "beside what is told");
        assert_eq!(press(&mut h, 'm', KeyModifiers::ALT), Act::Mode);
        assert_eq!(press(&mut h, 'm', KeyModifiers::NONE), Act::None);
        assert_eq!(h.editor.text(), "m", "a typed letter is text");
    }

    fn bash(command: &str) -> Ask {
        Ask {
            id: "R".into(),
            title: "Bash: Clean".into(),
            wants: "run a command".into(),
            about: "Clean".into(),
            short: format!("$ {command}"),
            detail: command.into(),
            ..Ask::default()
        }
    }

    fn asking(ask: Ask) -> (Home, tempfile::TempDir) {
        home(Live {
            busy: true,
            turn: turn(Vec::new()),
            asks: vec![ask],
            ..Live::default()
        })
    }

    fn mouse(h: &mut Home, kind: MouseEventKind, row: usize) -> Act {
        h.mouse(
            MouseEvent {
                kind,
                column: 5,
                row: row as u16,
                modifiers: KeyModifiers::NONE,
            },
            Instant::now() + SEEN,
        )
    }

    #[test]
    fn a_long_command_is_cut_says_so_and_opens_with_alt_v() {
        let command: String = (1..=60).map(|i| format!("echo step-{i}\n")).collect();
        let (mut h, _d) = asking(bash(&command));
        let s = screen(&mut h);
        assert!(
            s.contains("  $ echo step-1 ⏎ echo step-2") && s.contains("… (alt+v shows all)\n  alt+y"),
            "{s}"
        );
        assert!(s.contains("! waits for your answer: run a command · Clean"), "{s}");
        assert_eq!(s.matches("step-1 ").count(), 1, "not in the timeline: {s}");

        assert_eq!(press(&mut h, 'v', KeyModifiers::ALT), Act::None);
        let s = screen(&mut h);
        assert!(
            s.contains("all that 1 asks for") && s.contains("\necho step-2\n") && s.contains("(alt+v closes)"),
            "{s}"
        );
        assert!(
            s.contains("alt+y  yes, this time") && s.contains("alt+n  no") && s.contains("more lines"),
            "{s}"
        );
        for _ in 0..60 {
            h.key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE), Instant::now());
        }
        let s = screen(&mut h);
        assert!(s.contains("\necho step-60\n") && !s.contains("more lines"), "{s}");
        assert_eq!(
            h.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::ALT), Instant::now()),
            Act::None,
            "the guard holds while it is open"
        );
        press(&mut h, 'v', KeyModifiers::ALT);
        assert!(screen(&mut h).contains("› about parsers"));

        // The same with the mouse, and esc closes it before it cuts the turn.
        let row = |s: &str, what: &str| s.lines().position(|l| l.contains(what)).unwrap();
        let s = screen(&mut h);
        mouse(
            &mut h,
            MouseEventKind::Down(MouseButton::Left),
            row(&s, "alt+v shows all"),
        );
        screen(&mut h);
        mouse(&mut h, MouseEventKind::ScrollDown, 0);
        let s = screen(&mut h);
        assert!(s.contains("\necho step-4\n") && !s.contains("\necho step-3\n"), "{s}");
        assert_eq!(
            h.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), Instant::now()),
            Act::None
        );
        assert!(screen(&mut h).contains("(alt+v shows all)"));
        press(&mut h, 'v', KeyModifiers::ALT);
        let s = screen(&mut h);
        let act = mouse(&mut h, MouseEventKind::Down(MouseButton::Left), row(&s, "alt+n  no"));
        assert_eq!(
            act,
            tell(
                NittyId(1),
                Request::Answer {
                    id: "R".into(),
                    answer: Answer::Deny
                }
            )
        );
        assert!(!h.reading(), "closed with its ask");
    }

    #[test]
    fn a_short_command_is_whole_and_an_edit_names_its_file() {
        let (mut h, _d) = asking(bash("ls\nrm b"));
        let s = screen(&mut h);
        assert!(s.contains("  $ ls ⏎ rm b\n") && !s.contains("alt+v"), "{s}");
        let edit = Ask {
            wants: "edit /a/b.rs".into(),
            about: String::new(),
            short: "- x\n+ z\n".into(),
            detail: "/a/b.rs\n- x\n+ z\n".into(),
            ..bash("")
        };
        let (mut h, _d) = asking(edit);
        let s = screen(&mut h);
        assert!(
            s.contains("! 1 wants to edit /a/b.rs. Allow it?\n  - x ⏎ + z\n  alt+y"),
            "{s}"
        );
        assert!(s.contains("waits for your answer: edit /a/b.rs\n"), "{s}");
    }

    #[test]
    fn an_ask_of_an_older_build_shows_its_title() {
        let old: Ask = serde_json::from_str(r#"{"id":"R","title":"Bash: Clean","detail":"rm -r build"}"#).unwrap();
        let (mut h, _d) = asking(old);
        let s = screen(&mut h);
        assert!(s.contains("! 1 asks: Bash: Clean\n  rm -r build\n  alt+y"), "{s}");
    }

    #[test]
    fn what_would_be_done_hides_nothing() {
        assert_eq!(one_line("12345", 5, "!"), "12345");
        assert_eq!(one_line("123456", 5, "!"), "123…!");
        assert_eq!(one_line("日本語", 5, "!"), "日…!", "by columns");
        assert_eq!(one_line("a\r\u{202e}b", 9, ""), "a␍�b");
        assert_eq!(whole("ab  cd\nabcdefgh", 5), ["ab  ", "cd", "abcde", "fgh"]);
        assert_eq!(whole("日本語", 4), ["日本", "語"]);
        let long = Ask {
            about: "word ".repeat(60),
            ..bash("ls")
        };
        let (mut h, _d) = asking(long);
        let s = screen(&mut h);
        assert!(s.contains("word…\n  $ ls\n"), "{s}");
    }

    #[test]
    fn questions_are_answered_one_after_the_other() {
        let q = |t: &str| driver::Question {
            text: t.into(),
            options: vec![("Tea".into(), "hot".into()), ("Coffee".into(), "strong".into())],
        };
        let ask = Ask {
            id: "Q".into(),
            title: "a question".into(),
            questions: vec![q("Drink?"), q("Again?")],
            ..Ask::default()
        };
        let (mut h, _d) = home(Live {
            busy: true,
            turn: turn(Vec::new()),
            asks: vec![ask],
            ..Live::default()
        });
        assert!(screen(&mut h).contains("alt+2  Coffee: strong"));
        assert_eq!(press(&mut h, '2', KeyModifiers::ALT), Act::None);
        assert!(screen(&mut h).contains("(2/2): Again?"));
        h.editor.insert("water");
        let act = h.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), Instant::now() + SEEN);
        assert_eq!(
            act,
            tell(
                NittyId(1),
                Request::Answer {
                    id: "Q".into(),
                    answer: Answer::Replies(vec!["Coffee".into(), "water".into()])
                }
            )
        );
    }

    #[test]
    fn a_new_chat_names_its_harness_and_a_chat_its_state() {
        let (mut h, _d) = home(Live {
            queue: ["and then".to_string()].into(),
            note: "gone".into(),
            ..Live::default()
        });
        let s = screen(&mut h);
        assert!(s.contains("gone (not sent yet: and then)"), "{s}");
        h.set(Target::New { other: false });
        assert!(screen(&mut h).contains("→ new chat · claude"));
        press(&mut h, 'h', KeyModifiers::ALT);
        assert!(screen(&mut h).contains("→ new chat · pi"));
        h.editor.insert("hello");
        let act = h.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), Instant::now());
        assert_eq!((act, h.editor.text()), (Act::Send("hello".into()), String::new()));
    }

    fn close(h: &mut Home, id: NittyId) {
        let nitty = &mut h.known.get_mut(&id).unwrap().nitty;
        *nitty = nitty.clone().close().unwrap();
    }

    /// Chats 2 and 3 beside [`home`]'s 1, in the order 1, 2, 3.
    fn three(live: Live) -> (Home, tempfile::TempDir) {
        let (mut h, d) = home(live);
        let store = Store {
            root: d.path().to_path_buf(),
        };
        for id in [2, 3] {
            store
                .create(None, &format!("Chat {id}"), &format!("prompt {id}"))
                .unwrap();
            let n = store
                .start(NittyId(id), Session::on(Harness::Claude, "S".parse().unwrap()))
                .unwrap();
            let base = Rc::new(vec![Turn {
                at: Some(Timestamp::at(&format!("210{id}-01-01T00:00:00Z"))),
                prompt: format!("prompt {id}"),
                entries: vec![Entry::Assistant(format!("reply {id}"))],
            }]);
            h.app
                .chats
                .insert(NittyId(id), Chat::of(&n, &[], &Topics::default(), Doing::Waiting));
            h.known.insert(
                NittyId(id),
                Known {
                    nitty: n,
                    base,
                    driven: true,
                    screen: false,
                    asking: false,
                    waiting: true,
                    question: id == 2,
                    live: Some(Live::default()),
                    stamp: None,
                },
            );
        }
        // Before any real time: 1, 2, 3.
        h.app.opened = (1..=3).map(|id| (NittyId(id), Timestamp::minute(id.into()))).collect();
        h.app.open.clear();
        h.poll(true);
        (h, d)
    }

    fn arrow(h: &mut Home, code: KeyCode, m: KeyModifiers) -> Act {
        h.key(KeyEvent::new(code, m), Instant::now())
    }

    #[test]
    fn a_sent_line_or_a_chosen_chat_folds_the_others() {
        let (mut h, _d) = three(Live {
            busy: true,
            turn: turn(vec![Entry::Assistant("They parse".into())]),
            ..Live::default()
        });
        let s = screen(&mut h);
        assert!(
            s.contains("● 1 · about parsers") && s.contains("running") && s.contains("◆ 2 · prompt 2"),
            "{s}"
        );
        assert!(
            s.contains("3 · new chat") && s.contains("reply 3"),
            "the last one is where the input writes: {s}"
        );
        h.set(Target::Chat(NittyId(2)));
        assert_eq!(h.app.open, [NittyId(2)].into(), "one at a time");
        h.sent();
        assert_eq!(h.app.open, [NittyId(2)].into());
        h.set(Target::Chat(NittyId(3)));
        assert_eq!(
            h.app.open,
            [NittyId(3)].into(),
            "another conversation, chosen after a line"
        );
        // A new prompt has no block yet.
        h.set(Target::New { other: false });
        h.sent();
        h.poll(true);
        assert!(h.app.open.is_empty() && screen(&mut h).contains("✓ 3 · prompt 3"));
    }

    #[test]
    fn a_cross_on_the_box_and_on_open_headings_closes() {
        let (mut h, _d) = three(Live::default());
        h.set(Target::Chat(NittyId(2)));
        h.app.unfold(NittyId(3));
        let s = screen(&mut h);
        let at = |s: &str| -> Vec<(u16, u16)> {
            s.lines()
                .enumerate()
                .filter_map(|(y, l)| Some((l.chars().position(|c| c == '✕')? as u16, y as u16)))
                .collect()
        };
        // The headings of 2 and 3, and the box; 1 is folded.
        let all = at(&s);
        assert_eq!(
            all.iter().map(|&(x, y)| h.cross(x, y)).collect::<Vec<_>>(),
            [Some(NittyId(2)), Some(NittyId(3)), Some(NittyId(2))],
            "{s}"
        );
        let (_, y) = all[1];
        assert_eq!(
            (h.cross(5, y), h.click(y)),
            (None, Act::Aim(NittyId(3))),
            "elsewhere, a heading still aims the input"
        );

        // 3 closed: its line, and a new prompt, whose box has no ✕.
        close(&mut h, NittyId(3));
        h.set(Target::New { other: false });
        h.poll(true);
        h.reported(Told::Closed(NittyId(3)), Instant::now());
        h.poll(true);
        let s = screen(&mut h);
        assert_eq!(h.aim(), Target::New { other: false });
        assert!(
            s.contains("  3 · prompt 3") && !s.contains("reply 3") && s.contains("3 closed"),
            "{s}"
        );
        assert_eq!(at(&s).len(), 0, "none is open: 2 folded at the click on 3: {s}");
        // The next key takes the report off.
        press(&mut h, 'a', KeyModifiers::NONE);
        assert!(screen(&mut h).contains("↵ send  alt+↵ new line"));
        // Aimed at again, it opens and can be written in.
        h.set(Target::Chat(NittyId(3)));
        assert!(screen(&mut h).contains("closed, writing reopens it"));
        // "Again" goes away when it would no longer cut the turn.
        h.reported(Told::Running(NittyId(1)), Instant::now());
        assert!(screen(&mut h).contains("1: a turn is running: again to cut it and close"));
        h.report = Instant::now()
            .checked_sub(CONFIRM)
            .map(|t| (Told::Running(NittyId(1)), t));
        assert!(!screen(&mut h).contains("again to cut"));
    }

    /// [`three`], where 2 is under 1 and 3 under 2.
    fn talk(live: Live) -> (Home, tempfile::TempDir) {
        let (mut h, d) = three(live);
        for id in [2, 3] {
            h.known.get_mut(&NittyId(id)).unwrap().nitty.ancestors = (1..id).map(NittyId).collect();
        }
        h.app.flows = Flows::new(h.known.values().map(|k| &k.nitty));
        h.poll(true);
        (h, d)
    }

    #[test]
    fn a_line_goes_to_the_latest_chat_whichever_was_chosen() {
        let (mut h, _d) = talk(Live::default());
        let s = screen(&mut h);
        assert_eq!(s.matches("new chat").count(), 1, "one heading: {s}");
        assert!(
            ["› prompt 2", "reply 2", "› prompt 3", "reply 3"]
                .iter()
                .all(|t| s.contains(t)),
            "{s}"
        );
        h.set(Target::Chat(NittyId(1)));
        assert!(screen(&mut h).contains("→ Chat 3"));
        h.editor.insert("go on");
        assert_eq!(
            h.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), Instant::now()),
            Act::Send("go on".into())
        );
        h.sent();
        assert_eq!(
            (h.target, h.app.open.clone()),
            (Some(Target::Chat(NittyId(3))), [NittyId(3)].into())
        );
        // The hint of a cut, for as long as the line waits.
        h.sending = false;
        h.cut = Some(Instant::now());
        assert!(screen(&mut h).contains(CUT));
        h.cut = Instant::now().checked_sub(WAIT);
        let s = screen(&mut h);
        assert!(!s.contains("new context") && s.contains("↵ send"), "{s}");
        // One of it closed: the rest goes on.
        close(&mut h, NittyId(1));
        h.reported(Told::Closed(NittyId(1)), Instant::now());
        assert_eq!(h.app.open, [NittyId(3)].into());
    }

    #[test]
    fn a_sibling_made_elsewhere_does_not_take_the_next_line() {
        let (mut h, _d) = talk(Live::default());
        // 2 and 3 are both under 1; the last line was in 2.
        let wrote = |h: &mut Home, id, at| {
            let file = h.known[&NittyId(id)].nitty.file(crate::domain::nitty::WROTE);
            fs::write(file, u64::to_string(&at)).unwrap();
            h.app.set_flows(Flows::new(h.known.values().map(|k| &k.nitty)));
        };
        h.known.get_mut(&NittyId(3)).unwrap().nitty.ancestors = vec![NittyId(1)];
        wrote(&mut h, 2, u64::MAX - 2);
        h.set(Target::Chat(NittyId(1)));
        assert_eq!(h.aim(), Target::Chat(NittyId(2)));
        wrote(&mut h, 3, u64::MAX - 1);
        h.pin();
        assert_eq!(h.app.flows.of(NittyId(1)), NittyId(3));
        assert_eq!(h.aim(), Target::Chat(NittyId(2)));
        // Chosen again, it is the latest.
        h.set(Target::Chat(NittyId(1)));
        assert_eq!(h.aim(), Target::Chat(NittyId(3)));
        // Written in itself, it goes on by itself.
        wrote(&mut h, 1, u64::MAX);
        assert_eq!(h.aim(), Target::Chat(NittyId(1)));
    }

    #[test]
    fn an_older_chats_question_can_be_answered_by_typing() {
        let q = driver::Question {
            text: "Drink?".into(),
            options: Vec::new(),
        };
        let ask = Ask {
            id: "Q".into(),
            title: "a question".into(),
            questions: vec![q],
            ..Ask::default()
        };
        let (mut h, _d) = talk(Live {
            busy: true,
            turn: turn(Vec::new()),
            asks: vec![ask],
            ..Live::default()
        });
        let s = screen(&mut h);
        assert!(s.contains("! 1 asks (1/1): Drink?") && s.contains("→ Chat 3"), "{s}");
        let y = s.lines().position(|l| l.contains("click here to type")).unwrap();
        assert_eq!(
            mouse(&mut h, MouseEventKind::Down(MouseButton::Left), y),
            Act::Open(NittyId(1))
        );
        assert!(screen(&mut h).contains("→ your answer to 1's question · Parsers"));
        h.editor.insert("water");
        let act = h.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), Instant::now() + SEEN);
        assert_eq!(
            act,
            tell(
                NittyId(1),
                Request::Answer {
                    id: "Q".into(),
                    answer: Answer::Replies(vec!["water".into()])
                }
            )
        );
        assert!(screen(&mut h).contains("→ Chat 3"), "then the end again");
        // Folded, a click goes to what waits.
        h.answered.clear();
        h.app.fold_all_but(None);
        let s = screen(&mut h);
        let y = s.lines().position(|l| l.starts_with("! 3 · prompt 3")).expect(&s);
        assert_eq!(h.click(y as u16), Act::Open(NittyId(1)));
    }

    #[test]
    fn a_folded_chat_says_that_it_waits_for_an_answer() {
        let ask = bash("rm -r build");
        let (mut h, _d) = three(Live {
            busy: true,
            turn: turn(Vec::new()),
            asks: vec![ask],
            ..Live::default()
        });
        let s = screen(&mut h);
        let y = s
            .lines()
            .position(|l| l.starts_with("! 1 · about parsers") && l.trim_end().ends_with("waits for your answer"))
            .expect(&s);
        assert_eq!(h.click(y as u16), Act::Open(NittyId(1)));
        let s = screen(&mut h);
        assert!(
            s.contains("! 1 wants to run a command") && !s.contains("reply 3"),
            "open alone, with its answers under the timeline: {s}"
        );
    }

    /// [`three`], where 1 to 3 run and ask, in the order 2, 3, 1.
    fn asking_three(asks: [Ask; 3]) -> (Home, tempfile::TempDir) {
        let (mut h, d) = three(Live::default());
        for ((id, at), ask) in [(1, 3), (2, 1), (3, 2)].into_iter().zip(asks) {
            let live = Live {
                busy: true,
                turn: turn(Vec::new()),
                asks: vec![Ask {
                    at: Some(Timestamp::minute(at)),
                    ..ask
                }],
                ..Live::default()
            };
            h.known.get_mut(&NittyId(id)).unwrap().live = Some(live);
        }
        h.poll(true);
        (h, d)
    }

    fn allow(id: NittyId) -> (NittyId, Request) {
        (
            id,
            Request::Answer {
                id: "R".into(),
                answer: Answer::Allow,
            },
        )
    }

    #[test]
    fn one_queue_for_all_chats_the_oldest_first() {
        let (mut h, _d) = asking_three([bash("one"), bash("two"), bash("three")]);
        h.set(Target::New { other: false });
        h.editor.insert("a draft");
        let s = screen(&mut h);
        assert!(
            s.contains("! 2 wants to run a command")
                && s.contains("3 wait for an answer; alt+l lists them")
                && s.contains("$ two"),
            "{s}"
        );
        // The same id in every chat: the answer goes to the one that asked.
        let t = Instant::now() + SEEN;
        let key = |h: &mut Home, c, at| h.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT), at);
        assert_eq!(key(&mut h, 'y', t), Act::Tell(vec![allow(NittyId(2))]));
        let s = screen(&mut h);
        assert!(
            s.contains("! 3 wants to run a command") && s.contains("$ three") && s.contains("2 wait"),
            "{s}"
        );
        assert_eq!(key(&mut h, 'y', t), Act::None, "a second press was for the one before");
        assert_eq!(
            key(&mut h, 'n', t + SEEN),
            tell(
                NittyId(3),
                Request::Answer {
                    id: "R".into(),
                    answer: Answer::Deny
                }
            )
        );
        assert!(screen(&mut h).contains("! 1 wants") && !screen(&mut h).contains("alt+l"));
        assert_eq!(
            (h.aim(), h.editor.text()),
            (Target::New { other: false }, "a draft".into()),
            "neither moves"
        );
        assert_eq!(key(&mut h, 'y', t + SEEN * 2), Act::Tell(vec![allow(NittyId(1))]));
        assert!(h.ask().is_none() && !screen(&mut h).contains("Allow it?"));
        // Taken off by the driver, the same id may be asked again.
        for on in [false, true] {
            h.known.get_mut(&NittyId(2)).unwrap().live.as_mut().unwrap().asks =
                if on { vec![bash("again")] } else { Vec::new() };
            h.poll(true);
        }
        assert!(screen(&mut h).contains("$ again"));
    }

    #[test]
    fn the_list_shows_all_that_waits_and_a_click_picks_one() {
        let (mut h, _d) = asking_three([bash("one"), bash("two"), bash("three")]);
        assert_eq!(press(&mut h, 'l', KeyModifiers::ALT), Act::None);
        let s = screen(&mut h);
        assert!(
            s.contains("── 3 wait for an answer") && s.contains("$ one") && s.contains("$ three"),
            "{s}"
        );
        let y = s.lines().position(|l| l.contains("$ one")).unwrap();
        assert_eq!(mouse(&mut h, MouseEventKind::Down(MouseButton::Left), y), Act::None);
        let s = screen(&mut h);
        assert!(
            s.contains("! 1 wants") && !s.contains("── 3 wait") && s.contains("$ one"),
            "{s}"
        );
        press(&mut h, 'l', KeyModifiers::ALT);
        h.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), Instant::now());
        assert!(h.list.is_none());
    }

    #[test]
    fn auto_yes_for_one_chat_or_for_all_that_run() {
        let push = Ask {
            always_asked: Some("git push".into()),
            ..bash("git push")
        };
        let (mut h, _d) = asking_three([bash("one"), push, bash("three")]);
        // What is always asked is on screen: it is answered too.
        let s = screen(&mut h);
        assert!(
            s.contains("always asked: git push")
                && s.contains("yes to this and all else in 2")
                && s.contains("alt+shift+a")
                && !s.contains("alt+g"),
            "{s}"
        );
        assert_eq!(press(&mut h, 'g', KeyModifiers::ALT), Act::None);
        assert_eq!(
            press(&mut h, 'a', KeyModifiers::ALT),
            Act::Tell(vec![(NittyId(2), Request::Auto(true)), allow(NittyId(2))])
        );
        assert!(!screen(&mut h).contains("$ git push"), "the next one comes up");
        let later = Instant::now() + SEEN * 3;
        h.known.get_mut(&NittyId(1)).unwrap().live.as_mut().unwrap().busy = false;
        let act = h.key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::ALT), later);
        assert_eq!(
            act,
            Act::Tell(vec![
                (NittyId(2), Request::Auto(true)),
                (NittyId(3), Request::Auto(true)),
                allow(NittyId(3))
            ]),
            "1 does not run"
        );
        // Shown on the chat, and turned off by a key.
        h.known.get_mut(&NittyId(2)).unwrap().live.as_mut().unwrap().auto = true;
        h.set(Target::Chat(NittyId(2)));
        h.poll(true);
        let s = screen(&mut h);
        assert!(
            s.contains("2 · new chat · auto-yes") && s.contains("auto-yes (alt+o)"),
            "{s}"
        );
        assert_eq!(
            press(&mut h, 'o', KeyModifiers::ALT),
            tell(NittyId(2), Request::Auto(false))
        );
    }

    #[test]
    fn alt_g_offers_only_new_kinds_or_says_why_not() {
        let (mut h, _d) = asking(Ask {
            kinds: vec!["cd".into(), "cargo test".into()],
            new_kinds: vec!["cargo test".into()],
            ..bash("cd a && cargo test x")
        });
        let s = screen(&mut h);
        assert!(s.contains("alt+g  yes to `cargo test …` in every chat"), "{s}");
        assert!(
            matches!(press(&mut h, 'g', KeyModifiers::ALT), Act::Approve(kinds, NittyId(1), Request::Answer { answer: Answer::Allow, .. }) if kinds == ["cargo test"])
        );
        let (mut h, _d) = asking(Ask {
            no_kind: Some("`$X` is a variable or a substitution".into()),
            ..bash("ls $X")
        });
        let s = screen(&mut h);
        assert!(
            s.contains("not offered for good: `$X` is a variable") && !s.contains("alt+g"),
            "{s}"
        );
    }

    #[test]
    fn alt_g_approves_the_kinds_it_shows() {
        let (mut h, _d) = asking(Ask {
            kinds: vec!["cd".into(), "cargo test".into()],
            ..bash("cd a && cargo test x")
        });
        let s = screen(&mut h);
        assert!(s.contains("alt+g  yes to `cd …`, `cargo test …` in every chat"), "{s}");
        assert_eq!(
            h.key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::ALT), Instant::now()),
            Act::None,
            "not read yet"
        );
        let yes = Request::Answer {
            id: "R".into(),
            answer: Answer::Allow,
        };
        assert_eq!(
            press(&mut h, 'g', KeyModifiers::ALT),
            Act::Approve(vec!["cd".into(), "cargo test".into()], NittyId(1), yes)
        );
        let (mut h, _d) = asking(bash("ls $X"));
        assert!(!screen(&mut h).contains("alt+g"));
        assert_eq!(press(&mut h, 'g', KeyModifiers::ALT), Act::None);
        assert!(h.ask().is_some() && h.told().contains("cannot be approved for good"));
    }

    #[test]
    fn a_typed_line_answers_a_question_only_when_the_title_says_so() {
        let q = |t: &str| Ask {
            id: "R".into(),
            title: "a question".into(),
            questions: vec![driver::Question {
                text: t.into(),
                options: vec![("Tea".into(), "hot".into())],
            }],
            ..Ask::default()
        };
        let (mut h, _d) = asking_three([q("Drink?"), q("Eat?"), q("Sleep?")]);
        // 2 asks first, and the input names 3, which asks too.
        assert_eq!(h.aim(), Target::Chat(NittyId(3)));
        let s = screen(&mut h);
        assert!(
            s.contains("! 2 asks (1/1): Eat?")
                && s.contains("click here to type an answer")
                && !s.contains("your answer to"),
            "{s}"
        );
        let enter = |h: &mut Home, at| h.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), at);
        h.editor.insert("a line");
        assert_eq!(enter(&mut h, Instant::now() + SEEN), Act::Send("a line".into()));
        // Going to a chat brings up what it asks.
        let y = s.lines().position(|l| l.contains("click here to type")).unwrap();
        assert_eq!(
            mouse(&mut h, MouseEventKind::Down(MouseButton::Left), y),
            Act::Open(NittyId(2))
        );
        h.set(Target::Chat(NittyId(1)));
        let s = screen(&mut h);
        assert!(
            s.contains("! 1 asks (1/1): Drink?") && s.contains("→ your answer to 1's question"),
            "{s}"
        );
        assert!(
            s.contains("! waits for your answer: Drink?") && s.contains("\n  1  Tea: hot"),
            "whole, at the chat's end: {s}"
        );
        h.editor.insert("water");
        assert_eq!(enter(&mut h, Instant::now()), Act::None);
        assert_eq!(h.editor.text(), "water", "too soon: kept");
        assert_eq!(
            enter(&mut h, Instant::now() + SEEN),
            tell(
                NittyId(1),
                Request::Answer {
                    id: "R".into(),
                    answer: Answer::Replies(vec!["water".into()])
                }
            )
        );
        assert!(screen(&mut h).contains("! 2 asks"), "then the oldest again");
    }

    #[test]
    fn alt_shift_arrows_walk_the_chats_and_plain_ones_scroll() {
        let (mut h, _d) = three(Live::default());
        let both = KeyModifiers::ALT | KeyModifiers::SHIFT;
        assert_eq!(arrow(&mut h, KeyCode::Down, both), Act::None, "3 is the last");
        // Two at once: each one counts.
        assert_eq!(arrow(&mut h, KeyCode::Up, both), Act::Step(NittyId(2)));
        assert_eq!(arrow(&mut h, KeyCode::Up, both), Act::Step(NittyId(1)));
        assert_eq!(
            (h.aim(), h.app.open.clone()),
            (Target::Chat(NittyId(1)), [NittyId(1)].into())
        );
        assert_eq!(arrow(&mut h, KeyCode::Up, both), Act::None);
        assert_eq!(arrow(&mut h, KeyCode::Down, both), Act::Step(NittyId(2)));
        assert_eq!(arrow(&mut h, KeyCode::Down, KeyModifiers::NONE), Act::None);
        assert_eq!(h.aim(), Target::Chat(NittyId(2)));
        h.set(Target::New { other: false });
        assert_eq!(
            arrow(&mut h, KeyCode::Up, both),
            Act::Step(NittyId(3)),
            "from a new prompt, the last chat"
        );
    }

    fn order(h: &Home) -> Vec<NittyId> {
        let mut out = vec![h.app.neighbour(None, -1).unwrap()];
        while let Some(id) = h.app.neighbour(out.last().copied(), -1) {
            out.push(id);
        }
        out.reverse();
        out
    }

    #[test]
    fn opening_moves_a_chat_to_the_bottom_and_stepping_does_not() {
        let (mut h, _d) = three(Live::default());
        let both = KeyModifiers::ALT | KeyModifiers::SHIFT;
        assert_eq!(
            (arrow(&mut h, KeyCode::Up, both), arrow(&mut h, KeyCode::Up, both)),
            (Act::Step(NittyId(2)), Act::Step(NittyId(1)))
        );
        assert_eq!(order(&h), [NittyId(1), NittyId(2), NittyId(3)]);
        // A click on the heading of the chat stepped to only aims.
        let at = |h: &mut Home, s: &str| screen(h).lines().position(|l| l.contains(s)).unwrap() as u16;
        let y = at(&mut h, "1 · new chat");
        assert_eq!(
            (h.click(y), order(&h)),
            (Act::Aim(NittyId(1)), vec![NittyId(1), NittyId(2), NittyId(3)])
        );
        // A line written there moves it, at once.
        h.sent();
        assert_eq!(
            (order(&h), h.app.last_chat(), h.app.follow),
            (vec![NittyId(2), NittyId(3), NittyId(1)], Some(NittyId(1)), true)
        );
        h.sending = false;
        std::thread::sleep(Duration::from_millis(2));
        let y = at(&mut h, "2 · prompt 2");
        assert_eq!(
            (h.click(y), order(&h)),
            (Act::Open(NittyId(2)), vec![NittyId(3), NittyId(1), NittyId(2)])
        );
        // A choice in the left pane that only steps, as its arrows do.
        h.set(Target::Chat(NittyId(3)));
        assert_eq!(
            (order(&h), h.aim()),
            (vec![NittyId(3), NittyId(1), NittyId(2)], Target::Chat(NittyId(3)))
        );
        // Writing a new prompt moves nothing.
        h.set(Target::New { other: false });
        h.sent();
        assert_eq!(order(&h), [NittyId(3), NittyId(1), NittyId(2)]);
    }

    #[test]
    fn a_start_empties_the_right_side_but_for_what_is_asked_and_typed() {
        let (mut h, _d) = three(Live {
            busy: true,
            turn: turn(Vec::new()),
            asks: vec![bash("rm x")],
            ..Live::default()
        });
        h.editor.insert("half a line");
        h.set(Target::Chat(NittyId(2)));
        h.begin();
        h.poll(true);
        let s = screen(&mut h);
        assert!(
            !s.contains("prompt 2") && !s.contains("3 ·") && !s.contains("about parsers"),
            "{s}"
        );
        assert!(
            s.contains("! 1 wants to run a command") && s.contains("> half a line") && s.contains("→ new chat"),
            "{s}"
        );
        assert!(s.contains(LAST), "{s}");
        assert_eq!(
            press(&mut h, 'y', KeyModifiers::ALT),
            Act::Tell(vec![allow(NittyId(1))])
        );
        assert_eq!(
            (h.aim(), h.editor.text().as_str()),
            (Target::New { other: false }, "half a line")
        );
        // Esc has no chat to go back to.
        assert_eq!(
            h.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), Instant::now()),
            Act::None
        );
        // The last conversation comes in, alone, and the offer goes.
        let both = KeyModifiers::ALT | KeyModifiers::SHIFT;
        assert_eq!(arrow(&mut h, KeyCode::Up, both), Act::Step(NittyId(3)));
        let s = screen(&mut h);
        assert!(
            s.contains("reply 3") && !s.contains("prompt 2") && !s.contains(LAST),
            "{s}"
        );
        assert_eq!(arrow(&mut h, KeyCode::Up, both), Act::Step(NittyId(2)));
        assert!(screen(&mut h).contains("✓ 3 · prompt 3"), "it folds as any other");
        // A line that is on its way takes the offer off too.
        h.begin();
        h.sent();
        assert!(!screen(&mut h).contains(LAST));
    }

    #[test]
    fn the_map_is_a_band_above_the_timeline() {
        let (mut h, d) = talk(Live::default());
        h.remap();
        let both = KeyModifiers::ALT | KeyModifiers::SHIFT;
        assert_eq!(
            (
                press(&mut h, 'M', both),
                press(&mut h, 'm', both),
                press(&mut h, 'm', KeyModifiers::ALT)
            ),
            (Act::Map, Act::Map, Act::Mode)
        );
        let tall = |h: &mut Home| -> Vec<String> {
            let mut term = Terminal::new(TestBackend::new(70, 40)).unwrap();
            term.draw(|f| h.draw(f, (Harness::Claude, Harness::Pi))).unwrap();
            let b = term.backend().buffer();
            (0..40)
                .map(|y| {
                    (0..70)
                        .map(|x| b[(x, y)].symbol())
                        .collect::<String>()
                        .trim_end()
                        .to_string()
                })
                .collect()
        };
        assert!(!tall(&mut h)[0].contains("MAP"));
        let store = Store {
            root: d.path().to_path_buf(),
        };
        assert!(band::toggle_map(&store).unwrap() && band::has_map(&store));
        h.follow_band(&store);
        // Hidden by a start, a chat is still on the map; a click brings it in.
        h.begin();
        h.poll(true);
        let s = tall(&mut h);
        assert_eq!(s[1], "✓ Parsers ─── ◆ Chat 2 ─── ✓ Chat 3", "{s:?}");
        assert!(!s.join("\n").contains("reply 2"), "{s:?}");
        let x = s[1].chars().position(|c| c == '◆').unwrap() as u16;
        let click = |h: &mut Home, column, row| {
            h.mouse(
                MouseEvent {
                    kind: MouseEventKind::Down(MouseButton::Left),
                    column,
                    row,
                    modifiers: KeyModifiers::NONE,
                },
                Instant::now(),
            )
        };
        assert_eq!(click(&mut h, x, 1), Act::Open(NittyId(2)));
        let s = tall(&mut h);
        assert!(
            s.join("\n").contains("reply 2") && s.join("\n").contains("→ Chat 3"),
            "{s:?}"
        );
        // What is below the band is clicked where it is seen.
        let y = s.iter().position(|l| l.ends_with('✕')).unwrap() as u16;
        assert!(
            y > 2 && h.cross(68, y).is_some() && h.cross(68, y - 3).is_none(),
            "{s:?}"
        );
        assert_eq!(
            click(&mut h, 5, y),
            Act::Aim(NittyId(3)),
            "the heading aims at the latest"
        );
        assert!(!screen(&mut h).contains("MAP"), "too low");
        assert!(!band::toggle_map(&store).unwrap() && !band::has_map(&store));
        h.follow_band(&store);
        assert!(!tall(&mut h)[0].contains("MAP"));
    }

    #[test]
    fn the_statistics_take_the_maps_band() {
        let (mut h, d) = talk(Live::default());
        h.remap();
        let store = Store {
            root: d.path().to_path_buf(),
        };
        h.stats.chats = vec![stats_box::Counted {
            id: NittyId(2),
            title: "Chat 2".into(),
            usage: crate::harness::usage::Usage {
                window: 200_000,
                cache_read: 5_000_000,
                ..Default::default()
            },
        }];
        let lines = |h: &mut Home, height: u16| -> Vec<String> {
            let mut term = Terminal::new(TestBackend::new(70, height)).unwrap();
            term.draw(|f| h.draw(f, (Harness::Claude, Harness::Pi))).unwrap();
            let b = term.backend().buffer();
            (0..height)
                .map(|y| (0..70).map(|x| b[(x, y)].symbol()).collect())
                .collect()
        };
        let mouse = |h: &mut Home, kind, row| {
            let event = MouseEvent {
                kind,
                column: 12,
                row,
                modifiers: KeyModifiers::NONE,
            };
            h.mouse(event, Instant::now())
        };
        band::toggle_map(&store).unwrap();
        band::toggle_stats(&store).unwrap();
        lines(&mut h, 29);
        h.follow_band(&store);
        assert!(h.status.contains("when the window is higher"), "{}", h.status);
        assert!(!lines(&mut h, 29)[0].contains("STATISTICS"));
        let s = lines(&mut h, 40);
        assert!(s[0].contains("STATISTICS") && !s.concat().contains("MAP"), "{s:#?}");
        for _ in 0..20 {
            assert_eq!(mouse(&mut h, MouseEventKind::ScrollDown, 5), Act::None);
        }
        let s = lines(&mut h, 40);
        assert!(s[10].contains("5.0M  Chat 2"), "{s:#?}");
        assert_eq!(
            mouse(&mut h, MouseEventKind::Down(MouseButton::Left), 10),
            Act::Open(NittyId(2))
        );
        // What is below the band is clicked where it is seen.
        let s = lines(&mut h, 40);
        let y = s.iter().position(|l| l.trim_end().ends_with('✕')).unwrap() as u16;
        assert!(y >= 12 && h.cross(68, y).is_some(), "{s:#?}");
        band::toggle_stats(&store).unwrap();
        h.follow_band(&store);
        let s = lines(&mut h, 40);
        assert!(s[0].contains("MAP") && !s.concat().contains("STATISTICS"), "{s:#?}");
    }

    #[test]
    fn a_first_start_offers_no_last_conversation() {
        let mut h = Home {
            editor: Editor::new("", Harness::Claude, false),
            ..Home::default()
        };
        h.app.accordion = true;
        h.begin();
        assert!(!screen(&mut h).contains(LAST));
    }

    #[test]
    fn what_was_written_in_or_chosen_since_a_start_is_shown() {
        let (h, d) = three(Live::default());
        let store = Store {
            root: d.path().to_path_buf(),
        };
        store.wrote(&store.get(NittyId(2)).unwrap()).unwrap();
        let at = store.get(NittyId(2)).unwrap().last_write();
        fs::write(
            store.get(NittyId(3)).unwrap().file(crate::domain::nitty::WROTE),
            (at - 1).to_string(),
        )
        .unwrap();
        fs::write(
            store.get(NittyId(1)).unwrap().file(crate::domain::nitty::WROTE),
            (at - 1).to_string(),
        )
        .unwrap();
        assert_eq!(
            h.since(&target::Start {
                at,
                chosen: BTreeSet::new()
            }),
            [NittyId(2)].into()
        );
        assert_eq!(
            h.since(&target::Start {
                at,
                chosen: [NittyId(1)].into()
            }),
            [NittyId(1), NittyId(2)].into()
        );
    }
}
