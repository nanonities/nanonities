use super::*;

const NEW: &str = "01a2b981-98b8-7253-af1e-ad9406aad7a9";
const NONE: Event = Event::Ended {
    interrupted: false,
    error: None,
    limit: None,
};

fn all(c: &mut Codex, lines: &[Value]) -> Vec<Event> {
    lines.iter().flat_map(|v| c.read(&v.to_string()).0).collect()
}

fn sent(lines: Vec<String>) -> Value {
    assert_eq!(lines.len(), 1, "{lines:?}");
    serde_json::from_str(&lines[0]).unwrap()
}

fn argv(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

/// A driver whose command was this, as far as the request for its session.
fn opened(args: &[&str], known: bool) -> (Codex, Value) {
    let mut argv = Codex::default().argv(argv(args), known);
    assert_eq!(argv[..2], ["codex", "app-server"]);
    let mut c = Codex::default();
    c.set_up(&mut argv);
    assert_eq!(argv.len(), 2, "codex never sees n8s's own argument");
    assert_eq!(sent(c.hello())["method"], "initialize");
    let (events, back) = c.read(r#"{"id":1,"result":{"userAgent":"x"}}"#);
    assert_eq!((events, back.len()), (Vec::new(), 2));
    assert_eq!(back[0], r#"{"method":"initialized"}"#);
    let thread = serde_json::from_str(&back[1]).unwrap();
    (c, thread)
}

fn thread(sandbox: &str) -> Value {
    json!({"id":2,"result":{"thread":{"id":NEW},"model":"gpt-5.5","cwd":"/p","sandbox":{"type":sandbox}}})
}

fn ready() -> Codex {
    let (mut c, _) = opened(&["codex"], false);
    assert_eq!(all(&mut c, &[thread("workspaceWrite")]), [Event::Ready]);
    c
}

/// A notification of the chat's own thread.
fn told(method: &str, mut params: Value) -> Value {
    params["threadId"] = json!(NEW);
    json!({ "method": method, "params": params })
}

fn began() -> Value {
    told("turn/started", json!({"turn":{"id":"t1","status":"inProgress"}}))
}

fn over(status: &str, error: Value) -> Value {
    told(
        "turn/completed",
        json!({"turn":{"id":"t1","status":status,"error":error}}),
    )
}

fn ask(c: &mut Codex, id: Value, method: &str, params: Value) -> Ask {
    let (events, back) = c.read(&json!({"id":id,"method":method,"params":params}).to_string());
    assert!(back.is_empty(), "{back:?}");
    match &events[..] {
        [Event::Ask(a)] => a.clone(),
        e => panic!("{e:?}"),
    }
}

fn answered(c: &mut Codex, a: &Ask, with: Answer) -> Value {
    sent(c.answer(a, &with))
}

#[test]
fn a_session_starts_with_what_the_command_said_and_tells_its_id_once() {
    let instructions = format!("{INSTRUCTIONS}{}", json!("say \"hi\"\nand go"));
    let args = ["codex", "-c", &instructions, "--model", "gpt-5.5"];
    let (mut c, start) = opened(&args, false);
    assert_eq!(
        (&start["method"], &start["params"]),
        (
            &json!("thread/start"),
            &json!({"developerInstructions":"say \"hi\"\nand go","model":"gpt-5.5"})
        )
    );
    assert_eq!((c.session(), c.commands()), (None, None));
    assert_eq!(all(&mut c, &[thread("workspaceWrite")]), [Event::Ready]);
    assert_eq!(c.session().map(|s| s.to_string()).as_deref(), Some(NEW));
    assert_eq!(c.session(), None);
    let names: Vec<String> = c.commands().unwrap().into_iter().map(|s| s.name.to_string()).collect();
    assert_eq!(names, ["model", "effort", "compact"]);
    assert_eq!(c.commands(), None, "once");
}

#[test]
fn a_known_session_is_resumed_and_one_without_a_transcript_starts_again() {
    let (mut c, resume) = opened(&["codex", "resume", NEW], true);
    assert_eq!(
        (&resume["method"], &resume["params"]),
        (&json!("thread/resume"), &json!({"threadId":NEW,"excludeTurns":true}))
    );
    assert_eq!(all(&mut c, &[thread("workspaceWrite")]), [Event::Ready]);
    assert_eq!(c.session(), None, "it is stored already");
    let (_, start) = opened(&["codex", "resume", NEW], false);
    assert_eq!(start["method"], "thread/start");
}

#[test]
fn what_keeps_it_from_starting_is_told() {
    let mut c = Codex::default();
    c.hello();
    let no = |id: u64| json!({"id":id,"error":{"code":-1,"message":"no rollout found"}});
    let told = [Event::Over("codex did not start: no rollout found".into())];
    assert_eq!(all(&mut c, &[no(1)]), told);
    let (mut c, _) = opened(&["codex", "resume", NEW], true);
    assert_eq!(all(&mut c, &[no(2)]), told);
    let (mut c, _) = opened(&["codex"], false);
    let e = all(&mut c, &[json!({"id":2,"result":{}})]);
    assert!(matches!(&e[..], [Event::Over(_)]), "{e:?}");
}

#[test]
fn a_turn_streams_calls_tools_and_ends() {
    let mut c = ready();
    c.note("the files changed".into());
    c.note("and more".into());
    let l = sent(c.line(" look \n"));
    assert_eq!(
        (&l["method"], &l["params"]),
        (
            &json!("turn/start"),
            &json!({"threadId":NEW,"input":[
                {"type":"text","text":"look"},{"type":"text","text":"the files changed\n\nand more"}]})
        )
    );
    let run = |status: &str| json!({"item":{"type":"commandExecution","id":"c1","command":"/bin/bash -lc ls","status":status}});
    let edit = |status: &str| {
        json!({"item":{"type":"fileChange","id":"f1","status":status,"changes":[
            {"path":"/p/a","kind":{"type":"add"},"diff":"one\n"},
            {"path":"/p/b","kind":{"type":"update","move_path":null},"diff":"@@ -1,2 +1,2 @@\n a\n-b\n+B\n"},
            {"path":"/p/c","kind":{"type":"delete"},"diff":"x"},
            {"path":"/p/d","kind":{"type":"update","move_path":"/p/e"},"diff":"@@\n-x\n+y\n"}]}})
    };
    let e = all(
        &mut c,
        &[
            json!({"id":3,"result":{"turn":{"id":"t1"}}}),
            began(),
            told(
                "item/started",
                json!({"item":{"type":"agentMessage","id":"m1","text":""}}),
            ),
            told("item/agentMessage/delta", json!({"itemId":"m1","delta":"Let me "})),
            told("item/agentMessage/delta", json!({"itemId":"m1","delta":"look."})),
            told(
                "item/completed",
                json!({"item":{"type":"agentMessage","id":"m1","text":"Let me look."}}),
            ),
            told("item/started", run("inProgress")),
            told("item/completed", run("completed")),
            told("item/started", edit("inProgress")),
            told("item/completed", edit("completed")),
            told(
                "item/started",
                json!({"item":{"type":"webSearch","id":"w1","query":""}}),
            ),
            told(
                "item/completed",
                json!({"item":{"type":"webSearch","id":"w1","query":"rust"}}),
            ),
            over("completed", Value::Null),
        ],
    );
    let tool = |t: &str| Event::Tool(t.into());
    let mut want = vec![
        Event::Began,
        Event::Text("Let me ".into()),
        Event::Text("look.".into()),
        Event::Said("Let me look.".into()),
        tool("Shell: ls"),
        Event::Started("c1".into(), "Shell: ls".into()),
        Event::Finished("c1".into()),
    ];
    want.extend(["a", "b", "c", "d"].map(|f| tool(&format!("Edit: /p/{f}"))));
    want.extend([
        Event::Started("f1".into(), "Edit: /p/a".into()),
        Event::Finished("f1".into()),
    ]);
    // A search has no words when it starts.
    let search = e.iter().position(|e| *e == tool("WebSearch: rust"));
    assert!(search.is_some(), "{e:?}");
    assert_eq!(e[..want.len()], want);
    assert_eq!(e.last(), Some(&NONE));
    assert_eq!(
        c.edits(),
        [
            (PathBuf::from("/p/a"), Edit::Write("one\n".into())),
            (
                PathBuf::from("/p/b"),
                Edit::Replace(vec![("a\nb\n".into(), "a\nB\n".into(), false)])
            )
        ]
    );
    assert_eq!(c.edits(), []);
    // The note went once.
    assert_eq!(sent(c.line("again"))["params"]["input"].as_array().unwrap().len(), 1);
}

#[test]
fn an_edit_that_was_declined_is_none() {
    let mut c = ready();
    let item = json!({"item":{"type":"fileChange","id":"f1","status":"declined","changes":[
        {"path":"/p/a","kind":{"type":"add"},"diff":"one\n"}]}});
    all(&mut c, &[began(), told("item/completed", item)]);
    assert_eq!(c.edits(), []);
}

#[test]
fn a_refused_line_keeps_the_note() {
    let mut c = ready();
    c.note("the files changed".into());
    c.line("look");
    let e = all(&mut c, &[json!({"id":3,"error":{"message":"thread is closed"}})]);
    assert_eq!(e, [Event::Rejected("thread is closed".into())]);
    let input = sent(c.line("look"))["params"]["input"].clone();
    assert_eq!(input[1]["text"], "the files changed");
}

#[test]
fn a_turn_is_cut_even_before_its_id_is_known() {
    let mut c = ready();
    c.line("count");
    assert_eq!(c.interrupt(), Vec::<String>::new());
    let (e, back) = c.read(&began().to_string());
    assert_eq!(e, [Event::Began]);
    let cut = sent(back);
    assert_eq!(
        (&cut["method"], &cut["params"]),
        (&json!("turn/interrupt"), &json!({"threadId":NEW,"turnId":"t1"}))
    );
    let e = all(
        &mut c,
        &[
            told("item/agentMessage/delta", json!({"delta":"one tw"})),
            json!({"id":cut["id"],"result":{}}),
            over("interrupted", Value::Null),
        ],
    );
    let ended = Event::Ended {
        interrupted: true,
        error: None,
        limit: None,
    };
    assert_eq!(e[1..], [Event::Said("one tw".into()), ended]);
    // The next turn is not cut by it.
    c.line("again");
    assert_eq!(c.read(&began().to_string()).1, Vec::<String>::new());
    assert_eq!(sent(c.interrupt())["method"], "turn/interrupt");
}

#[test]
fn a_command_waits_for_a_yes() {
    let mut c = ready();
    let method = "item/commandExecution/requestApproval";
    let p =
        |command: &str, cwd: &str| json!({"threadId":NEW,"itemId":"c1","command":command,"cwd":cwd,"reason":"May I?"});
    let a = ask(
        &mut c,
        json!(0),
        method,
        p("/usr/bin/zsh -lc 'touch /etc/zz'", "/p/sub"),
    );
    assert_eq!(
        (&a.title[..], &a.wants[..], &a.about[..], &a.call[..]),
        ("Shell: touch /etc/zz", "run a command", "May I?", "c1")
    );
    assert_eq!((a.command.as_deref(), a.lasting), (Some("touch /etc/zz"), true));
    assert_eq!(
        answered(&mut c, &a, Answer::Allow),
        json!({"id":0,"result":{"decision":"accept"}})
    );
    assert_eq!(
        answered(&mut c, &a, Answer::Deny),
        json!({"id":0,"result":{"decision":"decline"}})
    );
    // Not for good: in another folder, or in a form n8s cannot take apart.
    let a = ask(&mut c, json!("x"), method, p("/usr/bin/zsh -lc ls", "/etc"));
    assert!(!a.lasting && a.detail.ends_with("in /etc"), "{a:?}");
    assert_eq!(answered(&mut c, &a, Answer::Allow)["id"], "x");
    let a = ask(&mut c, json!(1), method, p("env X=1 ls", "/p"));
    assert_eq!((a.command.as_deref(), a.lasting), (Some("env X=1 ls"), false));
    let mut net = p("/bin/sh -c 'curl x.io'", "/p");
    net["networkApprovalContext"] = json!({"host":"x.io","protocol":"https"});
    let a = ask(&mut c, json!(2), method, net);
    assert_eq!((&a.wants[..], a.lasting), ("reach x.io on the network", false));
    // Answered elsewhere, or cut.
    let e = all(&mut c, &[told("serverRequest/resolved", json!({"requestId":2}))]);
    assert_eq!(e, [Event::Unasked(a.id)]);
}

#[test]
fn an_edit_waits_for_a_yes_and_shows_its_files() {
    let mut c = ready();
    let method = "item/fileChange/requestApproval";
    let item = json!({"item":{"type":"fileChange","id":"f1","status":"inProgress","changes":[
        {"path":"/p/b","kind":{"type":"update","move_path":null},"diff":"@@\n-b\n+B\n"}]}});
    all(&mut c, &[told("item/started", item)]);
    let a = ask(&mut c, json!(1), method, json!({"itemId":"f1","reason":null}));
    assert_eq!((&a.wants[..], a.personal), ("edit /p/b", false));
    assert_eq!(a.detail, "update /p/b\n@@\n-b\n+B");
    assert_eq!(answered(&mut c, &a, Answer::Allow)["result"]["decision"], "accept");
    assert_eq!(answered(&mut c, &a, Answer::Deny)["result"]["decision"], "decline");
    // A whole folder is more than this edit.
    let a = ask(&mut c, json!(2), method, json!({"itemId":"f1","grantRoot":"/q"}));
    assert!(a.personal && a.wants.contains("/q") && a.detail.contains("/q"), "{a:?}");
    let a = ask(&mut c, json!(3), method, json!({"itemId":"gone"}));
    assert_eq!(a.wants, "edit files");
}

#[test]
fn permissions_are_for_the_turn_and_never_given_for_the_user() {
    let mut c = ready();
    let asked = json!({"network":{"enabled":true}});
    let method = "item/permissions/requestApproval";
    let a = ask(&mut c, json!(1), method, json!({"itemId":"p","permissions":asked}));
    assert!(a.personal && a.detail.contains("network"));
    assert_eq!(
        answered(&mut c, &a, Answer::Allow)["result"],
        json!({"permissions":asked,"scope":"turn"})
    );
    assert_eq!(
        answered(&mut c, &a, Answer::Deny)["result"],
        json!({"permissions":{},"scope":"turn"})
    );
}

#[test]
fn questions_are_answered_by_their_ids_but_a_secret_is_not_taken() {
    let mut c = ready();
    let method = "item/tool/requestUserInput";
    let q = |id: &str, secret: bool| {
        json!({"id":id,"question":"Which?","isSecret":secret,
            "options":[{"label":"Tea","description":"hot"},{"label":"Coffee","description":""}]})
    };
    let a = ask(
        &mut c,
        json!(1),
        method,
        json!({"itemId":"q","questions":[q("a", false), q("b", false)]}),
    );
    assert_eq!(a.questions[0].options[0], ("Tea".into(), "hot".into()));
    assert_eq!(
        answered(&mut c, &a, Answer::Replies(vec!["Coffee".into(), "water".into()]))["result"],
        json!({"answers":{"a":{"answers":["Coffee"]},"b":{"answers":["water"]}}})
    );
    assert_eq!(answered(&mut c, &a, Answer::Deny)["result"], json!({"answers":{}}));
    let secret = json!({"id":2,"method":method,"params":{"questions":[q("a", true)]}});
    let (e, back) = c.read(&secret.to_string());
    assert!(matches!(&e[..], [Event::Note(n)] if n.contains("secret")), "{e:?}");
    assert_eq!(sent(back), json!({"id":2,"result":{"answers":{}}}));
}

#[test]
fn an_mcp_server_may_ask_but_not_with_a_form() {
    let mut c = ready();
    let method = "mcpServer/elicitation/request";
    let p = json!({"serverName":"db","mode":"form","message":"Run it?",
        "requestedSchema":{"type":"object","properties":{}},"_meta":{"codex_approval_kind":"mcp_tool_call"}});
    let a = ask(&mut c, json!(1), method, p.clone());
    assert_eq!((&a.title[..], a.personal), ("db: Run it?", false));
    assert_eq!(
        answered(&mut c, &a, Answer::Allow)["result"],
        json!({"action":"accept","content":{}})
    );
    assert_eq!(
        answered(&mut c, &a, Answer::Deny)["result"],
        json!({"action":"decline"})
    );
    let url = json!({"serverName":"db","mode":"url","message":"Log in","url":"https://x.io"});
    let a = ask(&mut c, json!(2), method, url);
    assert!(a.personal && a.detail.ends_with("https://x.io"));
    assert_eq!(
        answered(&mut c, &a, Answer::Allow)["result"],
        json!({"action":"accept"})
    );
    let mut form = p;
    form["requestedSchema"]["properties"] = json!({"name":{"type":"string"}});
    let (e, back) = c.read(&json!({"id":3,"method":method,"params":form}).to_string());
    assert!(matches!(&e[..], [Event::Note(_)]), "{e:?}");
    assert_eq!(sent(back)["result"]["action"], "decline");
}

#[test]
fn an_unknown_request_is_answered_and_other_noise_is_not() {
    let mut c = ready();
    let (e, back) = c.read(r#"{"id":9,"method":"item/tool/call","params":{}}"#);
    assert_eq!(e, []);
    let back = sent(back);
    assert_eq!(
        (&back["id"], &back["error"]["code"]),
        (&json!(9), &json!(UNKNOWN_METHOD))
    );
    for line in [
        "",
        "not json",
        r#"{"id":77,"result":{}}"#,
        r#"{"method":"skills/changed","params":{}}"#,
    ] {
        assert_eq!(c.read(line), Default::default(), "{line}");
    }
}

#[test]
fn of_a_subagent_only_the_ask_is_taken() {
    let mut c = ready();
    let its = |method: &str, mut p: Value| {
        p["threadId"] = json!("another");
        json!({ "method": method, "params": p })
    };
    let change = json!({"item":{"type":"fileChange","id":"f9","changes":[
        {"path":"/p/s","kind":{"type":"add"},"diff":"x"}]}});
    let e = all(
        &mut c,
        &[
            began(),
            its("turn/started", json!({"turn":{"id":"t9"}})),
            its("item/agentMessage/delta", json!({"delta":"mine"})),
            its("item/started", change),
            its("turn/completed", json!({"turn":{"id":"t9","status":"completed"}})),
        ],
    );
    assert_eq!(e, [Event::Began]);
    let a = ask(
        &mut c,
        json!(1),
        "item/fileChange/requestApproval",
        json!({"threadId":"another","itemId":"f9"}),
    );
    assert_eq!(a.wants, "edit /p/s");
    assert_eq!(sent(c.interrupt())["params"]["turnId"], "t1");
}

#[test]
fn a_failed_turn_says_why_and_at_what_limit() {
    let mut c = ready();
    let failed = |info: Value| over("failed", json!({"message":"No more","codexErrorInfo":info}));
    let limits = |primary: Value, secondary: Value| {
        json!({"method":"account/rateLimits/updated","params":{"rateLimits":
            {"limitId":"codex","primary":primary,"secondary":secondary}}})
    };
    let w = |used: u64, minutes: u64, at: u64| json!({"usedPercent":used,"windowDurationMins":minutes,"resetsAt":at});
    let mut end = |lines: &[Value]| {
        c.line("go");
        match all(&mut c, lines).pop() {
            Some(Event::Ended { error, limit, .. }) => (error.unwrap(), limit),
            e => panic!("{e:?}"),
        }
    };
    let hit = |kind, resets| Some(UsageLimit { kind, resets });
    let at_limit = || failed(json!("usageLimitExceeded"));
    // Nothing known of the windows.
    assert_eq!(end(&[at_limit()]), ("No more".into(), hit(LimitKind::Usage, None)));
    assert_eq!(
        end(&[limits(w(100, 300, 50), w(40, 10080, 900)), at_limit()]).1,
        hit(LimitKind::FiveHour, Some(50))
    );
    // An update leaves out what did not change.
    assert_eq!(
        end(&[limits(Value::Null, w(100, 10080, 900)), at_limit()]).1,
        hit(LimitKind::Weekly, Some(900))
    );
    let (why, limit) = end(&[failed(json!("unauthorized"))]);
    assert!(why.contains("/login codex") && limit.is_none(), "{why}");
    let (_, limit) = end(&[failed(json!({"httpConnectionFailed":{"httpStatusCode":500}}))]);
    assert_eq!(limit, None);
}

#[test]
fn a_retry_is_told_and_a_read_only_folder_once() {
    let (mut c, _) = opened(&["codex"], false);
    all(&mut c, &[thread("readOnly")]);
    let again = told(
        "error",
        json!({"willRetry":true,"error":{"message":"Reconnecting\n1/5"}}),
    );
    let e = all(&mut c, &[began(), again, over("completed", Value::Null)]);
    assert!(
        matches!(&e[..], [Event::Began, Event::Note(n), Event::Tool(t), NONE]
            if n.contains("read-only") && t.starts_with("trying again: Reconnecting") && !t.contains('\n')),
        "{e:?}"
    );
    assert_eq!(all(&mut c, &[began()]), [Event::Began]);
}

#[test]
fn a_model_and_an_effort_are_checked_and_go_with_the_next_line() {
    let mut c = ready();
    let list = |id: &Value| {
        let effort = |e: &str| json!({"reasoningEffort":e,"description":""});
        json!({"id":id,"result":{"nextCursor":null,"data":[
            {"id":"gpt-5.5","model":"gpt-5.5","hidden":false,"supportedReasoningEfforts":[effort("low"),effort("high")]},
            {"id":"gpt-6","model":"gpt-6","hidden":false,"supportedReasoningEfforts":[effort("max")]},
            {"id":"secret","model":"secret","hidden":true,"supportedReasoningEfforts":[]}]}})
    };
    let mut says = |line: &str| {
        let l = sent(c.line(line));
        assert_eq!(l["method"], "model/list", "{line}");
        all(&mut c, &[list(&l["id"])])
    };
    let ok = |t: &str| vec![Event::Tool(t.into()), NONE];
    let no = |t: &str| {
        vec![Event::Ended {
            interrupted: false,
            error: Some(t.into()),
            limit: None,
        }]
    };
    assert_eq!(
        says("/model nope"),
        no("codex has no model nope; it has: gpt-5.5, gpt-6")
    );
    assert_eq!(says("/effort max"), no("gpt-5.5 has no effort max; it has: low, high"));
    assert_eq!(says("/model openai/gpt-6"), ok("model: gpt-6"));
    assert_eq!(says("/effort max"), ok("effort: max"));
    let p = sent(c.line("go"))["params"].clone();
    assert_eq!((&p["model"], &p["effort"]), (&json!("gpt-6"), &json!("max")));
}

#[test]
fn compact_is_a_turn_and_the_other_commands_need_its_screen() {
    let mut c = ready();
    assert_eq!(sent(c.line("/compact"))["method"], "thread/compact/start");
    let e = all(
        &mut c,
        &[json!({"id":3,"result":{}}), began(), over("completed", Value::Null)],
    );
    assert_eq!(e, [Event::Began, NONE]);
    let l = sent(c.line("/compact"));
    let e = all(&mut c, &[json!({"id":l["id"],"error":{"message":"busy"}})]);
    assert!(
        matches!(&e[..], [Event::Ended { error: Some(w), .. }] if w == "busy"),
        "{e:?}"
    );
    for (line, refused) in [
        ("/compact", false),
        ("/compact now", true),
        ("/model", true),
        ("/model a", false),
        ("/effort", true),
        ("/review", true),
        ("/clear", true),
        ("/home/v is a path", false),
        ("hello", false),
    ] {
        assert_eq!(c.refuse(line).is_some(), refused, "{line}");
    }
}

#[test]
fn a_diff_is_read_with_or_without_its_line_ends() {
    let h = |d: &str| hunks(d).map(|h| h.into_iter().map(|(o, n, _)| (o, n)).collect::<Vec<_>>());
    let pair = |o: &str, n: &str| (o.to_string(), n.to_string());
    assert_eq!(
        h("--- a\n+++ b\n@@ -1 +1 @@\n-b\n\\ No newline at end of file\n+B\n@@ -9 +9,2 @@\n x\n+y\n"),
        Some(vec![pair("b", "B\n"), pair("x\n", "x\ny\n")])
    );
    assert_eq!(
        h("@@\n a\n-b\n+B\n\\ No newline at end of file\n"),
        Some(vec![pair("a\nb\n", "a\nB")])
    );
    assert_eq!(
        h("@@\n+x\n a\n\\ No newline at end of file"),
        Some(vec![pair("a", "x\na")])
    );
    // Nothing to find it by; no hunk; no diff.
    for bad in ["@@ -0,0 +1 @@\n+x\n", "", "@@\nrubbish\n"] {
        assert_eq!(h(bad), None, "{bad:?}");
    }
}
