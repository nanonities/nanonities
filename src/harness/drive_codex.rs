//! codex headless: `codex app-server`. Checked against codex 0.180.0 and a
//! fake model.
//!
//! JSON-RPC, one object a line, without the `jsonrpc` key. codex gives the
//! session its id, in the response that starts it. The traffic of its
//! subagents comes too, under their own thread: only what they ask the user
//! is taken from it. codex has no hook n8s could use without the user's
//! trust: what the hooks of the others do for shared files is done here, with
//! [`Driver::note`] and [`Driver::edits`].

use crate::domain::limit::{LimitKind, UsageLimit};
use crate::domain::nitty::SessionId;
use crate::domain::slash::Slash;
use crate::harness::INSTRUCTIONS;
use crate::harness::codex::{calls, script};
use crate::harness::drive_pi::{chosen, one_line};
use crate::harness::driver::{Answer, Ask, Driver, Event, Question, command};
use crate::store::notice::Edit;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const UNKNOWN_METHOD: i64 = -32601;

/// A request of n8s that codex has not answered yet.
#[derive(Debug, PartialEq)]
enum Open {
    Hello,
    Thread { new: bool },
    Turn,
    Compact,
    Model(String),
    Effort(String),
}

/// One window of a usage limit.
#[derive(Debug, Clone, PartialEq)]
struct Window {
    used: f64,
    minutes: u64,
    resets: Option<u64>,
}

#[derive(Default)]
pub struct Codex {
    /// What the session starts with: `resume`, `instructions`, `model`.
    start: Value,
    /// Its id; empty until codex has said it.
    thread: String,
    /// It is a new one, not stored yet.
    new: bool,
    /// The project's folder, as codex resolved it.
    root: PathBuf,
    /// The model it runs on, as far as codex said.
    model: String,
    /// What the user chose, for the next turn.
    picked: Option<String>,
    effort: Option<String>,
    told: bool,
    read_only: bool,
    requests: u64,
    open: Option<(u64, Open)>,
    /// The turn that runs.
    turn: Option<String>,
    interrupted: bool,
    error: Option<String>,
    limit: Option<UsageLimit>,
    /// The text being written.
    text: Option<String>,
    /// n8s's own text for the next line.
    note: Option<String>,
    /// The edits that run, of any thread: an approval names only the item.
    files: BTreeMap<String, Value>,
    edits: Vec<(PathBuf, Edit)>,
    /// The last windows known of each limit.
    windows: BTreeMap<String, [Option<Window>; 2]>,
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

/// Whether `codexErrorInfo` is this one: a word, or an object under it.
fn is(info: &Value, name: &str) -> bool {
    info.as_str() == Some(name) || info.get(name).is_some()
}

fn window(v: &Value) -> Option<Window> {
    Some(Window {
        used: v["usedPercent"].as_f64()?,
        minutes: v["windowDurationMins"].as_u64().unwrap_or_default(),
        resets: v["resetsAt"].as_u64(),
    })
}

fn reply(id: &str, result: Value) -> String {
    let id: Value = serde_json::from_str(id).unwrap_or_default();
    json!({ "id": id, "result": result }).to_string()
}

/// The hunks of a unified diff: old text and new text. None when it cannot be
/// read, or a hunk has no old text to be found by.
fn hunks(diff: &str) -> Option<Vec<(String, String, bool)>> {
    let mut all: Vec<(String, String, bool)> = Vec::new();
    // The sides the last line went to, for the mark of a missing line end.
    let mut last = (false, false);
    for line in diff.split_inclusive('\n') {
        if line.starts_with("@@") {
            all.push(Default::default());
            continue;
        }
        // The file's header.
        let Some((old, new, _)) = all.last_mut() else { continue };
        if line.starts_with('\\') {
            for (side, at) in [(last.0, old), (last.1, new)] {
                if side && at.ends_with('\n') {
                    at.pop();
                }
            }
            continue;
        }
        let (kind, text) = match line.chars().next()? {
            c @ (' ' | '-' | '+') => (c, &line[1..]),
            '\n' => (' ', line),
            _ => return None,
        };
        last = (kind != '+', kind != '-');
        if last.0 {
            old.push_str(text);
        }
        if last.1 {
            new.push_str(text);
        }
    }
    (!all.is_empty() && all.iter().all(|h| !h.0.is_empty())).then_some(all)
}

/// The edits of a finished file change. Not a deleted or a moved file.
fn edits(item: &Value) -> Vec<(PathBuf, Edit)> {
    let of = |c: &Value| {
        let (kind, diff) = (&c["kind"], s(&c["diff"]));
        let edit = match s(&kind["type"]) {
            "add" => Edit::Write(diff.to_string()),
            "update" if kind["move_path"].is_null() => Edit::Replace(hunks(diff)?),
            _ => return None,
        };
        Some((PathBuf::from(c["path"].as_str()?), edit))
    };
    item["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(of)
        .collect()
}

/// What one request of codex means for the user: a question, or an answer
/// n8s gives at once, with what to tell about it.
enum Wanted {
    Ask(Box<Ask>),
    No(Value, String),
}

impl Codex {
    fn request(&mut self, method: &str, params: Value) -> (u64, String) {
        self.requests += 1;
        let id = self.requests;
        (id, json!({ "id": id, "method": method, "params": params }).to_string())
    }

    /// A request whose response matters.
    fn wait(&mut self, open: Open, method: &str, params: Value) -> String {
        let (id, line) = self.request(method, params);
        self.open = Some((id, open));
        line
    }

    fn cut(&mut self) -> Vec<String> {
        let Some(turn) = self.turn.clone() else {
            return Vec::new();
        };
        let params = json!({ "threadId": self.thread, "turnId": turn });
        vec![self.request("turn/interrupt", params).1]
    }

    /// The limit it ran into: the full window that ends last.
    fn hit(&self) -> UsageLimit {
        let full = self
            .windows
            .values()
            .flatten()
            .flatten()
            .filter(|w| w.used >= 100.0)
            .max_by_key(|w| w.resets);
        UsageLimit {
            kind: match full.map(|w| w.minutes) {
                Some(300) => LimitKind::FiveHour,
                Some(10080..) => LimitKind::Weekly,
                _ => LimitKind::Usage,
            },
            resets: full.and_then(|w| w.resets),
        }
    }

    fn failed(&mut self, error: &Value) {
        let info = &error["codexErrorInfo"];
        let mut why = Some(s(&error["message"]).trim())
            .filter(|m| !m.is_empty())
            .unwrap_or("the turn failed")
            .to_string();
        if is(info, "unauthorized") {
            why.push_str(" (/login codex logs in)");
        }
        self.limit = is(info, "usageLimitExceeded").then(|| self.hit());
        self.error = Some(why);
    }

    fn done(&mut self) -> Vec<Event> {
        (self.open, self.turn) = (None, None);
        let mut events: Vec<Event> = self.left().into_iter().collect();
        let interrupted = std::mem::take(&mut self.interrupted);
        let (error, limit) = (self.error.take(), self.limit.take());
        events.push(Event::Ended {
            interrupted,
            error: error.filter(|_| !interrupted),
            limit: limit.filter(|_| !interrupted),
        });
        events
    }

    /// A text cut short is whole too.
    fn left(&mut self) -> Option<Event> {
        let text = self.text.take()?;
        (!text.trim().is_empty()).then(|| Event::Said(text.trim().to_string()))
    }

    fn started(&mut self, new: bool, r: &Value) -> Vec<Event> {
        self.thread = s(&r["thread"]["id"]).to_string();
        if self.thread.is_empty() {
            return vec![Event::Over("codex gave the session no id".into())];
        }
        self.new = new;
        self.model = s(&r["model"]).to_string();
        self.root = PathBuf::from(s(&r["cwd"]));
        self.read_only = r["sandbox"]["type"] == "readOnly";
        vec![Event::Ready]
    }

    /// The end of a `/model` or an `/effort`, with the models there are.
    fn set(&mut self, open: Open, list: &Value) -> Vec<Event> {
        let models = || list["data"].as_array().into_iter().flatten();
        // A list in pages may have it later.
        let all = list["nextCursor"].is_null();
        let named = |m: &Value, name: &str| s(&m["model"]) == name || s(&m["id"]) == name;
        let told = match open {
            Open::Model(name) => {
                if all && !models().any(|m| named(m, &name)) {
                    let there: Vec<&str> = models()
                        .filter(|m| m["hidden"] != true)
                        .map(|m| s(&m["model"]))
                        .collect();
                    Err(format!("codex has no model {name}; it has: {}", there.join(", ")))
                } else {
                    self.model.clone_from(&name);
                    let told = format!("model: {name}");
                    self.picked = Some(name);
                    Ok(told)
                }
            }
            Open::Effort(level) => {
                let levels: Vec<&str> = models()
                    .find(|m| named(m, &self.model))
                    .and_then(|m| m["supportedReasoningEfforts"].as_array())
                    .into_iter()
                    .flatten()
                    .map(|e| s(&e["reasoningEffort"]))
                    .collect();
                if levels.is_empty() || levels.contains(&level.as_str()) {
                    let told = format!("effort: {level}");
                    self.effort = Some(level);
                    Ok(told)
                } else {
                    Err(format!(
                        "{} has no effort {level}; it has: {}",
                        self.model,
                        levels.join(", ")
                    ))
                }
            }
            _ => return Vec::new(),
        };
        let mut events = Vec::new();
        match told {
            Ok(t) => events.push(Event::Tool(t)),
            Err(e) => self.error = Some(e),
        }
        events.extend(self.done());
        events
    }

    fn response(&mut self, v: &Value) -> (Vec<Event>, Vec<String>) {
        let id = v["id"].as_u64();
        let Some((_, open)) = self.open.take_if(|o| Some(o.0) == id) else {
            return Default::default();
        };
        let error = v.get("error").filter(|e| !e.is_null()).map(|e| {
            Some(s(&e["message"]).trim())
                .filter(|m| !m.is_empty())
                .unwrap_or("codex refused it")
                .to_string()
        });
        let events = match (open, error) {
            (Open::Hello | Open::Thread { .. }, Some(e)) => vec![Event::Over(format!("codex did not start: {e}"))],
            (Open::Hello, None) => {
                let start = std::mem::take(&mut self.start);
                let mut params = json!({});
                for (key, from) in [("developerInstructions", "instructions"), ("model", "model")] {
                    if start[from].is_string() {
                        params[key] = start[from].clone();
                    }
                }
                let new = !start["resume"].is_string();
                let method = if new {
                    "thread/start"
                } else {
                    params["threadId"] = start["resume"].clone();
                    params["excludeTurns"] = json!(true);
                    "thread/resume"
                };
                let thread = self.wait(Open::Thread { new }, method, params);
                return (Vec::new(), vec![json!({ "method": "initialized" }).to_string(), thread]);
            }
            (Open::Thread { new }, None) => self.started(new, &v["result"]),
            // Not in the session. n8s's note goes with the next line.
            (Open::Turn, Some(e)) => {
                (self.interrupted, self.turn) = (false, None);
                vec![Event::Rejected(e)]
            }
            (Open::Turn, None) => {
                self.note = None;
                Vec::new()
            }
            // Its turn comes after.
            (Open::Compact, None) => Vec::new(),
            (_, Some(e)) => {
                self.error = Some(e);
                self.done()
            }
            (open, None) => self.set(open, &v["result"]),
        };
        (events, Vec::new())
    }

    fn began(&mut self, turn: &str) -> (Vec<Event>, Vec<String>) {
        self.turn = Some(turn.to_string());
        self.text = None;
        let mut events = vec![Event::Began];
        if std::mem::take(&mut self.read_only) {
            events.push(Event::Note(
                "codex can only read here: its sandbox is read-only. In a folder it does not trust yet, \
                 alt+shift+r opens its own screen, which asks for that."
                    .into(),
            ));
        }
        // The user was quicker than the turn's id.
        let cut = if self.interrupted { self.cut() } else { Vec::new() };
        (events, cut)
    }

    fn item(&mut self, item: &Value, over: bool) -> Vec<Event> {
        let (id, kind) = (s(&item["id"]).to_string(), s(&item["type"]));
        if kind == "agentMessage" {
            if !over {
                return self.left().into_iter().collect();
            }
            self.text = None;
            let text = s(&item["text"]).trim();
            return (!text.is_empty())
                .then(|| Event::Said(text.to_string()))
                .into_iter()
                .collect();
        }
        if over && kind == "fileChange" && item["status"] == "completed" {
            self.edits.extend(edits(item));
        }
        let calls = calls(item);
        let mut events = Vec::new();
        // What a search looks for is known only when it is over.
        if over == (kind == "webSearch") {
            events.extend(calls.iter().cloned().map(Event::Tool));
        }
        if over {
            events.push(Event::Finished(id));
        } else if let Some(name) = calls.into_iter().next() {
            events.push(Event::Started(id, name));
        }
        events
    }

    fn notified(&mut self, method: &str, p: &Value) -> (Vec<Event>, Vec<String>) {
        let item = &p["item"];
        match method {
            "item/started" if item["type"] == "fileChange" => {
                self.files.insert(s(&item["id"]).into(), item.clone());
            }
            "item/completed" => drop(self.files.remove(s(&item["id"]))),
            // An ask of a subagent is over too.
            "serverRequest/resolved" => return (vec![Event::Unasked(p["requestId"].to_string())], Vec::new()),
            "account/rateLimits/updated" => {
                let r = &p["rateLimits"];
                let known = self.windows.entry(s(&r["limitId"]).into()).or_default();
                for (at, k) in known.iter_mut().zip(["primary", "secondary"]) {
                    if let Some(w) = window(&r[k]) {
                        *at = Some(w);
                    }
                }
                return Default::default();
            }
            _ => {}
        }
        if self.thread.is_empty() || p["threadId"] != self.thread.as_str() {
            return Default::default();
        }
        let events = match method {
            "turn/started" => return self.began(s(&p["turn"]["id"])),
            "turn/completed" => {
                let turn = &p["turn"];
                match s(&turn["status"]) {
                    "interrupted" => self.interrupted = true,
                    "failed" => self.failed(&turn["error"]),
                    // It got over what it told before.
                    _ => (self.error, self.limit) = (None, None),
                }
                self.done()
            }
            "item/started" => self.item(item, false),
            "item/completed" => self.item(item, true),
            "item/agentMessage/delta" => {
                let more = s(&p["delta"]);
                self.text.get_or_insert_default().push_str(more);
                vec![Event::Text(more.to_string())]
            }
            "error" if p["willRetry"] == true => {
                vec![Event::Tool(one_line(&format!(
                    "trying again: {}",
                    s(&p["error"]["message"])
                )))]
            }
            "warning" => vec![Event::Note(one_line(s(&p["message"])))],
            _ => Vec::new(),
        };
        (events, Vec::new())
    }

    fn command(&self, p: &Value, ask: &mut Ask) {
        let whole = s(&p["command"]);
        let network = &p["networkApprovalContext"];
        let plain = p["kind"].is_null() || p["kind"] == "command";
        ask.about = s(&p["reason"]).into();
        if !network.is_null() {
            ask.wants = format!("reach {} on the network", s(&network["host"]));
        } else if plain {
            ask.wants = "run a command".into();
        } else {
            ask.wants = "write to a command that runs".into();
        }
        if whole.is_empty() {
            ask.title = format!("Shell: {}", ask.wants);
            return;
        }
        let unwrapped = script(whole);
        let known = unwrapped.is_some();
        let script = unwrapped.unwrap_or_else(|| whole.to_string());
        ask.title = calls(&json!({ "type": "commandExecution", "command": whole })).concat();
        // In another folder the same words may do something else.
        let here = p["cwd"].as_str().is_none_or(|c| Path::new(c).starts_with(&self.root));
        ask.lasting = known && plain && here && network.is_null();
        ask.short = format!("$ {script}");
        ask.detail.clone_from(&script);
        if !here {
            ask.detail.push_str(&format!("\n\nin {}", s(&p["cwd"])));
        }
        ask.command = Some(script);
    }

    fn file(&self, p: &Value, ask: &mut Ask) {
        let changes = self.files.get(&ask.call).map(|i| &i["changes"]);
        let changes: Vec<&Value> = changes.and_then(Value::as_array).into_iter().flatten().collect();
        ask.about = s(&p["reason"]).into();
        ask.wants = match changes[..] {
            [] => "edit files".into(),
            [c] => format!("edit {}", s(&c["path"])),
            _ => format!("edit {} files", changes.len()),
        };
        let mut parts: Vec<String> = changes
            .iter()
            .map(|c| {
                let kind = &c["kind"];
                let to = kind["move_path"]
                    .as_str()
                    .map(|m| format!(" -> {m}"))
                    .unwrap_or_default();
                format!(
                    "{} {}{to}\n{}",
                    s(&kind["type"]),
                    s(&c["path"]),
                    s(&c["diff"]).trim_end()
                )
            })
            .collect();
        if let Some(root) = p["grantRoot"].as_str() {
            ask.wants
                .push_str(&format!(", and all in {root} until the session ends"));
            parts.insert(
                0,
                format!("It asks to write anywhere in {root} until the session ends."),
            );
            // More than this turn, which is all that a yes to everything covers.
            ask.personal = true;
        }
        ask.title = format!("Edit: {}", ask.wants);
        ask.detail = parts.join("\n\n");
    }

    fn wanted(&self, id: &Value, method: &str, p: &Value) -> Option<Wanted> {
        let mut ask = Ask {
            id: id.to_string(),
            call: s(&p["itemId"]).into(),
            data: json!({ "method": method }),
            ..Ask::default()
        };
        match method {
            "item/commandExecution/requestApproval" => self.command(p, &mut ask),
            "item/fileChange/requestApproval" => self.file(p, &mut ask),
            "item/permissions/requestApproval" => {
                ask.title = "more permissions for this turn".into();
                ask.wants = "get more permissions for this turn".into();
                ask.about = s(&p["reason"]).into();
                ask.detail = serde_json::to_string_pretty(&p["permissions"]).unwrap_or_default();
                ask.data["permissions"] = p["permissions"].clone();
                ask.personal = true;
            }
            "item/tool/requestUserInput" => {
                let all = p["questions"].as_array().cloned().unwrap_or_default();
                if all.is_empty() || all.iter().any(|q| q["isSecret"] == true) {
                    let why =
                        "codex asked for a secret, which n8s does not take: answer on its own screen, alt+shift+r";
                    return Some(Wanted::No(json!({ "answers": {} }), why.into()));
                }
                ask.title = "a question".into();
                ask.data["ids"] = all.iter().map(|q| q["id"].clone()).collect();
                ask.questions = all
                    .iter()
                    .map(|q| Question {
                        text: s(&q["question"]).into(),
                        options: q["options"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|o| (s(&o["label"]).into(), s(&o["description"]).into()))
                            .collect(),
                    })
                    .collect();
            }
            "mcpServer/elicitation/request" => {
                let server = s(&p["serverName"]);
                let url = p["mode"] == "url";
                let fields = p["requestedSchema"]["properties"]
                    .as_object()
                    .is_some_and(|f| !f.is_empty());
                if !url && fields {
                    let why = format!(
                        "{server} asked for a form, which n8s does not have: use codex's own screen, alt+shift+r"
                    );
                    return Some(Wanted::No(json!({ "action": "decline" }), why));
                }
                ask.title = one_line(&format!("{server}: {}", s(&p["message"])));
                ask.detail = s(&p["message"]).into();
                if url {
                    ask.detail.push_str(&format!("\n{}", s(&p["url"])));
                }
                ask.data["url"] = json!(url);
                // codex's own question before a tool runs is a permission;
                // what a server asks is for the user alone.
                ask.personal = p["_meta"]["codex_approval_kind"] != "mcp_tool_call";
            }
            _ => return None,
        }
        Some(Wanted::Ask(Box::new(ask)))
    }

    fn asked(&self, v: &Value) -> (Vec<Event>, Vec<String>) {
        let (id, method) = (&v["id"], s(&v["method"]));
        match self.wanted(id, method, &v["params"]) {
            Some(Wanted::Ask(a)) => (vec![Event::Ask(*a)], Vec::new()),
            Some(Wanted::No(result, why)) => (vec![Event::Note(why)], vec![reply(&id.to_string(), result)]),
            None => {
                let error = json!({ "code": UNKNOWN_METHOD, "message": format!("n8s has no {method}") });
                (Vec::new(), vec![json!({ "id": id, "error": error }).to_string()])
            }
        }
    }
}

impl Driver for Codex {
    /// `codex resume <id> -c developer_instructions=… --model m`, as the
    /// protocol wants it: the last argument is for [`Driver::set_up`].
    fn argv(&self, argv: Vec<String>, known: bool) -> Vec<String> {
        let after = |flag: &str| {
            let at = argv.iter().position(|a| a == flag)?;
            argv.get(at + 1).cloned()
        };
        let instructions = argv
            .iter()
            .find_map(|a| serde_json::from_str::<String>(a.strip_prefix(INSTRUCTIONS)?).ok());
        let start = json!({
            "resume": after("resume").filter(|_| known),
            "instructions": instructions,
            "model": after("--model"),
        });
        vec![argv[0].clone(), "app-server".into(), start.to_string()]
    }

    fn set_up(&mut self, argv: &mut Vec<String>) {
        if let Some(start) = argv.pop_if(|a| a.starts_with('{')) {
            self.start = serde_json::from_str(&start).unwrap_or_default();
        }
    }

    fn hello(&mut self) -> Vec<String> {
        let us = json!({ "name": "n8s", "title": "nanonities", "version": env!("CARGO_PKG_VERSION") });
        vec![self.wait(Open::Hello, "initialize", json!({ "clientInfo": us }))]
    }

    fn session(&mut self) -> Option<SessionId> {
        std::mem::take(&mut self.new)
            .then(|| self.thread.parse().ok())
            .flatten()
    }

    fn edits(&mut self) -> Vec<(PathBuf, Edit)> {
        std::mem::take(&mut self.edits)
    }

    fn note(&mut self, text: String) {
        self.note = Some(match self.note.take() {
            Some(old) => format!("{old}\n\n{text}"),
            None => text,
        });
    }

    fn refuse(&self, line: &str) -> Option<String> {
        let name = command(line)?;
        let args = line.split_whitespace().count() - 1;
        match name {
            "clear" | "reset" | "new" => Some(format!(
                "/{name}: a new chat is alt+shift+n; this one keeps its session."
            )),
            "model" if args != 1 => {
                Some("/model needs a model here; alt+shift+r opens codex's own screen, which has a list.".into())
            }
            "effort" if args != 1 => Some("/effort needs a level here, such as low, medium or high.".into()),
            "compact" if args != 0 => Some("codex's /compact takes no text.".into()),
            "model" | "effort" | "compact" => None,
            _ => Some(format!("/{name} needs codex's own screen: alt+shift+r opens it.")),
        }
    }

    fn commands(&mut self) -> Option<Vec<Slash>> {
        if self.thread.is_empty() || std::mem::replace(&mut self.told, true) {
            return None;
        }
        Some(vec![
            Slash::new("model", "<model>", "the model of this chat"),
            Slash::new("effort", "<level>", "how much it thinks: low, medium, high, ..."),
            Slash::new("compact", "", "make the context of this chat smaller"),
        ])
    }

    fn line(&mut self, text: &str) -> Vec<String> {
        let text = text.trim();
        (self.interrupted, self.error, self.limit) = (false, None, None);
        let arg = || text.split_whitespace().nth(1).unwrap_or_default().to_string();
        let list = json!({ "includeHidden": true });
        vec![match command(text) {
            Some("model") => {
                let name = arg();
                let name = name.strip_prefix("openai/").unwrap_or(&name).to_string();
                self.wait(Open::Model(name), "model/list", list)
            }
            Some("effort") => self.wait(Open::Effort(arg()), "model/list", list),
            Some("compact") => {
                let params = json!({ "threadId": self.thread });
                self.wait(Open::Compact, "thread/compact/start", params)
            }
            _ => {
                // The transcript's reader shows the first text only.
                let input: Vec<Value> = std::iter::once(text)
                    .chain(self.note.as_deref())
                    .map(|t| json!({ "type": "text", "text": t }))
                    .collect();
                let mut params = json!({ "threadId": self.thread, "input": input });
                for (key, value) in [("model", &self.picked), ("effort", &self.effort)] {
                    if let Some(v) = value {
                        params[key] = json!(v);
                    }
                }
                self.wait(Open::Turn, "turn/start", params)
            }
        }]
    }

    fn interrupt(&mut self) -> Vec<String> {
        self.interrupted = true;
        self.cut()
    }

    fn answer(&mut self, ask: &Ask, answer: &Answer) -> Vec<String> {
        let yes = *answer == Answer::Allow;
        let result = match s(&ask.data["method"]) {
            "item/permissions/requestApproval" => {
                let given = if yes {
                    ask.data["permissions"].clone()
                } else {
                    json!({})
                };
                json!({ "permissions": given, "scope": "turn" })
            }
            "item/tool/requestUserInput" => {
                let replies: &[String] = if let Answer::Replies(r) = answer { r } else { &[] };
                let ids = ask.data["ids"].as_array().into_iter().flatten();
                let answers: serde_json::Map<String, Value> = ids
                    .zip(&ask.questions)
                    .zip(replies)
                    .map(|((id, q), r)| {
                        let r = chosen(&q.options, r).unwrap_or_else(|| r.clone());
                        (s(id).to_string(), json!({ "answers": [r] }))
                    })
                    .collect();
                json!({ "answers": answers })
            }
            "mcpServer/elicitation/request" if yes && ask.data["url"] == true => json!({ "action": "accept" }),
            "mcpServer/elicitation/request" if yes => json!({ "action": "accept", "content": {} }),
            "mcpServer/elicitation/request" => json!({ "action": "decline" }),
            _ => json!({ "decision": if yes { "accept" } else { "decline" } }),
        };
        vec![reply(&ask.id, result)]
    }

    fn read(&mut self, line: &str) -> (Vec<Event>, Vec<String>) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return Default::default();
        };
        match (v["method"].as_str(), v.get("id")) {
            (Some(_), Some(_)) => self.asked(&v),
            (Some(method), None) => self.notified(method, &v["params"]),
            (None, _) => self.response(&v),
        }
    }
}

#[cfg(test)]
mod tests;
