//! The sidebar's mark turns while a session has network traffic, and rests
//! when it stops: a real socket, seen through `ss`.

mod common;

use common::wait_for;
use nanonities::app::run;
use std::io::Write;
use std::net::TcpListener;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[test]
fn the_mark_turns_while_bytes_flow() {
    let bash = Command::new("bash").args(["-c", "true"]).status().is_ok();
    if !bash || Command::new("ss").arg("-V").output().is_err() {
        eprintln!("ss or bash not installed: skipped");
        return;
    }
    let Some(env) = common::setup() else { return };
    let ctx = &env.ctx;
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let flowing = Arc::new(AtomicBool::new(false));
    let on = flowing.clone();
    std::thread::spawn(move || {
        let (mut s, _) = server.accept().unwrap();
        loop {
            if on.load(Ordering::Relaxed) && s.write_all(&[b'x'; 500]).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    // The harness's child reads the socket, as a tool it runs would.
    let fake = format!("#!/usr/bin/env bash\nexec 3<>/dev/tcp/127.0.0.1/{port}\ncat <&3 >/dev/null\n");
    std::fs::write(env.dir.path().join("fake-pi"), fake).unwrap();

    let ws = run::workspace(ctx).unwrap();
    let n = ctx.store.create(None, "Streams", "Go.").unwrap();
    run::open(ctx, n.id, Default::default()).unwrap();
    let mark = || {
        let screen = ctx.tmux.capture(&ws.sidebar).unwrap();
        screen
            .lines()
            .rfind(|l| l.contains("Streams"))
            .and_then(|l| l.trim_start_matches(['›', ' ']).chars().next())
    };
    let turns = |c: Option<char>| c.is_some_and(|c| ('\u{2800}'..='\u{28ff}').contains(&c));
    wait_for("a quiet running mark", || mark() == Some('●'));
    flowing.store(true, Ordering::Relaxed);
    wait_for("a turning mark", || turns(mark()));
    let first = mark();
    wait_for("the next frame", || turns(mark()) && mark() != first);
    flowing.store(false, Ordering::Relaxed);
    wait_for("the mark at rest", || mark() == Some('●'));
}
