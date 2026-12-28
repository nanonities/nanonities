//! A new chat whose scores are not there in time: its line is not held up, and
//! its place is made good when they come. A fake stands in for the model.

mod common;

use common::wait_for;
use nanonities::app::regroup::{self, Came};
use nanonities::app::shift;
use nanonities::domain::nitty::NittyId;
use nanonities::store::embedding;
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;

/// Answers as the model's process does: texts that both name pasta are alike.
fn model(socket: &Path) {
    let listener = UnixListener::bind(socket).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut ask = String::new();
            BufReader::new(&stream).read_line(&mut ask).unwrap();
            let ask: serde_json::Value = serde_json::from_str(&ask).unwrap();
            let pasta = |t: &serde_json::Value| t.as_str().unwrap_or_default().contains("pasta");
            let alike = |t| if pasta(t) == pasta(&ask["line"]) { 0.9 } else { 0.2 };
            let scores: Vec<f64> = ask["texts"].as_array().unwrap().iter().map(alike).collect();
            writeln!(stream, "{}", serde_json::json!({"scores": scores, "later": true})).unwrap();
        }
    });
}

#[test]
fn a_chat_placed_without_scores_is_placed_again_when_they_come() {
    let Some(env) = common::setup() else { return };
    let cache = env.dir.path().join("cache");
    std::fs::create_dir_all(cache.join("nanonities")).unwrap();
    // SAFETY: the only test of this file. The processes it starts have no model.
    unsafe {
        std::env::set_var("XDG_CACHE_HOME", &cache);
        std::env::remove_var(embedding::SWITCH);
    }
    // It never listens: every score is missing.
    embedding::enable("true".into());
    unsafe { std::env::set_var(embedding::SWITCH, "off") };

    let (ctx, store) = (&env.ctx, &env.ctx.store);
    let here = store.create(None, "Rust parser", "how does it recover").unwrap().id;
    let pasta = store.create(None, "Recipes for pasta", "with tomatoes").unwrap().id;
    shift::offer(store, here, "what goes well with pasta tonight").unwrap();
    shift::accept(ctx, here).unwrap();
    let child = || store.get(NittyId(3)).unwrap();
    assert_eq!(child().parent(), Some(here), "it did not wait for its scores");
    wait_for("its session", || !common::args(store, NittyId(3)).is_empty());
    let session = child().session().cloned();

    let settings = ctx.launch_settings().unwrap();
    let check = || regroup::check(store, &settings, &|| Some(BTreeSet::new())).unwrap();
    assert_eq!(check(), Came::Later);
    model(&cache.join("nanonities").join(format!("{}.sock", embedding::MODEL)));
    assert_eq!(check(), Came::Moved(vec![NittyId(3)]));
    assert_eq!(child().parent(), Some(pasta));
    assert_eq!(child().session().cloned(), session, "only its place changed");
}
