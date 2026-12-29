//! A line held back from its session, because it may belong in a chat of its
//! own: what it waits for, and what becomes of it.

use crate::domain::nitty::Nitty;
use crate::domain::prompt::LINE;
use crate::domain::split::Plan;
use std::time::Duration;

/// How long a line waits for the user to keep it in its session.
pub const WAIT: Duration = Duration::from_secs(1);
/// The same for a line that is in its session already: nothing waits for it,
/// and the user may be looking elsewhere. A starting value.
pub const LATE_WAIT: Duration = Duration::from_secs(5);

/// The states of a held line. Without one, no line is held.
#[derive(Debug, PartialEq, Eq)]
pub enum SubjectShift {
    Offered(Offer),
    HandingOff(HandingOff),
}

impl SubjectShift {
    /// Whether it is held for the size of the context, not for its subject.
    pub fn over_budget(&self) -> bool {
        match self {
            SubjectShift::Offered(offer) => offer.reason == HoldReason::Budget,
            SubjectShift::HandingOff(_) => true,
        }
    }

    /// The user keeps the line in its session, which gets it.
    pub fn refuse(self) -> String {
        match self {
            SubjectShift::Offered(Offer { line, .. }) | SubjectShift::HandingOff(HandingOff { line }) => line,
        }
    }
}

/// A line that waits for [`WAIT`]; then its cut is made.
#[derive(Debug, PartialEq, Eq)]
pub struct Offer {
    /// In milliseconds since the epoch.
    pub since: u64,
    pub line: String,
    pub reason: HoldReason,
}

/// Why a line is held.
#[derive(Debug, PartialEq, Eq)]
pub enum HoldReason {
    NewSubject,
    /// The same subject, in a session whose context is over budget.
    Budget,
    /// Several subjects.
    Split(Plan),
    /// A new subject, but its session has the line already: the scores came
    /// late.
    Late,
    /// The same, found by the session's own agent, which ran `n8s shift`
    /// instead of answering.
    Agent,
}

impl HoldReason {
    /// Whether the session has the line already, so that nothing is held back.
    pub fn is_in_session(&self) -> bool {
        matches!(self, HoldReason::Late | HoldReason::Agent)
    }
}

/// What a line that was not refused becomes.
#[derive(Debug, PartialEq, Eq)]
pub enum Accepted {
    /// It opens a chat.
    NewSubject(String),
    /// Its parts go where the plan says.
    Split(String, Plan),
    /// It waits on, for its session's handoff.
    HandingOff(HandingOff),
    /// It leaves the session that has it.
    Moved(String),
    /// The same, and that session did not answer it.
    Unanswered(String),
}

impl Offer {
    pub fn is_due(&self, now: u64) -> bool {
        let wait = if self.reason.is_in_session() { LATE_WAIT } else { WAIT };
        u128::from(now.saturating_sub(self.since)) >= wait.as_millis()
    }

    pub fn accept(self) -> Accepted {
        match self.reason {
            HoldReason::NewSubject => Accepted::NewSubject(self.line),
            HoldReason::Budget => Accepted::HandingOff(HandingOff { line: self.line }),
            HoldReason::Split(plan) => Accepted::Split(self.line, plan),
            HoldReason::Late => Accepted::Moved(self.line),
            HoldReason::Agent => Accepted::Unanswered(self.line),
        }
    }
}

/// A line whose session was asked for a handoff.
#[derive(Debug, PartialEq, Eq)]
pub struct HandingOff {
    pub line: String,
}

impl HandingOff {
    /// The session `from` wrote its handoff: the seed of the chat that goes on.
    pub fn into_seed(self, from: &Nitty, handoff: &str) -> String {
        format!(
            "Continues nitty {} \"{}\", whose context went over budget. Its handoff:\n\n{}\n\n{LINE}\n\n{}",
            from.id,
            from.title,
            handoff.trim(),
            self.line.trim()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer(reason: HoldReason) -> Offer {
        Offer {
            since: 5_000,
            line: "go on".into(),
            reason,
        }
    }

    #[test]
    fn an_offer_is_due_after_its_wait() {
        let o = offer(HoldReason::NewSubject);
        assert_eq!(
            [0, 5_000, 5_999, 6_000].map(|now| o.is_due(now)),
            [false, false, false, true]
        );
        for reason in [HoldReason::Late, HoldReason::Agent] {
            let late = offer(reason);
            assert_eq!([6_000, 9_999, 10_000].map(|now| late.is_due(now)), [false, false, true]);
        }
    }

    #[test]
    fn only_a_budget_cut_waits_for_a_handoff() {
        let plan: Plan = "0|1".parse().unwrap();
        assert_eq!(
            offer(HoldReason::NewSubject).accept(),
            Accepted::NewSubject("go on".into())
        );
        assert_eq!(
            offer(HoldReason::Split(plan.clone())).accept(),
            Accepted::Split("go on".into(), plan)
        );
        assert_eq!(offer(HoldReason::Late).accept(), Accepted::Moved("go on".into()));
        assert_eq!(offer(HoldReason::Agent).accept(), Accepted::Unanswered("go on".into()));
        let handing_off = HandingOff { line: "go on".into() };
        assert_eq!(offer(HoldReason::Budget).accept(), Accepted::HandingOff(handing_off));
    }

    #[test]
    fn a_refused_line_is_given_back_in_every_state() {
        for (shift, over_budget) in [
            (SubjectShift::Offered(offer(HoldReason::NewSubject)), false),
            (SubjectShift::Offered(offer(HoldReason::Budget)), true),
            (SubjectShift::HandingOff(HandingOff { line: "go on".into() }), true),
        ] {
            assert_eq!(shift.over_budget(), over_budget);
            assert_eq!(shift.refuse(), "go on");
        }
    }
}
