//! The switch to the fallback harness, end to end: a fake claude that stops
//! at its 5-hour limit, and a fake pi where the chats go on.

mod common;

use common::{Env, lines, wait_for};
use nanonities::app::run;
use nanonities::domain::harness::Harness;
use nanonities::domain::keys::Verb;
use nanonities::domain::nitty::{NittyId, State};
use nanonities::harness::drive::Live;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

/// Speaks `--mode rpc` as far as a first line needs it.
const PI: &str = r#"#!/bin/sh
printf '%s\0' "$@" > "$N8S_RETURN.args"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$N8S_RETURN.lines"
  id=$(printf '%s\n' "$line" | sed 's/.*"id":"\(n8s-[0-9]*\)".*/\1/')
  answer() { printf '%s\n' "{\"id\":\"$id\",\"type\":\"response\",\"command\":\"$1\",\"success\":true,\"data\":$2}"; }
  case "$line" in
    *'"get_commands"'*) answer get_commands '{"commands":[]}' ;;
    *'"type":"prompt"'*)
      answer prompt '{"disposition":"started"}'
      printf '%s\n' '{"type":"agent_start"}' '{"type":"agent_end","messages":[],"willRetry":false}' '{"type":"agent_settled","aborted":false}' ;;
  esac
done
"#;

fn sees(env: &Env, pane: &str, text: &str) {
    let screen = || env.ctx.tmux.capture(pane).unwrap();
    let words = |s: String| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let start = std::time::Instant::now();
    while !words(screen()).contains(text) {
        assert!(start.elapsed().as_secs() < 10, "no {text:?} in\n{}", screen());
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_yes_at_claudes_limit_moves_the_stopped_chats_to_the_fallback() {
    let Some(env) = common::setup() else { return };
    let (env, _) = common::headless(env);
    let pi = env.dir.path().join("fallback-pi");
    fs::write(&pi, PI).unwrap();
    fs::set_permissions(&pi, fs::Permissions::from_mode(0o755)).unwrap();
    let config = env.ctx.global_path.clone().unwrap();
    let text = fs::read_to_string(&config).unwrap();
    let fallback = "[fallback]\nharness = \"pi\"\nllm = \"xai/grok-4.7\"\n";
    fs::write(&config, format!("{text}pi = \"{}\"\n{fallback}", pi.display())).unwrap();
    let (store, t) = (&env.ctx.store, &env.ctx.tmux);
    let ws = run::workspace(&env.ctx).unwrap();
    let home = ws.main.as_str();
    let limited = |id| store.get(id).is_ok_and(|n| Live::load(&n).limit.is_some());

    // Two chats stop at the limit; the first has a worktree of its own.
    sees(&env, home, "→ new chat · claude");
    let tree = store.dir().join("worktrees/1");
    fs::create_dir_all(&tree).unwrap();
    t.type_line(home, "Parsers reach the limit").unwrap();
    wait_for("the first limit", || limited(NittyId(1)));
    t.sign(home, Verb::New, 0).unwrap();
    sees(&env, home, "→ new chat · claude");
    t.type_line(home, "Lexers reach the limit").unwrap();
    wait_for("the second limit", || limited(NittyId(2)));

    // One question for both; nothing moves before the answer.
    sees(&env, home, "Should I switch to pi (xai/grok-4.7)?");
    sees(&env, home, "! claude: 5-hour limit, resets ");
    assert_eq!(store.all().unwrap().len(), 2);
    std::thread::sleep(Duration::from_secs(1));
    t.literal(home, "\x1by").unwrap();
    let children = || {
        let all = store.all().unwrap();
        all.into_iter()
            .filter(|n| n.id > NittyId(2) && n.state() == State::Open)
            .collect::<Vec<_>>()
    };
    wait_for("both to go on", || children().len() == 2);
    for c in children() {
        assert_eq!((c.harness(), c.llm()), (Some(Harness::Pi), Some("xai/grok-4.7")));
        let old = c.parent().unwrap();
        wait_for("its first line", || lines(store, c.id).len() > 1);
        let sent = lines(store, c.id)[1].clone();
        assert!(sent.contains(&format!("Continues nitty {old} ")), "{sent}");
        let own = format!("Its worktree is {}: go on there", tree.display());
        assert_eq!(sent.contains(&own), old == NittyId(1), "{sent}");
        assert_eq!(store.get(old).unwrap().state(), State::Open);
    }

    sees(&env, home, "→ Lexers reach the limit · pi");

    // New chats start there too, and nothing is asked or moved again.
    t.sign(home, Verb::New, 0).unwrap();
    sees(&env, home, "→ new chat · pi · on the fallback until ");
    std::thread::sleep(Duration::from_secs(2));
    let screen = t.capture(home).unwrap();
    assert!(!screen.contains("Should I switch"), "{screen}");
    assert_eq!(store.all().unwrap().len(), 4);
    t.type_line(home, "Something else").unwrap();
    wait_for("a new chat on pi", || {
        store
            .get(NittyId(5))
            .is_ok_and(|n| n.harness() == Some(Harness::Pi) && n.parent().is_none())
    });
}
