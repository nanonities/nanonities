//! pi headless end to end, as `headless.rs` for claude: over a fake pi that
//! speaks `--mode rpc` and writes a transcript as pi does.

mod common;

use common::{Env, args, lines, wait_for};
use nanonities::app::ctx;
use nanonities::app::headless;
use nanonities::app::run;
use nanonities::domain::entry;
use nanonities::domain::keys::Verb;
use nanonities::domain::nitty::NittyId;
use nanonities::domain::nitty::{State, WAITING};
use nanonities::harness::drive;
use nanonities::harness::thread;
use nanonities::store::held;
use std::fs;
use std::os::unix::fs::PermissionsExt;

const FAKE: &str = r#"#!/bin/sh
printf '%s\0' "$@" > "$N8S_RETURN.args"
for a in "$@"; do
  [ "$last" = --session-id ] && sid=$a
  [ "$last $a" = "--mode rpc" ] && rpc=1
  last=$a
done
echo "start $$ ${rpc:-screen}" >> "$N8S_RETURN.runs"
trap 'echo "end $$" >> "$N8S_RETURN.runs"' EXIT
trap 'exit 143' TERM HUP
folder="$PI_CODING_AGENT_DIR/sessions/--$(pwd -P | sed 's|^/||; s|/|-|g')--"
mkdir -p "$folder"
t="$folder/T_$sid.jsonl"
if [ -z "$rpc" ]; then
  echo "pi's screen of $sid"
  while IFS= read -r line; do :; done
  exit 0
fi
echo "Warning: No project session found" >&2
at() { date -u +%Y-%m-%dT%H:%M:%S.%3NZ; }
say() { printf '%s\n' "$1"; }
entry() { printf '%s\n' "{\"type\":\"message\",\"timestamp\":\"$(at)\",\"message\":{\"role\":\"$1\",\"content\":[$2]}}" >> "$t"; }
delta() { say "{\"type\":\"message_update\",\"assistantMessageEvent\":{\"type\":\"text_delta\",\"contentIndex\":0,\"delta\":\"$1\"}}"; }
reply() {
  say '{"type":"message_start","message":{"role":"assistant","content":[]}}'
  delta "$1"
  say "{\"type\":\"message_update\",\"assistantMessageEvent\":{\"type\":\"text_end\",\"contentIndex\":0,\"content\":\"$1\"}}"
  entry assistant "{\"type\":\"text\",\"text\":\"$1\"}"
  say '{"type":"message_end","message":{"role":"assistant","stopReason":"stop"}}'
}
answer() { say "{\"id\":\"$id\",\"type\":\"response\",\"command\":\"$1\",\"success\":$2}"; }
percent() { echo "{\"percent\":$1}" > "${N8S_RETURN%return.md}usage"; }
percent 5
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$N8S_RETURN.lines"
  id=$(printf '%s\n' "$line" | sed 's/.*"id":"\(n8s-[0-9]*\)".*/\1/')
  case "$line" in
    *'"get_commands"'*) answer get_commands 'true,"data":{"commands":[{"name":"ask"}]}'; continue ;;
    *'"type":"compact"'*)
      say '{"type":"compaction_start","reason":"manual"}'
      say '{"type":"compaction_end","reason":"manual","result":{"summary":"s"}}'
      answer compact true; continue ;;
    *'"type":"prompt"'*) ;;
    *) continue ;;
  esac
  text=$(printf '%s\n' "$line" | sed 's/.*"message":"\(.*\)","streamingBehavior".*/\1/')
  case "$text" in
    "die early") echo "out of memory" >&2; exit 3 ;;
    "no key") [ -e "$N8S_RETURN.key" ] || { answer prompt 'false,"error":"No API key found"'; continue; } ;;
    /ask)
      say '{"type":"extension_ui_request","id":"D2","method":"select","title":"Tea or coffee?","options":["Tea","Coffee"]}'
      IFS= read -r line; printf '%s\n' "$line" >> "$N8S_RETURN.lines"
      say '{"type":"extension_ui_request","id":"N","method":"notify","message":"noted your drink"}'
      answer prompt 'true,"data":{"disposition":"handled"}'; continue ;;
  esac
  entry user "{\"type\":\"text\",\"text\":\"$text\"}"
  answer prompt 'true,"data":{"disposition":"started"}'
  say '{"type":"agent_start"}'
  aborted=false
  case "$text" in
    "count slowly")
      delta "one two"
      while IFS= read -r line; do case "$line" in *'"abort"'*) break ;; esac; done
      aborted=true ;;
    "try twice")
      say '{"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":"overloaded"}}'
      say '{"type":"agent_end","messages":[],"willRetry":true}'
      say '{"type":"auto_retry_start","attempt":1,"maxAttempts":3,"delayMs":1,"errorMessage":"overloaded"}'
      while [ ! -e "$N8S_RETURN.go" ]; do sleep 0.05; done
      say '{"type":"agent_start"}'
      reply "second try" ;;
    "make a file")
      say '{"type":"message_update","assistantMessageEvent":{"type":"toolcall_end","contentIndex":0,"toolCall":{"name":"bash","arguments":{"command":"touch a.txt"}}}}'
      entry assistant '{"type":"toolCall","name":"bash","arguments":{"command":"touch a.txt"}}'
      say '{"type":"extension_ui_request","id":"D1","method":"confirm","title":"Run this?","message":"touch a.txt"}'
      IFS= read -r line
      case "$line" in *'"confirmed":true'*) reply "made it" ;; *) reply "did not" ;; esac ;;
    "Hand this nitty off:"*) echo "handoff of $N8S_NITTY" > "${N8S_RETURN%return.md}handoff.md"; reply "handed off" ;;
    "fill the context") percent 95; reply "full" ;;
    *"move this") "$N8S_EXE" shift > "$N8S_RETURN.shift" 2>&1; reply "not for this chat" ;;
    "yes, build") printf -- '- Decided: x\n\n## Next\n\nBuild the thing\n' > "$N8S_RETURN"; reply "it builds" ;;
    *) reply "you said $text" ;;
  esac
  say '{"type":"agent_end","messages":[],"willRetry":false}'
  say "{\"type\":\"agent_settled\",\"aborted\":$aborted}"
done
"#;

fn main_pane(env: &Env) -> String {
    env.ctx.tmux.workspace().unwrap().unwrap().main
}

fn screen(env: &Env) -> String {
    env.ctx.tmux.capture(&main_pane(env)).unwrap()
}

fn sees(env: &Env, text: &str) {
    let start = std::time::Instant::now();
    while !screen(env).contains(text) {
        assert!(start.elapsed().as_secs() < 10, "no {text:?} in\n{}", screen(env));
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[test]
fn pi_chats_run_headless_too() {
    let Some(env) = common::setup() else { return };
    // SAFETY: the only test of this binary, before any thread or server.
    unsafe { std::env::set_var("PI_CODING_AGENT_DIR", env.dir.path().join("pi-agent")) };
    let fake = env.dir.path().join("fake-pi");
    fs::write(&fake, FAKE).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let config = env.ctx.global_path.clone().unwrap();
    fs::write(
        &config,
        format!(
            "harness = \"pi\"\nheadless = true\n[commands]\npi = \"{}\"\n",
            fake.display()
        ),
    )
    .unwrap();
    let ctx = ctx::Ctx::with(
        nanonities::store::Store {
            root: env.ctx.store.root.clone(),
        },
        nanonities::app::tmux::Tmux {
            socket: env.ctx.tmux.socket.clone(),
            session: env.ctx.tmux.session.clone(),
        },
        Some(config),
        env.ctx.exe.clone(),
    )
    .unwrap();
    let env = Env { ctx, ..env };
    let ctx = &env.ctx;
    let (store, t) = (&ctx.store, &ctx.tmux);
    let file = |id: NittyId, name: &str| store.get(id).unwrap().file(name);
    let waiting = |id: NittyId| file(id, WAITING).exists();
    let ws = run::workspace(ctx).unwrap();
    let home = ws.main.clone();

    // The first line starts pi with its protocol, and is sent through it.
    t.type_line(&home, "First subject").unwrap();
    sees(&env, "→ First subject · pi");
    wait_for("the turn's end", || waiting(NittyId(1)));
    let a = args(store, NittyId(1));
    assert!(
        a.starts_with(&["--mode".into(), "rpc".into()])
            && a.contains(&"--session-id".into())
            && !a.contains(&"--".into()),
        "{a:?}"
    );
    assert!(
        lines(store, NittyId(1))[1].contains("[nanonities] nitty 1"),
        "{:?}",
        lines(store, NittyId(1))
    );
    t.type_line(&home, "go on").unwrap();
    sees(&env, "you said go on");

    // Its slash commands: by the protocol, or refused.
    t.type_line(&home, "/compact").unwrap();
    sees(&env, "context compacted");
    t.type_line(&home, "/tree").unwrap();
    sees(&env, "/tree needs pi's own screen: alt+shift+r");

    // Text while it is written; a line written meanwhile waits; esc cuts.
    t.type_line(&home, "count slowly").unwrap();
    sees(&env, "one two");
    assert!(!waiting(NittyId(1)));
    t.type_line(&home, "then this").unwrap();
    sees(&env, "next, when this turn ends: then this");
    t.keys(&home, &["Escape"]).unwrap();
    sees(&env, "you said then this");

    // Two agent runs for one line are one turn.
    t.type_line(&home, "try twice").unwrap();
    sees(&env, "try 1 of 3 failed: overloaded");
    assert!(!waiting(NittyId(1)), "the retry is still to come");
    fs::write(file(NittyId(1), "return.md.go"), "").unwrap();
    sees(&env, "second try");
    wait_for("the turn's end", || waiting(NittyId(1)));

    // An extension's dialogs: a yes or no, and a choice.
    t.type_line(&home, "make a file").unwrap();
    sees(&env, "! 1 asks: Run this?");
    sees(&env, "bash: touch a.txt");
    std::thread::sleep(std::time::Duration::from_millis(500));
    t.keys(&home, &["M-y"]).unwrap();
    sees(&env, "made it");
    t.type_line(&home, "/ask").unwrap();
    sees(&env, "Tea or coffee?");
    std::thread::sleep(std::time::Duration::from_millis(500));
    t.keys(&home, &["M-2"]).unwrap();
    sees(&env, "noted your drink");
    assert!(
        lines(store, NittyId(1))
            .iter()
            .any(|l| l.contains(r#""id":"D2""#) && l.contains(r#""value":"Coffee""#))
    );

    // A line pi does not take is kept, and goes with the next one.
    t.type_line(&home, "no key").unwrap();
    sees(&env, "No API key found (not sent yet: no key)");
    fs::write(file(NittyId(1), "return.md.key"), "").unwrap();
    t.type_line(&home, "now then").unwrap();
    sees(&env, "you said no key");
    sees(&env, "you said now then");

    // pi's own screen and back: one process at a time, the same session.
    let session = store.get(NittyId(1)).unwrap().session().unwrap().id.to_string();
    wait_for("the turn's end", || waiting(NittyId(1)));
    t.sign(&ws.sidebar, Verb::Screen, 0).unwrap();
    sees(&env, &format!("pi's screen of {session}"));
    assert!(!drive::driven(&store.get(NittyId(1)).unwrap()));
    t.sign(&ws.sidebar, Verb::Screen, 0).unwrap();
    wait_for("the timeline back", || main_pane(&env) == home);
    t.type_line(&home, "back again").unwrap();
    sees(&env, "you said back again");
    assert!(args(store, NittyId(1)).contains(&session));
    let runs = fs::read_to_string(file(NittyId(1), "return.md.runs")).unwrap();
    let kinds: Vec<&str> = runs
        .lines()
        .map(|l| {
            if l.starts_with("end") {
                "end"
            } else {
                l.rsplit(' ').next().unwrap()
            }
        })
        .collect();
    assert_eq!(kinds, ["1", "end", "screen", "end", "1"]);

    // Over budget, by the usage file: a handoff, then the line's own chat.
    t.type_line(&home, "fill the context").unwrap();
    sees(&env, "pi 95%");
    wait_for("the turn's end", || waiting(NittyId(1)));
    t.type_line(&home, "next step").unwrap();
    wait_for("the handoff's child", || {
        store.get(NittyId(2)).is_ok_and(|c| c.state() == State::Open)
    });
    let c = store.get(NittyId(2)).unwrap();
    assert!(
        c.seed.contains("handoff of 1") && c.seed.ends_with("next step"),
        "{}",
        c.seed
    );
    sees(&env, &format!("→ {}", c.title));
    // The parent has the same title: until its usage goes, the prompt is its.
    wait_for("the prompt on the child", || !screen(&env).contains("pi 95%"));

    // It ends in the middle: said why, not by its first warning, and the line
    // is kept.
    wait_for("the turn's end", || waiting(NittyId(2)));
    t.type_line(&home, "die early").unwrap();
    sees(&env, "out of memory (not sent yet: die early)");
    wait_for("no pane", || t.pane_of(NittyId(2)).unwrap().is_none());
    fs::remove_file(file(NittyId(2), drive::LIVE)).unwrap();
    fs::remove_file(file(NittyId(2), drive::INBOX)).unwrap();
    t.type_line(&home, "are you there").unwrap();
    sees(&env, "you said are you there");

    // A yes to a build closes the chat, and the build runs on pi too.
    wait_for("the turn's end", || waiting(NittyId(2)));
    t.type_line(&home, "yes, build").unwrap();
    wait_for("the build", || {
        store.get(NittyId(3)).is_ok_and(|n| n.state() == State::Open)
    });
    let closed = store.get(NittyId(2)).unwrap();
    assert_eq!((closed.state(), drive::driven(&closed)), (State::Closed, false));
    wait_for("the turn's end", || waiting(NittyId(3)));
    assert!(drive::driven(&store.get(NittyId(3)).unwrap()));

    // Left idle, its process ends; the next line resumes it.
    assert!(!file(NittyId(1), held::PASS).exists());
    let limits = nanonities::domain::config::IdleLimits {
        after: 60.0,
        cap: 0,
        quiet: 0.0,
    };
    let now = nanonities::domain::clock::seconds();
    let mut idle = nanonities::app::idle::Idle::default();
    let mut tick = |now| {
        idle.tick(
            ctx,
            &nanonities::app::rows::gather(ctx).unwrap(),
            &Default::default(),
            limits,
            now,
        )
        .unwrap()
    };
    assert_eq!(tick(now), [NittyId(0); 0]);
    std::thread::sleep(std::time::Duration::from_millis(2100));
    assert_eq!(tick(now + 100), [NittyId(1)], "3 is shown");
    wait_for("the end", || !drive::driven(&store.get(NittyId(1)).unwrap()));
    headless::send(ctx, NittyId(1), "still here").unwrap();
    wait_for("the resume", || {
        lines(store, NittyId(1)).iter().any(|l| l.contains("still here"))
    });

    // Everything the user wrote is in the transcript once.
    wait_for("the turn's end", || waiting(NittyId(1)));
    let all = thread::of(&store.root, &store.get(NittyId(1)).unwrap());
    for line in ["go on", "then this", "no key", "now then", "back again", "still here"] {
        assert_eq!(
            all.iter().filter(|e| **e == entry::Entry::User(line.into())).count(),
            1,
            "{line} in {all:?}"
        );
    }

    let next = NittyId(store.all().unwrap().iter().map(|n| n.id.0).max().unwrap() + 1);
    common::agent_moves_a_line(&env, NittyId(1), next);
}
