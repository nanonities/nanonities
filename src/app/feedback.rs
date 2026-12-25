//! Feedback about n8s itself, as an issue on its repository (Contributions
//! points 1 to 4, 7 and 8). `/feedback <text>`, or an agent when the user
//! allows it, writes a draft; a popup shows all that will be published, and
//! n8s sends exactly that after the user's yes. The agent never sends.

use crate::app::ctx::{Ctx, enabled};
use crate::domain::nitty::NittyId;
use crate::domain::nitty::WAITING;
use crate::store::Store;
use anyhow::{Context, Result, bail, ensure};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub(crate) const HOST: &str = "github.com";
pub(crate) const REPO: &str = "nanonities/nanonities";

/// The draft, in the chat's folder, or in `.nanonities/` for a new prompt.
pub const DRAFT: &str = "feedback.md";
/// A draft that a newer one took the place of, or that the browser got.
pub(crate) const OLD: &str = "feedback.old.md";
/// The draft as last shown: an agent's draft is shown by itself only once.
const SEEN: &str = "feedback.seen";
/// Held by the popup, in `.nanonities/`: one is open at a time.
const LOCK: &str = "feedback.lock";
/// How the line that n8s adds starts.
pub(crate) const FOOTER: &str = "Written in n8s ";

pub(crate) const KEY: &str = "contributions";
/// A key counts only after this long without one: the popup may open while
/// the user types, and a key held down repeats after about half a second.
pub(crate) const QUIET: Duration = Duration::from_millis(600);
/// Longer addresses are refused by GitHub or cut by browsers.
const URL_MAX: usize = 8000;

pub(crate) fn enable(path: &Path) -> Result<()> {
    let text = if path.exists() {
        fs::read_to_string(path)?
    } else {
        String::new()
    };
    let new = crate::store::config_file::set_key(&text, KEY, "true", |l| l.contributions = Some(true))
        .with_context(|| format!("in {}", path.display()))?;
    Ok(crate::store::config_file::write_config(path, &new)?)
}

/// What follows `/feedback`, if the line is that command.
pub fn command(line: &str) -> Option<&str> {
    let rest = line.trim().strip_prefix("/feedback")?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| rest.trim())
}

/// Takes the line if it is `/feedback`: the popup opens on its draft.
pub fn taken(ctx: &Ctx, id: Option<NittyId>, line: &str) -> Result<bool> {
    let Some(text) = command(line) else { return Ok(false) };
    ensure!(ctx.tmux.attached(), "/feedback needs the workspace open in a terminal");
    let dir = folder(ctx, id)?;
    if !text.is_empty() {
        write(&dir, text, &footer(ctx, id)?)?;
    } else if read(&dir)?.is_none() {
        bail!("write the suggestion too: /feedback <text>");
    }
    open(ctx, id)?;
    Ok(true)
}

fn open(ctx: &Ctx, id: Option<NittyId>) -> Result<()> {
    let mut argv = vec![ctx.exe.display().to_string(), "feedback".to_string()];
    argv.extend(id.map(|i| i.to_string()));
    ctx.tmux.popup(&argv, &ctx.pane_env(), &ctx.store.root)
}

pub(crate) fn folder(ctx: &Ctx, id: Option<NittyId>) -> Result<PathBuf> {
    Ok(match id {
        Some(id) => ctx.store.get(id)?.dir,
        None => ctx.store.dir(),
    })
}

/// The version, the OS and the harness: all that n8s adds.
pub(crate) fn footer(ctx: &Ctx, id: Option<NittyId>) -> Result<String> {
    let harness = match id {
        Some(id) => ctx.store.get(id)?.harness(),
        None => None,
    };
    let harness = harness.map_or_else(|| ctx.default_harness(), Ok)?;
    Ok(format!(
        "{FOOTER}{}, {} {}, {harness}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    ))
}

/// The user's text as the draft. One that was not sent is kept aside.
pub(crate) fn write(dir: &Path, text: &str, footer: &str) -> Result<()> {
    let path = dir.join(DRAFT);
    if path.exists() {
        fs::rename(&path, dir.join(OLD))?;
    }
    fs::write(
        &path,
        format!("# {}\n\n{text}\n\n{footer}\n", crate::domain::text::title_of(text)),
    )?;
    seen(dir)
}

/// Adds n8s's line to a draft without one.
pub(crate) fn finish(dir: &Path, footer: &str) -> Result<()> {
    let path = dir.join(DRAFT);
    let text = fs::read_to_string(&path)?;
    if !text.lines().any(|l| l.starts_with(FOOTER)) {
        fs::write(&path, format!("{}\n\n{footer}\n", text.trim_end()))?;
    }
    Ok(())
}

pub(crate) fn seen(dir: &Path) -> Result<()> {
    if let Ok(text) = fs::read(dir.join(DRAFT)) {
        fs::write(dir.join(SEEN), text)?;
    }
    Ok(())
}

/// Opens the popup on the draft of an agent whose turn ended, if the user
/// allows it and has not seen that draft. The chat it is from.
pub fn offered(ctx: &Ctx) -> Result<Option<NittyId>> {
    if !enabled(ctx) || !ctx.tmux.attached() {
        return Ok(None);
    }
    let Some((id, dir)) = drafted(&ctx.store)? else {
        return Ok(None);
    };
    // Freed before the popup starts, which takes it.
    if lock(&ctx.store)?.is_none() {
        return Ok(None);
    }
    finish(&dir, &footer(ctx, Some(id))?)?;
    // Before it opens: a popup that fails to open is not tried forever.
    seen(&dir)?;
    open(ctx, Some(id))?;
    Ok(Some(id))
}

fn drafted(store: &Store) -> Result<Option<(NittyId, PathBuf)>> {
    for n in store.all()? {
        if !n.file(DRAFT).is_file() || !n.file(WAITING).exists() {
            continue;
        }
        if read(&n.dir)?.is_some() && fs::read(n.file(DRAFT))? != fs::read(n.file(SEEN)).unwrap_or_default() {
            return Ok(Some((n.id, n.dir)));
        }
    }
    Ok(None)
}

/// `None` while a popup is open.
pub(crate) fn lock(store: &Store) -> Result<Option<File>> {
    let f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(store.dir().join(LOCK))?;
    Ok(f.try_lock().is_ok().then_some(f))
}

/// What is published, and nothing else is.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Draft {
    pub(crate) title: String,
    pub(crate) body: String,
}

impl Draft {
    fn parse(text: &str) -> Option<Draft> {
        let (title, body) = text.trim().split_once('\n').unwrap_or((text.trim(), ""));
        let title = title.trim_start_matches('#').trim().to_string();
        (!title.is_empty()).then(|| Draft {
            title,
            body: body.trim().to_string(),
        })
    }
}

pub(crate) fn read(dir: &Path) -> Result<Option<Draft>> {
    let path = dir.join(DRAFT);
    if !path.exists() {
        return Ok(None);
    }
    Ok(Draft::parse(
        &fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?,
    ))
}

/// Who sends it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Account {
    /// This login of `gh`.
    Gh(String),
    /// Without `gh` or a login: whoever is logged in in the browser.
    Browser,
    /// There is a login, but GitHub did not say whose.
    Unknown(String),
}

/// The programs that send, so that tests never run the real ones.
pub(crate) struct Programs {
    pub(crate) gh: String,
    pub(crate) browser: String,
    /// How long GitHub may take.
    pub(crate) limit: Duration,
    /// How long the browser's command is watched for a failure.
    pub(crate) watch: Duration,
}

impl Default for Programs {
    fn default() -> Self {
        let browser = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        Programs {
            gh: "gh".into(),
            browser: browser.into(),
            limit: Duration::from_secs(30),
            watch: Duration::from_secs(3),
        }
    }
}

impl Programs {
    /// Runs `gh`; what it printed.
    fn gh(&self, args: &[&str]) -> Result<String> {
        let mut child = Command::new(&self.gh)
            .args(args)
            .env("GH_PROMPT_DISABLED", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("running gh")?;
        // Read aside, or a full pipe would stop it.
        let drain = |mut from: Box<dyn Read + Send>| {
            std::thread::spawn(move || {
                let mut out = Vec::new();
                let _ = from.read_to_end(&mut out);
                String::from_utf8_lossy(&out).trim().to_string()
            })
        };
        let out = drain(Box::new(child.stdout.take().context("no stdout")?));
        let err = drain(Box::new(child.stderr.take().context("no stderr")?));
        let start = Instant::now();
        let status = loop {
            if let Some(s) = child.try_wait()? {
                break s;
            }
            if start.elapsed() > self.limit {
                let _ = child.kill();
                let _ = child.wait();
                bail!("gh gave no answer in {} s", self.limit.as_secs());
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        if !status.success() {
            let err = err.join().unwrap_or_default();
            bail!("gh failed: {}", if err.is_empty() { status.to_string() } else { err });
        }
        Ok(out.join().unwrap_or_default())
    }

    pub(crate) fn account(&self) -> Account {
        // Tells a missing login from a GitHub that does not answer. The token
        // is dropped here.
        if self.gh(&["auth", "token", "--hostname", HOST]).is_err() {
            return Account::Browser;
        }
        match self.gh(&["api", "user", "--hostname", HOST, "--jq", ".login"]) {
            Ok(login) if !login.is_empty() => Account::Gh(login),
            Ok(_) => Account::Unknown("gh did not say which account is logged in".into()),
            Err(e) => Account::Unknown(format!("{e:#}")),
        }
    }

    /// Opens the issue; its address.
    pub(crate) fn create(&self, d: &Draft) -> Result<String> {
        let repo = format!("{HOST}/{REPO}");
        self.gh(&[
            "issue", "create", "--repo", &repo, "--title", &d.title, "--body", &d.body,
        ])
    }

    pub(crate) fn browse(&self, d: &Draft) -> Result<()> {
        let url = format!(
            "https://{HOST}/{REPO}/issues/new?title={}&body={}",
            encode(&d.title),
            encode(&d.body)
        );
        ensure!(
            url.len() <= URL_MAX,
            "too long for the browser: shorten it, or log in with `gh auth login`"
        );
        let mut c = Command::new(&self.browser);
        c.arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: only setsid, which is async-signal-safe. In its own session
        // the browser outlives the popup's terminal.
        unsafe {
            c.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let mut child = c.spawn().with_context(|| format!("running {}", self.browser))?;
        let start = Instant::now();
        while start.elapsed() < self.watch {
            if let Some(s) = child.try_wait()? {
                ensure!(
                    s.success(),
                    "{} could not open a browser; you can log in with `gh auth login`",
                    self.browser
                );
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // Still running: it is the browser itself.
        Ok(())
    }
}

/// Percent-encoded, for a query.
pub(crate) fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_command_is_taken() {
        assert_eq!(command("/feedback"), Some(""));
        assert_eq!(command(" /feedback  a b\nc "), Some("a b\nc"));
        assert_eq!(
            [command("/feedbacks a"), command("see /feedback"), command("feedback")],
            [None; 3]
        );
    }
}
