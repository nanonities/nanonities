//! The one rule that ends a harness, for each way n8s ends one: a SIGTERM,
//! and a SIGKILL for one that ignores it. No process is left behind.

mod common;

use common::{Env, program, wait_for};
use nanonities::app::ctx::Ctx;
use nanonities::app::run::{self, Closed};
use nanonities::app::submit;
use nanonities::app::tmux::Tmux;
use nanonities::domain::keys::Verb;
use nanonities::domain::nitty::{NittyId, State, WAITING};
use nanonities::harness::drive::driven;
use nanonities::harness::end::GRACE;
use nanonities::store::Store;
use std::fs;
use std::process::Command;
use std::time::{Duration, Instant};

/// Draws pi's empty input box and reads. Told `ignore` by a file next to it,
/// neither a SIGTERM nor the end of its pane or its input ends it; only its
/// folder gone does, so that a failed test leaves nothing.
const FAKE: &str = r#"#!/bin/sh
if [ -e "$0.ignore" ]; then trap '' TERM HUP; else trap 'echo TERM >> "$N8S_RETURN.got"; exit 143' TERM; fi
printf '\033[2J\033[H──────────\n\n──────────\n'
echo $$ > "$N8S_RETURN.pid"
while [ -d "${0%/*}" ]; do read -r _ || sleep 0.05; done
"#;

fn setup(ignores: bool, top: &str, idle: &str) -> Option<Env> {
    let env = common::setup()?;
    let fake = env.dir.path().join("fake-pi");
    program(&fake, FAKE);
    if ignores {
        fs::write(env.dir.path().join("fake-pi.ignore"), "").unwrap();
    }
    let config = env.dir.path().join("config.toml");
    let rest = fs::read_to_string(&config).unwrap();
    fs::write(&config, format!("harness = \"pi\"\n{top}\n{rest}\n[idle]\n{idle}\n")).unwrap();
    // Made again: it reads the configuration once.
    let (store, tmux) = (&env.ctx.store, &env.ctx.tmux);
    let store = Store {
        root: store.root.clone(),
    };
    let tmux = Tmux {
        socket: tmux.socket.clone(),
        session: tmux.session.clone(),
    };
    let ctx = Ctx::with(store, tmux, Some(config), env.ctx.exe.clone()).unwrap();
    run::workspace(&ctx).unwrap();
    Some(Env { ctx, ..env })
}

/// An open chat with its fake running, and the fake's pid.
fn chat(env: &Env) -> (NittyId, u32) {
    let id = env.ctx.store.create(None, "One", "Go.").unwrap().id;
    run::open(&env.ctx, id, Default::default()).unwrap();
    let file = env.ctx.store.get(id).unwrap().file("return.md.pid");
    let pid = || fs::read_to_string(&file).ok()?.trim().parse().ok();
    wait_for("the fake", || pid().is_some());
    (id, pid().unwrap())
}

fn alive(pid: u32) -> bool {
    let out = Command::new("kill").args(["-0", &pid.to_string()]).output();
    out.unwrap().status.success()
}

fn told(env: &Env, id: NittyId) -> bool {
    env.ctx.store.get(id).unwrap().file("return.md.got").exists()
}

#[test]
fn one_that_listens_ends_at_once() {
    let Some(env) = setup(false, "", "after = 0") else {
        return;
    };
    let (id, pid) = chat(&env);
    let started = Instant::now();
    assert_eq!(run::close(&env.ctx, id, true).unwrap(), Closed::Done);
    assert!(started.elapsed() < GRACE);
    assert!(!alive(pid) && told(&env, id));
    assert!(env.ctx.tmux.pane_of(id).unwrap().is_none());
}

#[test]
fn one_that_ignores_it_is_killed_and_the_sidebar_goes_on() {
    let Some(env) = setup(true, "", "after = 0") else {
        return;
    };
    let t = &env.ctx.tmux;
    let (id, pid) = chat(&env);
    run::show(&env.ctx, id, false).unwrap();
    let ws = t.workspace().unwrap().unwrap();
    let state = || env.ctx.store.get(id).unwrap().state();
    // The sidebar has read the chat.
    common::sees(&env, &ws.sidebar, "One");
    fs::write(env.ctx.store.get(id).unwrap().file(WAITING), "").unwrap();
    let started = Instant::now();
    t.sign(&ws.sidebar, Verb::Close, 0).unwrap();
    wait_for("the close", || state() == State::Closed);
    // It takes the next key while the harness is still there.
    t.sign(&ws.sidebar, Verb::New, 0).unwrap();
    let main = || t.workspace().unwrap().unwrap().main;
    wait_for("the new prompt", || {
        t.panes().unwrap().iter().any(|p| p.id == main() && p.role == "blank")
    });
    assert!(started.elapsed() < GRACE && alive(pid), "the sidebar waited");
    wait_for("the end", || !alive(pid));
    assert!(started.elapsed() >= GRACE, "killed too soon");
    wait_for("its pane to go", || t.pane_of(id).unwrap().is_none());
    common::sees(&env, &ws.sidebar, "1 closed");
}

#[test]
fn an_idle_one_that_ignores_it_is_killed() {
    let Some(env) = setup(true, "", "after = 0.02\ncap = 0") else {
        return;
    };
    let (id, pid) = chat(&env);
    fs::write(env.ctx.store.get(id).unwrap().file(WAITING), "").unwrap();
    let started = Instant::now();
    while alive(pid) {
        assert!(started.elapsed() < Duration::from_secs(20), "still there");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(started.elapsed() >= GRACE, "killed too soon");
    assert_eq!(env.ctx.store.get(id).unwrap().state(), State::Open);
    assert!(env.ctx.tmux.pane_of(id).unwrap().is_some(), "its pane stays");
}

#[test]
fn a_driven_one_ends_by_the_same_rule() {
    for ignores in [false, true] {
        let Some(env) = setup(ignores, "headless = true", "after = 0") else {
            return;
        };
        let (id, pid) = chat(&env);
        assert!(driven(&env.ctx.store.get(id).unwrap()));
        let started = Instant::now();
        run::close(&env.ctx, id, true).unwrap();
        assert_eq!(started.elapsed() >= GRACE, ignores);
        assert!(!alive(pid) && told(&env, id) != ignores);
        assert!(!driven(&env.ctx.store.get(id).unwrap()));
    }
}

#[test]
fn its_own_screen_ends_by_the_same_rule() {
    let Some(env) = setup(true, "headless = true", "after = 0") else {
        return;
    };
    let id = env.ctx.store.create(None, "One", "Go.").unwrap().id;
    run::open_screen(&env.ctx, id, Default::default()).unwrap();
    let file = env.ctx.store.get(id).unwrap().file("return.md.pid");
    wait_for("the fake", || {
        fs::read_to_string(&file).is_ok_and(|s| s.ends_with('\n'))
    });
    let pid = fs::read_to_string(&file).unwrap().trim().parse().unwrap();
    let pane = env.ctx.tmux.pane_of(id).unwrap().unwrap().id;
    env.ctx.tmux.show(&pane, true).unwrap();
    assert_eq!(submit::toggle(&env.ctx, None, true).unwrap(), submit::Toggled::Timeline);
    assert!(!alive(pid));
    assert!(env.ctx.tmux.pane_of(id).unwrap().is_none());
}
