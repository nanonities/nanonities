//! Chats without a harness's screen, when `headless = true`. The right side
//! is then one pane, the timeline with n8s's own input (`home.rs`), and each
//! chat's harness runs headless in a hidden pane (`drive.rs`). Here: which
//! chats that holds for, how such a process is started, written to and
//! stopped. The change to the harness's own screen and back: `submit.rs`.
//!
//! A session is never in two processes. A chat has one pane, a driver holds
//! the chat's lock while it runs, and a change ends one process before the
//! other starts. A harness without a driver would keep its own screen, as
//! with `headless = false`; claude and pi both have one.

use crate::app::ctx::Ctx;
use crate::app::home_pane::{HOME, home};
use crate::app::launch::{self, Opened};
use crate::app::tmux::{ID, Pane, ROLE, STATE, Workspace, build_of};
use crate::domain::config::Layer;
use crate::domain::nitty::NittyId;
use crate::domain::nitty::{Nitty, State, WAITING};
use crate::harness::drive::{self, INBOX, LIVE, Live, NEXT, Request, driven, held_back};
use crate::harness::driver;
use crate::harness::end::GRACE;
use crate::harness::thread;
use crate::store::{Store, held};
use anyhow::{Context, Result, bail};
use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long a process may take to start.
pub(crate) const PATIENCE: Duration = Duration::from_secs(5);
/// How long a driver may take to end: its harness has [`GRACE`] of it.
const ENDING: Duration = GRACE.saturating_add(Duration::from_secs(3));
/// While a turn runs, asked again within this, a close cuts it.
pub const CONFIRM: Duration = Duration::from_secs(3);

pub(crate) fn running(p: &Pane) -> bool {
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
    Ok(drive::driver(ctx.settings(n, cli.clone())?.harness).is_some())
}

pub(crate) fn wait(what: &str, patience: Duration, mut ok: impl FnMut() -> Result<bool>) -> Result<()> {
    let started = Instant::now();
    while !ok()? {
        if started.elapsed() > patience {
            bail!("{what} takes too long; try again");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// Starts or resumes the chat's harness headless, in a hidden pane, and
/// gives it `message`. `run::open` calls it for a chat [`drives`] holds for.
pub fn open(ctx: &Ctx, id: NittyId, cli: Layer, message: Option<&str>) -> Result<(Opened, String)> {
    let one = one_at_a_time(&ctx.store)?;
    let n = ctx.store.get(id)?;
    if let Some(p) = ctx.tmux.pane_of(id)?.filter(|p| running(p) || driven(&n)) {
        // `line` may take it too.
        drop(one);
        if let Some(m) = message.filter(|_| driven(&n)) {
            line(ctx, &n, m)?;
        }
        return Ok((Opened::Live, p.id));
    }
    start(ctx, &n, cli, message)
}

/// The input and the sidebar may both open a chat: one after the other, while
/// this file is held.
fn one_at_a_time(store: &Store) -> Result<fs::File> {
    let one = fs::File::create(store.dir().join("open.lock"))?;
    one.lock()?;
    Ok(one)
}

/// Starts the driver of a chat that has none, with [`one_at_a_time`] held.
fn start(ctx: &Ctx, n: &Nitty, cli: Layer, message: Option<&str>) -> Result<(Opened, String)> {
    let id = n.id;
    // Lines that waited for this driver go before the new one, and the last
    // of them is the message when there is no new one.
    let mut waited = held_back(n);
    let last = if message.is_none() { waited.pop() } else { None };
    let message = message.or(last.as_deref());
    // A slash command goes alone: nothing is added to it.
    let alone = message.filter(|m| n.state() != State::Proposed && driver::command(m).is_some());
    let known = thread::path_of(&ctx.store.root, n).is_some_and(|p| p.is_file());
    let (opened, mut spec) = launch::prepare(ctx, id, cli, message.filter(|_| alone.is_none()))?;
    let n = ctx.store.get(id)?;
    let harness = n.harness().context("no harness")?;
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
        .chain(unread.into_iter().filter(|r| matches!(r, Request::Line(_))))
        .chain(waited.into_iter().map(Request::Line));
    let mut inbox = String::new();
    for r in unsent.chain(first.or(alone.map(String::from)).map(Request::Line)) {
        inbox.push_str(&serde_json::to_string(&r)?);
        inbox.push('\n');
    }
    // Until the driver says it itself: without a build it would count as older.
    let live = Live {
        build: build_of(&ctx.exe()),
        ..Live::default()
    };
    live.save(&n.dir)?;
    fs::write(n.file(INBOX), inbox)?;
    let _ = fs::remove_file(n.file(NEXT));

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
        .launch(&launch::window_name(&n), &ctx.store.root, &argv, &env, &tags)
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
    wait("starting the session", PATIENCE, || {
        Ok(pane.is_empty() || driven(&n) || ctx.tmux.pane_of(id)?.is_none())
    })?;
    Ok((opened, pane))
}

/// Whether the chat's driver runs another build than the one a new driver
/// would. Not in the middle of a build, when there is no binary.
fn outdated(ctx: &Ctx, n: &Nitty) -> Result<bool> {
    let now = build_of(&ctx.exe());
    Ok(driven(n) && now.is_some() && now != Live::load(n).build && drives(ctx, n, &Layer::default())?)
}

/// Whether a driver can end with nothing cut: no turn, no question, no job in
/// the background, and nothing told to it that it has not read. Its queue may
/// have lines: with no turn running they are those it does not send, and the
/// next process gets them.
fn at_rest(n: &Nitty) -> bool {
    let live = Live::load(n);
    !live.busy && live.asks.is_empty() && live.jobs.is_empty() && drive::requests(&n.dir, live.read).0.is_empty()
}

/// Whether [`renew`] has something to do for this chat now.
pub fn renewable(ctx: &Ctx, n: &Nitty) -> Result<bool> {
    if n.state() != State::Open || held_back(n).is_empty() {
        return Ok(false);
    }
    if driven(n) {
        return Ok(at_rest(n) || !outdated(ctx, n)?);
    }
    takes(ctx, n)
}

/// Gives a chat the lines that wait for a driver of the current build. One of
/// an older build ends first and the same session is resumed; while it is at
/// work nothing happens, and the sidebar asks again.
pub fn renew(ctx: &Ctx, id: NittyId) -> Result<()> {
    let _one = one_at_a_time(&ctx.store)?;
    let n = ctx.store.get(id)?;
    if !renewable(ctx, &n)? {
        return Ok(());
    }
    if driven(&n) {
        if !outdated(ctx, &n)? {
            for l in held_back(&n) {
                drive::request(&n.dir, &Request::Line(l))?;
            }
            fs::remove_file(n.file(NEXT))?;
            return Ok(());
        }
        stop(ctx, &n)?;
    }
    let started = start(ctx, &n, Layer::default(), None);
    if let Err(e) = &started {
        // The lines still wait; the timeline says why.
        let mut live = Live::load(&n);
        live.note = format!("the session did not start: {e:#}");
        live.save(&n.dir)?;
    }
    started.map(drop)
}

/// [`renew`] by the current binary: this process may be older, and the
/// instructions a harness gets are in the binary that starts it.
pub fn renew_command(ctx: &Ctx, id: NittyId) -> Command {
    let mut c = Command::new(&ctx.exe);
    c.args(["renew", &id.to_string()])
        .current_dir(&ctx.store.root)
        .envs(ctx.pane_env())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    c
}

/// Keeps a line for a driver of the current build, when the chat's driver is
/// of another one or lines wait already. False: it can be given to the driver.
fn hold_back(ctx: &Ctx, n: &Nitty, text: &str) -> Result<bool> {
    let _one = one_at_a_time(&ctx.store)?;
    // What waits goes first, whatever became of the driver.
    if held_back(n).is_empty() && !outdated(ctx, n)? {
        return Ok(false);
    }
    let mut f = fs::OpenOptions::new().create(true).append(true).open(n.file(NEXT))?;
    f.write_all(format!("{}\n", serde_json::to_string(text)?).as_bytes())?;
    Ok(true)
}

/// Gives a line to a driven chat; false when it is not driven. A driver of an
/// older build is replaced first, now or when it is at rest.
pub fn line(ctx: &Ctx, n: &Nitty, text: &str) -> Result<bool> {
    if !driven(n) {
        return Ok(false);
    }
    let text = text.trim();
    if hold_back(ctx, n, text)? {
        held::through(&ctx.store, n.id, text)?;
        // The line is kept: what goes wrong here is tried again by the sidebar.
        // A binary from before this command says 2, as for any unknown one.
        if renew_command(ctx, n.id).status().is_ok_and(|s| s.code() == Some(2)) {
            let _ = renew(ctx, n.id);
        }
        return Ok(true);
    }
    // The driver may have ended while another process held the lock.
    if !driven(n) {
        return Ok(false);
    }
    held::through(&ctx.store, n.id, text)?;
    drive::request(&n.dir, &Request::Line(text.to_string()))?;
    Ok(true)
}

/// Gives a line to a chat n8s holds, starting its session if needed.
pub fn send(ctx: &Ctx, id: NittyId, text: &str) -> Result<()> {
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
        ended(ctx, n)?;
    }
    Ok(())
}

/// Waits until a driver told to stop is gone.
fn ended(ctx: &Ctx, n: &Nitty) -> Result<()> {
    wait("ending the session", ENDING, || {
        Ok(!driven(n) && ctx.tmux.pane_of(n.id)?.is_none())
    })
}

/// The chat closes: its process ends, and what was not sent is dropped.
pub fn close(ctx: &Ctx, n: &Nitty) -> Result<()> {
    if driven(n) {
        stop(ctx, n)?;
    }
    for f in [LIVE, INBOX, NEXT] {
        let _ = fs::remove_file(n.file(f));
    }
    Ok(())
}

/// Whether a chat waits for an answer: a permission, or a question.
pub fn asks(n: &Nitty) -> bool {
    n.state() == State::Open && driven(n) && !Live::load(n).asks.is_empty()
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
        let mut idle = ctx.store.all()?;
        idle.retain(|n| n.file(WAITING).exists() && driven(n));
        // All are told before the first is waited for: they end together.
        for n in &idle {
            drive::request(&n.dir, &Request::Stop)?;
        }
        for n in &idle {
            ended(ctx, n)?;
        }
    } else {
        return Ok(ws);
    }
    ctx.tmux.workspace()?.context("the workspace window is incomplete")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::driver::{Ask, Job};

    #[test]
    fn a_driver_is_at_rest_only_with_nothing_to_cut() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let n = store.create(None, "a", "a").unwrap();
        let rests = |live: Live| {
            live.save(&n.dir).unwrap();
            at_rest(&n)
        };
        assert!(rests(Live::default()));
        assert!(!rests(Live {
            busy: true,
            ..Live::default()
        }));
        assert!(!rests(Live {
            asks: vec![Ask::default()],
            ..Live::default()
        }));
        assert!(!rests(Live {
            jobs: vec![Job::default()],
            ..Live::default()
        }));
        // Lines it does not send go to the next process.
        assert!(rests(Live {
            queue: ["a line".to_string()].into(),
            ..Live::default()
        }));
        // Told, and not read yet.
        drive::request(&n.dir, &Request::Line("b".into())).unwrap();
        assert!(!rests(Live::default()));
    }
}
