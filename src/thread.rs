//! A nitty's conversation, read from its harness's transcript: the first
//! step of the composer (a read-only thread view). Tool calls fold to one
//! line each.

use crate::nitty::Nitty;
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    User(String),
    Assistant(String),
    /// A tool call, folded: its name and a short hint of its input.
    Tool(String),
}

/// The entries of a claude transcript (JSONL), in order: not subagents,
/// not meta entries or slash commands, not tool results.
pub fn claude(transcript: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    for line in transcript.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        if v["isSidechain"] == true || v["isMeta"] == true || v["isCompactSummary"] == true {
            continue;
        }
        let content = &v["message"]["content"];
        match v["type"].as_str() {
            Some("user") => {
                let text = match content {
                    serde_json::Value::String(s) => s.clone(),
                    serde_json::Value::Array(b) => {
                        b.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n")
                    }
                    _ => continue,
                };
                let t = text.trim();
                if !t.is_empty() && !t.starts_with("<command-") && !t.starts_with("<local-command") && !t.starts_with("<system-reminder") {
                    out.push(Entry::User(t.to_string()));
                }
            }
            Some("assistant") => {
                for b in content.as_array().into_iter().flatten() {
                    match b["type"].as_str() {
                        Some("text") => {
                            if let Some(t) = b["text"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
                                out.push(Entry::Assistant(t.to_string()));
                            }
                        }
                        Some("tool_use") => out.push(Entry::Tool(fold(b["name"].as_str().unwrap_or("tool"), &b["input"]))),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// `Bash: Build and run unit tests`, `Read: src/main.rs`.
fn fold(name: &str, input: &serde_json::Value) -> String {
    let hint = ["description", "file_path", "path", "pattern", "command", "query", "url", "prompt"]
        .iter()
        .find_map(|k| input[*k].as_str())
        .unwrap_or_default();
    let hint: String = hint.lines().next().unwrap_or_default().chars().take(80).collect();
    if hint.is_empty() { name.to_string() } else { format!("{name}: {hint}") }
}

/// A nitty's thread: its transcript if n8s can read it, else its seed as
/// the first prompt, then its return if it has one.
pub fn of(root: &Path, n: &Nitty) -> Vec<Entry> {
    let mut entries = Vec::new();
    if n.meta.harness.as_deref() == Some("claude")
        && let Some(session) = &n.meta.session
        && let Ok(root) = root.canonicalize()
        && let Some(path) = crate::usage::claude_transcript(&root, session)
        && let Ok(text) = std::fs::read_to_string(path)
    {
        entries = claude(&text);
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
