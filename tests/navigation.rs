//! The keys between the panes and the chats, pressed in a real terminal (a
//! window of a second tmux server): UI, points 26 to 34.

mod common;

use common::{Env, Terminals, lines, wait_for};
use nanonities::domain::nitty::NittyId;
use nanonities::domain::nitty::{State, WAITING};
use nanonities::store::selected;
use std::fs;
use std::time::{Duration, Instant};

fn main_pane(env: &Env) -> String {
    env.ctx.tmux.workspace().unwrap().unwrap().main
}

/// Waits, and shows the whole pane when it does not come.
#[track_caller]
fn until(env: &Env, pane: &str, what: &str, ok: impl Fn(&str) -> bool) {
    let start = Instant::now();
    loop {
        let s = env.ctx.tmux.capture(pane).unwrap();
        if ok(&s) {
            return;
        }
        assert!(start.elapsed().as_secs() < 10, "not {what} in\n{s}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[track_caller]
fn sees(env: &Env, pane: &str, text: &str) {
    until(env, pane, text, |s| s.contains(text));
}

#[track_caller]
fn gone(env: &Env, pane: &str, text: &str) {
    until(env, pane, &format!("without {text}"), |s| !s.contains(text));
}

/// The pane has the keyboard.
#[track_caller]
fn on(env: &Env, pane: &str) {
    until(env, pane, "the keyboard", |_| {
        env.ctx.tmux.panes().unwrap().iter().any(|p| p.id == pane && p.active)
    });
}

#[test]
fn every_key_works_from_a_terminal() {
    let Some(env) = common::setup() else { return };
    let (env, _) = common::headless(env);
    let (store, t) = (&env.ctx.store, &env.ctx.tmux);
    let terms = Terminals::new(&env);
    terms.n8s();
    let ws = t.workspace().unwrap().unwrap();
    let (home, side) = (ws.main.clone(), ws.sidebar.clone());
    // As fast as a hand: tmux loses an esc some milliseconds after a change of
    // pane, while it waits for the terminal.
    let press = |keys: &[&str]| {
        std::thread::sleep(Duration::from_millis(150));
        terms.press(keys);
    };
    let waiting = |id: u32| {
        wait_for("the turn's end", || {
            store.get(NittyId(id)).is_ok_and(|n| n.file(WAITING).exists())
        })
    };
    let selected = |id: u32| {
        wait_for(&format!("the left pane on {id}"), || {
            fs::read_to_string(selected::selected_path(store)).unwrap_or_default() == id.to_string()
        })
    };
    // Long enough to be a chat the user stopped at.
    let stop = || std::thread::sleep(Duration::from_millis(2200));

    // Three chats, two of them opened with ctrl+n, one from each pane.
    sees(&env, &home, "→ new chat");
    for (id, title) in [(1, "First talk"), (2, "Second talk"), (3, "Third talk")] {
        press(&["-l", title]);
        press(&["Enter"]);
        sees(&env, &home, &format!("→ {title}"));
        waiting(id);
        selected(id);
        stop();
        if id < 3 {
            if id == 2 {
                press(&["Tab"]);
                on(&env, &side);
            }
            press(&["C-n"]);
            sees(&env, &home, "→ new chat");
            on(&env, &home);
        }
    }

    // Back and forward, from both panes; tab changes the pane.
    press(&["M-Left"]);
    sees(&env, &home, "→ Second talk");
    on(&env, &home);
    stop();
    press(&["Tab"]);
    on(&env, &side);
    press(&["M-Left"]);
    sees(&env, &home, "→ First talk");
    press(&["M-Right"]);
    sees(&env, &home, "→ Second talk");
    press(&["Tab"]);
    on(&env, &home);
    press(&["M-Right"]);
    sees(&env, &home, "→ Third talk");

    // The chat above and below.
    press(&["M-Up"]);
    gone(&env, &home, "→ Third talk");
    press(&["M-Down"]);
    sees(&env, &home, "→ Third talk");
    selected(3);

    // The filter: from the input, back to it with nothing changed; a letter
    // in the left pane starts it too.
    press(&["C-k"]);
    on(&env, &side);
    sees(&env, &side, "Find");
    press(&["-l", "first"]);
    sees(&env, &side, "1 FOUND");
    press(&["Escape"]);
    on(&env, &home);
    sees(&env, &home, "→ Third talk");
    press(&["Tab"]);
    on(&env, &side);
    press(&["-l", "xq"]);
    sees(&env, &side, "NOTHING FOUND");
    assert_eq!(
        store.get(NittyId(3)).unwrap().state(),
        State::Open,
        "x is only a letter"
    );
    press(&["BSpace", "BSpace"]);
    press(&["-l", "second"]);
    sees(&env, &side, "1 FOUND");
    press(&["Enter"]);
    on(&env, &home);
    sees(&env, &home, "→ Second talk");

    // Several lines: the arrows move between them.
    press(&["-l", "one"]);
    press(&["C-j"]);
    press(&["-l", "two"]);
    press(&["Up"]);
    press(&["-l", "?"]);
    sees(&env, &home, "> one?");
    press(&["Down", "C-u"]);
    press(&["Up", "End", "C-u", "BSpace"]);
    gone(&env, &home, "one?");
    press(&["C-u"]);

    // Esc in the left pane goes back; one more right after does not reach
    // the running turn, a later one does.
    press(&["-l", "count slowly"]);
    press(&["Enter"]);
    sees(&env, &home, "one two");
    press(&["Tab"]);
    on(&env, &side);
    press(&["Escape"]);
    on(&env, &home);
    press(&["Escape"]);
    std::thread::sleep(Duration::from_millis(1500));
    let cut = || store.get(NittyId(2)).unwrap().file(WAITING).exists();
    assert!(!cut(), "the second esc cut the turn");
    press(&["Escape"]);
    wait_for("the turn is cut", cut);

    // The menu: without an ask new chat is first; with one, its answers.
    press(&["?"]);
    sees(&env, &home, "› new chat");
    press(&["Escape"]);
    gone(&env, &home, "› new chat");
    press(&["-l", "make a file"]);
    press(&["Enter"]);
    sees(&env, &home, "! 2 wants to run a command");
    // The next chat that waits, from another one.
    press(&["M-Left"]);
    gone(&env, &home, "→ Second talk");
    press(&["M-w"]);
    sees(&env, &home, "→ Second talk");
    press(&["Tab"]);
    on(&env, &side);
    press(&["?"]);
    sees(&env, &home, "› yes, this time");
    on(&env, &home);
    std::thread::sleep(Duration::from_millis(500));
    press(&["Enter"]);
    sees(&env, &home, "made it");
    waiting(2);

    // A changed shortcut works without a restart, the old one is free.
    let config = env.ctx.global_path.as_ref().unwrap();
    let text = fs::read_to_string(config).unwrap();
    fs::write(config, format!("{text}[keys]\nclose = \"M-q\"\n")).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    press(&["M-x"]);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(store.get(NittyId(2)).unwrap().state(), State::Open);
    press(&["M-q"]);
    wait_for("2 closed", || store.get(NittyId(2)).unwrap().state() == State::Closed);
    fs::write(config, text).unwrap();
    std::thread::sleep(Duration::from_millis(1500));

    // On a harness's own screen every key is the harness's but alt+shift's.
    press(&["Tab"]);
    on(&env, &side);
    press(&["-l", "third"]);
    sees(&env, &side, "1 FOUND");
    press(&["Enter"]);
    sees(&env, &home, "→ Third talk");
    press(&["M-r"]);
    wait_for("its own screen", || main_pane(&env) != home);
    let own = main_pane(&env);
    sees(&env, &own, "fake screen");
    on(&env, &own);
    press(&["Tab", "C-k", "C-n", "M-x", "M-w", "?", "Enter"]);
    let want = "\t\x0b\x0e\x1bx\x1bw?";
    wait_for("the keys at the harness", || {
        lines(store, NittyId(3)).iter().any(|l| l == want)
    });
    on(&env, &own);
    press(&["M-R"]);
    wait_for("the timeline", || main_pane(&env) == home);
    press(&["M-X"]);
    wait_for("3 closed", || store.get(NittyId(3)).unwrap().state() == State::Closed);
}
