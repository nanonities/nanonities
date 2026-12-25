//! The notice: a running session learns that a shared file changed.
//!
//! A nitty watches the project's `AGENTS.md`, the files of its kind
//! (`kind.rs`), its topic's
//! `nanonities/topics/<name>/AGENTS.md` and the `AGENTS.md` of each of its
//! ancestors (Shared knowledge points 5 and 7): never a sibling's, never
//! its own. `seen.json`, in the nitty's folder, holds the text of each
//! watched file as the session last saw it. When the user sends the next
//! line, the hook adds a note after it with the diff since then, and the
//! seen text moves on. Nothing is sent while the user is not writing, and
//! the note goes at the end of the context, so the cache stays valid.
//!
//! On reopen the same note travels with the resume message: the seen text
//! is kept while the nitty is closed.
//!
//! The session's own edits are not reported back: after each Edit or Write
//! its harness's hook calls `n8s edited`, which makes the same edit in the
//! seen text (`own_edit`). Only that edit moves, so what others changed in
//! the file, before or after it, still differs and is noted. An edit that
//! cannot be placed in the seen text is noted too, as is one made through
//! a shell command, which no hook describes, or by a subagent, which the
//! session itself has not seen.

use crate::nitty::{AGENTS, Nitty, Store};
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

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
    out.extend(crate::kind::files(&n.meta.kind));
    out.extend(crate::topics::agents_of(store, n));
    let mut dir = store
        .nitties_dir()
        .strip_prefix(&store.root)
        .map(PathBuf::from)
        .unwrap_or_default();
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

/// Held while the seen text or the queued notes are read and changed: hooks
/// of the same session may run at the same time.
pub(crate) fn lock(n: &Nitty) -> Result<fs::File> {
    let path = n.file("seen.lock");
    let f = fs::File::create(&path).with_context(|| format!("writing {}", path.display()))?;
    f.lock()?;
    Ok(f)
}

/// Records what the session sees now: at its start, when the files are
/// read for the first time.
pub fn snapshot(store: &Store, n: &Nitty) -> Result<()> {
    let _lock = lock(n)?;
    store_seen(n, &current(store, n))
}

/// The note for the line about to be sent, if a watched file changed since
/// the session last saw it; the seen text moves on. A nitty that never
/// recorded what it saw (started before the notice existed) records it
/// now and gets no note.
pub fn take(store: &Store, n: &Nitty) -> Result<Option<String>> {
    let _lock = lock(n)?;
    let now = current(store, n);
    let Some(seen) = load(n) else {
        store_seen(n, &now)?;
        return Ok(None);
    };
    // A chat from before kinds was not given their files: what they hold now
    // is not news to it, only what changes from here on.
    let kinds = Path::new(crate::kind::DIR);
    let not_given = |path: &str| Path::new(path).starts_with(kinds) && !seen.contains_key(path);
    let mut parts = Vec::new();
    for (path, new) in &now {
        if not_given(path) {
            continue;
        }
        let moved = if seen.contains_key(path) {
            None
        } else {
            before_share(store, &seen, path)
        };
        if let Some((was, _)) = moved {
            parts.push(format!("The topic's file {was} is now {path}."));
        }
        let old = seen
            .get(path)
            .or(moved.map(|(_, text)| text))
            .or_else(|| before_move(&seen, path));
        let old = old.map(String::as_str).unwrap_or("");
        if old != new {
            parts.push(file_note(path, old, new));
        }
    }
    if parts.is_empty() {
        if now.keys().any(|p| not_given(p)) {
            store_seen(n, &now)?;
        }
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
    seen.iter()
        .find(|(p, _)| p.starts_with(&nitties) && p.ends_with(&end))
        .map(|(_, text)| text)
}

/// The topic's file the session saw before its folder got a name, as path
/// and text: the old path is gone, or a link to the new one.
fn before_share<'a>(store: &Store, seen: &'a Seen, path: &str) -> Option<(&'a String, &'a String)> {
    let topics = Path::new(crate::topics::DIR);
    let at = |p: &str| store.root.join(p).canonicalize().ok();
    if !Path::new(path).starts_with(topics) {
        return None;
    }
    let now = at(path)?;
    seen.iter()
        .find(|(p, text)| Path::new(p).starts_with(topics) && !text.is_empty() && at(p).is_none_or(|p| p == now))
}

/// All the hook adds after a line that goes through: the notice, then the
/// notes queued for the nitty.
pub fn added(store: &Store, n: &Nitty) -> Result<Option<String>> {
    let parts: Vec<String> = [take(store, n)?, crate::note::take(n)?].into_iter().flatten().collect();
    Ok((!parts.is_empty()).then(|| parts.join("\n\n")))
}

/// A file edit the session made with its harness's tools.
#[derive(Debug, PartialEq)]
pub enum Edit {
    /// The whole file was written.
    Write(String),
    /// Old text, new text, and whether every occurrence was replaced.
    Replace(Vec<(String, String, bool)>),
}

/// Reads a hook's JSON after a tool ran: claude's PostToolUse, and the same
/// shape from the pi hook, with pi's `edits`. None for a subagent's edit
/// and for a call that is not an edit.
pub fn parse_edit(input: &str) -> Result<Option<(PathBuf, Edit)>> {
    let v: serde_json::Value = serde_json::from_str(input).context("reading the hook's JSON")?;
    let i = &v["tool_input"];
    let text = |v: &serde_json::Value| v.as_str().map(String::from);
    let Some(path) = i["file_path"].as_str().filter(|_| !v["agent_id"].is_string()) else {
        return Ok(None);
    };
    let edit = if let Some(content) = text(&i["content"]) {
        Edit::Write(content)
    } else if let Some(edits) = i["edits"].as_array() {
        Edit::Replace(
            edits
                .iter()
                .filter_map(|e| Some((text(&e["oldText"])?, text(&e["newText"])?, false)))
                .collect(),
        )
    } else {
        // The response has the text as it was in the file, the input as the
        // model wrote it (quotes may differ).
        let old = text(&v["tool_response"]["oldString"]).or_else(|| text(&i["old_string"]));
        let (Some(old), Some(new)) = (old, text(&i["new_string"])) else {
            return Ok(None);
        };
        Edit::Replace(vec![(old, new, i["replace_all"] == true)])
    };
    Ok(Some((PathBuf::from(path), edit)))
}

/// Makes the session's own edit in its seen text, if the file is watched.
/// `path` may be a link to it, as `CLAUDE.md` is.
pub fn own_edit(store: &Store, n: &Nitty, path: &Path, edit: &Edit) -> Result<()> {
    let Ok(path) = path.canonicalize() else { return Ok(()) };
    let same = |p: &PathBuf| store.root.join(p).canonicalize().is_ok_and(|p| p == path);
    let Some(key) = watched(store, n).into_iter().find(same) else {
        return Ok(());
    };
    let _lock = lock(n)?;
    let Some(mut seen) = load(n) else { return Ok(()) };
    let now = fs::read_to_string(&path)?;
    let key = key.display().to_string();
    // A chat moved, or a topic shared, since its last line still has the text under its old path.
    let shared = before_share(store, &seen, &key).map(|(_, text)| text);
    let before = shared.or_else(|| before_move(&seen, &key)).cloned().unwrap_or_default();
    let text = seen.entry(key).or_insert(before);
    // A line sent in the middle of the turn may have noted the edit already.
    if *text == now {
        return Ok(());
    }
    match edit {
        Edit::Write(content) => *text = content.clone(),
        Edit::Replace(list) => {
            for (old, new, all) in list {
                if let Some(t) = replay(text, &now, old, new, *all) {
                    *text = t;
                }
            }
        }
    }
    store_seen(n, &seen)
}

/// `seen` with `old` replaced by `new`; None when the place is not certain.
fn replay(seen: &str, now: &str, old: &str, new: &str, all: bool) -> Option<String> {
    if old.is_empty() {
        return seen.is_empty().then(|| new.to_string());
    }
    let replace = |old: &str| match seen.matches(old).count() {
        0 => None,
        1 => Some(seen.replacen(old, new, 1)),
        _ => all.then(|| seen.replace(old, new)),
    };
    let out = replace(old)?;
    // Claude deletes the line's end along with the line.
    if new.is_empty() && out != now && !old.ends_with('\n') {
        return replace(&format!("{old}\n")).or(Some(out));
    }
    Some(out)
}

/// The user's own line, without what the hook appended to it.
pub fn strip(line: &str) -> &str {
    match [MARK, crate::note::MARK].iter().filter_map(|m| line.find(m)).min() {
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
        let list = sections
            .iter()
            .map(|s| format!("\"{s}\""))
            .collect::<Vec<_>>()
            .join(", ");
        return format!(
            "`{path}` changed since your last message ({changed} lines): sections {list} changed; reread them."
        );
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
    let tail = old[head..]
        .iter()
        .rev()
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (a, b) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);
    let mut ops: Vec<Op> = (0..head).map(|i| Op::Keep(i, i)).collect();
    // lcs[i][j]: the longest common subsequence of a[i..] and b[j..].
    let mut lcs = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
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
        assert!(
            note.starts_with("`AGENTS.md` changed since your last message:\n```diff\n"),
            "{note}"
        );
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
    fn a_chat_watches_the_files_of_its_kind() {
        let (_d, store) = store();
        let talk = store.create(None, "t", "").unwrap();
        let docs = store.create_kind(None, "d", "", None, "docs").unwrap();
        assert_eq!(
            watched(&store, &docs)[1..],
            [
                PathBuf::from("nanonities/kinds/task.md"),
                PathBuf::from("nanonities/kinds/docs.md")
            ]
        );
        let task = store.root.join("nanonities/kinds/task.md");
        fs::create_dir_all(task.parent().unwrap()).unwrap();
        fs::write(&task, "one\n").unwrap();
        for n in [&talk, &docs] {
            snapshot(&store, n).unwrap();
        }
        fs::write(&task, "one\ntwo\n").unwrap();
        assert!(take(&store, &docs).unwrap().unwrap().contains("+two"));
        assert_eq!(take(&store, &talk).unwrap(), None);
        // Started before kinds: told only of what changes from now on.
        store_seen(&docs, &Seen::from([(AGENTS.to_string(), String::new())])).unwrap();
        assert_eq!(take(&store, &docs).unwrap(), None);
        fs::write(&task, "one\nthree\n").unwrap();
        assert!(take(&store, &docs).unwrap().unwrap().contains("+three"));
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
                PathBuf::from("nanonities/kinds/talk.md"),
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
        ch.list.push(crate::topics::Topic {
            id: crate::topics::Id::Local(2),
            title: None,
            nitties: vec![1],
        });
        ch.save(&store).unwrap();
        assert_eq!(watched(&store, &b)[2], PathBuf::from("nanonities/topics/2/AGENTS.md"));
        let file = store.root.join("nanonities/topics/2/AGENTS.md");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "## n8s\nbuild in worktrees\n").unwrap();
        assert!(take(&store, &a2).unwrap().unwrap().contains("+build in worktrees"));
        assert!(take(&store, &b).unwrap().unwrap().contains("+build in worktrees"));
    }

    #[test]
    fn a_topic_that_gets_a_name_is_not_news_but_its_changes_are() {
        for link in [false, true] {
            let (_d, store) = store();
            let topics = store.root.join(crate::topics::DIR);
            fs::create_dir_all(topics.join("1")).unwrap();
            fs::write(topics.join("1/AGENTS.md"), "known\n").unwrap();
            fs::write(crate::topics::path(&store), "[[topic]]\nid = 1\nnitties = [1]\n").unwrap();
            let a = store.create(None, "a", "").unwrap();
            let b = store.create(Some(a.id), "b", "").unwrap();
            for n in [&a, &b] {
                snapshot(&store, n).unwrap();
            }
            crate::topics::share(&store, 1, "n8s").unwrap();
            if link {
                std::os::unix::fs::symlink("n8s", topics.join("1")).unwrap();
            }
            let note = take(&store, &a).unwrap().unwrap();
            assert_eq!(
                note,
                format!(
                    "{MARK} The topic's file nanonities/topics/1/AGENTS.md is now nanonities/topics/n8s/AGENTS.md."
                )
            );
            assert_eq!(take(&store, &a).unwrap(), None, "said once");
            fs::write(topics.join("n8s/AGENTS.md"), "known\nnew\n").unwrap();
            let note = take(&store, &b).unwrap().unwrap();
            assert!(
                note.contains("is now") && note.contains("+new") && !note.contains("+known"),
                "{note}"
            );
        }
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

    /// A chat, the root file it watches, and its first text seen.
    fn seen_root(text: &str) -> (tempfile::TempDir, Store, Nitty, PathBuf) {
        let (d, store) = store();
        let root = store.root.join(AGENTS);
        fs::write(&root, text).unwrap();
        let n = store.create(None, "c", "").unwrap();
        snapshot(&store, &n).unwrap();
        (d, store, n, root)
    }

    fn replace(old: &str, new: &str) -> Edit {
        Edit::Replace(vec![(old.into(), new.into(), false)])
    }

    #[test]
    fn own_edits_are_not_noted_and_others_between_them_are() {
        let (_d, store, n, root) = seen_root("## A\none\n## B\ntwo\n## C\nthree\n");
        fs::write(&root, "## A\n1\n## B\ntwo\n## C\nthree\n").unwrap();
        own_edit(&store, &n, &root, &replace("one", "1")).unwrap();
        assert_eq!(take(&store, &n).unwrap(), None);

        // Own, another's, own again; the last through a link.
        fs::write(&root, "## A\n1a\n## B\ntwo\n## C\nthree\n").unwrap();
        own_edit(&store, &n, &root, &replace("1", "1a")).unwrap();
        fs::write(&root, "## A\n1a\n## B\n2 other\n## C\nthree\n").unwrap();
        fs::write(&root, "## A\n1a\n## B\n2 other\n## C\n3\n").unwrap();
        let link = store.root.join("CLAUDE.md");
        std::os::unix::fs::symlink(AGENTS, &link).unwrap();
        own_edit(&store, &n, &link, &replace("three", "3")).unwrap();
        let note = take(&store, &n).unwrap().unwrap();
        assert!(note.contains("-two\n+2 other\n"), "{note}");
        assert!(!note.contains("+1a") && !note.contains("+3"), "{note}");
        assert_eq!(take(&store, &n).unwrap(), None);
    }

    #[test]
    fn an_edit_that_cannot_be_placed_is_noted() {
        let (_d, store, n, root) = seen_root("a\nx\n");
        // Another chat added a line, and this one changed that line.
        fs::write(&root, "a\nx\nmine now\n").unwrap();
        own_edit(&store, &n, &root, &replace("theirs", "mine now")).unwrap();
        assert!(take(&store, &n).unwrap().unwrap().contains("+mine now"));
        // Twice in the seen text, so which one is not certain.
        assert_eq!(replay("x\nx\n", "", "x", "y", false), None);
        assert_eq!(replay("x\nx\n", "", "x", "y", true).unwrap(), "y\ny\n");
        // A file that is not watched changes nothing.
        let other = store.root.join("other.md");
        fs::write(&other, "z").unwrap();
        own_edit(&store, &n, &other, &Edit::Write("z".into())).unwrap();
        assert_eq!(take(&store, &n).unwrap(), None);
    }

    #[test]
    fn a_written_file_and_a_deleted_line_are_own_edits_too() {
        let (_d, store, n, root) = seen_root("a\nb\nc\n");
        fs::write(&root, "a\nc\n").unwrap();
        own_edit(&store, &n, &root, &replace("b", "")).unwrap();
        assert_eq!(take(&store, &n).unwrap(), None);
        fs::write(&root, "new\n").unwrap();
        own_edit(&store, &n, &root, &Edit::Write("new\n".into())).unwrap();
        assert_eq!(take(&store, &n).unwrap(), None);
    }

    #[test]
    fn an_edit_noted_in_the_middle_of_the_turn_is_not_made_twice() {
        let (_d, store, n, root) = seen_root("a\n");
        fs::write(&root, "a\nb\n").unwrap();
        assert!(take(&store, &n).unwrap().is_some());
        own_edit(&store, &n, &root, &replace("a", "a\nb")).unwrap();
        assert_eq!(take(&store, &n).unwrap(), None);
    }

    #[test]
    fn the_hooks_json_gives_the_edit() {
        let edit = |s: &str| parse_edit(s).unwrap().map(|(_, e)| e);
        assert_eq!(
            edit(
                r#"{"tool_input":{"file_path":"/f","old_string":"\"a\"","new_string":"b"},"tool_response":{"oldString":"“a”"}}"#
            ),
            Some(replace("“a”", "b"))
        );
        assert_eq!(
            edit(r#"{"tool_input":{"file_path":"/f","content":"x"}}"#),
            Some(Edit::Write("x".into()))
        );
        assert_eq!(
            edit(r#"{"tool_input":{"file_path":"/f","edits":[{"oldText":"a","newText":"b"}]}}"#),
            Some(replace("a", "b"))
        );
        assert_eq!(
            edit(r#"{"agent_id":"s1","tool_input":{"file_path":"/f","content":"x"}}"#),
            None,
            "a subagent's"
        );
        assert_eq!(edit(r#"{"tool_input":{"command":"ls"}}"#), None);
    }

    #[test]
    fn strip_keeps_the_users_line() {
        assert_eq!(strip("fix it\n\n[n8s notice] `AGENTS.md` changed"), "fix it");
        assert_eq!(strip("fix it"), "fix it");
    }
}
