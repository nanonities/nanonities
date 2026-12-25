//! What a chat is doing: whether it runs, whether it is in the middle of a turn,
//! and which chat wants the user first.

/// Whether a nitty's harness runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Run {
    Running,
    /// Open, and its harness is not running.
    Ended,
    /// Proposed or closed: no session expected.
    None,
}

/// Whether a chat with this mark works, or cannot go on without the user.
pub(crate) fn midturn(mark: &str) -> bool {
    matches!(mark, "!" | "●" | "◐")
}

/// How much a mark matters among those of one conversation: what cannot go on
/// without the user, what works, what asks, what has jobs in the background,
/// what is finished, then the rest. In one chat the jobs come before the
/// question; those of another chat do not hide it.
pub(crate) fn urgency(mark: &str) -> usize {
    ["!", "●", "◆", "◐", "✓", "○", "◌", "↩"]
        .iter()
        .rev()
        .position(|m| *m == mark)
        .map_or(0, |i| i + 1)
}

/// What a chat is doing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Doing {
    /// In the middle of a turn.
    Running,
    /// Stopped in the middle of a turn: a permission, or a question.
    Asks,
    /// Its turn ended, and jobs it started still run.
    Background,
    /// Its turn ended with a question.
    Waiting,
    /// Its turn ended without one.
    Finished,
    /// Open, without a process.
    Ended,
    Closed,
}

/// How far the last turn of a session is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Stopped inside it, for an answer.
    Asks,
    Runs,
    /// It ended, with a question to the user or without.
    Over {
        question: bool,
    },
}

/// What is seen of a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    Closed,
    /// No harness runs it.
    NoProcess,
    /// n8s drives its harness, which also tells of jobs in the background.
    Driven {
        phase: Phase,
        jobs: bool,
    },
    /// Its harness has its own screen, and tells nothing of its jobs.
    OwnScreen(Phase),
}

/// What a chat is doing, from what is seen of it. Jobs come before a question.
pub fn doing(seen: Seen) -> Doing {
    let (phase, jobs) = match seen {
        Seen::Closed => return Doing::Closed,
        Seen::NoProcess => return Doing::Ended,
        Seen::Driven { phase, jobs } => (phase, jobs),
        Seen::OwnScreen(phase) => (phase, false),
    };
    match phase {
        Phase::Asks => Doing::Asks,
        Phase::Runs => Doing::Running,
        Phase::Over { .. } if jobs => Doing::Background,
        Phase::Over { question: true } => Doing::Waiting,
        Phase::Over { question: false } => Doing::Finished,
    }
}

impl Doing {
    /// The mark, as in the sidebar, and the words after a folded prompt.
    pub(crate) fn says(self) -> (&'static str, &'static str) {
        match self {
            Doing::Running => ("●", "running"),
            Doing::Asks => ("!", "waits for your answer"),
            Doing::Background => ("◐", "in background"),
            Doing::Waiting => ("◆", "waiting for you"),
            Doing::Finished => ("✓", "finished"),
            Doing::Ended => ("◌", ""),
            Doing::Closed => (" ", "closed"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_without_a_process_does_nothing() {
        assert_eq!(doing(Seen::Closed), Doing::Closed);
        assert_eq!(doing(Seen::NoProcess), Doing::Ended);
    }

    #[test]
    fn the_phase_says_it_and_jobs_come_before_a_question() {
        for (phase, alone, with_jobs) in [
            (Phase::Asks, Doing::Asks, Doing::Asks),
            (Phase::Runs, Doing::Running, Doing::Running),
            (Phase::Over { question: true }, Doing::Waiting, Doing::Background),
            (Phase::Over { question: false }, Doing::Finished, Doing::Background),
        ] {
            assert_eq!(doing(Seen::OwnScreen(phase)), alone);
            assert_eq!(doing(Seen::Driven { phase, jobs: false }), alone);
            assert_eq!(doing(Seen::Driven { phase, jobs: true }), with_jobs);
        }
    }
}
