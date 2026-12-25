//! Nitties and the names of their files; `store.rs` reads and writes them.
//!
//! One folder per nitty, nested as the tree: `.nanonities/nitties/1/4/9/`.
//! A folder is named by the nitty's id, a sequence number for the whole
//! project; its depth is the level, with no limit: 1 a chat, 2 and
//! deeper a reply. `n8s move` leaves a link at the old place. Each folder holds:
//! - `nitty.md`: TOML front matter between `+++` lines, then the seed;
//! - `AGENTS.md`: the summary for everything below, written by sessions;
//! - `return.md`: written by n8s when the nitty closes (`closing.rs`), or
//!   by the session when the user asks for it;
//! - `conversation.md`: what was said here, written when a chat comes out of
//!   this one (`conversation.rs`);
//! - `log.md`: only appended to: the seed, the events, every return.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const DIR: &str = ".nanonities";
pub const NITTY: &str = "nitty.md";
pub const AGENTS: &str = "AGENTS.md";
pub const RETURN: &str = "return.md";
pub const LOG: &str = "log.md";
/// When the user last wrote in the nitty, in milliseconds since the epoch.
pub const WROTE: &str = "wrote";
/// When the nitty was created, as [`WROTE`]: `created` is in whole seconds.
pub const BORN: &str = "born";
/// When the user last opened the chat, as [`WROTE`].
pub const OPENED: &str = "opened";
/// Present once the session's turn ended, until the user writes. Empty when
/// a turn ended; [`RESUMED`] when a session was resumed with nothing to do.
pub const WAITING: &str = "waiting";
pub const RESUMED: &str = "resumed";
/// Written when claude, in its own screen, asks the user in the middle of a
/// turn: a permission, or a question. Its screen tells when that is over.
pub const ASKING: &str = "asking";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// A title and a seed, no session yet.
    Proposed,
    /// Has a session.
    Open,
    /// Closed, with or without a return. Writing in it reopens it.
    Closed,
}

impl State {
    pub fn mark(self) -> &'static str {
        match self {
            State::Proposed => "·",
            State::Open => "▶",
            State::Closed => "✓",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            State::Proposed => "proposed",
            State::Open => "open",
            State::Closed => "closed",
        }
    }
}

/// The front matter of `nitty.md`. The id and the parent are not stored:
/// they are the folder's name and its parent folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Meta {
    pub title: String,
    pub state: State,
    pub created: String,
    /// What the chat is for (`kind.rs`); not written for a talk.
    #[serde(
        default = "crate::domain::kind::talk",
        skip_serializing_if = "crate::domain::kind::is_talk"
    )]
    pub kind: String,
    /// Pinned when the session starts: a session belongs to one harness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm: Option<String>,
    /// The session id, set when the nitty is first opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The chat its line was typed in, which is often not its parent; none
    /// for a new prompt. Read it with [`crate::store::flow::from`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<u32>,
    /// Not used any more: it started a conversation of its own. Kept so that
    /// the files that have it can be read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub apart: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Nitty {
    pub id: u32,
    /// Ids from the top chat down to the parent; empty for a top chat.
    pub ancestors: Vec<u32>,
    pub meta: Meta,
    pub seed: String,
    /// The nitty's folder.
    pub dir: PathBuf,
}

impl Nitty {
    pub fn level(&self) -> usize {
        self.ancestors.len() + 1
    }

    pub fn parent(&self) -> Option<u32> {
        self.ancestors.last().copied()
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
}

/// A session's first message from its seed on; any other line as it is.
pub fn without_header(text: &str) -> &str {
    match text.split_once("\n\n") {
        Some((_, rest)) if text.starts_with("[nanonities] nitty ") => rest,
        _ => text,
    }
}
