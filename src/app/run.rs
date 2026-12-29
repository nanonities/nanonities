//! Opening, showing and closing nitties: the store, the configuration, the
//! harness adapter and tmux together. The command a pane runs: `launch.rs`.
//!
//! Every nitty's pane runs `n8s pane <id>`: it runs the harness as its
//! child, and when the harness ends, or for a nitty without a running
//! session, it shows a card with a prompt (see `pane.rs`).

use crate::app::ctx::Ctx;
use crate::app::home_pane::{self, Report};
use crate::app::launch::{Opened, prepare, window_name};
use crate::app::target::{Target, set_target, target};
use crate::app::tmux::{self, ID, ROLE, STATE, Workspace};
use crate::domain::config::{self, Layer};
use crate::domain::harness::Harness;
use crate::domain::keys::Verb;
use crate::domain::nitty::NittyId;
use crate::domain::nitty::{Nitty, State, WAITING};
use crate::store::flow::Flows;
use crate::store::left_hidden::is_hidden;
use anyhow::{Result, bail};

/// Creates or repairs the project's workspace window.
pub fn workspace(ctx: &Ctx) -> Result<Workspace> {
    let settings = config::resolve([ctx.global.clone(), ctx.project()?]);
    // Wrong keys must not keep a chat from opening; `start` refuses them.
    let keys = ctx.keys().unwrap_or_default();
    let conf = keys.fill(&tmux::CONF.replace("@FOCUS@", &settings.focus_key));
    let path = ctx.store.dir().join("tmux.conf");
    let ws = ctx.tmux.ensure_workspace(
        &ctx.store.root,
        ["sidebar", "pane", "timeline", crate::app::home_pane::HOME]
            .map(|c| [ctx.exe(), c.into()])
            .each_ref()
            .map(|a| a.as_slice()),
        &ctx.pane_env(),
        (&path, &conf),
        !settings.headless,
        is_hidden(&ctx.store),
    )?;
    crate::app::headless::arrange(ctx, ws, settings.headless)
}

/// `n8s` alone: the workspace, about to be shown. With `headless` on it
/// starts empty, unless `start` is `last`, or another terminal shows it
/// already.
pub fn start(ctx: &Ctx) -> Result<()> {
    ctx.keys()?;
    ctx.fallback()?.check()?;
    let settings = ctx.launch_settings()?;
    let again = !ctx.tmux.attached();
    let empty = settings.headless && settings.start == config::Start::Empty && again;
    if again {
        crate::app::finished::restarted(&ctx.store)?;
    }
    if empty {
        // First, so that a timeline made now never shows the last chat.
        crate::app::target::begin(&ctx.store)?;
    }
    workspace(ctx)?;
    if empty {
        crate::app::home_pane::home(ctx, true)?;
    }
    Ok(())
}

/// Starts or resumes a nitty's session in its pane, or finds the running
/// one. Returns the pane id. A session is never started twice.
pub fn open(ctx: &Ctx, id: NittyId, cli: Layer) -> Result<(Opened, String)> {
    workspace(ctx)?;
    let running = |p: &tmux::Pane| p.state == "running" && !p.dead;
    if !ctx.tmux.pane_of(id)?.is_some_and(|p| running(&p))
        && crate::app::headless::drives(ctx, &ctx.store.get(id)?, &cli)?
    {
        return crate::app::headless::open(ctx, id, cli, None);
    }
    open_screen(ctx, id, cli)
}

/// The same, always with the harness's own screen.
pub fn open_screen(ctx: &Ctx, id: NittyId, cli: Layer) -> Result<(Opened, String)> {
    let pane = ctx.tmux.pane_of(id)?;
    if let Some(p) = &pane
        && p.state == "running"
        && !p.dead
    {
        return Ok((Opened::Live, p.id.clone()));
    }
    let n = ctx.store.get(id)?;
    if ctx.settings(&n, cli.clone())?.harness == Harness::Codex
        && crate::harness::thread::path_of(&ctx.store.root, &n).is_none()
    {
        bail!(
            "chat {id} has no codex session yet, and codex's own screen would not tell n8s which one it starts: \
             write its first line in the timeline (it needs `headless = true`)"
        );
    }
    let (opened, spec) = prepare(ctx, id, cli, None)?;
    let mut argv = vec![ctx.exe(), "pane".into(), id.to_string(), "--".into()];
    argv.extend(spec.argv);
    let mut env = ctx.pane_env();
    env.extend(spec.env);
    let id_text = id.to_string();
    let tags = [(ID, id_text.as_str()), (ROLE, "nitty"), (STATE, "running")];
    let pane = match pane {
        Some(p) => {
            ctx.tmux.respawn(&p.id, &ctx.store.root, &argv, &env, &tags)?;
            p.id
        }
        None => ctx
            .tmux
            .launch(&window_name(&ctx.store.get(id)?), &ctx.store.root, &argv, &env, &tags)?,
    };
    Ok((opened, pane))
}

/// Shows a nitty in the main area, and gives it the keyboard if `focus`. A
/// nitty without a pane gets one with its card. Returns the pane id: the
/// timeline's, when n8s holds the conversation itself.
pub fn show(ctx: &Ctx, id: NittyId, focus: bool) -> Result<String> {
    workspace(ctx)?;
    if crate::app::headless::takes(ctx, &ctx.store.get(id)?)? {
        return crate::app::home_pane::show(ctx, crate::app::target::Target::Chat(id), focus);
    }
    let pane = match ctx.tmux.pane_of(id)? {
        Some(p) => p.id,
        None => card(ctx, &ctx.store.get(id)?)?,
    };
    ctx.tmux.show(&pane, focus)?;
    Ok(pane)
}

/// Shows the new prompt in the main area and gives it the keyboard.
/// `other`: on the next harness, one step further each time.
pub fn compose(ctx: &Ctx, other: bool) -> Result<()> {
    let ws = workspace(ctx)?;
    if ctx.launch_settings()?.headless {
        use crate::app::target::{Target, target};
        let was = match target(&ctx.store) {
            Some(Target::New { on }) => on,
            _ => None,
        };
        let on = if other {
            Harness::step(was, ctx.default_harness()?)
        } else {
            None
        };
        return crate::app::home_pane::show(ctx, Target::New { on }, true).map(drop);
    }
    if ctx.tmux.panes()?.iter().any(|p| p.id == ws.main && p.role == "blank") {
        ctx.tmux.select(&ws.main)?;
        return if other {
            ctx.tmux.sign(&ws.main, Verb::Harness, 0)
        } else {
            Ok(())
        };
    }
    let mut argv = vec![ctx.exe(), "pane".into()];
    if other {
        argv.push("--other".into());
    }
    let pane = ctx.tmux.launch(
        "new prompt",
        &ctx.store.root,
        &argv,
        &ctx.pane_env(),
        &[(ROLE, "blank")],
    )?;
    ctx.tmux.show(&pane, true)
}

/// A new hidden pane with the nitty's card.
fn card(ctx: &Ctx, n: &Nitty) -> Result<String> {
    let argv = [ctx.exe(), "pane".into(), n.id.to_string()];
    let id = n.id.to_string();
    ctx.tmux.launch(
        &window_name(n),
        &ctx.store.root,
        &argv,
        &ctx.pane_env(),
        &[(ID, &id), (ROLE, "nitty"), (STATE, "card")],
    )
}

#[derive(Debug, PartialEq)]
pub enum Closed {
    /// Closed, with its return.
    Done,
    /// Nothing done: its session is in the middle of a turn, which closing
    /// would cut.
    Busy,
}

pub fn is_shown(ctx: &Ctx, id: NittyId) -> Result<bool> {
    let main = ctx.tmux.workspace()?.map(|w| w.main);
    Ok(ctx.tmux.pane_of(id)?.is_some_and(|p| Some(p.id) == main) || crate::app::home_pane::shown(ctx)? == Some(id))
}

/// `n8s close`: writes the return (see `returns.rs`), closes the nitty and
/// ends its harness. A session in the middle of a turn is left alone unless
/// `now` is set or it has written its return. A pane in the main area then
/// shows the card with the return; a hidden pane is ended. Under the
/// timeline, the chat folds ([`closed`]).
pub fn close(ctx: &Ctx, id: NittyId, now: bool) -> Result<Closed> {
    if !now && busy(ctx, &ctx.store.get(id)?)? {
        return Ok(Closed::Busy);
    }
    let timeline = crate::app::home_pane::in_main(ctx)?;
    end(ctx, id)?;
    if timeline {
        crate::app::run::closed(ctx, id)?;
    }
    Ok(Closed::Done)
}

/// Whether closing the nitty would cut a turn.
pub fn busy(ctx: &Ctx, n: &Nitty) -> Result<bool> {
    let running = ctx.tmux.pane_of(n.id)?.is_some_and(|p| p.state == "running" && !p.dead);
    Ok(n.state() == State::Open && running && !n.file(WAITING).exists() && n.read_return()?.is_none())
}

/// Closes one nitty as [`close`] does, whatever runs, and tells no one: its
/// conversation may go on.
pub fn end(ctx: &Ctx, id: NittyId) -> Result<()> {
    let n = ctx.store.get(id)?;
    if n.state() != State::Open {
        bail!("nitty {id} is not open");
    }
    let pane = ctx.tmux.pane_of(id)?;
    crate::app::returns::write(&ctx.store.root, &n)?;
    ctx.store.close(id)?;
    crate::app::headless::close(ctx, &n)?;
    let Some(p) = pane else { return Ok(()) };
    let still = || Ok::<_, anyhow::Error>(ctx.tmux.pane_of(id)?.is_some_and(|q| q.id == p.id));
    let main = || Ok::<_, anyhow::Error>(ctx.tmux.workspace()?.is_some_and(|ws| ws.main == p.id));
    if !still()? {
        return Ok(());
    }
    if main()? && crate::app::headless::drives(ctx, &n, &Layer::default())? {
        crate::app::home_pane::show(ctx, crate::app::target::Target::Chat(id), true)?;
    }
    ctx.tmux.end_harness(&p)?;
    // Asked again: while the harness ended, the user may have shown the pane
    // or left it, and it may have closed by itself.
    if still()? && main()? {
        let argv = [ctx.exe(), "pane".into(), id.to_string()];
        ctx.tmux
            .respawn(&p.id, &ctx.store.root, &argv, &ctx.pane_env(), &[(STATE, "card")])
    } else {
        ctx.tmux.close(&p.id)
    }
}

/// A chat closed under the timeline. When none of its conversation is open
/// any more, it folds, and an input that wrote to it becomes a new prompt.
/// The target first: the pane reads them the other way round, and where the
/// input writes is never folded.
pub fn closed(ctx: &Ctx, id: NittyId) -> Result<()> {
    let all = ctx.store.all()?;
    let flows = Flows::new(&all);
    let over = !all.iter().any(|n| n.state() == State::Open && flows.together(n.id, id));
    if over && target(&ctx.store).is_none_or(|t| matches!(t, Target::Chat(at) if flows.together(at, id))) {
        set_target(&ctx.store, Target::New { on: None })?;
    }
    home_pane::report(ctx, &Report::Closed(id))
}
