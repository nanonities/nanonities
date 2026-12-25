//! A nitty's conversation, read from its harness's transcript: the first
//! step of the composer (a read-only thread view). Tool calls fold to one
//! line each.

use crate::nitty::Nitty;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Entry {
    User(String),
    Assistant(String),
    /// A tool call, folded: its name and a short hint of its input.
    Tool(String),
}

/// The entries of a claude transcript (JSONL), in order: not subagents,
/// not meta entries or slash commands, not tool results.
pub fn claude(transcript: &str) -> Vec<Entry> {
    claude_timed(transcript).into_iter().map(|(_, e)| e).collect()
}

/// The same, each entry with its time (RFC 3339, UTC, as written).
pub fn claude_timed(transcript: &str) -> Vec<(String, Entry)> {
    claude_entries(transcript, false)
}

/// Whether a prompt in claude's session came from an agent or a background
/// task, not from the user: a subagent's report, or the notice that a task
/// ended. Claude submits both as prompts.
pub fn from_agent(text: &str) -> bool {
    let t = text.trim_start();
    t.starts_with("<agent-message") || t.starts_with("<task-notification")
}

/// The text between `<name>` and `</name>`.
fn tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(&format!("<{name}>"))?;
    Some(rest.split_once(&format!("</{name}>"))?.0.trim())
}

/// The same; with `commands`, the slash commands and what they printed too.
pub fn claude_entries(transcript: &str, commands: bool) -> Vec<(String, Entry)> {
    let mut out = Vec::new();
    for line in transcript.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if v["isSidechain"] == true || v["isMeta"] == true || v["isCompactSummary"] == true {
            continue;
        }
        let at = v["timestamp"].as_str().unwrap_or_default();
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
                    out.push((at.to_string(), Entry::User(line.trim().to_string())));
                } else if commands && let Some(printed) = tag(t, "local-command-stdout").filter(|p| !p.is_empty()) {
                    out.push((at.to_string(), Entry::Assistant(printed.to_string())));
                } else if !t.is_empty()
                    && !t.starts_with("<command-")
                    && !t.starts_with("<local-command")
                    && !t.starts_with("<system-reminder")
                    && !from_agent(t)
                {
                    out.push((at.to_string(), Entry::User(t.to_string())));
                }
            }
            Some("system") if commands && v["subtype"] == "local_command" => {
                if let Some(printed) = v["content"]
                    .as_str()
                    .and_then(|t| tag(t, "local-command-stdout"))
                    .filter(|p| !p.is_empty())
                {
                    out.push((at.to_string(), Entry::Assistant(printed.to_string())));
                }
            }
            Some("assistant") => {
                for b in content.as_array().into_iter().flatten() {
                    match b["type"].as_str() {
                        Some("text") => {
                            if let Some(t) = b["text"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
                                out.push((at.to_string(), Entry::Assistant(t.to_string())));
                            }
                        }
                        Some("tool_use") => out.push((
                            at.to_string(),
                            Entry::Tool(fold(b["name"].as_str().unwrap_or("tool"), &b["input"])),
                        )),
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
pub fn pi_timed(transcript: &str) -> Vec<(String, Entry)> {
    let mut out = Vec::new();
    for line in transcript.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if v["type"] != "message" {
            continue;
        }
        let at = v["timestamp"].as_str().unwrap_or_default();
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
                out.extend(text(&t).map(|t| (at.to_string(), Entry::User(t))));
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
                    out.extend(entry.map(|e| (at.to_string(), e)));
                }
            }
            _ => {}
        }
    }
    out
}

/// Where pi keeps a session's transcript: `<agent dir>/sessions/--<cwd with
/// '-' for '/'>--/<time>_<session>.jsonl`.
pub fn pi_transcript(cwd: &Path, session: &str) -> Option<std::path::PathBuf> {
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

/// `Bash: Build and run unit tests`, `Read: src/main.rs`.
pub(crate) fn fold(name: &str, input: &serde_json::Value) -> String {
    let hint = [
        "description",
        "file_path",
        "path",
        "pattern",
        "command",
        "query",
        "url",
        "prompt",
    ]
    .iter()
    .find_map(|k| input[*k].as_str())
    .unwrap_or_default();
    let hint: String = hint.lines().next().unwrap_or_default().chars().take(80).collect();
    if hint.is_empty() {
        name.to_string()
    } else {
        format!("{name}: {hint}")
    }
}

/// Where the transcript of a nitty's session is, for the harnesses n8s can
/// read.
pub fn path_of(root: &Path, n: &Nitty) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let session = n.meta.session.as_deref()?;
    match n.meta.harness.as_deref()? {
        "claude" => crate::usage::claude_transcript(&root, session),
        "pi" => pi_transcript(&root, session),
        _ => None,
    }
}

/// A nitty's transcript and where it is, if n8s can read it.
pub fn read(root: &Path, n: &Nitty) -> Option<(String, PathBuf)> {
    let path = path_of(root, n)?;
    Some((std::fs::read_to_string(&path).ok()?, path))
}

type Asked = (PathBuf, u64, Option<SystemTime>, Option<String>);
/// By session.
static ASKED: Mutex<Option<HashMap<String, Asked>>> = Mutex::new(None);

/// The question the session's last reply ends with. The transcript is read
/// again only when its size or time changed.
pub fn question(root: &Path, n: &Nitty) -> Option<String> {
    let session = n.meta.session.as_deref()?;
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
    let q = last_reply(n, &text).and_then(|r| crate::classify::question(&r));
    asked.insert(session.to_string(), (path, stamp.0, stamp.1, q.clone()));
    q
}

/// The last text the session wrote, word for word.
pub fn last_reply(n: &Nitty, transcript: &str) -> Option<String> {
    timed(n, transcript).into_iter().rev().find_map(|(_, e)| match e {
        Entry::Assistant(t) => Some(t),
        _ => None,
    })
}

/// The entries of a nitty's transcript, each with its time.
pub fn timed(n: &Nitty, transcript: &str) -> Vec<(String, Entry)> {
    if n.meta.harness.as_deref() == Some("pi") {
        pi_timed(transcript)
    } else {
        claude_timed(transcript)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_entries_carry_their_time() {
        let t = [
            r#"{"type":"session","id":"S","timestamp":"T0"}"#,
            r#"{"type":"message","timestamp":"T1","message":{"role":"system","content":""}}"#,
            r#"{"type":"message","timestamp":"T2","message":{"role":"user","content":[{"type":"text","text":"look"}]}}"#,
            r#"{"type":"message","timestamp":"T3","message":{"role":"assistant","content":[{"type":"thinking","thinking":"hm"},{"type":"text","text":"Yes."},{"type":"toolCall","name":"bash","arguments":{"command":"ls"}}]}}"#,
            r#"{"type":"message","timestamp":"T4","message":{"role":"toolResult","content":[{"type":"text","text":"a"}]}}"#,
        ]
        .join("\n");
        let at = |t: &str, e| (t.to_string(), e);
        assert_eq!(
            pi_timed(&t),
            [
                at("T2", Entry::User("look".into())),
                at("T3", Entry::Assistant("Yes.".into())),
                at("T3", Entry::Tool("bash: ls".into()))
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
}
