//! What a command works with: the project's store, its tmux server, the
//! configuration and this binary.

use crate::app::tmux::Tmux;
use crate::domain::config::{self, CONFIG_ENV, Layer, Settings};
use crate::domain::harness::Harness;
use crate::domain::keys::Keys;
use crate::domain::nitty::{Nitty, State};
use crate::store::Store;
use crate::store::config_file;
use anyhow::{Result, anyhow, bail};
use std::path::PathBuf;

/// Whether the user turned it on, in their own configuration. A project's is
/// never asked: a cloned one could turn it on.
pub fn enabled(ctx: &Ctx) -> bool {
    ctx.global_path
        .as_ref()
        .and_then(|p| Layer::load(p).ok())
        .and_then(|l| l.contributions)
        == Some(true)
}

/// The binary to run for another process of n8s.
pub fn this_binary() -> std::io::Result<PathBuf> {
    // Linux says so when the binary was built again since this process
    // started; what is at the path now is the one to run.
    let exe = std::env::current_exe()?;
    Ok(exe
        .to_str()
        .and_then(|e| e.strip_suffix(" (deleted)"))
        .map_or(exe.clone(), PathBuf::from))
}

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
        Ctx::with(store, tmux, config_file::global_path(), this_binary()?)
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

    pub(crate) fn project(&self) -> Result<Layer> {
        Ok(Layer::load(&self.store.config_path())?)
    }

    /// The global and the project's layer, from the files as they are now: a
    /// pane lives longer than what it read at its start.
    pub(crate) fn configured(&self) -> Result<Layer> {
        let global = match &self.global_path {
            Some(p) => Layer::load(p)?,
            None => self.global.clone(),
        };
        Ok(global.over(self.project()?))
    }

    /// The shortcuts, from the files as they are now.
    pub fn keys(&self) -> Result<Keys> {
        let all = self.configured()?;
        let focus = all.focus_key.as_deref().unwrap_or(config::DEFAULT_FOCUS_KEY);
        Keys::new(&all.keys, &all.screen_keys, focus).map_err(|e| anyhow!(e))
    }

    /// The harness a new nitty starts on, before a toggle.
    pub fn default_harness(&self) -> Result<Harness> {
        Ok(self.launch_settings()?.harness)
    }

    /// `[fallback]` as the files have it now.
    pub(crate) fn fallback(&self) -> Result<config::FallbackCfg> {
        Ok(self.configured()?.fallback)
    }

    /// The settings of a session not started yet. While claude is at a limit
    /// and the user chose to switch, the other harness takes the place of a claude
    /// that only the configuration names.
    fn new_settings(&self, pinned: Layer, cli: Layer) -> Result<Settings> {
        let asked = [&pinned, &cli].iter().any(|l| l.harness.is_some() || l.llm.is_some());
        let layers = [self.global.clone(), self.project()?, pinned];
        let s = config::resolve_new(layers.clone(), cli.clone());
        if asked || s.harness != Harness::Claude {
            return Ok(s);
        }
        let cfg = layers.iter().cloned().fold(Layer::default(), Layer::over).fallback;
        Ok(match crate::app::fallback::in_force(&self.store, &cfg) {
            Some((layer, _)) => config::resolve_new(layers, cli.over(layer)),
            None => s,
        })
    }

    /// Until when new chats start on the other harness in place of the configured
    /// claude; none when they do not.
    pub(crate) fn switched(&self) -> Result<Option<u64>> {
        let configured = config::resolve_new([self.global.clone(), self.project()?], Layer::default());
        let until = crate::app::fallback::in_force(&self.store, &self.fallback()?).map(|f| f.1);
        Ok(until.filter(|_| configured.harness == Harness::Claude))
    }

    /// What a chat that goes on from `n` starts with: the same harness and
    /// model, or the other harness in place of claude while that is in force.
    pub(crate) fn same_as(&self, n: &Nitty) -> Layer {
        let cfg = self.fallback().unwrap_or_default();
        if n.harness() == Some(Harness::Claude)
            && let Some((layer, _)) = crate::app::fallback::in_force(&self.store, &cfg)
        {
            return layer;
        }
        Layer {
            harness: n.harness(),
            llm: n.llm().map(String::from),
            ..Layer::default()
        }
    }

    /// Global and project settings, before a nitty's own pin.
    pub fn launch_settings(&self) -> Result<config::Settings> {
        self.new_settings(Layer::default(), Layer::default())
    }

    /// The settings for a nitty: global, project, what the nitty pinned,
    /// the command line. A started nitty keeps its harness; a new one runs
    /// a Claude model on the claude CLI only.
    pub(crate) fn settings(&self, n: &Nitty, cli: Layer) -> Result<Settings> {
        if let (Some(want), Some(have)) = (cli.harness, n.harness())
            && want != have
        {
            bail!("nitty {} runs on {have}: a session stays with its harness", n.id);
        }
        let pinned = Layer {
            harness: n.harness(),
            llm: n.llm().map(String::from),
            ..Layer::default()
        };
        if n.state() == State::Proposed {
            return self.new_settings(pinned, cli);
        }
        if let (Some(have), Some(llm)) = (n.harness(), &cli.llm)
            && have != Harness::Claude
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
