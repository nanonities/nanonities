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

use crate::domain::clock::Timestamp;
use crate::domain::harness::Harness;
use crate::domain::kind::Kind;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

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

/// The name of a [`Lifecycle`] state, where what it holds does not matter.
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

/// A nitty's id, a sequence number for the whole project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NittyId(pub u32);

impl fmt::Display for NittyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for NittyId {
    type Err = std::num::ParseIntError;

    fn from_str(id: &str) -> Result<NittyId, Self::Err> {
        id.parse().map(NittyId)
    }
}

/// The id of one conversation of a harness; never empty.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SessionId(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a session id cannot be empty")]
pub struct EmptySessionId;

impl SessionId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for SessionId {
    type Error = EmptySessionId;

    fn try_from(id: String) -> Result<SessionId, EmptySessionId> {
        if id.trim().is_empty() {
            Err(EmptySessionId)
        } else {
            Ok(SessionId(id))
        }
    }
}

impl FromStr for SessionId {
    type Err = EmptySessionId;

    fn from_str(id: &str) -> Result<SessionId, EmptySessionId> {
        id.to_string().try_into()
    }
}

impl From<uuid::Uuid> for SessionId {
    fn from(id: uuid::Uuid) -> SessionId {
        SessionId(id.to_string())
    }
}

impl From<SessionId> for String {
    fn from(id: SessionId) -> String {
        id.0
    }
}

/// What a chat without a session may have pinned for when it starts.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub harness: Option<Harness>,
    pub llm: Option<String>,
}

/// A chat's session: it belongs to one harness, from its start on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: SessionId,
    pub harness: Harness,
    /// Unset, the harness chose its own model.
    pub llm: Option<String>,
}

impl Session {
    /// One on the harness's own model.
    pub fn on(harness: Harness, id: SessionId) -> Session {
        Session { id, harness, llm: None }
    }
}

/// Where a chat is in its life, with what it has there. It moves on with
/// [`Nitty::start`], [`Nitty::close`] and [`Nitty::reopen`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lifecycle {
    Proposed(Proposal),
    Open(Session),
    Closed(Session),
}

/// A move that the chat's state does not allow.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WrongState {
    #[error("nitty {0} already has a session")]
    Started(NittyId),
    #[error("nitty {0} is not open")]
    NotOpen(NittyId),
    #[error("nitty {0} is not closed")]
    NotClosed(NittyId),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Nitty {
    pub id: NittyId,
    /// Ids from the top chat down to the parent; empty for a top chat.
    pub ancestors: Vec<NittyId>,
    pub title: String,
    pub created: Timestamp,
    /// What the chat is for.
    pub kind: Kind,
    /// The chat its line was typed in, which is often not its parent; none
    /// for a new prompt. Read it with [`crate::store::flow::from`].
    pub from: Option<NittyId>,
    pub lifecycle: Lifecycle,
    pub seed: String,
    /// The nitty's folder.
    pub dir: PathBuf,
}

impl Nitty {
    pub fn level(&self) -> usize {
        self.ancestors.len() + 1
    }

    pub fn parent(&self) -> Option<NittyId> {
        self.ancestors.last().copied()
    }

    pub fn state(&self) -> State {
        match self.lifecycle {
            Lifecycle::Proposed(_) => State::Proposed,
            Lifecycle::Open(_) => State::Open,
            Lifecycle::Closed(_) => State::Closed,
        }
    }

    pub fn session(&self) -> Option<&Session> {
        match &self.lifecycle {
            Lifecycle::Proposed(_) => None,
            Lifecycle::Open(s) | Lifecycle::Closed(s) => Some(s),
        }
    }

    /// The session's harness, or the one a proposal has pinned.
    pub fn harness(&self) -> Option<Harness> {
        match &self.lifecycle {
            Lifecycle::Proposed(p) => p.harness,
            Lifecycle::Open(s) | Lifecycle::Closed(s) => Some(s.harness),
        }
    }

    /// The model asked for, of the session or pinned by a proposal.
    pub fn llm(&self) -> Option<&str> {
        match &self.lifecycle {
            Lifecycle::Proposed(p) => p.llm.as_deref(),
            Lifecycle::Open(s) | Lifecycle::Closed(s) => s.llm.as_deref(),
        }
    }

    /// A proposal gets its session.
    pub fn start(self, session: Session) -> Result<Nitty, WrongState> {
        match self.lifecycle {
            Lifecycle::Proposed(_) => Ok(Nitty {
                lifecycle: Lifecycle::Open(session),
                ..self
            }),
            Lifecycle::Open(_) | Lifecycle::Closed(_) => Err(WrongState::Started(self.id)),
        }
    }

    pub fn close(self) -> Result<Nitty, WrongState> {
        match self.lifecycle {
            Lifecycle::Open(session) => Ok(Nitty {
                lifecycle: Lifecycle::Closed(session),
                ..self
            }),
            Lifecycle::Proposed(_) | Lifecycle::Closed(_) => Err(WrongState::NotOpen(self.id)),
        }
    }

    /// The same session goes on.
    pub fn reopen(self) -> Result<Nitty, WrongState> {
        match self.lifecycle {
            Lifecycle::Closed(session) => Ok(Nitty {
                lifecycle: Lifecycle::Open(session),
                ..self
            }),
            Lifecycle::Proposed(_) | Lifecycle::Open(_) => Err(WrongState::NotClosed(self.id)),
        }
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
