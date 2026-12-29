//! A line for a chat whose driver runs an older build: the driver is replaced
//! first, at rest, and the line arrives once, in the same session.

mod common;

use common::{Env, args, lines, wait_for};
use nanonities::app::ctx::Ctx;
use nanonities::app::{headless, run};
use nanonities::domain::config::Layer;
use nanonities::domain::nitty::{NittyId, WAITING};
use nanonities::harness::drive::{self, Live, Request};
use std::fs;
use std::path::Path;

/// Puts a binary at `exe` as cargo does: a new file in the old one's place.
fn build(exe: &Path) {
    let new = exe.with_extension("new");
    fs::copy(env!("CARGO_BIN_EXE_n8s"), &new).unwrap();
    fs::rename(&new, exe).unwrap();
}

fn live(ctx: &Ctx, id: NittyId) -> Live {
    Live::load(&ctx.store.get(id).unwrap())
}

/// The harness processes the chat had, and that no two ran at once.
fn runs(ctx: &Ctx, id: NittyId) -> usize {
    let text = fs::read_to_string(ctx.store.get(id).unwrap().file("return.md.runs")).unwrap();
    let all: Vec<&str> = text.lines().collect();
    for pair in all.chunks(2) {
        assert!(pair[0].starts_with("start"), "two at once: {text}");
        assert!(pair.get(1).is_none_or(|e| e.starts_with("end")), "two at once: {text}");
    }
    all.len().div_ceil(2)
}

/// The user's lines the harness got that contain `text`, by their place.
fn got(ctx: &Ctx, id: NittyId, text: &str) -> Vec<usize> {
    let all = lines(&ctx.store, id);
    let said = |l: &String| l.contains("\"type\":\"user\"") && l.contains(text);
    (0..all.len()).filter(|i| said(&all[*i])).collect()
}

fn at_rest(ctx: &Ctx, id: NittyId) {
    let n = ctx.store.get(id).unwrap();
    wait_for("the turn to end", || n.file(WAITING).exists() && !live(ctx, id).busy);
}

fn started(ctx: &Ctx, line: &str) -> NittyId {
    let id = ctx.store.create(None, line, line).unwrap().id;
    headless::open(ctx, id, Layer::default(), None).unwrap();
    id
}

#[test]
fn a_line_replaces_a_driver_of_an_older_build() {
    let Some(env) = common::setup() else { return };
    let (Env { ctx, dir, .. }, _fake) = &common::headless(env);
    let exe = dir.path().join("n8s");
    build(&exe);
    let ctx = &Ctx {
        store: nanonities::store::Store {
            root: ctx.store.root.clone(),
        },
        tmux: nanonities::app::tmux::Tmux {
            socket: ctx.tmux.socket.clone(),
            session: ctx.tmux.session.clone(),
        },
        global_path: ctx.global_path.clone(),
        global: ctx.global.clone(),
        exe: exe.clone(),
    };
    run::workspace(ctx).unwrap();
    let session = |id| ctx.store.get(id).unwrap().session().unwrap().id.to_string();
    let request = |id, r| drive::request(&ctx.store.get(id).unwrap().dir, &r).unwrap();

    // The current build: nothing is restarted.
    let id = started(ctx, "hello there");
    at_rest(ctx, id);
    headless::send(ctx, id, "line one").unwrap();
    wait_for("line one", || got(ctx, id, "line one").len() == 1);
    at_rest(ctx, id);
    assert_eq!(runs(ctx, id), 1);

    // Idle: replaced at once.
    let (was, first) = (session(id), live(ctx, id).build);
    assert!(first.is_some());
    build(&exe);
    headless::send(ctx, id, "line two").unwrap();
    wait_for("line two", || got(ctx, id, "line two").len() == 1);
    at_rest(ctx, id);
    assert_eq!((runs(ctx, id), session(id)), (2, was.clone()));
    assert_ne!(live(ctx, id).build, first);
    assert!(args(&ctx.store, id).windows(2).any(|a| a == ["--resume", was.as_str()]));

    // One that records no build is older.
    let mut unnamed = live(ctx, id);
    unnamed.build = None;
    unnamed.save(&ctx.store.get(id).unwrap().dir).unwrap();
    headless::send(ctx, id, "line three").unwrap();
    wait_for("line three", || got(ctx, id, "line three").len() == 1);
    at_rest(ctx, id);
    assert_eq!(runs(ctx, id), 3);
    assert!(live(ctx, id).build.is_some());

    // In a turn, with a line queued from before the build: the turn goes on,
    // and new lines wait for the driver to be at rest, in their order.
    headless::send(ctx, id, "count slowly").unwrap();
    wait_for("the turn", || live(ctx, id).busy);
    headless::send(ctx, id, "line four").unwrap();
    wait_for("the queue", || live(ctx, id).queue.len() == 1);
    build(&exe);
    headless::send(ctx, id, "line five").unwrap();
    headless::send(ctx, id, "line six").unwrap();
    std::thread::sleep(std::time::Duration::from_secs(2));
    let n = ctx.store.get(id).unwrap();
    assert!(live(ctx, id).busy, "the turn was cut");
    assert_eq!(drive::held_back(&n), ["line five", "line six"]);
    assert_eq!(runs(ctx, id), 3);
    request(id, Request::Interrupt);
    wait_for("line six", || got(ctx, id, "line six").len() == 1);
    at_rest(ctx, id);
    assert_eq!((runs(ctx, id), session(id)), (4, was));
    assert!(drive::held_back(&n).is_empty());
    let places: Vec<Vec<usize>> = ["one", "two", "three", "four", "five", "six"]
        .map(|l| got(ctx, id, &format!("line {l}")))
        .to_vec();
    assert!(places.iter().all(|p| p.len() == 1) && places.is_sorted(), "{places:?}");

    // An ask waits: the line does too, and the answer still arrives.
    headless::send(ctx, id, "make a file").unwrap();
    wait_for("the ask", || !live(ctx, id).asks.is_empty());
    build(&exe);
    headless::send(ctx, id, "line seven").unwrap();
    std::thread::sleep(std::time::Duration::from_secs(2));
    let ask = live(ctx, id).asks[0].id.clone();
    assert_eq!(runs(ctx, id), 4);
    let answer = nanonities::harness::driver::Answer::Allow;
    request(id, Request::Answer { id: ask, answer });
    wait_for("line seven", || got(ctx, id, "line seven").len() == 1);
    at_rest(ctx, id);
    assert_eq!(runs(ctx, id), 5);
}
