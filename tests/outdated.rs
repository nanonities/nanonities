//! What an older n8s left in the workspace is repaired when it is opened
//! (The composer, point 13), on a private tmux server.

mod common;

use common::{Env, wait_for};
use nanonities::app::run;
use nanonities::app::tmux::{BUILD, Pane, ROLE, build_of};
use nanonities::domain::nitty::NittyId;
use std::process::Command;

fn tmux(env: &Env, args: &[&str]) -> String {
    let out = Command::new("tmux")
        .args(["-S", &env.server.0])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim_end().to_string()
}

fn pane(env: &Env, id: &str) -> Option<Pane> {
    env.ctx.tmux.panes().unwrap().into_iter().find(|p| p.id == id)
}

fn pid(env: &Env, id: &str) -> Option<u32> {
    pane(env, id)?.pid
}

/// A pane as an older n8s left it, beside `at`.
fn stray(env: &Env, at: &str, role: &str) -> String {
    let p = tmux(
        env,
        &[
            "split-window",
            "-v",
            "-d",
            "-l",
            "5",
            "-t",
            at,
            "-P",
            "-F",
            "#{pane_id}",
            "--",
            "sleep",
            "60",
        ],
    );
    env.ctx.tmux.set(&p, ROLE, role).unwrap();
    p
}

#[test]
fn panes_of_an_older_build_are_repaired() {
    let Some(env) = common::setup() else { return };
    let ctx = &env.ctx;
    let t = &ctx.tmux;
    let build = build_of(&ctx.exe.display().to_string()).unwrap();
    let ws = run::workspace(ctx).unwrap();
    let timeline = ws.timeline.clone().unwrap();
    assert!(
        [&ws.sidebar, &timeline]
            .iter()
            .all(|p| pane(&env, p).unwrap().build == build)
    );

    // Of this build: nothing is restarted.
    let before = (pid(&env, &ws.sidebar), pid(&env, &timeline));
    assert_eq!(run::workspace(ctx).unwrap(), ws);
    assert_eq!((pid(&env, &ws.sidebar), pid(&env, &timeline)), before);

    // Of another one, or without a tag: started again, in its place.
    t.set(&ws.sidebar, BUILD, "another").unwrap();
    tmux(&env, &["set-option", "-p", "-u", "-t", &timeline, BUILD]);
    assert_eq!(run::workspace(ctx).unwrap(), ws, "the same panes");
    let after = (pid(&env, &ws.sidebar), pid(&env, &timeline));
    assert!(before.0 != after.0 && before.1 != after.1, "{before:?} {after:?}");
    assert!(
        [&ws.sidebar, &timeline]
            .iter()
            .all(|p| pane(&env, p).unwrap().build == build)
    );
    wait_for("the sidebar", || !t.capture(&ws.sidebar).unwrap().trim().is_empty());

    // Two running chats piled up in the workspace, as an old sidebar left
    // them, and a timeline forgotten in a hidden window.
    for (id, title) in [(1, "one"), (2, "two")] {
        ctx.store.create(None, title, title).unwrap();
        run::open(ctx, NittyId(id), Default::default()).unwrap();
        wait_for("the fake", || !common::args(&ctx.store, NittyId(id)).is_empty());
    }
    let [one, two] = [1, 2].map(|id| t.pane_of(NittyId(id)).unwrap().unwrap());
    t.show(&one.id, true).unwrap();
    tmux(
        &env,
        &["join-pane", "-v", "-d", "-l", "5", "-s", &two.id, "-t", &one.id],
    );
    assert_eq!(pane(&env, &two.id).unwrap().window, ws.window);
    let hidden = t
        .launch(
            "old",
            &ctx.store.root,
            &["sleep".into(), "60".into()],
            &[],
            &[(ROLE, "timeline")],
        )
        .unwrap();
    let blank = stray(&env, &one.id, "blank");

    let now = run::workspace(ctx).unwrap();
    assert_eq!(
        (&now.main, now.timeline.as_ref()),
        (&one.id, Some(&timeline)),
        "the chat with the keyboard stays"
    );
    assert!(pane(&env, &hidden).is_none() && pane(&env, &blank).is_none());
    let moved = pane(&env, &two.id).unwrap();
    assert_ne!(moved.window, ws.window);
    // Never a chat's pane: both sessions still run, in the same process.
    assert_eq!((pid(&env, &one.id), moved.pid), (one.pid, two.pid));
    assert_eq!(
        t.live().unwrap().keys().copied().collect::<Vec<_>>(),
        [NittyId(1), NittyId(2)]
    );
    let here = t.panes().unwrap().into_iter().filter(|p| p.window == ws.window).count();
    assert_eq!(here, 3, "the sidebar, the timeline and one chat");
    assert_eq!(run::workspace(ctx).unwrap(), now, "nothing left to do");

    // The pane that calls is left alone, whatever its build; not the others.
    t.set(&ws.sidebar, BUILD, "another").unwrap();
    t.set(&timeline, BUILD, "another").unwrap();
    let (side, line) = (pid(&env, &ws.sidebar), pid(&env, &timeline));
    let socket = &env.server.0;
    let out = Command::new(&ctx.exe)
        .args(["open", "--detached", "1"])
        .current_dir(&ctx.store.root)
        .envs(ctx.pane_env())
        .env("TMUX", format!("{socket},1,0"))
        .env("TMUX_PANE", &ws.sidebar)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(pid(&env, &ws.sidebar), side);
    assert_ne!(pid(&env, &timeline), line);
}
