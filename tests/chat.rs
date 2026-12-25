//! A chat from start to return, end to end: real tmux on a private socket, a
//! fake harness in place of pi (see `common`).

mod common;

use common::{args, args_file, wait_for};
use nanonities::app::create;
use nanonities::app::launch::Opened;
use nanonities::app::run::{self, Closed};
use nanonities::domain::config::Layer;
use nanonities::domain::harness::Harness;
use nanonities::domain::nitty::NittyId;
use nanonities::domain::nitty::{RETURN, State};
use std::fs;

#[test]
fn three_in_parallel_close_continue_reopen() {
    let Some(env) = common::setup() else { return };
    let ctx = &env.ctx;
    let store = &ctx.store;

    // Three nitties run in parallel.
    for title in ["one", "two", "three"] {
        store.create(None, title, &format!("Seed of {title}.")).unwrap();
    }
    let mut panes = Vec::new();
    for id in 1..=3 {
        let (opened, w) = run::open(ctx, NittyId(id), Layer::default()).unwrap();
        assert_eq!(opened, Opened::Started);
        panes.push(w);
    }
    assert_eq!(ctx.tmux.live().unwrap().len(), 3);
    for id in 1..=3 {
        wait_for("the fake to start", || !args(store, NittyId(id)).is_empty());
    }
    let a = args(store, NittyId(1));
    assert_eq!(a[0], "--session-id");
    assert!(a.last().unwrap().starts_with("[nanonities] nitty 1: one"));
    assert!(a.last().unwrap().ends_with("Seed of one."));
    assert_eq!(store.get(NittyId(1)).unwrap().state(), State::Open);

    // A live session is never started twice.
    let (opened, w) = run::open(ctx, NittyId(1), Layer::default()).unwrap();
    assert_eq!((opened, &w), (Opened::Live, &panes[0]));

    // One closes with the return its session was asked for. Until that is
    // written its turn is running, so it does not close.
    assert_eq!(run::close(ctx, NittyId(1), false).unwrap(), Closed::Busy);
    ctx.tmux.type_line(&panes[0], "write the return").unwrap();
    wait_for("the return", || store.get(NittyId(1)).unwrap().file(RETURN).exists());
    assert_eq!(run::close(ctx, NittyId(1), false).unwrap(), Closed::Done);
    assert_eq!(store.get(NittyId(1)).unwrap().state(), State::Closed);
    assert!(!ctx.tmux.live().unwrap().contains_key(&NittyId(1)));

    // A new one continues from it.
    let next = create::continue_from(store, NittyId(1), None).unwrap();
    assert_eq!((next.id, next.parent()), (NittyId(4), Some(NittyId(1))));
    run::open(ctx, NittyId(4), Layer::default()).unwrap();
    wait_for("the continuation", || !args(store, NittyId(4)).is_empty());
    assert!(args(store, NittyId(4)).join("\n").contains("- Decided: fake 1"));

    // Another closes in the middle of a turn, with a collected return, and
    // reopens its own session.
    let session = store.get(NittyId(2)).unwrap().session().unwrap().id.to_string();
    assert_eq!(run::close(ctx, NittyId(2), true).unwrap(), Closed::Done);
    assert!(
        store
            .get(NittyId(2))
            .unwrap()
            .read_return()
            .unwrap()
            .unwrap()
            .contains("Seed of two.")
    );
    fs::remove_file(args_file(store, NittyId(2))).unwrap();
    let (opened, _) = run::open(ctx, NittyId(2), Layer::default()).unwrap();
    assert_eq!(opened, Opened::Resumed);
    wait_for("the resume", || !args(store, NittyId(2)).is_empty());
    let a = args(store, NittyId(2));
    assert_eq!(a[..2], ["--session-id".to_string(), session]);
    assert!(!a.contains(&"--".to_string()), "a resume sends no first message");
    assert_eq!(store.get(NittyId(2)).unwrap().state(), State::Open);

    // A session whose process ended resumes too.
    ctx.tmux.kill(&panes[2]).unwrap();
    assert_eq!(run::open(ctx, NittyId(3), Layer::default()).unwrap().0, Opened::Resumed);

    // A harness cannot change under a started session.
    let claude = Layer {
        harness: Some(Harness::Claude),
        ..Layer::default()
    };
    ctx.tmux
        .kill(&ctx.tmux.pane_of(NittyId(3)).unwrap().unwrap().id)
        .unwrap();
    assert!(run::open(ctx, NittyId(3), claude).is_err());
}
