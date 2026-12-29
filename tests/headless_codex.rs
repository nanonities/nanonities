//! codex chats without a terminal: `codex app-server`, which chooses the
//! session's id itself, and codex's login.

mod common;

use common::{Env, Terminals, args, lines, program, sees, wait_for};
use nanonities::app::ctx::Ctx;
use nanonities::app::tmux::Tmux;
use nanonities::app::{headless, run};
use nanonities::domain::entry::Entry;
use nanonities::domain::harness::Harness;
use nanonities::domain::keys::Verb;
use nanonities::domain::nitty::{NittyId, State, WAITING};
use nanonities::harness::{drive, thread};
use nanonities::store::Store;
use serde_json::Value;
use std::fs;
use std::time::Duration;

/// Speaks codex's protocol, cut to what n8s reads, and writes its transcript.
/// Its login is the file `<itself>.key`.
const FAKE: &str = r#"#!/bin/sh
case "$*" in
  "login status") if [ -e "$0.key" ]; then echo "API key configured - ***"; else echo "Not logged in"; exit 1; fi; exit 0 ;;
  "login --with-api-key") [ -t 0 ] && { echo "needs a pipe"; exit 1; }; IFS= read -r k; echo "$k" > "$0.key"; exit 0 ;;
  login) printf 'fake login of codex: '; read -r _; echo account > "$0.key"; exit 0 ;;
  logout) rm "$0.key"; echo "Successfully logged out"; exit 0 ;;
esac
printf '%s\0' "$@" > "$N8S_RETURN.args"
at() { date -u +%Y-%m-%dT%H:%M:%S.%3NZ; }
say() { printf '%s\n' "$1"; }
told() { say "{\"method\":\"$1\",\"params\":{\"threadId\":\"$sid\",$2}}"; }
kept() { printf '%s\n' "{\"timestamp\":\"$(at)\",\"type\":\"event_msg\",\"payload\":{\"type\":\"item_completed\",\"item\":$1}}" >> "$t"; }
reply() {
  told item/started '"item":{"type":"agentMessage","id":"m","text":""}'
  told item/agentMessage/delta "\"itemId\":\"m\",\"delta\":\"$1\""
  told item/completed "\"item\":{\"type\":\"agentMessage\",\"id\":\"m\",\"text\":\"$1\"}"
  kept "{\"type\":\"AgentMessage\",\"content\":[{\"type\":\"Text\",\"text\":\"$1\"}]}"
}
ended() { told turn/completed "\"turn\":{\"id\":\"t$id\",\"status\":\"$1\",\"error\":null}"; }
next() { IFS= read -r line && printf '%s\n' "$line" >> "$N8S_RETURN.lines"; }
thread() { say "{\"id\":$id,\"result\":{\"thread\":{\"id\":\"$sid\"},\"model\":\"gpt-5.5\",\"cwd\":\"$(pwd -P)\",\"sandbox\":{\"type\":\"workspaceWrite\"}}}"; }
while next; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"initialize"'*) say "{\"id\":$id,\"result\":{}}"; continue ;;
    *'"thread/start"'*)
      ms=$(printf '%012x' "$(date +%s%3N)")
      sid="$(echo "$ms" | cut -c1-8)-$(echo "$ms" | cut -c9-12)-7253-af1e-ad9406aad7a9"
      d="$CODEX_HOME/sessions/$(date +%Y/%m/%d)"; mkdir -p "$d"
      t="$d/rollout-$(date +%Y-%m-%dT%H-%M-%S)-$sid.jsonl"
      thread; continue ;;
    *'"thread/resume"'*)
      sid=$(printf '%s\n' "$line" | sed 's/.*"threadId":"\([^"]*\)".*/\1/')
      t=$(find "$CODEX_HOME/sessions" -name "*$sid.jsonl")
      if [ -e "$CODEX_HOME/broken" ]; then say "{\"id\":$id,\"error\":{\"code\":-32600,\"message\":\"no rollout found\"}}"; else thread; fi
      continue ;;
    *'"thread/compact/start"'*)
      say "{\"id\":$id,\"result\":{}}"
      told turn/started "\"turn\":{\"id\":\"t$id\"}"
      ended completed; continue ;;
    *'"turn/start"'*) ;;
    *) continue ;;
  esac
  text=$(printf '%s\n' "$line" | sed 's/.*"input":\[{"text":"\([^"\\]*\).*/\1/')
  kept "{\"type\":\"UserMessage\",\"content\":[{\"type\":\"text\",\"text\":\"$text\"}]}"
  say "{\"id\":$id,\"result\":{\"turn\":{\"id\":\"t$id\"}}}"
  told turn/started "\"turn\":{\"id\":\"t$id\"}"
  how=completed
  case "$text" in
    "count slowly")
      told item/agentMessage/delta '"itemId":"m","delta":"one two"'
      while next; do case "$line" in *'"turn/interrupt"'*) break ;; esac; done
      how=interrupted ;;
    "make a file")
      told item/started '"item":{"type":"commandExecution","id":"c","command":"/bin/bash -lc '"'touch a.txt'"'"}'
      say "{\"id\":0,\"method\":\"item/commandExecution/requestApproval\",\"params\":{\"threadId\":\"$sid\",\"itemId\":\"c\",\"command\":\"/bin/bash -lc 'touch a.txt'\",\"cwd\":\"$(pwd -P)\"}}"
      next
      told item/completed '"item":{"type":"commandExecution","id":"c","command":"ls"}'
      case "$line" in *'"accept"'*) reply "made it" ;; *) reply "did not" ;; esac ;;
    *"move this") "$N8S_EXE" shift > "$N8S_RETURN.shift" 2>&1; reply "not for this chat" ;;
    "write the rules")
      echo "a rule" >> AGENTS.md
      told item/completed "\"item\":{\"type\":\"fileChange\",\"id\":\"f\",\"status\":\"completed\",\"changes\":[{\"path\":\"$(pwd -P)/AGENTS.md\",\"kind\":{\"type\":\"update\",\"move_path\":null},\"diff\":\"@@ -1 +1,2 @@\\n rules\\n+a rule\\n\"}]}"
      reply "wrote it" ;;
    *) reply "you said $text" ;;
  esac
  ended $how
done
"#;

/// The texts of the last line sent.
fn texts(env: &Env, id: NittyId) -> Vec<String> {
    let last = lines(&env.ctx.store, id)
        .into_iter()
        .rfind(|l| l.contains("\"turn/start\""))
        .unwrap();
    let v: Value = serde_json::from_str(&last).unwrap();
    let input = v["params"]["input"].as_array().unwrap();
    input.iter().map(|t| t["text"].as_str().unwrap().to_string()).collect()
}

#[test]
fn codex_chats_run_headless_and_codex_logs_in() {
    let Some(env) = common::setup() else { return };
    // SAFETY: the only test of this binary, before any thread or server.
    unsafe { std::env::set_var("CODEX_HOME", env.dir.path().join("codex-home")) };
    let (env, _) = common::headless(env);
    let codex = env.dir.path().join("fake-codex");
    program(&codex, FAKE);
    let config = env.ctx.global_path.clone().unwrap();
    let text = fs::read_to_string(&config).unwrap();
    fs::write(&config, format!("{text}codex = \"{}\"\n", codex.display())).unwrap();
    // The configuration is read once.
    let ctx = Ctx::with(
        Store {
            root: env.ctx.store.root.clone(),
        },
        Tmux {
            socket: env.ctx.tmux.socket.clone(),
            session: env.ctx.tmux.session.clone(),
        },
        Some(config),
        env.ctx.exe.clone(),
    )
    .unwrap();
    let env = Env { ctx, ..env };
    let rules = env.ctx.store.root.join("AGENTS.md");
    fs::write(&rules, "rules\n").unwrap();

    let (store, t) = (&env.ctx.store, &env.ctx.tmux);
    let terms = Terminals::new(&env);
    terms.n8s();
    let ws = run::workspace(&env.ctx).unwrap();
    let home = ws.main.as_str();
    let id = NittyId(1);
    let line = |l: &str| t.type_line(home, l).unwrap();
    let file = |name: &str| store.get(id).unwrap().file(name);
    let ended = || wait_for("the turn's end", || file(WAITING).exists());
    let pause = || std::thread::sleep(Duration::from_millis(500));

    // Its login, by name from a claude prompt: the key by a pipe, not shown.
    let key = codex.with_extension("key");
    sees(&env, home, "→ new chat · claude");
    line("/login codex --api-key");
    terms.sees("The API key, which is not shown");
    terms.press(&["sk-hidden"]);
    pause();
    assert!(!terms.screen().contains("sk-hidden"), "{}", terms.screen());
    terms.press(&["Enter"]);
    sees(&env, home, "codex: logged in");
    assert_eq!(fs::read_to_string(&key).unwrap(), "sk-hidden\n");
    line("/logout codex");
    sees(&env, home, "codex: logged out");
    assert!(!key.exists());
    line("/login codex");
    terms.sees("fake login of codex:");
    terms.press(&["Enter"]);
    pause();
    assert_eq!(fs::read_to_string(&key).unwrap(), "account\n");

    // The key for the next harness reaches it, and the chat keeps codex's id.
    t.sign(home, Verb::Harness, 0).unwrap();
    sees(&env, home, "→ new chat · codex");
    line("First subject");
    sees(&env, home, "→ First subject · codex");
    sees(&env, home, "you said [nanonities] nitty 1");
    ended();
    let n = store.get(id).unwrap();
    assert_eq!(n.harness(), Some(Harness::Codex));
    let session = n.session().unwrap().id.to_string();
    assert!(session.ends_with("-7253-af1e-ad9406aad7a9"), "{session}");
    assert_eq!(args(store, id), ["app-server"]);
    let started = lines(store, id);
    assert!(
        started[2].contains("\"thread/start\"") && started[2].contains("developerInstructions"),
        "{started:?}"
    );

    // A command waits for a yes.
    line("make a file");
    sees(&env, home, "$ touch a.txt");
    pause();
    t.keys(home, &["M-y"]).unwrap();
    sees(&env, home, "made it");
    ended();
    line("make a file");
    sees(&env, home, "$ touch a.txt");
    pause();
    t.keys(home, &["M-n"]).unwrap();
    sees(&env, home, "did not");
    ended();

    // Its own edit of a shared file is no news to it; another's is.
    line("write the rules");
    sees(&env, home, "wrote it");
    ended();
    line("go on");
    sees(&env, home, "you said go on");
    assert_eq!(texts(&env, id), ["go on"]);
    ended();
    fs::write(&rules, "rules\na rule\nof another\n").unwrap();
    line("and now");
    sees(&env, home, "you said and now");
    let sent = texts(&env, id);
    assert!(sent.len() == 2 && sent[1].contains("of another"), "{sent:?}");
    ended();

    // Cut, and its commands.
    line("count slowly");
    sees(&env, home, "one two");
    line("then this");
    sees(&env, home, "next, when this turn ends: then this");
    t.keys(home, &["Escape"]).unwrap();
    sees(&env, home, "you said then this");
    ended();
    line("/review");
    sees(&env, home, "/review needs codex's own screen");
    line("/compact");
    wait_for("the compaction", || {
        lines(store, id).last().unwrap().contains("thread/compact/start")
    });
    ended();

    // Ended, and resumed by the next line.
    let gone = || wait_for("the end", || !drive::driven(&store.get(id).unwrap()));
    headless::stop(&env.ctx, &store.get(id).unwrap()).unwrap();
    gone();
    headless::send(&env.ctx, id, "back again").unwrap();
    sees(&env, home, "you said back again");
    ended();
    assert!(
        lines(store, id)
            .iter()
            .any(|l| l.contains("thread/resume") && l.contains(&session))
    );

    // It cannot be resumed: said why, and the line is kept.
    headless::stop(&env.ctx, &store.get(id).unwrap()).unwrap();
    gone();
    let broken = env.dir.path().join("codex-home/broken");
    fs::write(&broken, "").unwrap();
    headless::send(&env.ctx, id, "are you there").unwrap();
    sees(
        &env,
        home,
        "codex did not start: no rollout found (not sent yet: are you there)",
    );
    fs::remove_file(&broken).unwrap();
    gone();
    headless::send(&env.ctx, id, "once more").unwrap();
    sees(&env, home, "you said once more");
    ended();

    let n = store.get(id).unwrap();
    assert_eq!(
        (n.state(), n.session().unwrap().id.as_str()),
        (State::Open, &session[..])
    );
    let all = thread::of(&store.root, &n);
    for said in [
        "go on",
        "and now",
        "then this",
        "back again",
        "are you there",
        "once more",
    ] {
        let times = all.iter().filter(|e| **e == Entry::User(said.into())).count();
        assert_eq!(times, 1, "{said} in {all:?}");
    }

    let next = NittyId(store.all().unwrap().iter().map(|n| n.id.0).max().unwrap() + 1);
    common::agent_moves_a_line(&env, id, next);
}
