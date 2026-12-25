//! A chat's prompt: what the user wrote to start it, and how it wraps.
//! Also the file where the sidebar writes the selected chat's id.

use crate::nitty::{Nitty, Store};
use anyhow::Result;
use std::fs;
use std::path::PathBuf;

/// The selected nitty's id, under `.nanonities/`.
pub const SELECTED: &str = "selected";

pub fn selected_path(store: &Store) -> PathBuf {
    store.dir().join(SELECTED)
}

/// Tells the other panes which nitty is selected; writes only a change.
pub fn select(store: &Store, id: Option<u32>) -> Result<()> {
    let text = id.map(|i| i.to_string()).unwrap_or_default();
    let path = selected_path(store);
    if fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
        fs::write(&path, text)?;
    }
    Ok(())
}

/// In the seed of a chat that takes over after a handoff: the user's line
/// follows.
pub const LINE: &str = "The user's line:";
/// In the seed of a build: the task follows.
pub const BUILD: &str = "Build this now:";
/// In the seed of a chat that goes on with a turn's work after a relay: what
/// is left follows.
pub const REST: &str = "Go on with it now. What is left:";

/// What the user wrote to start a chat: its seed, without the header a
/// subject cut or a split puts before the line, and without the handoff or
/// the return before it, which the conversation above already has.
pub fn prompt_of(n: &Nitty) -> &str {
    if n.seed.starts_with("New subject, from nitty ")
        && let Some((_, line)) = n.seed.split_once("\n\n")
    {
        return line;
    }
    let after = |mark: &str| n.seed.split_once(&format!("\n\n{mark}\n\n")).map(|(_, rest)| rest);
    if n.seed.starts_with("Continues nitty ")
        && let Some(line) = after(LINE).or_else(|| after(REST))
    {
        return line;
    }
    if n.seed.starts_with("The user said yes to building what nitty ")
        && let Some(task) = after(BUILD)
    {
        return task;
    }
    if let Some(line) = n.seed.strip_prefix(crate::split::NOTE) {
        return line.trim_start();
    }
    &n.seed
}

/// `text` in lines of at most `width` characters, broken at spaces where
/// there is one.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for line in text.split('\n') {
        let mut rest: Vec<char> = line.replace('\t', "    ").chars().collect();
        while rest.len() > width {
            let (end, next) = match rest[..=width].iter().rposition(|c| *c == ' ') {
                Some(i) if i > 0 => (i, i + 1),
                _ => (width, width),
            };
            out.push(rest[..end].iter().collect());
            rest.drain(..next);
        }
        out.push(rest.into_iter().collect());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompt_is_the_users_line() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let a = store
            .create(
                None,
                "t",
                "New subject, from nitty 1 \"x\".\nParent: /p\n\nthe line\n\nand more",
            )
            .unwrap();
        assert_eq!(prompt_of(&a), "the line\n\nand more");
        let b = store.create(None, "t", "a prompt\n\nin two parts").unwrap();
        assert_eq!(prompt_of(&b), "a prompt\n\nin two parts");
        let c = store
            .create(
                None,
                "t",
                &format!(
                    "Continues nitty 1 \"x\", whose context went over budget. Its handoff:\n\n- a\n\n{LINE}\n\ngo on"
                ),
            )
            .unwrap();
        assert_eq!(prompt_of(&c), "go on");
        let d = store.create(None, "t", &format!("The user said yes to building what nitty 1 \"x\" settled. Its return:\n\n- a\n\n{BUILD}\n\nthe thing")).unwrap();
        assert_eq!(prompt_of(&d), "the thing");
    }

    #[test]
    fn wraps_at_spaces() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("abcdefgh\nx", 3), ["abc", "def", "gh", "x"]);
        assert_eq!(wrap("", 3), [""]);
    }
}
