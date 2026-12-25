//! The kind of a chat: what it is for (Closing points 14 to 18). It selects
//! the instructions the chat gets, in layers: rules true in any project are
//! in the binary, a project's own in `nanonities/kinds/<kind>.md`, which is
//! optional, and the task in the seed. n8s ships `talk` and `task`; a
//! project adds a kind by adding its file.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Kind {
    /// A chat the user starts.
    #[default]
    Talk,
    /// A chat started to build something.
    Task,
    /// One the project added.
    Own(OwnKind),
}

/// The name of a project's kind: plain, since it becomes a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnKind(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{0}` cannot be a kind: only letters, digits and `-`")]
pub struct BadKind(String);

impl Kind {
    pub fn name(&self) -> &str {
        match self {
            Kind::Talk => "talk",
            Kind::Task => "task",
            Kind::Own(OwnKind(name)) => name,
        }
    }

    pub fn is_talk(&self) -> bool {
        *self == Kind::Talk
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Kind {
    type Err = BadKind;

    fn from_str(name: &str) -> Result<Kind, BadKind> {
        let plain = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        match name {
            "talk" => Ok(Kind::Talk),
            "task" => Ok(Kind::Task),
            own if plain => Ok(Kind::Own(OwnKind(own.to_string()))),
            _ => Err(BadKind(name.to_string())),
        }
    }
}

impl TryFrom<String> for Kind {
    type Error = BadKind;

    fn try_from(name: String) -> Result<Kind, BadKind> {
        name.parse()
    }
}

impl From<Kind> for String {
    fn from(kind: Kind) -> String {
        kind.to_string()
    }
}

/// A project's kind files, from its root.
pub const DIR: &str = "nanonities/kinds";

/// The fixed text for the system prompt: the same for every chat of a kind,
/// at its start and at each resume. What all kinds share comes first.
/// With `feedback`, the chat may offer to draft an issue about n8s.
pub fn instructions(kind: &Kind, feedback: bool) -> &'static str {
    macro_rules! text {
        ($($file:literal),*) => { concat!(include_str!("protocol.md"), $("\n", include_str!($file)),*) };
    }
    match (kind.is_talk(), feedback) {
        (true, false) => text!("protocol-talk.md"),
        (true, true) => text!("protocol-talk.md", "protocol-feedback.md"),
        (false, false) => text!("protocol-task.md"),
        (false, true) => text!("protocol-task.md", "protocol-feedback.md"),
    }
}

pub(crate) fn file(kind: &Kind) -> PathBuf {
    Path::new(DIR).join(format!("{kind}.md"))
}

/// The files a chat of this kind gets, from the project's root, whether they
/// exist or not.
pub fn files(kind: &Kind) -> Vec<PathBuf> {
    match kind {
        Kind::Talk | Kind::Task => vec![file(kind)],
        Kind::Own(_) => vec![file(&Kind::Task), file(kind)],
    }
}

/// A Markdown file's headings, each with its line number.
pub fn headings(text: &str) -> Vec<(usize, &str)> {
    let mut fenced = false;
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        fenced ^= line.trim_start().starts_with("```");
        let marks = line.len() - line.trim_start_matches('#').len();
        if !fenced && (1..=6).contains(&marks) && line[marks..].starts_with(' ') {
            out.push((i + 1, line.trim_end()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_selects_the_instructions_and_the_files() {
        let docs: Kind = "docs".parse().unwrap();
        let (talk, task) = (instructions(&Kind::Talk, false), instructions(&Kind::Task, false));
        assert!(talk.contains("Shall I build it") && !task.contains("Shall I build it"));
        assert_eq!(instructions(&docs, false), task);
        for (kind, off) in [(&Kind::Talk, talk), (&Kind::Task, task)] {
            assert!(!off.contains("feedback.md"));
            assert_eq!(
                instructions(kind, true),
                format!("{off}\n{}", include_str!("protocol-feedback.md"))
            );
        }
        assert!(talk.starts_with(include_str!("protocol.md")) && task.starts_with(include_str!("protocol.md")));
        assert_eq!(files(&Kind::Talk), [PathBuf::from("nanonities/kinds/talk.md")]);
        assert_eq!(files(&Kind::Task), [PathBuf::from("nanonities/kinds/task.md")]);
        assert_eq!(
            files(&docs),
            [
                PathBuf::from("nanonities/kinds/task.md"),
                PathBuf::from("nanonities/kinds/docs.md")
            ]
        );
    }

    #[test]
    fn a_name_that_is_no_file_name_is_no_kind() {
        for name in ["talk", "task", "docs", "to-do2"] {
            assert_eq!(name.parse::<Kind>().unwrap().name(), name);
        }
        for name in ["", "../out", "a b", "a.md"] {
            assert!(name.parse::<Kind>().is_err(), "{name}");
        }
    }

    #[test]
    fn headings_have_their_lines_and_code_has_none() {
        assert_eq!(
            headings("# A\n\ntext\n```\n# no\n```\n#no\n### B \n"),
            [(1, "# A"), (8, "### B")]
        );
    }
}
