//! The conversations the user stopped at, to go back and forward through them.

/// A conversation, and the chat of it that was shown.
type Visit = (u32, u32);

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
    pub fn seen(&mut self, flow: u32, id: u32) {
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
    pub fn back(&mut self, now: Option<u32>) -> Option<u32> {
        let here = *self.all.get(self.at)?;
        if now != Some(here.0) {
            return Some(here.1);
        }
        self.at = self.at.checked_sub(1)?;
        Some(self.all[self.at].1)
    }

    pub fn forward(&mut self) -> Option<u32> {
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
        for id in [1, 2, 3] {
            v.seen(id, id);
        }
        assert_eq!(
            (v.back(Some(3)), v.back(Some(2)), v.back(Some(1))),
            (Some(2), Some(1), None)
        );
        assert_eq!((v.forward(), v.forward(), v.forward()), (Some(2), Some(3), None));
        // From a new prompt, or a chat only passed by.
        assert_eq!(
            (v.back(None), v.back(Some(9)), v.back(Some(3))),
            (Some(3), Some(3), Some(2))
        );
        // A cut goes on in the same conversation; another one forgets the rest.
        v.seen(2, 20);
        assert_eq!(v.forward(), Some(3));
        assert_eq!(v.back(Some(3)), Some(20));
        v.seen(4, 4);
        assert_eq!((v.forward(), v.back(Some(4))), (None, Some(20)));
    }
}
