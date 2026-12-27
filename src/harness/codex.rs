//! What codex writes, live and in its transcript: the names of its items are
//! the same but for the first letter. Checked against codex 0.180.0.

use crate::domain::clock::Timestamp;
use crate::domain::entry::{Entry, fold};
use crate::domain::nitty::SessionId;
use crate::harness::thread::{Timed, time};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const DAY: i64 = 24 * 3600;

/// The words of a command as a POSIX shell splits them. None when it would do
/// more than split: expand, substitute, redirect, run two commands.
fn words(text: &str) -> Option<Vec<String>> {
    let mut all = Vec::new();
    let mut word: Option<String> = None;
    let mut it = text.chars();
    while let Some(c) = it.next() {
        match c {
            ' ' | '\t' => all.extend(word.take()),
            '\'' => {
                let w = word.get_or_insert_default();
                loop {
                    match it.next()? {
                        '\'' => break,
                        c => w.push(c),
                    }
                }
            }
            '"' => {
                let w = word.get_or_insert_default();
                loop {
                    match it.next()? {
                        '"' => break,
                        '$' | '`' => return None,
                        '\\' => match it.next()? {
                            '\n' => {}
                            c @ ('$' | '`' | '"' | '\\') => w.push(c),
                            c => w.extend(['\\', c]),
                        },
                        c => w.push(c),
                    }
                }
            }
            '\\' => match it.next()? {
                '\n' => return None,
                c => word.get_or_insert_default().push(c),
            },
            c if c.is_alphanumeric() || "/-_.,:=+@%".contains(c) => word.get_or_insert_default().push(c),
            _ => return None,
        }
    }
    all.extend(word);
    Some(all)
}

/// The script in `/usr/bin/bash -lc '<script>'`, which is how codex runs every
/// command. None for a command of any other form, which is judged whole.
pub fn script(command: &str) -> Option<String> {
    of_words(words(command)?)
}

fn of_words(words: Vec<String>) -> Option<String> {
    let [shell, flag, script] = <[String; 3]>::try_from(words).ok()?;
    let name = Path::new(&shell).file_name()?.to_str()?;
    (matches!(name, "sh" | "bash" | "zsh" | "dash" | "ksh") && matches!(flag.as_str(), "-c" | "-lc")).then_some(script)
}

/// The command of an item: a string live, its words in the transcript.
fn command(v: &Value) -> String {
    match v {
        Value::Array(a) => {
            let words: Vec<String> = a.iter().filter_map(|w| w.as_str().map(String::from)).collect();
            of_words(words.clone()).unwrap_or_else(|| words.join(" "))
        }
        _ => {
            let c = v.as_str().unwrap_or_default();
            script(c).unwrap_or_else(|| c.to_string())
        }
    }
}

/// The files of a file change, in one order for both forms.
pub fn changed(item: &Value) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = match &item["changes"] {
        Value::Object(m) => m.keys().map(PathBuf::from).collect(),
        Value::Array(a) => a.iter().filter_map(|c| c["path"].as_str().map(PathBuf::from)).collect(),
        _ => Vec::new(),
    };
    all.sort();
    all
}

/// An item that is a tool call, folded: a line for each file of an edit.
/// Empty for any other.
pub fn calls(item: &Value) -> Vec<String> {
    let is = |live: &str| item["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case(live));
    let s = |k: &str| item[k].as_str().unwrap_or_default();
    if is("commandExecution") {
        vec![fold("Shell", &json!({ "command": command(&item["command"]) }))]
    } else if is("fileChange") {
        changed(item)
            .iter()
            .map(|p| fold("Edit", &json!({ "path": p.to_string_lossy() })))
            .collect()
    } else if is("mcpToolCall") {
        vec![fold(&format!("{}.{}", s("server"), s("tool")), &item["arguments"])]
    } else if is("webSearch") {
        vec![fold("WebSearch", &json!({ "query": s("query") }))]
    } else {
        Vec::new()
    }
}

/// The entries of a codex transcript (JSONL), in order, each with its time.
/// Of a line of the user only the first text: the second is what n8s added
/// (`drive_codex.rs`).
pub fn timed(transcript: &str) -> Vec<Timed> {
    let mut out = Vec::new();
    for line in transcript.lines().filter(|l| l.contains("\"item_completed\"")) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v["type"] != "event_msg" || v["payload"]["type"] != "item_completed" {
            continue;
        }
        let at = time(&v);
        let item = &v["payload"]["item"];
        let mut texts = item["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| b["text"].as_str());
        let entry = |text: String, of: fn(String) -> Entry| {
            let text = text.trim();
            (!text.is_empty()).then(|| (at, of(text.to_string())))
        };
        match item["type"].as_str() {
            Some("UserMessage") => out.extend(entry(texts.next().unwrap_or_default().into(), Entry::User)),
            Some("AgentMessage") => out.extend(entry(texts.collect(), Entry::Assistant)),
            _ => out.extend(calls(item).into_iter().map(|c| (at, Entry::Tool(c)))),
        }
    }
    out
}

/// When codex made the session, from its id (a UUIDv7), in seconds since the
/// epoch. None for the id a chat has before codex gave it one.
fn made(id: &str) -> Option<i64> {
    let hex: String = id.chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 || hex.as_bytes()[12] != b'7' {
        return None;
    }
    Some(i64::from_str_radix(&hex[..12], 16).ok()? / 1000)
}

/// Whether this is an id codex gave.
pub fn is_its_own(id: &SessionId) -> bool {
    made(id.as_str()).is_some()
}

/// Where codex keeps a session's transcript, once it had a turn:
/// `<home>/sessions/<year>/<month>/<day>/rollout-<local time>-<id>.jsonl`.
pub fn transcript(id: &SessionId) -> Option<PathBuf> {
    let home = match std::env::var_os("CODEX_HOME").filter(|h| !h.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".codex"),
    };
    transcript_in(&home, id)
}

fn transcript_in(home: &Path, id: &SessionId) -> Option<PathBuf> {
    let made = made(id.as_str())?;
    let end = format!("-{id}.jsonl");
    // Its day is the local one: that of UTC, the one before or the one after.
    [0, -DAY, DAY].into_iter().find_map(|by| {
        let day = Timestamp::from_millis(u64::try_from(made + by).ok()? * 1000).to_string();
        let folder = home.join("sessions").join(day.get(..10)?.replace('-', "/"));
        let mut files = std::fs::read_dir(folder).ok()?.flatten();
        files
            .find(|f| f.file_name().to_string_lossy().ends_with(&end))
            .map(|f| f.path())
    })
}
