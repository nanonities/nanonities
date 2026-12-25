//! `nitty.md` as text: TOML front matter between `+++` lines, then the seed.

use crate::domain::clock::Timestamp;
use crate::domain::harness::Harness;
use crate::domain::kind::Kind;
use crate::domain::nitty::NittyId;
use crate::domain::nitty::{Lifecycle, Nitty, Proposal, Session, SessionId, State};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Why a `nitty.md` is not one.
#[derive(Debug, thiserror::Error)]
pub enum BadRecord {
    #[error("no front matter")]
    NoFront,
    #[error("front matter not closed")]
    NotClosed,
    #[error(transparent)]
    Toml(#[from] toml::de::Error),
    #[error("state `{}` needs `{key}`", .state.name())]
    Missing { state: State, key: &'static str },
    #[error("state `proposed` cannot have a `session`")]
    ProposedWithSession,
}

/// The id and the parent are not stored: they are the folder's name and its
/// parent folder.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Front {
    title: String,
    state: State,
    created: Timestamp,
    /// Not written for a talk, as before kinds.
    #[serde(default, skip_serializing_if = "Kind::is_talk")]
    kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    harness: Option<Harness>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    llm: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<NittyId>,
    /// Earlier versions wrote it; it means nothing any more.
    #[serde(default, rename = "apart", skip_serializing)]
    _apart: bool,
}

pub(super) fn render(n: &Nitty) -> Result<String, toml::ser::Error> {
    let front = toml::to_string(&Front {
        title: n.title.clone(),
        state: n.state(),
        created: n.created,
        kind: n.kind.clone(),
        harness: n.harness(),
        llm: n.llm().map(String::from),
        session: n.session().map(|s| s.id.clone()),
        from: n.from,
        _apart: false,
    })?;
    Ok(format!("+++\n{front}+++\n\n{}\n", n.seed.trim()))
}

pub(super) fn parse(text: &str, id: NittyId, ancestors: Vec<NittyId>, dir: PathBuf) -> Result<Nitty, BadRecord> {
    let rest = text.strip_prefix("+++\n").ok_or(BadRecord::NoFront)?;
    let (front, seed) = rest.split_once("\n+++\n").ok_or(BadRecord::NotClosed)?;
    let front: Front = toml::from_str(front)?;
    let lifecycle = lifecycle(front.state, front.session, front.harness, front.llm)?;
    Ok(Nitty {
        id,
        ancestors,
        title: front.title,
        created: front.created,
        kind: front.kind,
        from: front.from,
        lifecycle,
        seed: seed.trim().to_string(),
        dir,
    })
}

fn lifecycle(
    state: State,
    session: Option<SessionId>,
    harness: Option<Harness>,
    llm: Option<String>,
) -> Result<Lifecycle, BadRecord> {
    if state == State::Proposed {
        return match session {
            None => Ok(Lifecycle::Proposed(Proposal { harness, llm })),
            Some(_) => Err(BadRecord::ProposedWithSession),
        };
    }
    let missing = |key| BadRecord::Missing { state, key };
    let session = Session {
        id: session.ok_or_else(|| missing("session"))?,
        harness: harness.ok_or_else(|| missing("harness"))?,
        llm,
    };
    Ok(match state {
        State::Closed => Lifecycle::Closed(session),
        State::Open | State::Proposed => Lifecycle::Open(session),
    })
}
