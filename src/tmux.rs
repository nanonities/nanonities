//! tmux: n8s's own server, one session per project, one pane per nitty.
//!
//! n8s only sends tmux commands. The `workspace` window holds the sidebar
//! on the left and the main area on the right, under the timeline; every other nitty's pane
//! waits in a hidden window of its own. A pane carries its nitty's id in
//! the pane option `@n8s`, its role in `@n8s_role` (sidebar, prompt,
//! timeline, home (`headless.rs`), nitty, or blank: the new prompt)
//! and, for a nitty, `@n8s_state` (running, ended, card). Which nitties are
//! live is read from tmux each time, never stored.

use anyhow::{Context, Result, bail};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Stdio};

/// The settings n8s gives its server; `@FOCUS@` is the focus key.
pub const CONF: &str = include_str!("tmux.conf");
/// The name of n8s's own server, as in `tmux -L n8s`.
pub const SERVER: &str = "n8s";
/// Set in every pane when the server is not the default one, so that n8s
/// run inside a pane finds the same server.
pub const SOCKET_ENV: &str = "N8S_TMUX_SOCKET";
pub const WORKSPACE: &str = "workspace";
pub const SIDEBAR_WIDTH: u16 = 30;
/// The timeline's share of the right side. A starting value; the border
/// between it and the main area can be dragged.
pub const TIMELINE_HEIGHT: &str = "50%";

pub const ID: &str = "@n8s";
pub const ROLE: &str = "@n8s_role";
pub const STATE: &str = "@n8s_state";
/// The shown nitty's line on the status bar: a pane option, so it moves
/// with the pane.
pub const STATS: &str = "@n8s_stats";
/// The global line on the status bar: a session option.
pub const GLOBAL: &str = "@n8s_global";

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

/// One pane of the project's session, as tmux reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct Pane {
    pub id: String,
    pub window: String,
    pub nitty: Option<u32>,
    pub role: String,
    pub state: String,
    /// When the pane last printed, in seconds since the epoch; 0 when tmux
    /// is too old to say.
    pub activity: u64,
    pub dead: bool,
    /// The process tmux started in it: `n8s pane`, the harness's parent.
    pub pid: Option<u32>,
}

/// The workspace window: the sidebar, the pane in the main area, and the
/// prompt box across the top of both.
#[derive(Debug, Clone, PartialEq)]
pub struct Workspace {
    pub window: String,
    pub sidebar: String,
    pub main: String,
    pub prompt: Option<String>,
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
        Tmux { socket, session: session_name(root) }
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
        let out = self.cmd().args(args).stdin(Stdio::null()).output().context("running tmux; is it installed?")?;
        if !out.status.success() {
            bail!("tmux {}: {}", args.first().unwrap_or(&""), String::from_utf8_lossy(&out.stderr).trim());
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

    /// Every pane of the project's session; none without a server or session.
    pub fn panes(&self) -> Result<Vec<Pane>> {
        let format = format!(
            "#{{pane_id}}\t#{{window_id}}\t#{{{ID}}}\t#{{{ROLE}}}\t#{{{STATE}}}\t#{{pane_last_output_time}}\t#{{pane_dead}}\t#{{pane_pid}}"
        );
        let Ok(out) = self.run(&["list-panes", "-s", "-t", &self.target(), "-F", &format]) else {
            return Ok(Vec::new());
        };
        Ok(out
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                let [id, window, nitty, role, state, activity, dead, pid] = f[..] else { return None };
                Some(Pane {
                    id: id.into(),
                    window: window.into(),
                    nitty: nitty.parse().ok(),
                    role: role.into(),
                    state: state.into(),
                    activity: activity.parse().unwrap_or(0),
                    dead: dead == "1",
                    pid: pid.parse().ok(),
                })
            })
            .collect())
    }

    /// The nitties whose harness is running: id to pane id.
    pub fn live(&self) -> Result<BTreeMap<u32, String>> {
        Ok(self
            .panes()?
            .into_iter()
            .filter(|p| p.state == "running" && !p.dead)
            .filter_map(|p| Some((p.nitty?, p.id)))
            .collect())
    }

    /// The nitty's pane, running or not.
    pub fn pane_of(&self, nitty: u32) -> Result<Option<Pane>> {
        Ok(self.panes()?.into_iter().find(|p| p.nitty == Some(nitty) && p.role == "nitty"))
    }

    pub fn workspace(&self) -> Result<Option<Workspace>> {
        let panes = self.panes()?;
        let Some(sidebar) = panes.iter().find(|p| p.role == "sidebar") else { return Ok(None) };
        let here = || panes.iter().filter(|p| p.window == sidebar.window && p.id != sidebar.id);
        let Some(main) = here().find(|p| p.role != "prompt" && p.role != "timeline") else {
            return Ok(None);
        };
        let with = |role: &str| here().find(|p| p.role == role).map(|p| p.id.clone());
        let (prompt, timeline) = (with("prompt"), with("timeline"));
        Ok(Some(Workspace { window: sidebar.window.clone(), sidebar: sidebar.id.clone(), main: main.id.clone(), prompt, timeline }))
    }

    /// The window's width and height, and the pane's height.
    pub fn sizes(&self, pane: &str) -> Result<(u16, u16, u16)> {
        let out = self.run(&["display-message", "-p", "-t", pane, "#{window_width} #{window_height} #{pane_height}"])?;
        let mut n = out.split_whitespace().map(|s| s.parse::<u16>().unwrap_or(0));
        let mut next = || n.next().unwrap_or(0);
        Ok((next(), next(), next()))
    }

    pub fn resize_height(&self, pane: &str, height: u16) -> Result<()> {
        self.run(&["resize-pane", "-t", pane, "-y", &height.to_string()]).map(drop)
    }

    /// Creates the session and its workspace window, or repairs them: a
    /// missing or dead sidebar, a missing main area, prompt box or timeline. Sources
    /// `conf` each time, written to `conf_path`. The timeline is only there if
    /// `above`.
    pub fn ensure_workspace(&self, cwd: &Path, [sidebar, blank, prompt, timeline]: [&[String]; 4], env: &[(String, String)], conf: (&Path, &str), above: bool) -> Result<Workspace> {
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
            let args = ["new-session", "-d", "-s", &self.session, "-n", WORKSPACE, "-x", "200", "-y", "50", "-c", &cwd, "-P", "-F", "#{pane_id}"];
            let pane = self.run_owned(with(args.map(String::from).to_vec(), blank))?;
            self.set(&pane, ROLE, "blank")?;
        }
        std::fs::write(conf.0, conf.1).with_context(|| format!("writing {}", conf.0.display()))?;
        self.run(&["source-file", &conf.0.display().to_string()])?;
        let window = format!("{}:{WORKSPACE}", self.target());
        let panes = self.panes()?;
        let sidebar_pane = match panes.iter().find(|p| p.role == "sidebar") {
            Some(p) if p.dead => {
                self.run_owned(with(vec!["respawn-pane".into(), "-k".into(), "-t".into(), p.id.clone(), "-c".into(), cwd.clone()], sidebar))?;
                p.id.clone()
            }
            Some(p) => p.id.clone(),
            None => {
                let width = SIDEBAR_WIDTH.to_string();
                let args = vec!["split-window", "-hb", "-d", "-l", &width, "-t", &window, "-c", &cwd, "-P", "-F", "#{pane_id}"];
                let pane = self.run_owned(with(args.into_iter().map(String::from).collect(), sidebar))?;
                self.set(&pane, ROLE, "sidebar")?;
                self.run(&["set-option", "-p", "-t", &pane, "remain-on-exit", "on"])?;
                pane
            }
        };
        if self.workspace()?.is_none() {
            // Back in its place: under the timeline, when that is still there.
            let above = panes.iter().find(|p| p.role == "timeline").map(|p| p.id.as_str());
            let (way, at) = above.map_or(("-h", sidebar_pane.as_str()), |t| ("-v", t));
            let args = vec!["split-window", way, "-d", "-t", at, "-c", &cwd, "-P", "-F", "#{pane_id}"];
            let pane = self.run_owned(with(args.into_iter().map(String::from).collect(), blank))?;
            self.set(&pane, ROLE, "blank")?;
        }
        if self.workspace()?.is_some_and(|w| w.prompt.is_none()) {
            // Across the whole window, above the sidebar and the main area.
            let args = vec!["split-window", "-v", "-b", "-f", "-d", "-l", "3", "-t", &sidebar_pane, "-c", &cwd, "-P", "-F", "#{pane_id}"];
            let pane = self.run_owned(with(args.into_iter().map(String::from).collect(), prompt))?;
            self.set(&pane, ROLE, "prompt")?;
        }
        if let Some(w) = self.workspace()?.filter(|w| above && w.timeline.is_none()) {
            let args = vec!["split-window", "-v", "-b", "-d", "-l", TIMELINE_HEIGHT, "-t", &w.main, "-c", &cwd, "-P", "-F", "#{pane_id}"];
            let pane = self.run_owned(with(args.into_iter().map(String::from).collect(), timeline))?;
            self.set(&pane, ROLE, "timeline")?;
        }
        let width = SIDEBAR_WIDTH.to_string();
        self.run(&["resize-pane", "-t", &sidebar_pane, "-x", &width])?;
        let hook = format!("resize-pane -t {sidebar_pane} -x {width}");
        self.run(&["set-hook", "-t", &self.session, "client-resized", &hook])?;
        self.workspace()?.context("the workspace window is incomplete")
    }

    fn run_owned(&self, args: Vec<String>) -> Result<String> {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        self.run(&refs)
    }

    /// Starts `argv` in a new hidden window of the project's session, which
    /// must exist, and tags its pane. Returns the pane id.
    pub fn launch(&self, name: &str, cwd: &Path, argv: &[String], env: &[(String, String)], tags: &[(&str, &str)]) -> Result<String> {
        let cwd = cwd.display().to_string();
        let mut args: Vec<String> = ["new-window", "-d", "-t", &format!("{}:", self.target()), "-n", name, "-c", &cwd, "-P", "-F", "#{pane_id}"]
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
    pub fn respawn(&self, pane: &str, cwd: &Path, argv: &[String], env: &[(String, String)], tags: &[(&str, &str)]) -> Result<()> {
        let cwd = cwd.display().to_string();
        let mut args: Vec<String> = ["respawn-pane", "-k", "-t", pane, "-c", &cwd].map(String::from).to_vec();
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

    /// Sets a pane option.
    pub fn set(&self, pane: &str, key: &str, value: &str) -> Result<()> {
        self.run(&["set-option", "-p", "-t", pane, key, value]).map(drop)
    }

    /// Sets an option of the project's session.
    pub fn set_session(&self, key: &str, value: &str) -> Result<()> {
        // tmux 3.8 wants the colon after an exact session name here.
        self.run(&["set-option", "-t", &format!("{}:", self.target()), key, value]).map(drop)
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
        let blank = self.panes()?.into_iter().find(|p| p.id == ws.main).is_some_and(|p| p.role == "blank");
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
        let Some(var) = std::env::var_os("TMUX") else { return false };
        let var = var.to_string_lossy().into_owned();
        let ours = self.run(&["display-message", "-p", "-t", &self.target(), "#{socket_path}"]).unwrap_or_default();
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
        let status = self.cmd().args(["attach-session", "-t", &self.target()]).env_remove("TMUX").status().context("running tmux")?;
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
        self.run(&["paste-buffer", "-p", "-d", "-b", "n8s", "-t", pane]).map(drop)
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

    /// Ends a pane and its process (SIGHUP); its window goes with it when
    /// it was the only pane.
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
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .take(24)
        .collect();
    // FNV-1a: stable across runs and Rust versions, unlike DefaultHasher.
    let hash = root.to_string_lossy().bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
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
