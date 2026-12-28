//! The agent CLIs n8s can launch. What each one takes and writes is in the
//! `harness` layer.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "&'static str")]
pub enum Harness {
    /// Used when no layer of the configuration names one.
    #[default]
    Pi,
    Claude,
    Codex,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UnknownHarness {
    #[error("no adapter for harness `{0}` yet")]
    NoAdapter(String),
    #[error("unknown harness `{0}`; known: pi, claude, codex")]
    Unknown(String),
}

impl Harness {
    pub const fn name(self) -> &'static str {
        match self {
            Harness::Pi => "pi",
            Harness::Claude => "claude",
            Harness::Codex => "codex",
        }
    }

    /// The one a new prompt offers after this one: a key goes round them all.
    pub const fn next(self) -> Harness {
        match self {
            Harness::Pi => Harness::Claude,
            Harness::Claude => Harness::Codex,
            Harness::Codex => Harness::Pi,
        }
    }

    /// One key press further from the harness a new prompt has now (`on`, none:
    /// the configured `default`). None again once it is back at the default.
    pub fn step(on: Option<Harness>, default: Harness) -> Option<Harness> {
        Some(on.unwrap_or(default).next()).filter(|h| *h != default)
    }

    /// The one that goes on when this one is at its limit, unless the
    /// configuration names another.
    pub const fn other(self) -> Harness {
        match self {
            Harness::Pi | Harness::Codex => Harness::Claude,
            Harness::Claude => Harness::Pi,
        }
    }
}

impl fmt::Display for Harness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.name())
    }
}

impl FromStr for Harness {
    type Err = UnknownHarness;

    fn from_str(name: &str) -> Result<Harness, UnknownHarness> {
        match name {
            "pi" => Ok(Harness::Pi),
            "claude" => Ok(Harness::Claude),
            "codex" => Ok(Harness::Codex),
            "grok" | "cursor" => Err(UnknownHarness::NoAdapter(name.into())),
            _ => Err(UnknownHarness::Unknown(name.into())),
        }
    }
}

impl TryFrom<String> for Harness {
    type Error = UnknownHarness;

    fn try_from(name: String) -> Result<Harness, UnknownHarness> {
        name.parse()
    }
}

impl From<Harness> for &'static str {
    fn from(h: Harness) -> &'static str {
        h.name()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_goes_round_the_harnesses_and_back_to_the_default() {
        for default in [Harness::Pi, Harness::Claude, Harness::Codex] {
            let one = Harness::step(None, default);
            let two = Harness::step(one, default);
            assert_eq!((one, two), (Some(default.next()), Some(default.next().next())));
            assert_eq!(Harness::step(two, default), None);
        }
    }

    #[test]
    fn a_name_is_parsed_once_and_written_back() {
        for h in [Harness::Pi, Harness::Claude, Harness::Codex] {
            assert_eq!(h.to_string().parse(), Ok(h));
            assert_ne!(h.other(), h);
            assert_ne!(h.next(), h);
            assert_eq!(h.next().next().next(), h);
        }
        let message = |name: &str| name.parse::<Harness>().unwrap_err().to_string();
        assert_eq!(message("grok"), "no adapter for harness `grok` yet");
        assert_eq!(message("vim"), "unknown harness `vim`; known: pi, claude, codex");
    }
}
