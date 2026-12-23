//! The notice: a running session learns that a shared file changed.
//!
//! A nitty watches the project's `AGENTS.md`, its topic's
//! `nanonities/topics/<id>/AGENTS.md` and the `AGENTS.md` of each of its
//! ancestors (Shared knowledge points 5 and 7): never a sibling's, never
//! its own. `seen.json`, in the nitty's folder, holds the text of each
//! watched file as the session last saw it. When the user sends the next
//! line, the hook adds a note after it with the diff since then, and the
//! seen text moves on. Nothing is sent while the user is not writing, and
//! the note goes at the end of the context, so the cache stays valid.
//!
//! On reopen the same note travels with the resume message: the seen text
//! is kept while the nitty is closed.

use crate::nitty::{AGENTS, Nitty, Store};
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

/// The watched files' text as the session last saw it.
pub const SEEN: &str = "seen.json";
/// Every note starts with this, so a hook can tell it from the user's line.
pub const MARK: &str = "[n8s notice]";
/// Past this many changed lines in one file, the note names the changed
/// sections instead of showing the diff. A starting value, not measured.
pub const MAX_LINES: usize = 40;

/// The files nitty `n` watches, relative to the project's root, nearest to
/// the root first.
pub fn watched(store: &Store, n: &Nitty) -> Vec<PathBuf> {
    let mut out = vec![PathBuf::from(AGENTS)];
    out.extend(crate::topics::agents_of(store, n));
    let mut dir = store.nitties_dir().strip_prefix(&store.root).map(PathBuf::from).unwrap_or_default();
    for a in &n.ancestors {
        dir = dir.join(a.to_string());
        out.push(dir.join(AGENTS));
    }
    out
}

type Seen = BTreeMap<String, String>;

fn current(store: &Store, n: &Nitty) -> Seen {
    watched(store, n)
        .into_iter()
        .map(|p| {
            let text = fs::read_to_string(store.root.join(&p)).unwrap_or_default();
            (p.display().to_string(), text)
        })
        .collect()
}

fn load(n: &Nitty) -> Option<Seen> {
    let text = fs::read_to_string(n.file(SEEN)).ok()?;
    let seen: Seen = serde_json::from_str(&text).ok()?;
    // Sessions started when topics were called channels saw the old paths.
    let renamed = |p: String| match p.strip_prefix("nanonities/channels/") {
        Some(rest) => format!("nanonities/topics/{rest}"),
        None => p,
    };
    Some(seen.into_iter().map(|(p, t)| (renamed(p), t)).collect())
}

fn store_seen(n: &Nitty, seen: &Seen) -> Result<()> {
    let path = n.file(SEEN);
    fs::write(&path, serde_json::to_string(seen)?).with_context(|| format!("writing {}", path.display()))
}

/// Records what the session sees now: at its start, when the files are
/// read for the first time.
pub fn snapshot(store: &Store, n: &Nitty) -> Result<()> {
    store_seen(n, &current(store, n))
}

/// The note for the line about to be sent, if a watched file changed since
/// the session last saw it; the seen text moves on. A nitty that never
/// recorded what it saw (started before the notice existed) records it
/// now and gets no note.
pub fn take(store: &Store, n: &Nitty) -> Result<Option<String>> {
    let now = current(store, n);
    let Some(seen) = load(n) else {
        store_seen(n, &now)?;
        return Ok(None);
    };
    let mut parts = Vec::new();
    for (path, new) in &now {
        let old = seen.get(path).or_else(|| before_move(&seen, path)).map(String::as_str).unwrap_or("");
        if old != new {
            parts.push(file_note(path, old, new));
        }
    }
    if parts.is_empty() {
        return Ok(None);
    }
    store_seen(n, &now)?;
    Ok(Some(format!("{MARK} {}", parts.join("\n\n"))))
}

/// What the session saw of a chat's summary under the path it had before a
/// move: the same id, in another folder.
fn before_move<'a>(seen: &'a Seen, path: &str) -> Option<&'a String> {
    let nitties = format!("{}/nitties/", crate::nitty::DIR);
    let id = path.strip_prefix(&nitties)?.rsplit('/').nth(1)?;
    let end = format!("/{id}/{AGENTS}");
    seen.iter().find(|(p, _)| p.starts_with(&nitties) && p.ends_with(&end)).map(|(_, text)| text)
}

/// The user's own line, without a note the hook appended to it.
pub fn strip(line: &str) -> &str {
    match line.find(MARK) {
        Some(i) => line[..i].trim_end(),
        None => line,
    }
}

/// One file's part of the note: the diff, or the changed sections when the
/// diff is long.
pub fn file_note(path: &str, old: &str, new: &str) -> String {
    let old: Vec<&str> = old.lines().collect();
    let new: Vec<&str> = new.lines().collect();
    let ops = diff(&old, &new);
    let changed = ops.iter().filter(|o| !matches!(o, Op::Keep(..))).count();
    if changed > MAX_LINES {
        let mut sections: Vec<String> = Vec::new();
        for op in &ops {
            let s = match *op {
                Op::Keep(..) => continue,
                Op::Del(i) => section(&old, i),
                Op::Add(j) => section(&new, j),
            };
            if !sections.contains(&s) {
                sections.push(s);
            }
        }
        let list = sections.iter().map(|s| format!("\"{s}\"")).collect::<Vec<_>>().join(", ");
        return format!("`{path}` changed since your last message ({changed} lines): sections {list} changed; reread them.");
    }
    let mut out = format!("`{path}` changed since your last message:\n```diff\n");
    let mut last_section = None;
    for (k, op) in ops.iter().enumerate() {
        // One line of context on each side of a change.
        let near = |k: usize| ops.get(k).is_some_and(|o| !matches!(o, Op::Keep(..)));
        let line = match *op {
            Op::Keep(i, _) if near(k + 1) || (k > 0 && near(k - 1)) => format!(" {}", old[i]),
            Op::Keep(..) => continue,
            Op::Del(i) => format!("-{}", old[i]),
            Op::Add(j) => format!("+{}", new[j]),
        };
        let s = match *op {
            Op::Keep(_, j) | Op::Add(j) => section(&new, j),
            Op::Del(i) => section(&old, i),
        };
        if last_section.as_ref() != Some(&s) {
            out.push_str(&format!("@@ {s} @@\n"));
            last_section = Some(s);
        }
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str("```");
    out
}

/// The heading above line `i`, or "top" before the first one.
fn section(lines: &[&str], i: usize) -> String {
    lines[..=i.min(lines.len().saturating_sub(1))]
        .iter()
        .rev()
        .find(|l| l.starts_with('#'))
        .map(|l| l.trim_start_matches('#').trim().to_string())
        .unwrap_or_else(|| "top".to_string())
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Op {
    /// The same line: its index in old and in new.
    Keep(usize, usize),
    Del(usize),
    Add(usize),
}

/// A line diff: the common head and tail are cut, the middle is a longest
/// common subsequence. Shared files change by a few lines at a time.
fn diff(old: &[&str], new: &[&str]) -> Vec<Op> {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let tail = old[head..].iter().rev().zip(new[head..].iter().rev()).take_while(|(a, b)| a == b).count();
    let (a, b) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);
    let mut ops: Vec<Op> = (0..head).map(|i| Op::Keep(i, i)).collect();
    // lcs[i][j]: the longest common subsequence of a[i..] and b[j..].
    let mut lcs = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] { lcs[i + 1][j + 1] + 1 } else { lcs[i + 1][j].max(lcs[i][j + 1]) };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            ops.push(Op::Keep(head + i, head + j));
            i += 1;
            j += 1;
        } else if i < a.len() && (j == b.len() || lcs[i + 1][j] >= lcs[i][j + 1]) {
            ops.push(Op::Del(head + i));
            i += 1;
        } else {
            ops.push(Op::Add(head + j));
            j += 1;
        }
    }
    ops.extend((0..tail).map(|k| Op::Keep(old.len() - tail + k, new.len() - tail + k)));
    ops
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        (dir, store)
    }

    #[test]
    fn a_small_change_is_shown_as_a_diff_under_its_section() {
        let old = "# Root\n\n## A\none\ntwo\nthree\n\n## B\nfour\n";
        let new = "# Root\n\n## A\none\n2\nthree\n\n## B\nfour\nfive\n";
        let note = file_note("AGENTS.md", old, new);
        assert!(note.starts_with("`AGENTS.md` changed since your last message:\n```diff\n"), "{note}");
        assert!(note.contains("@@ A @@\n one\n-two\n+2\n three\n"), "{note}");
        assert!(note.contains("@@ B @@\n four\n+five\n"), "{note}");
        assert!(!note.contains("Root"), "{note}");
    }

    #[test]
    fn a_long_change_names_its_sections() {
        let old = "## A\nx\n## B\ny\n";
        let many: String = (0..MAX_LINES).map(|i| format!("line {i}\n")).collect();
        let new = format!("## A\nx\n## B\ny\n{many}## C\nz\n");
        let note = file_note("AGENTS.md", old, &new);
        assert!(note.contains("sections \"B\", \"C\" changed; reread them."), "{note}");
    }

    #[test]
    fn the_notice_is_given_once_and_only_for_the_files_above() {
        let (_d, store) = store();
        let root = store.root.join(AGENTS);
        fs::write(&root, "## A\none\n").unwrap();
        let ch = store.create(None, "topic", "").unwrap();
        let a = store.create(Some(ch.id), "a", "").unwrap();
        let b = store.create(Some(ch.id), "b", "").unwrap();
        let a2 = store.create(Some(a.id), "a2", "").unwrap();
        assert_eq!(
            watched(&store, &a2),
            vec![
                PathBuf::from("AGENTS.md"),
                PathBuf::from(".nanonities/nitties/1/AGENTS.md"),
                PathBuf::from(".nanonities/nitties/1/2/AGENTS.md"),
            ]
        );
        for n in [&a2, &b] {
            snapshot(&store, n).unwrap();
        }
        assert_eq!(take(&store, &a2).unwrap(), None);

        // a's summary changes: only a2, below it, is told.
        fs::write(a.file(AGENTS), "## Decided\nuse tabs\n").unwrap();
        let note = take(&store, &a2).unwrap().expect("a2 sees a's change");
        assert!(note.starts_with(MARK), "{note}");
        assert!(note.contains("+use tabs"), "{note}");
        assert_eq!(take(&store, &a2).unwrap(), None, "given once");
        assert_eq!(take(&store, &b).unwrap(), None, "a sibling's file is not watched");

        // The root changes: both are told.
        fs::write(&root, "## A\none\ntwo\n").unwrap();
        assert!(take(&store, &a2).unwrap().unwrap().contains("+two"));
        assert!(take(&store, &b).unwrap().unwrap().contains("+two"));

        // The topic's file: watched by everyone in the topic.
        let mut ch = crate::topics::Topics::default();
        ch.list.push(crate::topics::Topic { id: 2, title: None, nitties: vec![1] });
        ch.save(&store).unwrap();
        assert_eq!(watched(&store, &b)[1], PathBuf::from("nanonities/topics/2/AGENTS.md"));
        let file = store.root.join("nanonities/topics/2/AGENTS.md");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "## n8s\nbuild in worktrees\n").unwrap();
        assert!(take(&store, &a2).unwrap().unwrap().contains("+build in worktrees"));
        assert!(take(&store, &b).unwrap().unwrap().contains("+build in worktrees"));
    }

    #[test]
    fn a_nitty_without_a_record_records_and_gets_no_note() {
        let (_d, store) = store();
        fs::write(store.root.join(AGENTS), "x\n").unwrap();
        let n = store.create(None, "c", "").unwrap();
        assert_eq!(take(&store, &n).unwrap(), None);
        fs::write(store.root.join(AGENTS), "y\n").unwrap();
        assert!(take(&store, &n).unwrap().is_some());
    }

    #[test]
    fn strip_keeps_the_users_line() {
        assert_eq!(strip("fix it\n\n[n8s notice] `AGENTS.md` changed"), "fix it");
        assert_eq!(strip("fix it"), "fix it");
    }
}
