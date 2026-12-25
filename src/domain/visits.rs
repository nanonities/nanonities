//! The conversations the user stopped at, to go back and forward through them.

use crate::domain::nitty::NittyId;

/// A conversation, and the chat of it that was shown.
type Visit = (NittyId, NittyId);

/// How many are kept. A starting value.
const MOST: usize = 100;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Visits {
    all: Vec<Visit>,
    /// The one the user is at, or left for something that does not count.
    at: usize,
}

impl Visits {
    /// The user stopped at this one. What was ahead is forgotten.
    pub fn seen(&mut self, flow: NittyId, id: NittyId) {
        if let Some(v) = self.all.get_mut(self.at).filter(|v| v.0 == flow) {
            v.1 = id;
            return;
        }
        self.all.truncate(self.at + 1);
        self.all.push((flow, id));
        if self.all.len() > MOST {
            self.all.remove(0);
        }
        self.at = self.all.len() - 1;
    }

    /// The chat to show, from the conversation `now`. One that did not count,
    /// or a new prompt, goes back to the last that did.
    pub fn back(&mut self, now: Option<NittyId>) -> Option<NittyId> {
        let here = *self.all.get(self.at)?;
        if now != Some(here.0) {
            return Some(here.1);
        }
        self.at = self.at.checked_sub(1)?;
        Some(self.all[self.at].1)
    }

    pub fn forward(&mut self) -> Option<NittyId> {
        let next = self.all.get(self.at + 1)?;
        self.at += 1;
        Some(next.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_and_forward_walk_what_was_seen() {
        let mut v = Visits::default();
        assert_eq!((v.back(None), v.forward()), (None, None));
        for id in [1, 2, 3].map(NittyId) {
            v.seen(id, id);
        }
        assert_eq!(
            (
                v.back(Some(NittyId(3))),
                v.back(Some(NittyId(2))),
                v.back(Some(NittyId(1)))
            ),
            (Some(NittyId(2)), Some(NittyId(1)), None)
        );
        assert_eq!(
            (v.forward(), v.forward(), v.forward()),
            (Some(NittyId(2)), Some(NittyId(3)), None)
        );
        // From a new prompt, or a chat only passed by.
        assert_eq!(
            (v.back(None), v.back(Some(NittyId(9))), v.back(Some(NittyId(3)))),
            (Some(NittyId(3)), Some(NittyId(3)), Some(NittyId(2)))
        );
        // A cut goes on in the same conversation; another one forgets the rest.
        v.seen(NittyId(2), NittyId(20));
        assert_eq!(v.forward(), Some(NittyId(3)));
        assert_eq!(v.back(Some(NittyId(3))), Some(NittyId(20)));
        v.seen(NittyId(4), NittyId(4));
        assert_eq!((v.forward(), v.back(Some(NittyId(4)))), (None, Some(NittyId(20))));
    }
}
