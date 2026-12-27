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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_taken_out_of_its_shell_only_when_it_is_nothing_else() {
        for (command, inside) in [
            ("/usr/bin/bash -lc 'ls -l | wc'", Some("ls -l | wc")),
            ("bash -c ls", Some("ls")),
            (r#"/bin/zsh -lc "echo \"a b\" 'c'""#, Some(r#"echo "a b" 'c'"#)),
            (r"/bin/sh -c 'it'\''s'", Some("it's")),
            (r"sh -c a\ b", Some("a b")),
            // It would expand, or run more than the script.
            (r#"bash -lc "echo $HOME""#, None),
            (r#"bash -lc "`id`""#, None),
            ("bash -lc 'ls' ; rm x", None),
            ("bash -lc 'ls' > x", None),
            ("bash -lc $(id)", None),
            ("bash -lc 'ls' x", None),
            ("bash -lc 'ls", None),
            ("X=1 bash -lc ls", None),
            ("bash -x ls", None),
            ("python -c ls", None),
            ("ls", None),
        ] {
            assert_eq!(script(command).as_deref(), inside, "{command}");
        }
    }

    #[test]
    fn an_item_reads_the_same_live_and_in_the_transcript() {
        let both = |live: Value, kept: Value| {
            assert_eq!(calls(&live), calls(&kept));
            calls(&live)
        };
        assert_eq!(
            both(
                json!({"type":"commandExecution","command":"/bin/bash -lc 'ls -l'"}),
                json!({"type":"CommandExecution","command":["/bin/bash","-lc","ls -l"]})
            ),
            ["Shell: ls -l"]
        );
        assert_eq!(
            both(
                json!({"type":"fileChange","changes":[{"path":"/b"},{"path":"/a"}]}),
                json!({"type":"FileChange","changes":{"/a":{},"/b":{}}})
            ),
            ["Edit: /a", "Edit: /b"]
        );
        assert_eq!(
            calls(&json!({"type":"mcpToolCall","server":"db","tool":"get","arguments":{}})).len(),
            1
        );
        assert_eq!(calls(&json!({"type":"reasoning"})), [String::new(); 0]);
    }

    #[test]
    fn a_transcript_gives_each_entry_once_without_what_n8s_added() {
        let item = |at: &str, item: Value| {
            json!({"timestamp":at,"type":"event_msg","payload":{"type":"item_completed","item":item}}).to_string()
        };
        let t = [
            json!({"type":"session_meta","payload":{"id":"x"}}).to_string(),
            item(
                "2026-12-27T10:00:00Z",
                json!({"type":"UserMessage","content":[{"type":"text","text":" go \n"},{"type":"text","text":"note"}]}),
            ),
            json!({"type":"response_item","payload":{"type":"message","content":[{"text":"\"item_completed\""}]}})
                .to_string(),
            item(
                "2026-12-27T10:00:01Z",
                json!({"type":"CommandExecution","command":["bash","-lc","ls"]}),
            ),
            item(
                "2026-12-27T10:00:02Z",
                json!({"type":"AgentMessage","content":[{"text":"do"},{"text":"ne"}]}),
            ),
            item("2026-12-27T10:00:03Z", json!({"type":"AgentMessage","content":[]})),
            "{\"item_completed\"".into(),
        ]
        .join("\n");
        let at = |s: &str| Some(Timestamp::at(&format!("2026-12-27T10:00:0{s}Z")));
        assert_eq!(
            timed(&t),
            [
                (at("0"), Entry::User("go".into())),
                (at("1"), Entry::Tool("Shell: ls".into())),
                (at("2"), Entry::Assistant("done".into())),
            ]
        );
    }

    #[test]
    fn a_transcript_is_found_by_the_day_in_its_id() {
        // Made 2026-12-26T23:30:00Z: the 27th in Rome, the 26th in New York.
        let ms = Timestamp::at("2026-12-26T23:30:00Z").seconds() * 1000;
        let hex = format!("{ms:012x}");
        let id: SessionId = format!("{}-{}-7253-af1e-ad9406aad7a9", &hex[..8], &hex[8..])
            .parse()
            .unwrap();
        assert!(is_its_own(&id));
        for day in ["2026/12/25", "2026/12/26", "2026/12/27"] {
            let home = tempfile::tempdir().unwrap();
            assert_eq!(transcript_in(home.path(), &id), None);
            let folder = home.path().join("sessions").join(day);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("rollout-2026-12-27T00-30-00-other.jsonl"), "").unwrap();
            assert_eq!(transcript_in(home.path(), &id), None);
            let file = folder.join(format!("rollout-2026-12-27T00-30-00-{id}.jsonl"));
            std::fs::write(&file, "").unwrap();
            assert_eq!(transcript_in(home.path(), &id), Some(file));
        }
        let mine: SessionId = "5cbb1dc4-7a21-4a5e-9d8f-1b1df9d2a5c4".parse().unwrap();
        assert!(!is_its_own(&mine), "a random id is not codex's");
    }
}
