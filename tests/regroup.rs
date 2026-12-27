//! Regrouping in the workspace, with the real model and a real terminal: the
//! list waits for the user to be away, says what moved, and a key undoes it.

mod common;

use common::Terminals;
use nanonities::app::regroup::QUIET;
use nanonities::domain::nitty::NittyId;
use std::time::{Duration, Instant};

/// Takes over a minute: `cargo test -- --ignored`.
#[test]
#[ignore]
fn chats_move_when_the_user_is_away_and_a_key_puts_them_back() {
    let Some(env) = common::setup() else { return };
    let _model = common::model();
    let store = &env.ctx.store;
    for title in [
        "Rust parser error recovery",
        "Tomato sauce for the pasta",
        "Error recovery in the Rust parser",
    ] {
        store.create(None, title, "").unwrap();
    }
    // The line of another chat waits, for as long as it likes.
    let waits = store.create(None, "Holiday in Portugal", "").unwrap();
    std::fs::write(waits.file("handoff-wait"), "and the train tickets").unwrap();
    let parent = || store.get(NittyId(3)).unwrap().parent();
    let terms = Terminals::new(&env);
    terms.n8s();
    let start = Instant::now();
    while parent().is_none() {
        assert!(start.elapsed().as_secs() < QUIET + 45, "nothing moved");
        std::thread::sleep(Duration::from_millis(200));
    }
    assert!(start.elapsed().as_secs() + 2 >= QUIET, "the user was not away yet");
    assert_eq!(parent(), Some(NittyId(1)));
    assert_eq!(store.get(NittyId(2)).unwrap().parent(), None);
    terms.sees("1 chat regrouped");
    terms.press(&["M-u"]);
    terms.sees("1 chat put back");
    assert_eq!(parent(), None);
}
