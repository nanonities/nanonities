//! claude headless: `claude -p` with stream-json both ways. Checked against
//! claude 2.1.357, with real calls.
//!
//! One JSON object a line. A line of the user is a `user` message; a turn
//! starts with `system`/`init` and ends with `result`. The rest are control
//! requests, answered by id, in both directions: `initialize` and
//! `interrupt` from here, `can_use_tool` from claude, for each permission.
//! Those arrive only with `--permission-prompt-tool stdio`, a value that
//! `--help` does not list: without it claude denies what it would ask for.

use crate::domain::clock::Timestamp;
use crate::domain::entry::fold;
use crate::domain::limit::UsageLimit;
use crate::domain::slash::Slash;
use crate::harness::driver::{Answer, Ask, Driver, Event, Job, Question, command};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Default)]
pub struct Claude {
    /// The slash commands it runs headless; empty until it said.
    commands: BTreeSet<String>,
    /// Those that act on a terminal of its own.
    terminal: BTreeSet<String>,
    /// The first of these two as claude described them, and the list last
    /// told; `tell` when it was not taken yet.
    described: Vec<Slash>,
    told: Vec<Slash>,
    tell: bool,
    /// The user cut the turn.
    interrupted: bool,
    requests: u32,
    /// The mode changes it has not answered yet, by request id.
    modes: BTreeSet<String>,
    /// The last limit that refused a request of this turn, and whether a
    /// message of the turn failed on one. Only both together end it so.
    refused: Option<UsageLimit>,
    limited: bool,
}

/// The limit a failed `assistant` line names: one of the stream, or of the
/// transcript.
fn limit_of(v: &Value) -> Option<UsageLimit> {
    [&v["quotaLimits"], &v["apiErrorParams"]["rate_limit_info"]]
        .into_iter()
        .find_map(UsageLimit::from_info)
}

fn hit_limit(v: &Value) -> bool {
    v["type"] == "assistant" && v["error"] == "rate_limit"
}

/// The limit that the transcript's last message failed on, not before
/// `since`. `end` may start in the middle of a line.
pub fn last_limit(end: &str, since: Timestamp) -> Option<UsageLimit> {
    let last = end
        .lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|v| (v["type"] == "assistant" || v["type"] == "user") && v["isSidechain"] != true)?;
    let at: Timestamp = last["timestamp"].as_str()?.parse().ok()?;
    limit_of(&last).filter(|_| hit_limit(&last) && at >= since)
}

impl Claude {
    fn control(&mut self, request: Value) -> Vec<String> {
        self.requests += 1;
        vec![
            json!({ "type": "control_request", "request_id": format!("n8s-{}", self.requests), "request": request })
                .to_string(),
        ]
    }
}

/// Puts this `--permission-mode` in claude's command, in place of the one there.
pub fn set_mode(argv: &mut Vec<String>, mode: Option<&str>) {
    if let Some(i) = argv.iter().position(|a| a == "--permission-mode") {
        argv.drain(i..(i + 2).min(argv.len()));
    }
    if let Some(m) = mode {
        argv.splice(1..1, ["--permission-mode".to_string(), m.to_string()]);
    }
}

fn names(v: &Value) -> impl Iterator<Item = String> + '_ {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n.as_str())
        .map(String::from)
}

fn respond(id: &str, response: Value) -> String {
    json!({ "type": "control_response", "response": { "subtype": "success", "request_id": id, "response": response } })
        .to_string()
}

/// All that a tool call would do, to be read before it is allowed.
fn detail(input: &Value) -> String {
    let text = |k: &str| input[k].as_str();
    let mark = |s: &str, m: &str| s.lines().map(|l| format!("{m} {l}\n")).collect::<String>();
    if let Some(c) = text("command") {
        return c.to_string();
    }
    if let Some(p) = text("plan") {
        return p.to_string();
    }
    if let (Some(file), Some(old), Some(new)) = (text("file_path"), text("old_string"), text("new_string")) {
        let all = if input["replace_all"] == true {
            " (every occurrence)"
        } else {
            ""
        };
        return format!("{file}{all}\n{}{}", mark(old, "-"), mark(new, "+"));
    }
    if let (Some(file), Some(content)) = (text("file_path"), text("content")) {
        return format!("{file}\n{}", mark(content, "+"));
    }
    serde_json::to_string_pretty(input).unwrap_or_default()
}

/// What a tool call wants, in plain words, and the rest of it for one line.
fn wants(tool: &str, input: &Value) -> (String, String) {
    let key = if input["file_path"].is_string() {
        "file_path"
    } else {
        "notebook_path"
    };
    let verb = match tool {
        "Bash" => return ("run a command".into(), format!("$ {}", detail(input))),
        "Edit" | "MultiEdit" | "NotebookEdit" => "edit",
        "Write" => "write",
        "Read" => "read",
        _ => "",
    };
    let all = detail(input);
    if let (Some(file), false) = (input[key].as_str(), verb.is_empty()) {
        let short = all
            .strip_prefix(file)
            .map(|s| s.trim_start().to_string())
            .unwrap_or_else(|| {
                let mut rest = input.as_object().cloned().unwrap_or_default();
                rest.remove(key);
                if rest.is_empty() {
                    String::new()
                } else {
                    Value::from(rest).to_string()
                }
            });
        return (format!("{verb} {file}"), short);
    }
    let known = input["command"].is_string() || input["plan"].is_string();
    (format!("use {tool}"), if known { all } else { input.to_string() })
}

fn ask(id: &str, r: &Value) -> Ask {
    let input = &r["input"];
    let tool = r["tool_name"].as_str().unwrap_or("tool");
    let mut ask = Ask {
        id: id.into(),
        data: json!({ "input": input }),
        ..Ask::default()
    };
    if tool == "AskUserQuestion"
        && let Some(all) = input["questions"].as_array()
    {
        let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
        ask.title = "a question".into();
        ask.questions = all
            .iter()
            .map(|q| Question {
                text: s(&q["question"]),
                options: q["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|o| (s(&o["label"]), s(&o["description"])))
                    .collect(),
            })
            .collect();
        return ask;
    }
    ask.call = r["tool_use_id"].as_str().unwrap_or_default().into();
    ask.title = fold(tool, input);
    (ask.wants, ask.short) = wants(tool, input);
    ask.about = input["description"].as_str().unwrap_or_default().into();
    ask.detail = detail(input);
    // claude's own suggested rule is not used: often the exact command,
    // which never comes again. Out of its sandbox, a command is more than
    // its text.
    ask.command = input["command"].as_str().map(String::from);
    ask.lasting = tool == "Bash" && input["dangerouslyDisableSandbox"] != true;
    ask.personal = matches!(tool, "ExitPlanMode" | "AskUserQuestion");
    ask
}

fn job(v: &Value) -> Job {
    let line = |k: &str| {
        v[k].as_str()
            .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|s| !s.is_empty())
    };
    Job {
        name: line("description")
            .or(line("task_type"))
            .unwrap_or_else(|| "a job".into()),
        since: v["start_time"]
            .as_u64()
            .map_or_else(crate::domain::clock::seconds, |ms| ms / 1000),
        shell: v["task_type"] == "local_bash",
    }
}

impl Driver for Claude {
    fn argv(&self, mut argv: Vec<String>, known: bool) -> Vec<String> {
        // A session that ended before its first turn cannot be resumed.
        if !known && let Some(a) = argv.iter_mut().find(|a| *a == "--resume") {
            *a = "--session-id".into();
        }
        let flags = [
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--permission-prompt-tool",
            "stdio",
        ];
        argv.splice(1..1, flags.map(String::from));
        argv
    }

    fn hello(&mut self) -> Vec<String> {
        self.control(json!({ "subtype": "initialize" }))
    }

    fn refuse(&self, line: &str) -> Option<String> {
        let name = command(line)?;
        if matches!(name, "clear" | "reset" | "new") {
            return Some(format!(
                "/{name}: a new chat is alt+shift+n; this one keeps its session."
            ));
        }
        let runs = self.commands.is_empty() || self.commands.contains(name);
        (!runs || self.terminal.contains(name))
            .then(|| format!("/{name} needs claude's own screen: alt+shift+r opens it."))
    }

    fn commands(&mut self) -> Option<Vec<Slash>> {
        std::mem::take(&mut self.tell).then(|| self.told.clone())
    }

    fn line(&mut self, text: &str) -> Vec<String> {
        self.interrupted = false;
        self.refused = None;
        self.limited = false;
        vec![json!({ "type": "user", "message": { "role": "user", "content": text } }).to_string()]
    }

    fn interrupt(&mut self) -> Vec<String> {
        self.interrupted = true;
        self.control(json!({ "subtype": "interrupt" }))
    }

    fn mode(&mut self, mode: &str) -> Vec<String> {
        let out = self.control(json!({ "subtype": "set_permission_mode", "mode": mode }));
        self.modes.insert(format!("n8s-{}", self.requests));
        out
    }

    fn answer(&mut self, ask: &Ask, answer: &Answer) -> Vec<String> {
        let mut input = ask.data["input"].clone();
        let response = match answer {
            Answer::Deny => {
                json!({ "behavior": "deny", "message": "The user said no to this. Ask what to do instead, or go on without it." })
            }
            Answer::Allow => json!({ "behavior": "allow", "updatedInput": input }),
            Answer::Replies(replies) => {
                let answers: serde_json::Map<String, Value> = ask
                    .questions
                    .iter()
                    .zip(replies)
                    .map(|(q, r)| (q.text.clone(), json!(r)))
                    .collect();
                input["answers"] = answers.into();
                json!({ "behavior": "allow", "updatedInput": input })
            }
        };
        vec![respond(&ask.id, response)]
    }

    fn read(&mut self, line: &str) -> (Vec<Event>, Vec<String>) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return Default::default();
        };
        // A subagent's own messages are not part of the chat.
        if !v["parent_tool_use_id"].is_null() {
            return Default::default();
        }
        if hit_limit(&v) {
            self.limited = true;
            self.refused = limit_of(&v).or(self.refused);
        }
        let id = v["request_id"].as_str().unwrap_or_default();
        let events = match v["type"].as_str().unwrap_or_default() {
            "control_response"
                if v["response"]["request_id"]
                    .as_str()
                    .is_some_and(|id| self.modes.remove(id)) =>
            {
                let why = v["response"]["error"].as_str().unwrap_or("no reason given");
                let failed = v["response"]["subtype"] == "error";
                failed
                    .then(|| Event::Note(format!("claude did not change its permission mode: {why}")))
                    .into_iter()
                    .collect()
            }
            "control_response" => {
                let commands = &v["response"]["response"]["commands"];
                if let Some(all) = commands.as_array() {
                    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
                    self.described = all
                        .iter()
                        .map(|c| Slash::new(&text(&c["name"]), &text(&c["argumentHint"]), &text(&c["description"])))
                        .filter(|c| !c.name.is_empty())
                        .collect();
                    self.commands = all
                        .iter()
                        .flat_map(|c| names(&c["aliases"]).chain(c["name"].as_str().map(String::from)))
                        .collect();
                }
                // The first answer is to `initialize`, whatever it says.
                vec![Event::Ready]
            }
            "control_request" if v["request"]["subtype"] == "can_use_tool" => vec![Event::Ask(ask(id, &v["request"]))],
            "control_request" => {
                let no = json!({ "type": "control_response", "response": { "subtype": "error", "request_id": id, "error": "not supported by n8s" } });
                return (Vec::new(), vec![no.to_string()]);
            }
            "control_cancel_request" => vec![Event::Unasked(id.to_string())],
            "system" if v["subtype"] == "init" => {
                self.terminal = names(&v["terminal_slash_commands"]).collect();
                let mut now = self.described.clone();
                for name in &self.terminal {
                    match now.iter_mut().find(|c| c.name == *name) {
                        Some(c) => c.screen = true,
                        // Of an alias, the command itself is in the list.
                        None if self.commands.contains(name) => {}
                        None => now.push(Slash {
                            screen: true,
                            ..Slash::new(name, "", "")
                        }),
                    }
                }
                self.tell = self.tell || now != self.told;
                self.told = now;
                vec![Event::Began]
            }
            "system" if v["subtype"] == "background_tasks_changed" => vec![Event::Jobs(
                v["tasks"].as_array().into_iter().flatten().map(job).collect(),
            )],
            "system" if v["subtype"] == "compact_boundary" => vec![Event::Tool("context compacted".into())],
            "rate_limit_event" => {
                self.refused = UsageLimit::from_info(&v["rate_limit_info"]).or(self.refused);
                Vec::new()
            }
            "stream_event" => {
                let d = &v["event"]["delta"];
                d["text"]
                    .as_str()
                    .filter(|_| d["type"] == "text_delta")
                    .map(|t| Event::Text(t.to_string()))
                    .into_iter()
                    .collect()
            }
            "assistant" => v["message"]["content"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|b| match b["type"].as_str().unwrap_or_default() {
                    "text" => Some(b["text"].as_str().unwrap_or_default().trim())
                        .filter(|t| !t.is_empty())
                        .map(|t| Event::Said(t.to_string()))
                        .into_iter()
                        .collect(),
                    "tool_use" => {
                        let line = fold(b["name"].as_str().unwrap_or("tool"), &b["input"]);
                        let id = b["id"].as_str().map(|id| Event::Started(id.into(), line.clone()));
                        std::iter::once(Event::Tool(line)).chain(id).collect()
                    }
                    _ => Vec::new(),
                })
                .collect(),
            // The results of its calls come as messages of the user.
            "user" => v["message"]["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|b| b["type"] == "tool_result")
                .filter_map(|b| Some(Event::Finished(b["tool_use_id"].as_str()?.into())))
                .collect(),
            "result" => {
                let interrupted = std::mem::take(&mut self.interrupted);
                // A turn that claude begins by itself has its own.
                let (limited, refused) = (std::mem::take(&mut self.limited), self.refused.take());
                let error = (v["is_error"] == true && !interrupted).then(|| {
                    let all: Vec<String> = names(&v["errors"]).collect();
                    let text = v["result"].as_str().map(String::from).unwrap_or(all.join("; "));
                    if text.is_empty() {
                        "the turn failed".to_string()
                    } else {
                        text
                    }
                });
                let limit = refused.filter(|_| limited && error.is_some());
                vec![Event::Ended {
                    interrupted,
                    error,
                    limit,
                }]
            }
            _ => Vec::new(),
        };
        (events, Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(c: &mut Claude, v: Value) -> Event {
        let (mut e, out) = c.read(&v.to_string());
        assert!(out.is_empty() && e.len() == 1, "{e:?} {out:?}");
        e.remove(0)
    }

    #[test]
    fn the_command_is_headless_and_asks_over_stdio() {
        let argv = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let a = Claude::default().argv(argv(&["claude", "--resume", "S", "--model", "opus"]), true);
        assert_eq!(a[..2], ["claude", "-p"]);
        assert!(a.windows(2).any(|w| w == ["--permission-prompt-tool", "stdio"]));
        assert_eq!(a[a.len() - 4..], ["--resume", "S", "--model", "opus"]);
        let a = Claude::default().argv(argv(&["claude", "--resume", "S"]), false);
        assert_eq!(a[a.len() - 2..], ["--session-id", "S"]);
    }

    const FIVE_HOUR: &str = r#"{"status":"rejected","resetsAt":1798137600,"rateLimitType":"five_hour"}"#;

    fn info() -> Value {
        serde_json::from_str(FIVE_HOUR).unwrap()
    }

    /// How a turn ends that got these lines.
    fn ends(lines: &[Value]) -> Option<UsageLimit> {
        let mut c = Claude::default();
        c.line("go");
        for l in lines {
            c.read(&l.to_string());
        }
        let end = json!({"type":"result","subtype":"success","is_error":true,"result":"failed"});
        match one(&mut c, end) {
            Event::Ended { limit, .. } => limit,
            e => panic!("{e:?}"),
        }
    }

    #[test]
    fn a_turn_ends_on_a_usage_limit_and_not_on_an_overload() {
        let event = json!({"type":"rate_limit_event","rate_limit_info":info()});
        let failed = |error: &str| json!({"type":"assistant","error":error,"message":{"content":[]}});
        let limit = UsageLimit::from_info(&info());
        assert_eq!(ends(&[event.clone(), failed("rate_limit")]), limit);
        let whole = json!({"type":"assistant","error":"rate_limit","quotaLimits":info(),"message":{"content":[]}});
        assert_eq!(ends(&[whole]), limit);
        assert_eq!(ends(&[event, failed("server_error")]), None, "a 529");
        assert_eq!(ends(&[failed("rate_limit")]), None, "a short 429");
    }

    #[test]
    fn the_transcript_says_it_with_its_last_message() {
        let failed = json!({"type":"assistant","timestamp":"2026-12-24T16:26:07.846Z","error":"rate_limit","quotaLimits":info()});
        let user = json!({"type":"user","timestamp":"2026-12-24T16:27:00.000Z"});
        let since = |t: &str| t.parse::<Timestamp>().unwrap();
        let before = since("2026-12-24T16:26:00Z");
        let text = format!("half a line}}\n{failed}\n{{\"type\":\"system\"}}\n");
        assert_eq!(last_limit(&text, before), UsageLimit::from_info(&info()));
        assert_eq!(
            last_limit(&text, since("2026-12-24T16:27:00Z")),
            None,
            "an older turn's"
        );
        assert_eq!(last_limit(&format!("{text}{user}\n"), before), None);
    }

    #[test]
    fn a_call_starts_with_its_message_and_ends_with_its_result() {
        let mut c = Claude::default();
        let mut read = |v: Value| c.read(&v.to_string()).0;
        let bash = |id: &str, d: &str| json!({"type":"tool_use","id":id,"name":"Bash","input":{"description":d}});
        let two = json!([bash("a", "One"), bash("b", "Two")]);
        assert_eq!(
            read(json!({"type":"assistant","message":{"content":two},"parent_tool_use_id":null})),
            [
                Event::Tool("Bash: One".into()),
                Event::Started("a".into(), "Bash: One".into()),
                Event::Tool("Bash: Two".into()),
                Event::Started("b".into(), "Bash: Two".into()),
            ]
        );
        let result = |parent: Value| json!({"type":"user","message":{"role":"user","content":[{"tool_use_id":"b","type":"tool_result","content":"x"}]},"parent_tool_use_id":parent});
        assert_eq!(read(result(json!("t"))), [], "a subagent's");
        assert_eq!(read(result(Value::Null)), [Event::Finished("b".into())]);
        assert_eq!(
            read(json!({"type":"user","message":{"role":"user","content":"hi"}})),
            []
        );
    }

    /// Lines as claude 2.1.357 wrote them, cut to what is read.
    #[test]
    fn a_turn_streams_calls_a_tool_and_ends() {
        let mut c = Claude::default();
        assert_eq!(
            one(
                &mut c,
                json!({"type":"control_response","response":{"subtype":"success","request_id":"n8s-1","response":{"commands":[{"name":"usage","aliases":["cost"]},{"name":"doctor"}]}}})
            ),
            Event::Ready
        );
        assert_eq!(
            one(
                &mut c,
                json!({"type":"system","subtype":"init","terminal_slash_commands":["doctor"]})
            ),
            Event::Began
        );
        let told = c.commands().unwrap();
        assert_eq!(
            told.iter().map(|s| (s.name.as_str(), s.screen)).collect::<Vec<_>>(),
            [("usage", false), ("doctor", true)]
        );
        assert_eq!(c.commands(), None, "once");
        assert_eq!(
            one(
                &mut c,
                json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hel"}},"parent_tool_use_id":null})
            ),
            Event::Text("Hel".into())
        );
        assert_eq!(
            one(
                &mut c,
                json!({"type":"assistant","message":{"content":[{"type":"text","text":"Hello"}]},"parent_tool_use_id":null})
            ),
            Event::Said("Hello".into())
        );
        assert_eq!(
            one(
                &mut c,
                json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"ls","description":"List"}}]}})
            ),
            Event::Tool("Bash: List".into())
        );
        assert_eq!(c.read(&json!({"type":"assistant","message":{"content":[{"type":"text","text":"sub"}]},"parent_tool_use_id":"t"}).to_string()).0, []);
        assert_eq!(
            one(
                &mut c,
                json!({"type":"result","subtype":"success","is_error":false,"result":"Hello"})
            ),
            Event::Ended {
                interrupted: false,
                error: None,
                limit: None,
            }
        );
        assert_eq!(
            one(
                &mut c,
                json!({"type":"result","subtype":"success","is_error":true,"result":"no credit"})
            ),
            Event::Ended {
                interrupted: false,
                error: Some("no credit".into()),
                limit: None,
            }
        );
        assert!(c.interrupt()[0].contains(r#""subtype":"interrupt""#));
        assert_eq!(
            one(
                &mut c,
                json!({"type":"result","subtype":"error_during_execution","is_error":true,"errors":["[ede_diagnostic]"]})
            ),
            Event::Ended {
                interrupted: true,
                error: None,
                limit: None,
            }
        );

        assert_eq!(c.refuse("/cost"), None);
        assert_eq!(c.refuse("/home/v is a path"), None);
        assert!(c.refuse("/resume").unwrap().contains("alt+shift+r"));
        assert!(c.refuse("/doctor").is_some() && c.refuse("/clear").unwrap().contains("alt+shift+n"));
    }

    /// As claude 2.1.358 wrote it.
    #[test]
    fn the_jobs_in_the_background_are_listed_whole() {
        let mut c = Claude::default();
        let tasks = |t: Value| json!({"type":"system","subtype":"background_tasks_changed","tasks":t});
        let e = one(
            &mut c,
            tasks(json!([
                {"task_id":"b1","task_type":"local_bash","description":"Nap\n now","start_time":1798189894572u64},
                {"task_id":"b2","task_type":"local_bash","description":"","start_time":1798189895000u64},
            ])),
        );
        let job = |name: &str, since| Job {
            name: name.into(),
            since,
            shell: true,
        };
        assert_eq!(
            e,
            Event::Jobs(vec![job("Nap now", 1798189894), job("local_bash", 1798189895)])
        );
        assert_eq!(one(&mut c, tasks(json!([]))), Event::Jobs(Vec::new()));
    }

    #[test]
    fn the_mode_changes_while_it_runs_and_a_failure_is_told() {
        let mut c = Claude::default();
        c.hello();
        let sent: Value = serde_json::from_str(&c.mode("auto")[0]).unwrap();
        assert_eq!(
            (&sent["request_id"], &sent["request"]),
            (&json!("n8s-2"), &json!({"subtype":"set_permission_mode","mode":"auto"}))
        );
        let done = json!({"type":"control_response","response":{"subtype":"success","request_id":"n8s-2","response":{"mode":"auto"}}}).to_string();
        assert_eq!(c.read(&done).0, [], "it is not the answer to `initialize`");
        c.mode("auto");
        let e = one(
            &mut c,
            json!({"type":"control_response","response":{"subtype":"error","request_id":"n8s-3","error":"not here"}}),
        );
        assert_eq!(
            e,
            Event::Note("claude did not change its permission mode: not here".into())
        );

        let mut argv: Vec<String> = ["claude", "-p", "--permission-mode", "auto", "--resume", "S"]
            .map(String::from)
            .into();
        set_mode(&mut argv, Some("default"));
        assert_eq!(argv, ["claude", "--permission-mode", "default", "-p", "--resume", "S"]);
        set_mode(&mut argv, None);
        assert_eq!(argv, ["claude", "-p", "--resume", "S"]);
    }

    #[test]
    fn a_permission_tells_all_and_saves_no_rule() {
        let mut c = Claude::default();
        let suggestions = json!([
            {"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"touch a.txt"}],"behavior":"allow","destination":"localSettings"},
            {"type":"setMode","mode":"acceptEdits","destination":"session"}]);
        let input = json!({"command":"touch a.txt\nrm b","description":"Create a file"});
        let e = one(
            &mut c,
            json!({"type":"control_request","request_id":"R","request":{"subtype":"can_use_tool","tool_name":"Bash","input":input,"permission_suggestions":suggestions}}),
        );
        let Event::Ask(a) = e else { panic!("{e:?}") };
        assert_eq!(
            (a.id.as_str(), a.title.as_str(), a.detail.as_str()),
            ("R", "Bash: Create a file", "touch a.txt\nrm b")
        );
        assert_eq!(
            (a.wants.as_str(), a.about.as_str(), a.short.as_str()),
            ("run a command", "Create a file", "$ touch a.txt\nrm b")
        );
        assert_eq!(
            (a.command.as_deref(), a.lasting, a.personal),
            (Some("touch a.txt\nrm b"), true, false)
        );
        let sent = |c: &mut Claude, a: &Ask, x: Answer| {
            serde_json::from_str::<Value>(&c.answer(a, &x)[0]).unwrap()["response"].clone()
        };
        let r = sent(&mut c, &a, Answer::Allow);
        assert_eq!(
            (&r["request_id"], &r["response"]["updatedInput"]),
            (&json!("R"), &input)
        );
        assert!(
            r["response"].get("updatedPermissions").is_none(),
            "n8s keeps the approvals"
        );
        let of = |tool: &str, input: Value| ask("X", &json!({"tool_name":tool,"input":input}));
        assert!(of("ExitPlanMode", json!({"plan":"p"})).personal);
        assert!(!of("Bash", json!({"command":"ls","dangerouslyDisableSandbox":true})).lasting);
        assert!(!of("Edit", json!({"file_path":"/a","old_string":"x","new_string":"z"})).lasting);
        assert_eq!(sent(&mut c, &a, Answer::Deny)["response"]["behavior"], "deny");
        assert_eq!(
            one(&mut c, json!({"type":"control_cancel_request","request_id":"R"})),
            Event::Unasked("R".into())
        );
        let (_, back) =
            c.read(&json!({"type":"control_request","request_id":"H","request":{"subtype":"mcp_message"}}).to_string());
        assert!(back[0].contains("error"), "never left waiting");
    }

    #[test]
    fn a_question_is_answered_by_its_text() {
        let mut c = Claude::default();
        let input =
            json!({"questions":[{"question":"Tea or coffee?","options":[{"label":"Tea","description":"hot"}]}]});
        let e = one(
            &mut c,
            json!({"type":"control_request","request_id":"Q","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":input}}),
        );
        let Event::Ask(a) = e else { panic!("{e:?}") };
        assert_eq!(
            a.questions,
            [Question {
                text: "Tea or coffee?".into(),
                options: vec![("Tea".into(), "hot".into())]
            }]
        );
        assert!(
            c.answer(&a, &Answer::Replies(vec!["Tea".into()]))[0].contains(r#""answers":{"Tea or coffee?":"Tea"}"#)
        );
    }

    #[test]
    fn an_edit_is_shown_as_what_goes_and_what_comes() {
        assert_eq!(
            detail(&json!({"file_path":"/a","old_string":"x\ny","new_string":"z"})),
            "/a\n- x\n- y\n+ z\n"
        );
        assert_eq!(detail(&json!({"file_path":"/a","content":"z"})), "/a\n+ z\n");
    }

    #[test]
    fn what_a_call_wants_is_told_in_plain_words() {
        let w = |tool: &str, input: Value| wants(tool, &input);
        let two = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            w("Edit", json!({"file_path":"/a","old_string":"x","new_string":"z"})),
            two("edit /a", "- x\n+ z\n")
        );
        let all = json!({"file_path":"/a","old_string":"x","new_string":"z","replace_all":true});
        assert_eq!(w("Edit", all), two("edit /a", "(every occurrence)\n- x\n+ z\n"));
        assert_eq!(
            w("Write", json!({"file_path":"/a","content":"z"})),
            two("write /a", "+ z\n")
        );
        assert_eq!(w("Read", json!({"file_path":"/a"})), two("read /a", ""));
        assert_eq!(
            w("Read", json!({"file_path":"/a","limit":5})),
            two("read /a", r#"{"limit":5}"#)
        );
        assert_eq!(
            w("WebFetch", json!({"url":"http://x"})),
            two("use WebFetch", r#"{"url":"http://x"}"#)
        );
    }
}
