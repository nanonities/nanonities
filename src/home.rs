//! `n8s home`: the right side of the workspace when `headless` is on: the
//! timeline of all chats, and under it one input that names its target
//! (The composer, point 1).
//!
//! The timeline is an accordion (point 12): the chat the input writes to is
//! always open, a line the user sends folds every other one, and a folded
//! chat opens with a click or with Alt+Shift+↑/↓. A subject cut moves the
//! input, which opens the new chat and folds nothing.
//!
//! The conversation comes from the transcripts, as in the timeline alone; the
//! turn that runs now comes from its driver (`drive.json`), which has a reply
//! while it is written. What the harness asks is shown above the input and
//! answered with Alt keys only, so that no typed line can allow anything.

use crate::compose::{self, Action, Editor};
use crate::drive::{self, Answer, Ask, LIVE, Live, Request};
use crate::headless::{self, CONFIRM, Sent, Target, Told};
use crate::nitty::{ASKING, Nitty, State, Store, WAITING};
use crate::prompt::wrap;
use crate::run::{self, Ctx};
use crate::thread::Entry;
use crate::sidebar::HINT;
use crate::timeline::{self, CROSS, CROSS_WIDTH, Chat, Doing, Reader, Turn, clean};
use crate::topics::Topics;
use anyhow::Result;
use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Paragraph};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

const REFRESH: Duration = Duration::from_secs(1);
const TICK: Duration = Duration::from_millis(100);
const WHEEL: isize = 3;
/// The most lines of what is asked shown above the input; all of it is in
/// the timeline.
const DETAIL: usize = 8;
/// An ask on screen for less than this takes no answer: the key was meant
/// for the one before it. A starting value.
const SEEN: Duration = Duration::from_millis(400);

/// What a key or a click asks for.
#[derive(Debug, Clone, PartialEq)]
enum Act {
    None,
    Send(String),
    Tell(u32, Request),
    /// The input's target becomes this chat, and the keyboard goes there.
    Aim(u32),
    /// The same; the keyboard stays where it is.
    Step(u32),
    /// A `✕`: closes the chat.
    Close(u32),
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
    live: Option<Live>,
    stamp: Option<SystemTime>,
}

#[derive(Default)]
pub struct Home {
    app: timeline::App,
    editor: Editor,
    /// None: the last block's chat.
    target: Option<Target>,
    known: BTreeMap<u32, Known>,
    usage: HashMap<u32, u8>,
    status: String,
    /// What a close or an Alt+Shift key came to, from either pane, until the
    /// next key or click here.
    report: Option<(Told, Instant)>,
    /// The `✕` of the input box, and the chat it closes.
    cross: Option<(Rect, u32)>,
    /// The ask on screen, since when, and the replies to its first questions.
    asked: Option<(String, Instant, Vec<String>)>,
    /// Answered, and not taken off by the driver yet.
    answered: Option<String>,
    /// A line is being judged and sent.
    sending: bool,
    ask_rows: Vec<(u16, Request)>,
}

impl Known {
    fn doing(&self) -> Doing {
        let live = self.live.as_ref();
        match self.nitty.meta.state {
            State::Closed => Doing::Closed,
            _ if self.asking || live.is_some_and(|l| !l.asks.is_empty()) => Doing::Asks,
            _ if live.is_some_and(|l| l.busy) || (self.screen && !self.waiting) => Doing::Running,
            _ if self.driven || self.screen => Doing::Waiting,
            _ => Doing::Ended,
        }
    }
}

/// The turns of a driven chat: the transcript's, and the running one as its
/// driver has it, which is ahead of the transcript.
fn overlay(n: &Nitty, base: &Rc<Vec<Turn>>, live: &Live) -> Rc<Vec<Turn>> {
    let mut turns = base.as_ref().clone();
    if let Some(t) = &live.turn {
        // No transcript yet: the seed alone stands for the first turn.
        if let [only] = &turns[..]
            && only.entries.is_empty()
            && only.at == n.meta.created
        {
            turns.clear();
        }
        match turns.last_mut().filter(|last| last.at >= t.at || t.at.is_empty()) {
            Some(last) if t.entries.len() >= last.entries.len() => last.entries = t.entries.clone(),
            Some(_) => {}
            None => turns.push(Turn { at: t.at.clone(), prompt: clean(n, &t.prompt), entries: t.entries.clone() }),
        }
    }
    if let (Some(a), Some(last)) = (live.asks.first(), turns.last_mut()) {
        let what = if a.questions.is_empty() { format!("{}\n", a.detail.trim_end()) } else { String::new() };
        last.entries.push(Entry::Assistant(format!("{what}◆ waits for your answer: {}", a.title)));
    }
    Rc::new(turns)
}

impl Home {
    fn aim(&self) -> Target {
        self.target.or(self.app.last_chat().map(Target::Chat)).unwrap_or(Target::New { other: false })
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

    /// The target's ask, unless it was just answered.
    fn ask(&self) -> Option<&Ask> {
        self.live()?.asks.iter().find(|a| Some(&a.id) != self.answered.as_ref())
    }

    /// Reads the store, the transcripts and tmux.
    fn load(&mut self, ctx: &Ctx, reader: &mut Reader) -> Result<()> {
        let all = ctx.store.all()?;
        let panes = ctx.tmux.panes()?;
        let topics = Topics::load(&ctx.store).unwrap_or_default();
        let mut known = BTreeMap::new();
        for n in &all {
            // A proposal is only there to be started.
            if n.meta.state == State::Proposed && self.target != Some(Target::Chat(n.id)) {
                continue;
            }
            let driven = drive::driven(n);
            let screen = !driven && panes.iter().any(|p| p.nitty == Some(n.id) && p.state == "running" && !p.dead);
            let old = self.known.remove(&n.id);
            let (live, stamp) = old.filter(|_| driven).map_or((None, None), |k| (k.live, k.stamp));
            let live = if driven { live.or_else(|| Some(Live::default())) } else { Self::left(n) };
            let asking = screen && n.file(ASKING).exists();
            let k = Known { nitty: n.clone(), base: reader.turns(&ctx.store, n), driven, screen, asking, waiting: n.file(WAITING).exists(), live, stamp };
            if let Some(p) = crate::usage::of(&ctx.store.root, n).and_then(|u| u.percent()) {
                self.usage.insert(n.id, p);
            }
            known.insert(n.id, k);
        }
        self.known = known;
        self.app.chats = self.known.values().map(|k| (k.nitty.id, Chat::of(&k.nitty, &all, &topics, k.doing()))).collect();
        self.app.turns.retain(|id, _| self.known.contains_key(id));
        self.poll(true);
        Ok(())
    }

    /// What a process that ended left to tell: its note and what it did not
    /// send. Its turn is in the transcript.
    fn left(n: &Nitty) -> Option<Live> {
        let live = Live::load(n);
        (!live.note.is_empty() || !live.queue.is_empty()).then(|| Live { busy: false, turn: None, asks: Vec::new(), ..live })
    }

    /// Reads what the drivers wrote since the last time. Lays the timeline
    /// out if anything changed.
    fn poll(&mut self, all: bool) {
        let mut changed = all;
        for (id, k) in &mut self.known {
            if k.nitty.meta.state != State::Open && !all {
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
                Some(l) if l.turn.is_some() || !l.asks.is_empty() => overlay(&k.nitty, &k.base, l),
                _ => k.base.clone(),
            };
            self.app.turns.insert(*id, turns);
            if let Some(c) = self.app.chats.get_mut(id) {
                c.doing = k.doing();
            }
        }
        if changed {
            self.app.relayout();
            // Where the user writes is never folded.
            if let Target::Chat(id) = self.aim() {
                self.app.unfold(id);
            }
        }
        let ask = self.ask().map(|a| a.id.clone());
        if self.asked.as_ref().map(|a| &a.0) != ask.as_ref() {
            self.asked = ask.map(|id| (id, Instant::now(), Vec::new()));
        }
    }

    /// The input's target, chosen by the user or by the sidebar.
    fn set(&mut self, t: Target) {
        self.target = Some(t);
        self.status.clear();
        self.report = None;
        if let Target::Chat(id) = t {
            self.app.go_to(id);
        } else {
            self.app.follow = true;
        }
    }

    /// Something was told, here or in the left pane.
    fn reported(&mut self, told: Told, now: Instant) {
        if let Told::Closed(id) = told {
            self.app.fold(id);
        }
        self.report = Some((told, now));
    }

    /// The chat whose `✕` is there, on its heading or on the input box.
    fn cross(&self, x: u16, y: u16) -> Option<u32> {
        let boxed = self.cross.filter(|(at, _)| at.contains((x, y).into())).map(|c| c.1);
        boxed.or_else(|| self.app.cross(x, y))
    }

    /// Alt+Shift+↑/↓: to the chat above or below, as the timeline has them.
    fn step(&mut self, by: isize) -> Act {
        let at = if let Target::Chat(id) = self.aim() { Some(id) } else { None };
        let Some(id) = self.app.neighbour(at, by) else { return Act::None };
        self.set(Target::Chat(id));
        Act::Step(id)
    }

    /// A line leaves the input: every chat folds but the one it is for.
    fn sent(&mut self) {
        self.sending = true;
        self.report = None;
        self.status = "…".into();
        self.app.fold_all_but(if let Target::Chat(id) = self.aim() { Some(id) } else { None });
        self.app.follow = true;
    }

    fn answer(&mut self, answer: Answer, now: Instant) -> Act {
        let Target::Chat(chat) = self.aim() else { return Act::None };
        let (Some((id, since, _)), true) = (&self.asked, self.ask().is_some()) else { return Act::None };
        if now.duration_since(*since) < SEEN {
            self.status = "this just came up: read it, then press again".into();
            return Act::None;
        }
        let id = id.clone();
        self.answered = Some(id.clone());
        self.status.clear();
        Act::Tell(chat, Request::Answer { id, answer })
    }

    /// A reply to the model's question on screen; the last one sends them.
    fn reply(&mut self, text: String, now: Instant) -> Act {
        let Some(count) = self.ask().map(|a| a.questions.len()) else { return Act::None };
        let Some((_, since, replies)) = &mut self.asked else { return Act::None };
        if now.duration_since(*since) < SEEN {
            self.status = "this just came up: read it, then press again".into();
            return Act::None;
        }
        replies.push(text);
        if replies.len() < count {
            return Act::None;
        }
        let replies = std::mem::take(replies);
        self.answer(Answer::Replies(replies), now)
    }

    /// The question on screen, of an ask that has some.
    fn question(&self) -> Option<&drive::Question> {
        self.ask()?.questions.get(self.asked.as_ref()?.2.len())
    }

    fn key(&mut self, k: KeyEvent, now: Instant) -> Act {
        if k.kind == KeyEventKind::Release {
            return Act::None;
        }
        self.report = None;
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let permission = self.ask().is_some_and(|a| a.questions.is_empty());
        match k.code {
            KeyCode::Char('y') if alt && permission => return self.answer(Answer::Allow, now),
            KeyCode::Char('a') if alt && self.ask().is_some_and(|a| a.always.is_some()) => return self.answer(Answer::Always, now),
            KeyCode::Char('n') if alt && self.ask().is_some() => return self.answer(Answer::Deny, now),
            KeyCode::Char(c @ '1'..='9') if alt => {
                let i = c as usize - '1' as usize;
                let label = self.question().and_then(|q| q.options.get(i)).map(|o| o.0.clone());
                return label.map_or(Act::None, |l| self.reply(l, now));
            }
            KeyCode::Up | KeyCode::Down if alt && k.modifiers.contains(KeyModifiers::SHIFT) => {
                return self.step(if k.code == KeyCode::Up { -1 } else { 1 });
            }
            KeyCode::Up => self.app.scroll(-1),
            KeyCode::Down => self.app.scroll(1),
            KeyCode::PageUp => self.app.scroll(-self.app.page()),
            KeyCode::PageDown => self.app.scroll(self.app.page()),
            KeyCode::Esc if self.busy() => {
                let Target::Chat(id) = self.aim() else { return Act::None };
                self.status = "interrupting…".into();
                return Act::Tell(id, Request::Interrupt);
            }
            KeyCode::Esc => {
                self.status.clear();
                let Some(id) = self.app.last_chat() else { return Act::None };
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
                if !self.sending && self.chat().is_some_and(|k| k.nitty.meta.state == State::Proposed) {
                    return Act::Send(String::new());
                }
            }
            _ => {
                if self.editor.key(k) == Action::Send {
                    if self.sending {
                        self.status = "the line before this one is still on its way".into();
                        return Act::None;
                    }
                    let text = self.editor.take();
                    if self.question().is_some() {
                        return self.reply(text, now);
                    }
                    return Act::Send(text);
                }
            }
        }
        Act::None
    }

    fn click(&mut self, y: u16) -> Act {
        // An ask far up is answered where the input is. The text stays
        // where the click was.
        let Some(id) = self.app.click(y) else { return Act::None };
        self.target = Some(Target::Chat(id));
        self.status.clear();
        self.report = None;
        Act::Aim(id)
    }

    /// `→ 49 · title · claude 12% · running, esc interrupts`.
    fn title(&self, harnesses: (&str, &str)) -> String {
        let (default, second) = harnesses;
        let k = match self.aim() {
            Target::New { other } => return format!(" → new chat · {} ", if other { second } else { default }),
            Target::Chat(id) => match self.known.get(&id) {
                Some(k) => k,
                None => return format!(" → {id} "),
            },
        };
        let n = &k.nitty;
        let title: String = n.meta.title.chars().take(40).collect();
        let harness = n.meta.harness.as_deref().unwrap_or(default);
        let used = self.usage.get(&n.id).map(|p| format!(" {p}%")).unwrap_or_default();
        let state = match n.meta.state {
            State::Proposed => " · ↵ starts it",
            State::Closed => " · closed, writing reopens it",
            State::Open if k.screen => " · in its own screen",
            State::Open if self.ask().is_some() => " · waits for your answer",
            State::Open if self.busy() => " · running, esc interrupts",
            State::Open => "",
        };
        format!(" → {} · {} · {harness}{used}{state} ", n.id, title.trim_end())
    }

    /// The lines above the input: what is asked, and the answers there are.
    fn ask_lines(&self, width: usize) -> Vec<(Line<'static>, Option<Answer>)> {
        let Some(a) = self.ask() else { return Vec::new() };
        let Target::Chat(id) = self.aim() else { return Vec::new() };
        let mut out = Vec::new();
        let mut text = |s: &str| {
            let all = wrap(s.trim_end(), width);
            let more = all.len().saturating_sub(DETAIL);
            out.extend(all.into_iter().take(DETAIL).map(|l| (Line::from(l), None)));
            if more > 0 {
                out.push((Line::from(format!("… {more} more lines: all of it is in the timeline above")).yellow(), None));
            }
        };
        if let Some(q) = self.question() {
            let at = self.asked.as_ref().map_or(0, |a| a.2.len()) + 1;
            text(&format!("◆ {id} asks ({at}/{}): {}", a.questions.len(), q.text));
            for (i, (label, what)) in q.options.iter().take(9).enumerate() {
                let line: String = format!("  alt+{}  {label}: {what}", i + 1).chars().take(width).collect();
                out.push((Line::from(line).cyan(), None));
            }
            out.push((Line::from("  or type an answer and ↵; alt+n no answer").dark_gray(), None));
            return out;
        }
        text(&format!("◆ {id} asks: {}", a.title));
        text(&a.detail);
        out[0].0 = out[0].0.clone().yellow().bold();
        out.push((Line::from("  alt+y  yes, this time").cyan(), Some(Answer::Allow)));
        if let Some(what) = &a.always {
            out.extend(wrap(&format!("  alt+a  always: {what}"), width).into_iter().map(|l| (Line::from(l).cyan(), Some(Answer::Always))));
        }
        out.push((Line::from("  alt+n  no").cyan(), Some(Answer::Deny)));
        out
    }

    /// The line under the input: what just happened, else what waits.
    fn told(&self) -> String {
        // "Again" holds only as long as it would be taken.
        if let Some((told, at)) = &self.report
            && !(matches!(told, Told::Running(_)) && at.elapsed() >= CONFIRM)
        {
            return told.says();
        }
        if !self.status.is_empty() {
            return self.status.clone();
        }
        if let Some(l) = self.live() {
            let queued = l.queue.iter().map(|q| q.lines().next().unwrap_or_default()).collect::<Vec<_>>().join(" ⏎ ");
            match (l.note.is_empty(), queued.is_empty()) {
                (true, false) => return format!("next, when this turn ends: {queued}"),
                (false, false) => return format!("{} (not sent yet: {queued})", l.note),
                (false, true) => return l.note.clone(),
                _ => {}
            }
        }
        let aim = self.aim();
        let others: Vec<String> = self
            .known
            .values()
            .filter(|k| Target::Chat(k.nitty.id) != aim && k.live.as_ref().is_some_and(|l| !l.asks.is_empty()))
            .map(|k| k.nitty.id.to_string())
            .collect();
        if !others.is_empty() { format!("◆ waits for your answer: {} (click its line)", others.join(", ")) } else { String::new() }
    }

    fn draw(&mut self, f: &mut Frame, harnesses: (&str, &str)) {
        let area = f.area();
        let width = usize::from(area.width);
        let asked = self.ask_lines(width);
        let (typed, row) = self.editor.lines(width.saturating_sub(6));
        let most = (area.height / 3).max(3);
        let height = u16::try_from(typed.len() + 2).unwrap_or(most).min(most);
        let ask_height = (asked.len() as u16).min(area.height.saturating_sub(height + 4));
        let [text, ask, input, foot] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(ask_height), Constraint::Length(height), Constraint::Length(1)]).areas(area);
        self.app.draw_with_bar(f, text);
        // The answers are never the part that is cut off.
        let skip = asked.len().saturating_sub(usize::from(ask_height));
        self.ask_rows.clear();
        let mut lines = Vec::new();
        for (i, (line, answer)) in asked.into_iter().skip(skip).enumerate() {
            if let (Some(answer), Some(a)) = (answer, self.ask()) {
                self.ask_rows.push((ask.y + i as u16, Request::Answer { id: a.id.clone(), answer }));
            }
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
        let edge = if self.editor.focused { Style::default().fg(Color::Cyan) } else { Style::default().dark_gray() };
        // A proposal has nothing to close.
        let closes = self.chat().filter(|k| k.nitty.meta.state != State::Proposed).map(|k| k.nitty.id);
        self.cross = closes.map(|id| (Rect::new(input.right().saturating_sub(CROSS_WIDTH + 1), input.y, CROSS_WIDTH, 1), id));
        let room = width.saturating_sub(4 + if closes.is_some() { usize::from(CROSS_WIDTH) } else { 0 });
        let title: String = self.title(harnesses).chars().take(room).collect();
        let mut block = Block::bordered().border_type(BorderType::Rounded).border_style(edge).title(title);
        if closes.is_some() {
            block = block.title(Line::from(CROSS).right_aligned());
        }
        f.render_widget(Paragraph::new(body).block(block), input);

        let below = self.app.below();
        let more = if below > 0 { format!(" ↓ {below} more lines ") } else { String::new() };
        let wide = more.chars().count() as u16;
        let [left, right] = Layout::horizontal([Constraint::Min(0), Constraint::Length(wide)]).areas(foot);
        let told = self.told();
        let hint = format!("{}   ↵ send  alt+↵ new line", HINT.join("  "));
        let line = if told.is_empty() { Line::from(hint).dark_gray() } else { Line::from(told.replace('\n', " ")).yellow() };
        f.render_widget(Paragraph::new(line), left);
        f.render_widget(Paragraph::new(more).yellow(), right);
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
        let sent = Ctx::new(Store { root }).and_then(|ctx| headless::submit(&ctx, t, &text));
        let _ = tx.send((text, sent));
    });
    rx
}

/// Ending the process takes a moment: not on the thread that draws. What
/// came of it is told as for a close asked in the left pane.
fn close(store: &Store, id: u32) -> JoinHandle<()> {
    let root = store.root.clone();
    std::thread::spawn(move || {
        if let Ok(ctx) = Ctx::new(Store { root }) {
            headless::ask_close(&ctx, id);
        }
    })
}

pub fn run(ctx: &Ctx) -> Result<()> {
    let mut terminal = ratatui::init();
    let _ = execute!(std::io::stdout(), event::EnableMouseCapture, event::EnableBracketedPaste, event::EnableFocusChange);
    let result = event_loop(ctx, &mut terminal);
    let _ = execute!(std::io::stdout(), event::DisableMouseCapture, event::DisableBracketedPaste, event::DisableFocusChange);
    ratatui::restore();
    result
}

fn event_loop(ctx: &Ctx, terminal: &mut ratatui::DefaultTerminal) -> Result<()> {
    let default = ctx.default_harness().unwrap_or_else(|_| "pi".into());
    let second = if default == "claude" { "pi" } else { "claude" };
    let draft = ctx.store.dir().join(compose::DRAFT);
    let mut home = Home { editor: Editor::new(&fs::read_to_string(&draft).unwrap_or_default(), &default, false), ..Home::default() };
    home.app.follow = true;
    home.app.accordion = true;
    home.editor.focused = ctx.tmux.this_pane_active().unwrap_or(true);
    let mut reader = Reader::default();
    reader.commands = true;
    let mut told: Option<Target> = None;
    let mut loaded: Option<Instant> = None;
    let mut way: Option<Way> = None;
    let mut closing: Option<JoinHandle<()>> = None;
    let mut heard = headless::last_told(&ctx.store).map(|t| t.0);
    loop {
        // Before the target, which a close writes first.
        let news = headless::last_told(&ctx.store).filter(|t| Some(&t.0) != heard.as_ref());
        let now = headless::target(&ctx.store);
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
        if moved && !here && let Some(t) = now {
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
            home.status = match sent {
                Ok(Sent::Here | Sent::New(_)) => String::new(),
                Ok(Sent::Cut) => "new subject: it opens a chat; alt+shift+s keeps it here".into(),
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
        terminal.draw(|f| home.draw(f, (&default, second)))?;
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
                Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) && home.cross(m.column, m.row).is_some() => {
                    home.cross(m.column, m.row).map_or(Act::None, Act::Close)
                }
                Event::Mouse(m) => match m.kind {
                    MouseEventKind::ScrollUp => {
                        home.app.scroll(-WHEEL);
                        Act::None
                    }
                    MouseEventKind::ScrollDown => {
                        home.app.scroll(WHEEL);
                        Act::None
                    }
                    MouseEventKind::Down(MouseButton::Left) if home.app.press(m.column, m.row) => Act::None,
                    MouseEventKind::Drag(MouseButton::Left) => {
                        home.app.drag(m.row);
                        Act::None
                    }
                    MouseEventKind::Up(_) => {
                        home.app.release();
                        Act::None
                    }
                    MouseEventKind::Down(MouseButton::Left) => {
                        match home.ask_rows.iter().find(|(y, _)| *y == m.row).cloned() {
                            Some((_, Request::Answer { answer, .. })) => home.answer(answer, Instant::now()),
                            _ => home.click(m.row),
                        }
                    }
                    _ => Act::None,
                },
                _ => Act::None,
            };
            let chosen = if let Act::Aim(id) | Act::Step(id) = act { Some(id) } else { None };
            let done = match act {
                Act::None => Ok(()),
                Act::Send(text) => {
                    home.sent();
                    way = Some(send(&ctx.store, home.aim(), text));
                    Ok(())
                }
                Act::Tell(id, r) => home.known.get(&id).map_or(Ok(()), |k| drive::request(&k.nitty.dir, &r)),
                // A chat with a screen of its own is shown there.
                Act::Aim(id) => run::show(ctx, id, true).map(drop),
                Act::Step(id) => run::show(ctx, id, false).map(drop),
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
            if chosen.is_some_and(|id| headless::target(&ctx.store) != Some(Target::Chat(id))) {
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
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn home(live: Live) -> (Home, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        store.create(None, "Parsers", "about parsers").unwrap();
        let n = store.start(1, "S", "claude", None).unwrap();
        let base = Rc::new(timeline::turns(&n, Vec::new()));
        let doing = if live.busy { Doing::Running } else { Doing::Waiting };
        let mut h = Home { editor: Editor::new("", "claude", false), ..Home::default() };
        h.app.follow = true;
        h.app.accordion = true;
        h.app.chats.insert(1, Chat::of(&n, &[], &Topics::default(), doing));
        h.app.turns.insert(1, overlay(&n, &base, &live));
        h.known.insert(1, Known { nitty: n, base, driven: true, screen: false, asking: false, waiting: false, live: Some(live), stamp: None });
        // Lays out.
        screen(&mut h);
        h.poll(true);
        (h, dir)
    }

    fn screen(h: &mut Home) -> String {
        let mut term = Terminal::new(TestBackend::new(70, 24)).unwrap();
        term.draw(|f| h.draw(f, ("claude", "pi"))).unwrap();
        let b = term.backend().buffer();
        (0..24).map(|y| (0..70).map(|x| b[(x, y)].symbol()).collect::<String>().trim_end().to_string() + "\n").collect()
    }

    fn press(h: &mut Home, c: char, m: KeyModifiers) -> Act {
        h.key(KeyEvent::new(KeyCode::Char(c), m), Instant::now() + SEEN)
    }

    fn turn(entries: Vec<Entry>) -> Option<drive::LiveTurn> {
        Some(drive::LiveTurn { at: crate::clock::now_ms(), prompt: "about parsers".into(), entries })
    }

    #[test]
    fn a_running_turn_is_shown_as_it_is_written() {
        let (mut h, _d) = home(Live { busy: true, turn: turn(vec![Entry::Assistant("They par".into())]), ..Live::default() });
        let s = screen(&mut h);
        assert!(s.contains("1 · new chat") && s.contains("› about parsers") && s.contains("They par"), "{s}");
        assert_eq!(s.matches("› about parsers").count(), 1, "{s}");
        assert!(s.contains("→ 1 · Parsers · claude · running, esc interrupts"), "{s}");
        assert_eq!(h.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), Instant::now()), Act::Tell(1, Request::Interrupt));
    }

    #[test]
    fn the_transcript_wins_once_it_has_more() {
        let (h, _d) = home(Live::default());
        let n = &h.known[&1].nitty;
        let t = |at: &str, k: usize| Turn { at: at.into(), prompt: "p".into(), entries: vec![Entry::Tool("t".into()); k] };
        let live = |k: usize| Live { turn: Some(drive::LiveTurn { at: "T5".into(), prompt: "p".into(), entries: vec![Entry::Tool("l".into()); k] }), ..Live::default() };
        let shape = |base: Vec<Turn>, k| overlay(n, &Rc::new(base), &live(k)).iter().map(|t| t.entries.len()).collect::<Vec<_>>();
        assert_eq!(shape(vec![t("T1", 2)], 1), [2, 1], "not in the transcript yet");
        assert_eq!(shape(vec![t("T1", 2), t("T6", 1)], 3), [2, 3]);
        assert_eq!(shape(vec![t("T1", 2), t("T6", 4)], 3), [2, 4]);
    }

    #[test]
    fn a_permission_needs_an_alt_key_and_shows_all_it_would_do() {
        let ask = Ask { id: "R".into(), title: "Bash: Clean".into(), detail: "rm -r build".into(), always: Some("Bash(rm:*)".into()), ..Ask::default() };
        let (mut h, _d) = home(Live { busy: true, turn: turn(Vec::new()), asks: vec![ask], ..Live::default() });
        let s = screen(&mut h);
        assert!(s.contains("◆ 1 asks: Bash: Clean") && s.contains("rm -r build") && s.contains("alt+a  always: Bash(rm:*)"), "{s}");
        assert_eq!(press(&mut h, 'y', KeyModifiers::NONE), Act::None);
        assert_eq!(h.editor.text(), "y", "a typed letter is text");
        let soon = h.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::ALT), Instant::now());
        assert_eq!(soon, Act::None, "not read yet");
        assert_eq!(press(&mut h, 'y', KeyModifiers::ALT), Act::Tell(1, Request::Answer { id: "R".into(), answer: Answer::Allow }));
        assert_eq!(press(&mut h, 'y', KeyModifiers::ALT), Act::None, "answered once");
    }

    #[test]
    fn questions_are_answered_one_after_the_other() {
        let q = |t: &str| drive::Question { text: t.into(), options: vec![("Tea".into(), "hot".into()), ("Coffee".into(), "strong".into())] };
        let ask = Ask { id: "Q".into(), title: "a question".into(), questions: vec![q("Drink?"), q("Again?")], ..Ask::default() };
        let (mut h, _d) = home(Live { busy: true, turn: turn(Vec::new()), asks: vec![ask], ..Live::default() });
        assert!(screen(&mut h).contains("alt+2  Coffee: strong"));
        assert_eq!(press(&mut h, '2', KeyModifiers::ALT), Act::None);
        assert!(screen(&mut h).contains("(2/2): Again?"));
        h.editor.insert("water");
        let act = h.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), Instant::now() + SEEN);
        assert_eq!(act, Act::Tell(1, Request::Answer { id: "Q".into(), answer: Answer::Replies(vec!["Coffee".into(), "water".into()]) }));
    }

    #[test]
    fn a_new_chat_names_its_harness_and_a_chat_its_state() {
        let (mut h, _d) = home(Live { queue: ["and then".to_string()].into(), note: "gone".into(), ..Live::default() });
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

    /// Chats 2 and 3 beside [`home`]'s 1, in the order 1, 2, 3.
    fn three(live: Live) -> (Home, tempfile::TempDir) {
        let (mut h, d) = home(live);
        let store = Store { root: d.path().to_path_buf() };
        for id in [2, 3] {
            store.create(None, &format!("Chat {id}"), &format!("prompt {id}")).unwrap();
            let n = store.start(id, "S", "claude", None).unwrap();
            let base = Rc::new(vec![Turn { at: format!("9{id}"), prompt: format!("prompt {id}"), entries: vec![Entry::Assistant(format!("reply {id}"))] }]);
            h.app.chats.insert(id, Chat::of(&n, &[], &Topics::default(), Doing::Waiting));
            h.known.insert(id, Known { nitty: n, base, driven: true, screen: false, asking: false, waiting: true, live: Some(Live::default()), stamp: None });
        }
        h.app.open.clear();
        h.poll(true);
        (h, d)
    }

    fn arrow(h: &mut Home, code: KeyCode, m: KeyModifiers) -> Act {
        h.key(KeyEvent::new(code, m), Instant::now())
    }

    #[test]
    fn a_sent_line_folds_the_others_and_a_cut_folds_nothing() {
        let (mut h, _d) = three(Live { busy: true, turn: turn(vec![Entry::Assistant("They parse".into())]), ..Live::default() });
        let s = screen(&mut h);
        assert!(s.contains("● 1 · about parsers") && s.contains("running") && s.contains("◆ 2 · prompt 2"), "{s}");
        assert!(s.contains("3 · new chat") && s.contains("reply 3"), "the last one is where the input writes: {s}");
        // A line for 2 is a new subject: it opens 3, and the input moves.
        h.set(Target::Chat(2));
        assert!(h.app.open.contains(&2) && h.app.open.contains(&3));
        h.sent();
        assert_eq!(h.app.open, [2].into());
        h.set(Target::Chat(3));
        assert_eq!(h.app.open, [2, 3].into(), "the chat the line came from stays open");
        h.sent();
        assert_eq!(h.app.open, [3].into(), "until the next line");
        // A new prompt has no block yet.
        h.set(Target::New { other: false });
        h.sent();
        h.poll(true);
        assert!(h.app.open.is_empty() && screen(&mut h).contains("◆ 3 · prompt 3"));
    }

    #[test]
    fn a_cross_on_the_box_and_on_open_headings_closes() {
        let (mut h, _d) = three(Live::default());
        h.set(Target::Chat(2));
        let s = screen(&mut h);
        let at = |s: &str| -> Vec<(u16, u16)> {
            s.lines().enumerate().filter_map(|(y, l)| Some((l.chars().position(|c| c == '✕')? as u16, y as u16))).collect()
        };
        // The headings of 2 and 3, and the box; 1 is folded.
        let all = at(&s);
        assert_eq!(all.iter().map(|&(x, y)| h.cross(x, y)).collect::<Vec<_>>(), [Some(2), Some(3), Some(2)], "{s}");
        let (_, y) = all[1];
        assert_eq!((h.cross(5, y), h.click(y)), (None, Act::Aim(3)), "elsewhere, a heading still aims the input");

        // 3 closed: its line, and a new prompt, whose box has no ✕.
        h.known.get_mut(&3).unwrap().nitty.meta.state = State::Closed;
        h.set(Target::New { other: false });
        h.poll(true);
        h.reported(Told::Closed(3), Instant::now());
        h.poll(true);
        let s = screen(&mut h);
        assert_eq!(h.aim(), Target::New { other: false });
        assert!(s.contains("  3 · prompt 3") && !s.contains("reply 3") && s.contains("3 closed"), "{s}");
        assert_eq!(at(&s).len(), 1, "only 2 is open: {s}");
        // The next key takes the report off; both sides have the same hint.
        press(&mut h, 'a', KeyModifiers::NONE);
        assert!(screen(&mut h).contains("alt+shift: n new  x close  c continue"));
        // Aimed at again, it opens and can be written in.
        h.set(Target::Chat(3));
        assert!(screen(&mut h).contains("closed, writing reopens it"));
        // "Again" goes away when it would no longer cut the turn.
        h.reported(Told::Running(1), Instant::now());
        assert!(screen(&mut h).contains("1: a turn is running: again to cut it and close"));
        h.report = Instant::now().checked_sub(CONFIRM).map(|t| (Told::Running(1), t));
        assert!(!screen(&mut h).contains("again to cut"));
    }

    #[test]
    fn a_folded_chat_says_that_it_waits_for_an_answer() {
        let ask = Ask { id: "R".into(), title: "Bash: Clean".into(), detail: "rm -r build".into(), ..Ask::default() };
        let (mut h, _d) = three(Live { busy: true, turn: turn(Vec::new()), asks: vec![ask], ..Live::default() });
        let s = screen(&mut h);
        let y = s.lines().position(|l| l.starts_with("◆ 1 · about parsers") && l.trim_end().ends_with("waits for your answer")).expect(&s);
        assert_eq!(h.click(y as u16), Act::Aim(1));
        let s = screen(&mut h);
        assert!(s.contains("◆ 1 asks: Bash: Clean") && s.contains("reply 3"), "open, with its answers under the timeline: {s}");
    }

    #[test]
    fn alt_shift_arrows_walk_the_chats_and_plain_ones_scroll() {
        let (mut h, _d) = three(Live::default());
        let both = KeyModifiers::ALT | KeyModifiers::SHIFT;
        assert_eq!(arrow(&mut h, KeyCode::Down, both), Act::None, "3 is the last");
        // Two at once: each one counts.
        assert_eq!(arrow(&mut h, KeyCode::Up, both), Act::Step(2));
        assert_eq!(arrow(&mut h, KeyCode::Up, both), Act::Step(1));
        assert_eq!((h.aim(), h.app.open.clone()), (Target::Chat(1), [1, 2, 3].into()));
        assert_eq!(arrow(&mut h, KeyCode::Up, both), Act::None);
        assert_eq!(arrow(&mut h, KeyCode::Down, both), Act::Step(2));
        assert_eq!(arrow(&mut h, KeyCode::Down, KeyModifiers::NONE), Act::None);
        assert_eq!(h.aim(), Target::Chat(2));
        h.set(Target::New { other: false });
        assert_eq!(arrow(&mut h, KeyCode::Up, both), Act::Step(3), "from a new prompt, the last chat");
    }
}
