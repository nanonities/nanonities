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

/// What the user wrote to start a chat: its seed, without the header a
/// subject cut or a split puts before the line.
pub fn prompt_of(n: &Nitty) -> &str {
    if n.seed.starts_with("New subject, from nitty ")
        && let Some((_, line)) = n.seed.split_once("\n\n")
    {
        return line;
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
        let a = store.create(None, "t", "New subject, from nitty 1 \"x\".\nParent: /p\n\nthe line\n\nand more").unwrap();
        assert_eq!(prompt_of(&a), "the line\n\nand more");
        let b = store.create(None, "t", "a prompt\n\nin two parts").unwrap();
        assert_eq!(prompt_of(&b), "a prompt\n\nin two parts");
    }

    #[test]
    fn wraps_at_spaces() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("abcdefgh\nx", 3), ["abc", "def", "gh", "x"]);
        assert_eq!(wrap("", 3), [""]);
    }
}
