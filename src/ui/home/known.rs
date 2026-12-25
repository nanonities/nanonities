//! One chat as last read, and what follows from it.

use crate::domain::activity::{self, Doing, Phase, Seen};
use crate::domain::nitty::{Nitty, State};
use crate::domain::text::visible;
use crate::domain::turn::{Turn, clean};
use crate::harness::drive::{self, Live};
use crate::harness::driver::Ask;
use std::rc::Rc;
use std::time::SystemTime;

/// What runs a chat's harness, as last read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Host {
    None,
    /// n8s: its driver says the rest, in [`Live`].
    Driver {
        /// The last reply ends with a question.
        question: bool,
    },
    /// Its own screen.
    Screen(Phase),
}

/// One chat as last read: the nitty, its transcript's turns, what runs its
/// harness, and, when it is driven, what its driver says.
pub(super) struct ChatSnapshot {
    pub(super) nitty: Nitty,
    pub(super) base: Rc<Vec<Turn>>,
    pub(super) host: Host,
    pub(super) live: Option<Live>,
    pub(super) stamp: Option<SystemTime>,
}
impl ChatSnapshot {
    pub(super) fn doing(&self) -> Doing {
        activity::doing(self.seen())
    }

    pub(super) fn seen(&self) -> Seen {
        if self.nitty.state() == State::Closed {
            return Seen::Closed;
        }
        let jobs = self.live.as_ref().is_some_and(|l| !l.jobs.is_empty());
        match (&self.live, self.host) {
            // What the driver says is newer than `host`.
            (Some(l), _) if !l.asks.is_empty() => Seen::Driven {
                phase: Phase::Asks,
                jobs,
            },
            (Some(l), _) if l.busy => Seen::Driven {
                phase: Phase::Runs,
                jobs,
            },
            (_, Host::Driver { question }) => Seen::Driven {
                phase: Phase::Over { question },
                jobs,
            },
            (_, Host::Screen(phase)) => Seen::OwnScreen(phase),
            (_, Host::None) => Seen::NoProcess,
        }
    }

    /// It is driven, and in the middle of a turn.
    pub(super) fn driven_busy(&self) -> bool {
        matches!(self.host, Host::Driver { .. }) && self.live.as_ref().is_some_and(|l| l.busy)
    }

    /// Its harness asks something, in its own screen.
    pub(super) fn asks_in_its_screen(&self) -> bool {
        self.host == Host::Screen(Phase::Asks)
    }

    pub(super) fn asks(&self) -> &[Ask] {
        self.live.as_ref().map_or(&[], |l| &l.asks)
    }

    pub(super) fn auto(&self) -> bool {
        self.live.as_ref().is_some_and(|l| l.auto)
    }

    /// What it waits for an answer to, for the end of its block: a question
    /// whole, with its options; a permission in short.
    pub(super) fn waits_for(&self) -> Vec<String> {
        if self.asks_in_its_screen() {
            return vec!["! waits for your answer, in its own screen".into()];
        }
        let what = |a: &Ask| {
            if !a.questions.is_empty() {
                let each = a.questions.iter().map(|q| {
                    let options = q.options.iter().enumerate().map(|(i, (label, what))| {
                        let what = if what.is_empty() {
                            String::new()
                        } else {
                            format!(": {what}")
                        };
                        format!("\n  {}  {label}{what}", i + 1)
                    });
                    format!("{}{}", q.text.trim_end(), options.collect::<String>())
                });
                return each.collect::<Vec<_>>().join("\n");
            }
            match (a.wants.as_str(), a.about.lines().next().unwrap_or_default()) {
                ("", _) => a.title.clone(),
                (wants, "") => wants.to_string(),
                (wants, about) => format!("{wants} · {about}"),
            }
        };
        self.asks()
            .iter()
            .map(|a| visible(&format!("! waits for your answer: {}", what(a))).collect())
            .collect()
    }
}

/// The turns of a driven chat: the transcript's, and the running one as its
/// driver has it, which is ahead of the transcript.
pub(super) fn overlay(n: &Nitty, base: &Rc<Vec<Turn>>, live: &Live) -> Rc<Vec<Turn>> {
    let mut turns = base.as_ref().clone();
    // A turn n8s asked for is not the user's: the transcript has it, folded.
    let own = |t: &&drive::LiveTurn| !t.prompt.trim_start().starts_with(crate::domain::prompt::HANDOFF_PREFIX);
    if let Some(t) = live.turn.as_ref().filter(own) {
        // No transcript yet: the seed alone stands for the first turn.
        if let [only] = &turns[..]
            && only.entries.is_empty()
            && only.at == Some(n.created)
        {
            turns.clear();
        }
        match turns.last_mut().filter(|last| last.at >= t.at) {
            Some(last) if t.entries.len() >= last.entries.len() => last.entries = t.entries.clone(),
            Some(_) => {}
            None => turns.push(Turn {
                at: t.at,
                prompt: clean(n, &t.prompt),
                entries: t.entries.clone(),
            }),
        }
    }
    Rc::new(turns)
}
