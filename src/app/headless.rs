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
use crate::app::tmux::{ID, Pane, ROLE, STATE, Workspace};
use crate::domain::config::Layer;
use crate::domain::nitty::NittyId;
use crate::domain::nitty::{Nitty, State, WAITING};
use crate::harness::drive::{self, INBOX, LIVE, Live, Request, driven};
use crate::harness::driver;
use crate::harness::end::GRACE;
use crate::harness::thread;
use crate::store::held;
use anyhow::{Context, Result, bail};
use std::fs;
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
    let alone = message.filter(|m| n.state() != State::Proposed && driver::command(m).is_some());
    let known = thread::path_of(&ctx.store.root, &n).is_some_and(|p| p.is_file());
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
    for f in [LIVE, INBOX] {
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
