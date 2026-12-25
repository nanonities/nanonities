//! Feedback about n8s itself, as an issue on its repository (Contributions
//! points 1 to 4, 7 and 8). `/feedback <text>`, or an agent when the user
//! allows it, writes a draft; a popup shows all that will be published, and
//! n8s sends exactly that after the user's yes. The agent never sends.

use crate::config::Layer;
use crate::nitty::WAITING;
use crate::run::Ctx;
use crate::store::Store;
use crate::text::whole;
use anyhow::{Context, Result, bail, ensure};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::Stylize;
use ratatui::text::Line;
use ratatui::widgets::{Block, Paragraph};
use ratatui::{DefaultTerminal, Frame};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const HOST: &str = "github.com";
const REPO: &str = "nanonities/nanonities";

/// The draft, in the chat's folder, or in `.nanonities/` for a new prompt.
pub const DRAFT: &str = "feedback.md";
/// A draft that a newer one took the place of, or that the browser got.
const OLD: &str = "feedback.old.md";
/// The draft as last shown: an agent's draft is shown by itself only once.
const SEEN: &str = "feedback.seen";
/// Held by the popup, in `.nanonities/`: one is open at a time.
const LOCK: &str = "feedback.lock";
/// How the line that n8s adds starts.
const FOOTER: &str = "Written in n8s ";

const KEY: &str = "contributions";
/// A key counts only after this long without one: the popup may open while
/// the user types, and a key held down repeats after about half a second.
const QUIET: Duration = Duration::from_millis(600);
/// Longer addresses are refused by GitHub or cut by browsers.
const URL_MAX: usize = 8000;

/// Whether the user turned it on, in their own configuration. A project's is
/// never asked: a cloned one could turn it on.
pub fn enabled(ctx: &Ctx) -> bool {
    ctx.global_path
        .as_ref()
        .and_then(|p| Layer::load(p).ok())
        .and_then(|l| l.contributions)
        == Some(true)
}

fn enable(path: &Path) -> Result<()> {
    let text = if path.exists() {
        fs::read_to_string(path)?
    } else {
        String::new()
    };
    let new = crate::config_file::set_key(&text, KEY, "true", |l| l.contributions = Some(true))
        .with_context(|| format!("in {}", path.display()))?;
    crate::config_file::write_config(path, &new)
}

/// What follows `/feedback`, if the line is that command.
pub fn command(line: &str) -> Option<&str> {
    let rest = line.trim().strip_prefix("/feedback")?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| rest.trim())
}

/// Takes the line if it is `/feedback`: the popup opens on its draft.
pub fn taken(ctx: &Ctx, id: Option<u32>, line: &str) -> Result<bool> {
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

fn open(ctx: &Ctx, id: Option<u32>) -> Result<()> {
    let mut argv = vec![ctx.exe.display().to_string(), "feedback".to_string()];
    argv.extend(id.map(|i| i.to_string()));
    ctx.tmux.popup(&argv, &ctx.pane_env(), &ctx.store.root)
}

fn folder(ctx: &Ctx, id: Option<u32>) -> Result<PathBuf> {
    Ok(match id {
        Some(id) => ctx.store.get(id)?.dir,
        None => ctx.store.dir(),
    })
}

/// The version, the OS and the harness: all that n8s adds.
fn footer(ctx: &Ctx, id: Option<u32>) -> Result<String> {
    let harness = match id {
        Some(id) => ctx.store.get(id)?.meta.harness,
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
fn write(dir: &Path, text: &str, footer: &str) -> Result<()> {
    let path = dir.join(DRAFT);
    if path.exists() {
        fs::rename(&path, dir.join(OLD))?;
    }
    fs::write(
        &path,
        format!("# {}\n\n{text}\n\n{footer}\n", crate::text::title_of(text)),
    )?;
    seen(dir)
}

/// Adds n8s's line to a draft without one.
fn finish(dir: &Path, footer: &str) -> Result<()> {
    let path = dir.join(DRAFT);
    let text = fs::read_to_string(&path)?;
    if !text.lines().any(|l| l.starts_with(FOOTER)) {
        fs::write(&path, format!("{}\n\n{footer}\n", text.trim_end()))?;
    }
    Ok(())
}

fn seen(dir: &Path) -> Result<()> {
    if let Ok(text) = fs::read(dir.join(DRAFT)) {
        fs::write(dir.join(SEEN), text)?;
    }
    Ok(())
}

/// Opens the popup on the draft of an agent whose turn ended, if the user
/// allows it and has not seen that draft. The chat it is from.
pub fn offered(ctx: &Ctx) -> Result<Option<u32>> {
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

fn drafted(store: &Store) -> Result<Option<(u32, PathBuf)>> {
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
fn lock(store: &Store) -> Result<Option<File>> {
    let f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(store.dir().join(LOCK))?;
    Ok(f.try_lock().is_ok().then_some(f))
}

/// What is published, and nothing else is.
#[derive(Debug, Clone, PartialEq)]
struct Draft {
    title: String,
    body: String,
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

fn read(dir: &Path) -> Result<Option<Draft>> {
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
enum Account {
    /// This login of `gh`.
    Gh(String),
    /// Without `gh` or a login: whoever is logged in in the browser.
    Browser,
    /// There is a login, but GitHub did not say whose.
    Unknown(String),
}

/// The programs that send, so that tests never run the real ones.
struct Programs {
    gh: String,
    browser: String,
    /// How long GitHub may take.
    limit: Duration,
    /// How long the browser's command is watched for a failure.
    watch: Duration,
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

    fn account(&self) -> Account {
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
    fn create(&self, d: &Draft) -> Result<String> {
        let repo = format!("{HOST}/{REPO}");
        self.gh(&[
            "issue", "create", "--repo", &repo, "--title", &d.title, "--body", &d.body,
        ])
    }

    fn browse(&self, d: &Draft) -> Result<()> {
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
fn encode(text: &str) -> String {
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

#[derive(Debug, Clone, PartialEq)]
enum Page {
    /// The privacy notice: the setting is off.
    Notice,
    Preview,
    /// It went out: how.
    Done(String),
}

#[derive(Debug, PartialEq)]
enum Act {
    None,
    Enable,
    Send,
    Edit,
    Leave,
}

struct Popup {
    dir: PathBuf,
    config: Option<PathBuf>,
    footer: String,
    programs: Programs,
    page: Page,
    /// The draft and the account as on screen: what a yes is about.
    draft: Option<Draft>,
    account: Option<Account>,
    scroll: usize,
    /// The lines there are and the lines on screen, as last drawn.
    size: (usize, usize),
    status: String,
    /// The last key, or when something new came on screen.
    last: Instant,
}

impl Popup {
    fn new(dir: PathBuf, config: Option<PathBuf>, footer: String, on: bool, programs: Programs) -> Popup {
        let page = if on { Page::Preview } else { Page::Notice };
        Popup {
            dir,
            config,
            footer,
            programs,
            page,
            draft: None,
            account: None,
            scroll: 0,
            size: (0, 0),
            status: String::new(),
            last: Instant::now(),
        }
    }

    /// Takes up the draft and the account, to show them.
    fn load(&mut self) -> Result<()> {
        if self.dir.join(DRAFT).exists() {
            finish(&self.dir, &self.footer)?;
        }
        self.draft = read(&self.dir)?;
        self.account = Some(self.programs.account());
        self.scroll = 0;
        Ok(())
    }

    fn key(&mut self, k: KeyEvent, now: Instant) -> Act {
        if k.kind == KeyEventKind::Release {
            return Act::None;
        }
        let quiet = now.saturating_duration_since(self.last) >= QUIET;
        let page = self.size.1.saturating_sub(1).max(1);
        let most = self.size.0.saturating_sub(self.size.1);
        // Reading is free at any time.
        let to = match k.code {
            KeyCode::Up => Some(self.scroll.saturating_sub(1)),
            KeyCode::Down => Some(self.scroll + 1),
            KeyCode::PageUp => Some(self.scroll.saturating_sub(page)),
            KeyCode::PageDown => Some(self.scroll + page),
            KeyCode::Home => Some(0),
            KeyCode::End => Some(most),
            _ => None,
        };
        if let Some(to) = to {
            self.scroll = to.min(most);
            return Act::None;
        }
        self.last = now;
        if !quiet {
            return Act::None;
        }
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        match (&self.page, k.code) {
            (_, KeyCode::Esc) => Act::Leave,
            (Page::Done(_), KeyCode::Enter) => Act::Leave,
            (Page::Notice | Page::Preview, KeyCode::Char('n')) if alt => Act::Leave,
            // Not the key that sends: pressed twice, it would.
            (Page::Notice, KeyCode::Char('o')) if alt => Act::Enable,
            (Page::Preview, KeyCode::Char('y')) if alt => Act::Send,
            (Page::Preview, KeyCode::Char('e')) if alt => Act::Edit,
            _ => Act::None,
        }
    }

    fn enable(&mut self) -> Result<()> {
        enable(
            self.config
                .as_deref()
                .context("there is no home folder for the configuration")?,
        )?;
        self.page = Page::Preview;
        Ok(())
    }

    /// Publishes what is on screen, or shows it again if it is not what
    /// would go out now.
    fn send(&mut self) -> Result<()> {
        let (draft, account) = (read(&self.dir)?, Some(self.programs.account()));
        if draft != self.draft || account != self.account {
            (self.draft, self.account, self.scroll) = (draft, account, 0);
            self.status = "it changed since it was shown: read it again; nothing was sent".into();
            return Ok(());
        }
        let Some(draft) = &self.draft else {
            bail!("there is no draft")
        };
        let path = self.dir.join(DRAFT);
        match &self.account {
            Some(Account::Gh(_)) => {
                let url = self
                    .programs
                    .create(draft)
                    .context("look at the repository before you send it again")?;
                self.page = Page::Done(format!("Sent: {url}"));
                let _ = fs::remove_file(path);
            }
            Some(Account::Browser) => {
                self.programs.browse(draft)?;
                self.page = Page::Done("The page is open in your browser: it is sent when you submit it there.".into());
                let _ = fs::rename(path, self.dir.join(OLD));
            }
            Some(Account::Unknown(e)) => bail!("{e}"),
            None => {}
        }
        (self.status, self.scroll) = (String::new(), 0);
        Ok(())
    }

    /// All there is to read, in lines of at most `width` columns.
    fn lines(&self, width: usize) -> Vec<Line<'static>> {
        let text = |t: &str| whole(t, width).into_iter().map(Line::from).collect::<Vec<_>>();
        match &self.page {
            Page::Done(how) => text(how),
            Page::Notice => text(&self.notice()),
            Page::Preview => {
                let account = match &self.account {
                    None => "asking gh…".to_string(),
                    Some(Account::Gh(login)) => format!("{login}, with gh"),
                    Some(Account::Browser) => {
                        "the one logged in in your browser, where you submit it (gh has no login)".into()
                    }
                    Some(Account::Unknown(e)) => format!("unknown: {e}"),
                };
                let mut out = text(&format!("A public issue on {HOST}/{REPO}\nAccount: {account}"));
                out.push(Line::from("─".repeat(width)).dark_gray());
                match &self.draft {
                    Some(d) => {
                        out.extend(whole(&d.title, width).into_iter().map(|l| Line::from(l).bold()));
                        out.push(Line::default());
                        out.extend(text(&d.body));
                    }
                    None => out.extend(text("There is no draft: write /feedback <text>.")),
                }
                out
            }
        }
    }

    fn notice(&self) -> String {
        let path = self
            .config
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        format!(
            "Feedback about n8s is off. Before you turn it on:\n\n\
             - It is sent as an issue on {HOST}/{REPO}. Issues are public, under your GitHub account; others may keep a copy even if it is deleted later.\n\
             - You see the exact text, the repository and the account first. Nothing is sent without your yes, each time.\n\
             - An issue holds your suggestion, the n8s version, the OS and the harness. Check that the text names nothing private.\n\
             - Chats are told that they may offer to write such a draft, once, when you complain about n8s or suggest something for it. They never send it.\n\n\
             This applies to all your projects. To turn it off: `{KEY} = false` in {path}."
        )
    }

    fn draw(&mut self, f: &mut Frame) {
        let keys = match self.page {
            Page::Notice => "alt+o turn it on · esc cancel, the draft is kept",
            Page::Preview if self.account == Some(Account::Browser) => {
                "alt+y open it in the browser · alt+e edit · esc cancel, the draft is kept"
            }
            Page::Preview => "alt+y send · alt+e edit · esc cancel, the draft is kept",
            Page::Done(_) => "enter close",
        };
        let block = Block::bordered().title(" feedback about n8s ");
        let inner = block.inner(f.area());
        f.render_widget(block, f.area());
        let width = usize::from(inner.width);
        let status = if self.status.is_empty() {
            Vec::new()
        } else {
            whole(&self.status, width)
        };
        // The end of an error says least: the preview keeps its place.
        let rows = u16::try_from(status.len()).unwrap_or(u16::MAX).min(inner.height / 3);
        let [text, at, told, last] = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(rows),
            Constraint::Length(1),
        ])
        .areas(inner);
        let lines = self.lines(width);
        self.size = (lines.len(), usize::from(text.height));
        self.scroll = self.scroll.min(self.size.0.saturating_sub(self.size.1));
        let end = (self.scroll + self.size.1).min(lines.len());
        if lines.len() > self.size.1 {
            let more = format!(
                "lines {} to {end} of {} · ↑ ↓ to read it all",
                self.scroll + 1,
                lines.len()
            );
            f.render_widget(Line::from(more).yellow(), at);
        }
        f.render_widget(Paragraph::new(lines[self.scroll..end].to_vec()), text);
        f.render_widget(
            Paragraph::new(status.into_iter().map(Line::from).collect::<Vec<_>>()).yellow(),
            told,
        );
        f.render_widget(Line::from(keys).cyan(), last);
    }
}

/// The draft in the user's editor. Its command is split at spaces; no shell.
fn edit(path: &Path) -> Result<()> {
    let set = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    let editor = set("VISUAL").or_else(|| set("EDITOR")).unwrap_or_else(|| "vi".into());
    let mut words = editor.split_whitespace();
    let program = words.next().context("no editor")?;
    let status = Command::new(program)
        .args(words)
        .arg(path)
        .status()
        .with_context(|| format!("running {program}"))?;
    ensure!(status.success(), "{program} failed: {status}");
    Ok(())
}

/// What the popup runs, for the draft of a chat or of a new prompt.
pub fn run(ctx: &Ctx, id: Option<u32>) -> Result<()> {
    let Some(_held) = lock(&ctx.store)? else { return Ok(()) };
    let mut p = Popup::new(
        folder(ctx, id)?,
        ctx.global_path.clone(),
        footer(ctx, id)?,
        enabled(ctx),
        Programs::default(),
    );
    let mut terminal = ratatui::init();
    let done = event_loop(&mut p, &mut terminal);
    ratatui::restore();
    // Its own edits, so that the draft does not come up again by itself.
    seen(&p.dir)?;
    done
}

fn event_loop(p: &mut Popup, terminal: &mut DefaultTerminal) -> Result<()> {
    loop {
        if p.page == Page::Preview && p.account.is_none() {
            // `gh` may take a moment.
            terminal.draw(|f| p.draw(f))?;
            if let Err(e) = p.load() {
                p.status = format!("{e:#}");
                p.account
                    .get_or_insert(Account::Unknown("the draft could not be read".into()));
            }
            fresh(p)?;
        }
        terminal.draw(|f| p.draw(f))?;
        if !event::poll(Duration::from_millis(500))? {
            continue;
        }
        let Event::Key(k) = event::read()? else { continue };
        let done = match p.key(k, Instant::now()) {
            Act::None => continue,
            Act::Leave => return Ok(()),
            Act::Enable => p.enable(),
            Act::Send => {
                p.status = "sending…".into();
                terminal.draw(|f| p.draw(f))?;
                p.status.clear();
                p.send()
            }
            Act::Edit => {
                p.status.clear();
                ratatui::restore();
                let done = edit(&p.dir.join(DRAFT));
                *terminal = ratatui::init();
                // Loaded and shown anew.
                p.account = None;
                done
            }
        };
        if let Err(e) = done {
            p.status = format!("{e:#}");
        }
        fresh(p)?;
    }
}

/// Something new is on screen: keys pressed before it do not count for it.
fn fresh(p: &mut Popup) -> Result<()> {
    while event::poll(Duration::ZERO)? {
        event::read()?;
    }
    p.last = Instant::now();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use std::os::unix::fs::PermissionsExt;
    use tempfile::TempDir;

    const FOOT: &str = "Written in n8s 0, linux x, pi";

    /// A `gh` and a browser that note what they were given, each argument
    /// ended by a zero. `gh.no`: no login; `gh.fail`: this command fails;
    /// `gh.slow`: it never answers.
    fn popup(on: bool, text: &str) -> (TempDir, Popup) {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().display();
        let script = |name: &str, body: String| {
            let path = dir.path().join(name);
            fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            path.display().to_string()
        };
        let gh = script(
            "gh",
            format!(
                "[ -e {d}/gh.slow ] && exec sleep 20\n[ -e {d}/gh.no ] && exit 1\n\
                 [ \"$(cat {d}/gh.fail 2>/dev/null)\" = \"$1\" ] && {{ echo 'HTTP 502' >&2; exit 1; }}\n\
                 case \"$1\" in auth) echo secret-token ;; api) cat {d}/login ;;\n\
                 issue) printf '%s\\0' \"$@\" >> {d}/sent; echo https://github.com/i/1 ;; esac\n"
            ),
        );
        let browser = script(
            "browser",
            format!("[ -e {d}/browser.fail ] && exit 3\nprintf '%s' \"$1\" >> {d}/opened\n"),
        );
        fs::write(dir.path().join("login"), "ada\n").unwrap();
        let programs = Programs {
            gh,
            browser,
            limit: Duration::from_secs(10),
            watch: Duration::from_secs(10),
        };
        write(dir.path(), text, FOOT).unwrap();
        let mut p = Popup::new(
            dir.path().to_path_buf(),
            Some(dir.path().join("conf/config.toml")),
            FOOT.into(),
            on,
            programs,
        );
        p.load().unwrap();
        (dir, p)
    }

    fn has(dir: &TempDir, name: &str) -> Option<String> {
        fs::read_to_string(dir.path().join(name)).ok()
    }

    fn text_of(p: &Popup, width: usize) -> Vec<String> {
        p.lines(width).iter().map(ToString::to_string).collect()
    }

    fn press(p: &mut Popup, code: KeyCode, alt: bool) -> Act {
        let at = p.last + QUIET;
        p.key(
            KeyEvent::new(code, if alt { KeyModifiers::ALT } else { KeyModifiers::NONE }),
            at,
        )
    }

    #[test]
    fn only_the_command_is_taken() {
        assert_eq!(command("/feedback"), Some(""));
        assert_eq!(command(" /feedback  a b\nc "), Some("a b\nc"));
        assert_eq!(
            [command("/feedbacks a"), command("see /feedback"), command("feedback")],
            [None; 3]
        );
    }

    #[test]
    fn what_is_sent_is_what_was_shown() {
        let (dir, mut p) = popup(true, "Add a --dark flag\n\nWith $(id) and `x` \"y\"");
        let shown = text_of(&p, 200);
        assert_eq!(
            shown[..2],
            [
                "A public issue on github.com/nanonities/nanonities",
                "Account: ada, with gh"
            ]
        );
        assert!(!shown.concat().contains("secret-token"));
        p.send().unwrap();
        let (title, body) = (shown[3].clone(), shown[5..].join("\n"));
        assert_eq!(title, "Add a --dark flag");
        assert!(
            body.contains("With $(id) and `x` \"y\"") && body.ends_with(FOOT),
            "{body}"
        );
        let want = [
            "issue",
            "create",
            "--repo",
            "github.com/nanonities/nanonities",
            "--title",
            &title,
            "--body",
            &body,
            "",
        ]
        .join("\0");
        assert_eq!(has(&dir, "sent").unwrap(), want);
        assert_eq!(p.page, Page::Done("Sent: https://github.com/i/1".into()));
        assert!(has(&dir, DRAFT).is_none() && has(&dir, "opened").is_none());
        // A second yes has nothing to say yes to.
        assert_eq!(press(&mut p, KeyCode::Char('y'), true), Act::None);
    }

    #[test]
    fn what_changed_is_shown_again_before_it_is_sent() {
        let (dir, mut p) = popup(true, "One");
        fs::write(dir.path().join(DRAFT), "# Two\n\nother").unwrap();
        p.send().unwrap();
        assert!(has(&dir, "sent").is_none() && p.status.contains("changed"));
        assert_eq!(text_of(&p, 80)[3], "Two");
        // Another account too.
        fs::write(dir.path().join("login"), "bob").unwrap();
        p.send().unwrap();
        assert!(has(&dir, "sent").is_none());
        assert!(text_of(&p, 80)[1].contains("bob"));
        p.send().unwrap();
        assert!(has(&dir, "sent").unwrap().contains("--title\0Two\0--body\0other\0"));
    }

    #[test]
    fn nothing_hidden_goes_out_unseen() {
        let (_dir, mut p) = popup(true, "a\u{200b}b \u{e0041}\u{1b}[8mc <!-- d -->");
        let shown = text_of(&p, 200).join("\n");
        assert!(shown.contains("a�b �␛[8mc <!-- d -->"), "{shown}");
        // What does not fit on screen is told.
        p.draft.as_mut().unwrap().body = "line\n".repeat(50);
        let mut term = Terminal::new(TestBackend::new(60, 20)).unwrap();
        term.draw(|f| p.draw(f)).unwrap();
        assert!(term.backend().to_string().contains(" · ↑ ↓ to read it all"));
        press(&mut p, KeyCode::End, false);
        assert_eq!(p.scroll, p.size.0 - p.size.1);
    }

    #[test]
    fn without_a_login_the_browser_gets_the_same_text() {
        let (dir, mut p) = popup(true, "Größe & more?\n#2");
        fs::write(dir.path().join("gh.no"), "").unwrap();
        p.load().unwrap();
        assert_eq!(p.account, Some(Account::Browser));
        // It fails: the draft stays.
        fs::write(dir.path().join("browser.fail"), "").unwrap();
        assert!(p.send().unwrap_err().to_string().contains("could not open a browser"));
        assert!(has(&dir, DRAFT).is_some() && p.page == Page::Preview);
        fs::remove_file(dir.path().join("browser.fail")).unwrap();
        p.send().unwrap();
        let url = has(&dir, "opened").unwrap();
        let d = p.draft.clone().unwrap();
        assert_eq!(
            url,
            format!(
                "https://github.com/nanonities/nanonities/issues/new?title={}&body={}",
                encode(&d.title),
                encode(&d.body)
            )
        );
        assert!(url.contains("title=Gr%C3%B6%C3%9Fe%20%26%20more%3F&body=Gr"));
        assert!(has(&dir, "sent").is_none() && has(&dir, DRAFT).is_none() && has(&dir, OLD).is_some());
        // Without any `gh`, and too long for an address.
        let (dir, mut p) = popup(true, &"ä".repeat(2000));
        p.programs.gh = dir.path().join("none").display().to_string();
        p.load().unwrap();
        assert!(p.send().unwrap_err().to_string().contains("too long"));
        assert!(has(&dir, "opened").is_none());
    }

    #[test]
    fn a_failing_gh_keeps_the_draft() {
        let (dir, mut p) = popup(true, "One");
        fs::write(dir.path().join("gh.fail"), "issue").unwrap();
        let e = format!("{:#}", p.send().unwrap_err());
        assert!(e.contains("HTTP 502"), "{e}");
        assert!(has(&dir, DRAFT).is_some() && p.page == Page::Preview);
        // A login, but no name for it: neither `gh` nor the browser sends.
        fs::write(dir.path().join("gh.fail"), "api").unwrap();
        p.load().unwrap();
        assert!(p.send().is_err());
        fs::write(dir.path().join("gh.slow"), "").unwrap();
        p.programs.limit = Duration::from_millis(100);
        assert!(
            p.programs
                .create(p.draft.as_ref().unwrap())
                .unwrap_err()
                .to_string()
                .contains("no answer")
        );
        assert!(has(&dir, "sent").is_none() && has(&dir, "opened").is_none() && has(&dir, DRAFT).is_some());
    }

    #[test]
    fn the_notice_comes_first_and_enabling_does_not_send() {
        let (dir, mut p) = popup(false, "One");
        assert!(text_of(&p, 200).concat().contains("Issues are public"));
        assert_eq!(press(&mut p, KeyCode::Char('y'), true), Act::None);
        assert_eq!(press(&mut p, KeyCode::Char('o'), true), Act::Enable);
        p.enable().unwrap();
        assert_eq!(has(&dir, "conf/config.toml").unwrap(), "contributions = true\n");
        assert_eq!(p.page, Page::Preview);
        // Pressed again, it does nothing.
        assert_eq!(press(&mut p, KeyCode::Char('o'), true), Act::None);
        let path = dir.path().join("conf/config.toml");
        let text = "# Mine.\ncontributions = false # no\nheadless = true\n[commands]\npi = \"x\"\n";
        fs::write(&path, text).unwrap();
        enable(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), text.replace("false", "true"));
        assert!(has(&dir, "sent").is_none());
    }

    #[test]
    fn keys_typed_as_it_opens_and_plain_ones_do_nothing() {
        let (_dir, mut p) = popup(true, "One");
        let alt_y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::ALT);
        // A key held down: each one starts the wait again.
        let start = p.last;
        for i in 1..20 {
            assert_eq!(p.key(alt_y, start + Duration::from_millis(500) * i), Act::None);
        }
        assert_eq!(press(&mut p, KeyCode::Char('y'), false), Act::None);
        assert_eq!(press(&mut p, KeyCode::Enter, false), Act::None);
        assert_eq!(press(&mut p, KeyCode::Char('e'), true), Act::Edit);
        assert_eq!(press(&mut p, KeyCode::Char('n'), true), Act::Leave);
        assert_eq!(press(&mut p, KeyCode::Esc, false), Act::Leave);
        assert_eq!(press(&mut p, KeyCode::Char('y'), true), Act::Send);
    }

    #[test]
    fn an_older_draft_is_kept_aside_and_the_last_line_comes_once() {
        let (dir, mut p) = popup(true, "One");
        write(dir.path(), "Two", FOOT).unwrap();
        assert!(has(&dir, OLD).unwrap().starts_with("# One"));
        p.load().unwrap();
        assert_eq!(has(&dir, DRAFT).unwrap().matches(FOOTER).count(), 1);
        fs::write(dir.path().join(DRAFT), "# By an agent\n\nx\n").unwrap();
        p.load().unwrap();
        assert_eq!(p.draft.unwrap().body, format!("x\n\n{FOOT}"));
    }
}
