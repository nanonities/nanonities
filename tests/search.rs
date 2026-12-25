//! Search end to end: `n8s search`, and `/` in the sidebar, with the fake
//! harness (see `common`).

mod common;

use common::wait_for;
use nanonities::app::run;
use nanonities::domain::harness::Harness;
use nanonities::domain::nitty::NittyId;
use nanonities::domain::nitty::RETURN;
use nanonities::domain::nitty::Session;
use std::process::Command;

#[test]
fn search_finds_closed_chats_and_proposals_and_shows_them_in_place() {
    let Some(env) = common::setup() else { return };
    let ctx = &env.ctx;
    let store = &ctx.store;
    let t = &ctx.tmux;
    store.create(None, "Pancakes", "How to flip them").unwrap();
    let closed = store.create(None, "Cooking", "A recipe").unwrap();
    store
        .start(closed.id, Session::on(Harness::Pi, "S".parse().unwrap()))
        .unwrap();
    std::fs::write(closed.file(RETURN), "- Decided: more\n  Pancakes, less butter\n").unwrap();
    store.close(closed.id).unwrap();
    store
        .create(Some(NittyId(1)), "Reply", "Which pan for pancakes")
        .unwrap();

    let search = |words: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_n8s"))
            .arg("search")
            .args(words)
            .current_dir(&store.root)
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    assert_eq!(
        search(&["PANCAKES"]),
        "  1 proposed Pancakes  [title]\n  3 proposed Reply  [seed: Which pan for pancakes]\n  2 closed   Cooking  [return: - Decided: more Pancakes, less butter]\n"
    );
    assert_eq!(search(&["butter", "recipe"]).lines().count(), 1);
    assert_eq!(search(&["butter", "flip"]), "");

    let ws = run::workspace(ctx).unwrap();
    let side = || t.capture(&ws.sidebar).unwrap();
    wait_for("the lists", || side().contains("RECENT CHATS"));
    t.select(&ws.sidebar).unwrap();
    t.literal(&ws.sidebar, "/").unwrap();
    wait_for("the input", || side().contains("esc back"));
    t.literal(&ws.sidebar, "butter").unwrap();
    wait_for("the hit", || side().contains("1 FOUND") && side().contains("›Cooking"));
    t.keys(&ws.sidebar, &["Escape"]).unwrap();
    wait_for("the lists again", || {
        side().contains("RECENT CHATS") && !side().contains("esc back")
    });

    t.literal(&ws.sidebar, "/").unwrap();
    wait_for("the input again", || side().contains("esc back"));
    t.literal(&ws.sidebar, "pancakes").unwrap();
    wait_for("three hits", || side().contains("3 FOUND"));
    t.keys(&ws.sidebar, &["Down", "Down", "Enter"]).unwrap();
    let main = || t.workspace().unwrap().unwrap().main;
    wait_for("the closed chat's card", || {
        t.pane_of(NittyId(2)).unwrap().is_some_and(|p| p.id == main())
    });
    wait_for("its return", || t.capture(&main()).unwrap().contains("less butter"));
    wait_for("the lists after Enter", || side().contains("RECENT CHATS"));
    assert_eq!(store.all().unwrap().len(), 3, "no copy is made");
    assert_eq!(
        t.panes()
            .unwrap()
            .iter()
            .filter(|p| p.nitty == Some(NittyId(2)))
            .count(),
        1
    );
}

#[test]
fn find_gives_passages_the_nearest_chats_first() {
    let Some(env) = common::setup() else { return };
    let store = &env.ctx.store;
    store.create(None, "Bar", "the bar is teal").unwrap();
    store.create(None, "Elsewhere", "a teal bar, and a lamp").unwrap();
    store.create(Some(NittyId(1)), "Reply", "which teal bar").unwrap();
    let find = |words: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_n8s"))
            .arg("find")
            .args(words)
            .current_dir(&store.root)
            .env("N8S_NITTY", "3")
            .output()
            .unwrap();
        assert!(out.status.success());
        [out.stdout, out.stderr].map(|o| String::from_utf8(o).unwrap())
    };
    assert_eq!(find(&["lamp"])[0], "2 \"Elsewhere\": a teal bar, and a lamp\n");
    assert_eq!(
        find(&["teal bar"])[0],
        "1 \"Bar\": the bar is teal\n2 \"Elsewhere\": a teal bar, and a lamp\n"
    );
    assert_eq!(find(&["xylophone"]), ["", "nothing found\n"]);
}
