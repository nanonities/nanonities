//! pi headless: `pi --mode rpc`. Checked against pi 1.11.0, its docs
//! (`docs/rpc*.md`, `docs/json.md`) and a run with a fake local provider.
//!
//! One JSON object a line. A line of the user is a `prompt` command, whose
//! response says whether pi took it; a slash command of an extension runs
//! inside it. One line may take several agent runs (a retry, a compaction):
//! only `agent_settled` ends the turn. pi asks no permissions; what waits
//! for the user is an extension's dialog. An abort does not close an open
//! dialog, and would wait for it: n8s cancels it too.

use crate::domain::clock::seconds;
use crate::domain::entry::fold;
use crate::domain::limit::UsageLimit;
use crate::domain::slash::Slash;
use crate::harness::driver::{Answer, Ask, Driver, Event, Question, command};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// pi's own commands that its protocol has a request for.
const OWN: [&str; 3] = ["compact", "model", "thinking"];
/// Its other ones, which need its own screen (pi 1.11.0, `slash-commands.js`);
/// its protocol does not list them.
const SCREEN: [(&str, &str); 18] = [
    ("settings", "its settings"),
    ("tree", "go to another branch of the session"),
    ("scoped-models", "the models its key goes through"),
    ("export", "write the session to a file"),
    ("import", "take a session from a file"),
    ("share", "share the session"),
    ("bug", "report a bug to pi's developers"),
    ("copy", "copy the last reply"),
    ("name", "name the session"),
    ("session", "about the session"),
    ("changelog", "what changed in pi"),
    ("hotkeys", "its keys"),
    ("fork", "a new session from an earlier line"),
    ("clone", "a copy of the session"),
    ("trust", "trust the project"),
    ("resume", "another session"),
    ("reload", "read its extensions and settings again"),
    ("quit", "end pi"),
];
/// The longest line made of what an extension or a failed try says.
const TOLD_MAX: usize = 200;

#[derive(Default)]
pub struct Pi {
    /// The commands of extensions, templates and skills.
    commands: BTreeSet<String>,
    /// All it has, until they are taken.
    told: Option<Vec<Slash>>,
    requests: u32,
    /// The request of the last line, until pi answers it.
    open: Option<String>,
    /// An agent run goes on.
    run: bool,
    /// The user cut the turn.
    interrupted: bool,
    error: Option<String>,
    /// The text being written.
    text: Option<String>,
    /// The dialogs that wait, and when pi gives up on each. It does not say
    /// when it does.
    dialogs: Vec<(String, Option<Instant>)>,
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

pub(super) fn one_line(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(TOLD_MAX)
        .collect()
}

fn cancel(id: &str) -> String {
    json!({ "type": "extension_ui_response", "id": id, "cancelled": true }).to_string()
}

/// `provider/id` as pi's protocol takes it.
fn model(line: &str) -> Option<(&str, &str)> {
    line.split_whitespace().nth(1)?.split_once('/')
}

/// An extension's dialog. An option is chosen by its key, its text or its
/// number: pi must get one of them, so anything else cancels.
fn ask(v: &Value) -> Option<Ask> {
    let method = s(&v["method"]);
    let within = v["timeout"]
        .as_u64()
        .map(|ms| format!(" (within {} s)", ms.div_ceil(1000)))
        .unwrap_or_default();
    let title = format!("{}{within}", s(&v["title"]).trim());
    let mut ask = Ask {
        id: s(&v["id"]).into(),
        title: title.clone(),
        data: json!({ "method": method }),
        ..Ask::default()
    };
    let mut q = Question {
        text: title,
        options: Vec::new(),
    };
    let more = |q: &mut Question, k: &str| {
        if !s(&v[k]).trim().is_empty() {
            q.text.push_str(&format!("\n{}", s(&v[k])));
        }
    };
    match method {
        "confirm" => {
            ask.detail = s(&v["message"]).into();
            return Some(ask);
        }
        "select" => {
            q.options = v["options"]
                .as_array()?
                .iter()
                .map(|o| (s(o).to_string(), String::new()))
                .collect();
            // Only the first nine have a key.
            for (i, (o, _)) in q.options.iter().enumerate().skip(9) {
                q.text.push_str(&format!("\n{} {o}", i + 1));
            }
        }
        "input" => more(&mut q, "placeholder"),
        "editor" => more(&mut q, "prefill"),
        _ => return None,
    }
    ask.questions = vec![q];
    Some(ask)
}

pub(super) fn chosen(options: &[(String, String)], reply: &str) -> Option<String> {
    let r = reply.trim();
    let by_text = options
        .iter()
        .find(|o| o.0 == reply)
        .or_else(|| options.iter().find(|o| o.0.trim().eq_ignore_ascii_case(r)));
    by_text
        .or_else(|| options.get(r.parse::<usize>().ok()?.checked_sub(1)?))
        .map(|o| o.0.clone())
}

impl Pi {
    fn request(&mut self, mut r: Value) -> (String, String) {
        self.requests += 1;
        let id = format!("n8s-{}", self.requests);
        r["id"] = json!(id);
        (id, r.to_string())
    }

    /// Something to tell in the running turn. Outside one it has no place.
    fn tell(&self, text: String) -> Vec<Event> {
        if self.run || self.open.is_some() {
            vec![Event::Tool(one_line(&text))]
        } else {
            Vec::new()
        }
    }

    /// The turn's end, once nothing of it goes on.
    fn done(&mut self) -> Vec<Event> {
        if self.run || self.open.is_some() {
            return Vec::new();
        }
        self.text = None;
        self.dialogs.clear();
        let interrupted = std::mem::take(&mut self.interrupted);
        let error = self.error.take().filter(|_| !interrupted);
        vec![Event::Ended {
            interrupted,
            limit: error.as_deref().and_then(|e| UsageLimit::from_text(e, seconds())),
            error,
        }]
    }

    fn response(&mut self, v: &Value) -> Vec<Event> {
        let (command, ok) = (s(&v["command"]), v["success"] == true);
        if command == "get_commands" {
            self.commands = v["data"]["commands"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| s(&c["name"]).to_string())
                .collect();
            let theirs = v["data"]["commands"].as_array().into_iter().flatten();
            let mut told: Vec<Slash> = theirs
                .map(|c| Slash::new(s(&c["name"]), "", s(&c["description"])))
                .collect();
            let own = [
                Slash::new("model", "<provider/id>", "the model of this chat"),
                Slash::new("compact", "<what to keep>", "make the context of this chat smaller"),
                Slash::new("thinking", "<level>", "off, minimal, low, medium, high, xhigh or max"),
            ];
            let screen = SCREEN.map(|(name, what)| Slash {
                screen: true,
                ..Slash::new(name, "", what)
            });
            for c in own.into_iter().chain(screen) {
                // An extension may take the name.
                if !self.commands.contains(&c.name) {
                    told.push(c);
                }
            }
            self.told = Some(told);
            // Whatever it says, it takes lines now.
            return vec![Event::Ready];
        }
        if self.open.is_none() || v["id"].as_str() != self.open.as_deref() {
            return Vec::new();
        }
        let error = || {
            Some(s(&v["error"]).trim().to_string())
                .filter(|e| !e.is_empty())
                .unwrap_or("pi refused it".into())
        };
        let data = &v["data"];
        let mut events = Vec::new();
        match command {
            // Not in the session: no key for the model, for example.
            "prompt" if !ok => {
                self.open = None;
                (self.run, self.interrupted) = (false, false);
                self.dialogs.clear();
                return vec![Event::Rejected(error())];
            }
            "prompt" if data["disposition"] != "handled" => {
                self.run = true;
                events.push(Event::Began);
            }
            _ if !ok => self.error = Some(error()),
            "set_model" => events = self.tell(format!("model: {}/{}", s(&data["provider"]), s(&data["id"]))),
            "set_thinking_level" => events = self.tell("thinking level set".into()),
            _ => {}
        }
        self.open = None;
        events.extend(self.done());
        events
    }

    fn update(&mut self, e: &Value) -> Vec<Event> {
        match s(&e["type"]) {
            "text_delta" => {
                let more = s(&e["delta"]);
                self.text.get_or_insert_default().push_str(more);
                vec![Event::Text(more.to_string())]
            }
            "text_end" => {
                self.text = None;
                let t = s(&e["content"]).trim();
                if t.is_empty() {
                    Vec::new()
                } else {
                    vec![Event::Said(t.to_string())]
                }
            }
            "toolcall_end" => vec![Event::Tool(fold(
                s(&e["toolCall"]["name"]),
                &e["toolCall"]["arguments"],
            ))],
            _ => Vec::new(),
        }
    }
}

impl Driver for Pi {
    fn argv(&self, mut argv: Vec<String>, _: bool) -> Vec<String> {
        // `--session-id` finds the session or creates it.
        argv.splice(1..1, ["--mode", "rpc"].map(String::from));
        argv
    }

    fn hello(&mut self) -> Vec<String> {
        vec![self.request(json!({ "type": "get_commands" })).1]
    }

    fn refuse(&self, line: &str) -> Option<String> {
        let name = command(line)?;
        if self.commands.contains(name) {
            return None;
        }
        if matches!(name, "clear" | "reset" | "new") {
            return Some(format!(
                "/{name}: a new chat is alt+shift+n; this one keeps its session."
            ));
        }
        let args = line.split_whitespace().count() - 1;
        match name {
            "model" if model(line).is_none() => {
                Some("/model needs a provider/id here; alt+shift+r opens pi's own screen, which has a list.".into())
            }
            "thinking" if args != 1 => {
                Some("/thinking needs a level here: off, minimal, low, medium, high, xhigh or max.".into())
            }
            _ if OWN.contains(&name) => None,
            _ => Some(format!("/{name} needs pi's own screen: alt+shift+r opens it.")),
        }
    }

    fn commands(&mut self) -> Option<Vec<Slash>> {
        self.told.take()
    }

    fn line(&mut self, text: &str) -> Vec<String> {
        let text = text.trim();
        (self.interrupted, self.error) = (false, None);
        let own = command(text).filter(|c| !self.commands.contains(*c));
        let args = text.split_once(char::is_whitespace).map_or("", |(_, a)| a.trim());
        let r = match own {
            Some("compact") if args.is_empty() => json!({ "type": "compact" }),
            Some("compact") => json!({ "type": "compact", "customInstructions": args }),
            Some("thinking") => json!({ "type": "set_thinking_level", "level": args }),
            Some("model") => {
                let (provider, id) = model(text).unwrap_or_default();
                json!({ "type": "set_model", "provider": provider, "modelId": id })
            }
            // An extension may have started a run of its own just before:
            // then the line comes after it. Of no effect otherwise.
            _ => json!({ "type": "prompt", "message": text, "streamingBehavior": "followUp" }),
        };
        let (id, line) = self.request(r);
        self.open = Some(id);
        vec![line]
    }

    fn interrupt(&mut self) -> Vec<String> {
        self.interrupted = true;
        // The abort first: a cancelled dialog alone would let the turn go on.
        let abort = self.request(json!({ "type": "abort" })).1;
        std::iter::once(abort)
            .chain(self.dialogs.drain(..).map(|(id, _)| cancel(&id)))
            .collect()
    }

    fn answer(&mut self, ask: &Ask, answer: &Answer) -> Vec<String> {
        self.dialogs.retain(|(id, _)| *id != ask.id);
        let confirm = ask.data["method"] == "confirm";
        let value = match answer {
            Answer::Replies(r) => r.first().and_then(|r| match ask.questions.first() {
                Some(q) if !q.options.is_empty() => chosen(&q.options, r),
                _ => Some(r.clone()),
            }),
            _ => None,
        };
        vec![match value {
            _ if confirm => {
                json!({ "type": "extension_ui_response", "id": ask.id, "confirmed": *answer == Answer::Allow })
                    .to_string()
            }
            Some(v) => json!({ "type": "extension_ui_response", "id": ask.id, "value": v }).to_string(),
            None => cancel(&ask.id),
        }]
    }

    fn read(&mut self, line: &str) -> (Vec<Event>, Vec<String>) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return Default::default();
        };
        let mut events = Vec::new();
        let now = Instant::now();
        self.dialogs.retain(|(id, end)| {
            let over = end.is_some_and(|e| e <= now);
            if over {
                events.push(Event::Unasked(id.clone()));
            }
            !over
        });
        events.extend(match s(&v["type"]) {
            "response" => self.response(&v),
            "agent_start" => {
                self.run = true;
                vec![Event::Began]
            }
            "agent_settled" => {
                self.run = false;
                self.interrupted |= v["aborted"] == true;
                self.done()
            }
            "tool_execution_start" => vec![Event::Started(
                s(&v["toolCallId"]).into(),
                fold(s(&v["toolName"]), &v["args"]),
            )],
            "tool_execution_end" => vec![Event::Finished(s(&v["toolCallId"]).into())],
            "message_update" => self.update(&v["assistantMessageEvent"]),
            "message_end" if v["message"]["role"] == "assistant" => {
                // A later try that works takes the error back.
                let m = &v["message"];
                self.error = (m["stopReason"] == "error").then(|| {
                    Some(s(&m["errorMessage"]).to_string())
                        .filter(|e| !e.is_empty())
                        .unwrap_or("the turn failed".into())
                });
                // A text cut short is whole too: the next one is not added to it.
                let cut_short = self.text.take().filter(|t| !t.trim().is_empty());
                cut_short
                    .map(|t| Event::Said(t.trim().to_string()))
                    .into_iter()
                    .collect()
            }
            "auto_retry_start" => self.tell(format!(
                "try {} of {} failed: {}",
                v["attempt"],
                v["maxAttempts"],
                s(&v["errorMessage"])
            )),
            "compaction_start" if v["reason"] == "manual" => vec![Event::Began],
            "compaction_end" if v["result"].is_object() => self.tell("context compacted".into()),
            "extension_error" => self.tell(format!("extension error: {}", s(&v["error"]))),
            "extension_ui_request" => match ask(&v) {
                Some(a) => {
                    let end = v["timeout"].as_u64().map(|ms| now + Duration::from_millis(ms));
                    self.dialogs.push((a.id.clone(), end));
                    vec![Event::Ask(a)]
                }
                None if v["method"] == "notify" => self.tell(s(&v["message"]).to_string()),
                None => Vec::new(),
            },
            _ => Vec::new(),
        });
        (events, Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(p: &mut Pi, lines: &[Value]) -> Vec<Event> {
        lines.iter().flat_map(|v| p.read(&v.to_string()).0).collect()
    }

    fn sent(lines: Vec<String>) -> Value {
        assert_eq!(lines.len(), 1, "{lines:?}");
        serde_json::from_str(&lines[0]).unwrap()
    }

    fn ready() -> Pi {
        let mut p = Pi::default();
        assert_eq!(sent(p.hello())["type"], "get_commands");
        let e = all(
            &mut p,
            &[
                json!({"id":"n8s-1","type":"response","command":"get_commands","success":true,"data":{"commands":[{"name":"ask"},{"name":"skill:x"}]}}),
            ],
        );
        assert_eq!(e, [Event::Ready]);
        let told = p.commands().unwrap();
        let screen = |name: &str| told.iter().find(|s| s.name == name).map(|s| s.screen);
        assert_eq!(
            [screen("ask"), screen("thinking"), screen("tree")],
            [Some(false), Some(false), Some(true)]
        );
        assert_eq!(p.commands(), None, "once");
        p
    }

    fn taken(id: &str, how: &str) -> Value {
        json!({"id":id,"type":"response","command":"prompt","success":true,"data":{"disposition":how}})
    }

    fn update(e: Value) -> Value {
        json!({"type":"message_update","assistantMessageEvent":e})
    }

    const NONE: Event = Event::Ended {
        interrupted: false,
        error: None,
        limit: None,
    };

    /// Lines as pi 1.11.0 wrote them, cut to what is read.
    #[test]
    fn a_turn_streams_calls_a_tool_and_ends_when_settled() {
        let mut p = ready();
        let l = sent(p.line("look"));
        assert_eq!(
            (&l["type"], &l["message"], &l["id"]),
            (&json!("prompt"), &json!("look"), &json!("n8s-2"))
        );
        let e = all(
            &mut p,
            &[
                taken("n8s-2", "started"),
                json!({"type":"message_end","message":{"role":"user","content":[{"type":"text","text":"look"}]}}),
                update(json!({"type":"text_delta","contentIndex":0,"delta":"Let me "})),
                update(json!({"type":"toolcall_start","contentIndex":1,"id":"c1","toolName":"bash"})),
                update(json!({"type":"text_end","contentIndex":0,"content":"Let me look."})),
                update(
                    json!({"type":"toolcall_end","contentIndex":1,"toolCall":{"name":"bash","arguments":{"command":"ls"}}}),
                ),
                json!({"type":"message_end","message":{"role":"assistant","stopReason":"toolUse"}}),
                json!({"type":"tool_execution_start","toolCallId":"c1","toolName":"bash","args":{"command":"ls"}}),
                json!({"type":"tool_execution_end","toolCallId":"c1","toolName":"bash","result":{},"isError":false}),
                json!({"type":"agent_end","messages":[],"willRetry":false}),
            ],
        );
        assert_eq!(
            e,
            [
                Event::Began,
                Event::Text("Let me ".into()),
                Event::Said("Let me look.".into()),
                Event::Tool("bash: ls".into()),
                Event::Started("c1".into(), "bash: ls".into()),
                Event::Finished("c1".into())
            ]
        );
        assert_eq!(all(&mut p, &[json!({"type":"agent_settled","aborted":false})]), [NONE]);
    }

    #[test]
    fn a_retry_is_the_same_turn_and_takes_the_error_back() {
        let mut p = ready();
        p.line("x");
        let failed =
            json!({"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":"529"}});
        let e = all(
            &mut p,
            &[
                taken("n8s-2", "started"),
                update(json!({"type":"text_delta","delta":"Hal"})),
                failed.clone(),
                json!({"type":"agent_end","willRetry":true}),
                json!({"type":"auto_retry_start","attempt":1,"maxAttempts":3,"errorMessage":"529"}),
                json!({"type":"agent_start"}),
            ],
        );
        assert_eq!(
            e[2..],
            [
                Event::Said("Hal".into()),
                Event::Tool("try 1 of 3 failed: 529".into()),
                Event::Began
            ]
        );
        let good = json!({"type":"message_end","message":{"role":"assistant","stopReason":"stop"}});
        assert_eq!(
            all(&mut p, &[good, json!({"type":"agent_settled","aborted":false})]),
            [NONE]
        );
        p.line("y");
        let e = all(
            &mut p,
            &[
                taken("n8s-3", "started"),
                failed,
                json!({"type":"agent_settled","aborted":false}),
            ],
        );
        assert_eq!(
            e.last(),
            Some(&Event::Ended {
                interrupted: false,
                error: Some("529".into()),
                limit: None,
            })
        );
    }

    #[test]
    fn a_turn_that_ends_at_a_usage_limit_names_it() {
        let mut p = ready();
        p.line("x");
        let text = "403 \"You have run out of credits or need a Grok subscription.\"";
        let failed =
            json!({"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":text}});
        let settled = json!({"type":"agent_settled","aborted":false});
        let e = all(&mut p, &[taken("n8s-2", "started"), failed, settled]);
        assert_eq!(
            e.last(),
            Some(&Event::Ended {
                interrupted: false,
                error: Some(text.into()),
                limit: UsageLimit::from_text(text, 0),
            })
        );
    }

    #[test]
    fn a_line_pi_does_not_take_is_given_back() {
        let mut p = ready();
        p.line("x");
        assert_eq!(
            all(
                &mut p,
                &[json!({"id":"n8s-2","type":"response","command":"prompt","success":false,"error":"No API key"})]
            ),
            [Event::Rejected("No API key".into())]
        );
    }

    #[test]
    fn an_extension_command_ends_when_handled_or_with_the_run_it_started() {
        let mut p = ready();
        assert_eq!(p.refuse("/ask x"), None);
        p.line("/ask x");
        assert_eq!(
            all(
                &mut p,
                &[
                    json!({"type":"extension_ui_request","id":"N","method":"notify","message":"got\nA"}),
                    taken("n8s-2", "handled")
                ]
            ),
            [Event::Tool("got A".into()), NONE]
        );
        p.line("/ask");
        assert_eq!(
            all(&mut p, &[json!({"type":"agent_start"}), taken("n8s-3", "handled")]),
            [Event::Began]
        );
        assert_eq!(all(&mut p, &[json!({"type":"agent_settled","aborted":false})]), [NONE]);
        assert_eq!(
            all(
                &mut p,
                &[json!({"type":"extension_ui_request","id":"N","method":"notify","message":"later"})]
            ),
            [],
            "no turn to tell it in"
        );
    }

    #[test]
    fn pis_own_commands_run_when_its_protocol_has_them() {
        let mut p = ready();
        for (line, want) in [
            ("/compact", json!({"type":"compact"})),
            (
                "/compact keep the plan",
                json!({"type":"compact","customInstructions":"keep the plan"}),
            ),
            (
                "/model fake/a/b",
                json!({"type":"set_model","provider":"fake","modelId":"a/b"}),
            ),
            ("/thinking high", json!({"type":"set_thinking_level","level":"high"})),
        ] {
            assert_eq!(p.refuse(line), None);
            let mut l = sent(p.line(line));
            l.as_object_mut().unwrap().remove("id");
            assert_eq!(l, want);
        }
        assert_eq!((p.refuse("/skill:x a"), p.refuse("/home/v is a path")), (None, None));
        assert!(
            p.refuse("/tree").unwrap().contains("alt+shift+r") && p.refuse("/model").unwrap().contains("alt+shift+r")
        );
        assert!(p.refuse("/new").unwrap().contains("alt+shift+n") && p.refuse("/thinking").is_some());
        p.line("/compact");
        let e = all(
            &mut p,
            &[
                json!({"type":"compaction_start","reason":"manual"}),
                json!({"id":"n8s-6","type":"response","command":"compact","success":false,"error":"Nothing to compact"}),
            ],
        );
        assert_eq!(
            e,
            [
                Event::Began,
                Event::Ended {
                    interrupted: false,
                    error: Some("Nothing to compact".into()),
                    limit: None,
                }
            ]
        );
    }

    fn dialog(p: &mut Pi, v: Value) -> Ask {
        let e = all(p, &[v]);
        let [Event::Ask(a)] = &e[..] else { panic!("{e:?}") };
        a.clone()
    }

    #[test]
    fn dialogs_are_asked_and_an_esc_cancels_them() {
        let mut p = ready();
        p.line("x");
        all(&mut p, &[taken("n8s-2", "started")]);
        let confirm =
            json!({"type":"extension_ui_request","id":"C","method":"confirm","title":"Run?","message":"rm a"});
        let a = dialog(&mut p, confirm.clone());
        assert_eq!(
            (a.title.as_str(), a.detail.as_str(), a.questions.len()),
            ("Run?", "rm a", 0)
        );
        assert_eq!(
            sent(p.answer(&a, &Answer::Allow)),
            json!({"type":"extension_ui_response","id":"C","confirmed":true})
        );
        assert_eq!(sent(p.answer(&a, &Answer::Deny))["confirmed"], false);

        let a = dialog(
            &mut p,
            json!({"type":"extension_ui_request","id":"S","method":"select","title":"Which?","options":["Tea","Coffee"]}),
        );
        assert_eq!(a.questions[0].options[1].0, "Coffee");
        for (reply, value) in [
            ("Tea", json!("Tea")),
            (" coffee", json!("Coffee")),
            ("2", json!("Coffee")),
            ("0", Value::Null),
            ("milk", Value::Null),
        ] {
            let r = sent(p.answer(&a, &Answer::Replies(vec![reply.into()])));
            assert_eq!(
                (&r["value"], r["cancelled"] == true),
                (&value, value.is_null()),
                "{reply}"
            );
        }
        let a = dialog(
            &mut p,
            json!({"type":"extension_ui_request","id":"I","method":"input","title":"Name","placeholder":"yours"}),
        );
        assert_eq!(a.questions[0].text, "Name\nyours");
        assert_eq!(sent(p.answer(&a, &Answer::Replies(vec!["V".into()])))["value"], "V");
        assert_eq!(sent(p.answer(&a, &Answer::Deny))["cancelled"], true);

        dialog(&mut p, confirm);
        let out = p.interrupt();
        assert!(
            out.len() == 2 && out[0].contains("abort") && out[1].contains("cancelled"),
            "{out:?}"
        );
        let e = all(
            &mut p,
            &[
                json!({"type":"message_end","message":{"role":"assistant","stopReason":"aborted","errorMessage":"aborted"}}),
                json!({"type":"agent_settled","aborted":true}),
            ],
        );
        assert_eq!(
            e,
            [Event::Ended {
                interrupted: true,
                error: None,
                limit: None,
            }]
        );
    }

    #[test]
    fn a_dialog_pi_gave_up_on_is_taken_off() {
        let mut p = ready();
        p.line("/ask");
        let a = dialog(
            &mut p,
            json!({"type":"extension_ui_request","id":"T","method":"select","title":"Which?","options":["A"],"timeout":1}),
        );
        assert_eq!(a.title, "Which? (within 1 s)");
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(
            all(&mut p, &[json!({"type":"turn_start"})]),
            [Event::Unasked("T".into())]
        );
    }
}
