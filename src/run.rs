//! Opening, showing and closing nitties: the store, the configuration, the
//! harness adapter and tmux together.
//!
//! Every nitty's pane runs `n8s pane <id>`: it runs the harness as its
//! child, and when the harness ends, or for a nitty without a running
//! session, it shows a card with a prompt (see `pane.rs`).

use crate::config::{self, CONFIG_ENV, Layer, Settings};
use crate::config_file;
use crate::create;
use crate::harness::{self, Harness, Launch, Spec};
use crate::nitty::{ASKING, Nitty, RESUMED, RETURN, State, WAITING};
use crate::shift;
use crate::store::Store;
use crate::tmux::{self, ID, ROLE, STATE, Tmux, Workspace};
use anyhow::{Result, bail};
use std::fs;
use std::path::PathBuf;

pub struct Ctx {
    pub store: Store,
    pub tmux: Tmux,
    /// The global layer's file, given to every pane as `N8S_CONFIG`.
    pub global_path: Option<PathBuf>,
    /// The global layer.
    pub global: Layer,
    /// The n8s binary, which every pane runs.
    pub exe: PathBuf,
}

impl Ctx {
    /// The context from the environment: n8s's own tmux server (or the
    /// one `N8S_TMUX_SOCKET` names), the global configuration, this binary.
    pub fn new(store: Store) -> Result<Ctx> {
        let tmux = Tmux::for_project(&store.root);
        // Linux says so when the binary was built again since this process
        // started; what is at the path now is the one to run.
        let exe = std::env::current_exe()?;
        let exe = exe
            .to_str()
            .and_then(|e| e.strip_suffix(" (deleted)"))
            .map_or(exe.clone(), PathBuf::from);
        Ctx::with(store, tmux, config_file::global_path(), exe)
    }

    pub fn with(store: Store, tmux: Tmux, global_path: Option<PathBuf>, exe: PathBuf) -> Result<Ctx> {
        let global = match &global_path {
            Some(p) => Layer::load(p)?,
            None => Layer::default(),
        };
        Ok(Ctx {
            store,
            tmux,
            global_path,
            global,
            exe,
        })
    }

    /// What every pane needs to find the same server and configuration.
    pub fn pane_env(&self) -> Vec<(String, String)> {
        let mut env = self.tmux.env();
        if let Some(p) = &self.global_path {
            env.push((CONFIG_ENV.to_string(), p.display().to_string()));
        }
        env
    }

    fn project(&self) -> Result<Layer> {
        Layer::load(&self.store.config_path())
    }

    /// The harness a new nitty starts on, before a toggle.
    pub fn default_harness(&self) -> Result<String> {
        Ok(self.launch_settings()?.harness)
    }

    /// Global and project settings, before a nitty's own pin.
    pub fn launch_settings(&self) -> Result<config::Settings> {
        Ok(config::resolve_new(
            [self.global.clone(), self.project()?],
            Layer::default(),
        ))
    }

    /// The settings for a nitty: global, project, what the nitty pinned,
    /// the command line. A started nitty keeps its harness; a new one runs
    /// a Claude model on the claude CLI only.
    pub(crate) fn settings(&self, n: &Nitty, cli: Layer) -> Result<Settings> {
        if let (Some(want), Some(have)) = (&cli.harness, &n.meta.harness)
            && want != have
        {
            bail!("nitty {} runs on {have}: a session stays with its harness", n.id);
        }
        let pinned = Layer {
            harness: n.meta.harness.clone(),
            llm: n.meta.llm.clone(),
            ..Layer::default()
        };
        if n.meta.state == State::Proposed {
            return Ok(config::resolve_new([self.global.clone(), self.project()?, pinned], cli));
        }
        if let (Some(have), Some(llm)) = (&n.meta.harness, &cli.llm)
            && have != "claude"
            && config::is_claude_model(llm)
        {
            bail!(
                "nitty {} runs on {have}: `{llm}` needs the claude harness; continue in a new nitty",
                n.id
            );
        }
        Ok(config::resolve([self.global.clone(), self.project()?, pinned, cli]))
    }

    pub(crate) fn exe(&self) -> String {
        self.exe.display().to_string()
    }
}

/// Creates or repairs the project's workspace window.
pub fn workspace(ctx: &Ctx) -> Result<Workspace> {
    let settings = config::resolve([ctx.global.clone(), ctx.project()?]);
    let conf = tmux::CONF.replace("@FOCUS@", &settings.focus_key);
    let path = ctx.store.dir().join("tmux.conf");
    let ws = ctx.tmux.ensure_workspace(
        &ctx.store.root,
        ["sidebar", "pane", "timeline", crate::headless::HOME]
            .map(|c| [ctx.exe(), c.into()])
            .each_ref()
            .map(|a| a.as_slice()),
        &ctx.pane_env(),
        (&path, &conf),
        !settings.headless,
    )?;
    crate::headless::arrange(ctx, ws, settings.headless)
}

/// `n8s` alone: the workspace, about to be shown. With `headless` on it
/// starts empty (The composer, point 20), unless `start` is `last`, or
/// another terminal shows it already.
pub fn start(ctx: &Ctx) -> Result<()> {
    let settings = ctx.launch_settings()?;
    let empty = settings.headless && settings.start == config::Start::Empty && !ctx.tmux.attached();
    if empty {
        // First, so that a timeline made now never shows the last chat.
        crate::headless::begin(&ctx.store)?;
    }
    workspace(ctx)?;
    if empty {
        crate::headless::home(ctx, true)?;
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
pub enum Opened {
    /// A proposal's session was started.
    Started,
    /// An ended or closed session was resumed.
    Resumed,
    /// It was already running.
    Live,
}

/// The harness command for a nitty's next run, and its state moved on: a
/// proposal starts, a closed nitty reopens. `message`, if any, is sent as
/// the user's first message: after the header and the seed on start, alone
/// on resume.
pub fn prepare(ctx: &Ctx, id: u32, cli: Layer, message: Option<&str>) -> Result<(Opened, Spec)> {
    let n = ctx.store.get(id)?;
    let settings = ctx.settings(&n, cli)?;
    let h = Harness::parse(&settings.harness)?;
    let program = settings
        .command
        .clone()
        .unwrap_or_else(|| h.default_command().to_string());
    let message = message.map(str::trim).filter(|m| !m.is_empty());
    let (resume, session, first) = match n.meta.state {
        State::Proposed => {
            // A new top-level nitty joins its topic now, so the first
            // message can point to the topic's file.
            if n.ancestors.is_empty() {
                crate::topics::sync(&ctx.store, &ctx.store.all()?, settings.join_above).ok();
            }
            let mut first = create::first_message(&ctx.store, &n);
            if let Some(m) = message {
                first = format!("{first}\n\n{m}");
            }
            (false, uuid::Uuid::new_v4().to_string(), Some(first))
        }
        // A resume message carries the notice: what changed in the shared
        // files since the session last saw them, closed time included.
        // Without a message it stays for the next line, as queued notes do:
        // the hook, which this message passes too, adds those.
        State::Open | State::Closed => {
            let first = match message {
                Some(m) => Some(match crate::notice::take(&ctx.store, &n)? {
                    Some(note) => format!("{m}\n\n{note}"),
                    None => m.to_string(),
                }),
                None => None,
            };
            (true, n.meta.session.clone().unwrap_or_default(), first)
        }
    };
    // A question of the last process went with it.
    let _ = fs::remove_file(n.file(ASKING));
    if message.is_some() {
        ctx.store.wrote(&n)?;
    } else if resume {
        // Resumed with nothing to do: it waits for the user.
        fs::write(n.file(WAITING), RESUMED)?;
    }
    let name = format!("n8s {}: {}", n.id, n.meta.title);
    let return_path = n.file(RETURN);
    let mut spec = harness::command(
        h,
        &Launch {
            program: &program,
            session: &session,
            resume,
            name: &name,
            protocol: crate::kind::instructions(&n.meta.kind, crate::feedback::enabled(ctx)),
            nitty: n.id,
            return_path: &return_path,
            llm: settings.llm.as_deref(),
            permission_mode: settings.permission_mode.as_deref(),
            without: &settings.without,
            first: first.as_deref(),
        },
    )?;
    spec.env.push(("N8S_EXE".to_string(), ctx.exe()));
    if h == Harness::Pi {
        let ext = shift::install_extension(&ctx.store)?;
        let at = spec.argv.iter().position(|a| a == "--").unwrap_or(spec.argv.len());
        spec.argv.insert(at, ext.display().to_string());
        spec.argv.insert(at, "-e".to_string());
    }
    if h == Harness::Claude {
        let file = shift::install_claude_settings(&ctx.store, &ctx.exe, settings.connectors)?;
        let at = spec.argv.iter().position(|a| a == "--").unwrap_or(spec.argv.len());
        spec.argv.insert(at, file.display().to_string());
        spec.argv.insert(at, "--settings".to_string());
    }
    let opened = match n.meta.state {
        State::Proposed => {
            let n = ctx
                .store
                .start(id, &session, &settings.harness, settings.llm.as_deref())?;
            crate::notice::snapshot(&ctx.store, &n)?;
            Opened::Started
        }
        State::Closed => {
            ctx.store.reopen(id)?;
            Opened::Resumed
        }
        State::Open => Opened::Resumed,
    };
    Ok((opened, spec))
}

/// Starts or resumes a nitty's session in its pane, or finds the running
/// one. Returns the pane id. A session is never started twice.
pub fn open(ctx: &Ctx, id: u32, cli: Layer) -> Result<(Opened, String)> {
    workspace(ctx)?;
    let running = |p: &tmux::Pane| p.state == "running" && !p.dead;
    if !ctx.tmux.pane_of(id)?.is_some_and(|p| running(&p)) && crate::headless::drives(ctx, &ctx.store.get(id)?, &cli)? {
        return crate::headless::open(ctx, id, cli, None);
    }
    open_screen(ctx, id, cli)
}

/// The same, always with the harness's own screen.
pub fn open_screen(ctx: &Ctx, id: u32, cli: Layer) -> Result<(Opened, String)> {
    let pane = ctx.tmux.pane_of(id)?;
    if let Some(p) = &pane
        && p.state == "running"
        && !p.dead
    {
        return Ok((Opened::Live, p.id.clone()));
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
pub fn show(ctx: &Ctx, id: u32, focus: bool) -> Result<String> {
    workspace(ctx)?;
    if crate::headless::takes(ctx, &ctx.store.get(id)?)? {
        return crate::headless::show(ctx, crate::headless::Target::Chat(id), focus);
    }
    let pane = match ctx.tmux.pane_of(id)? {
        Some(p) => p.id,
        None => card(ctx, &ctx.store.get(id)?)?,
    };
    ctx.tmux.show(&pane, focus)?;
    Ok(pane)
}

/// Shows the new prompt in the main area and gives it the keyboard.
/// `other`: on the other harness, or toggled when it is already there.
pub fn compose(ctx: &Ctx, other: bool) -> Result<()> {
    let ws = workspace(ctx)?;
    if ctx.launch_settings()?.headless {
        use crate::headless::{Target, target};
        let was = target(&ctx.store) == Some(Target::New { other: true });
        return crate::headless::show(ctx, Target::New { other: other && !was }, true).map(drop);
    }
    if ctx.tmux.panes()?.iter().any(|p| p.id == ws.main && p.role == "blank") {
        ctx.tmux.select(&ws.main)?;
        return if other {
            ctx.tmux.keys(&ws.main, &["M-H"])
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

/// Whether this chat has the main area.
pub fn is_shown(ctx: &Ctx, id: u32) -> Result<bool> {
    let main = ctx.tmux.workspace()?.map(|w| w.main);
    Ok(ctx.tmux.pane_of(id)?.is_some_and(|p| Some(p.id) == main) || crate::headless::shown(ctx)? == Some(id))
}

/// `n8s close`: writes the return (see `closing.rs`), closes the nitty and
/// ends its harness. A session in the middle of a turn is left alone unless
/// `now` is set or it has written its return. A pane in the main area then
/// shows the card with the return; a hidden pane is ended. Under the
/// timeline, the chat folds (`headless::closed`).
pub fn close(ctx: &Ctx, id: u32, now: bool) -> Result<Closed> {
    if !now && busy(ctx, &ctx.store.get(id)?)? {
        return Ok(Closed::Busy);
    }
    let timeline = crate::headless::in_main(ctx)?;
    end(ctx, id)?;
    if timeline {
        crate::headless::closed(ctx, id)?;
    }
    Ok(Closed::Done)
}

/// Whether closing the nitty would cut a turn.
pub fn busy(ctx: &Ctx, n: &Nitty) -> Result<bool> {
    let running = ctx.tmux.pane_of(n.id)?.is_some_and(|p| p.state == "running" && !p.dead);
    Ok(n.meta.state == State::Open && running && !n.file(WAITING).exists() && n.read_return()?.is_none())
}

/// Closes one nitty as [`close`] does, whatever runs, and tells no one: its
/// conversation may go on.
pub fn end(ctx: &Ctx, id: u32) -> Result<()> {
    let n = ctx.store.get(id)?;
    if n.meta.state != State::Open {
        bail!("nitty {id} is not open");
    }
    let pane = ctx.tmux.pane_of(id)?;
    crate::closing::write(&ctx.store.root, &n)?;
    ctx.store.close(id)?;
    crate::headless::close(ctx, &n)?;
    if let Some(p) = pane.filter(|p| ctx.tmux.pane_of(id).is_ok_and(|q| q.is_some_and(|q| q.id == p.id))) {
        let main = ctx.tmux.workspace()?.is_some_and(|ws| ws.main == p.id);
        if main && crate::headless::drives(ctx, &n, &Layer::default())? {
            crate::headless::show(ctx, crate::headless::Target::Chat(id), true)?;
            ctx.tmux.kill(&p.id)?;
        } else if main {
            let argv = [ctx.exe(), "pane".into(), id.to_string()];
            ctx.tmux
                .respawn(&p.id, &ctx.store.root, &argv, &ctx.pane_env(), &[(STATE, "card")])?;
        } else {
            ctx.tmux.kill(&p.id)?;
        }
    }
    Ok(())
}

/// The hidden window's name: the id and the start of the title.
pub(crate) fn window_name(n: &Nitty) -> String {
    let title: String = n.meta.title.chars().take(20).collect();
    format!("{} {title}", n.id)
}
