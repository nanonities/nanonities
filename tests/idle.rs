//! Idle harness processes end, and only those nothing holds: the real
//! sidebar on a private server, with a fake pi that draws pi's input box.

mod common;

use common::{Env, args, lines, wait_for};
use nanonities::app::run;
use nanonities::domain::nitty::NittyId;
use nanonities::domain::nitty::{State, WAITING};
use nanonities::store::held::HANDOFF_WAIT;
use std::fs;
use std::io::Write;
use std::time::Duration;

/// `draft` leaves a text in the box, `job` a command running.
const FAKE: &str = r#"#!/bin/sh
printf '%s\0' "$@" > "$N8S_RETURN.args"
box() { printf '\033[2J\033[H──────────\n%s\n──────────\n' "$1"; }
box ''
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$N8S_RETURN.lines"
  case "$line" in
    draft) box 'unsent words' ;;
    job) sleep 300 & box '' ;;
    *) box '' ;;
  esac
done
"#;

fn setup(idle: &str) -> Option<Env> {
    let env = common::setup()?;
    fs::write(env.dir.path().join("fake-pi"), FAKE).unwrap();
    let mut config = fs::OpenOptions::new()
        .append(true)
        .open(env.dir.path().join("config.toml"))
        .unwrap();
    write!(config, "\n[idle]\n{idle}\n").unwrap();
    run::workspace(&env.ctx).unwrap();
    Some(env)
}

/// An open chat with its fake running, hidden, after it read `line`.
fn chat(env: &Env, title: &str, line: &str) -> NittyId {
    let n = env.ctx.store.create(None, title, "Go.").unwrap();
    let (_, pane) = run::open(&env.ctx, n.id, Default::default()).unwrap();
    wait_for("the fake", || !args(&env.ctx.store, n.id).is_empty());
    env.ctx.tmux.type_line(&pane, line).unwrap();
    wait_for("the line", || lines(&env.ctx.store, n.id) == [line]);
    n.id
}

fn turn_ended(env: &Env, id: NittyId) {
    fs::write(env.ctx.store.get(id).unwrap().file(WAITING), "").unwrap();
}

fn live(env: &Env) -> Vec<NittyId> {
    env.ctx.tmux.live().unwrap().into_keys().collect()
}

#[test]
fn an_idle_process_ends_and_its_chat_goes_on() {
    let Some(env) = setup("after = 0.05\ncap = 0") else {
        return;
    };
    let store = &env.ctx.store;
    let idle = chat(&env, "Idle", "hi");
    let turn = chat(&env, "In a turn", "hi");
    let draft = chat(&env, "With a draft", "draft");
    let job = chat(&env, "With a job", "job");
    let handoff = chat(&env, "Handing off", "hi");
    let shown = chat(&env, "Shown", "hi");
    fs::write(store.get(handoff).unwrap().file(HANDOFF_WAIT), "a line").unwrap();
    run::show(&env.ctx, shown, false).unwrap();
    for id in [idle, draft, job, handoff, shown] {
        turn_ended(&env, id);
    }

    wait_for("the idle one to end", || !live(&env).contains(&idle));
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(live(&env), [turn, draft, job, handoff, shown]);
    assert_eq!(store.get(idle).unwrap().state(), State::Open);
    // The oldest of six: below the lines the sidebar shows.
    let row = || {
        nanonities::app::rows::gather(&env.ctx)
            .unwrap()
            .into_iter()
            .find(|r| r.id == idle)
            .unwrap()
    };
    wait_for("the ended process", || {
        row().run == nanonities::domain::activity::Run::Ended
    });
    assert_eq!(row().mark(), "✓", "it stays finished");

    // Writing there resumes the session; out of the main area, the other ends.
    let pane = run::show(&env.ctx, idle, true).unwrap();
    env.ctx.tmux.type_line(&pane, "go on").unwrap();
    wait_for("the resume", || {
        args(store, idle).last().map(String::as_str) == Some("go on")
    });
    wait_for("the other to end", || live(&env) == [idle, turn, draft, job, handoff]);
}

#[test]
fn over_the_cap_the_longest_idle_ends_first() {
    let Some(env) = setup("after = 0\ncap = 2\nquiet = 0.03") else {
        return;
    };
    let first = chat(&env, "First", "hi");
    let second = chat(&env, "Second", "hi");
    turn_ended(&env, first);
    turn_ended(&env, second);
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(live(&env), [first, second], "at the cap nothing ends");
    let third = chat(&env, "Third", "hi");
    turn_ended(&env, third);
    wait_for("one to end", || live(&env).len() == 2);
    assert_eq!(live(&env), [second, third]);
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(live(&env), [second, third], "one was enough");
}
