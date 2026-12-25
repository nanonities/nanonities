//! `n8s drive <id> -- <harness command>`: runs a harness headless, with no
//! screen of its own, in the chat's hidden pane, so that tmux keeps it alive
//! when the terminal closes.
//!
//! What a harness says and how it is spoken to is a [`Driver`], one per
//! harness, which only turns lines into [`Event`]s and back. The process
//! around it is here and the same for all: it holds the lines written while
//! a turn runs, writes what the timeline shows of the running turn
//! (`drive.json`) and reads what the user asks for (`drive.in`), both in the
//! nitty's folder. It holds a lock on `drive.lock` for as long as it runs:
//! that is how the others know that the chat is driven.
//!
//! It answers an ask itself, without showing it, when the chat's auto-yes or
//! a lasting approval covers it (`approve.rs`).

use crate::approve::Approvals;
use crate::harness::Harness;
use crate::mode;
use crate::nitty::{Nitty, RESUMED, WAITING};
use crate::run::Ctx;
use crate::thread::Entry;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// What the timeline shows of a driven chat: [`Live`], as JSON.
pub const LIVE: &str = "drive.json";
/// What the user asks for: one [`Request`] a line, as JSON.
pub const INBOX: &str = "drive.in";
pub const LOCK: &str = "drive.lock";
/// Set for a driven harness, so that n8s's hooks inside it judge nothing:
/// the line was judged before it was sent.
pub const DRIVEN: &str = "N8S_DRIVEN";

/// How often the inbox is read, and the longest a change waits to be shown.
const TICK: Duration = Duration::from_millis(50);
/// How long the last background job stays listed after it ended: the harness
/// starts a turn of its own a few milliseconds later, and until then the chat
/// must not look finished.
const WAKES: Duration = Duration::from_secs(1);
/// How long a harness told to stop may take before it is killed.
const GRACE: Duration = Duration::from_secs(2);

/// One harness, headless: its flags, and its protocol as lines on stdin and
/// stdout. No I/O here. Every `Vec<String>` is lines for its stdin.
pub trait Driver {
    /// The headless command, from the one for its own screen without the
    /// first message. `known`: the session has a transcript already.
    fn argv(&self, argv: Vec<String>, known: bool) -> Vec<String>;
    /// Sent when the process has started. No line of the user goes before
    /// the driver has read an [`Event::Ready`].
    fn hello(&mut self) -> Vec<String>;
    /// Why a line cannot go to the headless harness (a slash command that
    /// needs its own screen), told to the user.
    fn refuse(&self, line: &str) -> Option<String>;
    /// A line of the user; never called while a turn runs.
    fn line(&mut self, text: &str) -> Vec<String>;
    /// Ends the running turn, not the session.
    fn interrupt(&mut self) -> Vec<String>;
    /// The user's answer to an ask.
    fn answer(&mut self, ask: &Ask, answer: &Answer) -> Vec<String>;
    /// Changes what it asks for (claude's permission mode), in the middle of
    /// a turn too. Nothing for a harness without modes.
    fn mode(&mut self, _mode: &str) -> Vec<String> {
        Vec::new()
    }
    /// One line of its stdout: what happened, and what to send back at once.
    fn read(&mut self, line: &str) -> (Vec<Event>, Vec<String>);
}

/// `/name` of a slash command, not of a path. The same for every harness so
/// far; which ones run is for its driver to say.
pub fn command(line: &str) -> Option<&str> {
    let name = line.trim_start().strip_prefix('/')?.split_whitespace().next()?;
    name.chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':'))
        .then_some(name)
}

/// The driver of a harness, if n8s can drive it headless.
pub fn driver(h: Harness) -> Option<Box<dyn Driver>> {
    match h {
        Harness::Claude => Some(Box::new(crate::drive_claude::Claude::default())),
        Harness::Pi => Some(Box::new(crate::drive_pi::Pi::default())),
    }
}

// Few at a time, and never kept.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// It takes lines now.
    Ready,
    /// A turn began: the last line has arrived, or the harness goes on by
    /// itself.
    Began,
    /// The last line did not get into the session, and why. It is kept,
    /// and sent again with the user's next one.
    Rejected(String),
    /// More of the text being written.
    Text(String),
    /// That text, whole: it replaces the pieces.
    Said(String),
    /// A tool call, folded to one line.
    Tool(String),
    /// A call with this id runs now, and its name as in `Tool`. Said twice
    /// for one call: the first time counts.
    Started(String, String),
    /// It has a result. How it went does not matter here.
    Finished(String),
    /// It waits for the user's answer.
    Ask(Ask),
    /// To be told to the user.
    Note(String),
    /// The jobs that run in the background now, all of them.
    Jobs(Vec<Job>),
    /// The ask with this id needs no answer any more.
    Unasked(String),
    Ended {
        /// The user cut it.
        cut: bool,
        error: Option<String>,
    },
}

/// A question the harness cannot go on without: a permission, or a question
/// of the model.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ask {
    pub id: String,
    /// One line: `Bash: Run the tests`.
    pub title: String,
    /// What the chat wants, in plain words: `run a command`, `edit /a/b`.
    /// Empty when only the title says it.
    #[serde(default)]
    pub wants: String,
    /// The model's own description, which nothing checks.
    #[serde(default)]
    pub about: String,
    /// What `wants` leaves out of the call, to be shown on one line; it may
    /// hold line breaks. Unused when `wants` is empty.
    #[serde(default)]
    pub short: String,
    /// All that would be done: the command, the edit, the plan.
    #[serde(default)]
    pub detail: String,
    /// The shell command it would run, if it is one.
    #[serde(default)]
    pub command: Option<String>,
    /// The command may be approved for good, if its text allows it.
    #[serde(default)]
    pub lasting: bool,
    /// A choice of the user's own, as a question is (a plan): never answered
    /// for them.
    #[serde(default)]
    pub personal: bool,
    /// The kinds of command a lasting approval would cover; it is not
    /// offered without. This and the next three are for `Approvals::mark`.
    #[serde(default)]
    pub kinds: Vec<String>,
    /// Those of them that were not approved yet when it came.
    #[serde(default)]
    pub new_kinds: Vec<String>,
    /// The part that cannot be approved for good, and why.
    #[serde(default)]
    pub no_kind: Option<String>,
    /// Why it is asked whatever was approved: `git push`.
    #[serde(default)]
    pub always_asked: Option<String>,
    /// When it came: the oldest is shown first.
    #[serde(default)]
    pub at: String,
    /// The model's questions. Empty for a permission.
    #[serde(default)]
    pub questions: Vec<Question>,
    /// The call that waits for the answer, if there is one.
    #[serde(default)]
    pub call: String,
    /// The driver's own data, given back to it with the answer.
    #[serde(default)]
    pub data: serde_json::Value,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub text: String,
    /// Each option: its label and what it means.
    #[serde(default)]
    pub options: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    /// This time only.
    Allow,
    Deny,
    /// One reply for each question.
    Replies(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Request {
    Line(String),
    Answer {
        id: String,
        answer: Answer,
    },
    Interrupt,
    /// Yes to all that this chat asks until its turn ends, or no longer.
    Auto(bool),
    /// The permission mode from now on, as claude names it.
    Mode(String),
    /// Ends the harness, and this process.
    Stop,
}

/// The turn as the driver saw it: ahead of the transcript, which gets a
/// reply only once it is whole.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LiveTurn {
    /// When the line was sent; its transcript entry is never older.
    pub at: String,
    pub prompt: String,
    pub entries: Vec<Entry>,
}

/// A job of the harness that goes on without a turn.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Job {
    /// What it does, on one line.
    pub name: String,
    /// When it started, in seconds since the epoch.
    pub since: u64,
    /// A shell command, not a subagent: the harness's own traffic is not its.
    #[serde(default)]
    pub shell: bool,
}

/// A tool call that runs now.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Call {
    pub id: String,
    /// As its line in the timeline: `Bash: Run the tests`.
    pub name: String,
    /// When it started, in seconds since the epoch.
    pub since: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Live {
    pub busy: bool,
    /// When it became busy. Not the turn's own time: a harness may go on by
    /// itself long after the line that began the turn.
    #[serde(default)]
    pub since: String,
    pub turn: Option<LiveTurn>,
    pub asks: Vec<Ask>,
    /// What runs in the background, during a turn and after it.
    #[serde(default)]
    pub jobs: Vec<Job>,
    /// The tool calls of the turn that run now. A subagent's own are not
    /// among them: the call that started it is.
    #[serde(default)]
    pub calls: Vec<Call>,
    /// The harness's process; 0 from an older build.
    #[serde(default)]
    pub harness: u32,
    /// What it asks is answered with a yes until the turn ends.
    #[serde(default)]
    pub auto: bool,
    /// claude was started with the hook that has some commands always asked:
    /// only then may it go into auto mode. False from an older build too,
    /// whose driver does not know [`Request::Mode`].
    #[serde(default)]
    pub gated: bool,
    /// Lines written and not sent yet; the next process sends them when this
    /// one ended before it could.
    pub queue: VecDeque<String>,
    /// Told to the user: a refused line, an error, why the session ended.
    pub note: String,
    /// How much of the inbox was read, in bytes.
    pub read: u64,
}

impl Live {
    pub fn load(n: &Nitty) -> Live {
        fs::read_to_string(n.file(LIVE))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Whole or not at all: it is read while it is written.
    pub fn save(&self, dir: &Path) -> Result<()> {
        let tmp = dir.join("drive.json.new");
        fs::write(&tmp, serde_json::to_string(self)?).with_context(|| format!("writing {}", tmp.display()))?;
        fs::rename(&tmp, dir.join(LIVE)).with_context(|| format!("writing in {}", dir.display()))
    }
}

/// The requests in the inbox from byte `from`, and where the last whole line
/// ends.
pub fn requests(dir: &Path, from: u64) -> (Vec<Request>, u64) {
    let mut text = String::new();
    let read = fs::File::open(dir.join(INBOX)).and_then(|mut f| {
        f.seek(SeekFrom::Start(from))?;
        f.read_to_string(&mut text)
    });
    if read.is_err() {
        return (Vec::new(), from);
    }
    let whole = text.rfind('\n').map_or(0, |i| i + 1);
    let all = text[..whole]
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    (all, from + whole as u64)
}

pub fn request(dir: &Path, r: &Request) -> Result<()> {
    let path = dir.join(INBOX);
    let line = format!("{}\n", serde_json::to_string(r)?);
    // One write: two writers never mix their lines.
    let mut f = fs::OpenOptions::new().create(true).append(true).open(&path)?;
    f.write_all(line.as_bytes())
        .with_context(|| format!("writing {}", path.display()))
}

/// What the process does with events and requests, without its I/O.
struct Session {
    driver: Box<dyn Driver>,
    approvals: Approvals,
    live: Live,
    ready: bool,
    /// A line was rejected: nothing goes before the user writes again.
    held: bool,
    /// Sent, and no sign of it yet: it is kept if the harness ends now.
    unseen: Option<String>,
    /// When the last background job ended, while it is still listed.
    jobless: Option<Instant>,
    /// The last entry is a text still being written.
    writing: bool,
    /// What the `waiting` mark becomes: its content, or none to remove it.
    mark: Option<Option<&'static str>>,
}

impl Session {
    fn new(driver: Box<dyn Driver>, approvals: Approvals) -> Session {
        Session {
            driver,
            approvals,
            live: Live::default(),
            ready: false,
            held: false,
            unseen: None,
            jobless: None,
            writing: false,
            mark: None,
        }
    }

    /// Sends the next queued line, when no turn runs.
    fn next(&mut self) -> Vec<String> {
        while self.ready && !self.held && !self.live.busy {
            let Some(line) = self.live.queue.pop_front() else { break };
            if let Some(why) = self.driver.refuse(&line) {
                self.live.note = why;
                continue;
            }
            self.live.note.clear();
            self.begin();
            self.live.turn = Some(LiveTurn {
                at: crate::clock::now_ms(),
                prompt: line.clone(),
                entries: Vec::new(),
            });
            self.writing = false;
            self.mark = Some(None);
            let out = self.driver.line(&line);
            self.unseen = Some(line);
            return out;
        }
        Vec::new()
    }

    fn entry(&mut self, e: Entry, writing: bool) {
        let entries = &mut self.live.turn.get_or_insert_default().entries;
        if self.writing && matches!(e, Entry::Assistant(_)) {
            entries.pop();
        }
        entries.push(e);
        self.writing = writing;
    }

    /// Answers what waits and is covered now; what to send for it.
    fn sweep(&mut self) -> Vec<String> {
        let asks = std::mem::take(&mut self.live.asks);
        let (yes, wait) = asks.into_iter().partition(|a| self.approvals.allows(a, self.live.auto));
        self.live.asks = wait;
        let yes: Vec<Ask> = yes;
        yes.iter().flat_map(|a| self.driver.answer(a, &Answer::Allow)).collect()
    }

    /// The lasting approvals may have changed, by any chat.
    fn approved(&mut self) -> Vec<String> {
        if !self.live.asks.is_empty() && self.approvals.refresh() {
            self.sweep()
        } else {
            Vec::new()
        }
    }

    /// A turn runs. Said twice for one turn: the first time counts.
    fn begin(&mut self) {
        if !self.live.busy {
            self.live.busy = true;
            self.live.since = crate::clock::now_ms();
        }
    }

    /// Nothing runs in the background any more.
    fn jobs_over(&mut self) {
        self.jobless = None;
        self.live.jobs.clear();
    }

    /// The harness did not go on by itself after its last job.
    fn settle(&mut self, now: Instant) {
        if self.jobless.is_some_and(|at| now.duration_since(at) >= WAKES) {
            self.jobs_over();
        }
    }

    /// The turn is over, however it ended.
    fn over(&mut self) {
        self.live.busy = false;
        self.live.auto = false;
        self.live.asks.clear();
        // A turn that was cut gives no results.
        self.live.calls.clear();
    }

    /// What happened; what to send back for it.
    fn event(&mut self, e: Event) -> Vec<String> {
        self.unseen = self
            .unseen
            .take()
            .filter(|_| matches!(e, Event::Ready | Event::Jobs(_)));
        match e {
            Event::Ready => self.ready = true,
            Event::Began => {
                self.begin();
                if self.jobless.is_some() {
                    self.jobs_over();
                }
                self.mark = Some(None);
            }
            Event::Rejected(why) => {
                self.over();
                self.held = true;
                if let Some(t) = self.live.turn.take() {
                    self.live.queue.push_front(t.prompt);
                }
                self.live.note = why;
                // No turn ended.
                self.mark = Some(Some(RESUMED));
            }
            Event::Text(more) => {
                if self.writing
                    && let Some(Entry::Assistant(t)) = self.live.turn.get_or_insert_default().entries.last_mut()
                {
                    t.push_str(&more);
                } else if !more.trim().is_empty() {
                    self.entry(Entry::Assistant(more.trim_start().to_string()), true);
                }
            }
            Event::Said(t) => self.entry(Entry::Assistant(t), false),
            Event::Tool(t) => self.entry(Entry::Tool(t), false),
            Event::Started(id, name) => {
                if self.live.calls.iter().all(|c| c.id != id) {
                    let since = crate::clock::seconds();
                    self.live.calls.push(Call { id, name, since });
                }
            }
            Event::Finished(id) => self.live.calls.retain(|c| c.id != id),
            Event::Ask(mut a) => {
                a.at = crate::clock::now_ms();
                self.approvals.refresh();
                self.approvals.mark(&mut a);
                self.live.asks.push(a);
                return self.sweep();
            }
            Event::Note(t) => self.live.note = t,
            Event::Jobs(jobs) if jobs.is_empty() && !self.live.busy && !self.live.jobs.is_empty() => {
                self.jobless.get_or_insert_with(Instant::now);
            }
            Event::Jobs(jobs) => {
                self.jobless = None;
                self.live.jobs = jobs;
            }
            Event::Unasked(id) => self.live.asks.retain(|a| a.id != id),
            Event::Ended { cut, error } => {
                self.over();
                self.writing = false;
                if let Some(e) = error {
                    self.live.note = e;
                }
                // A cut turn waits for the user too, but it did not end.
                self.mark = Some(Some(if cut { RESUMED } else { "" }));
            }
        }
        Vec::new()
    }

    /// A line on the harness's stdout; what to send back.
    fn read(&mut self, line: &str) -> Vec<String> {
        let (events, mut out) = self.driver.read(line);
        for e in events {
            out.extend(self.event(e));
        }
        out
    }

    fn request(&mut self, r: Request) -> Vec<String> {
        match r {
            Request::Line(l) => {
                self.held = false;
                self.live.queue.push_back(l);
            }
            Request::Answer { id, answer } => {
                if let Some(i) = self.live.asks.iter().position(|a| a.id == id) {
                    let ask = self.live.asks.remove(i);
                    // It runs from now on: the wait was the user's.
                    if let Some(c) = self.live.calls.iter_mut().find(|c| c.id == ask.call) {
                        c.since = crate::clock::seconds();
                    }
                    return self.driver.answer(&ask, &answer);
                }
            }
            Request::Interrupt if self.live.busy => return self.driver.interrupt(),
            // It holds for a turn: without one there is nothing to hold for.
            Request::Auto(on) => {
                self.live.auto = on && self.live.busy;
                return self.sweep();
            }
            // Never out of n8s's sight: without the hook, pushes would run unasked.
            Request::Mode(m) if self.live.gated || m == mode::OFF => return self.driver.mode(&m),
            Request::Mode(_) | Request::Interrupt | Request::Stop => {}
        }
        Vec::new()
    }

    /// The harness ended: what it never got waits for the next process.
    fn ended(&mut self, why: Option<String>) {
        self.over();
        self.jobs_over();
        self.live.harness = 0;
        if let Some(l) = self.unseen.take() {
            self.live.queue.push_front(l);
        }
        if let Some(w) = why {
            self.live.note = w;
        }
    }
}

/// Takes the chat's lock; none when another process drives it.
fn lock(dir: &Path) -> Result<Option<fs::File>> {
    let f = fs::File::create(dir.join(LOCK))?;
    // `driven` holds it for an instant when it asks.
    for _ in 0..50 {
        if f.try_lock().is_ok() {
            return Ok(Some(f));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(None)
}

/// Whether the chat's harness runs headless now.
pub fn driven(n: &Nitty) -> bool {
    // Never created here: asking about a chat leaves nothing in its folder.
    fs::File::open(n.file(LOCK)).is_ok_and(|f| matches!(f.try_lock_shared(), Err(fs::TryLockError::WouldBlock)))
}

/// Whether the chat has jobs in the background: its session must not end.
pub fn has_jobs(n: &Nitty) -> bool {
    driven(n) && !Live::load(n).jobs.is_empty()
}

fn spawn(argv: &[String]) -> Result<Child> {
    let mut c = Command::new(&argv[0]);
    c.args(&argv[1..])
        .env(DRIVEN, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "linux")]
    // SAFETY: prctl is async-signal-safe. The harness ends with this process,
    // however that ends: it never goes on with nobody to answer it.
    unsafe {
        c.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    c.spawn().with_context(|| format!("could not run {}", argv[0]))
}

/// The harness's stdout, line by line; closed when it ends.
fn lines_of(out: impl Read + Send + 'static) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).split(b'\n') {
            let Ok(line) = line else { break };
            if tx.send(String::from_utf8_lossy(&line).into_owned()).is_err() {
                break;
            }
        }
    });
    rx
}

fn send(to: &mut Option<ChildStdin>, lines: Vec<String>) {
    // A harness that ended is seen on its stdout.
    if let Some(to) = to {
        for l in lines {
            let _ = to.write_all(format!("{l}\n").as_bytes());
        }
        let _ = to.flush();
    }
}

/// Ends the harness: at once in the middle of a turn, else by closing its
/// stdin, and by force when it does not end.
fn stop(child: &mut Child, busy: bool) {
    let pid = child.id() as libc::pid_t;
    let started = Instant::now();
    let mut told = false;
    while matches!(child.try_wait(), Ok(None)) {
        if !told && (busy || started.elapsed() > GRACE / 2) {
            told = true;
            // SAFETY: our own child, not waited for yet, so the pid is its.
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
        if started.elapsed() > GRACE {
            let _ = child.kill();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn run(ctx: &Ctx, id: u32, mut argv: Vec<String>) -> Result<()> {
    let n = ctx.store.get(id)?;
    let Some(_lock) = lock(&n.dir)? else { return Ok(()) };
    let harness = Harness::parse(n.meta.harness.as_deref().unwrap_or_default())?;
    let mut s = Session::new(
        driver(harness).with_context(|| format!("no headless driver for chat {id}"))?,
        Approvals::new(&ctx.store),
    );
    s.live.gated = harness == Harness::Claude && crate::shift::gated(&argv);
    if harness == Harness::Claude {
        // alt+m may have come since the command was made; from here on, with
        // the lock held, it tells this process.
        let mode = ctx
            .launch_settings()?
            .permission_mode
            .filter(|m| s.live.gated || m != mode::AUTO);
        crate::drive_claude::set_mode(&mut argv, mode.as_deref());
    }
    println!("chat {id} runs headless: its conversation is in the timeline.");
    let mut child = match spawn(&argv) {
        Ok(c) => c,
        Err(e) => {
            return leave(s, &n.dir, Some(format!("{e:#}")));
        }
    };
    s.live.harness = child.id();
    let mut to = child.stdin.take();
    let out = lines_of(child.stdout.take().context("stdout")?);
    let err = lines_of(child.stderr.take().context("stderr")?);
    send(&mut to, s.driver.hello());
    let mut shown = Live::default();
    s.live.save(&n.dir)?;
    let mut stopped = false;
    let mut last_error = String::new();
    'run: loop {
        let mut lines = match out.recv_timeout(TICK) {
            Ok(l) => vec![l],
            Err(RecvTimeoutError::Timeout) => Vec::new(),
            Err(RecvTimeoutError::Disconnected) => break,
        };
        // All that is there, then one write of the state.
        lines.extend(out.try_iter().take(500));
        let starting = !s.ready;
        for l in lines {
            let back = s.read(&l);
            send(&mut to, back);
        }
        if let Some(l) = err.try_iter().filter(|l| !l.trim().is_empty()).last() {
            last_error = l;
        }
        // It started: what it warned of on the way is not why it ends.
        if starting && s.ready {
            last_error.clear();
        }
        let (requests, read) = requests(&n.dir, s.live.read);
        s.live.read = read;
        for r in requests {
            // What came before a stop is kept, what comes after is not lost:
            // the rest of the queue waits for the next process.
            stopped |= r == Request::Stop;
            let back = s.request(r);
            send(&mut to, back);
        }
        if stopped {
            break 'run;
        }
        s.settle(Instant::now());
        let back = s.approved();
        send(&mut to, back);
        let next = s.next();
        // Before the line is sent: a quick turn may end before the next write.
        match s.mark.take() {
            Some(Some(text)) => fs::write(n.file(WAITING), text)?,
            Some(None) => drop(fs::remove_file(n.file(WAITING))),
            None => {}
        }
        if s.live != shown {
            s.live.save(&n.dir)?;
            shown = s.live.clone();
        }
        send(&mut to, next);
    }
    drop(to);
    stop(&mut child, s.live.busy || !stopped);
    let status = child.wait()?;
    std::thread::sleep(Duration::from_millis(20));
    if let Some(l) = err.try_iter().filter(|l| !l.trim().is_empty()).last() {
        last_error = l;
    }
    let why = (!stopped).then(|| match last_error.trim() {
        "" => format!("the session ended ({status}); write to resume it"),
        e => format!("the session ended ({status}): {e}"),
    });
    leave(s, &n.dir, why)
}

/// The last thing the process writes: why it ended, and every line it never
/// sent, also those that came while it was ending.
fn leave(mut s: Session, dir: &Path, why: Option<String>) -> Result<()> {
    s.ended(why);
    let (last, read) = requests(dir, s.live.read);
    s.live.read = read;
    s.live.queue.extend(
        last.into_iter()
            .filter_map(|r| if let Request::Line(l) = r { Some(l) } else { None }),
    );
    s.live.save(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nitty::Store;

    /// Says what it is told, one event per line: `ready`, `said x`, `end`.
    #[derive(Default)]
    struct Echo;

    impl Driver for Echo {
        fn argv(&self, argv: Vec<String>, _: bool) -> Vec<String> {
            argv
        }
        fn hello(&mut self) -> Vec<String> {
            Vec::new()
        }
        fn refuse(&self, line: &str) -> Option<String> {
            line.starts_with('/').then(|| format!("no {line}"))
        }
        fn line(&mut self, text: &str) -> Vec<String> {
            vec![text.to_string()]
        }
        fn interrupt(&mut self) -> Vec<String> {
            vec!["INT".into()]
        }
        fn answer(&mut self, ask: &Ask, answer: &Answer) -> Vec<String> {
            vec![format!("{} {answer:?}", ask.id)]
        }
        fn mode(&mut self, mode: &str) -> Vec<String> {
            vec![format!("MODE {mode}")]
        }
        fn read(&mut self, line: &str) -> (Vec<Event>, Vec<String>) {
            let e = match line.split_once(' ').unwrap_or((line, "")) {
                ("ready", _) => Event::Ready,
                ("began", _) => Event::Began,
                ("rejected", why) => Event::Rejected(why.into()),
                ("text", t) => Event::Text(t.into()),
                ("said", t) => Event::Said(t.into()),
                ("tool", t) => Event::Tool(t.into()),
                // `start 1 Bash: ls`, `finish 1`.
                ("start", t) => {
                    let (id, name) = t.split_once(' ').unwrap();
                    Event::Started(id.into(), name.into())
                }
                ("finish", id) => Event::Finished(id.into()),
                // `ask 7 cargo test`; without a command, a question.
                ("ask", what) => {
                    let (id, command) = what
                        .split_once(' ')
                        .map_or((what, None), |(id, c)| (id, Some(c.to_string())));
                    let questions = if command.is_none() {
                        vec![Question::default()]
                    } else {
                        Vec::new()
                    };
                    Event::Ask(Ask {
                        id: id.into(),
                        wants: "run".into(),
                        command,
                        lasting: true,
                        questions,
                        ..Ask::default()
                    })
                }
                // `jobs a b`: both run; `jobs`: none does.
                ("jobs", all) => Event::Jobs(
                    all.split_whitespace()
                        .map(|j| Job {
                            name: j.into(),
                            since: 5,
                            shell: true,
                        })
                        .collect(),
                ),
                (_, cut) => Event::Ended {
                    cut: !cut.is_empty(),
                    error: None,
                },
            };
            (vec![e], Vec::new())
        }
    }

    fn session() -> Session {
        session_in(&store()).0
    }

    fn store() -> Store {
        Store::init(&tempfile::tempdir().unwrap().keep()).unwrap()
    }

    fn session_in(store: &Store) -> (Session, &Store) {
        (Session::new(Box::new(Echo), Approvals::new(store)), store)
    }

    fn waits(s: &Session) -> Vec<&str> {
        s.live.asks.iter().map(|a| a.id.as_str()).collect()
    }

    #[test]
    fn jobs_outlive_their_turn_and_end_with_the_harness() {
        let mut s = session();
        let names = |s: &Session| s.live.jobs.iter().map(|j| j.name.clone()).collect::<Vec<_>>();
        for l in ["ready", "began", "jobs a", "jobs a b", "end"] {
            s.read(l);
        }
        assert_eq!((names(&s), s.live.busy), (vec!["a".to_string(), "b".into()], false));
        // A line goes at once, and news of a job is no sign that it arrived.
        s.request(Request::Line("hi".into()));
        assert_eq!(s.next(), ["hi"]);
        s.read("jobs b");
        assert_eq!(s.unseen.as_deref(), Some("hi"));
        s.read("said x");
        s.read("end");
        // The last one ended: listed until the harness goes on by itself.
        s.read("jobs");
        s.settle(Instant::now());
        assert_eq!(names(&s), ["b"]);
        s.read("began");
        assert!(names(&s).is_empty() && s.live.busy);
        // In a turn it goes at once; without a turn after it, a little later.
        s.read("jobs c");
        s.read("jobs");
        assert!(names(&s).is_empty());
        s.read("jobs d");
        s.read("end");
        s.read("jobs");
        s.settle(Instant::now() + WAKES);
        assert!(names(&s).is_empty());
        s.read("jobs e");
        s.ended(None);
        assert!(names(&s).is_empty());
    }

    #[test]
    fn a_state_of_an_older_build_has_no_jobs_and_no_calls() {
        let mut v = serde_json::to_value(Live {
            note: "x".into(),
            jobs: vec![Job::default()],
            calls: vec![Call::default()],
            harness: 7,
            ..Live::default()
        })
        .unwrap();
        for new in ["jobs", "calls", "harness"] {
            v.as_object_mut().unwrap().remove(new).unwrap();
        }
        assert_eq!(
            serde_json::from_value::<Live>(v).unwrap(),
            Live {
                note: "x".into(),
                ..Live::default()
            }
        );
    }

    #[test]
    fn calls_run_from_their_start_to_their_result() {
        let mut s = session();
        let ids = |s: &Session| s.live.calls.iter().map(|c| c.id.clone()).collect::<Vec<_>>().join(" ");
        for l in [
            "ready",
            "began",
            "start 1 Bash: a",
            "start 2 Bash: b",
            "start 1 Bash: a",
        ] {
            s.read(l);
        }
        assert_eq!(ids(&s), "1 2");
        assert_eq!(s.live.calls[0].name, "Bash: a");
        assert!(s.live.calls[0].since > 0);
        // In any order, and one that is not known changes nothing.
        s.read("finish 1");
        s.read("finish 9");
        assert_eq!(ids(&s), "2");
        // A call that waited for the user counts from the answer.
        s.live.calls[0].since = 5;
        s.read("ask 7");
        s.live.asks[0].call = "2".into();
        s.request(Request::Answer {
            id: "7".into(),
            answer: Answer::Allow,
        });
        assert!(s.live.calls[0].since > 5);
        // The end of the turn ends what had no result.
        s.read("end cut");
        assert_eq!(ids(&s), "");
        s.read("began");
        s.read("start 3 Bash: c");
        s.ended(None);
        assert_eq!(ids(&s), "");
    }

    #[test]
    fn only_a_gated_session_goes_into_auto_mode() {
        let mut s = session();
        let mode = |m: &str| Request::Mode(m.into());
        assert!(s.request(mode(mode::AUTO)).is_empty());
        assert_eq!(s.request(mode(mode::OFF)), ["MODE default"], "off is always safe");
        s.live.gated = true;
        assert_eq!(s.request(mode(mode::AUTO)), ["MODE auto"]);
        s.read("began");
        assert_eq!(
            s.request(mode(mode::OFF)),
            ["MODE default"],
            "in the middle of a turn too"
        );
        assert!(s.live.busy);
    }

    #[test]
    fn auto_yes_answers_what_waits_and_what_comes_until_the_turn_ends() {
        let mut s = session();
        assert!(
            s.request(Request::Auto(true)).is_empty() && !s.live.auto,
            "no turn runs"
        );
        for l in ["began", "ask 1 ls", "ask 2", "ask 3 git push", "ask 4 make"] {
            assert!(s.read(l).is_empty());
        }
        assert_eq!(s.request(Request::Auto(true)), ["1 Allow", "4 Allow"]);
        assert_eq!(waits(&s), ["2", "3"], "a question and a push stay");
        assert_eq!(s.read("ask 5 rm a"), ["5 Allow"]);
        assert!(s.read("ask 6 rm -fr /x").is_empty() && s.read("ask 7 cd x && git -C y push").is_empty());
        s.request(Request::Auto(false));
        assert!(s.read("ask 8 ls").is_empty(), "turned off");
        s.request(Request::Auto(true));
        s.read("end");
        assert!(!s.live.auto && s.live.asks.is_empty());
        s.read("began");
        assert!(s.read("ask 9 ls").is_empty(), "the next turn asks again");
        s.request(Request::Auto(true));
        s.ended(None);
        assert!(!s.live.auto);
    }

    #[test]
    fn a_lasting_approval_answers_what_waits_in_every_chat() {
        let store = store();
        let ((mut a, _), (mut b, _)) = (session_in(&store), session_in(&store));
        for s in [&mut a, &mut b] {
            s.read("began");
            for l in [
                "ask 1 cargo test x",
                "ask 2 cargo test && git push",
                "ask 3 cargo run",
                "ask 4",
            ] {
                assert!(s.read(l).is_empty() && s.approved().is_empty());
            }
            assert!(s.live.asks.iter().all(|a| !a.at.is_empty()));
        }
        crate::approve::add(&store, &["cargo test".to_string()]).unwrap();
        for s in [&mut a, &mut b] {
            assert_eq!(s.approved(), ["1 Allow"]);
            assert_eq!(waits(s), ["2", "3", "4"]);
            assert_eq!(s.read("ask 5 cargo test y 2>&1"), ["5 Allow"], "from now on");
            s.read("end");
            s.read("began");
            assert_eq!(s.read("ask 6 cargo test"), ["6 Allow"], "also in the next turn");
        }
        crate::approve::remove(&store, "cargo test").unwrap();
        assert!(a.read("ask 7 cargo test").is_empty());
    }

    #[test]
    fn a_line_waits_for_the_harness_and_for_the_turn_before_it() {
        let mut s = session();
        s.request(Request::Line("a".into()));
        s.request(Request::Line("/x".into()));
        s.request(Request::Line("b".into()));
        assert!(s.next().is_empty(), "not ready");
        s.read("ready");
        assert_eq!(s.next(), ["a"]);
        assert_eq!(s.mark.take(), Some(None), "no longer waiting");
        assert!(s.next().is_empty(), "a turn runs");
        s.read("end");
        assert_eq!(s.mark.take(), Some(Some("")));
        assert_eq!(s.next(), ["b"], "the refused line is skipped");
        s.read("end cut");
        assert_eq!(s.mark.take(), Some(Some(RESUMED)), "a cut turn never starts a build");
        s.request(Request::Line("/x".into()));
        assert!(s.next().is_empty());
        assert_eq!((s.live.note.as_str(), s.live.busy), ("no /x", false));
    }

    #[test]
    fn a_text_grows_then_is_replaced_by_the_whole() {
        let mut s = session();
        for l in [
            "ready",
            "began",
            "text  Hel",
            "text lo",
            "tool Bash: ls",
            "text Do",
            "said Done.",
            "said More.",
        ] {
            s.read(l);
        }
        let e = &s.live.turn.as_ref().unwrap().entries;
        assert_eq!(
            e[..],
            [
                Entry::Assistant("Hello".into()),
                Entry::Tool("Bash: ls".into()),
                Entry::Assistant("Done.".into()),
                Entry::Assistant("More.".into())
            ]
        );
    }

    #[test]
    fn an_ask_is_answered_once_and_an_interrupt_needs_a_turn() {
        let mut s = session();
        assert!(s.request(Request::Interrupt).is_empty());
        s.read("began");
        s.read("ask 7");
        let allow = Request::Answer {
            id: "7".into(),
            answer: Answer::Allow,
        };
        assert_eq!(s.request(allow.clone()), ["7 Allow"]);
        assert!(s.request(allow).is_empty() && s.live.asks.is_empty());
        assert_eq!(s.request(Request::Interrupt), ["INT"]);
    }

    #[test]
    fn a_line_the_harness_never_took_is_kept() {
        let mut s = session();
        s.read("ready");
        s.request(Request::Line("a".into()));
        s.request(Request::Line("b".into()));
        s.next();
        s.ended(Some("gone".into()));
        assert_eq!(
            (s.live.queue.make_contiguous().to_vec(), s.live.note.as_str()),
            (vec!["a".to_string(), "b".into()], "gone")
        );
        // Seen to have begun, it is in the session.
        let mut s = session();
        s.read("ready");
        s.request(Request::Line("a".into()));
        s.next();
        s.read("began");
        s.ended(None);
        assert!(s.live.queue.is_empty());
    }

    #[test]
    fn a_rejected_line_is_kept_and_goes_with_the_next_one() {
        let mut s = session();
        s.read("ready");
        s.request(Request::Line("a".into()));
        assert_eq!(s.next(), ["a"]);
        s.read("rejected no key");
        assert_eq!(s.mark.take(), Some(Some(RESUMED)));
        assert!(s.next().is_empty() && s.live.turn.is_none(), "not again by itself");
        assert_eq!(
            (s.live.queue.len(), s.live.note.as_str(), s.live.busy),
            (1, "no key", false)
        );
        s.request(Request::Line("b".into()));
        assert_eq!(s.next(), ["a"]);
        s.read("end");
        assert_eq!(s.next(), ["b"]);
    }

    #[test]
    fn the_inbox_is_read_by_whole_lines() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(requests(dir.path(), 0), (Vec::new(), 0));
        request(dir.path(), &Request::Line("two\nlines".into())).unwrap();
        request(
            dir.path(),
            &Request::Answer {
                id: "x".into(),
                answer: Answer::Replies(vec!["Tea".into()]),
            },
        )
        .unwrap();
        let (all, at) = requests(dir.path(), 0);
        assert_eq!(
            all,
            [
                Request::Line("two\nlines".into()),
                Request::Answer {
                    id: "x".into(),
                    answer: Answer::Replies(vec!["Tea".into()])
                }
            ]
        );
        fs::OpenOptions::new()
            .append(true)
            .open(dir.path().join(INBOX))
            .unwrap()
            .write_all(b"\"stop\"")
            .unwrap();
        assert_eq!(requests(dir.path(), at), (Vec::new(), at), "half a line");
    }
}
