//! The return n8s writes when a chat closes: collected from the session's
//! transcript, no model called. A return the session wrote itself, when the
//! user asked for one, is kept instead.

use crate::domain::nitty::{Nitty, RETURN};
use crate::domain::text::section;
use crate::harness::thread;
use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// The longest prompt copied into a return, in characters. A continued
/// chat's seed holds the return before it, so without a limit the returns
/// would grow along a chain.
const PROMPT_MAX: usize = 1000;

/// A return cut at its last heading `Next`: what comes before, and the task
/// below it. None without such a heading, or with nothing under it.
pub(crate) fn split_next(ret: &str) -> Option<(&str, &str)> {
    section(ret, |name| name.eq_ignore_ascii_case("next"))
}

/// A return's tasks, in its order, one for each section `Next`, and what
/// comes before the first of them.
pub(crate) fn split_all(ret: &str) -> Option<(&str, Vec<&str>)> {
    let (mut settled, last) = split_next(ret)?;
    let mut tasks = vec![last];
    while let Some((before, task)) = split_next(settled) {
        settled = before;
        tasks.insert(0, task);
    }
    Some((settled, tasks))
}

/// Writes `return.md`, unless the session has written it.
pub fn write(root: &Path, n: &Nitty) -> Result<()> {
    if n.read_return()?.is_some() {
        return Ok(());
    }
    let path = n.file(RETURN);
    fs::write(&path, text(root, n, thread::read(root, n))).with_context(|| format!("writing {}", path.display()))
}

/// The collected return. `transcript` is the session's, and its path.
pub(crate) fn text(root: &Path, n: &Nitty, transcript: Option<(String, PathBuf)>) -> String {
    let mut out = format!("# Return: chat {}, {}\n\n", n.id, n.title);
    out.push_str("Collected by n8s when the chat closed; no model wrote it.\n\n");

    let prompt = crate::domain::prompt::prompt_of(n);
    let cut: String = prompt.chars().take(PROMPT_MAX).collect();
    out.push_str(&format!("## Prompt\n\n{}\n", cut.trim_end()));
    if cut.len() < prompt.len() {
        out.push_str(&format!(
            "\n(Cut; whole in `{}`.)\n",
            n.file(crate::domain::nitty::NITTY).display()
        ));
    }

    let Some((transcript, path)) = transcript else {
        out.push_str("\nn8s could not read this session's transcript: no files and no last reply.\n");
        return out;
    };
    let files = files(&transcript, root, &n.dir);
    if !files.is_empty() {
        out.push_str("\n## Files written or edited (not those changed by shell commands)\n\n");
        for f in files {
            out.push_str(&format!("- `{f}`\n"));
        }
    }
    if let Some(t) = thread::last_reply(n, &transcript) {
        out.push_str(&format!("\n## Last reply\n\n{t}\n"));
    }
    out.push_str(&format!("\n## Transcript\n\n`{}`\n", path.display()));
    out
}

/// The files a claude or pi session wrote or edited, relative to `root` when
/// under it, without failed calls and without the nitty's own files.
fn files(transcript: &str, root: &Path, own: &Path) -> BTreeSet<String> {
    let mut calls = Vec::new();
    let mut failed = BTreeSet::new();
    for line in transcript.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let m = &v["message"];
        if m["role"] == "toolResult" && m["isError"] == true {
            failed.insert(m["toolCallId"].as_str().unwrap_or_default().to_string());
        }
        for b in m["content"].as_array().into_iter().flatten() {
            let id = |k: &str| b[k].as_str().unwrap_or_default().to_string();
            match b["type"].as_str() {
                Some("tool_use")
                    if matches!(
                        b["name"].as_str(),
                        Some("Write" | "Edit" | "MultiEdit" | "NotebookEdit")
                    ) =>
                {
                    let input = &b["input"];
                    if let Some(f) = input["file_path"].as_str().or(input["notebook_path"].as_str()) {
                        calls.push((id("id"), f.to_string()));
                    }
                }
                Some("toolCall") if matches!(b["name"].as_str(), Some("write" | "edit")) => {
                    if let Some(f) = b["arguments"]["path"].as_str() {
                        calls.push((id("id"), f.to_string()));
                    }
                }
                Some("tool_result") if b["is_error"] == true => {
                    failed.insert(id("tool_use_id"));
                }
                _ => {}
            }
        }
    }
    // The transcript holds absolute paths; the store's root may be relative.
    let absolute = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let (root, own) = (absolute(root), absolute(own));
    calls
        .into_iter()
        .map(|(id, f)| (id, root.join(f).display().to_string()))
        // A moved chat's session wrote to its old path, now a link.
        .filter(|(id, f)| {
            let f = Path::new(f);
            let real = f.parent().map(&absolute).unwrap_or_default();
            !failed.contains(id) && !f.starts_with(&own) && !real.starts_with(&own)
        })
        .map(|(_, f)| {
            Path::new(&f)
                .strip_prefix(&root)
                .map(|p| p.display().to_string())
                .unwrap_or(f)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::nitty::NittyId;
    use crate::store::Store;

    #[test]
    fn files_are_unique_relative_and_only_those_that_changed() {
        let call = |id: &str, name: &str, path: &str| {
            format!(
                r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"{id}","name":"{name}","input":{{"file_path":"{path}"}}}}]}}}}"#
            )
        };
        let t = [
            call("1", "Write", "/p/src/b.rs"),
            call("2", "Edit", "/p/src/a.rs"),
            call("3", "Edit", "/p/src/a.rs"),
            call("4", "Read", "/p/src/read.rs"),
            call("5", "Edit", "/p/src/failed.rs"),
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"5","is_error":true,"content":"no"}]}}"#.into(),
            call("6", "Write", "/p/.nanonities/nitties/1/return.md"),
            call("7", "Write", "/elsewhere/c.md"),
            r#"{"type":"message","message":{"role":"assistant","content":[{"type":"toolCall","id":"8","name":"edit","arguments":{"path":"src/pi.rs"}},{"type":"toolCall","id":"9","name":"write","arguments":{"path":"src/no.rs"}}]}}"#.into(),
            r#"{"type":"message","message":{"role":"toolResult","toolCallId":"9","isError":true,"content":[]}}"#.into(),
        ]
        .join("\n");
        let got = files(&t, Path::new("/p"), Path::new("/p/.nanonities/nitties/1"));
        assert_eq!(
            got.into_iter().collect::<Vec<_>>(),
            ["/elsewhere/c.md", "src/a.rs", "src/b.rs", "src/pi.rs"]
        );
    }

    #[test]
    fn a_moved_chats_own_files_are_not_listed() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        for _ in 0..2 {
            store.create(None, "t", "").unwrap();
        }
        let old = store.get(NittyId(2)).unwrap().file(RETURN);
        let n = crate::app::moves::move_to(&store, NittyId(2), Some(NittyId(1))).unwrap();
        let t = serde_json::json!({"message":{"content":[{"type":"tool_use","id":"1","name":"Write","input":{"file_path":old}}]}}).to_string();
        assert!(files(&t, dir.path(), &n.dir).is_empty());
    }

    #[test]
    fn the_task_is_the_last_next_section() {
        assert_eq!(
            split_next("- Decided: x\n\n## Next\n\nBuild x\n\n### Tests\nall"),
            Some(("- Decided: x", "Build x\n\n### Tests\nall"))
        );
        assert_eq!(split_next("a\n# next:\nb"), Some(("a", "b")));
        assert_eq!(split_next("a\n## Next\n"), None);
        assert_eq!(split_next("a\n## Next steps\nb"), None);
        assert_eq!(
            split_all("a\n\n## Next\n\nX\n\n## Next\n\nY\nz\n"),
            Some(("a", vec!["X", "Y\nz"]))
        );
        assert_eq!(split_all("a\n## Next\nX"), Some(("a", vec!["X"])));
        assert_eq!(split_all("a"), None);
        assert_eq!(split_next("Next\nb\n```\n## Next\nc\n```"), None);
    }

    #[test]
    fn a_return_is_collected_and_one_the_session_wrote_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let n = store.create(None, "long", &"é".repeat(PROMPT_MAX + 1)).unwrap();
        write(&store.root, &n).unwrap();
        let ret = n.read_return().unwrap().unwrap();
        assert!(
            ret.starts_with("# Return: chat 1, long")
                && ret.contains("(Cut; whole in")
                && ret.contains("could not read"),
            "{ret}"
        );

        fs::write(n.file(RETURN), "- Decided: x\n").unwrap();
        write(&store.root, &n).unwrap();
        assert_eq!(n.read_return().unwrap().unwrap(), "- Decided: x");
    }
}
