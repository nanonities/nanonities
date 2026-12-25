//! Ends the harness process of a chat left idle (open point 6): after
//! `[idle] after` minutes, or sooner, the longest idle first, while more
//! than `[idle] cap` processes live. Only the process ends: the chat stays
//! open, its pane keeps the last screen, and writing there resumes the
//! session. Whatever is unclear keeps the process.
//!
//! The harness gets a SIGTERM, on which claude and pi restore the terminal
//! and exit. One that ignores it is left alone.

use crate::app::ctx::Ctx;
use crate::app::rows::Item;
use crate::app::screen::input_empty;
use crate::app::tmux::Pane;
use crate::domain::activity::Run;
use crate::domain::config::IdleLimits;
use crate::domain::nitty::NittyId;
use crate::domain::nitty::{State, WAITING};
use crate::harness::drive::{self, Live, Request, driven};
use crate::store::held::{HANDOFF_WAIT, PASS, SHIFT};
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(2);
/// Reading a process's memory takes 1 to 2 ms.
const MEMORY_EVERY: Duration = Duration::from_secs(10);

/// What the sidebar remembers between two looks.
#[derive(Default)]
pub struct Idle {
    /// When each running chat was last seen shown or in a turn; when it was
    /// first seen, at the least.
    busy: BTreeMap<NittyId, u64>,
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
        moving: &BTreeSet<NittyId>,
        limits: IdleLimits,
        now: u64,
    ) -> Result<Vec<NittyId>> {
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
        let output: BTreeMap<NittyId, u64> = panes.iter().filter_map(|p| Some((p.nitty?, p.activity))).collect();
        let mut idle: Vec<(NittyId, u64)> = live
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
fn due(secs: u64, live: usize, l: IdleLimits) -> bool {
    let secs = secs as f64;
    (l.after > 0.0 && secs >= l.after) || (l.cap > 0 && live > l.cap && secs >= l.quiet)
}

/// The harness process of a chat that nothing holds, read afresh: the rows
/// are up to a second old.
fn may_end(ctx: &Ctx, id: NittyId) -> Result<Option<u32>> {
    let n = ctx.store.get(id)?;
    let held = [SHIFT, PASS, HANDOFF_WAIT].iter().any(|f| n.file(f).exists());
    if n.state() != State::Open
        || !n.file(WAITING).exists()
        || held
        || crate::app::relay::is_ready(&n)
        || crate::app::closing::builds_ready(&ctx.store)?.contains(&id)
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
    let screen = ctx.tmux.capture_styled(&pane.id)?;
    Ok(n.harness().is_some_and(|h| input_empty(h, &screen)).then_some(harness))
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

/// The memory of the live sessions, reread every ten seconds.
#[derive(Default)]
pub struct Memory {
    read: Option<Instant>,
    of: BTreeMap<NittyId, u64>,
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
    use crate::harness::driver;

    const L: IdleLimits = IdleLimits {
        after: 3600.0,
        cap: 2,
        quiet: 300.0,
    };

    #[test]
    fn a_chat_with_jobs_in_the_background_is_kept() {
        assert!(is_free(&Live::default()));
        assert!(!is_free(&Live {
            jobs: vec![driver::Job::default()],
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
                IdleLimits {
                    after: 0.0,
                    cap: 0,
                    ..L
                }
            ),
            "0 turns each off"
        );
        assert!(!due(9999, 1, IdleLimits { after: 0.0, ..L }));
        assert!(!due(400, 9, IdleLimits { cap: 0, ..L }));
    }
}
