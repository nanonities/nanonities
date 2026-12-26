//! The login of a harness: whether it has one, and its own login in a popup
//! (`login_popup.rs`). n8s never sees a password or a key.

use crate::app::ctx::Ctx;
use crate::domain::config::{self, Layer, Settings};
use crate::domain::harness::Harness;
use crate::harness::default_command;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// The longest a harness may take to say whether it has a login.
const LIMIT: Duration = Duration::from_secs(20);

pub struct Login {
    pub harness: Harness,
    /// The one pi logs in to: `xai`. None: any of them, and claude's only one.
    pub provider: Option<String>,
    program: String,
}

impl Login {
    /// The one that a chat with these settings needs.
    pub fn of(s: &Settings) -> Login {
        let program = s.command.clone();
        let provider = s
            .llm
            .as_deref()
            .and_then(|l| l.split_once('/'))
            .map(|l| l.0.to_string());
        Login {
            harness: s.harness,
            provider: provider.filter(|_| s.harness == Harness::Pi),
            program: program.unwrap_or_else(|| default_command(s.harness).into()),
        }
    }

    /// The one of `harness`, at `provider` if it is named.
    pub fn at(ctx: &Ctx, harness: Harness, provider: Option<String>) -> Result<Login> {
        let on = Layer {
            harness: Some(harness),
            ..Layer::default()
        };
        let of = Login::of(&config::resolve_new([ctx.configured()?], on));
        Ok(Login { provider, ..of })
    }

    /// Whether its program is there.
    pub fn installed(&self) -> bool {
        let runs = |p: &Path| {
            p.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        };
        if self.program.contains('/') {
            return runs(Path::new(&self.program));
        }
        std::env::var_os("PATH").is_some_and(|all| std::env::split_paths(&all).any(|d| runs(&d.join(&self.program))))
    }

    /// Whether it has a login, as the harness itself says, run in `dir`.
    pub fn ready(&self, dir: &Path) -> Result<bool> {
        let args: &[&str] = match (self.harness, &self.provider) {
            (Harness::Claude, _) => &["auth", "status"],
            (Harness::Pi, Some(p)) => &["auth", "check", "--provider", p, "--json"],
            (Harness::Pi, None) => &["--list-models"],
        };
        let out = self.says(args, dir)?;
        let json = || {
            serde_json::from_str::<Value>(out.trim())
                .ok()
                .with_context(|| format!("`{} {}` gave no answer n8s can read", self.program, args.join(" ")))
        };
        Ok(match (self.harness, &self.provider) {
            (Harness::Claude, _) => json()?["loggedIn"] == true,
            (Harness::Pi, Some(_)) => json()?["status"] == "ready",
            // A table of the models it can use, or a sentence.
            (Harness::Pi, None) => out.trim_start().starts_with("provider"),
        })
    }

    /// The providers pi knows. Only its error for a wrong one lists them.
    pub fn providers(&self, dir: &Path) -> Result<Vec<String>> {
        let out = self.says(&["auth", "login", "nope"], dir)?;
        let list = out.lines().find_map(|l| l.trim().strip_prefix("Providers:"));
        let all = list.with_context(|| format!("{} did not list its providers", self.program))?;
        Ok(all.split(',').map(|p| p.trim().to_string()).collect())
    }

    /// Its own login, for the terminal it is run in.
    pub fn command(&self) -> Command {
        let mut c = Command::new(&self.program);
        c.args(["auth", "login"]).args(&self.provider);
        c
    }

    /// What it writes, on either stream.
    fn says(&self, args: &[&str], dir: &Path) -> Result<String> {
        let (mut out, theirs) = std::io::pipe()?;
        let mut c = Command::new(&self.program);
        c.args(args).current_dir(dir).stdin(Stdio::null());
        c.stdout(theirs.try_clone()?).stderr(theirs);
        let mut child = c.spawn().with_context(|| format!("running {}", self.program))?;
        // It holds the writing ends, which would keep the reader waiting.
        drop(c);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = out.read_to_end(&mut text);
            let _ = tx.send(text);
        });
        let text = rx.recv_timeout(LIMIT);
        if text.is_err() {
            let _ = child.kill();
        }
        child.wait()?;
        let Ok(text) = text else {
            bail!("{} gave no answer in {} s", self.program, LIMIT.as_secs());
        };
        Ok(String::from_utf8_lossy(&text).into_owned())
    }
}

/// Opens the login of `harness` in a popup. `switch`: a yes to go on there at
/// a usage limit waits for it (`fallback.rs`).
pub fn open(ctx: &Ctx, harness: Harness, provider: Option<&str>, switch: bool) -> Result<()> {
    let mut argv = vec![ctx.exe(), "login".into(), harness.to_string()];
    argv.extend(provider.map(|p| format!("--provider={p}")));
    argv.extend(switch.then(|| "--switch".into()));
    ctx.tmux.popup(&argv, &ctx.pane_env(), &ctx.store.root)
}
