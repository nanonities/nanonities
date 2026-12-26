//! The queue of what the chats ask: which one is on screen, and what is open of it.

use super::Home;
use super::input::Action;
use crate::app::fallback::{Choice, Offer};
use crate::app::target::Target;
use crate::domain::clock::Timestamp;
use crate::domain::nitty::NittyId;
use crate::harness::driver::{self, Ask};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// An ask on screen for less than this takes no answer: the key was meant
/// for the one before it. A starting value.
pub(super) const SEEN: Duration = Duration::from_millis(400);

const TOO_SOON: &str = "this just came up: read it, then press again";

/// One ask among all chats': the chat, the ask's id, and when it came.
pub(super) type Key = (NittyId, String, Option<Timestamp>);

pub(super) fn key_of(chat: NittyId, a: &Ask) -> Key {
    (chat, a.id.clone(), a.at)
}
impl Home {
    /// What every chat asks and nobody answered yet, the oldest first.
    pub(super) fn queue(&self) -> Vec<(NittyId, &Ask)> {
        let all = self.known.iter().flat_map(|(id, k)| k.asks().iter().map(|a| (*id, a)));
        let mut all: Vec<_> = all.filter(|(id, a)| !self.answered.contains(&key_of(*id, a))).collect();
        all.sort_by_key(|(id, a)| (a.at, *id));
        all
    }

    /// The ask on screen, and its chat.
    pub(super) fn ask(&self) -> Option<(NittyId, &Ask)> {
        let all = self.queue();
        let picked = self
            .picked
            .as_ref()
            .and_then(|p| all.iter().find(|(id, a)| key_of(*id, a) == *p));
        picked.or(all.first()).copied()
    }

    /// The permission on screen.
    pub(super) fn permission(&self) -> Option<(NittyId, &Ask)> {
        self.ask().filter(|(_, a)| a.questions.is_empty())
    }

    /// The question whether to switch to the other harness; it comes after all that
    /// the chats ask.
    pub(super) fn switch(&self) -> Option<&Offer> {
        self.offer
            .as_ref()
            .filter(|_| !self.switching && self.ask().is_none())
            .map(|o| &o.0)
    }

    /// The answer to it, if it was on screen long enough to be read.
    pub(super) fn choose(&mut self, choice: Choice, now: Instant) -> Action {
        self.sync(now);
        let Some(offer) = self.switch() else {
            return Action::None;
        };
        if choice == Choice::Yes && !offer.installed {
            self.status = format!("{} is not installed", offer.from.other());
            return Action::None;
        }
        let Some((offer, _)) = self
            .offer
            .take_if(|(_, since)| now.saturating_duration_since(*since) >= SEEN)
        else {
            self.status = TOO_SOON.into();
            return Action::None;
        };
        self.status.clear();
        Action::Fallback(offer, choice)
    }

    /// Takes note of what is asked now, on screen from `now` if it is new.
    pub(super) fn sync(&mut self, now: Instant) {
        let there: BTreeSet<Key> = self
            .known
            .iter()
            .flat_map(|(id, k)| k.asks().iter().map(|a| key_of(*id, a)))
            .collect();
        self.answered.retain(|k| there.contains(k));
        self.picked = self
            .picked
            .take()
            .filter(|k| there.contains(k) && !self.answered.contains(k));
        let key = self.ask().map(|(id, a)| key_of(id, a));
        if self.asked.as_ref().map(|a| &a.0) != key.as_ref() {
            self.asked = key.map(|k| (k, now, Vec::new()));
        }
        // Behind an ask it is not on screen.
        if self.asked.is_some()
            && let Some((_, since)) = &mut self.offer
        {
            *since = now;
        }
        if self.queue().len() < 2 {
            self.list = None;
        }
    }

    /// The ask on screen, if it was there long enough to be read.
    pub(super) fn current(&mut self, now: Instant) -> Option<Key> {
        self.sync(now);
        let (key, since, _) = self.asked.as_ref()?;
        if now.saturating_duration_since(*since) < SEEN {
            self.status = TOO_SOON.into();
            return None;
        }
        Some(key.clone())
    }

    /// Puts what this chat asks, or another one of its conversation, before
    /// the rest: the user went there.
    pub(super) fn pick(&mut self, chat: NittyId) {
        let all = self.queue();
        let near = all
            .iter()
            .find(|(id, _)| *id == chat)
            .or_else(|| all.iter().find(|(id, _)| self.app.flows.together(*id, chat)));
        if let Some(key) = near.map(|(id, a)| key_of(*id, a)) {
            self.picked = Some(key);
            self.sync(Instant::now());
        }
    }

    /// Whether the full text of the permission on screen is open. It closes
    /// with its ask.
    pub(super) fn reading(&self) -> bool {
        self.permission()
            .is_some_and(|(id, a)| self.full.as_ref().is_some_and(|f| f.0 == key_of(id, a)))
    }

    /// Whether something else is in the timeline's place.
    pub(super) fn covered(&self) -> bool {
        self.menu.is_some() || self.list.is_some() || self.reading()
    }

    pub(super) fn toggle_full(&mut self) {
        let key = self
            .permission()
            .filter(|(_, a)| !a.detail.trim().is_empty())
            .map(|(id, a)| key_of(id, a));
        self.full = if self.reading() && self.list.is_none() {
            None
        } else {
            key.map(|k| (k, 0))
        };
        self.list = None;
    }

    pub(super) fn toggle_list(&mut self) {
        self.list = if self.list.is_none() && self.queue().len() > 1 {
            Some(0)
        } else {
            None
        };
    }

    /// The ask is answered: the next one comes up, and starts anew.
    pub(super) fn settle(&mut self, key: Key, now: Instant) {
        self.answered.insert(key);
        self.status.clear();
        self.sync(now);
    }

    /// The question on screen, of an ask that has some.
    pub(super) fn question(&self) -> Option<&driver::Question> {
        self.ask()?.1.questions.get(self.asked.as_ref()?.2.len())
    }

    /// The chat whose question the next typed line answers: the input's own.
    /// Or that of the chat that was chosen, further up in its conversation.
    /// The input's title says so.
    pub(super) fn typing(&self) -> Option<NittyId> {
        let (id, _) = self.ask().filter(|_| self.question().is_some())?;
        (self.destination() == Target::Chat(id) || self.target == Some(Target::Chat(id))).then_some(id)
    }
}

/// The kinds a lasting yes approves: only the new ones, if any is.
pub(super) fn offered(a: &Ask) -> &[String] {
    if a.new_kinds.is_empty() { &a.kinds } else { &a.new_kinds }
}
