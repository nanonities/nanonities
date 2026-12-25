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
