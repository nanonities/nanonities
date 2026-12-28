//! What n8s and a harness it drives without a terminal say to each other; each
//! harness has its own driver (`drive_claude.rs`, `drive_codex.rs`, `drive_pi.rs`).

use crate::domain::clock::Timestamp;
use crate::domain::limit::UsageLimit;
use crate::domain::nitty::SessionId;
use crate::domain::slash::Slash;
use crate::store::notice::Edit;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// One harness, headless: its flags, and its protocol as lines on stdin and
/// stdout. No I/O here. Every `Vec<String>` is lines for its stdin.
pub trait Driver {
    /// The headless command, from the one for its own screen without the
    /// first message. `known`: the session has a transcript already.
    fn argv(&self, argv: Vec<String>, known: bool) -> Vec<String>;
    /// Takes out of the command, just before it runs, what `argv` put there
    /// for the protocol.
    fn set_up(&mut self, _argv: &mut Vec<String>) {}
    /// Sent when the process has started. No line of the user goes before
    /// the driver has read an [`Event::Ready`].
    fn hello(&mut self) -> Vec<String>;
    /// The id of a new session, once, from a harness that chooses it itself.
    fn session(&mut self) -> Option<SessionId> {
        None
    }
    /// The files its tools edited since the last call, from a harness whose
    /// hooks do not tell n8s.
    fn edits(&mut self) -> Vec<(PathBuf, Edit)> {
        Vec::new()
    }
    /// n8s's own text for the session, sent with the next line that is no
    /// command. Only for a harness whose hooks do not add it.
    fn note(&mut self, _text: String) {}
    /// Why a line cannot go to the headless harness (a slash command that
    /// needs its own screen), told to the user.
    fn refuse(&self, line: &str) -> Option<String>;
    /// The slash commands it has, for the list in the input: once each time
    /// the harness told others.
    fn commands(&mut self) -> Option<Vec<Slash>> {
        None
    }
    /// A line of the user; never called while a turn runs.
    fn line(&mut self, text: &str) -> Vec<String>;
    /// Ends the running turn, not the session.
    fn interrupt(&mut self) -> Vec<String>;
    /// The user's answer to an ask.
    fn answer(&mut self, ask: &Ask, answer: &Answer) -> Vec<String>;
    /// Changes what it asks for (claude's permission mode), in the middle of
    /// a turn too. Nothing for a harness without modes.
    fn mode(&mut self, _mode: &str) -> Vec<String> {
        Vec::new()
    }
    /// One line of its stdout: what happened, and what to send back at once.
    fn read(&mut self, line: &str) -> (Vec<Event>, Vec<String>);
}

/// `/name` of a slash command, not of a path. The same for every harness so
/// far; which ones run is for its driver to say.
pub fn command(line: &str) -> Option<&str> {
    let name = line.trim_start().strip_prefix('/')?.split_whitespace().next()?;
    name.chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':'))
        .then_some(name)
}

// Few at a time, and never kept.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// It takes lines now.
    Ready,
    /// A turn began: the last line has arrived, or the harness goes on by
    /// itself.
    Began,
    /// The last line did not get into the session, and why. It is kept,
    /// and sent again with the user's next one.
    Rejected(String),
    /// More of the text being written.
    Text(String),
    /// That text, whole: it replaces the pieces.
    Said(String),
    /// A tool call, folded to one line.
    Tool(String),
    /// A call with this id runs now, and its name as in `Tool`. Said twice
    /// for one call: the first time counts.
    Started(String, String),
    /// It has a result. How it went does not matter here.
    Finished(String),
    /// It waits for the user's answer.
    Ask(Ask),
    /// To be told to the user.
    Note(String),
    /// It cannot go on, and why: its process is of no use any more.
    Over(String),
    /// The jobs that run in the background now, all of them.
    Jobs(Vec<Job>),
    /// The ask with this id needs no answer any more.
    Unasked(String),
    Ended {
        /// The user cut it.
        interrupted: bool,
        error: Option<String>,
        /// The usage limit it failed on.
        limit: Option<UsageLimit>,
    },
}

/// A question the harness cannot go on without: a permission, or a question
/// of the model.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ask {
    pub id: String,
    /// One line: `Bash: Run the tests`.
    pub title: String,
    /// What the chat wants, in plain words: `run a command`, `edit /a/b`.
    /// Empty when only the title says it.
    #[serde(default)]
    pub wants: String,
    /// The model's own description, which nothing checks.
    #[serde(default)]
    pub about: String,
    /// What `wants` leaves out of the call, to be shown on one line; it may
    /// hold line breaks. Unused when `wants` is empty.
    #[serde(default)]
    pub short: String,
    /// All that would be done: the command, the edit, the plan.
    #[serde(default)]
    pub detail: String,
    /// The shell command it would run, if it is one.
    #[serde(default)]
    pub command: Option<String>,
    /// The command may be approved for good, if its text allows it.
    #[serde(default)]
    pub lasting: bool,
    /// A choice of the user's own, as a question is (a plan): never answered
    /// for them.
    #[serde(default)]
    pub personal: bool,
    /// The kinds of command a lasting approval would cover; it is not
    /// offered without. This and the next three are for `Approvals::mark`.
    #[serde(default)]
    pub kinds: Vec<String>,
    /// Those of them that were not approved yet when it came.
    #[serde(default)]
    pub new_kinds: Vec<String>,
    /// The part that cannot be approved for good, and why.
    #[serde(default)]
    pub no_kind: Option<String>,
    /// Why it is asked whatever was approved: `git push`.
    #[serde(default)]
    pub always_asked: Option<String>,
    /// When it came: the oldest is shown first.
    #[serde(default, with = "blank")]
    pub at: Option<Timestamp>,
    /// The model's questions. Empty for a permission.
    #[serde(default)]
    pub questions: Vec<Question>,
    /// The call that waits for the answer, if there is one.
    #[serde(default)]
    pub call: String,
    /// The driver's own data, given back to it with the answer.
    #[serde(default)]
    pub data: serde_json::Value,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub text: String,
    /// Each option: its label and what it means.
    #[serde(default)]
    pub options: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    /// This time only.
    Allow,
    Deny,
    /// One reply for each question.
    Replies(Vec<String>),
}

/// A job of the harness that goes on without a turn.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Job {
    /// What it does, on one line.
    pub name: String,
    /// When it started, in seconds since the epoch.
    pub since: u64,
    /// A shell command, not a subagent: the harness's own traffic is not its.
    #[serde(default)]
    pub shell: bool,
}

/// A tool call that runs now.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Call {
    pub id: String,
    /// As its line in the timeline: `Bash: Run the tests`.
    pub name: String,
    /// When it started, in seconds since the epoch.
    pub since: u64,
}

/// A time in the driver's state. None is the empty string there, which older
/// builds, whose processes may still run, write and expect.
pub(super) mod blank {
    use super::Timestamp;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(t: &Option<Timestamp>, s: S) -> Result<S::Ok, S::Error> {
        match t {
            Some(t) => s.collect_str(t),
            None => s.serialize_str(""),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Timestamp>, D::Error> {
        Ok(String::deserialize(d)?.parse().ok())
    }
}
