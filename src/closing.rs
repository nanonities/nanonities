//! The return n8s writes when a chat closes: collected from the session's
//! transcript, no model called. A return the session wrote itself, when the
//! user asked for one, is kept instead.
//!
//! A return with a last section `## Next` starts a build: the user said yes
//! to what a discussion settled. When that turn ends, n8s closes the chat
//! and opens a reply seeded with the return.

use crate::config::Layer;
use crate::nitty::{Nitty, RETURN, State, Store, WAITING};
use crate::run::{self, Ctx};
use crate::thread;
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
fn next(ret: &str) -> Option<(&str, &str)> {
    section(ret, |name| name.eq_ignore_ascii_case("next"))
}

/// `text` cut at its last heading that `is` takes, given without its `#`s.
pub(crate) fn section(text: &str, is: impl Fn(&str) -> bool) -> Option<(&str, &str)> {
    let mut at = 0;
    let mut found = None;
    let mut fenced = false;
    for line in text.split_inclusive('\n') {
        let start = at;
        at += line.len();
        fenced ^= line.trim_start().starts_with("```");
        let name = line.trim_start_matches('#').trim().trim_end_matches(':');
        if !fenced && line.starts_with('#') && is(name) {
            found = Some((text[..start].trim(), text[at..].trim()));
        }
    }
    found.filter(|(_, task)| !task.is_empty())
}

/// Open nitties whose session wrote a return with a `Next` section in the
/// turn that has just ended. A return older than the user's last line is
/// from before a change of mind, and a turn cut short never ends. The build
/// closes the chat, so it waits for the jobs in the background.
pub fn builds_ready(store: &Store) -> Result<Vec<u32>> {
    let mut out = Vec::new();
    for n in store.all()? {
        let ended = || fs::metadata(n.file(WAITING)).is_ok_and(|m| m.len() == 0);
        if n.meta.state != State::Open || !n.file(RETURN).is_file() || !ended() {
            continue;
        }
        let written = fs::metadata(n.file(RETURN))?.modified()?;
        let written = written
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        if written >= u128::from(n.last_write())
            && n.read_return()?.is_some_and(|r| next(&r).is_some())
            && !crate::drive::has_jobs(&n)
        {
            out.push(n.id);
        }
    }
    Ok(out)
}

/// Closes the nitty and starts the build under it, on the same harness and
/// model, as a task or the kind it names. The build takes the main area only from the chat it came from.
/// Closed first: a build that fails to start is never tried twice, and the
/// return stays to continue from.
pub fn start_build(ctx: &Ctx, id: u32) -> Result<u32> {
    let n = ctx.store.get(id)?;
    let ret = n.read_return()?.unwrap_or_default();
    let (settled, task) = next(&ret).with_context(|| format!("nitty {id}: no `Next` in its return"))?;
    let (kind, task) = crate::kind::of_task(&ctx.store.root, task);
    let seed = format!(
        "The user said yes to building what nitty {id} \"{}\" settled. Its return:\n\n{settled}\n\n{}\n\n{task}",
        n.meta.title,
        crate::prompt::BUILD,
    );
    let shown = run::is_shown(ctx, id)?;
    // Not told: the conversation goes on in the build.
    run::end(ctx, id)?;
    let title = crate::shift::title_of(task.trim_start_matches(['#', '-', '*', ' ']));
    let child = ctx.store.create_kind(Some(id), &title, &seed, Some(id), &kind)?;
    run::open(
        ctx,
        child.id,
        Layer {
            harness: n.meta.harness.clone(),
            llm: n.meta.llm.clone(),
            ..Layer::default()
        },
    )?;
    if shown {
        run::show(ctx, child.id, true)?;
    }
    Ok(child.id)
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
fn text(root: &Path, n: &Nitty, transcript: Option<(String, PathBuf)>) -> String {
    let mut out = format!("# Return: chat {}, {}\n\n", n.id, n.meta.title);
    out.push_str("Collected by n8s when the chat closed; no model wrote it.\n\n");

    let prompt = crate::prompt::prompt_of(n);
    let cut: String = prompt.chars().take(PROMPT_MAX).collect();
    out.push_str(&format!("## Prompt\n\n{}\n", cut.trim_end()));
    if cut.len() < prompt.len() {
        out.push_str(&format!(
            "\n(Cut; whole in `{}`.)\n",
            n.file(crate::nitty::NITTY).display()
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
    use crate::nitty::Store;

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
        let old = store.get(2).unwrap().file(RETURN);
        let n = crate::moves::to(&store, 2, Some(1)).unwrap();
        let t = serde_json::json!({"message":{"content":[{"type":"tool_use","id":"1","name":"Write","input":{"file_path":old}}]}}).to_string();
        assert!(files(&t, dir.path(), &n.dir).is_empty());
    }

    #[test]
    fn the_task_is_the_last_next_section() {
        assert_eq!(
            next("- Decided: x\n\n## Next\n\nBuild x\n\n### Tests\nall"),
            Some(("- Decided: x", "Build x\n\n### Tests\nall"))
        );
        assert_eq!(next("a\n# next:\nb"), Some(("a", "b")));
        assert_eq!(next("a\n## Next\n"), None);
        assert_eq!(next("a\n## Next steps\nb"), None);
        assert_eq!(next("Next\nb\n```\n## Next\nc\n```"), None);
    }

    #[test]
    fn a_build_is_ready_only_when_its_own_turn_ended() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let n = store.create(None, "t", "").unwrap();
        store.start(n.id, "S", "claude", None).unwrap();
        let ready = || builds_ready(&store).unwrap() == [n.id];
        fs::write(n.file(RETURN), "- Decided: x\n\n## Next\n\nBuild x").unwrap();
        assert!(!ready(), "the turn is running");
        fs::write(n.file(WAITING), crate::nitty::RESUMED).unwrap();
        assert!(!ready(), "resumed, no turn ended");
        fs::write(n.file(WAITING), "").unwrap();
        assert!(ready());
        let lock = fs::File::create(n.file(crate::drive::LOCK)).unwrap();
        lock.lock().unwrap();
        assert!(ready(), "driven, without jobs");
        crate::drive::Live {
            jobs: vec![Default::default()],
            ..Default::default()
        }
        .save(&n.dir)
        .unwrap();
        assert!(!ready(), "a job runs in the background");
        drop(lock);
        assert!(ready(), "its session ended, and the job with it");
        std::thread::sleep(std::time::Duration::from_millis(5));
        store.wrote(&n).unwrap();
        assert!(!ready(), "the user wrote after it");
        fs::write(n.file(RETURN), "- Decided: x").unwrap();
        assert!(!ready(), "no Next");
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
