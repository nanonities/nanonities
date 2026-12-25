//! How far a turn is on its way to a new session, when its context grows over
//! the limits while it runs.

/// The states of one turn. A line the user keeps in a session over budget
/// ([`crate::domain::shift::SubjectShift::refuse`]) keeps its turn there too.
#[derive(Debug, PartialEq, Eq)]
pub enum Relay {
    /// Nothing was asked in this turn.
    Watching,
    /// The session was asked for a handoff.
    Asked,
    /// Past the second limit: tools are refused.
    Stopped,
    /// The user refused the cut for the line about to be sent.
    Kept,
    /// The turn of that line: nothing is asked in it.
    KeptTurn,
}

/// What the size of a context calls for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Go,
    Ask,
    Stop,
}

impl Relay {
    /// A tool ran, and the context calls for `step`: the new state, or none
    /// when it stays as it is. The request always comes before the refusals.
    pub fn after_tool(self, step: Step) -> Option<Relay> {
        match (self, step) {
            (Relay::Watching, Step::Ask | Step::Stop) => Some(Relay::Asked),
            (Relay::Asked, Step::Stop) => Some(Relay::Stopped),
            _ => None,
        }
    }

    /// Whether a larger context may still change it.
    pub fn is_open(&self) -> bool {
        matches!(self, Relay::Watching | Relay::Asked)
    }

    /// Whether this turn's handoff was asked for by the relay.
    pub fn wants_handoff(&self) -> bool {
        matches!(self, Relay::Asked | Relay::Stopped)
    }

    /// A line of the user's went through.
    pub fn new_turn(self) -> Relay {
        match self {
            Relay::Kept => Relay::KeptTurn,
            _ => Relay::Watching,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_asks_once_then_stops() {
        assert_eq!(Relay::Watching.after_tool(Step::Go), None);
        assert_eq!(Relay::Watching.after_tool(Step::Stop), Some(Relay::Asked));
        assert_eq!(Relay::Asked.after_tool(Step::Ask), None);
        assert_eq!(Relay::Asked.after_tool(Step::Stop), Some(Relay::Stopped));
        for done in [Relay::Stopped, Relay::Kept, Relay::KeptTurn] {
            assert!(!done.is_open());
            assert_eq!(done.after_tool(Step::Stop), None);
        }
    }

    #[test]
    fn a_refused_cut_holds_for_one_turn() {
        assert_eq!(Relay::Stopped.new_turn(), Relay::Watching);
        assert_eq!(Relay::Kept.new_turn(), Relay::KeptTurn);
        assert_eq!(Relay::Kept.new_turn().new_turn(), Relay::Watching);
    }
}
