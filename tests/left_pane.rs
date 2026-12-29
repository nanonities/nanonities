//! Hiding the left pane to a strip, in a real terminal: by click and by key,
//! from the input and from a harness's own screen.

mod common;

use common::{Env, Terminals, args, wait_for};
use nanonities::app::run;
use nanonities::domain::nitty::NittyId;
use std::process::Command;
use std::time::Duration;

fn ask(env: &Env, pane: &str, format: &str) -> String {
    let out = Command::new("tmux")
        .args(["-S", &env.server.0, "display-message", "-p", "-t", pane, format])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

fn sidebar(env: &Env) -> String {
    env.ctx.tmux.workspace().unwrap().unwrap().sidebar
}

fn left_has_keyboard(env: &Env) -> bool {
    ask(env, &sidebar(env), "#{pane_active}") == "1"
}

/// Waits for the width, and for what is drawn in it.
fn is(env: &Env, hidden: bool) {
    let (width, top) = if hidden { ("3", " »") } else { ("30", "« project") };
    wait_for(&format!("a left pane of {width}"), || {
        let pane = sidebar(env);
        let screen = env.ctx.tmux.capture(&pane).unwrap();
        let first = screen.lines().next().unwrap_or_default();
        ask(env, &pane, "#{pane_width}") == width && first.contains(top) && (!hidden || first.trim() == "»")
    });
}

/// It is still so after the sidebar's next rereads.
fn stays(env: &Env, hidden: bool) {
    std::thread::sleep(Duration::from_millis(1500));
    is(env, hidden);
}

/// All ways to hide and show it, from the pane on the right that has the
/// keyboard now.
fn hide_and_show(env: &Env, term: &Terminals) {
    let process = ask(env, &sidebar(env), "#{pane_pid}");
    is(env, false);
    assert!(!left_has_keyboard(env));
    // By key; the keyboard stays where it is.
    term.press(&["M-B"]);
    is(env, true);
    stays(env, true);
    assert!(!left_has_keyboard(env));
    term.press(&["M-B"]);
    is(env, false);
    assert!(!left_has_keyboard(env));
    // By click: the button hides it, any place on the strip shows it. The
    // keyboard cannot stay in a strip.
    term.click(1, 0);
    is(env, true);
    wait_for("the keyboard on the right", || !left_has_keyboard(env));
    term.click(1, 20);
    is(env, false);
    // By key while it has the keyboard.
    wait_for("the keyboard on the left", || left_has_keyboard(env));
    term.press(&["M-B"]);
    is(env, true);
    wait_for("the keyboard on the right", || !left_has_keyboard(env));
    // Moving the keyboard to it shows it, also with the key pressed twice.
    term.press(&["M-S-Left", "M-S-Left"]);
    is(env, false);
    stays(env, false);
    assert!(left_has_keyboard(env));
    term.press(&["M-B"]);
    is(env, true);
    wait_for("the keyboard on the right", || !left_has_keyboard(env));
    term.press(&["M-s"]);
    is(env, false);
    wait_for("the keyboard on the left", || left_has_keyboard(env));
    term.press(&["M-s"]);
    wait_for("the keyboard on the right", || !left_has_keyboard(env));
    is(env, false);
    // The terminal gets another size.
    for hidden in [true, false] {
        term.press(&["M-B"]);
        is(env, hidden);
        for (w, h) in [(120, 40), (200, 50)] {
            term.resize(w, h);
            wait_for("the new size", || {
                ask(env, &sidebar(env), "#{window_width}") == w.to_string()
            });
            stays(env, hidden);
        }
    }
    assert_eq!(ask(env, &sidebar(env), "#{pane_pid}"), process, "the same process");
}

#[test]
fn from_the_input_and_after_a_restart() {
    let Some(env) = common::setup() else { return };
    let (env, _) = common::headless(env);
    let term = Terminals::new(&env);
    term.n8s();
    term.sees("new chat");
    hide_and_show(&env, &term);
    // `tab` in the empty input moves the keyboard too.
    term.press(&["M-B"]);
    is(&env, true);
    term.press(&["Tab"]);
    is(&env, false);
    wait_for("the keyboard on the left", || left_has_keyboard(&env));

    // Hidden, it is found hidden: by a new terminal, and by a new server.
    term.press(&["M-B"]);
    is(&env, true);
    term.leave();
    term.n8s();
    stays(&env, true);
    term.leave();
    let kill = ["-S", &env.server.0, "kill-server"];
    assert!(Command::new("tmux").args(kill).status().unwrap().success());
    wait_for("no server", || !env.ctx.tmux.has_session());
    term.n8s();
    stays(&env, true);
    term.press(&["M-B"]);
    is(&env, false);
}

#[test]
fn from_a_harness_own_screen() {
    let Some(env) = common::setup() else { return };
    let term = Terminals::new(&env);
    term.n8s();
    let main = run::workspace(&env.ctx).unwrap().main;
    term.sees("New prompt");
    env.ctx.tmux.type_line(&main, "First topic").unwrap();
    wait_for("the fake of 1", || {
        let id = NittyId(1);
        env.ctx.store.get(id).is_ok() && !args(&env.ctx.store, id).is_empty()
    });
    wait_for("its screen", || {
        let ws = env.ctx.tmux.workspace().unwrap().unwrap();
        env.ctx
            .tmux
            .pane_of(NittyId(1))
            .unwrap()
            .is_some_and(|p| p.id == ws.main)
            && !left_has_keyboard(&env)
    });
    hide_and_show(&env, &term);
}
