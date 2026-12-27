//! What the sidebar shows of the chats: each with its state, what it runs and
//! its numbers, gathered at once. The statistics and the idle check use them
//! too.

use crate::app::ctx::Ctx;
use crate::app::monitor::{self, Parts, Reading};
use crate::domain::activity::{Run, midturn, urgency};
use crate::domain::clock::Timestamp;
use crate::domain::harness::Harness;
use crate::domain::nitty::NittyId;
use crate::domain::nitty::{ASKING, Nitty, RETURN, State, WAITING};
use crate::harness::driver::{Call, Job};
use crate::harness::usage::Usage;
use crate::store::topics::Id;
use anyhow::Result;
use std::collections::BTreeMap;
use std::time::Duration;

/// One nitty as the sidebar sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: NittyId,
    pub parent: Option<NittyId>,
    pub level: usize,
    pub title: String,
    pub state: State,
    pub run: Run,
    /// Its pane's process, while its harness runs.
    pub pid: Option<u32>,
    pub has_return: bool,
    /// When the user last wrote in it, in milliseconds since the epoch.
    pub wrote: u64,
    /// It waits for the user: its turn ended, or it asks something.
    pub waiting: bool,
    /// It stopped in the middle of a turn: it cannot go on without an answer.
    pub asks: bool,
    /// What runs in the background, when its turn ended and it asks nothing.
    pub jobs: Vec<Job>,
    /// The tool calls of its turn that run now.
    pub calls: Vec<Call>,
    /// The harness's process, if its driver said it.
    pub harness: u32,
    /// What it asks: inside a turn, or at the end of its last reply.
    pub question: Option<String>,
    /// When it began to run, or its turn ended, in seconds since the epoch;
    /// 0 when no turn did.
    pub since: u64,
    /// In the main area.
    pub shown: bool,
    /// Context fraction, 0–100: a claude transcript's, or a pi turn's.
    pub usage: Option<u8>,
    /// The tokens of context it holds, for the color of `usage`.
    pub held: u64,
    /// Its prompt cache has probably expired. [`Item::cools`] says whether to
    /// show it.
    pub cold: bool,
    /// The numbers for the status bar and the sidebar's graph.
    pub stats: crate::app::rows::Row,
    /// The topic its top-level nitty is in: its id and title.
    pub topic: Option<(Id, String)>,
    /// Its conversation: the id of the first chat of it.
    pub flow: NittyId,
    /// When its conversation's last turn ended, in seconds since the epoch, while
    /// that keeps it in "Recent chats"; `finished.rs` fills it in.
    pub kept: Option<u64>,
}

impl Item {
    pub fn mark(&self) -> &'static str {
        match (self.state, self.run) {
            (State::Proposed, _) => "○",
            (State::Open, Run::Running) if self.asks => "!",
            // Before the return: a build waits for them.
            (State::Open, Run::Running) if !self.jobs.is_empty() => "◐",
            _ if self.has_return => "↩",
            (State::Open, Run::Running) if self.waiting && self.question.is_some() => "◆",
            (State::Open, Run::Running) if self.waiting => "✓",
            (State::Open, Run::Running) => "●",
            // The end of its idle process changes nothing for the user.
            (State::Open, _) if self.finished() => "✓",
            (State::Open, _) => "◌",
            (State::Closed, _) => " ",
        }
    }

    /// Its state in words, for the line under the title. `now` in seconds
    /// since the epoch.
    pub(crate) fn says(&self, now: u64) -> String {
        match (self.state, self.run) {
            (State::Proposed, _) => "not started".into(),
            (State::Closed, _) => "closed".into(),
            _ if self.waiting => match &self.question {
                Some(q) => format!("asks: {q}"),
                None if self.asks => "waits for your answer".into(),
                None if self.since == 0 && self.run == Run::Running => "waiting for you".into(),
                None if self.since == 0 => "stopped".into(),
                None => format!("finished · {}", crate::domain::clock::local(self.since, now)),
            },
            (State::Open, Run::Running) if !self.jobs.is_empty() => {
                monitor::jobs_say(&self.jobs, None, now, usize::MAX)
            }
            (State::Open, Run::Running) => match now.saturating_sub(self.since) {
                0..60 => "running".into(),
                s @ 60..3600 => format!("running · {} min", s / 60),
                s @ 3600..86_400 => format!("running · {} h", s / 3600),
                s => format!("running · {} d", s / 86_400),
            },
            (State::Open, _) => "stopped".into(),
        }
    }
}

impl Item {
    /// In a turn, or with jobs in the background: something other than the
    /// user has to move.
    pub(crate) fn works(&self) -> bool {
        self.state == State::Open && self.run == Run::Running && !self.waiting
    }

    /// Whether its row says that its cache is cold: not in the middle of a
    /// turn, whose next request is on its way.
    pub(crate) fn cools(&self) -> bool {
        self.cold && !self.asks && !(self.works() && self.jobs.is_empty())
    }

    /// The line under the title in `room` columns, live while the chat works.
    pub(crate) fn live_says(&self, r: Option<&Reading>, now: u64, room: usize) -> Parts {
        let live = match self.works() {
            true if self.jobs.is_empty() => monitor::turn_says(&self.calls, r, now, room),
            true => Some(vec![(monitor::jobs_say(&self.jobs, r, now, room), false)]),
            false => None,
        };
        live.unwrap_or_else(|| vec![(self.says(now), false)])
    }

    /// Its last turn ended without a question, whether or not its process
    /// still runs.
    pub(crate) fn finished(&self) -> bool {
        self.state == State::Open && self.waiting && !self.asks && self.question.is_none() && self.since > 0
    }

    /// Its last turn ended, with a question or without. What it asks in the
    /// middle of a turn is `asks`.
    pub(crate) fn over(&self) -> bool {
        self.state == State::Open && self.waiting && !self.asks && self.since > 0
    }

    /// The last message in it, the user's or the answer that ended a turn, in
    /// milliseconds since the epoch.
    pub(crate) fn latest(&self) -> u64 {
        self.wrote.max(if self.over() { self.since * 1000 } else { 0 })
    }

    /// Whether it belongs in "Recent chats": it works, cannot go on without
    /// the user, did not start, or its turn ended and it stays. What is
    /// stopped or closed is below.
    pub(crate) fn current(&self) -> bool {
        match self.state {
            State::Proposed => true,
            State::Closed => false,
            State::Open if self.over() => self.kept.is_some(),
            // No turn ended: resumed, and nothing was written yet.
            State::Open if self.waiting => self.asks || self.run == Run::Running,
            State::Open => self.run == Run::Running,
        }
    }
}

/// The chat whose state stands for the whole conversation of `r`, its latest
/// one: the most urgent, else `r`. An older one counts only in the middle of
/// a turn: a question its last turn ended with was left behind.
pub(crate) fn speaks<'a>(rows: &'a [Item], r: &'a Item) -> &'a Item {
    voice(rows.iter().filter(|o| o.flow == r.flow), r)
}

/// The same among the chats `of`, whose latest one is `r`.
pub(crate) fn voice<'a>(of: impl Iterator<Item = &'a Item>, r: &'a Item) -> &'a Item {
    of.filter(|o| o.id == r.id || midturn(o.mark()))
        .max_by_key(|o| (urgency(o.mark()), o.id == r.id, o.wrote))
        .unwrap_or(r)
}

/// Of each conversation the chat the user wrote in last, the newest line on
/// top.
pub(crate) fn heads(rows: &[Item]) -> Vec<usize> {
    let when = |k: usize| (rows[k].wrote, rows[k].id);
    let mut heads: BTreeMap<NittyId, usize> = BTreeMap::new();
    for (k, row) in rows.iter().enumerate() {
        let head = heads.entry(row.flow).or_insert(k);
        if when(k) > when(*head) {
            *head = k;
        }
    }
    let mut heads: Vec<usize> = heads.into_values().collect();
    heads.sort_by_key(|k| std::cmp::Reverse(when(*k)));
    heads
}

/// How long after claude's hook its question may take to be on screen.
const DRAWN: Duration = Duration::from_secs(3);

/// Whether claude, in its own screen, waits for an answer in the middle of a
/// turn. The hook tells that a question opens; no hook tells that it was
/// answered, so the screen does: claude's input is back.
fn asking(ctx: &Ctx, n: &Nitty, pane: &str) -> bool {
    let file = n.file(ASKING);
    let Ok(since) = std::fs::metadata(&file).and_then(|m| m.modified()) else {
        return false;
    };
    if !ctx
        .tmux
        .capture(pane)
        .is_ok_and(|s| crate::app::screen::claude_has_input(&s))
    {
        return true;
    }
    if since.elapsed().is_ok_and(|t| t > DRAWN) {
        let _ = std::fs::remove_file(file);
    }
    false
}

/// Reads the store and tmux.
pub fn gather(ctx: &Ctx) -> Result<Vec<Item>> {
    let panes = ctx.tmux.panes()?;
    let main = ctx.tmux.workspace()?.map(|w| w.main);
    let target = crate::app::home_pane::shown(ctx)?;
    let by_id: BTreeMap<NittyId, _> = panes
        .iter()
        .filter(|p| p.role == "nitty")
        .filter_map(|p| Some((p.nitty?, p)))
        .collect();
    let above = ctx
        .launch_settings()
        .map_or(crate::domain::config::ShiftCfg::JOIN_ABOVE, |s| s.join_above);
    let (all, topics) = crate::store::topics::load_synced(&ctx.store, above)?;
    let flows = crate::store::flow::Flows::new(&all);
    let topic_of = |n: &crate::domain::nitty::Nitty| {
        let top = n.ancestors.first().copied().unwrap_or(n.id);
        topics
            .of(top)
            .map(|c| (c.id.clone(), crate::store::topics::Topics::title(c, &all)))
    };
    let now = crate::domain::clock::seconds();
    Ok(all
        .iter()
        .map(|n| {
            let pane = by_id.get(&n.id);
            let running = pane.is_some_and(|p| p.state == "running" && !p.dead);
            let run = match n.state() {
                State::Open if running => Run::Running,
                State::Open => Run::Ended,
                _ => Run::None,
            };
            let usage = crate::harness::usage::of(&ctx.store.root, n);
            let live = (n.state() == State::Open && crate::harness::drive::driven(n))
                .then(|| crate::harness::drive::Live::load(n));
            let ask = live.as_ref().and_then(|l| l.asks.first());
            let asks = ask.is_some() || pane.is_some_and(|p| run == Run::Running && asking(ctx, n, &p.id));
            let ended = std::fs::metadata(n.file(WAITING)).ok();
            let jobs = live
                .as_ref()
                .filter(|l| !asks && !l.busy)
                .map(|l| l.jobs.clone())
                .unwrap_or_default();
            let (calls, harness) = live.as_ref().map_or((Vec::new(), 0), |l| (l.calls.clone(), l.harness));
            let wrote = n.last_write();
            let question = match ask {
                Some(a) => Some(
                    a.questions
                        .first()
                        .map_or(if a.wants.is_empty() { &a.title } else { &a.wants }, |q| &q.text)
                        .clone(),
                ),
                None if !asks && jobs.is_empty() && ended.is_some() && n.state() == State::Open => {
                    crate::harness::thread::question(&ctx.store.root, n)
                }
                None => None,
            };
            let since = match &ended {
                // Not empty: no turn ended (`RESUMED`).
                Some(m) if m.len() > 0 => 0,
                Some(m) => m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs()),
                None => live
                    .as_ref()
                    .filter(|l| l.busy)
                    .and_then(|l| l.since)
                    .map_or(wrote / 1000, Timestamp::seconds),
            };
            let mut item = Item {
                id: n.id,
                parent: n.parent(),
                level: n.level(),
                title: n.title.clone(),
                state: n.state(),
                run,
                pid: pane.filter(|_| run == Run::Running).and_then(|p| p.pid),
                has_return: std::fs::metadata(n.file(RETURN)).is_ok_and(|m| m.len() > 0),
                wrote,
                waiting: asks || (jobs.is_empty() && ended.is_some()),
                asks,
                jobs,
                calls,
                harness,
                question,
                since,
                shown: pane.is_some_and(|p| Some(&p.id) == main.as_ref()) || target == Some(n.id),
                usage: usage.as_ref().and_then(|u| u.percent()),
                held: usage.as_ref().map_or(0, |u| u.held()),
                cold: usage.as_ref().is_some_and(|u| u.cold(now)),
                stats: crate::app::rows::Row {
                    live: run == Run::Running,
                    open: n.state() == State::Open,
                    waiting: false,
                    harness: n.harness(),
                    llm: n.llm().map(String::from),
                    usage,
                    memory: 0,
                },
                topic: topic_of(n),
                flow: flows.of(n.id),
                kept: None,
            };
            item.stats.waiting = item.mark() == "◆";
            item
        })
        .collect())
}

/// One nitty's numbers, as the sidebar gathered them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    pub live: bool,
    pub open: bool,
    /// Live, and its last reply asks the user something: its row has the
    /// mark `◆`.
    pub waiting: bool,
    pub harness: Option<Harness>,
    pub llm: Option<String>,
    pub usage: Option<Usage>,
    /// Its processes' memory in kB, while live; 0 when not known.
    pub memory: u64,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn item(id: NittyId, parent: Option<NittyId>, level: usize, state: State, wrote: u64) -> Item {
        Item {
            id,
            parent,
            level,
            title: format!("t{id}"),
            state,
            run: if state == State::Open { Run::Running } else { Run::None },
            pid: None,
            has_return: false,
            wrote,
            waiting: false,
            asks: false,
            jobs: Vec::new(),
            calls: Vec::new(),
            harness: 0,
            question: None,
            since: 0,
            shown: false,
            usage: None,
            held: 0,
            cold: false,
            stats: crate::app::rows::Row::default(),
            topic: None,
            flow: id,
            kept: None,
        }
    }

    #[test]
    fn a_running_turn_never_says_its_cache_is_cold() {
        let mut i = item(NittyId(1), None, 1, State::Open, 0);
        i.cold = true;
        assert!(!i.cools(), "its turn runs");
        i.waiting = true;
        assert!(i.cools());
        i.asks = true;
        assert!(!i.cools(), "it asks in the middle of a turn");
        (i.asks, i.run) = (false, Run::Ended);
        assert!(i.cools());
        i.state = State::Closed;
        assert!(i.cools());
        i.cold = false;
        assert!(!i.cools());
    }

    #[test]
    fn marks() {
        let mut i = item(NittyId(1), None, 1, State::Open, 0);
        assert_eq!(i.mark(), "●");
        i.waiting = true;
        assert_eq!(i.mark(), "✓", "its turn ended without a question");
        i.question = Some("which?".into());
        assert_eq!(i.mark(), "◆");
        i.asks = true;
        assert_eq!(i.mark(), "!");
        i.has_return = true;
        assert_eq!(i.mark(), "!", "it still cannot go on");
        i.has_return = false;
        i.run = Run::Ended;
        assert_eq!(i.mark(), "◌");
        (i.asks, i.question, i.since) = (false, None, 9);
        assert_eq!(i.mark(), "✓", "finished, and its process ended");
        i.waiting = false;
        assert_eq!(i.mark(), "◌", "stopped in the middle of a turn");
        i.has_return = true;
        assert_eq!(i.mark(), "↩");
        i.state = State::Proposed;
        assert_eq!(i.mark(), "○");
    }
}
