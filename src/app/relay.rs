//! The relay: a budget cut inside a turn. A build is one long turn, so the
//! cut between the user's lines never sees it.
//!
//! After every tool call n8s reads the context. At `[budget] relay` the
//! session is asked, once a turn, to commit and write `handoff.md`; at
//! `[budget] stop` every tool but those two steps is refused. When that turn
//! ends with work left in the handoff, a child goes on by itself.
//!
//! How far the turn is: [`Relay`]. A line of the user's starts a new turn.

use crate::app::create;
use crate::app::ctx::Ctx;
use crate::app::run;
use crate::domain::config::Settings;
use crate::domain::nitty::NittyId;
use crate::domain::nitty::{NITTY, Nitty, State, WAITING};
use crate::domain::relay::{Relay, Step};
use crate::harness::usage::Usage;
use crate::store::Store;
use crate::store::held::{self, HANDOFF};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Tokens at which the handoff is asked for, and at which the other
    /// tools are refused; 0 turns each off.
    pub ask: u64,
    pub stop: u64,
}

impl From<&Settings> for Limits {
    fn from(s: &Settings) -> Limits {
        Limits {
            ask: s.budget_relay,
            stop: s.budget_stop,
        }
    }
}

impl Limits {
    /// What a session with these numbers does next. A limit in the last fifth
    /// of the model's window is off: the harness compacts there. So is the
    /// relay of a session whose first request already took three quarters of
    /// the limit: its child would start the same way, and so on forever.
    fn step(self, u: &Usage) -> Step {
        let on = |l: u64| if l * 5 > u.window * 4 { 0 } else { l };
        let (ask, stop) = (on(self.ask), on(self.stop));
        let first = if ask > 0 { ask } else { stop };
        if first == 0 || u.curve.first().is_none_or(|c| c * 4 >= first * 3) {
            Step::Go
        } else if stop > 0 && u.context >= stop {
            Step::Stop
        } else if u.context >= first {
            Step::Ask
        } else {
            Step::Go
        }
    }
}

/// The request added after a tool call. The task's own words are in the
/// chat's files, so the handoff holds only what those do not.
fn request(handoff: &Path, context: u64) -> String {
    format!(
        "[n8s relay] This session holds {} tokens. n8s goes on with your work in a new session, so hand it over now:\n\
         1. Finish the step you are in, without starting another one.\n\
         2. Commit your work in its worktree (`git add`, `git commit -m \"...\"`); unfinished is fine, say so in the message.\n\
         3. Write {} with your write tool, at most 40 lines, for a reader who never saw this session. If you work in a git worktree, its first line is `Worktree: <absolute path>`. Then the files changed, what failed, the decisions made, and as the last section `## Next`: what is left of the task, with the checks it asks for.\n\
         4. End your turn. The new session starts by itself; do not ask the user.\n\
         If the whole task is already done, or only the user can go on, write no handoff and end your turn as usual.",
        crate::harness::usage::tokens(context),
        handoff.display()
    )
}

/// The answer to claude's `PostToolUse` hook, given its JSON: the request,
/// once a turn, or nothing.
pub fn after_tool(ctx: &Ctx, id: NittyId, raw: &str) -> Result<Option<String>> {
    let call: Value = serde_json::from_str(raw).context("reading the hook's JSON")?;
    // A subagent has a context of its own.
    if call["agent_id"].is_string() {
        return Ok(None);
    }
    let n = ctx.store.get(id)?;
    let relay = held::relay(&n.dir);
    // Or the budget cut is already asking for a handoff.
    if !relay.is_open() || held::is_handing_off(&n.dir) {
        return Ok(None);
    }
    let limits = Limits::from(&ctx.launch_settings()?);
    let Some(path) = call["transcript_path"]
        .as_str()
        .filter(|_| limits != Limits { ask: 0, stop: 0 })
    else {
        return Ok(None);
    };
    let u = crate::harness::usage::claude(&fs::read_to_string(path)?, n.llm());
    match relay.after_tool(limits.step(&u)) {
        // Tools that ran together end together: one of them asks.
        Some(Relay::Asked) if held::begin_relay(&n)? => {
            let event = call["hook_event_name"].as_str().unwrap_or("PostToolUse");
            let asks = request(&n.file(HANDOFF), u.context);
            Ok(Some(
                json!({ "hookSpecificOutput": { "hookEventName": event, "additionalContext": asks } }).to_string(),
            ))
        }
        Some(Relay::Stopped) => {
            held::set_relay(&n, &Relay::Stopped)?;
            Ok(None)
        }
        _ => Ok(None),
    }
}

/// The answer to claude's `PreToolUse` hook: a denial, or nothing. Past the
/// second limit, all but the commit and the handoff are refused. A large
/// read or a dumping command is refused before that, including a subagent's
/// call: its result is stored too. `dir` is the nitty's folder.
pub fn before_tool(dir: &Path, raw: &str) -> Option<String> {
    let call: Value = serde_json::from_str(raw).ok()?;
    if let Some(why) = stopped_why(dir, &call) {
        return Some(deny(&why));
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    crate::app::read_guard::refuse(&call, &cwd).map(|why| deny(&why))
}

/// Past the second limit, the reason a tool may not run. A subagent is left
/// to the read guard: the relay does not stop its tools.
fn stopped_why(dir: &Path, call: &Value) -> Option<String> {
    if held::relay(dir) != Relay::Stopped || held::is_handing_off(dir) {
        return None;
    }
    let input = &call["tool_input"];
    let handoff = dir.join(HANDOFF);
    let allowed = call["agent_id"].is_string()
        || match call["tool_name"].as_str()? {
            "Write" | "Edit" | "Read" => input["file_path"].as_str().is_some_and(|p| Path::new(p) == handoff),
            "Bash" => input["command"]
                .as_str()
                .is_some_and(crate::harness::approve::only_commits),
            _ => false,
        };
    if allowed {
        return None;
    }
    Some(format!(
        "[n8s relay] The context is over its limit: only plain `git add`, `git commit -m \"...\"`, `git status` and writing {} still run. Commit, write the handoff with your write tool, its last section `## Next` holding what is left of the task, and end your turn; a new session goes on.",
        handoff.display()
    ))
}

fn deny(why: &str) -> String {
    json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": why } }).to_string()
}

/// What a handoff leaves to do: what comes before `## Next`, and that section.
/// None when nothing is left. A session may name the section its own way
/// ("Next step", seen with a real claude): the work must not stop for that.
fn left(handoff: &str) -> Option<(&str, &str)> {
    let is = |name: &str| {
        ["next", "what is left", "left to do", "remaining"]
            .iter()
            .any(|s| name.to_lowercase().starts_with(s))
    };
    crate::domain::text::section(handoff, is).filter(|(_, task)| {
        let said = task
            .trim_start_matches(['-', '*', ' '])
            .trim_end_matches(['.', ' ', '\n'])
            .to_lowercase();
        !["nothing", "none", "nothing left", "nothing is left", "n/a"].contains(&said.as_str())
    })
}

/// Whether this chat's turn has ended with a handoff that n8s asked for and
/// that leaves work, and nothing runs in the background any more.
pub fn is_ready(n: &Nitty) -> bool {
    n.state() == State::Open
        && held::relay(&n.dir).wants_handoff()
        && !held::holds_line(n)
        // Empty: the turn ended, and was not cut short.
        && fs::metadata(n.file(WAITING)).is_ok_and(|m| m.len() == 0)
        && held::handoff(n).is_ok_and(|h| left(&h).is_some())
        && !crate::harness::drive::has_jobs(n)
}

pub fn ready(store: &Store) -> Result<Vec<NittyId>> {
    Ok(store.all()?.iter().filter(|n| is_ready(n)).map(|n| n.id).collect())
}

/// The worktree the handoff names, or the one that has this chat's id.
fn worktree(store: &Store, n: &Nitty, handoff: &str) -> Option<PathBuf> {
    let named = handoff
        .lines()
        .find_map(|l| l.trim_start_matches(['-', '*', ' ']).strip_prefix("Worktree:"));
    let named = named.map(|p| PathBuf::from(p.trim().trim_matches('`')));
    named
        .into_iter()
        .chain([store.dir().join("worktrees").join(n.id.to_string())])
        .find(|p| p.is_absolute() && p.is_dir())
}

fn seed(store: &Store, n: &Nitty, handoff: &str) -> Result<String> {
    let (done, task) = left(handoff).with_context(|| format!("nitty {}: its handoff leaves nothing to do", n.id))?;
    let place = worktree(store, n, handoff)
        .map(|w| {
            format!(
                "Its worktree is {}: go on there, on the same branch, without creating another one.\n\n",
                w.display()
            )
        })
        .unwrap_or_default();
    Ok(format!(
        "Continues nitty {} \"{}\", whose context went over budget in the middle of its work. Its handoff:\n\n{done}\n\n{place}What it was asked, if the handoff leaves something unclear: {}\n\n{}\n\n{task}",
        n.id,
        n.title,
        n.file(NITTY).display(),
        crate::domain::prompt::REST,
    ))
}

/// Opens the child that goes on with the work: in the same conversation, on
/// the same harness and model, of the same kind. It takes the main area only
/// from its parent, which stays open.
pub fn start(ctx: &Ctx, id: NittyId) -> Result<NittyId> {
    let n = ctx.store.get(id)?;
    let seed = seed(&ctx.store, &n, &held::handoff(&n)?)?;
    let shown = run::is_shown(ctx, id)?;
    // First: a child that fails to start is not tried again and again.
    held::set_relay(&n, &held::relay(&n.dir).new_turn())?;
    let child = create::create_kind(&ctx.store, Some(id), &n.title, &seed, Some(id), n.kind.clone())?;
    run::open(ctx, child.id, ctx.same_as(&n))?;
    if shown {
        run::show(ctx, child.id, true)?;
    }
    Ok(child.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::harness::Harness;
    use crate::domain::nitty::Session;

    const L: Limits = Limits {
        ask: 120_000,
        stop: 150_000,
    };

    fn usage(first: u64, context: u64, window: u64) -> Usage {
        Usage {
            context,
            window,
            curve: vec![first, context],
            ..Usage::default()
        }
    }

    #[test]
    fn the_limits_ask_then_stop() {
        let at = |c| L.step(&usage(20_000, c, 200_000));
        assert_eq!(
            [119_999, 120_000, 149_999, 150_000].map(at),
            [Step::Go, Step::Ask, Step::Ask, Step::Stop]
        );
        let with = |ask, stop, c| Limits { ask, stop }.step(&usage(20_000, c, 1_000_000));
        assert_eq!(with(0, 0, 900_000), Step::Go);
        assert_eq!(with(120_000, 0, 900_000), Step::Ask, "never refused");
        assert_eq!(
            (with(0, 150_000, 149_000), with(0, 150_000, 150_000)),
            (Step::Go, Step::Stop)
        );
    }

    #[test]
    fn a_small_window_or_a_large_start_has_no_relay() {
        assert_eq!(L.step(&usage(20_000, 125_000, 128_000)), Step::Go);
        assert_eq!(
            L.step(&usage(20_000, 155_000, 160_000)),
            Step::Ask,
            "only the second is too near the window's end"
        );
        assert_eq!(L.step(&usage(90_000, 160_000, 200_000)), Step::Go);
        assert_eq!(L.step(&Usage::default()), Step::Go);
    }

    fn open() -> (tempfile::TempDir, Store, Nitty) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let n = store.create(None, "a build", "build it").unwrap();
        let n = store
            .start(n.id, Session::on(Harness::Claude, "S".parse().unwrap()))
            .unwrap();
        (dir, store, n)
    }

    #[test]
    fn past_the_second_limit_only_the_commit_and_the_handoff_run() {
        let (_d, _s, n) = open();
        let handoff = n.file(HANDOFF).display().to_string();
        let denied = |tool: &str, input: Value| {
            before_tool(&n.dir, &json!({ "tool_name": tool, "tool_input": input }).to_string())
        };
        assert_eq!(denied("Read", json!({ "file_path": "/x" })), None);
        held::set_relay(&n, &Relay::Asked).unwrap();
        assert_eq!(denied("Read", json!({ "file_path": "/x" })), None);
        held::set_relay(&n, &Relay::Stopped).unwrap();
        for (tool, input) in [
            ("Read", json!({ "file_path": "/x" })),
            ("Write", json!({ "file_path": "/x/handoff.md" })),
            ("Bash", json!({ "command": "cargo test" })),
            ("Bash", json!({ "command": "git add -A && cargo test" })),
            ("Agent", json!({ "prompt": "go on" })),
        ] {
            let said: Value = serde_json::from_str(&denied(tool, input.clone()).unwrap()).unwrap();
            assert_eq!(
                said["hookSpecificOutput"]["permissionDecision"], "deny",
                "{tool} {input}"
            );
        }
        assert_eq!(denied("Write", json!({ "file_path": handoff })), None);
        assert_eq!(
            denied(
                "Bash",
                json!({ "command": "cd /w && git add -A && git commit -qm 'half done'" })
            ),
            None
        );
        let sub = json!({ "agent_id": "a", "tool_name": "Read", "tool_input": { "file_path": "/x" } });
        assert_eq!(before_tool(&n.dir, &sub.to_string()), None);
    }

    #[test]
    fn a_large_read_is_refused_before_it_is_stored() {
        let (_d, _s, n) = open();
        let dir = tempfile::tempdir().unwrap();
        let big = dir.path().join("big");
        fs::write(&big, "x".repeat(crate::app::read_guard::BYTE_CAP as usize + 1)).unwrap();
        let small = dir.path().join("small");
        fs::write(&small, "ok").unwrap();
        let denied = |tool: &str, input: Value| {
            before_tool(&n.dir, &json!({ "tool_name": tool, "tool_input": input }).to_string())
        };
        let why = |raw: Option<String>| {
            let said: Value = serde_json::from_str(&raw.unwrap()).unwrap();
            assert_eq!(said["hookSpecificOutput"]["permissionDecision"], "deny");
            said["hookSpecificOutput"]["permissionDecisionReason"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let read = why(denied("Read", json!({ "file_path": big })));
        assert!(read.contains("read a small part"), "{read}");
        let dumped = why(denied("Bash", json!({ "command": format!("cat {}", big.display()) })));
        assert!(dumped.contains("read a small part"), "{dumped}");
        assert_eq!(denied("Read", json!({ "file_path": small })), None);
        assert_eq!(
            denied(
                "Read",
                json!({ "file_path": big, "limit": crate::app::read_guard::LINE_CAP })
            ),
            None
        );
        let sub = json!({ "agent_id": "s", "tool_name": "Read", "tool_input": { "file_path": big } });
        assert!(
            why(before_tool(&n.dir, &sub.to_string())).contains("read a small part"),
            "a subagent's result is stored too"
        );
        held::set_relay(&n, &Relay::Stopped).unwrap();
        assert!(
            why(before_tool(&n.dir, &sub.to_string())).contains("read a small part"),
            "the relay leaves a subagent's tools to the read guard"
        );
    }

    #[test]
    fn only_an_ended_turn_with_work_left_goes_on() {
        let (_d, _s, n) = open();
        held::set_relay(&n, &Relay::Asked).unwrap();
        fs::write(n.file(WAITING), "").unwrap();
        assert!(!is_ready(&n), "the task was finished: no handoff");
        for done in [
            "All built.",
            "Built.\n\n## Next\n\nNothing left.",
            "Built.\n\n## Next\n",
        ] {
            fs::write(n.file(HANDOFF), done).unwrap();
            assert!(!is_ready(&n), "{done}");
        }
        fs::write(n.file(HANDOFF), "Half.\n\n## Next\n\nThe tests.").unwrap();
        assert!(is_ready(&n));
        fs::write(n.file(HANDOFF), "Half.\n\n## Next step\n\nThe tests.").unwrap();
        assert!(is_ready(&n));
        let lock = fs::File::create(n.file(crate::harness::drive::LOCK)).unwrap();
        lock.lock().unwrap();
        crate::harness::drive::Live {
            jobs: vec![Default::default()],
            ..Default::default()
        }
        .save(&n.dir)
        .unwrap();
        assert!(!is_ready(&n), "a job runs in the background");
        drop(lock);
        fs::write(n.file(WAITING), crate::domain::nitty::RESUMED).unwrap();
        assert!(!is_ready(&n), "cut short by the user");
        fs::remove_file(n.file(WAITING)).unwrap();
        assert!(!is_ready(&n), "still running");
        fs::write(n.file(WAITING), "").unwrap();
        fs::write(n.file(held::HANDOFF_WAIT), "a line").unwrap();
        assert!(!is_ready(&n), "the budget cut has it");
        fs::remove_file(n.file(held::HANDOFF_WAIT)).unwrap();
        held::set_relay(&n, &Relay::Watching).unwrap();
        assert!(!is_ready(&n), "an old handoff");
    }

    #[test]
    fn the_seed_holds_the_handoff_the_worktree_and_what_is_left() {
        let (d, store, n) = open();
        let tree = d.path().join("w");
        fs::create_dir(&tree).unwrap();
        let s = seed(
            &store,
            &n,
            &format!("Worktree: `{}`\nHalf.\n\n## Next\n\nThe tests.", tree.display()),
        )
        .unwrap();
        assert!(
            s.starts_with("Continues nitty 1 \"a build\"") && s.contains("\nHalf.\n"),
            "{s}"
        );
        assert!(
            s.contains(&format!("Its worktree is {}: go on there", tree.display())),
            "{s}"
        );
        let child = create::create_from(&store, Some(NittyId(1)), "a build", &s, Some(NittyId(1))).unwrap();
        assert_eq!(crate::domain::prompt::prompt_of(&child), "The tests.");
        // Not named, or not there: the one with the chat's id, if any.
        assert_eq!(worktree(&store, &n, "Worktree: /not/there"), None);
        let own = store.dir().join("worktrees/1");
        fs::create_dir_all(&own).unwrap();
        assert_eq!(worktree(&store, &n, "Half."), Some(own));
    }
}
