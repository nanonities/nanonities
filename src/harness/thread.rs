//! A nitty's conversation, read from its harness's transcript: the first line
//! of the user and all that followed, read-only. Tool calls fold to one line
//! each.

use crate::domain::classify::reply_lines;
use crate::domain::clock::Timestamp;
use crate::domain::config::ShiftCfg;
use crate::domain::entry::{Entry, fold, from_agent, tag};
use crate::domain::harness::Harness;
use crate::domain::nitty::Nitty;
use crate::domain::nitty::SessionId;
use crate::domain::turn::turns;
use crate::harness::codex;
use crate::store::embedding;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// An entry and its time, when the harness wrote one that can be read.
pub type Timed = (Option<Timestamp>, Entry);

/// The time of a transcript's line. All harnesses name it the same.
pub(super) fn time(line: &serde_json::Value) -> Option<Timestamp> {
    line["timestamp"].as_str()?.parse().ok()
}

/// The entries of a claude transcript (JSONL), in order: not subagents,
/// not meta entries or slash commands, not tool results.
pub fn claude(transcript: &str) -> Vec<Entry> {
    claude_timed(transcript).into_iter().map(|(_, e)| e).collect()
}

/// The same, each entry with its time.
pub fn claude_timed(transcript: &str) -> Vec<Timed> {
    claude_entries(transcript, false)
}

/// The same; with `commands`, the slash commands and what they printed too.
pub fn claude_entries(transcript: &str, commands: bool) -> Vec<Timed> {
    let mut out = Vec::new();
    for line in transcript.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if v["isSidechain"] == true || v["isMeta"] == true || v["isCompactSummary"] == true {
            continue;
        }
        let at = time(&v);
        let content = &v["message"]["content"];
        match v["type"].as_str() {
            Some("user") => {
                let text = match content {
                    serde_json::Value::String(s) => s.clone(),
                    serde_json::Value::Array(b) => b
                        .iter()
                        .filter(|b| b["type"] == "text")
                        .filter_map(|b| b["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n"),
                    _ => continue,
                };
                let t = text.trim();
                if commands && let Some(name) = tag(t, "command-name") {
                    let line = format!("{name} {}", tag(t, "command-args").unwrap_or_default());
                    out.push((at, Entry::User(line.trim().to_string())));
                } else if commands && let Some(printed) = tag(t, "local-command-stdout").filter(|p| !p.is_empty()) {
                    out.push((at, Entry::Assistant(printed.to_string())));
                } else if !t.is_empty()
                    && !t.starts_with("<command-")
                    && !t.starts_with("<local-command")
                    && !t.starts_with("<system-reminder")
                    && !from_agent(t)
                {
                    out.push((at, Entry::User(t.to_string())));
                }
            }
            Some("system") if commands && v["subtype"] == "local_command" => {
                if let Some(printed) = v["content"]
                    .as_str()
                    .and_then(|t| tag(t, "local-command-stdout"))
                    .filter(|p| !p.is_empty())
                {
                    out.push((at, Entry::Assistant(printed.to_string())));
                }
            }
            Some("assistant") => {
                for b in content.as_array().into_iter().flatten() {
                    match b["type"].as_str() {
                        Some("text") => {
                            if let Some(t) = b["text"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
                                out.push((at, Entry::Assistant(t.to_string())));
                            }
                        }
                        Some("tool_use") => {
                            out.push((at, Entry::Tool(fold(b["name"].as_str().unwrap_or("tool"), &b["input"]))))
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// The entries of a pi transcript (JSONL), in order, each with its time:
/// not the system prompt, not thinking, not tool results.
pub fn pi_timed(transcript: &str) -> Vec<Timed> {
    let mut out = Vec::new();
    for line in transcript.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if v["type"] != "message" {
            continue;
        }
        let at = time(&v);
        let content = &v["message"]["content"];
        let text = |t: &str| Some(t.trim().to_string()).filter(|t| !t.is_empty());
        match v["message"]["role"].as_str() {
            Some("user") => {
                let t = match content {
                    serde_json::Value::String(s) => s.clone(),
                    _ => content
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|b| b["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n"),
                };
                out.extend(text(&t).map(|t| (at, Entry::User(t))));
            }
            Some("assistant") => {
                for b in content.as_array().into_iter().flatten() {
                    let entry = match b["type"].as_str() {
                        Some("text") => b["text"].as_str().and_then(text).map(Entry::Assistant),
                        Some("toolCall") => {
                            Some(Entry::Tool(fold(b["name"].as_str().unwrap_or("tool"), &b["arguments"])))
                        }
                        _ => None,
                    };
                    out.extend(entry.map(|e| (at, e)));
                }
            }
            _ => {}
        }
    }
    out
}

/// Where pi keeps a session's transcript: `<agent dir>/sessions/--<cwd with
/// '-' for '/'>--/<time>_<session>.jsonl`.
pub fn pi_transcript(cwd: &Path, session: &SessionId) -> Option<std::path::PathBuf> {
    let agent = match std::env::var_os("PI_CODING_AGENT_DIR") {
        Some(d) => std::path::PathBuf::from(d),
        None => std::path::PathBuf::from(std::env::var_os("HOME")?).join(".pi/agent"),
    };
    let folder = format!(
        "--{}--",
        cwd.to_string_lossy().trim_start_matches('/').replace('/', "-")
    );
    let end = format!("_{session}.jsonl");
    let files = std::fs::read_dir(agent.join("sessions").join(folder)).ok()?;
    files
        .flatten()
        .find(|f| f.file_name().to_string_lossy().ends_with(&end))
        .map(|f| f.path())
}

/// Where the transcript of a nitty's session is, for the harnesses n8s can
/// read.
pub fn path_of(root: &Path, n: &Nitty) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let session = n.session()?;
    match session.harness {
        Harness::Claude => crate::harness::thread::claude_transcript(&root, &session.id),
        Harness::Pi => pi_transcript(&root, &session.id),
        Harness::Codex => codex::transcript(&session.id),
    }
}

/// A nitty's transcript and where it is, if n8s can read it.
pub fn read(root: &Path, n: &Nitty) -> Option<(String, PathBuf)> {
    let path = path_of(root, n)?;
    Some((std::fs::read_to_string(&path).ok()?, path))
}

type Asked = (PathBuf, u64, Option<SystemTime>, Option<String>);
/// By session.
static ASKED: Mutex<Option<HashMap<SessionId, Asked>>> = Mutex::new(None);

/// The question the session's last reply ends with. The transcript is read
/// again only when its size or time changed.
pub fn question(root: &Path, n: &Nitty) -> Option<String> {
    let session = &n.session()?.id;
    let mut asked = ASKED.lock().ok()?;
    let asked = asked.get_or_insert_with(HashMap::new);
    let known = asked.get(session);
    let path = known.map(|k| k.0.clone()).or_else(|| path_of(root, n))?;
    let meta = std::fs::metadata(&path).ok()?;
    let stamp = (meta.len(), meta.modified().ok());
    if let Some((_, len, time, q)) = known
        && (*len, *time) == stamp
    {
        return q.clone();
    }
    let text = std::fs::read_to_string(&path).ok()?;
    let q = last_reply(n, &text).and_then(|r| crate::domain::classify::question(&r));
    asked.insert(session.clone(), (path, stamp.0, stamp.1, q.clone()));
    q
}

/// The last text the session wrote, word for word.
pub fn last_reply(n: &Nitty, transcript: &str) -> Option<String> {
    timed(n, transcript).into_iter().rev().find_map(|(_, e)| match e {
        Entry::Assistant(t) => Some(t),
        _ => None,
    })
}

/// A turn ended: the lines of its reply are made ready to be compared, so the
/// line that answers it does not wait for them.
pub fn warm(n: &Nitty, transcript: &str) {
    let last = turns(n, timed(n, transcript)).pop();
    let reply = last.map_or(String::new(), |t| t.reply());
    embedding::warm(&reply_lines(&reply, ShiftCfg::MIN_WORDS));
}

/// The entries of a nitty's transcript, each with its time.
pub fn timed(n: &Nitty, transcript: &str) -> Vec<Timed> {
    match n.harness() {
        Some(Harness::Pi) => pi_timed(transcript),
        Some(Harness::Codex) => codex::timed(transcript),
        Some(Harness::Claude) | None => claude_timed(transcript),
    }
}

/// A nitty's thread: its transcript if n8s can read it, else its seed as
/// the first prompt, then its return if it has one.
pub fn of(root: &Path, n: &Nitty) -> Vec<Entry> {
    let mut entries = Vec::new();
    if let Some((text, _)) = read(root, n) {
        entries = timed(n, &text).into_iter().map(|(_, e)| e).collect();
    }
    if entries.is_empty() {
        entries.push(Entry::User(n.seed.clone()));
    }
    if let Ok(Some(ret)) = n.read_return() {
        entries.push(Entry::Assistant(format!("Return:\n{ret}")));
    }
    entries
}

/// The user's own lines in a claude transcript (JSONL), oldest first.
pub fn claude_user_lines(transcript: &str) -> Vec<String> {
    transcript
        .lines()
        .filter_map(|line| claude_user_line(&serde_json::from_str(line).ok()?))
        .collect()
}

/// The user's own line that an entry of a claude transcript is, if it is one:
/// not a tool result, not a meta entry, not a slash command, not a subagent's.
pub fn claude_user_line(v: &serde_json::Value) -> Option<String> {
    if v["type"] != "user" || v["isMeta"] == true || v["isSidechain"] == true || v["isCompactSummary"] == true {
        return None;
    }
    let text = match &v["message"]["content"] {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(blocks) => blocks
            .iter()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return None,
    };
    let t = text.trim();
    let own = !(t.is_empty()
        || t.starts_with("<command-")
        || t.starts_with("<local-command")
        || crate::domain::entry::from_agent(t));
    own.then(|| t.to_string())
}

/// Where claude keeps a session's transcript: `<config>/projects/<cwd with
/// every other character than a letter or digit as '-'>/<session>.jsonl`.
pub fn claude_transcript(cwd: &Path, session: &SessionId) -> Option<PathBuf> {
    let config = match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".claude"),
    };
    let folder: String = cwd
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    Some(config.join("projects").join(folder).join(format!("{session}.jsonl")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_entries_carry_their_time() {
        let t = [
            r#"{"type":"session","id":"S","timestamp":"2026-12-22T10:00:00.500Z"}"#,
            r#"{"type":"message","timestamp":"2026-12-22T10:00:01.500Z","message":{"role":"system","content":""}}"#,
            r#"{"type":"message","timestamp":"2026-12-22T10:00:02.500Z","message":{"role":"user","content":[{"type":"text","text":"look"}]}}"#,
            r#"{"type":"message","timestamp":"2026-12-22T10:00:03.500Z","message":{"role":"assistant","content":[{"type":"thinking","thinking":"hm"},{"type":"text","text":"Yes."},{"type":"toolCall","name":"bash","arguments":{"command":"ls"}}]}}"#,
            r#"{"type":"message","timestamp":"2026-12-22T10:00:04.500Z","message":{"role":"toolResult","content":[{"type":"text","text":"a"}]}}"#,
        ]
        .join("\n");
        let at = |t: &str, e| (Some(Timestamp::at(t)), e);
        assert_eq!(
            pi_timed(&t),
            [
                at("2026-12-22T10:00:02.500Z", Entry::User("look".into())),
                at("2026-12-22T10:00:03.500Z", Entry::Assistant("Yes.".into())),
                at("2026-12-22T10:00:03.500Z", Entry::Tool("bash: ls".into()))
            ]
        );
    }

    #[test]
    fn slash_commands_are_entries_only_when_asked_for() {
        let t = [
            r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"<local-command-caveat>x</local-command-caveat>"}}"#,
            r#"{"type":"user","timestamp":"T","message":{"role":"user","content":"<command-name>/model</command-name>\n  <command-message>model</command-message>\n <command-args>sonnet</command-args>"}}"#,
            r#"{"type":"system","subtype":"local_command","timestamp":"T","content":"<local-command-stdout>Set model</local-command-stdout>"}"#,
        ]
        .join("\n");
        assert_eq!(claude(&t), []);
        let all: Vec<Entry> = claude_entries(&t, true).into_iter().map(|(_, e)| e).collect();
        assert_eq!(
            all,
            [
                Entry::User("/model sonnet".into()),
                Entry::Assistant("Set model".into())
            ]
        );
    }

    #[test]
    fn prompts_replies_and_folded_tools_in_order() {
        let t = [
            r#"{"type":"user","message":{"role":"user","content":"fix the build"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Looking."},{"type":"tool_use","name":"Bash","input":{"command":"cargo build\nmore","description":"Build it"}}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"ok"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read","input":{"file_path":"/a/b.rs"}}]}}"#,
            r#"{"type":"user","isSidechain":true,"message":{"role":"user","content":"sub"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Fixed."}]}}"#,
        ]
        .join("\n");
        assert_eq!(
            claude(&t),
            [
                Entry::User("fix the build".into()),
                Entry::Assistant("Looking.".into()),
                Entry::Tool("Bash: Build it".into()),
                Entry::Tool("Read: /a/b.rs".into()),
                Entry::Assistant("Fixed.".into()),
            ]
        );
    }

    #[test]
    fn the_transcript_folder_is_the_cwd_with_dashes() {
        let p = claude_transcript(Path::new("/home/v/my.proj_x"), &"S".parse().unwrap()).unwrap();
        assert!(p.ends_with("projects/-home-v-my-proj-x/S.jsonl"), "{}", p.display());
    }
}
