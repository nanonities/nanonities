//! A new chat that was placed before all its scores were there: the line was
//! not held up for them. What was asked is kept in the chat's folder, and the
//! same rule places it when the scores have come (`regroup.rs`), so that a
//! busy computer does not change where a chat ends up.

use crate::app::alike::{Chats, Question, Scored};
use crate::domain::classify;
use crate::domain::config::ShiftCfg;
use crate::domain::nitty::{Nitty, NittyId};
use crate::store;
use serde::{Deserialize, Serialize};
use std::fs;

const FILE: &str = "late-place";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Late {
    line: String,
    /// The chat it was typed in.
    from: NittyId,
    /// What it was compared to there.
    home: Vec<String>,
    /// Where it was put meanwhile.
    pub parent: Option<NittyId>,
}

/// The place of a new subject.
#[derive(Debug, Clone, Default)]
pub struct Place {
    pub parent: Option<NittyId>,
    /// When not all scores were there.
    pub late: Option<Late>,
}

impl Late {
    pub fn new(line: &str, from: NittyId, home: Vec<String>, parent: Option<NittyId>) -> Late {
        Late {
            line: line.to_string(),
            from,
            home,
            parent,
        }
    }

    pub fn line(&self) -> &str {
        &self.line
    }

    pub fn keep(&self, n: &Nitty) -> anyhow::Result<()> {
        Ok(store::replace(&n.file(FILE), &serde_json::to_string(self)?)?)
    }

    /// Of a chat that still waits for its place.
    pub fn of(n: &Nitty) -> Option<Late> {
        serde_json::from_str(&fs::read_to_string(n.file(FILE)).ok()?).ok()
    }

    /// `n` has its place now.
    pub fn done(n: &Nitty) {
        let _ = fs::remove_file(n.file(FILE));
    }

    /// Asked again for chat `id`: only chats that were there before it count.
    pub fn question(&self, id: NittyId, chats: &Chats) -> Question {
        chats.question(self.from, &self.line, self.home.clone(), |c| c < id)
    }

    /// Its parent, by the rule for a new line.
    pub fn place(&self, scored: &Scored, cfg: &ShiftCfg) -> Option<NittyId> {
        place(self.from, scored, cfg)
    }
}

/// Where a line typed in `from` goes: under it, under the chat most like it,
/// or to the top.
pub fn place(from: NittyId, scored: &Scored, cfg: &ShiftCfg) -> Option<NittyId> {
    if scored.leaves(false, cfg) {
        classify::place(&scored.others, cfg.place_above())
    } else {
        Some(from)
    }
}
