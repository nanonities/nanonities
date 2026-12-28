//! A line without a score in time goes into its chat at once. When its score
//! comes, a new subject leaves for a chat of its own, also in the middle of
//! its turn; the same subject stays. A fake stands in for the model.

mod common;

use common::{lines, wait_for};
use nanonities::app::{run, shift, submit, target::Target};
use nanonities::domain::nitty::{NittyId, State, WAITING};
use nanonities::harness::drive::Live;
use nanonities::store::embedding;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Answers as the model's process does, but knows no score until `ready`:
/// texts that both name pasta are alike.
fn model(socket: &Path, ready: Arc<AtomicBool>) {
    let listener = UnixListener::bind(socket).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut ask = String::new();
            let _ = BufReader::new(&stream).read_line(&mut ask);
            let Ok(ask) = serde_json::from_str::<serde_json::Value>(&ask) else {
                continue;
            };
            let pasta = |t: &serde_json::Value| t.as_str().unwrap_or_default().contains("pasta");
            let known = ready.load(Ordering::SeqCst);
            let alike = |t| known.then(|| if pasta(t) == pasta(&ask["line"]) { 0.9 } else { 0.1 });
            let scores: Vec<Option<f64>> = ask["texts"].as_array().unwrap().iter().map(alike).collect();
            let _ = writeln!(stream, "{}", serde_json::json!({"scores": scores, "later": true}));
        }
    });
}

#[test]
fn a_line_goes_in_at_once_and_moves_when_its_score_comes() {
    let Some(env) = common::setup() else { return };
    let cache = env.dir.path().join("cache");
    std::fs::create_dir_all(cache.join("nanonities")).unwrap();
    // SAFETY: the only test of this file, before any thread or server.
    unsafe {
        std::env::set_var("XDG_CACHE_HOME", &cache);
        std::env::remove_var(embedding::SWITCH);
    }
    let ready = Arc::new(AtomicBool::new(false));
    model(
        &cache.join("nanonities").join(format!("{}.sock", embedding::MODEL)),
        ready.clone(),
    );
    embedding::enable("true".into());
    let (env, _) = common::headless(env);
    let (ctx, store) = (&env.ctx, &env.ctx.store);
    run::workspace(ctx).unwrap();
    let get = |id| store.get(NittyId(id)).unwrap();
    let ended = |id| get(id).file(WAITING).exists() && !Live::load(&get(id)).busy;
    let late = || std::fs::read_to_string(get(1).file("late-lines.json")).unwrap_or_default();
    let send = |text: &str| submit::submit(ctx, Target::Chat(NittyId(1)), text, true).unwrap();

    let first = "how does the parser recover from a missing semicolon";
    submit::submit(ctx, Target::New { on: None }, first, false).unwrap();
    wait_for("the first turn", || ended(1));

    // Both go in; the second one's turn still runs.
    let same = "and how does the parser recover from a missing bracket";
    let other = "what goes well with pasta and tomatoes tonight, count slowly";
    assert_eq!(send(same), submit::Sent::Here);
    wait_for("the second turn", || {
        lines(store, NittyId(1)).iter().any(|l| l.contains("bracket")) && ended(1)
    });
    assert_eq!(send(other), submit::Sent::Here);
    wait_for("the third turn", || Live::load(&get(1)).busy);
    assert!(late().contains("bracket") && late().contains("tomatoes"), "{}", late());
    std::thread::sleep(std::time::Duration::from_secs(4));
    assert!(store.get(NittyId(2)).is_err(), "nothing moves without a score");

    ready.store(true, Ordering::SeqCst);
    wait_for("the new chat", || {
        store.get(NittyId(2)).is_ok_and(|c| c.state() == State::Open)
    });
    let seed = get(2).seed.clone();
    assert!(
        seed.ends_with(&format!("\n\n{other}")) && seed.contains("was stopped"),
        "{seed}"
    );
    assert!(!seed.contains("bracket"), "{seed}");
    wait_for("the old turn's end", || !Live::load(&get(1)).busy);
    wait_for("nothing left to ask", || late().is_empty());
    assert_eq!(get(1).state(), State::Open, "the old chat stays");

    // It is told at its next line.
    let notes = std::fs::read_to_string(get(1).file("notes.jsonl")).unwrap();
    assert!(notes.contains("moved to chat 2"), "{notes}");
    assert!(store.get(NittyId(3)).is_err(), "it moves once");

    // Kept where it is: the session has the line, so it is not sent again.
    shift::offer_late(store, NittyId(2), "one more word").unwrap();
    assert!(!shift::waiting(store, NittyId(2)), "it holds no line back");
    assert!(shift::keep_here(ctx, NittyId(2)).unwrap());
    assert!(!get(2).file("shift").exists());
    assert!(!lines(store, NittyId(2)).iter().any(|l| l.contains("one more word")));
}
