//! The switch to the other harness when one is at its usage limit.
//!
//! A chat whose turn failed on a usage limit makes n8s ask once, for all
//! chats. A session stays with its harness, so on a yes every chat the limit
//! stopped goes on in a child on the other harness, in the same conversation
//! and the same worktree; the stopped one cannot write a handoff any more, so
//! the child's seed is made here. `[fallback]` only names the model.
//!
//! claude says when its limit resets: until then a yes also makes new chats
//! start on the other harness, and a no holds. pi often does not say it, so an
//! answer about pi is for the chats that were stopped then, and no others. A
//! harness that is at a limit itself is never switched to.
//!
//! Only headless chats are covered: their driver tells which limit it was.

use crate::app::create;
use crate::app::ctx::Ctx;
use crate::app::login::{self, Login};
use crate::app::run;
use crate::domain::clock::{Timestamp, seconds};
use crate::domain::config::{self, FallbackCfg, Layer};
use crate::domain::harness::Harness;
use crate::domain::limit::{Hit, UsageLimit};
use crate::domain::nitty::{Nitty, NittyId, State};
use crate::domain::prompt::{STOPPED, prompt_of};
use crate::harness::codex;
use crate::harness::drive::Live;
use crate::harness::thread;
use crate::store::flow::from;
use crate::store::{Store, config_file, held, replace};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// What the user answered, under `.nanonities/`.
const ANSWERS: &str = "fallback.json";
/// The most lines of `git status`, and of edited files, in a seed.
const STATUS: usize = 40;
const EDITED: usize = 10;

/// The key of the user's configuration that "never ask" turns off.
const KEY: &str = "switch_at_limit";

/// What the user chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Yes,
    No,
    /// No, and it is not asked again, in any project.
    Never,
}

/// A turn that a limit stopped: the chat, and when its line was sent.
type Turn = (NittyId, Timestamp);

/// An answer of the user; it holds until its limit resets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Given {
    limit: UsageLimit,
    yes: bool,
    /// The only turn it is about; none for claude's limits, which stop all
    /// chats until they reset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    of: Option<Turn>,
    /// A yes that waits for the login in the popup: no answer until then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    waits: bool,
}

impl Given {
    fn holds(&self, now: u64) -> bool {
        match self.of {
            Some((_, at)) => Hit { limit: self.limit, at }.holds(now),
            None => self.limit.resets.is_some_and(|t| t > now),
        }
    }
}

/// What is asked: whether to switch, for the limit that lasts longest.
#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub limit: UsageLimit,
    /// The harness at its limit.
    pub from: Harness,
    /// The one that would take over.
    pub target: Harness,
    /// The same with its model: `pi (xai/grok-4.7)`.
    pub to: String,
    /// Whether it is there to switch to; if not, it is only named.
    pub installed: bool,
    /// Every limit this answers.
    all: Vec<(UsageLimit, Option<Turn>)>,
}

impl Offer {
    /// Whether both are the same question to the user: another chat may have
    /// stopped meanwhile.
    pub fn reads_as(&self, other: &Offer) -> bool {
        let read = |o: &Offer| (o.limit, o.from, o.target, o.to.clone(), o.installed);
        read(self) == read(other)
    }
}

/// All that is kept and still holds, also what waits for a login.
fn kept(store: &Store, now: u64) -> Vec<Given> {
    let all: Vec<Given> = fs::read_to_string(store.dir().join(ANSWERS))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    all.into_iter().filter(|g| g.holds(now)).collect()
}

/// The answers that hold.
fn given(store: &Store, now: u64) -> Vec<Given> {
    kept(store, now).into_iter().filter(|g| !g.waits).collect()
}

fn save(store: &Store, all: &[Given]) -> Result<()> {
    Ok(replace(&store.dir().join(ANSWERS), &serde_json::to_string(all)?)?)
}

/// The turn an answer about `hit` is for: none when it is for all chats.
fn turn_of(n: &Nitty, hit: &Hit) -> Option<Turn> {
    (n.harness() != Some(Harness::Claude)).then_some((n.id, hit.at))
}

/// Whether to switch for a limit; none when the user was not asked yet. A yes
/// to a limit of claude that lasts longer covers it too.
fn answer_to(given: &[Given], limit: &UsageLimit, turn: Option<Turn>) -> Option<bool> {
    let covers = |g: &&Given| {
        g.of == turn && (turn.is_some() || g.limit.kind == limit.kind || (g.yes && g.limit.resets >= limit.resets))
    };
    let of: Vec<_> = given.iter().filter(covers).collect();
    (!of.is_empty()).then(|| of.iter().any(|g| g.yes))
}

/// What new chats start on in place of claude, and until when, while the user
/// chose so. A wrong `[fallback]` counts as none: `n8s` refuses to start with
/// it, and nothing else stops for it.
pub fn in_force(store: &Store, cfg: &FallbackCfg) -> Option<(Layer, u64)> {
    let layer = cfg.after(Harness::Claude).ok()?;
    let yes = given(store, seconds()).into_iter().filter(|g| g.yes && g.of.is_none());
    Some((layer, yes.filter_map(|g| g.limit.resets).max()?))
}

/// A chat at a limit still in force, and whether it works.
type AtLimit<'a> = (&'a Nitty, Harness, Hit, bool);

fn at_limit(all: &[Nitty], now: u64) -> Vec<AtLimit<'_>> {
    all.iter()
        .filter_map(|n| {
            let (harness, live) = (n.harness()?, Live::load(n));
            let hit = live.limit.filter(|h| h.holds(now))?;
            Some((n, harness, hit, live.busy))
        })
        .collect()
}

/// Those of `hits` that the limit stopped, that nothing goes on from yet, and
/// whose other harness is not at a limit too.
fn stopped<'a>(all: &[Nitty], hits: Vec<AtLimit<'a>>, cfg: &FallbackCfg) -> Vec<(&'a Nitty, Harness, Hit)> {
    let went_on = |n: &Nitty, hit: &Hit| {
        let start = format!("Continues nitty {} ", n.id);
        all.iter()
            .any(|c| from(c) == Some(n.id) && c.seed.starts_with(&start) && c.created >= hit.at.whole_second())
    };
    let limited: Vec<Harness> = hits.iter().map(|h| h.1).collect();
    hits.into_iter()
        .filter(|(n, harness, _, busy)| n.state() == State::Open && !busy && !limited.contains(&cfg.target(*harness)))
        // A held line opens its own chat, on the other harness too.
        .filter(|(n, _, hit, _)| !held::holds_line(n) && !went_on(n, hit))
        .map(|(n, harness, hit, _)| (n, harness, hit))
        .collect()
}

/// What is to be asked now, if anything.
pub fn offer(ctx: &Ctx, all: &[Nitty]) -> Result<Option<Offer>> {
    let now = seconds();
    let hits = at_limit(all, now);
    if hits.is_empty() {
        return Ok(None);
    }
    let layer = ctx.configured()?;
    let stopped = stopped(all, hits, &layer.fallback);
    if stopped.is_empty() {
        return Ok(None);
    }
    if layer.switch_at_limit == Some(false) {
        return Ok(None);
    }
    let given = given(&ctx.store, now);
    let mut open: Vec<_> = stopped
        .into_iter()
        .map(|(n, harness, hit)| (harness, hit.limit, turn_of(n, &hit)))
        .filter(|(_, l, turn)| answer_to(&given, l, *turn).is_none())
        .collect();
    open.sort_by_key(|o| o.1.resets);
    open.dedup();
    let Some(&(from, limit, _)) = open.last() else {
        return Ok(None);
    };
    // The question names one harness; another at its limit is asked for next.
    open.retain(|o| o.0 == from);
    let to = layer.fallback.after(from)?;
    let to = config::resolve_new([layer], to);
    let login = Login::of(&to);
    Ok(Some(Offer {
        limit,
        from,
        target: to.harness,
        installed: login.installed(),
        to: to
            .llm
            .map_or(to.harness.to_string(), |l| format!("{} ({l})", to.harness)),
        all: open.into_iter().map(|(_, l, turn)| (l, turn)).collect(),
    }))
}

/// Keeps the user's answer; [`due`] then names the chats to move.
fn answer(store: &Store, offer: &Offer, yes: bool, waits: bool) -> Result<()> {
    let mut all = kept(store, seconds());
    // What waited before was given up.
    all.retain(|g| !g.waits && !offer.all.contains(&(g.limit, g.of)));
    all.extend(offer.all.iter().map(|&(limit, of)| Given { limit, yes, of, waits }));
    save(store, &all)
}

/// Does what the user chose, and what to tell of it. A yes asks the other
/// harness whether it has a login, which takes a moment; without one its login
/// opens in a popup, and the answer counts once that is done.
pub fn choose(ctx: &Ctx, offer: &Offer, choice: Choice) -> Result<String> {
    match choice {
        Choice::No => answer(&ctx.store, offer, false, false)?,
        Choice::Never => return never(ctx),
        Choice::Yes => {
            let layer = ctx.configured()?;
            let to = layer.fallback.after(offer.from)?;
            let login = Login::of(&config::resolve_new([layer], to));
            let ready = login.ready(&ctx.store.root)?;
            answer(&ctx.store, offer, true, !ready)?;
            if !ready {
                login::open(ctx, login.harness, login.provider.as_deref(), true)?;
                return Ok(format!("{} has no login: the switch waits for it", login.harness));
            }
        }
    }
    Ok(String::new())
}

/// The login is there, or was given up: the answer that waited for it counts,
/// or is gone and the question stays.
pub fn logged_in(store: &Store, done: bool) -> Result<()> {
    let mut all = kept(store, seconds());
    all.retain(|g| done || !g.waits);
    all.iter_mut().for_each(|g| g.waits = false);
    save(store, &all)
}

/// Turns the question off, in the user's own configuration.
fn never(ctx: &Ctx) -> Result<String> {
    let path = ctx.global_path.as_ref().context("there is no configuration file")?;
    let text = if path.exists() {
        fs::read_to_string(path)?
    } else {
        String::new()
    };
    let new = config_file::set_key(&text, KEY, "false", |l| l.switch_at_limit = Some(false))
        .with_context(|| format!("in {}", path.display()))?;
    config_file::write_config(path, &new)?;
    Ok(format!(
        "never asked again; to undo it, set {KEY} = true in {}",
        path.display()
    ))
}

/// The chats to move to the other harness now.
pub fn due(ctx: &Ctx) -> Result<Vec<NittyId>> {
    let now = seconds();
    let given = given(&ctx.store, now);
    if !given.iter().any(|g| g.yes) || ctx.fallback()?.check().is_err() {
        return Ok(Vec::new());
    }
    let all = ctx.store.all()?;
    Ok(stopped(&all, at_limit(&all, now), &ctx.fallback()?)
        .into_iter()
        .filter(|(n, _, h)| answer_to(&given, &h.limit, turn_of(n, h)) == Some(true))
        .map(|(n, ..)| n.id)
        .collect())
}

/// The last files the session edited, the latest first; pi may name them from
/// `root`, where it works.
fn edited(transcript: &str, root: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for line in transcript.lines().rev() {
        if !["\"tool_use\"", "\"toolCall\"", "\"FileChange\""]
            .iter()
            .any(|k| line.contains(k))
        {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let item = &v["payload"]["item"];
        if item["type"] == "FileChange" {
            for p in codex::changed(item).into_iter().map(|p| root.join(p)) {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
            continue;
        }
        for b in v["message"]["content"].as_array().into_iter().flatten().rev() {
            let path = match (b["type"].as_str(), b["name"].as_str()) {
                (Some("tool_use"), Some("Edit" | "MultiEdit" | "Write")) => b["input"]["file_path"].as_str(),
                (Some("tool_use"), Some("NotebookEdit")) => b["input"]["notebook_path"].as_str(),
                (Some("toolCall"), Some("edit" | "write")) => b["arguments"]["path"].as_str(),
                _ => None,
            };
            if let Some(p) = path.map(|p| root.join(p))
                && !out.contains(&p)
            {
                out.push(p);
            }
        }
        if out.len() >= EDITED {
            break;
        }
    }
    out.truncate(EDITED);
    out
}

/// Where the session worked: the worktree with its id, the one of the last
/// file it edited, the one its seed names, or else the project itself.
fn worktree(store: &Store, n: &Nitty, edited: &[PathBuf]) -> PathBuf {
    let trees = store.dir().join("worktrees");
    let of = |p: &PathBuf| Some(trees.join(p.strip_prefix(&trees).ok()?.components().next()?));
    let named = || {
        let (_, rest) = n.seed.rsplit_once("Its worktree is ")?;
        Some(PathBuf::from(rest.split_once(": go on there")?.0))
    };
    [Some(trees.join(n.id.to_string())), edited.iter().find_map(of), named()]
        .into_iter()
        .flatten()
        .find(|p| p.is_absolute() && p.is_dir())
        .unwrap_or_else(|| store.root.clone())
}

/// `git status` there, cut; none without a repository.
fn status(dir: &Path) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["status", "--short", "--branch"])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines: Vec<&str> = text.lines().take(STATUS).collect();
    let more = text.lines().count().saturating_sub(STATUS);
    let rest = format!("… {more} more");
    if more > 0 {
        lines.push(&rest);
    }
    Some(lines.join("\n"))
}

/// The first text of the child. No model writes it: the one
/// at its limit cannot answer.
fn seed(store: &Store, n: &Nitty, harness: Harness, limit: &UsageLimit) -> String {
    let transcript = thread::path_of(&store.root, n)
        .and_then(|p| fs::read_to_string(p).ok())
        .unwrap_or_default();
    let line = crate::app::conversation::turns_of(store, n)
        .pop()
        .map(|t| t.prompt.trim().to_string())
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| prompt_of(n).trim().to_string());
    let edited = edited(&transcript, &store.root);
    let tree = worktree(store, n, &edited);
    let mut out = format!(
        "Continues nitty {} \"{}\", whose session stopped mid-turn at {harness}'s {}.",
        n.id,
        n.title,
        limit.name()
    );
    if n.seed.trim() != line {
        out.push_str(&format!(" What it was asked at its start:\n\n{}", n.seed.trim()));
    }
    out.push_str(&format!(
        "\n\nIts whole conversation: {}\n\n",
        n.file(crate::app::conversation::CONVERSATION).display()
    ));
    out.push_str(&if tree == store.root {
        format!("It worked in {}, without a worktree that n8s knows of.", tree.display())
    } else {
        format!(
            "Its worktree is {}: go on there, on the same branch, without creating another one.",
            tree.display()
        )
    });
    if let Some(s) = status(&tree) {
        out.push_str(&format!(" `git status` there:\n\n```\n{s}\n```"));
    }
    if !edited.is_empty() {
        out.push_str("\n\nThe last files it edited, the latest first:\n");
        for p in &edited {
            out.push_str(&format!("- {}\n", p.display()));
        }
    }
    format!("{}\n\n{STOPPED}\n\n{line}", out.trim_end())
}

/// Opens the child that goes on on the other harness. The stopped chat stays open
/// and as it is, as after a relay.
pub fn start(ctx: &Ctx, id: NittyId) -> Result<NittyId> {
    let n = ctx.store.get(id)?;
    let harness = n.harness().with_context(|| format!("nitty {id} never started"))?;
    let layer = ctx.fallback()?.after(harness)?;
    let hit = Live::load(&n)
        .limit
        .with_context(|| format!("nitty {id} is not at a limit"))?;
    let seed = seed(&ctx.store, &n, harness, &hit.limit);
    let child = create::create_kind(&ctx.store, Some(id), &n.title, &seed, Some(id), n.kind.clone())?;
    run::open(ctx, child.id, layer)?;
    // Only now: the user may have gone elsewhere while it started.
    if run::is_shown(ctx, id)? {
        run::show(ctx, child.id, true)?;
    }
    Ok(child.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tmux::Tmux;
    use crate::domain::limit::LimitKind;
    use crate::domain::nitty::Session;

    /// `true` stands for an installed harness.
    const CONFIG: &str = "harness = \"claude\"\n[commands]\npi = \"true\"\nclaude = \"true\"\n";
    const FALLBACK: &str = "[fallback]\nharness = \"pi\"\nllm = \"xai/grok-4.7\"\n";

    fn ctx(config: &str) -> (tempfile::TempDir, Ctx) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, config).unwrap();
        let store = Store::init(dir.path()).unwrap();
        let tmux = Tmux::for_project(dir.path());
        let ctx = Ctx::with(store, tmux, Some(path), "n8s".into()).unwrap();
        (dir, ctx)
    }

    fn limit(kind: LimitKind, from_now: u64) -> UsageLimit {
        UsageLimit {
            kind,
            resets: Some(seconds() + from_now),
        }
    }

    const PIS: UsageLimit = UsageLimit {
        kind: LimitKind::Usage,
        resets: None,
    };

    /// A chat on `harness` whose last turn failed on `limit`.
    fn stopped_on(ctx: &Ctx, harness: Harness, limit: UsageLimit) -> Nitty {
        let n = ctx.store.create(None, "Parsers", "about parsers").unwrap();
        let n = ctx
            .store
            .start(n.id, Session::on(harness, "S".parse().unwrap()))
            .unwrap();
        hit(&n, limit, Timestamp::now());
        n
    }

    fn hit(n: &Nitty, limit: UsageLimit, at: Timestamp) {
        let live = Live {
            limit: Some(Hit { limit, at }),
            ..Live::default()
        };
        live.save(&n.dir).unwrap();
    }

    fn asked(ctx: &Ctx) -> Option<Offer> {
        offer(ctx, &ctx.store.all().unwrap()).unwrap()
    }

    fn says(ctx: &Ctx, yes: bool) {
        answer(&ctx.store, &asked(ctx).unwrap(), yes, false).unwrap();
    }

    #[test]
    fn it_asks_in_both_directions_and_needs_no_config() {
        let five = limit(LimitKind::FiveHour, 3600);
        let of = |config: &str, harness, limit| {
            let (_d, c) = ctx(config);
            stopped_on(&c, harness, limit);
            asked(&c).map(|o| (o.from, o.to))
        };
        let (pi, claude) = (Harness::Pi, Harness::Claude);
        assert_eq!(of(CONFIG, claude, five), Some((claude, "pi".into())));
        assert_eq!(of(CONFIG, pi, PIS), Some((pi, "claude".into())));
        let named = format!("{CONFIG}{FALLBACK}");
        assert_eq!(of(&named, claude, five), Some((claude, "pi (xai/grok-4.7)".into())));
        assert_eq!(of(&named, pi, PIS), Some((pi, "claude".into())));
        let over = UsageLimit {
            resets: Some(5),
            ..five
        };
        assert_eq!(of(CONFIG, claude, over), None, "it has reset");
        let codex = format!("{CONFIG}codex = \"/bin/true\"\n[fallback]\nharness = 'codex'\n");
        assert_eq!(of(&codex, claude, five), Some((claude, "codex".into())));
        assert_eq!(of(&codex, pi, PIS), Some((pi, "codex".into())));
        assert_eq!(of(&codex, Harness::Codex, PIS), Some((Harness::Codex, "claude".into())));
        let off = format!("switch_at_limit = false\n{CONFIG}");
        assert_eq!(of(&off, claude, five), None);
    }

    #[test]
    fn a_harness_that_is_missing_or_at_its_limit_is_not_switched_to() {
        let (_d, c) = ctx("[commands]\npi = \"/nowhere/pi\"\n");
        stopped_on(&c, Harness::Claude, limit(LimitKind::FiveHour, 3600));
        assert!(!asked(&c).unwrap().installed);

        let (_d, c) = ctx(CONFIG);
        let a = stopped_on(&c, Harness::Claude, limit(LimitKind::FiveHour, 3600));
        assert!(asked(&c).unwrap().installed);
        says(&c, true);
        let b = stopped_on(&c, Harness::Pi, PIS);
        assert_eq!(asked(&c), None, "both are at a limit");
        assert!(due(&c).unwrap().is_empty());
        // As long as pi's counts, without a time of its own.
        hit(&b, PIS, Timestamp::from_millis(0));
        assert_eq!(due(&c).unwrap(), [a.id]);
    }

    #[test]
    fn a_yes_moves_every_stopped_chat_once() {
        let (_d, c) = ctx(CONFIG);
        let a = stopped_on(&c, Harness::Claude, limit(LimitKind::FiveHour, 3600));
        let b = stopped_on(&c, Harness::Claude, limit(LimitKind::Weekly, 90_000));
        assert!(due(&c).unwrap().is_empty(), "not before the answer");
        let o = asked(&c).unwrap();
        assert_eq!(o.limit.kind, LimitKind::Weekly, "one question, for the longest");
        says(&c, true);
        assert_eq!(asked(&c), None);
        assert_eq!(due(&c).unwrap(), [a.id, b.id]);

        let text = seed(&c.store, &a, Harness::Claude, &limit(LimitKind::FiveHour, 3600));
        c.store.create(Some(a.id), "Parsers", &text).unwrap();
        assert_eq!(due(&c).unwrap(), [b.id], "a child goes on already");
    }

    #[test]
    fn an_answer_about_pi_is_for_the_stopped_turns_only() {
        let (_d, c) = ctx(CONFIG);
        let a = stopped_on(&c, Harness::Pi, PIS);
        says(&c, true);
        assert_eq!(due(&c).unwrap(), [a.id]);
        assert_eq!(c.launch_settings().unwrap().harness, Harness::Claude);
        assert_eq!(c.switched().unwrap(), None);
        let b = stopped_on(&c, Harness::Pi, PIS);
        assert_eq!(due(&c).unwrap(), [a.id], "the next chat is asked for");
        says(&c, false);
        assert_eq!((asked(&c), due(&c).unwrap()), (None, vec![a.id]));
        let later = Timestamp::now().seconds() + 60;
        hit(&b, PIS, Timestamp::from_millis(later * 1000));
        assert!(asked(&c).is_some(), "its next turn");
    }

    #[test]
    fn a_no_holds_for_its_limit_and_not_for_another() {
        let (_d, c) = ctx(CONFIG);
        let n = stopped_on(&c, Harness::Claude, limit(LimitKind::FiveHour, 3600));
        says(&c, false);
        assert_eq!(asked(&c), None);
        assert!(due(&c).unwrap().is_empty());
        assert_eq!(c.launch_settings().unwrap().harness, Harness::Claude);
        stopped_on(&c, Harness::Claude, limit(LimitKind::FiveHour, 3600));
        assert_eq!(asked(&c), None, "another chat, the same limit");
        hit(&n, limit(LimitKind::Weekly, 90_000), Timestamp::now());
        assert!(asked(&c).is_some());
    }

    #[test]
    fn never_is_kept_in_the_users_file_and_read_from_it() {
        let (_d, c) = ctx(CONFIG);
        stopped_on(&c, Harness::Claude, limit(LimitKind::FiveHour, 3600));
        let told = choose(&c, &asked(&c).unwrap(), Choice::Never).unwrap();
        assert!(told.contains("switch_at_limit = true"), "{told}");
        let text = fs::read_to_string(c.global_path.as_ref().unwrap()).unwrap();
        assert!(text.contains("switch_at_limit = false\n[commands]"), "{text}");
        assert_eq!(asked(&c), None, "the same process, which read the file before");
    }

    #[test]
    fn a_yes_that_waits_for_the_login_is_no_answer_yet() {
        let (_d, c) = ctx(CONFIG);
        let n = stopped_on(&c, Harness::Claude, limit(LimitKind::FiveHour, 3600));
        let o = asked(&c).unwrap();
        for done in [false, true] {
            answer(&c.store, &o, true, true).unwrap();
            assert_eq!(asked(&c), Some(o.clone()));
            assert!(due(&c).unwrap().is_empty());
            assert_eq!(c.switched().unwrap(), None);
            logged_in(&c.store, done).unwrap();
            assert_eq!(asked(&c).is_none(), done);
        }
        assert_eq!(due(&c).unwrap(), [n.id]);
    }

    #[test]
    fn new_chats_start_on_the_other_harness_until_the_reset() {
        let (_d, c) = ctx(&format!("{CONFIG}{FALLBACK}"));
        let five = limit(LimitKind::FiveHour, 3600);
        let n = stopped_on(&c, Harness::Claude, five);
        says(&c, true);
        let now = || {
            let s = c.launch_settings().unwrap();
            (s.harness, s.llm, c.switched().unwrap())
        };
        assert_eq!(now(), (Harness::Pi, Some("xai/grok-4.7".into()), five.resets));
        assert_eq!(c.same_as(&n).harness, Some(Harness::Pi));
        let path = c.store.dir().join(ANSWERS);
        let old = fs::read_to_string(&path).unwrap();
        fs::write(&path, old.replace(&five.resets.unwrap().to_string(), "5")).unwrap();
        assert_eq!(now(), (Harness::Claude, None, None));
    }

    #[test]
    fn the_child_is_told_its_worktree_and_the_line_that_was_stopped() {
        let (_d, c) = ctx(CONFIG);
        let five = limit(LimitKind::FiveHour, 3600);
        let n = stopped_on(&c, Harness::Claude, five);
        let text = seed(&c.store, &n, Harness::Claude, &five);
        assert!(text.contains("without a worktree that n8s knows of"), "{text}");
        assert!(text.contains("stopped mid-turn at claude's 5-hour limit"), "{text}");
        assert!(text.ends_with(&format!("{STOPPED}\n\nabout parsers")), "{text}");
        let text = seed(&c.store, &n, Harness::Pi, &PIS);
        assert!(text.contains("stopped mid-turn at pi's usage limit"), "{text}");

        let trees = c.store.dir().join("worktrees");
        fs::create_dir_all(trees.join("7/src")).unwrap();
        let line = |block: Value| serde_json::json!({ "message": { "content": [block] } }).to_string();
        let edit = |p: &str| {
            let input = serde_json::json!({ "file_path": p });
            line(serde_json::json!({"type":"tool_use","name":"Edit","input":input}))
        };
        let pis = |name: &str, p: &str| {
            let to = serde_json::json!({ "path": p });
            line(serde_json::json!({"type":"toolCall","name":name,"arguments":to}))
        };
        let file = trees.join("7/src/a.rs").display().to_string();
        let root = Path::new("/r");
        let files = edited(&[edit(&file), edit("/x/b.rs"), edit(&file)].join("\n"), root);
        assert_eq!(files, [PathBuf::from(&file), "/x/b.rs".into()], "the latest first");
        let of_pi = [pis("write", "/x/b.rs"), pis("read", "/x/c.rs"), pis("edit", "a.rs")];
        assert_eq!(edited(&of_pi.join("\n"), root), [root.join("a.rs"), "/x/b.rs".into()]);
        assert_eq!(worktree(&c.store, &n, &files), trees.join("7"));
        fs::create_dir_all(trees.join(n.id.to_string())).unwrap();
        assert_eq!(worktree(&c.store, &n, &files), trees.join(n.id.to_string()));
    }
}
