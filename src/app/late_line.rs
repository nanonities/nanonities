//! A line that went into its chat before its scores were there: nothing holds
//! it up. It is asked about again in the background, for minutes if need be,
//! and when it proves to be a new subject it moves to a chat of its own, with
//! all that was written after it. Its turn is stopped if it still runs; what
//! was done in it is told to the new chat, so that it is not done twice.

use crate::app::alike::{Chats, Scored};
use crate::app::conversation::turns_of;
use crate::app::ctx::Ctx;
use crate::app::headless;
use crate::app::late::{self, Late, Place};
use crate::app::run;
use crate::app::shift;
use crate::domain::clock;
use crate::domain::config::ShiftCfg;
use crate::domain::nitty::{Nitty, NittyId, State};
use crate::domain::prompt::is_own;
use crate::domain::turn::{Turn, clean};
use crate::harness::drive::{self, Live, Request};
use crate::store::embedding::{self, Alike};
use crate::store::{self, Store, held};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::time::Duration;

const FILE: &str = "late-lines.json";
/// The most one question waits. Texts not made yet are made meanwhile.
const FOR_A_CHECK: Duration = Duration::from_secs(5);
/// A line this old stays for good: by then its chat has gone on. A starting
/// value, not measured.
const OLD: Duration = Duration::from_hours(1);
/// Of a reply, its end is told to the new chat, at most so many characters.
const TOLD: usize = 1500;

/// A line that waits for its scores, in its chat already.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct LateLine {
    line: String,
    /// What it was compared to in its conversation, as that was then.
    home: Vec<String>,
    /// In milliseconds since the epoch.
    since: u64,
}

/// What a check came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Came {
    /// All that can be known now is known.
    Checked,
    /// There is no model, and none on its way.
    NoModel,
}

fn load(n: &Nitty) -> Vec<LateLine> {
    let text = fs::read_to_string(n.file(FILE)).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

/// Changes the lines of `n` that wait. A hook may add one at the same time.
fn change(n: &Nitty, change: impl FnOnce(&mut Vec<LateLine>)) -> Result<()> {
    let _lock = store::lock(n)?;
    let mut lines = load(n);
    change(&mut lines);
    if lines.is_empty() {
        let _ = fs::remove_file(n.file(FILE));
        return Ok(());
    }
    Ok(store::replace(&n.file(FILE), &serde_json::to_string(&lines)?)?)
}

/// `line` goes into `n` without its scores; it is asked about again.
pub fn keep(n: &Nitty, line: &str, home: Vec<String>) -> Result<()> {
    let late = LateLine {
        line: line.trim().to_string(),
        home,
        since: clock::millis(),
    };
    change(n, |all| {
        all.retain(|l| l.line != late.line);
        all.push(late);
    })
}

/// `line` is not asked about any more: it was not sent, it stays, or it moved.
pub fn forget(n: &Nitty, line: &str) -> Result<()> {
    if !n.file(FILE).exists() {
        return Ok(());
    }
    change(n, |all| all.retain(|l| l.line != line.trim()))
}

/// Whether any chat has a line that waits for its scores.
pub fn any(store: &Store) -> bool {
    store.all().is_ok_and(|all| all.iter().any(|n| n.file(FILE).exists()))
}

/// Asks about every line that waits. One that is a new subject is offered
/// ([`shift::offer_late`]), and then moves like any other.
pub fn check(ctx: &Ctx) -> Result<Came> {
    let waiting: Vec<Nitty> = ctx.store.all()?.into_iter().filter(|n| n.file(FILE).exists()).collect();
    if waiting.is_empty() {
        return Ok(Came::Checked);
    }
    let cfg = shift::bars(&ctx.launch_settings()?);
    let chats = Chats::read(&ctx.store)?;
    for n in waiting {
        if n.state() != State::Open {
            change(&n, Vec::clear)?;
            continue;
        }
        for l in load(&n) {
            if u128::from(clock::millis().saturating_sub(l.since)) > OLD.as_millis() {
                forget(&n, &l.line)?;
                continue;
            }
            // Another line of this chat is about to leave: one at a time.
            if held::holds_line(&n) {
                break;
            }
            let asked = chats.question(n.id, &l.line, l.home.clone(), |_| true);
            let scored = match embedding::scores(&l.line, &asked.texts, 0, FOR_A_CHECK) {
                Alike::Scores(s) => asked.answered(s).filter(|s| s.whole),
                Alike::Later => None,
                Alike::Never => return Ok(Came::NoModel),
            };
            let Some(scored) = scored else { continue };
            if !scored.leaves(false, &cfg) {
                forget(&n, &l.line)?;
            } else if since(&turns_of(&ctx.store, &n), &l.line).is_some() {
                shift::offer_late(&ctx.store, n.id, &l.line)?;
            }
            // Else its turn has not begun: another one may still run.
        }
    }
    Ok(Came::Checked)
}

/// The turn that `line` began, and those after it. The first turn is the
/// chat's own seed, which never leaves.
fn since<'a>(turns: &'a [Turn], line: &str) -> Option<&'a [Turn]> {
    let at = turns.iter().rposition(|t| t.prompt.trim() == line.trim())?;
    (at > 0).then(|| &turns[at..])
}

/// The user's latest line in `n`, unless it is the seed, which never leaves.
/// A driver has the line of the running turn before the transcript does.
pub fn latest(store: &Store, n: &Nitty) -> Option<String> {
    let mut said: Vec<String> = turns_of(store, n).into_iter().map(|t| t.prompt).collect();
    if drive::driven(n)
        && let Some(t) = Live::load(n).turn.filter(|t| !is_own(&t.prompt))
    {
        let running = clean(n, &t.prompt);
        if said.last().is_none_or(|l| l.trim() != running.trim()) {
            said.push(running);
        }
    }
    let line = said.pop()?;
    (!said.is_empty()).then(|| line.trim().to_string())
}

/// Where the line goes, by the rule for a new line.
fn place(ctx: &Ctx, n: &Nitty, line: &str, cfg: &ShiftCfg) -> Result<Place> {
    let home = load(n).into_iter().find(|l| l.line == line).map(|l| l.home);
    let home = home.unwrap_or_default();
    let chats = Chats::read(&ctx.store)?;
    let asked = chats.question(n.id, line, home.clone(), |_| true);
    let scored: Option<Scored> = match embedding::scores(line, &asked.texts, 0, embedding::FOR_A_LINE) {
        Alike::Scores(s) => asked.answered(s),
        _ => None,
    };
    let parent = scored.as_ref().map_or(Some(n.id), |s| late::place(n.id, s, cfg));
    let known = home.is_empty() || scored.is_some_and(|s| s.whole);
    let late = (!known).then(|| Late::new(line, n.id, home, parent));
    Ok(Place { parent, late })
}

/// Moves `line`, and what was written after it, from `n` to a new chat. The
/// new chat is shown only when `n` is, and never under the user's fingers.
/// `answered`: whether the session worked on the line, or its agent left it.
pub fn go(ctx: &Ctx, n: &Nitty, line: &str, answered: bool) -> Result<NittyId> {
    let line = line.trim();
    let cfg = shift::bars(&ctx.launch_settings()?);
    let place = place(ctx, n, line, &cfg)?;
    let runs = is_running(ctx, n)?;
    if runs {
        interrupt(ctx, n)?;
    }
    let turns = turns_of(&ctx.store, n);
    let moved = since(&turns, line).unwrap_or_default();
    let said: Vec<&str> = moved.iter().map(|t| t.prompt.trim()).collect();
    let text = if said.is_empty() {
        line.to_string()
    } else {
        said.join("\n\n")
    };
    let child = shift::new_subject(ctx, n, &place, line, &note(moved, runs, answered), &text)?;
    held::drop_offer(n)?;
    // What was written after it went along.
    change(n, |all| {
        all.retain(|l| l.line != line && !said.contains(&l.line.as_str()))
    })?;
    let told = format!(
        "The user's line \"{}\", and all that was written after it, moved to chat {child}. Do not go on with it here.",
        crate::domain::text::title_of(line)
    );
    crate::store::note::queue(n, &told)?;
    shift::start(ctx, n, child)?;
    if run::is_shown(ctx, n.id)? && !types(ctx) {
        run::show(ctx, child, true)?;
    }
    Ok(child)
}

/// Whether the user pressed a key just now.
fn types(ctx: &Ctx) -> bool {
    let last = ctx.tmux.last_key();
    last.is_some_and(|at| clock::seconds().saturating_sub(at) < 3)
}

fn is_running(ctx: &Ctx, n: &Nitty) -> Result<bool> {
    if drive::driven(n) {
        return Ok(Live::load(n).busy);
    }
    run::busy(ctx, n)
}

/// Stops the turn that runs, as Esc does; the session stays.
fn interrupt(ctx: &Ctx, n: &Nitty) -> Result<()> {
    if drive::driven(n) {
        drive::request(&n.dir, &Request::Interrupt)?;
        // What it had said is in the transcript then. Late, it is only not told.
        let _ = headless::wait("stopping the turn", Duration::from_secs(3), || Ok(!Live::load(n).busy));
    } else if let Some(p) = ctx.tmux.pane_of(n.id)? {
        ctx.tmux.keys(&p.id, &["Escape"])?;
    }
    Ok(())
}

/// What the new chat is told of the turns that moved. No empty lines: the
/// user's own words start after the first one (`prompt::prompt_of`).
fn note(moved: &[Turn], stopped: bool, answered: bool) -> String {
    let mut out =
        String::from("The text below was sent to that chat first, and moved here when it proved to be a new subject. ");
    out.push_str(if !answered {
        "That session left it unanswered, for this chat."
    } else if stopped {
        "That session had begun to work on it and was stopped: files may be changed already."
    } else {
        "That session has answered it already."
    });
    // What it said of an unanswered line is only that it moves.
    let told = if answered {
        moved
    } else {
        moved.get(1..).unwrap_or_default()
    };
    if !told.is_empty() {
        out.push_str(" See what is there before you change anything, and do only what is left.");
    }
    for t in told {
        let reply = t.reply();
        let skip = reply.chars().count().saturating_sub(TOLD);
        let end: String = reply.chars().skip(skip).collect();
        let lines: Vec<&str> = end.lines().filter(|l| !l.trim().is_empty()).collect();
        if !lines.is_empty() {
            let cut = if skip > 0 { ", its end" } else { "" };
            out.push_str(&format!(
                "\nIts reply to \"{}\"{cut}:\n> {}",
                crate::domain::text::title_of(&t.prompt),
                lines.join("\n> ")
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::entry::Entry;

    fn turn(prompt: &str, reply: &str) -> Turn {
        Turn {
            at: None,
            prompt: prompt.into(),
            entries: vec![Entry::Assistant(reply.into())],
        }
    }

    #[test]
    fn a_line_leaves_with_what_came_after_it_but_never_the_seed() {
        let turns = [turn("seed", "a"), turn("copy text", "b"), turn("yes", "c")];
        assert_eq!(since(&turns, "copy text\n").map(<[Turn]>::len), Some(2));
        assert_eq!(since(&turns, "seed"), None);
        assert_eq!(since(&turns, "not begun yet"), None);
    }

    #[test]
    fn the_note_has_no_empty_line_and_only_the_end_of_a_long_reply() {
        let long = format!("start\n\n{}\n\nthe end", "x".repeat(TOLD));
        let text = note(&[turn("copy text", &long)], true, true);
        assert!(!text.contains("\n\n") && text.ends_with("> the end"), "{text}");
        assert!(!text.contains("start\n") && text.contains("was stopped"), "{text}");
    }

    #[test]
    fn an_unanswered_line_takes_only_the_replies_after_it() {
        let text = note(&[turn("copy text", "It moves.")], true, false);
        assert!(text.ends_with("for this chat."), "{text}");
        let text = note(&[turn("copy text", "It moves."), turn("and paste", "ok")], false, false);
        assert!(text.ends_with("\nIts reply to \"and paste\":\n> ok"), "{text}");
    }

    #[test]
    fn a_line_waits_once_and_is_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let n = store.create(None, "t", "seed").unwrap();
        for line in ["one", "two", "one\n"] {
            keep(&n, line, vec!["seed".into()]).unwrap();
        }
        let lines = || load(&n).into_iter().map(|l| l.line).collect::<Vec<_>>();
        assert_eq!(lines(), ["two", "one"]);
        assert!(any(&store));
        forget(&n, "one").unwrap();
        forget(&n, "two").unwrap();
        assert!(!any(&store));
    }
}
