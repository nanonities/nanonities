//! The kind of a chat: what it is for (Closing points 14 to 18). It selects
//! the instructions the chat gets, in layers: rules true in any project are
//! in the binary, a project's own in `nanonities/kinds/<kind>.md`, which is
//! optional, and the task in the seed. n8s ships `talk` and `task`; a
//! project adds a kind by adding its file.

use std::path::{Path, PathBuf};

/// A chat the user starts.
pub const TALK: &str = "talk";
/// A chat started to build something.
pub const TASK: &str = "task";

/// A project's kind files, from its root.
pub const DIR: &str = "nanonities/kinds";

/// For the front matter of a chat from before kinds.
pub(crate) fn talk() -> String {
    TALK.to_string()
}

pub(crate) fn is_talk(kind: &String) -> bool {
    kind == TALK
}

/// The fixed text for the system prompt: the same for every chat of a kind,
/// at its start and at each resume. What all kinds share comes first.
/// With `feedback`, the chat may offer to draft an issue about n8s.
pub fn instructions(kind: &str, feedback: bool) -> &'static str {
    macro_rules! text {
        ($($file:literal),*) => { concat!(include_str!("protocol.md"), $("\n", include_str!($file)),*) };
    }
    match (kind == TALK, feedback) {
        (true, false) => text!("protocol-talk.md"),
        (true, true) => text!("protocol-talk.md", "protocol-feedback.md"),
        (false, false) => text!("protocol-task.md"),
        (false, true) => text!("protocol-task.md", "protocol-feedback.md"),
    }
}

pub(crate) fn file(kind: &str) -> PathBuf {
    Path::new(DIR).join(format!("{kind}.md"))
}

/// The files a chat of this kind gets, from the project's root, whether they
/// exist or not.
pub fn files(kind: &str) -> Vec<PathBuf> {
    match kind {
        TALK | TASK => vec![file(kind)],
        own => vec![file(TASK), file(own)],
    }
}

/// Only plain names: a kind becomes a path.
pub(crate) fn is_plain(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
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
        let (talk, task) = (instructions(TALK, false), instructions(TASK, false));
        assert!(talk.contains("Shall I build it") && !task.contains("Shall I build it"));
        assert_eq!(instructions("docs", false), task);
        for (kind, off) in [(TALK, talk), (TASK, task)] {
            assert!(!off.contains("feedback.md"));
            assert_eq!(
                instructions(kind, true),
                format!("{off}\n{}", include_str!("protocol-feedback.md"))
            );
        }
        assert!(talk.starts_with(include_str!("protocol.md")) && task.starts_with(include_str!("protocol.md")));
        assert_eq!(files(TALK), [PathBuf::from("nanonities/kinds/talk.md")]);
        assert_eq!(files(TASK), [PathBuf::from("nanonities/kinds/task.md")]);
        assert_eq!(
            files("docs"),
            [
                PathBuf::from("nanonities/kinds/task.md"),
                PathBuf::from("nanonities/kinds/docs.md")
            ]
        );
    }

    #[test]
    fn headings_have_their_lines_and_code_has_none() {
        assert_eq!(
            headings("# A\n\ntext\n```\n# no\n```\n#no\n### B \n"),
            [(1, "# A"), (8, "### B")]
        );
    }
}
