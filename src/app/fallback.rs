//! The switch to another harness when claude is at its usage limit.
//!
//! With `[fallback]` configured, a chat whose turn failed on the 5-hour or
//! the weekly limit makes n8s ask once, for all chats. A session stays with
//! its harness, so on a yes every chat the limit stopped goes on in a child
//! on the fallback, in the same conversation and the same worktree; claude
//! cannot write a handoff any more, so the child's seed is made here. Until
//! the reset new chats start on the fallback too. A no holds until the reset
//! as well.
//!
//! Only headless chats are covered: their driver tells which limit it was.

use crate::app::create;
use crate::app::ctx::Ctx;
use crate::app::run;
use crate::domain::clock::seconds;
use crate::domain::config::{FallbackCfg, Layer};
use crate::domain::harness::Harness;
use crate::domain::limit::{Hit, UsageLimit};
use crate::domain::nitty::{Nitty, NittyId, State};
use crate::domain::prompt::{STOPPED, prompt_of};
use crate::harness::drive::Live;
use crate::harness::thread;
use crate::store::flow::from;
use crate::store::{Store, held, replace};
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

/// An answer of the user; it holds until its limit resets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Given {
    limit: UsageLimit,
    yes: bool,
}

/// What is asked: whether to switch, for the limit that lasts longest.
#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub limit: UsageLimit,
    /// The fallback: `pi (xai/grok-4.7)`.
    pub to: String,
    /// Every limit this answers.
    all: Vec<UsageLimit>,
}

impl Offer {
    /// Whether both are the same question to the user: another chat may have
    /// stopped meanwhile.
    pub fn reads_as(&self, other: &Offer) -> bool {
        (self.limit, &self.to) == (other.limit, &other.to)
    }
}

/// The answers that still hold.
fn given(store: &Store, now: u64) -> Vec<Given> {
    let all: Vec<Given> = fs::read_to_string(store.dir().join(ANSWERS))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    all.into_iter().filter(|g| g.limit.resets > now).collect()
}

/// Whether to switch for `limit`; none when the user was not asked yet. A
/// yes to a limit that lasts longer covers it too.
fn answer_to(given: &[Given], limit: &UsageLimit) -> Option<bool> {
    let of: Vec<_> = given
        .iter()
        .filter(|g| g.limit.kind == limit.kind || (g.yes && g.limit.resets >= limit.resets))
        .collect();
    (!of.is_empty()).then(|| of.iter().any(|g| g.yes))
}

/// The configured fallback, `None` also when it is wrong: `n8s` refuses to
/// start with that, and nothing else stops for it.
fn configured(cfg: &FallbackCfg) -> Option<Layer> {
    cfg.layer().ok().flatten()
}

/// The fallback, and until when, while new chats start on it.
pub fn in_force(store: &Store, cfg: &FallbackCfg) -> Option<(Layer, u64)> {
    let layer = configured(cfg)?;
    let yes = given(store, seconds()).into_iter().filter(|g| g.yes);
    Some((layer, yes.map(|g| g.limit.resets).max()?))
}

/// The chats that a limit still in force stopped, and that nothing goes on
/// from yet.
fn stopped(all: &[Nitty], now: u64) -> Vec<(&Nitty, Hit)> {
    let went_on = |n: &Nitty, hit: &Hit| {
        let start = format!("Continues nitty {} ", n.id);
        all.iter()
            .any(|c| from(c) == Some(n.id) && c.seed.starts_with(&start) && c.created >= hit.at.whole_second())
    };
    all.iter()
        .filter(|n| n.state() == State::Open && n.harness() == Some(Harness::Claude))
        .filter_map(|n| {
            let live = Live::load(n);
            let hit = live.limit.filter(|h| !live.busy && h.limit.resets > now)?;
            // A held line opens its own chat, on the fallback too.
            (!held::holds_line(n) && !went_on(n, &hit)).then_some((n, hit))
        })
        .collect()
}

/// What is to be asked now, if anything.
pub fn offer(store: &Store, cfg: &FallbackCfg, all: &[Nitty]) -> Option<Offer> {
    let layer = configured(cfg)?;
    let now = seconds();
    let given = given(store, now);
    let mut open: Vec<UsageLimit> = stopped(all, now)
        .into_iter()
        .map(|(_, h)| h.limit)
        .filter(|l| answer_to(&given, l).is_none())
        .collect();
    open.sort_by_key(|l| l.resets);
    open.dedup();
    let harness = layer.harness?;
    Some(Offer {
        limit: *open.last()?,
        to: layer.llm.map_or(harness.to_string(), |l| format!("{harness} ({l})")),
        all: open,
    })
}

/// Keeps the user's answer; [`due`] then names the chats to move.
pub fn answer(store: &Store, offer: &Offer, yes: bool) -> Result<()> {
    let mut all = given(store, seconds());
    for limit in &offer.all {
        let g = Given { limit: *limit, yes };
        if !all.contains(&g) {
            all.push(g);
        }
    }
    Ok(replace(&store.dir().join(ANSWERS), &serde_json::to_string(&all)?)?)
}

/// The chats to move to the fallback now.
pub fn due(ctx: &Ctx) -> Result<Vec<NittyId>> {
    let now = seconds();
    let given = given(&ctx.store, now);
    if !given.iter().any(|g| g.yes) || configured(&ctx.fallback()?).is_none() {
        return Ok(Vec::new());
    }
    Ok(stopped(&ctx.store.all()?, now)
        .into_iter()
        .filter(|(_, h)| answer_to(&given, &h.limit) == Some(true))
        .map(|(n, _)| n.id)
        .collect())
}

/// The last files the session edited, the latest first.
fn edited(transcript: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for line in transcript.lines().rev() {
        if !line.contains("\"tool_use\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        for b in v["message"]["content"].as_array().into_iter().flatten().rev() {
            let path = match b["name"].as_str() {
                Some("Edit" | "MultiEdit" | "Write") => b["input"]["file_path"].as_str(),
                Some("NotebookEdit") => b["input"]["notebook_path"].as_str(),
                _ => None,
            };
            if let Some(p) = path.map(PathBuf::from)
                && b["type"] == "tool_use"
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

/// The first text of the child. No model writes it: claude cannot answer.
fn seed(store: &Store, n: &Nitty, limit: &UsageLimit) -> String {
    let transcript = thread::path_of(&store.root, n)
        .and_then(|p| fs::read_to_string(p).ok())
        .unwrap_or_default();
    let line = crate::app::conversation::turns_of(store, n)
        .pop()
        .map(|t| t.prompt.trim().to_string())
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| prompt_of(n).trim().to_string());
    let edited = edited(&transcript);
    let tree = worktree(store, n, &edited);
    let mut out = format!(
        "Continues nitty {} \"{}\", whose session stopped mid-turn at claude's {}.",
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

/// Opens the child that goes on on the fallback. The stopped chat stays open
/// and as it is, as after a relay.
pub fn start(ctx: &Ctx, id: NittyId) -> Result<NittyId> {
    let n = ctx.store.get(id)?;
    let layer = configured(&ctx.fallback()?).context("no [fallback] is configured")?;
    let hit = Live::load(&n)
        .limit
        .with_context(|| format!("nitty {id} is not at a limit"))?;
    let seed = seed(&ctx.store, &n, &hit.limit);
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
    use crate::domain::clock::Timestamp;
    use crate::domain::limit::LimitKind;
    use crate::domain::nitty::Session;

    const CONFIG: &str = "harness = \"claude\"\n[fallback]\nharness = \"pi\"\nllm = \"xai/grok-4.7\"\n";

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
            resets: seconds() + from_now,
        }
    }

    /// A chat on `harness` whose last turn failed on `limit`.
    fn stopped_on(ctx: &Ctx, harness: Harness, limit: UsageLimit) -> Nitty {
        let n = ctx.store.create(None, "Parsers", "about parsers").unwrap();
        let n = ctx
            .store
            .start(n.id, Session::on(harness, "S".parse().unwrap()))
            .unwrap();
        hit(&n, limit);
        n
    }

    fn hit(n: &Nitty, limit: UsageLimit) {
        let live = Live {
            limit: Some(Hit {
                limit,
                at: Timestamp::now(),
            }),
            ..Live::default()
        };
        live.save(&n.dir).unwrap();
    }

    fn asked(ctx: &Ctx) -> Option<Offer> {
        offer(&ctx.store, &ctx.fallback().unwrap(), &ctx.store.all().unwrap())
    }

    #[test]
    fn it_asks_only_with_a_fallback_and_only_for_claude() {
        let five = limit(LimitKind::FiveHour, 3600);
        let (_d, without) = ctx("harness = \"claude\"\n");
        stopped_on(&without, Harness::Claude, five);
        assert_eq!(asked(&without), None);

        let (_d, on_pi) = ctx(CONFIG);
        stopped_on(&on_pi, Harness::Pi, five);
        assert_eq!(asked(&on_pi), None, "a limit on the fallback");

        let (_d, over) = ctx(CONFIG);
        stopped_on(&over, Harness::Claude, UsageLimit { resets: 5, ..five });
        assert_eq!(asked(&over), None, "it has reset");

        let (_d, c) = ctx(CONFIG);
        stopped_on(&c, Harness::Claude, five);
        let o = asked(&c).unwrap();
        assert_eq!((o.limit, o.to.as_str()), (five, "pi (xai/grok-4.7)"));
    }

    #[test]
    fn a_yes_moves_every_stopped_chat_once() {
        let (_d, c) = ctx(CONFIG);
        let a = stopped_on(&c, Harness::Claude, limit(LimitKind::FiveHour, 3600));
        let b = stopped_on(&c, Harness::Claude, limit(LimitKind::Weekly, 90_000));
        assert!(due(&c).unwrap().is_empty(), "not before the answer");
        let o = asked(&c).unwrap();
        assert_eq!(o.limit.kind, LimitKind::Weekly, "one question, for the longest");
        answer(&c.store, &o, true).unwrap();
        assert_eq!(asked(&c), None);
        assert_eq!(due(&c).unwrap(), [a.id, b.id]);

        let text = seed(&c.store, &a, &limit(LimitKind::FiveHour, 3600));
        c.store.create(Some(a.id), "Parsers", &text).unwrap();
        assert_eq!(due(&c).unwrap(), [b.id], "a child goes on already");
    }

    #[test]
    fn a_no_holds_for_its_limit_and_not_for_another() {
        let (_d, c) = ctx(CONFIG);
        let n = stopped_on(&c, Harness::Claude, limit(LimitKind::FiveHour, 3600));
        answer(&c.store, &asked(&c).unwrap(), false).unwrap();
        assert_eq!(asked(&c), None);
        assert!(due(&c).unwrap().is_empty());
        assert_eq!(c.launch_settings().unwrap().harness, Harness::Claude);
        stopped_on(&c, Harness::Claude, limit(LimitKind::FiveHour, 3600));
        assert_eq!(asked(&c), None, "another chat, the same limit");
        hit(&n, limit(LimitKind::Weekly, 90_000));
        assert!(asked(&c).is_some());
    }

    #[test]
    fn new_chats_start_on_the_fallback_until_the_reset() {
        let (_d, c) = ctx(CONFIG);
        let five = limit(LimitKind::FiveHour, 3600);
        let given = |limit| {
            let o = Offer {
                limit,
                to: String::new(),
                all: vec![limit],
            };
            fs::remove_file(c.store.dir().join(ANSWERS)).ok();
            answer(&c.store, &o, true).unwrap();
            let s = c.launch_settings().unwrap();
            (s.harness, s.llm, c.switched().unwrap())
        };
        let (harness, llm, until) = given(five);
        assert_eq!((harness, until), (Harness::Pi, Some(five.resets)));
        assert_eq!(llm.as_deref(), Some("xai/grok-4.7"));
        let (harness, _, until) = given(UsageLimit { resets: 5, ..five });
        assert_eq!((harness, until), (Harness::Claude, None));
    }

    #[test]
    fn the_child_is_told_its_worktree_and_the_line_that_was_stopped() {
        let (_d, c) = ctx(CONFIG);
        let five = limit(LimitKind::FiveHour, 3600);
        let n = stopped_on(&c, Harness::Claude, five);
        let text = seed(&c.store, &n, &five);
        assert!(text.contains("without a worktree that n8s knows of"), "{text}");
        assert!(text.contains("stopped mid-turn at claude's 5-hour limit"), "{text}");
        assert!(text.ends_with(&format!("{STOPPED}\n\nabout parsers")), "{text}");

        let trees = c.store.dir().join("worktrees");
        fs::create_dir_all(trees.join("7/src")).unwrap();
        let edit = |p: &str| {
            let input = serde_json::json!({ "file_path": p });
            serde_json::json!({"message":{"content":[{"type":"tool_use","name":"Edit","input":input}]}}).to_string()
        };
        let file = trees.join("7/src/a.rs").display().to_string();
        let files = edited(&[edit(&file), edit("/x/b.rs"), edit(&file)].join("\n"));
        assert_eq!(files, [PathBuf::from(&file), "/x/b.rs".into()], "the latest first");
        assert_eq!(worktree(&c.store, &n, &files), trees.join("7"));
        fs::create_dir_all(trees.join(n.id.to_string())).unwrap();
        assert_eq!(worktree(&c.store, &n, &files), trees.join(n.id.to_string()));
    }
}
