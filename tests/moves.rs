//! `n8s move` with live sessions, end to end (see `common`): what a running
//! session and its hooks write to the path they were given still arrives.

mod common;

use common::{Env, args, lines, wait_for};
use nanonities::app::launch::Opened;
use nanonities::app::run::{self, Closed};
use nanonities::domain::config::Layer;
use nanonities::domain::nitty::NittyId;
use nanonities::domain::nitty::{LOG, RETURN, State, WAITING};
use std::fs;
use std::path::Path;
use std::process::Command;

fn n8s(env: &Env, args: &[&str]) -> (bool, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_n8s"));
    let out = c
        .args(args)
        .current_dir(&env.ctx.store.root)
        .envs(env.ctx.pane_env())
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr),
    )
}

/// The end of a turn, as claude's hook reports it, with the pane's old path.
fn stop(env: &Env, return_file: &Path) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_n8s"));
    c.arg("claude-stop")
        .current_dir(&env.ctx.store.root)
        .env("N8S_RETURN", return_file)
        .stdin(std::process::Stdio::null());
    assert!(c.status().unwrap().success());
}

#[test]
fn a_move_loses_nothing_of_a_live_chat_and_its_live_reply() {
    let Some(env) = common::setup() else { return };
    let ctx = &env.ctx;
    let store = &ctx.store;
    let t = &ctx.tmux;
    for (parent, title) in [(None, "one"), (Some(1), "two"), (Some(2), "three"), (None, "four")] {
        store.create(parent.map(NittyId), title, "").unwrap();
    }
    let mut panes = vec![String::new(); 4];
    for id in [2, 3] {
        panes[id as usize] = run::open(ctx, NittyId(id), Layer::default()).unwrap().1;
        wait_for("the fake", || !args(store, NittyId(id)).is_empty());
    }
    let old = |id| {
        if id == 2 {
            "nitties/1/2/return.md"
        } else {
            "nitties/1/2/3/return.md"
        }
    };
    let old = |id| store.dir().join(old(id));
    assert!(
        args(store, NittyId(3))
            .last()
            .unwrap()
            .contains(&old(3).display().to_string())
    );

    // Moved twice while both run; neither session notices.
    assert_eq!(n8s(&env, &["move", "2", "4"]), (true, "2 is under 4\n".into()));
    assert_eq!(n8s(&env, &["move", "3"]), (true, "3 is a top-level chat\n".into()));
    assert!(!n8s(&env, &["move", "4", "2"]).0, "under its own reply");
    assert!(!n8s(&env, &["move", "9", "1"]).0);
    assert_eq!(store.get(NittyId(2)).unwrap().ancestors, [NittyId(4)]);
    assert_eq!(store.get(NittyId(3)).unwrap().ancestors, [NittyId(0); 0]);
    assert!(store.get(NittyId(2)).unwrap().dir.ends_with("nitties/4/2"));
    assert_eq!(
        t.live().unwrap().keys().copied().collect::<Vec<_>>(),
        [NittyId(2), NittyId(3)]
    );

    // The fake writes to its N8S_RETURN, under the old folder.
    for id in [2, 3] {
        t.type_line(&panes[id as usize], "write the return").unwrap();
        wait_for("the return at the new place", || {
            store.get(NittyId(id)).unwrap().read_return().unwrap().is_some()
        });
        assert_eq!(lines(store, NittyId(id)), ["write the return"]);
        stop(&env, &old(id));
        let n = store.get(NittyId(id)).unwrap();
        assert!(n.file(WAITING).is_file() && !n.file(RETURN).is_symlink());
        assert_eq!(run::close(ctx, NittyId(id), false).unwrap(), Closed::Done);
        assert_eq!(store.get(NittyId(id)).unwrap().state(), State::Closed);
    }
    let log = fs::read_to_string(store.get(NittyId(2)).unwrap().file(LOG)).unwrap();
    assert!(
        log.contains("moved: from under 1 to under 4") && log.contains("closed\n\n- Decided: fake 2"),
        "{log}"
    );

    // A resumed session gets the new path, and still reaches the old one.
    assert_eq!(run::open(ctx, NittyId(2), Layer::default()).unwrap().0, Opened::Resumed);
    let pane = t.pane_of(NittyId(2)).unwrap().unwrap().id;
    t.type_line(&pane, "write the return").unwrap();
    wait_for("the second return", || {
        store.get(NittyId(2)).unwrap().read_return().unwrap().is_some()
    });
    assert_eq!(
        fs::read(old(2)).unwrap(),
        fs::read(store.get(NittyId(2)).unwrap().file(RETURN)).unwrap()
    );

    // The sidebar: m, then the chat to go under.
    run::show(ctx, NittyId(3), false).unwrap();
    let side = t.workspace().unwrap().unwrap().sidebar;
    wait_for("the cursor on 3", || {
        t.capture(&side)
            .unwrap()
            .lines()
            .any(|l| l.starts_with('›') && l.contains("three"))
    });
    t.keys(&side, &["M-t"]).unwrap();
    wait_for("the hint", || t.capture(&side).unwrap().contains(">42 under chat 42"));
    t.keys(&side, &[">", "2", "Enter"]).unwrap();
    wait_for("3 under 2", || {
        store
            .get(NittyId(3))
            .is_ok_and(|n| n.ancestors == [NittyId(4), NittyId(2)])
    });
    wait_for("the status", || t.capture(&side).unwrap().contains("3 → under 2"));
    fs::write(old(3), "late").unwrap();
    assert_eq!(
        store.get(NittyId(3)).unwrap().read_return().unwrap().as_deref(),
        Some("late")
    );
}
