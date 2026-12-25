//! Chats without a harness's screen (The composer, point 5, step b), when
//! `headless = true`. The right side is then one pane, the timeline with
//! n8s's own input (`home.rs`), and each chat's harness runs headless in a
//! hidden pane (`drive.rs`). Here: which chats that holds for, how a line
//! gets to one, and the change to the harness's own screen and back.
//!
//! A session is never in two processes. A chat has one pane, a driver holds
//! the chat's lock while it runs, and a change ends one process before the
//! other starts. A harness without a driver would keep its own screen, as
//! with `headless = false`; claude and pi both have one.

use crate::classify::Verdict;
use crate::config::Layer;
pub use crate::drive::driven;
use crate::drive::{self, INBOX, LIVE, Live, Request};
use crate::driver;
use crate::entry::Entry;
use crate::flow::Flows;
use crate::harness::Harness;
use crate::held;
use crate::nitty::{Nitty, State, WAITING};
use crate::run::{self, Ctx, Opened};
use crate::shift;
use crate::store::Store;
use crate::thread;
use crate::tmux::{BUILD, ID, Pane, ROLE, STATE, Workspace, build_of};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

/// The role of the pane with the timeline and n8s's input.
pub const HOME: &str = "home";
/// Where the next line goes: written by the sidebar and by the pane itself.
const TARGET: &str = "target";
/// The last empty start: when it was, then a line for each chat chosen since.
const START: &str = "start";
/// How long a process may take to start or to end.
const PATIENCE: Duration = Duration::from_secs(5);
/// While a turn runs, asked again within this, a close cuts it.
pub const CONFIRM: Duration = Duration::from_secs(3);
/// The conversation whose close was asked for while a turn ran; the file's time is
/// when.
const ASKED: &str = "close-asked";
/// The last thing the line under the input has to say.
const TOLD: &str = "told.json";

/// Where the input's next line goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Chat(u32),
    /// A new chat; on the other harness than the configured one if `other`.
    New {
        other: bool,
    },
}

fn target_path(store: &Store) -> PathBuf {
    store.dir().join(TARGET)
}

pub fn target(store: &Store) -> Option<Target> {
    match fs::read_to_string(target_path(store)).ok()?.trim() {
        "new" => Some(Target::New { other: false }),
        "new other" => Some(Target::New { other: true }),
        id => id.parse().ok().map(Target::Chat),
    }
}

/// An empty start of `n8s` (The composer, point 20). The right side shows
/// only the conversations written in or chosen since.
#[derive(Debug, Clone, PartialEq)]
pub struct Start {
    /// In milliseconds since the epoch, as [`Nitty::last_write`].
    pub at: u64,
    pub chosen: BTreeSet<u32>,
}

/// None when n8s never started empty here: every conversation is shown.
pub fn started(store: &Store) -> Option<Start> {
    let text = fs::read_to_string(store.dir().join(START)).ok()?;
    let mut lines = text.lines();
    let at = lines.next()?.parse().ok()?;
    Some(Start {
        at,
        chosen: lines.filter_map(|l| l.parse().ok()).collect(),
    })
}

/// Starts empty: a new prompt, and nothing chosen. The panes may be running;
/// they see it by its time. The target goes first: whoever sees the start
/// finds the new prompt there.
pub fn begin(store: &Store) -> Result<()> {
    set_target(store, Target::New { other: false })?;
    crate::selected::select(store, None)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    crate::store::replace(&store.dir().join(START), &format!("{now}\n"))
}

pub fn set_target(store: &Store, t: Target) -> Result<()> {
    // Every choice of a chat comes through here.
    if let Target::Chat(id) = t
        && started(store).is_some_and(|s| !s.chosen.contains(&id))
    {
        writeln!(fs::File::options().append(true).open(store.dir().join(START))?, "{id}")?;
    }
    let text = match t {
        Target::Chat(id) => id.to_string(),
        Target::New { other: false } => "new".into(),
        Target::New { other: true } => "new other".into(),
    };
    Ok(fs::write(target_path(store), text)?)
}

fn running(p: &Pane) -> bool {
    p.state == "running" && !p.dead
}

/// Whether n8s holds the chat's conversation itself: it is driven now, or
/// would be at the next line. Not while its harness has its own screen.
pub fn takes(ctx: &Ctx, n: &Nitty) -> Result<bool> {
    if driven(n) {
        return Ok(true);
    }
    Ok(drives(ctx, n, &Layer::default())? && !ctx.tmux.pane_of(n.id)?.is_some_and(|p| running(&p)))
}

/// Whether the next process of this chat is a driver.
pub fn drives(ctx: &Ctx, n: &Nitty, cli: &Layer) -> Result<bool> {
    if !ctx.launch_settings()?.headless {
        return Ok(false);
    }
    Ok(drive::driver(Harness::parse(&ctx.settings(n, cli.clone())?.harness)?).is_some())
}

fn wait(what: &str, mut ok: impl FnMut() -> Result<bool>) -> Result<()> {
    let started = Instant::now();
    while !ok()? {
        if started.elapsed() > PATIENCE {
            bail!("{what} takes too long; try again");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// Starts or resumes the chat's harness headless, in a hidden pane, and
/// gives it `message`. `run::open` calls it for a chat [`drives`] holds for.
pub fn open(ctx: &Ctx, id: u32, cli: Layer, message: Option<&str>) -> Result<(Opened, String)> {
    // The input and the sidebar may both open a chat: one after the other.
    let one = fs::File::create(ctx.store.dir().join("open.lock"))?;
    one.lock()?;
    let n = ctx.store.get(id)?;
    if let Some(p) = ctx.tmux.pane_of(id)?.filter(|p| running(p) || driven(&n)) {
        if let Some(m) = message.filter(|_| driven(&n)) {
            line(ctx, &n, m)?;
        }
        return Ok((Opened::Live, p.id));
    }
    // A slash command goes alone: nothing is added to it.
    let alone = message.filter(|m| n.meta.state != State::Proposed && driver::command(m).is_some());
    let known = thread::path_of(&ctx.store.root, &n).is_some_and(|p| p.is_file());
    let (opened, mut spec) = run::prepare(ctx, id, cli, message.filter(|_| alone.is_none()))?;
    let n = ctx.store.get(id)?;
    let harness = Harness::parse(n.meta.harness.as_deref().unwrap_or_default())?;
    let driver = drive::driver(harness).context("no headless driver")?;
    let first = spec
        .argv
        .iter()
        .position(|a| a == "--")
        .map(|at| spec.argv.split_off(at).remove(1));

    // What the last process never sent goes before the new line.
    let old = Live::load(&n);
    let (unread, _) = drive::requests(&n.dir, old.read);
    let unsent = old
        .queue
        .into_iter()
        .map(Request::Line)
        .chain(unread.into_iter().filter(|r| matches!(r, Request::Line(_))));
    let mut inbox = String::new();
    for r in unsent.chain(first.or(alone.map(String::from)).map(Request::Line)) {
        inbox.push_str(&serde_json::to_string(&r)?);
        inbox.push('\n');
    }
    Live::default().save(&n.dir)?;
    fs::write(n.file(INBOX), inbox)?;

    let mut argv = vec![ctx.exe(), "drive".into(), id.to_string(), "--".into()];
    argv.extend(driver.argv(spec.argv, known));
    let mut env = ctx.pane_env();
    env.extend(spec.env);
    let id_text = id.to_string();
    let tags = [(ID, id_text.as_str()), (ROLE, "nitty"), (STATE, "running")];
    // A pane left from the harness's own screen shows a card: it goes.
    let old = ctx.tmux.pane_of(id)?;
    let pane = match ctx
        .tmux
        .launch(&run::window_name(&n), &ctx.store.root, &argv, &env, &tags)
    {
        Ok(p) => p,
        // A process that ended at once took its pane with it. The line is
        // kept, as after any end; the timeline says why.
        Err(e) => {
            let mut live = Live::load(&n);
            if live.note.is_empty() {
                let (unread, read) = drive::requests(&n.dir, 0);
                live.queue = unread
                    .into_iter()
                    .filter_map(|r| if let Request::Line(l) = r { Some(l) } else { None })
                    .collect();
                (live.read, live.note) = (read, format!("the session did not start: {e:#}"));
                live.save(&n.dir)?;
            }
            String::new()
        }
    };
    if let Some(p) = old {
        if ctx.tmux.workspace()?.is_some_and(|w| w.main == p.id) {
            home(ctx, true)?;
        }
        ctx.tmux.kill(&p.id)?;
    }
    // Held by the lock, not by the pane: a harness that ends at once has
    // left its reason in the chat's folder.
    wait("starting the session", || {
        Ok(pane.is_empty() || driven(&n) || ctx.tmux.pane_of(id)?.is_none())
    })?;
    Ok((opened, pane))
}

/// Gives a line to a driven chat; false when it is not driven.
pub fn line(ctx: &Ctx, n: &Nitty, text: &str) -> Result<bool> {
    if !driven(n) {
        return Ok(false);
    }
    held::through(&ctx.store, n.id, text)?;
    drive::request(&n.dir, &Request::Line(text.trim().to_string()))?;
    Ok(true)
}

/// Gives a line to a chat n8s holds, starting its session if needed.
pub fn send(ctx: &Ctx, id: u32, text: &str) -> Result<()> {
    if !line(ctx, &ctx.store.get(id)?, text)? {
        open(ctx, id, Layer::default(), Some(text))?;
    }
    Ok(())
}

/// Ends a driven chat's process, and waits for that. Does nothing for one
/// that is not driven.
pub fn stop(ctx: &Ctx, n: &Nitty) -> Result<()> {
    if driven(n) {
        drive::request(&n.dir, &Request::Stop)?;
        wait("ending the session", || {
            Ok(!driven(n) && ctx.tmux.pane_of(n.id)?.is_none())
        })?;
    }
    Ok(())
}

/// The chat closes: its process ends, and what was not sent is dropped.
pub fn close(ctx: &Ctx, n: &Nitty) -> Result<()> {
    if driven(n) {
        stop(ctx, n)?;
    }
    for f in [LIVE, INBOX] {
        let _ = fs::remove_file(n.file(f));
    }
    Ok(())
}

/// What the line under the input tells, whichever pane or key asked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Told {
    /// The chat closed: it folds.
    Closed(u32),
    /// Its turn runs: asked again within [`CONFIRM`], it is cut.
    Running(u32),
    Note(String),
}

impl Told {
    pub fn says(&self) -> String {
        match self {
            Told::Closed(id) => format!("{id} closed"),
            Told::Running(id) => format!("{id}: a turn is running: again to cut it and close"),
            Told::Note(s) => s.clone(),
        }
    }
}

/// Tells it under the input, when the timeline has the right side.
pub fn tell(ctx: &Ctx, told: &Told) -> Result<()> {
    if !in_main(ctx)? {
        return Ok(());
    }
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let path = ctx.store.dir().join(TOLD);
    let tmp = path.with_extension(format!("{}.new", std::process::id()));
    fs::write(&tmp, serde_json::to_string(&(at.to_string(), told))?)?;
    Ok(fs::rename(&tmp, path)?)
}

/// What was told last, and a stamp that is new each time.
pub fn last_told(store: &Store) -> Option<(String, Told)> {
    serde_json::from_str(&fs::read_to_string(store.dir().join(TOLD)).ok()?).ok()
}

/// Whether this chat's close was asked for just before. It counts once.
fn asked(store: &Store, id: u32) -> bool {
    let path = store.dir().join(ASKED);
    let soon = fs::metadata(&path)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|e| e < CONFIRM));
    let same = fs::read_to_string(&path).is_ok_and(|s| s.trim() == id.to_string());
    let _ = fs::remove_file(path);
    soon && same
}

/// The one way the user closes a conversation, by any of its chats: `x` in
/// the left pane, Alt+Shift+x and the `✕`s. In the middle of a turn it asks to
/// be called again, from wherever. A closed one only folds, and gives a new
/// prompt. With `headless` off, each chat has its own screen and closes alone.
pub fn ask_close(ctx: &Ctx, id: u32) -> Told {
    let act = || -> Result<Told> {
        let all = ctx.store.all()?;
        let state = all
            .iter()
            .find(|n| n.id == id)
            .with_context(|| format!("no nitty {id}"))?
            .meta
            .state;
        let flows = Flows::new(&all);
        let whole = ctx.launch_settings()?.headless;
        let goes =
            |n: &&Nitty| n.meta.state == State::Open && if whole { flows.together(n.id, id) } else { n.id == id };
        let open: Vec<&Nitty> = all.iter().filter(goes).collect();
        let timeline = in_main(ctx)?;
        if open.is_empty() && !(state == State::Closed && timeline) {
            let told = Told::Note(format!("{id} is not open."));
            tell(ctx, &told)?;
            return Ok(told);
        }
        if !asked(&ctx.store, flows.of(id)) {
            for n in &open {
                if run::busy(ctx, n)? {
                    fs::write(ctx.store.dir().join(ASKED), flows.of(id).to_string())?;
                    let told = Told::Running(n.id);
                    tell(ctx, &told)?;
                    return Ok(told);
                }
            }
        }
        for n in open {
            run::end(ctx, n.id)?;
        }
        if timeline {
            closed(ctx, id)?;
        }
        Ok(Told::Closed(id))
    };
    act().unwrap_or_else(|e| {
        let told = Told::Note(format!("{e:#}"));
        let _ = tell(ctx, &told);
        told
    })
}

/// A chat closed under the timeline. When none of its conversation is open
/// any more, it folds, and an input that wrote to it becomes a new prompt. The target first: the pane reads them the other way
/// round, and where the input writes is never folded.
pub fn closed(ctx: &Ctx, id: u32) -> Result<()> {
    let all = ctx.store.all()?;
    let flows = Flows::new(&all);
    let over = !all
        .iter()
        .any(|n| n.meta.state == State::Open && flows.together(n.id, id));
    if over && target(&ctx.store).is_none_or(|t| matches!(t, Target::Chat(at) if flows.together(at, id))) {
        set_target(&ctx.store, Target::New { other: false })?;
    }
    tell(ctx, &Told::Closed(id))
}

/// Whether a chat waits for an answer: a permission, or a question.
pub fn asks(n: &Nitty) -> bool {
    n.meta.state == State::Open && driven(n) && !Live::load(n).asks.is_empty()
}

/// Whether the timeline has the right side.
pub fn in_main(ctx: &Ctx) -> Result<bool> {
    let main = ctx.tmux.workspace()?.map(|w| w.main);
    Ok(ctx
        .tmux
        .panes()?
        .iter()
        .any(|p| p.role == HOME && Some(&p.id) == main.as_ref()))
}

/// The chat the input writes to, when the timeline has the right side.
pub fn shown(ctx: &Ctx) -> Result<Option<u32>> {
    let home = in_main(ctx)?;
    Ok(match target(&ctx.store) {
        Some(Target::Chat(id)) if home => Some(id),
        _ => None,
    })
}

/// Puts the timeline in the main area. Returns its pane.
pub fn home(ctx: &Ctx, focus: bool) -> Result<String> {
    let pane = match ctx.tmux.panes()?.into_iter().find(|p| p.role == HOME && !p.dead) {
        Some(p) => p.id,
        None => {
            let build = build_of(&ctx.exe()).unwrap_or_default();
            ctx.tmux.launch(
                "timeline",
                &ctx.store.root,
                &[ctx.exe(), HOME.into()],
                &ctx.pane_env(),
                &[(BUILD, &build), (ROLE, HOME)],
            )?
        }
    };
    ctx.tmux.show(&pane, focus)?;
    Ok(pane)
}

/// Shows the timeline with this target, and gives it the keyboard if `focus`.
pub fn show(ctx: &Ctx, t: Target, focus: bool) -> Result<String> {
    set_target(&ctx.store, t)?;
    home(ctx, focus)
}

/// Fits the workspace to the switch: with it on, the main area is the
/// timeline and there is no second one above it; with it off again, all is as
/// before, and idle driven sessions end, to be resumed in their own screen.
pub fn arrange(ctx: &Ctx, ws: Workspace, on: bool) -> Result<Workspace> {
    let panes = ctx.tmux.panes()?;
    let role = |id: &str| panes.iter().find(|p| p.id == id).map_or("", |p| p.role.as_str());
    let old = panes.iter().find(|p| p.role == HOME);
    if on {
        if let Some(t) = &ws.timeline {
            ctx.tmux.kill(t)?;
        }
        if old.is_none() || role(&ws.main) == "blank" {
            home(ctx, true)?;
        }
    } else if let Some(old) = old {
        if ws.main == old.id {
            let blank = ctx.tmux.launch(
                "new prompt",
                &ctx.store.root,
                &[ctx.exe(), "pane".into()],
                &ctx.pane_env(),
                &[(ROLE, "blank")],
            )?;
            ctx.tmux.show(&blank, true)?;
        }
        ctx.tmux.kill(&old.id)?;
        for n in ctx.store.all()? {
            if n.file(WAITING).exists() && driven(&n) {
                stop(ctx, &n)?;
            }
        }
    } else {
        return Ok(ws);
    }
    ctx.tmux.workspace()?.context("the workspace window is incomplete")
}

/// What became of a line.
#[derive(Debug, Clone, PartialEq)]
pub enum Sent {
    /// It went to the chat.
    Here,
    /// A new subject, or several: it waits a second, then opens a chat.
    Cut,
    /// Over budget: the chat writes a handoff first.
    Budget,
    /// A new prompt with several subjects: it waits a second, then opens a
    /// chat for each.
    Split,
    /// It opened this chat.
    New(u32),
    /// The chat's harness has its own screen, with the line typed in it.
    Screen(u32),
    /// It was `/feedback`: its popup opens.
    Feedback,
}

/// A line of the user, for a chat or for a new one. It is judged here,
/// before any harness has it.
pub fn submit(ctx: &Ctx, t: Target, text: &str) -> Result<Sent> {
    let from = if let Target::Chat(id) = t { Some(id) } else { None };
    if crate::feedback::taken(ctx, from, text)? {
        return Ok(Sent::Feedback);
    }
    let id = match t {
        Target::Chat(id) => id,
        Target::New { other } => {
            let harness = match (other, ctx.default_harness()?.as_str()) {
                (false, _) => None,
                (true, "claude") => Some("pi".to_string()),
                (true, _) => Some("claude".to_string()),
            };
            return Ok(shift::new_prompt(ctx, text, harness, || {})?.map_or(Sent::Split, Sent::New));
        }
    };
    let n = ctx.store.get(id)?;
    if !takes(ctx, &n)? {
        let pane = run::show(ctx, id, true)?;
        ctx.tmux.paste(&pane, text)?;
        return Ok(Sent::Screen(id));
    }
    if n.meta.state != State::Proposed && driver::command(text).is_none() {
        if shift::waiting(&ctx.store, id) {
            bail!("the line before this one still waits for its new chat");
        }
        let transcript = thread::path_of(&ctx.store.root, &n)
            .and_then(|p| fs::read_to_string(p).ok())
            .unwrap_or_default();
        let entries: Vec<Entry> = thread::timed(&n, &transcript).into_iter().map(|(_, e)| e).collect();
        let lines: Vec<String> = entries
            .iter()
            .filter_map(|e| if let Entry::User(t) = e { Some(t.clone()) } else { None })
            .collect();
        match shift::judge(ctx, id, &lines, &shift::last_reply(&entries, text), text)? {
            Verdict::Same => {}
            Verdict::Shift => {
                shift::offer(&ctx.store, id, text)?;
                return Ok(Sent::Cut);
            }
            Verdict::Split(plan) => {
                shift::offer_split(&ctx.store, id, text, &plan)?;
                return Ok(Sent::Cut);
            }
            Verdict::Budget => {
                shift::offer_budget(&ctx.store, id, text)?;
                return Ok(Sent::Budget);
            }
        }
    }
    send(ctx, id, text)?;
    Ok(Sent::Here)
}

#[derive(Debug, PartialEq)]
pub enum Toggled {
    /// The harness's own screen is in the main area.
    Screen,
    Timeline,
    /// Nothing done: a turn runs, which the change would cut.
    Busy,
    /// `headless` is off: every chat has its harness's screen.
    Off,
}

/// Alt+Shift+r: from the timeline to the harness's own screen of chat `id`,
/// and back. The session ends in one and resumes in the other; one without a
/// driver only goes out of view. A turn is cut only if `now`.
pub fn toggle(ctx: &Ctx, id: Option<u32>, now: bool) -> Result<Toggled> {
    let ws = run::workspace(ctx)?;
    if !ctx.launch_settings()?.headless {
        return Ok(Toggled::Off);
    }
    let main = ctx.tmux.panes()?.into_iter().find(|p| p.id == ws.main);
    let busy = |n: &Nitty| !now && !n.file(WAITING).exists();
    if let Some(p) = main.filter(|p| p.role != HOME) {
        let Some(n) = p.nitty.and_then(|id| ctx.store.get(id).ok()) else {
            home(ctx, true)?;
            return Ok(Toggled::Timeline);
        };
        if drives(ctx, &n, &Layer::default())? {
            if running(&p) {
                if busy(&n) {
                    return Ok(Toggled::Busy);
                }
                end_screen(ctx, &p)?;
            }
            show(ctx, Target::Chat(n.id), true)?;
            if ctx.tmux.pane_of(n.id)?.is_some_and(|q| q.id == p.id) {
                ctx.tmux.kill(&p.id)?;
            }
        } else {
            show(ctx, Target::Chat(n.id), true)?;
        }
        return Ok(Toggled::Timeline);
    }
    let Some(id) = id else { return Ok(Toggled::Timeline) };
    let n = ctx.store.get(id)?;
    if driven(&n) {
        if busy(&n) {
            return Ok(Toggled::Busy);
        }
        stop(ctx, &n)?;
    }
    if takes(ctx, &n)? {
        run::open_screen(ctx, id, Layer::default())?;
    }
    run::show(ctx, id, true)?;
    Ok(Toggled::Screen)
}

/// Ends the harness in its own screen, and waits until the pane says so.
fn end_screen(ctx: &Ctx, p: &Pane) -> Result<()> {
    let children = |sig: libc::c_int| -> Result<()> {
        let Some(pid) = p.pid else { return Ok(()) };
        let out = Command::new("pgrep")
            .args(["-P", &pid.to_string()])
            .output()
            .context("running pgrep")?;
        for child in String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| l.trim().parse::<libc::pid_t>().ok())
        {
            // SAFETY: a plain kill, of the harness `n8s pane` runs.
            unsafe { libc::kill(child, sig) };
        }
        Ok(())
    };
    let started = Instant::now();
    children(libc::SIGTERM)?;
    let mut forced = false;
    wait("ending the harness", || {
        if !forced && started.elapsed() > PATIENCE / 2 {
            forced = true;
            children(libc::SIGKILL)?;
        }
        Ok(!ctx.tmux.panes()?.iter().any(|q| q.id == p.id && running(q)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_target_is_kept_for_both_panes() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        assert_eq!(target(&store), None);
        for t in [
            Target::Chat(7),
            Target::New { other: true },
            Target::New { other: false },
        ] {
            set_target(&store, t).unwrap();
            assert_eq!(target(&store), Some(t));
        }
    }

    #[test]
    fn a_start_forgets_what_was_chosen_and_the_target_adds_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        set_target(&store, Target::Chat(7)).unwrap();
        assert_eq!(started(&store), None, "never started empty: nothing is hidden");
        begin(&store).unwrap();
        assert_eq!(target(&store), Some(Target::New { other: false }));
        let first = started(&store).unwrap();
        assert!(first.chosen.is_empty() && first.at > 0);
        for id in [7, 9, 7] {
            set_target(&store, Target::Chat(id)).unwrap();
        }
        assert_eq!(
            started(&store),
            Some(Start {
                chosen: [7, 9].into(),
                ..first
            })
        );
        begin(&store).unwrap();
        assert!(started(&store).unwrap().chosen.is_empty());
    }

    #[test]
    fn a_close_is_confirmed_once_soon_enough_and_for_the_same_chat() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let path = store.dir().join(ASKED);
        let ask = |ago: Duration| {
            fs::write(&path, "7").unwrap();
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(std::time::SystemTime::now() - ago)
                .unwrap();
        };
        assert!(!asked(&store, 7));
        ask(Duration::ZERO);
        assert!(asked(&store, 7) && !asked(&store, 7));
        ask(Duration::ZERO);
        assert!(!asked(&store, 8));
        ask(CONFIRM);
        assert!(!asked(&store, 7));
    }
}
