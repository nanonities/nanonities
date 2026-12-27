//! The subject cut on claude, end to end: the UserPromptSubmit hook given
//! with `--settings`, Alt+Shift+s, and the child a due line opens. The fake
//! harness stands in for claude (see `common`); a real claude keeps a
//! blocked prompt in its input, so stay presses Enter and a cut sends ctrl+c.

mod common;

use common::{Env, args, lines, wait_for};
use nanonities::app::create;
use nanonities::app::launch;
use nanonities::app::run;
use nanonities::app::shift;
use nanonities::domain::classify::Verdict;
use nanonities::domain::config::Layer;
use nanonities::domain::harness::Harness;
use nanonities::domain::keys::Verb;
use nanonities::domain::nitty::NittyId;
use nanonities::domain::nitty::Session;
use nanonities::domain::nitty::{ASKING, RETURN, WAITING, WROTE};
use nanonities::store::embedding::{self, Alike};
use nanonities::store::held;
use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

/// Runs `n8s claude-submit` as claude would, for nitty `id`; its stdout.
fn hook(env: &Env, id: NittyId, prompt: &str, transcript: &str) -> String {
    let path = env.dir.path().join("transcript.jsonl");
    fs::write(&path, transcript).unwrap();
    hook_at(env, id, prompt, &path)
}

fn hook_at(env: &Env, id: NittyId, prompt: &str, path: &std::path::Path) -> String {
    let store = &env.ctx.store;
    let input = serde_json::json!({ "prompt": prompt, "transcript_path": path, "hook_event_name": "UserPromptSubmit" });
    let mut child = Command::new(env!("CARGO_BIN_EXE_n8s"))
        .arg("claude-submit")
        .current_dir(env.dir.path())
        .envs(env.ctx.pane_env())
        .env("N8S_NITTY", id.to_string())
        .env("N8S_RETURN", store.get(id).unwrap().file(RETURN))
        .env("CLAUDE_CONFIG_DIR", env.dir.path().join("claude"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "the hook never fails the prompt");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn a_claude_nitty_cuts_a_new_subject() {
    let Some(env) = common::setup() else { return };
    let ctx = &env.ctx;
    let store = &ctx.store;
    let t = &ctx.tmux;
    let ws = run::workspace(ctx).unwrap();

    // A claude nitty starts with the hook's settings.
    let n = store.create(None, "Claude topic", "about parsers").unwrap();
    run::open(
        ctx,
        n.id,
        Layer {
            harness: Some(Harness::Claude),
            ..Layer::default()
        },
    )
    .unwrap();
    run::show(ctx, n.id, false).unwrap();
    wait_for("the fake of 1", || !args(store, NittyId(1)).is_empty());
    let a = args(store, NittyId(1));
    let at = a.iter().position(|x| x == "--settings").expect("--settings");
    let settings: serde_json::Value = serde_json::from_str(&fs::read_to_string(&a[at + 1]).unwrap()).unwrap();
    let command = settings["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap();
    assert!(
        command.ends_with(" claude-submit") && command.contains(env!("CARGO_BIN_EXE_n8s")),
        "{command}"
    );
    assert!(
        at < a.iter().position(|x| x == "--").unwrap(),
        "flags before the first message"
    );

    // The hook: a short line and a slash command pass; after Alt+Shift+s,
    // one line passes and the marker is taken.
    // A session's first line is its seed: never cut, even off-topic.
    let first = "[nanonities] nitty 1: Claude topic\n\nnow plan the holiday trip to the mountains";
    assert_eq!(hook(&env, NittyId(1), first, ""), "");
    let only = serde_json::json!({"type":"user","message":{"role":"user","content":first}}).to_string();
    assert_eq!(hook(&env, NittyId(1), first, &only), "");
    assert!(!shift::waiting(store, NittyId(1)));
    let transcript = r#"{"type":"user","message":{"role":"user","content":"how does the parser handle errors"}}"#;
    assert_eq!(hook(&env, NittyId(1), "ok go on", transcript), "");
    assert_eq!(
        hook(&env, NittyId(1), "/compact keep the parser notes please", transcript),
        ""
    );
    let pass = store.get(NittyId(1)).unwrap().file(held::PASS);
    fs::write(&pass, "").unwrap();
    assert_eq!(
        hook(
            &env,
            NittyId(1),
            "now plan the holiday trip to the mountains",
            transcript
        ),
        ""
    );
    assert!(!pass.exists());
    assert!(!shift::waiting(store, NittyId(1)));

    // Alt+Shift+s, as tmux forwards it to the sidebar: claude still holds
    // the blocked line, so only Enter is pressed, and the hook lets it pass.
    wait_for("the sidebar's row", || {
        t.capture(&ws.sidebar).unwrap().contains("Claude topic")
    });
    shift::offer(store, NittyId(1), "plan the holiday trip").unwrap();
    t.sign(&ws.sidebar, Verb::Stay, 0).unwrap();
    wait_for("the pass marker", || pass.exists());
    wait_for("an Enter in the pane", || lines(store, NittyId(1)) == [""]);
    assert!(!shift::waiting(store, NittyId(1)));
    fs::remove_file(&pass).unwrap();

    // A line left waiting opens a child on claude, and ctrl+c empties the
    // old session's input.
    shift::offer(store, NittyId(1), "plan the holiday trip").unwrap();
    wait_for("the child started", || {
        store.get(NittyId(2)).is_ok_and(|c| c.harness().is_some())
    });
    let child = store.get(NittyId(2)).unwrap();
    // Placement follows meaning: a trip is nothing like parsers, so it
    // opens at the top; without the model it stays under the old nitty.
    assert!(
        matches!(child.parent(), None | Some(NittyId(1))),
        "{:?}",
        child.parent()
    );
    assert_eq!(child.harness(), Some(Harness::Claude));
    assert!(child.seed.ends_with("plan the holiday trip"), "{}", child.seed);
    wait_for("ctrl+c in the old pane", || {
        lines(store, NittyId(1)).last().map(String::as_str) == Some("INT")
    });
    assert!(
        t.live().unwrap().contains_key(&NittyId(1)),
        "the old session keeps running"
    );
}

/// Needs the similarity model, downloaded on first use:
/// `cargo test -- --ignored`.
#[test]
#[ignore]
fn the_claude_hook_blocks_a_new_subject() {
    let Some(env) = common::setup() else { return };
    let _model = common::model();
    let store = &env.ctx.store;
    let n = store
        .create(None, "Rust parser error recovery", "about parsers")
        .unwrap();
    let transcript = [
        r#"{"type":"user","message":{"role":"user","content":"how does the parser recover from a missing semicolon"}}"#,
        r#"{"type":"user","message":{"role":"user","content":"add a test for unbalanced braces in the lexer"}}"#,
    ]
    .join("\n");
    let out = hook(
        &env,
        n.id,
        "what should I cook for dinner tonight with pasta and tomatoes",
        &transcript,
    );
    let v: serde_json::Value = serde_json::from_str(out.trim()).expect(&out);
    assert_eq!(v["decision"], "block");
    assert!(shift::waiting(store, n.id));
    assert_eq!(
        hook(
            &env,
            n.id,
            "recover from a missing semicolon in the parser too",
            &transcript
        ),
        ""
    );
}

/// Needs the similarity model. A line that answers the last reply in words
/// stays, though it is far from the title and the user's own lines.
#[test]
#[ignore]
fn a_line_answering_the_last_reply_in_words_stays() {
    let Some(env) = common::setup() else { return };
    let _model = common::model();
    let store = &env.ctx.store;
    let n = store
        .create(None, "Rust parser error recovery", "about parsers")
        .unwrap();
    let user =
        r#"{"type":"user","message":{"role":"user","content":"how does the parser recover from a missing semicolon"}}"#;
    let reply = |text: &str| {
        let a = serde_json::json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":text}]}});
        format!("{user}\n{a}")
    };
    let asked =
        reply("It skips to the next statement.\n\nShould I remove the old worktrees and commit the channel file?");
    let line = "remove the old worktrees and commit the channel file";
    assert!(
        hook(&env, n.id, line, &reply("It skips to the next statement.")).contains("block"),
        "cut without the reply"
    );
    assert_eq!(hook(&env, n.id, line, &asked), "");
    assert_eq!(hook(&env, n.id, "y. also look for a pasta recipe tonight", &asked), "");
    assert!(
        hook(
            &env,
            n.id,
            "what should I cook for dinner tonight with pasta and tomatoes",
            &asked
        )
        .contains("block")
    );
}

/// Needs the similarity model. A new subject goes at the end of the conversation
/// it was typed in when it goes on with it; else under the most similar nitty
/// anywhere in the tree, or at the top.
#[test]
#[ignore]
fn a_new_subject_is_placed_by_meaning() {
    let Some(env) = common::setup() else { return };
    let _model = common::model();
    let (ctx, store) = (&env.ctx, &env.ctx.store);
    store
        .create(
            None,
            "Rust parser error recovery",
            "how the parser recovers from syntax errors",
        )
        .unwrap();
    store
        .create(Some(NittyId(1)), "Lexer tests for unbalanced braces", "add lexer tests")
        .unwrap();
    let here = store
        .create(Some(NittyId(2)), "Benchmark the lexer on large files", "time the lexer")
        .unwrap();
    assert_eq!(
        shift::placement(ctx, &here, "what should I cook for dinner tonight with pasta"),
        None
    );
    let p = shift::placement(
        ctx,
        &here,
        "make the parser recover from a missing semicolon in match arms",
    );
    assert_eq!(p, Some(here.id), "more like the first chat, but still at the end");
    let p = shift::placement(ctx, &here, "how long does the lexer take on a file of 10 MB");
    assert_eq!(p, Some(here.id), "like the chat it was typed in");
    // Off the current path: another topic's child is found too.
    store
        .create(None, "Weekly meal planning", "plan the meals of the week")
        .unwrap();
    let pasta = store
        .create(
            Some(NittyId(4)),
            "Pasta recipes for dinner",
            "cook pasta with tomatoes for dinner",
        )
        .unwrap();
    let p = shift::placement(ctx, &here, "what should I cook for dinner tonight with pasta");
    assert_eq!(p, Some(pasta.id), "the pasta nitty, in another topic");
    // Typed in another conversation, the parser line finds the parser topic.
    let p = shift::placement(
        ctx,
        &pasta,
        "make the parser recover from a missing semicolon in match arms",
    );
    assert_eq!(p, Some(NittyId(1)), "the parser topic, not the lexer benchmark");
}

/// Needs the similarity model. A line typed in one chat goes on with another
/// one's topic: it is shown under that one, and its seed names both.
#[test]
#[ignore]
fn a_line_typed_in_one_chat_is_shown_under_another() {
    let Some(env) = common::setup() else { return };
    let _model = common::model();
    let (ctx, store) = (&env.ctx, &env.ctx.store);
    run::workspace(ctx).unwrap();
    let new = |title: &str, seed: &str| store.create(None, title, seed).unwrap().id;
    let here = new("Rust parser error recovery", "how the parser recovers from errors");
    let pasta = new("Pasta recipes for dinner", "cook pasta with tomatoes for dinner");
    for id in [here, pasta] {
        let claude = Layer {
            harness: Some(Harness::Claude),
            ..Layer::default()
        };
        run::open(ctx, id, claude).unwrap();
        wait_for("its fake", || !args(store, id).is_empty());
    }
    let line = "what should I cook for dinner tonight with pasta and tomatoes";
    let transcript = r#"{"type":"user","message":{"role":"user","content":"how does the parser recover"}}"#;
    assert!(hook(&env, here, line, transcript).contains("block"));
    // The left pane opens it when it is due; here, unless it was faster.
    let _ = shift::accept(ctx, here);
    wait_for("the new chat", || store.all().unwrap().len() == 3);
    let child = store.get(NittyId(3)).unwrap();
    assert_eq!((child.parent(), child.from), (Some(pasta), Some(here)));
    let flows = nanonities::store::flow::Flows::new(&store.all().unwrap());
    wait_for("it to start", || !args(store, child.id).is_empty());
    assert_eq!((flows.of(here), flows.path(child.id)), (here, vec![pasta, child.id]));
    assert_eq!(
        child.seed,
        format!(
            "New subject, from nitty 1 \"Rust parser error recovery\".\nParent: 2 \"Pasta recipes for dinner\", the chat it is shown under.\n\n{line}"
        )
    );
}

/// Over budget, a line on the same subject waits, the session is asked for
/// a handoff, and once it is written the line opens a child seeded with it.
#[test]
fn a_claude_nitty_over_budget_hands_off() {
    let Some(env) = common::setup() else { return };
    let ctx = &env.ctx;
    let store = &ctx.store;
    run::workspace(ctx).unwrap();
    let n = store.create(None, "Claude topic", "about parsers").unwrap();
    run::open(
        ctx,
        n.id,
        Layer {
            harness: Some(Harness::Claude),
            ..Layer::default()
        },
    )
    .unwrap();
    wait_for("the fake of 1", || !args(store, NittyId(1)).is_empty());

    // The transcript claude would write: past 200k the window is taken as
    // 1M, so this is 21% of it and still over the budget.
    let session = store.get(NittyId(1)).unwrap().session().unwrap().id.clone();
    let path = nanonities::harness::thread::claude_transcript(&store.root.canonicalize().unwrap(), &session).unwrap();
    let path = env
        .dir
        .path()
        .join("claude")
        .join(path.strip_prefix(path.ancestors().nth(3).unwrap()).unwrap());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let t = [
        serde_json::json!({"type":"user","message":{"role":"user","content":"how does the parser handle errors"}}),
        serde_json::json!({"type":"assistant","message":{"id":"m","model":"claude-opus-5-5","usage":{
            "input_tokens": 10, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 210_000}}}),
    ]
    .map(|v| v.to_string())
    .join("\n");
    fs::write(&path, t).unwrap();

    // A subagent's report is not the user's line: never cut.
    for prompt in AGENT_PROMPTS {
        assert_eq!(hook_at(&env, NittyId(1), prompt, &path), "");
        assert!(!shift::waiting(store, NittyId(1)));
    }
    // A short line on the same subject: blocked for the budget.
    let out = hook_at(&env, NittyId(1), "ok go on", &path);
    assert!(out.contains("over budget"), "{out}");
    assert!(shift::waiting(store, NittyId(1)));
    // Asking for the return is never cut, even over budget.
    assert_eq!(hook_at(&env, NittyId(1), "write the return", &path), "");

    // The sidebar asks for the handoff: ctrl+c, then the prompt.
    wait_for("the handoff prompt", || {
        lines(store, NittyId(1))
            .iter()
            .any(|l| l.starts_with(nanonities::domain::prompt::HANDOFF_PREFIX))
    });
    assert!(lines(store, NittyId(1)).contains(&"INT".to_string()));
    assert!(store.get(NittyId(1)).unwrap().file(held::HANDOFF_WAIT).is_file());

    // The session writes it; the child opens, seeded with it and the line.
    fs::write(
        store.get(NittyId(1)).unwrap().file(held::HANDOFF),
        "- Next: finish the parser",
    )
    .unwrap();
    wait_for("the child started", || {
        store.get(NittyId(2)).is_ok_and(|c| c.harness().is_some())
    });
    let child = store.get(NittyId(2)).unwrap();
    assert_eq!(child.parent(), Some(NittyId(1)));
    assert!(
        child.seed.contains("- Next: finish the parser") && child.seed.ends_with("ok go on"),
        "{}",
        child.seed
    );
    assert!(!shift::waiting(store, NittyId(1)));
    assert!(
        ctx.tmux.live().unwrap().contains_key(&NittyId(1)),
        "the parent stays open"
    );
}

/// Runs one of claude's tool hooks for nitty 1, as claude does.
fn tool_hook(env: &Env, sub: &str, call: serde_json::Value) -> String {
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_n8s"))
        .arg(sub)
        .env("N8S_NITTY", "1")
        .env("N8S_RETURN", env.ctx.store.get(NittyId(1)).unwrap().file("return.md"))
        .env("N8S_CONFIG", env.dir.path().join("config.toml"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(call.to_string().as_bytes())
        .unwrap();
    String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
}

#[test]
fn a_long_turn_is_handed_over_by_itself() {
    let Some(env) = common::setup() else { return };
    let ctx = &env.ctx;
    let store = &ctx.store;
    run::workspace(ctx).unwrap();
    let n = store
        .create_kind(None, "A build", "build the parser", None, "docs".parse().unwrap())
        .unwrap();
    run::open(
        ctx,
        n.id,
        Layer {
            harness: Some(Harness::Claude),
            ..Layer::default()
        },
    )
    .unwrap();
    wait_for("the fake of 1", || !args(store, NittyId(1)).is_empty());
    let n = store.get(NittyId(1)).unwrap();
    let _ = fs::remove_file(n.file("waiting"));
    let path = env.dir.path().join("t.jsonl");
    let mut t = String::new();
    let mut after = |tokens: u64, extra: serde_json::Value| {
        t += &format!(
            "{}\n",
            serde_json::json!({"type":"assistant","message":{"id":tokens.to_string(),"model":"claude-opus-5-5","usage":{"input_tokens":tokens}}})
        );
        fs::write(&path, &t).unwrap();
        let mut call = serde_json::json!({"hook_event_name":"PostToolUse","transcript_path":path,"tool_name":"Bash","tool_input":{"command":"ls"}});
        call.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        tool_hook(&env, "claude-after", call)
    };
    let none = serde_json::json!({});
    let read = serde_json::json!({"tool_name":"Read","tool_input":{"file_path":"/x"}});
    assert_eq!(after(20_000, none.clone()), "");
    assert_eq!(
        after(121_000, serde_json::json!({"agent_id":"a"})),
        "",
        "a subagent's call"
    );
    let asked = after(122_000, none.clone());
    assert!(
        asked.contains("[n8s relay]") && asked.contains("handoff.md") && asked.contains("additionalContext"),
        "{asked}"
    );
    assert_eq!(after(130_000, none.clone()), "", "asked once");
    assert_eq!(tool_hook(&env, "claude-before", read.clone()), "");
    assert_eq!(after(151_000, none), "");
    assert!(tool_hook(&env, "claude-before", read).contains("\"deny\""));

    // The turn ends with the handoff: the child opens, with no line typed.
    fs::write(n.file(held::HANDOFF), "The lexer is done.\n\n## Next\n\nThe tests.").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert!(store.get(NittyId(2)).is_err(), "the turn still runs");
    fs::write(n.file("waiting"), "").unwrap();
    wait_for("the child started", || {
        store.get(NittyId(2)).is_ok_and(|c| c.harness().is_some())
    });
    let child = store.get(NittyId(2)).unwrap();
    assert_eq!((child.parent(), child.from), (Some(NittyId(1)), Some(NittyId(1))));
    assert_eq!(child.kind.name(), "docs", "the relay keeps the kind");
    assert!(
        child.seed.contains("The lexer is done.") && child.seed.ends_with("The tests."),
        "{}",
        child.seed
    );
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert!(store.get(NittyId(3)).is_err(), "handed over once");

    // Resumed, it gets the instructions it started with.
    let (opened, spec) = launch::prepare(&env.ctx, NittyId(1), Layer::default(), None).unwrap();
    assert_eq!(opened, launch::Opened::Resumed);
    assert!(
        spec.argv
            .iter()
            .any(|a| a == nanonities::domain::kind::instructions(&child.kind, false))
    );
}

/// Claude's transcript of nitty 1, over the budget or not: a question of the
/// user, then `reply`.
fn transcript_of_1(env: &Env, reply: &str, tokens: u64) -> std::path::PathBuf {
    let store = &env.ctx.store;
    if store.get(NittyId(1)).unwrap().session().is_none() {
        store
            .start(NittyId(1), Session::on(Harness::Claude, "S".parse().unwrap()))
            .unwrap();
    }
    let path =
        nanonities::harness::thread::claude_transcript(&store.root.canonicalize().unwrap(), &"S".parse().unwrap())
            .unwrap();
    let path = env
        .dir
        .path()
        .join("claude")
        .join(path.strip_prefix(path.ancestors().nth(3).unwrap()).unwrap());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let t = [
        serde_json::json!({"type":"user","message":{"role":"user","content":"how does the parser recover from a missing semicolon"}}),
        serde_json::json!({"type":"assistant","message":{"id":"m","model":"claude-opus-5-5","content":[{"type":"text","text":reply}],
            "usage":{"input_tokens": 10, "cache_creation_input_tokens": 0, "cache_read_input_tokens": tokens}}}),
    ];
    fs::write(&path, t.map(|v| v.to_string()).join("\n")).unwrap();
    path
}

/// An answer is the same subject over budget too: it goes on in the child.
#[test]
fn an_answer_over_budget_is_a_budget_cut() {
    let Some(env) = common::setup() else { return };
    env.ctx
        .store
        .create(None, "Rust parser error recovery", "about parsers")
        .unwrap();
    let path = transcript_of_1(&env, "1. Keep the old tests.\n2. Drop them.\n\nWhich one?", 210_000);
    for line in [
        "2 and then look for a pasta recipe",
        "yes, and then look for a pasta recipe",
    ] {
        let out = hook_at(&env, NittyId(1), line, &path);
        assert!(out.contains("over budget"), "{line}: {out}");
    }
}

/// Needs the similarity model. A line between the two scores stays under
/// budget and is a new subject over it; one like the reply still goes on.
#[test]
#[ignore]
fn over_budget_a_doubtful_line_is_a_new_subject() {
    let Some(env) = common::setup() else { return };
    let _model = common::model();
    env.ctx
        .store
        .create(None, "Rust parser error recovery", "about parsers")
        .unwrap();
    let doubtful = "how do I recover a deleted file in git";
    let home = [
        "Rust parser error recovery",
        "how does the parser recover from a missing semicolon",
    ]
    .map(String::from);
    let Alike::Scores(scores) = embedding::scores(doubtful, &home, 2, embedding::FOR_A_LINE) else {
        panic!("no scores");
    };
    let score = scores.into_iter().flatten().reduce(f32::max).unwrap();
    assert!(score > 0.37 && score < 0.56, "{score}");
    let reply = "It skips to the next statement.\n\nShould I remove the old worktrees and commit the channel file?";
    let under = transcript_of_1(&env, reply, 1000);
    assert_eq!(hook_at(&env, NittyId(1), doubtful, &under), "");
    let over = transcript_of_1(&env, reply, 210_000);
    assert!(hook_at(&env, NittyId(1), doubtful, &over).contains("new subject"));
    for line in [
        "remove the old worktrees and commit the channel file",
        "make the parser recover from a missing semicolon",
    ] {
        assert!(hook_at(&env, NittyId(1), line, &over).contains("over budget"), "{line}");
    }
    let split = "1. make the parser recover from a missing semicolon in match arms\n2. what should I cook for dinner tonight with pasta and tomatoes";
    assert!(hook_at(&env, NittyId(1), split, &over).contains("several subjects"));
}

/// A shared file changed since the session's last line: claude's hook adds
/// the diff after the next line that goes through, once.
#[test]
fn the_claude_hook_adds_the_notice_once() {
    let Some(env) = common::setup() else { return };
    let store = &env.ctx.store;
    let agents = store.root.join("AGENTS.md");
    fs::write(&agents, "## Decided\n1. tabs\n").unwrap();
    let n = store.create(None, "style", "about style").unwrap();
    nanonities::store::notice::snapshot(store, &n).unwrap();
    let transcript = r#"{"type":"user","message":{"role":"user","content":"which indent do we use"}}"#;
    assert_eq!(hook(&env, n.id, "ok, go", transcript), "");
    fs::write(&agents, "## Decided\n1. tabs\n2. no trailing commas\n").unwrap();
    let out = hook(&env, n.id, "ok, go", transcript);
    let v: serde_json::Value = serde_json::from_str(out.trim()).expect(&out);
    assert_eq!(v["hookSpecificOutput"]["hookEventName"], "UserPromptSubmit");
    let note = v["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
    assert!(note.starts_with("[n8s notice] `AGENTS.md` changed"), "{note}");
    assert!(note.contains("+2. no trailing commas"), "{note}");
    assert_eq!(hook(&env, n.id, "ok, go", transcript), "", "given once");
}

/// What claude submits as a prompt when a subagent reports or a background
/// task ends.
const AGENT_PROMPTS: [&str; 2] = [
    "<agent-message from=\"a1\">\n[Subagent hand-back] The bread recipe is done: flour, water, salt and yeast.\n</agent-message>",
    "<task-notification>\n<task-id>a1</task-id>\n<status>completed</status>\n</task-notification>",
];

/// An agent's prompt goes through without being the user's line: the
/// session is no longer waiting, but the chat does not move up, and the
/// pass and the notice are kept for the user's next line.
#[test]
fn an_agents_prompt_is_not_the_users_line() {
    let Some(env) = common::setup() else { return };
    let store = &env.ctx.store;
    let agents = store.root.join("AGENTS.md");
    fs::write(&agents, "1. tabs\n").unwrap();
    let n = store.create(None, "style", "about style").unwrap();
    nanonities::store::notice::snapshot(store, &n).unwrap();
    fs::write(&agents, "1. tabs\n2. no trailing commas\n").unwrap();
    let transcript = r#"{"type":"user","message":{"role":"user","content":"which indent do we use"}}"#;
    let (waiting, wrote, pass) = (n.file(WAITING), n.file(WROTE), n.file(held::PASS));
    fs::write(&pass, "").unwrap();
    // Written when the chat was made.
    fs::remove_file(&wrote).unwrap();
    for prompt in AGENT_PROMPTS {
        fs::write(&waiting, "").unwrap();
        assert_eq!(hook(&env, n.id, prompt, transcript), "");
        assert!(!waiting.exists(), "the session works again");
        assert!(!wrote.exists() && pass.exists());
    }
    let out = hook(&env, n.id, "ok, go", transcript);
    assert!(out.contains("no trailing commas"), "{out}");
    assert!(wrote.exists() && !pass.exists());
}

/// The chat's own edit is not noted back to it, another's between two of
/// them is; notes queued with `n8s note` follow the notice, once.
#[test]
fn own_edits_are_left_out_and_queued_notes_are_added() {
    let Some(env) = common::setup() else { return };
    let store = &env.ctx.store;
    let n8s = |args: &[&str], id: NittyId, stdin: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_n8s"))
            .args(args)
            .current_dir(&store.root)
            .envs(env.ctx.pane_env())
            .env("N8S_NITTY", id.to_string())
            .env("N8S_RETURN", store.get(id).unwrap().file(RETURN))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{args:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let agents = store.root.join("AGENTS.md");
    fs::write(&agents, "one\ntwo\nthree\n").unwrap();
    let n = store.create(None, "style", "about style").unwrap();
    nanonities::store::notice::snapshot(store, &n).unwrap();
    let edit = |old: &str, new: &str| {
        let text = fs::read_to_string(&agents).unwrap().replacen(old, new, 1);
        fs::write(&agents, text).unwrap();
        let input = serde_json::json!({ "hook_event_name": "PostToolUse", "tool_name": "Edit",
            "tool_input": { "file_path": agents, "old_string": old, "new_string": new } });
        assert_eq!(n8s(&["edited"], n.id, &input.to_string()), "");
    };
    let transcript = r#"{"type":"user","message":{"role":"user","content":"which indent do we use"}}"#;
    edit("one", "own 1");
    assert_eq!(hook(&env, n.id, "ok, go", transcript), "");
    fs::write(&agents, "own 1\ntheirs\nthree\n").unwrap();
    edit("three", "own 3");
    n8s(&["note", "1", "first", "note"], n.id, "");
    n8s(&["note", "1", "second note"], n.id, "");
    // A slash command takes nothing.
    assert_eq!(hook(&env, n.id, "/compact", transcript), "");
    let out = hook(&env, n.id, "ok, go", transcript);
    let v: serde_json::Value = serde_json::from_str(out.trim()).expect(&out);
    let note = v["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
    assert!(note.contains("-two\n+theirs\n"), "{note}");
    assert!(!note.contains("+own"), "{note}");
    let at = |s: &str| note.find(s).unwrap_or_else(|| panic!("{s}: {note}"));
    assert!(at("[n8s notice]") < at("[n8s note]") && at("first note") < at("second note"));
    assert_eq!(hook(&env, n.id, "ok, go", transcript), "", "given once");

    // Resumed: with no message everything stays for the next line; the
    // notes stay queued for the hook, the notice goes in the message.
    store
        .start(n.id, Session::on(Harness::Claude, "S".parse().unwrap()))
        .unwrap();
    store.close(n.id).unwrap();
    fs::write(&agents, "changed while closed\n").unwrap();
    n8s(&["note", "1", "while closed"], n.id, "");
    let first = |m| {
        launch::prepare(&env.ctx, n.id, Layer::default(), m)
            .unwrap()
            .1
            .argv
            .pop()
            .unwrap()
    };
    assert!(!first(None).contains("n8s notice"));
    let sent = first(Some("go on"));
    assert!(
        sent.starts_with("go on\n\n[n8s notice]") && sent.contains("+changed while closed"),
        "{sent}"
    );
    // The pi hook's command; the resumed message passes it.
    let added = n8s(&["notice", "1"], n.id, &sent);
    assert!(
        added.starts_with("[n8s note]") && added.ends_with("while closed"),
        "{added}"
    );
    assert_eq!(n8s(&["notice", "1"], n.id, "ok"), "");
}

/// A line of several subjects: Alt+Shift+s keeps it whole; else each new
/// part opens a chat, and the session gets the rest.
#[test]
fn a_split_line_opens_its_new_parts() {
    let Some(env) = common::setup() else { return };
    let ctx = &env.ctx;
    let store = &ctx.store;
    let ws = run::workspace(ctx).unwrap();
    let n = store.create(None, "Claude topic", "about parsers").unwrap();
    run::open(
        ctx,
        n.id,
        Layer {
            harness: Some(Harness::Claude),
            ..Layer::default()
        },
    )
    .unwrap();
    run::show(ctx, n.id, false).unwrap();
    wait_for("the fake of 1", || !args(store, NittyId(1)).is_empty());
    wait_for("the sidebar's row", || {
        ctx.tmux.capture(&ws.sidebar).unwrap().contains("Claude topic")
    });
    let line = "Today:\n1. make the parser faster\n2. plan the holiday trip\n3. buy a new bicycle";
    let plan: nanonities::domain::split::Plan = "0|1|2".parse().unwrap();

    let pass = store.get(NittyId(1)).unwrap().file(held::PASS);
    shift::offer_split(store, NittyId(1), line, &plan).unwrap();
    ctx.tmux.sign(&ws.sidebar, Verb::Stay, 0).unwrap();
    wait_for("an Enter in the pane", || lines(store, NittyId(1)) == [""]);
    assert!(pass.exists() && !shift::waiting(store, NittyId(1)) && store.get(NittyId(2)).is_err());

    shift::offer_split(store, NittyId(1), line, &plan).unwrap();
    assert!(!pass.exists());
    for (id, title, part) in [
        (2, "plan the holiday trip", "2. plan the holiday trip"),
        (3, "buy a new bicycle", "3. buy a new bicycle"),
    ] {
        wait_for("a new part's chat", || {
            !(store.get(NittyId(id)).is_err() || args(store, NittyId(id)).is_empty())
        });
        let child = store.get(NittyId(id)).unwrap();
        assert_eq!(child.title, title);
        assert_eq!(child.harness(), Some(Harness::Claude));
        assert_eq!(nanonities::domain::split::own(&child.seed).as_deref(), Some(part));
        assert!(child.seed.contains("1. make the parser faster"), "{}", child.seed);
    }
    wait_for("the kept part", || {
        lines(store, NittyId(1)) == ["", "INT", "Today: 1. make the parser faster"]
    });
    assert!(pass.exists(), "the hook lets the kept part through");
    assert_eq!(
        ctx.tmux.workspace().unwrap().unwrap().main,
        ctx.tmux.pane_of(NittyId(1)).unwrap().unwrap().id,
        "the session stays shown"
    );

    // No part stays: the first new chat is shown.
    shift::offer_split(store, NittyId(1), line, &"|0,1|2".parse().unwrap()).unwrap();
    wait_for("the chats", || {
        !(store.get(NittyId(5)).is_err() || args(store, NittyId(5)).is_empty())
    });
    wait_for("the first one shown", || {
        ctx.tmux
            .pane_of(NittyId(4))
            .unwrap()
            .is_some_and(|p| ctx.tmux.workspace().unwrap().is_some_and(|w| w.main == p.id))
    });
    let own = nanonities::domain::split::own(&store.get(NittyId(4)).unwrap().seed);
    assert_eq!(
        own.as_deref(),
        Some("1. make the parser faster\n2. plan the holiday trip")
    );
}

/// Needs the similarity model.
#[test]
#[ignore]
fn the_claude_hook_splits_a_line_of_several_subjects() {
    let Some(env) = common::setup() else { return };
    let _model = common::model();
    let store = &env.ctx.store;
    let n = store
        .create(None, "Rust parser error recovery", "about parsers")
        .unwrap();
    let user = serde_json::json!({"type":"user","message":{"role":"user","content":"how does the parser recover from a missing semicolon"}});
    let reply = |text: &str| {
        let a = serde_json::json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":text}]}});
        format!("{user}\n{a}")
    };
    let held = || fs::read_to_string(store.get(n.id).unwrap().file(held::SHIFT)).unwrap();
    let done = reply("It skips to the next statement.");
    let parser = "make the parser recover from a missing semicolon in match arms";
    let dinner = "what should I cook for dinner tonight with pasta and tomatoes";

    let line = format!("1. {parser}\n2. {dinner}");
    assert!(hook(&env, n.id, &line, &done).contains("several subjects"));
    assert!(held().lines().next().unwrap().ends_with(" split 0|1"), "{}", held());
    assert!(hook(&env, n.id, &format!("{dinner}\n\n{parser}"), &done).contains("several subjects"));
    assert!(held().lines().next().unwrap().ends_with(" split 1|0"), "{}", held());
    fs::remove_file(store.get(n.id).unwrap().file(held::SHIFT)).unwrap();

    // Not split: an answer by number or by yes, a first line, a short part,
    // one subject in two parts, a paste, one sentence.
    assert_eq!(hook(&env, n.id, &line, &reply("1. Keep it.\n2. Drop it.")), "");
    assert_eq!(
        hook(&env, n.id, &format!("yes, {parser}\n\n{dinner}"), &reply("Shall I?")),
        ""
    );
    assert_eq!(hook(&env, n.id, &line, ""), "");
    assert_eq!(hook(&env, n.id, &format!("{parser}\n\nthanks a lot"), &done), "");
    assert_eq!(
        hook(
            &env,
            n.id,
            &format!("{parser}\n\nadd parser tests for a missing semicolon"),
            &done
        ),
        ""
    );
    for m in [
        format!("{parser}\n\n```\n{dinner}\n```"),
        format!("{parser}, and {dinner}"),
    ] {
        assert!(!hook(&env, n.id, &m, &done).contains("several subjects"), "{m}");
    }
}

/// A new prompt with several subjects: each opens a top-level chat, on the
/// harness asked for, and the first is shown; Alt+Shift+s, also with no chat
/// yet, keeps one.
#[test]
fn a_new_prompt_opens_a_chat_per_subject() {
    let Some(env) = common::setup() else { return };
    let ctx = &env.ctx;
    let store = &ctx.store;
    let ws = run::workspace(ctx).unwrap();
    wait_for("the sidebar", || {
        ctx.tmux.capture(&ws.sidebar).unwrap().contains("project")
    });
    let text = "Today:\n1. make the parser faster\n2. plan the holiday trip\n3. make the parser smaller";
    let plan: nanonities::domain::split::Plan = "|0,2|1".parse().unwrap();
    let main = |id: NittyId| {
        ctx.tmux
            .pane_of(id)
            .unwrap()
            .is_some_and(|p| ctx.tmux.workspace().unwrap().is_some_and(|w| w.main == p.id))
    };

    shift::offer_new(store, text, None, &plan).unwrap();
    assert!(
        shift::new_prompt(ctx, "another", None, || {}).is_err(),
        "one waits at a time"
    );
    ctx.tmux.sign(&ws.sidebar, Verb::Stay, 0).unwrap();
    wait_for("the one chat", || {
        !(store.get(NittyId(1)).is_err() || args(store, NittyId(1)).is_empty())
    });
    assert_eq!(store.get(NittyId(1)).unwrap().seed, text);
    wait_for("it is shown", || main(NittyId(1)));
    assert!(!shift::new_waits(store) && store.get(NittyId(2)).is_err());

    shift::offer_new(store, text, Some(Harness::Claude), &plan).unwrap();
    let parts = [
        (
            2,
            "make the parser faster",
            "1. make the parser faster\n3. make the parser smaller",
        ),
        (3, "plan the holiday trip", "2. plan the holiday trip"),
    ];
    for (id, title, part) in parts {
        wait_for("a subject's chat", || {
            !(store.get(NittyId(id)).is_err() || args(store, NittyId(id)).is_empty())
        });
        let n = store.get(NittyId(id)).unwrap();
        assert_eq!((n.title.as_str(), n.parent()), (title, None));
        assert_eq!(n.harness(), Some(Harness::Claude));
        assert_eq!(nanonities::domain::split::own(&n.seed).as_deref(), Some(part));
        assert!(nanonities::domain::prompt::prompt_of(&n).starts_with("Today:"));
    }
    wait_for("the first is shown", || main(NittyId(2)));
    assert!(!shift::new_waits(store) && store.get(NittyId(4)).is_err());
}

/// Needs the similarity model.
#[test]
#[ignore]
fn a_new_prompt_is_split_only_when_its_subjects_differ() {
    let Some(env) = common::setup() else { return };
    let _model = common::model();
    let ctx = &env.ctx;
    let store = &ctx.store;
    let parser = "make the parser recover from a missing semicolon in match arms";
    let dinner = "what should I cook for dinner tonight with pasta and tomatoes";
    let new = |text: &str| shift::new_prompt(ctx, text, None, || {}).unwrap();
    assert_eq!(
        new(&format!("1. {parser}\n2. add parser tests for a missing semicolon")),
        Some(NittyId(1))
    );
    assert_eq!(new(&format!("{parser}, and {dinner}")), Some(NittyId(2)));
    assert_eq!(new(&format!("1. {parser}\n2. {dinner}")), None);
    assert!(shift::new_waits(store) && store.get(NittyId(3)).is_err());
}

/// claude's own screen asks something in the middle of a turn: the chat
/// waits for the user until its input is back, and the turn still runs.
#[test]
fn a_question_on_claudes_screen_waits_for_the_user() {
    let Some(env) = common::setup() else { return };
    let ctx = &env.ctx;
    let store = &ctx.store;
    let n = store.create(None, "Claude topic", "about parsers").unwrap();
    run::open(
        ctx,
        n.id,
        Layer {
            harness: Some(Harness::Claude),
            ..Layer::default()
        },
    )
    .unwrap();
    wait_for("the fake of 1", || !args(store, NittyId(1)).is_empty());
    let n = store.get(NittyId(1)).unwrap();
    let ask = |driven: bool| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_n8s"));
        c.arg("claude-ask")
            .env("N8S_RETURN", n.file(RETURN))
            .stdin(Stdio::null());
        if driven {
            c.env(nanonities::harness::drive::DRIVEN, "1");
        }
        let out = c.output().unwrap();
        assert!(
            out.status.success() && out.stdout.is_empty(),
            "the decision stays the user's"
        );
    };
    let row = || nanonities::app::rows::gather(ctx).unwrap().remove(0);
    ask(true);
    assert!(!n.file(ASKING).exists(), "a driver has its own questions");
    assert_eq!(row().mark(), "●");
    ask(false);
    assert_eq!(row().mark(), "!");
    assert!(
        row().waiting && !row().stats.waiting,
        "blocked, not its user's turn to write"
    );
    assert_eq!(
        run::close(ctx, NittyId(1), false).unwrap(),
        run::Closed::Busy,
        "the turn runs"
    );

    let pane = ctx.tmux.pane_of(NittyId(1)).unwrap().unwrap().id;
    for l in ["────────", "❯ x", "────────"] {
        ctx.tmux.type_line(&pane, l).unwrap();
    }
    wait_for("claude's input", || row().mark() == "●");
    // Not at once: the hook runs before the question is drawn.
    assert!(n.file(ASKING).exists());
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(10);
    fs::File::options()
        .write(true)
        .open(n.file(ASKING))
        .unwrap()
        .set_modified(old)
        .unwrap();
    assert_eq!(row().mark(), "●");
    assert!(!n.file(ASKING).exists());

    ask(false);
    held::through(store, NittyId(1), "go on").unwrap();
    assert!(!n.file(ASKING).exists());
}

/// Needs the similarity model. The chat a line was typed in is part of the new
/// chat's conversation: a line about it stays, one about neither leaves.
#[test]
#[ignore]
fn a_line_about_the_chat_it_came_from_stays() {
    let Some(env) = common::setup() else { return };
    let _model = common::model();
    let (ctx, store) = (&env.ctx, &env.ctx.store);
    let dinner = "what should I cook for dinner tonight with pasta and tomatoes";
    store.create(None, "Pasta recipes for dinner", dinner).unwrap();
    let judge = |from: Option<NittyId>, line: &str| {
        let seed = "how does the parser recover from a missing semicolon";
        let n = create::create_from(store, None, "Rust parser error recovery", seed, from).unwrap();
        let first = create::first_message(store, &n);
        let reply = "It skips to the next statement.";
        shift::judge(ctx, n.id, std::slice::from_ref(&first), reply, line).unwrap()
    };
    let tomorrow = "which pasta and tomatoes should I cook for dinner tomorrow";
    let here = Some(NittyId(1));
    assert_eq!(judge(here, tomorrow), Verdict::Same);
    assert_eq!(judge(None, tomorrow), Verdict::Shift);
    assert_eq!(
        judge(here, "recover from a missing semicolon in the parser too"),
        Verdict::Same
    );
    assert_eq!(
        judge(here, "remove the old worktrees and commit the channel file"),
        Verdict::Shift
    );
}
