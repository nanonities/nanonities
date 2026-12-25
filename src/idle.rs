//! Ends the harness process of a chat left idle (open point 6): after
//! `[idle] after` minutes, or sooner, the longest idle first, while more
//! than `[idle] cap` processes live. Only the process ends: the chat stays
//! open, its pane keeps the last screen, and writing there resumes the
//! session. Whatever is unclear keeps the process.
//!
//! The harness gets a SIGTERM, on which claude and pi restore the terminal
//! and exit. One that ignores it is left alone.

use crate::config::IdleCfg;
use crate::drive::{self, Live, Request, driven};
use crate::nitty::{State, WAITING};
use crate::run::Ctx;
use crate::shift::{HANDOFF_WAIT, PASS, SHIFT};
use crate::sidebar::{Item, Run};
use crate::tmux::Pane;
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(2);
/// Reading a process's memory takes 1 to 2 ms.
const MEMORY_EVERY: Duration = Duration::from_secs(10);

/// `[idle]` with its defaults applied, in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub after: f64,
    pub cap: usize,
    pub quiet: f64,
}

impl From<&IdleCfg> for Limits {
    fn from(c: &IdleCfg) -> Limits {
        Limits {
            after: c.after.unwrap_or(IdleCfg::AFTER) * 60.0,
            cap: c.cap.unwrap_or(IdleCfg::CAP),
            quiet: c.quiet.unwrap_or(IdleCfg::QUIET) * 60.0,
        }
    }
}

/// What the sidebar remembers between two looks.
#[derive(Default)]
pub struct Idle {
    /// When each running chat was last seen shown or in a turn; when it was
    /// first seen, at the least.
    busy: BTreeMap<u32, u64>,
    /// The harness processes already asked to end.
    asked: BTreeSet<u32>,
    looked: Option<Instant>,
}

impl Idle {
    /// Ends what is due. `now` in seconds since the epoch.
    pub fn tick(
        &mut self,
        ctx: &Ctx,
        rows: &[Item],
        moving: &BTreeSet<u32>,
        limits: Limits,
        now: u64,
    ) -> Result<Vec<u32>> {
        let live: Vec<&Item> = rows.iter().filter(|r| r.run == Run::Running).collect();
        self.busy.retain(|id, _| live.iter().any(|r| r.id == *id));
        for r in &live {
            let at = self.busy.entry(r.id).or_insert(now);
            if r.shown || !r.waiting {
                *at = now;
            }
        }
        if (limits.after <= 0.0 && limits.cap == 0) || self.looked.is_some_and(|t| t.elapsed() < EVERY) {
            return Ok(Vec::new());
        }
        self.looked = Some(Instant::now());
        self.asked
            .retain(|pid| fs::exists(format!("/proc/{pid}")).unwrap_or(false));

        let panes = ctx.tmux.panes()?;
        let output: BTreeMap<u32, u64> = panes.iter().filter_map(|p| Some((p.nitty?, p.activity))).collect();
        let mut idle: Vec<(u32, u64)> = live
            .iter()
            .filter(|r| r.waiting && !r.shown && !moving.contains(&r.id))
            // An older tmux does not say when a pane last printed.
            .filter_map(|r| Some((r, output.get(&r.id).copied().filter(|t| *t > 0)?)))
            // A keystroke is echoed, so it counts as output.
            .map(|(r, out)| (r.id, now.saturating_sub(out.max(r.wrote / 1000).max(self.busy[&r.id]))))
            .collect();
        idle.sort_by_key(|(id, secs)| (std::cmp::Reverse(*secs), *id));
        // Counted afresh: a row still live may be one that has just ended,
        // and counting it would end one too many.
        let runs = |p: &&Pane| {
            p.role == "nitty"
                && p.pid
                    .and_then(children)
                    .is_some_and(|c| c.iter().any(|h| !self.asked.contains(h)))
        };
        let mut left = panes.iter().filter(runs).count();
        let mut ended = Vec::new();
        for (id, secs) in idle {
            if due(secs, left, limits)
                && let Some(pid) = may_end(ctx, id)?
                && !self.asked.contains(&pid)
            {
                let n = ctx.store.get(id)?;
                let asked = if driven(&n) {
                    // Its driver ends it, as when the chat closes.
                    drive::request(&n.dir, &Request::Stop).is_ok()
                } else {
                    // SAFETY: a signal to a child of this chat's own pane.
                    unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) == 0 }
                };
                if asked {
                    self.asked.insert(pid);
                    left = left.saturating_sub(1);
                    ended.push(id);
                }
            }
        }
        Ok(ended)
    }
}

/// Whether a chat idle for `secs` ends, with `live` processes left.
fn due(secs: u64, live: usize, l: Limits) -> bool {
    let secs = secs as f64;
    (l.after > 0.0 && secs >= l.after) || (l.cap > 0 && live > l.cap && secs >= l.quiet)
}

/// The harness process of a chat that nothing holds, read afresh: the rows
/// are up to a second old.
fn may_end(ctx: &Ctx, id: u32) -> Result<Option<u32>> {
    let n = ctx.store.get(id)?;
    let held = [SHIFT, PASS, HANDOFF_WAIT].iter().any(|f| n.file(f).exists());
    if n.meta.state != State::Open
        || !n.file(WAITING).exists()
        || held
        || crate::relay::is_ready(&n)
        || crate::closing::builds_ready(&ctx.store)?.contains(&id)
    {
        return Ok(None);
    }
    let Some(ws) = ctx.tmux.workspace()? else {
        return Ok(None);
    };
    let Some(pane) = ctx
        .tmux
        .pane_of(id)?
        .filter(|p| p.state == "running" && !p.dead && p.id != ws.main)
    else {
        return Ok(None);
    };
    // The harness alone: a child of its own may be a command still running.
    let Some([harness]) = pane.pid.and_then(children).and_then(|c| <[u32; 1]>::try_from(c).ok()) else {
        return Ok(None);
    };
    if children(harness).is_none_or(|c| !c.is_empty()) {
        return Ok(None);
    }
    if driven(&n) {
        // No screen of its own: what it asks or has not sent is in its state.
        let live = Live::load(&n);
        return Ok((is_free(&live) && drive::requests(&n.dir, live.read).0.is_empty()).then_some(harness));
    }
    let name = n.meta.harness.as_deref().unwrap_or_default();
    Ok(input_empty(name, &ctx.tmux.capture_styled(&pane.id)?).then_some(harness))
}

/// Whether a driven chat has nothing left to do or to ask.
fn is_free(live: &Live) -> bool {
    !live.busy && live.asks.is_empty() && live.jobs.is_empty() && live.queue.is_empty()
}

/// The processes started by `pid`; none when it cannot be read.
fn children(pid: u32) -> Option<Vec<u32>> {
    let mut out = Vec::new();
    for task in fs::read_dir(format!("/proc/{pid}/task")).ok()? {
        let list = fs::read_to_string(task.ok()?.path().join("children")).ok()?;
        out.extend(list.split_whitespace().filter_map(|p| p.parse::<u32>().ok()));
    }
    Some(out)
}

/// One character of a captured screen, with the styles that matter here.
#[derive(Clone, Copy)]
struct Cell {
    c: char,
    dim: bool,
    inverse: bool,
}

/// Whether the harness shows its input box with nothing typed in it. Both
/// draw it between two rules, the last ones on the screen; a menu, a
/// permission prompt or a longer text does not look so.
///
/// Checked with claude 2.1.357 and pi 1.11.0.
fn input_empty(harness: &str, screen: &str) -> bool {
    let lines = cells(screen);
    let rules: Vec<usize> = (0..lines.len()).filter(|i| is_rule(&lines[*i])).collect();
    let [.., top, bottom] = rules[..] else { return false };
    if bottom - top != 2 {
        return false;
    }
    let mut text = lines[top + 1].iter().filter(|c| !c.c.is_whitespace());
    match harness {
        "pi" => text.next().is_none(),
        "claude" => {
            if text.next().is_none_or(|c| c.c != '❯') {
                return false;
            }
            // A suggestion is dim, but for its first letter under the cursor.
            let mut rest = text.clone();
            let under_cursor = rest.next().is_some_and(|c| c.inverse) && rest.clone().next().is_some();
            text.all(|c| c.dim) || (under_cursor && rest.all(|c| c.dim))
        }
        _ => false,
    }
}

/// Whether claude's screen has its input box, with or without a draft: it is
/// there at every moment but while a menu, a permission prompt or a question
/// takes its place.
///
/// Checked with claude 2.1.357.
pub fn claude_has_input(screen: &str) -> bool {
    let lines = cells(screen);
    let rules: Vec<usize> = (0..lines.len()).filter(|i| is_rule(&lines[*i])).collect();
    let [.., top, bottom] = rules[..] else { return false };
    // `❯`, or `!` in shell mode.
    lines[top + 1..bottom]
        .first()
        .and_then(|l| l.iter().find(|c| !c.c.is_whitespace()))
        .is_some_and(|c| matches!(c.c, '❯' | '!'))
}

/// `────`, or claude's with the session's name: `──── name ─`.
fn is_rule(line: &[Cell]) -> bool {
    let text: String = line.iter().map(|c| c.c).collect();
    let text = text.trim();
    text.starts_with("────") && text.ends_with('─')
}

/// The text of `capture-pane -e`, whose styles carry over from one line to
/// the next.
fn cells(screen: &str) -> Vec<Vec<Cell>> {
    let mut lines = vec![Vec::new()];
    let (mut dim, mut inverse) = (false, false);
    let mut it = screen.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\n' => lines.push(Vec::new()),
            '\x1b' if it.peek() == Some(&'[') => {
                it.next();
                let mut args = String::new();
                let end = loop {
                    match it.next() {
                        Some(c) if ('@'..='~').contains(&c) => break c,
                        Some(c) => args.push(c),
                        None => break ' ',
                    }
                };
                if end == 'm' {
                    style(&args, &mut dim, &mut inverse);
                }
            }
            // A link: up to its terminator, BEL or ESC \.
            '\x1b' if it.peek() == Some(&']') => {
                while let Some(c) = it.next() {
                    if c == '\x07' || (c == '\x1b' && it.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            '\x1b' => drop(it.next()),
            c => lines.last_mut().expect("a line").push(Cell { c, dim, inverse }),
        }
    }
    lines
}

fn style(args: &str, dim: &mut bool, inverse: &mut bool) {
    let mut a = args.split(';');
    while let Some(n) = a.next() {
        match n {
            "" | "0" => (*dim, *inverse) = (false, false),
            "2" => *dim = true,
            "22" => *dim = false,
            "7" => *inverse = true,
            "27" => *inverse = false,
            // A color's own numbers are not styles.
            "38" | "48" | "58" => {
                let skip = if a.next() == Some("2") { 3 } else { 1 };
                a.by_ref().take(skip).for_each(drop);
            }
            _ => {}
        }
    }
}

/// The memory of the live sessions, reread every ten seconds.
#[derive(Default)]
pub struct Memory {
    read: Option<Instant>,
    of: BTreeMap<u32, u64>,
}

impl Memory {
    /// Fills in each running row's memory, in kB: its harness and all that
    /// it runs. Shared pages are divided among those who share them (PSS).
    pub fn fill(&mut self, rows: &mut [Item]) {
        if self.read.is_none_or(|t| t.elapsed() >= MEMORY_EVERY) {
            self.read = Some(Instant::now());
            self.of = rows.iter().filter_map(|r| Some((r.id, tree(r.pid?, 0)))).collect();
        }
        for r in rows.iter_mut().filter(|r| r.run == Run::Running) {
            r.stats.memory = self.of.get(&r.id).copied().unwrap_or(0);
        }
    }
}

fn tree(pid: u32, depth: usize) -> u64 {
    // Processes change while they are read: never descend forever.
    let below = if depth < 16 {
        children(pid).unwrap_or_default()
    } else {
        Vec::new()
    };
    pss(pid) + below.into_iter().map(|p| tree(p, depth + 1)).sum::<u64>()
}

fn pss(pid: u32) -> u64 {
    let text = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).unwrap_or_default();
    text.lines()
        .find_map(|l| l.strip_prefix("Pss:")?.split_whitespace().next()?.parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const L: Limits = Limits {
        after: 3600.0,
        cap: 2,
        quiet: 300.0,
    };

    #[test]
    fn a_chat_with_jobs_in_the_background_is_kept() {
        assert!(is_free(&Live::default()));
        assert!(!is_free(&Live {
            jobs: vec![drive::Job::default()],
            ..Live::default()
        }));
    }

    #[test]
    fn a_chat_is_due_by_time_or_over_the_cap() {
        assert!(due(3600, 1, L));
        assert!(!due(3599, 2, L), "at the cap is not over it");
        assert!(due(300, 3, L));
        assert!(!due(299, 3, L), "over the cap, but just used");
        assert!(
            !due(
                9999,
                9,
                Limits {
                    after: 0.0,
                    cap: 0,
                    ..L
                }
            ),
            "0 turns each off"
        );
        assert!(!due(9999, 1, Limits { after: 0.0, ..L }));
        assert!(!due(400, 9, Limits { cap: 0, ..L }));
    }

    #[test]
    fn claudes_input_is_empty_or_holds_a_draft() {
        // As captured from claude 2.1.357.
        let boxed = |top: &str, input: &str| {
            format!(
                "● hi\n\x1b[38;5;244m──────{top}\n\x1b[39m{input}\n\x1b[38;5;244m────────\n\x1b[39m  \x1b[38;5;248m⏸ manual mode on\x1b[39m\n\n"
            )
        };
        let empty = |input: &str| input_empty("claude", &boxed("──", input));
        assert!(empty("❯\u{a0}\x1b[7m \x1b[0m"));
        assert!(empty("❯\u{a0}"), "without the keyboard, no cursor");
        assert!(input_empty(
            "claude",
            &boxed(" n8s 4: A title ─", "❯\u{a0}\x1b[7m \x1b[0m")
        ));
        assert!(!empty("❯\u{a0}fix it\x1b[7m \x1b[0m"));
        assert!(
            !empty("❯\u{a0}\x1b[7mf\x1b[0mix it"),
            "the cursor on the draft's first letter"
        );
        assert!(!empty("❯\u{a0}\x1b[7mf\x1b[0m"));
        assert!(!empty("❯\u{a0}\x1b[38;5;2mfix\x1b[39m"), "a color is not dim");
        assert!(!empty("❯\u{a0}\x1b[38;2;2;2;2mfix\x1b[39m"));
        assert!(!empty("❯\u{a0}one\n  two\x1b[7m \x1b[0m"));
        assert!(!empty("!\u{a0}\x1b[7m \x1b[0m"), "shell mode");
        // Not captured: a suggestion as dim text.
        assert!(empty("❯\u{a0}\x1b[7mT\x1b[0;2mry it\x1b[0m"));
        assert!(empty("❯\u{a0}\x1b[2mTry it\x1b[0m"));
        assert!(!input_empty("claude", "Do you want to proceed?\n❯ 1. Yes\n  2. No\n"));
        assert!(!input_empty("grok", &boxed("──", "❯\u{a0}")));
    }

    #[test]
    fn claudes_input_gives_way_to_a_question() {
        // As captured from claude 2.1.357.
        let running = "❯ Run it\n  Running · 2s\n✶ Hashing… (4s)\n────────\n❯\u{a0}\n────────\n  ⏸ manual mode on · esc to interrupt\n";
        assert!(claude_has_input(running));
        assert!(claude_has_input(
            &running.replace("❯\u{a0}", "❯\u{a0}a draft\n  of two lines")
        ));
        let permission = "❯ Run it\n────────\n Bash command\n Touch a file\n\n╌╌╌╌╌╌\n touch a\n╌╌╌╌╌╌\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. No\n\n esc to cancel\n";
        assert!(!claude_has_input(permission));
        let question = "● Done.\n────────\n  Ask · Drink\n  Tea or coffee?\n  ❯ 1. Tea\n    2. Coffee\n────────\n  ↑/↓ to navigate · esc to cancel\n";
        assert!(!claude_has_input(question));
        assert!(!claude_has_input(""));
    }

    #[test]
    fn pis_input_is_empty_or_holds_a_draft() {
        // As captured from pi 1.11.0.
        let empty = |input: &str| {
            input_empty(
                "pi",
                &format!("────\n\nold\n\x1b[38;5;6m──────\n{input}\n\x1b[38;5;6m──────\n\x1b[2m\x1b[39m/proj\x1b[0m\n"),
            )
        };
        assert!(empty("\x1b[7m\x1b[39m \x1b[0m"));
        assert!(!empty("\x1b[39munsent words\x1b[7m \x1b[0m"));
        assert!(!empty("\x1b[39munsent words\n\x1b[7m \x1b[0m"));
        assert!(!input_empty("pi", "fake harness\n"));
    }

    #[test]
    fn links_are_not_text() {
        let line = &cells("a\x1b]8;;http://x\x1b\\b\x1b]8;;\x1b\\c")[0];
        assert_eq!(line.iter().map(|c| c.c).collect::<String>(), "abc");
    }
}
