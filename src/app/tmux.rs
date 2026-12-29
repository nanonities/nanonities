//! tmux: n8s's own server, one session per project, one pane per nitty.
//!
//! n8s only sends tmux commands. The `workspace` window holds the sidebar
//! on the left and the main area on the right, under the timeline; every other nitty's pane
//! waits in a hidden window of its own. A pane carries its nitty's id in
//! the pane option `@n8s`, its role in `@n8s_role` (sidebar,
//! timeline, home (`headless.rs`), nitty, or blank: the new prompt)
//! and, for a nitty, `@n8s_state` (running, ended, card). Which nitties are
//! live is read from tmux each time, never stored.

use crate::domain::keys::Verb;
use crate::domain::nitty::NittyId;
use crate::harness::end;
use anyhow::{Context, Result, bail};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Stdio};

/// The settings n8s gives its server; `@FOCUS@` is the focus key, and
/// `Keys::fill` replaces the rest.
pub const CONF: &str = include_str!("tmux.conf");
/// The name of n8s's own server, as in `tmux -L n8s`.
pub const SERVER: &str = "n8s";
/// Set in every pane when the server is not the default one, so that n8s
/// run inside a pane finds the same server.
pub const SOCKET_ENV: &str = "N8S_TMUX_SOCKET";
pub const WORKSPACE: &str = "workspace";
pub const SIDEBAR_WIDTH: u16 = 30;
/// The same while it is hidden.
pub const STRIP_WIDTH: u16 = 3;
/// The timeline's share of the right side. A starting value; the border
/// between it and the main area can be dragged.
pub const TIMELINE_HEIGHT: &str = "50%";

pub const ID: &str = "@n8s";
pub const ROLE: &str = "@n8s_role";
pub const STATE: &str = "@n8s_state";
/// The build a pane of n8s's own was started from: see [`build_of`].
pub const BUILD: &str = "@n8s_build";
/// The shown nitty's line on the status bar: a pane option, so it moves
/// with the pane.
pub const STATS: &str = "@n8s_stats";
/// The keys that are useful now in one of n8s's own panes, for the key bar; a
/// harness's own screen has none, and the bar shows the alt+shift keys.
pub const KEYS: &str = "@n8s_keys";
/// The global line on the status bar: a session option.
pub const GLOBAL: &str = "@n8s_global";
/// "1" while the left pane is hidden: a session option, for `tmux.conf`.
pub const HIDDEN: &str = "@n8s_hidden";

#[derive(Debug, Clone, PartialEq)]
pub enum Socket {
    /// `-L <name>`.
    Name(String),
    /// `-S <path>`.
    Path(String),
}

pub struct Tmux {
    pub socket: Socket,
    /// The project's tmux session.
    pub session: String,
}

fn sidebar_width(hidden: bool) -> u16 {
    if hidden { STRIP_WIDTH } else { SIDEBAR_WIDTH }
}

/// One pane of the project's session, as tmux reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct Pane {
    pub id: String,
    pub window: String,
    pub nitty: Option<NittyId>,
    pub role: String,
    pub state: String,
    /// When the pane last printed, in seconds since the epoch; of an older
    /// tmux, when its window last did. 0 when tmux says neither.
    pub activity: u64,
    pub dead: bool,
    /// The process tmux started in it: `n8s pane`, the harness's parent.
    pub pid: Option<u32>,
    /// The build it was started from, for a sidebar, a timeline or a home.
    pub build: String,
    /// It has the keyboard when its window is shown.
    pub active: bool,
}

/// Names a build of n8s: the size and the time of its binary. None while
/// there is no file, as in the middle of a build. A process may be older than
/// the file at its own path, so a pane carries what was there at its start.
pub fn build_of(exe: &str) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(exe).ok()?;
    Some(format!("{}-{}.{}", m.len(), m.mtime(), m.mtime_nsec()))
}

/// The workspace window: the sidebar and the pane in the main area.
#[derive(Debug, Clone, PartialEq)]
pub struct Workspace {
    pub window: String,
    pub sidebar: String,
    pub main: String,
    /// The timeline, above the main area.
    pub timeline: Option<String>,
}

impl Tmux {
    /// n8s's own server, or the one named by `N8S_TMUX_SOCKET`; the session
    /// is named after the project.
    pub fn for_project(root: &Path) -> Tmux {
        let socket = match std::env::var(SOCKET_ENV) {
            Ok(p) if !p.is_empty() => Socket::Path(p),
            _ => Socket::Name(SERVER.into()),
        };
        Tmux {
            socket,
            session: session_name(root),
        }
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new("tmux");
        match &self.socket {
            Socket::Name(n) => c.args(["-L", n]),
            Socket::Path(p) => c.args(["-S", p]),
        };
        // Only read when the server starts: the user's ~/.tmux.conf is never
        // read; n8s's own settings are sourced instead.
        c.args(["-f", "/dev/null"]);
        c
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        let out = self
            .cmd()
            .args(args)
            .stdin(Stdio::null())
            .output()
            .context("running tmux; is it installed?")?;
        if !out.status.success() {
            bail!(
                "tmux {}: {}",
                args.first().unwrap_or(&""),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
    }

    fn target(&self) -> String {
        format!("={}", self.session)
    }

    /// What every pane needs in its environment to reach this server.
    pub fn env(&self) -> Vec<(String, String)> {
        match &self.socket {
            Socket::Path(p) => vec![(SOCKET_ENV.to_string(), p.clone())],
            Socket::Name(_) => Vec::new(),
        }
    }

    pub fn has_session(&self) -> bool {
        self.cmd()
            .args(["has-session", "-t", &self.target()])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// Whether a terminal shows the project's session now.
    pub fn attached(&self) -> bool {
        self.run(&["list-clients", "-t", &self.target()])
            .is_ok_and(|clients| !clients.is_empty())
    }

    /// The user's last key in a terminal that shows the session, in seconds
    /// since the epoch; none when none does.
    pub fn last_key(&self) -> Option<u64> {
        self.run(&["list-clients", "-t", &self.target(), "-F", "#{client_activity}"])
            .ok()?
            .lines()
            .filter_map(|l| l.trim().parse().ok())
            .max()
    }

    /// Runs `argv` in a popup over the terminal used last, without waiting for
    /// its end. tmux gives the popup neither the caller's environment nor
    /// its folder.
    pub fn popup(&self, argv: &[String], env: &[(String, String)], dir: &Path) -> Result<()> {
        let clients = self.run(&[
            "list-clients",
            "-t",
            &self.target(),
            "-F",
            "#{client_activity} #{client_name}",
        ])?;
        let last = clients
            .lines()
            .filter_map(|l| l.split_once(' '))
            .max_by_key(|(at, _)| at.parse::<u64>().unwrap_or(0));
        let (_, client) = last.context("no terminal shows the workspace")?;
        let mut c = self.cmd();
        c.args(["display-popup", "-E", "-c", client, "-w", "80%", "-h", "80%", "-d"])
            .arg(dir);
        for (k, v) in env {
            c.arg("-e").arg(format!("{k}={v}"));
        }
        c.arg("--")
            .args(argv)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = c.spawn().context("running tmux; is it installed?")?;
        // tmux stays until the popup closes.
        std::thread::spawn(move || child.wait());
        Ok(())
    }

    /// Every pane of the project's session; none without a server or session.
    pub fn panes(&self) -> Result<Vec<Pane>> {
        let format = format!(
            "#{{pane_id}}\t#{{window_id}}\t#{{{ID}}}\t#{{{ROLE}}}\t#{{{STATE}}}\t#{{?pane_last_output_time,#{{pane_last_output_time}},#{{window_activity}}}}\t#{{pane_dead}}\t#{{pane_pid}}\t#{{{BUILD}}}\t#{{pane_active}}"
        );
        let Ok(out) = self.run(&["list-panes", "-s", "-t", &self.target(), "-F", &format]) else {
            return Ok(Vec::new());
        };
        Ok(out
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                let [id, window, nitty, role, state, activity, dead, pid, build, active] = f[..] else {
                    return None;
                };
                Some(Pane {
                    id: id.into(),
                    window: window.into(),
                    nitty: nitty.parse().ok(),
                    role: role.into(),
                    state: state.into(),
                    activity: activity.parse().unwrap_or(0),
                    dead: dead == "1",
                    pid: pid.parse().ok(),
                    build: build.into(),
                    active: active == "1",
                })
            })
            .collect())
    }

    /// The nitties whose harness is running: id to pane id.
    pub fn live(&self) -> Result<BTreeMap<NittyId, String>> {
        Ok(self
            .panes()?
            .into_iter()
            .filter(|p| p.state == "running" && !p.dead)
            .filter_map(|p| Some((p.nitty?, p.id)))
            .collect())
    }

    /// The nitty's pane, running or not.
    pub fn pane_of(&self, nitty: NittyId) -> Result<Option<Pane>> {
        Ok(self
            .panes()?
            .into_iter()
            .find(|p| p.nitty == Some(nitty) && p.role == "nitty"))
    }

    pub fn workspace(&self) -> Result<Option<Workspace>> {
        let panes = self.panes()?;
        let Some(sidebar) = panes.iter().find(|p| p.role == "sidebar") else {
            return Ok(None);
        };
        let here = || {
            panes
                .iter()
                .filter(|p| p.window == sidebar.window && p.id != sidebar.id)
        };
        // "prompt": the prompt box of an older n8s, until the workspace is opened again.
        let Some(main) = here().find(|p| p.role != "prompt" && p.role != "timeline") else {
            return Ok(None);
        };
        let timeline = here().find(|p| p.role == "timeline").map(|p| p.id.clone());
        Ok(Some(Workspace {
            window: sidebar.window.clone(),
            sidebar: sidebar.id.clone(),
            main: main.id.clone(),
            timeline,
        }))
    }

    /// The pane this process runs in, when it is one of this server's.
    fn me(&self) -> Option<String> {
        std::env::var("TMUX_PANE")
            .ok()
            .filter(|p| !p.is_empty() && self.inside())
    }

    /// Repairs what an older n8s left: restarts a sidebar, a timeline or a
    /// home of another build, ends timelines in hidden windows, and leaves
    /// one pane in the main area; the other chats there go to hidden windows,
    /// still running. The pane that calls is left alone: it cannot restart
    /// itself.
    fn tidy(&self, cwd: &str, own: &[(&str, &[String])], env: &[(String, String)]) -> Result<()> {
        let panes = self.panes()?;
        let Some(window) = panes.iter().find(|p| p.role == "sidebar").map(|p| p.window.as_str()) else {
            return Ok(());
        };
        // What else is in the main area. A pane without a role is being made.
        let mut area: Vec<&Pane> = panes
            .iter()
            .filter(|p| p.window == window && ["nitty", "blank", "home"].contains(&p.role.as_str()))
            .collect();
        // The one that stays: the timeline with the input, else where the
        // keyboard is, else the first.
        area.sort_by_key(|p| (p.role != "home", !p.active));
        let extra = area.get(1..).unwrap_or_default();
        let orphans: Vec<&Pane> = panes
            .iter()
            .filter(|p| p.role == "timeline" && p.window != window)
            .collect();
        let build = own.first().and_then(|(_, argv)| build_of(&argv[0]));
        let old = |p: &Pane| build.as_ref().is_some_and(|b| *b != p.build);
        let outdated: Vec<(&Pane, &[String])> = own
            .iter()
            .flat_map(|(role, argv)| panes.iter().filter(move |p| p.role == *role).map(move |p| (p, *argv)))
            .filter(|(p, _)| old(p) && !orphans.iter().any(|o| o.id == p.id))
            .collect();
        if extra.is_empty() && orphans.is_empty() && outdated.is_empty() {
            return Ok(());
        }
        let me = self.me();
        let other = |p: &Pane| Some(&p.id) != me.as_ref();
        for p in orphans.into_iter().filter(|p| other(p)) {
            self.kill(&p.id)?;
        }
        for p in extra {
            if p.role != "blank" {
                let name = p.nitty.map_or("timeline".to_string(), |id| id.to_string());
                self.run(&[
                    "break-pane",
                    "-d",
                    "-s",
                    &p.id,
                    "-n",
                    &name,
                    "-t",
                    &format!("{}:", self.target()),
                ])?;
            } else if other(p) {
                self.kill(&p.id)?;
            }
        }
        for (p, argv) in outdated.into_iter().filter(|(p, _)| other(p)) {
            let tags = [(BUILD, build.as_deref().unwrap_or_default())];
            self.respawn(&p.id, Path::new(cwd), argv, env, &tags)?;
        }
        Ok(())
    }

    /// Creates the session and its workspace window, or repairs them: a
    /// missing or dead sidebar, a missing main area or timeline, and what
    /// [`Tmux::tidy`] does. Removes an older n8s's prompt box. Sources
    /// `conf` each time, written to `conf_path`. The timeline is only there
    /// if `above`; the left pane is a strip if `hidden`.
    pub fn ensure_workspace(
        &self,
        cwd: &Path,
        [sidebar, blank, timeline, home]: [&[String]; 4],
        env: &[(String, String)],
        conf: (&Path, &str),
        above: bool,
        hidden: bool,
    ) -> Result<Workspace> {
        let cwd = cwd.display().to_string();
        let with = |mut args: Vec<String>, argv: &[String]| {
            for (k, v) in env {
                args.extend(["-e".to_string(), format!("{k}={v}")]);
            }
            args.push("--".into());
            args.extend(argv.iter().cloned());
            args
        };
        if !self.has_session() {
            let args = [
                "new-session",
                "-d",
                "-s",
                &self.session,
                "-n",
                WORKSPACE,
                "-x",
                "200",
                "-y",
                "50",
                "-c",
                &cwd,
                "-P",
                "-F",
                "#{pane_id}",
            ];
            let pane = self.run_owned(with(args.map(String::from).to_vec(), blank))?;
            self.set(&pane, ROLE, "blank")?;
        }
        std::fs::write(conf.0, conf.1).with_context(|| format!("writing {}", conf.0.display()))?;
        self.run(&["source-file", &conf.0.display().to_string()])?;
        let window = format!("{}:{WORKSPACE}", self.target());
        for p in self.panes()?.iter().filter(|p| p.role == "prompt") {
            self.run(&["kill-pane", "-t", &p.id])?;
        }
        self.tidy(
            &cwd,
            &[("sidebar", sidebar), ("timeline", timeline), ("home", home)],
            env,
        )?;
        let build = build_of(&sidebar[0]).unwrap_or_default();
        let panes = self.panes()?;
        let sidebar_pane = match panes.iter().find(|p| p.role == "sidebar") {
            Some(p) if p.dead => {
                self.run_owned(with(
                    vec![
                        "respawn-pane".into(),
                        "-k".into(),
                        "-t".into(),
                        p.id.clone(),
                        "-c".into(),
                        cwd.clone(),
                    ],
                    sidebar,
                ))?;
                self.set(&p.id, BUILD, &build)?;
                p.id.clone()
            }
            Some(p) => p.id.clone(),
            None => {
                let width = sidebar_width(hidden).to_string();
                let args = vec![
                    "split-window",
                    "-hb",
                    "-d",
                    "-l",
                    &width,
                    "-t",
                    &window,
                    "-c",
                    &cwd,
                    "-P",
                    "-F",
                    "#{pane_id}",
                ];
                let pane = self.run_owned(with(args.into_iter().map(String::from).collect(), sidebar))?;
                self.set(&pane, BUILD, &build)?;
                self.set(&pane, ROLE, "sidebar")?;
                self.run(&["set-option", "-p", "-t", &pane, "remain-on-exit", "on"])?;
                pane
            }
        };
        if self.workspace()?.is_none() {
            // Back in its place: under the timeline, when that is still there.
            let above = panes.iter().find(|p| p.role == "timeline").map(|p| p.id.as_str());
            let (way, at) = above.map_or(("-h", sidebar_pane.as_str()), |t| ("-v", t));
            let args = vec![
                "split-window",
                way,
                "-d",
                "-t",
                at,
                "-c",
                &cwd,
                "-P",
                "-F",
                "#{pane_id}",
            ];
            let pane = self.run_owned(with(args.into_iter().map(String::from).collect(), blank))?;
            self.set(&pane, ROLE, "blank")?;
        }
        if let Some(w) = self.workspace()?.filter(|w| above && w.timeline.is_none()) {
            let args = vec![
                "split-window",
                "-v",
                "-b",
                "-d",
                "-l",
                TIMELINE_HEIGHT,
                "-t",
                &w.main,
                "-c",
                &cwd,
                "-P",
                "-F",
                "#{pane_id}",
            ];
            let pane = self.run_owned(with(args.into_iter().map(String::from).collect(), timeline))?;
            self.set(&pane, BUILD, &build)?;
            self.set(&pane, ROLE, "timeline")?;
        }
        self.size_sidebar(&sidebar_pane, hidden)?;
        self.workspace()?.context("the workspace window is incomplete")
    }

    /// Gives the left pane its width, now and whenever the terminal is resized.
    pub fn size_sidebar(&self, pane: &str, hidden: bool) -> Result<()> {
        let width = sidebar_width(hidden).to_string();
        self.set_session(HIDDEN, if hidden { "1" } else { "" })?;
        let hook = format!("resize-pane -t {pane} -x {width}");
        // Not `client-resized`, as an older n8s did: tmux 3.8 runs it before the
        // panes have their new sizes.
        self.run(&["set-hook", "-u", "-t", &self.session, "client-resized"])?;
        if self
            .run(&["set-hook", "-w", "-t", pane, "window-resized", &hook])
            .is_err()
        {
            // tmux 3.2 does not have it.
            self.run(&["set-hook", "-t", &self.session, "client-resized", &hook])?;
        }
        self.run(&["resize-pane", "-t", pane, "-x", &width]).map(drop)
    }

    fn run_owned(&self, args: Vec<String>) -> Result<String> {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        self.run(&refs)
    }

    /// Starts `argv` in a new hidden window of the project's session, which
    /// must exist, and tags its pane. Returns the pane id.
    pub fn launch(
        &self,
        name: &str,
        cwd: &Path,
        argv: &[String],
        env: &[(String, String)],
        tags: &[(&str, &str)],
    ) -> Result<String> {
        let cwd = cwd.display().to_string();
        let mut args: Vec<String> = [
            "new-window",
            "-d",
            "-t",
            &format!("{}:", self.target()),
            "-n",
            name,
            "-c",
            &cwd,
            "-P",
            "-F",
            "#{pane_id}",
        ]
        .map(String::from)
        .to_vec();
        for (k, v) in env {
            args.extend(["-e".to_string(), format!("{k}={v}")]);
        }
        args.push("--".into());
        args.extend(argv.iter().cloned());
        let pane = self.run_owned(args)?;
        for (k, v) in tags {
            self.set(&pane, k, v)?;
        }
        Ok(pane)
    }

    /// Ends the pane's process and starts `argv` in its place; the pane
    /// keeps its place, its id and its tags, which `tags` then updates.
    pub fn respawn(
        &self,
        pane: &str,
        cwd: &Path,
        argv: &[String],
        env: &[(String, String)],
        tags: &[(&str, &str)],
    ) -> Result<()> {
        let cwd = cwd.display().to_string();
        let mut args: Vec<String> = ["respawn-pane", "-k", "-t", pane, "-c", &cwd]
            .map(String::from)
            .to_vec();
        for (k, v) in env {
            args.extend(["-e".to_string(), format!("{k}={v}")]);
        }
        args.push("--".into());
        args.extend(argv.iter().cloned());
        self.run_owned(args)?;
        for (k, v) in tags {
            self.set(pane, k, v)?;
        }
        Ok(())
    }

    pub fn set(&self, pane: &str, key: &str, value: &str) -> Result<()> {
        self.run(&["set-option", "-p", "-t", pane, key, value]).map(drop)
    }

    /// Sets an option of the project's session.
    pub fn set_session(&self, key: &str, value: &str) -> Result<()> {
        // tmux 3.8 wants the colon after an exact session name here.
        self.run(&["set-option", "-t", &format!("{}:", self.target()), key, value])
            .map(drop)
    }

    /// Puts `pane` in the main area. The pane that was there takes its
    /// place in its hidden window; a blank pane is ended instead. That
    /// comes last, after the keyboard moved if `focus`: the blank pane may
    /// be the one calling.
    pub fn show(&self, pane: &str, focus: bool) -> Result<()> {
        let ws = self.workspace()?.context("no workspace window")?;
        if ws.main == pane {
            return if focus { self.select(pane) } else { Ok(()) };
        }
        let blank = self
            .panes()?
            .into_iter()
            .find(|p| p.id == ws.main)
            .is_some_and(|p| p.role == "blank");
        self.run(&["swap-pane", "-d", "-s", pane, "-t", &ws.main])?;
        if focus {
            self.select(pane)?;
        }
        if blank {
            self.kill(&ws.main)?;
        }
        Ok(())
    }

    /// Gives the keyboard to a pane of the workspace.
    pub fn select(&self, pane: &str) -> Result<()> {
        self.run(&["select-pane", "-t", pane]).map(drop)
    }

    /// True when n8s itself runs inside this server.
    pub fn inside(&self) -> bool {
        let Some(var) = std::env::var_os("TMUX") else {
            return false;
        };
        let var = var.to_string_lossy().into_owned();
        let ours = self
            .run(&["display-message", "-p", "-t", &self.target(), "#{socket_path}"])
            .unwrap_or_default();
        !ours.is_empty() && var.split(',').next() == Some(ours.as_str())
    }

    /// Shows the workspace: switches the current client to it when n8s runs
    /// inside this server, else attaches (and waits for the detach).
    pub fn attach(&self) -> Result<()> {
        let window = format!("{}:{WORKSPACE}", self.target());
        self.run(&["select-window", "-t", &window])?;
        if self.inside() {
            return self.run(&["switch-client", "-t", &self.target()]).map(drop);
        }
        // Inside the user's own tmux, n8s's server runs nested.
        let status = self
            .cmd()
            .args(["attach-session", "-t", &self.target()])
            .env_remove("TMUX")
            .status()
            .context("running tmux")?;
        if !status.success() {
            bail!("tmux attach-session failed");
        }
        Ok(())
    }

    /// Detaches the clients of the project's session; nothing is ended.
    pub fn detach(&self) -> Result<()> {
        self.run(&["detach-client", "-s", &self.target()]).map(drop)
    }

    /// Types `text` into the pane, then Enter.
    pub fn type_line(&self, pane: &str, text: &str) -> Result<()> {
        self.literal(pane, text)?;
        self.keys(pane, &["Enter"])
    }

    /// Types `text` into the pane as it is, without Enter.
    pub fn literal(&self, pane: &str, text: &str) -> Result<()> {
        // tmux takes a `;` that ends an argument as its own separator.
        let text = match text.strip_suffix(';') {
            Some(t) => format!("{t}\\;"),
            None => text.to_string(),
        };
        self.run(&["send-keys", "-t", pane, "-l", "--", &text]).map(drop)
    }

    /// Pastes `text` into the pane, bracketed if its program asked for it.
    pub fn paste(&self, pane: &str, text: &str) -> Result<()> {
        self.run(&["set-buffer", "-b", "n8s", "--", text])?;
        self.run(&["paste-buffer", "-p", "-d", "-b", "n8s", "-t", pane])
            .map(drop)
    }

    /// Asks n8s's own pane for `verb`; `i` is the answer of [`Verb::Option`].
    pub fn sign(&self, pane: &str, verb: Verb, i: usize) -> Result<()> {
        self.literal(pane, &verb.sign_of(i).to_string())
    }

    /// For a second, esc does nothing: one pressed twice to leave the left
    /// pane would interrupt the turn of the chat it goes back to. In tmux, so
    /// that it holds for a harness's own screen too.
    pub fn hold_esc(&self) -> Result<()> {
        self.run(&["bind-key", "-n", "Escape", "run-shell", "-b", "true"])?;
        self.run(&["run-shell", "-b", "-d", "1", "-C", "unbind-key -qn Escape"])
            .map(drop)
    }

    /// Sends tmux key names (`Enter`, `M-s`, `j`) to a pane.
    pub fn keys(&self, pane: &str, keys: &[&str]) -> Result<()> {
        let mut args = vec!["send-keys", "-t", pane];
        args.extend(keys);
        self.run(&args).map(drop)
    }

    /// The pane's visible text.
    pub fn capture(&self, pane: &str) -> Result<String> {
        self.run(&["capture-pane", "-p", "-t", pane])
    }

    /// The same, with its colors and styles as escape sequences.
    pub fn capture_styled(&self, pane: &str) -> Result<String> {
        self.run(&["capture-pane", "-p", "-e", "-t", pane])
    }

    /// Whether the pane this process runs in has the keyboard. Outside
    /// tmux there is no other pane, so it does.
    pub fn this_pane_active(&self) -> Result<bool> {
        let Ok(pane) = std::env::var("TMUX_PANE") else {
            return Ok(true);
        };
        if pane.is_empty() {
            return Ok(true);
        }
        Ok(self.run(&["display-message", "-p", "-t", &pane, "#{pane_active}"])? == "1")
    }

    /// Ends a pane as [`Tmux::kill`] does; one whose harness ended may have
    /// closed by itself.
    pub fn close(&self, pane: &str) -> Result<()> {
        match self.kill(pane) {
            Err(e) if self.panes()?.iter().any(|p| p.id == pane) => Err(e),
            _ => Ok(()),
        }
    }

    /// Ends the harness of a chat's pane, if one runs; the pane stays. Waits
    /// for that, so not on a thread that draws.
    pub fn end_harness(&self, p: &Pane) -> Result<()> {
        if p.role == "nitty"
            && p.state == "running"
            && !p.dead
            && let Some(pid) = p.pid
        {
            for harness in end::children(pid)? {
                end::end(harness);
            }
        }
        Ok(())
    }

    /// Ends a pane without a harness, and its process (SIGHUP); its window
    /// goes with it when it was the only pane.
    pub fn kill(&self, pane: &str) -> Result<()> {
        self.run(&["kill-pane", "-t", pane]).map(drop)
    }
}

/// `n8s-<folder>-<hash>`: readable, and distinct for two projects with the
/// same folder name. tmux refuses `.` and `:` in names.
pub fn session_name(root: &Path) -> String {
    let base: String = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(24)
        .collect();
    // FNV-1a: stable across runs and Rust versions, unlike DefaultHasher.
    let hash = root
        .to_string_lossy()
        .bytes()
        .fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    format!("n8s-{base}-{:04x}", hash & 0xffff)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_names_are_safe_and_distinct() {
        let a = session_name(Path::new("/home/v/my.project"));
        let b = session_name(Path::new("/tmp/my.project"));
        assert!(a.starts_with("n8s-my-project-"), "{a}");
        assert_ne!(a, b);
        assert_eq!(a, session_name(Path::new("/home/v/my.project")));
    }
}
