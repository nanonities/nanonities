//! The login of a harness: whether it has one, and its own login in a popup
//! (`login_popup.rs`). n8s never sees a password or a key.

use crate::app::ctx::Ctx;
use crate::app::target::Target;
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

/// pi's own flag, which the user may write too.
const API_KEY: &str = "--api-key";

pub struct Login {
    pub harness: Harness,
    /// The one pi logs in to: `xai`. None: any of them, and claude's only one.
    pub provider: Option<String>,
    /// pi saves a key instead of signing in with an account.
    pub api_key: bool,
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
            api_key: false,
            program: program.unwrap_or_else(|| default_command(s.harness).into()),
        }
    }

    /// The one of `harness`, at `provider` if it is named, for pi.
    pub fn at(ctx: &Ctx, harness: Harness, provider: Option<String>) -> Result<Login> {
        let on = Layer {
            harness: Some(harness),
            ..Layer::default()
        };
        let of = Login::of(&config::resolve_new([ctx.configured()?], on));
        let provider = provider.filter(|_| harness == Harness::Pi);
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
            (Harness::Codex, _) => &["login", "status"],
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
            // Its warnings may come before.
            (Harness::Codex, _) => out
                .lines()
                .any(|l| l.starts_with("Logged in") || l.starts_with("API key configured")),
        })
    }

    /// The providers pi knows. Only its error for a wrong one lists them.
    pub fn providers(&self, dir: &Path) -> Result<Vec<String>> {
        let out = self.says(&["auth", "login", "nope"], dir)?;
        let list = out.lines().find_map(|l| l.trim().strip_prefix("Providers:"));
        let all = list.with_context(|| format!("{} did not list its providers", self.program))?;
        Ok(all.split(',').map(|p| p.trim().to_string()).collect())
    }

    /// Its own login, or its logout, for the terminal it is run in.
    pub fn command(&self, out: bool) -> Command {
        let mut c = Command::new(&self.program);
        let what = if out { "logout" } else { "login" };
        let key = self.api_key && !out;
        match self.harness {
            Harness::Pi | Harness::Claude => {
                c.args(["auth", what]).args(&self.provider);
                if key && self.harness == Harness::Pi {
                    c.arg(API_KEY);
                }
            }
            Harness::Codex => {
                c.arg(what);
                if key {
                    c.arg("--with-api-key");
                }
            }
        }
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

/// What a user wrote after `/login`, or in the popup: the provider, and
/// whether it is to save a key.
pub fn wanted(text: &str) -> (Option<&str>, bool) {
    let key = text.split_whitespace().any(|w| w == API_KEY);
    (text.split_whitespace().find(|w| !w.starts_with('-')), key)
}

/// The same, but the first word may name a harness, whose login it is then:
/// `/login codex`.
fn named(text: &str) -> (Option<Harness>, Option<&str>, bool) {
    let (first, key) = wanted(text);
    match first.and_then(|w| w.parse().ok()) {
        Some(h) => {
            let mut words = text.split_whitespace().filter(|w| !w.starts_with('-'));
            (Some(h), words.nth(1), key)
        }
        None => (None, first, key),
    }
}

/// Opens the login of `harness` in a popup. `switch`: a yes to go on there at
/// a usage limit waits for it (`fallback.rs`).
pub fn open(ctx: &Ctx, harness: Harness, provider: Option<&str>, switch: bool) -> Result<()> {
    popup(ctx, harness, provider, if switch { &["--switch"] } else { &[] })
}

/// `/login` and `/logout`, for the harness `text` names, or for that of the
/// chat the line was for. `text`: what followed.
pub fn asked(ctx: &Ctx, t: Target, text: &str, out: bool) -> Result<()> {
    let default = ctx.default_harness()?;
    let (named, provider, key) = named(text);
    let harness = match (named, t) {
        (Some(h), _) => h,
        (None, Target::Chat(id)) => ctx.store.get(id)?.harness().unwrap_or(default),
        (None, Target::New { on }) => on.unwrap_or(default),
    };
    let flags = [out.then_some("--out"), key.then_some(API_KEY)];
    popup(ctx, harness, provider, &flags.into_iter().flatten().collect::<Vec<_>>())
}

fn popup(ctx: &Ctx, harness: Harness, provider: Option<&str>, flags: &[&str]) -> Result<()> {
    let mut argv = vec![ctx.exe(), "login".into(), harness.to_string()];
    argv.extend(provider.map(|p| format!("--provider={p}")));
    argv.extend(flags.iter().map(|f| f.to_string()));
    ctx.tmux.popup(&argv, &ctx.pane_env(), &ctx.store.root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_may_name_its_harness_its_provider_or_both() {
        for (text, want) in [
            ("", (None, None, false)),
            ("xai", (None, Some("xai"), false)),
            ("codex", (Some(Harness::Codex), None, false)),
            ("codex --api-key", (Some(Harness::Codex), None, true)),
            ("--api-key pi xai", (Some(Harness::Pi), Some("xai"), true)),
        ] {
            assert_eq!(named(text), want, "{text}");
        }
    }
}
