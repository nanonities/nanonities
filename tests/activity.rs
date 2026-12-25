//! While a chat's command runs, the sidebar and the line above the prompt
//! name it, with its time and CPU; the mark turns while it works, and rests
//! when it only sleeps.

mod common;

use common::wait_for;
use nanonities::app::run;
use std::path::Path;

fn turns(line: &str) -> bool {
    line.chars().any(|c| ('\u{2800}'..='\u{28ff}').contains(&c))
}

#[test]
fn a_command_is_named_with_what_it_uses() {
    if !Path::new("/proc/self/task").exists() {
        eprintln!("no /proc: skipped");
        return;
    }
    let Some(env) = common::setup() else { return };
    let (env, _) = common::headless(env);
    let t = &env.ctx.tmux;
    let ws = run::workspace(&env.ctx).unwrap();
    let side = || t.capture(&ws.sidebar).unwrap();
    let main = || t.capture(&ws.main).unwrap();
    let mark = || side().lines().find(|l| l.contains("run the tests")).map(String::from);
    // The last line of a screen that has the command and what it uses.
    let line = |screen: String, uses: &str| {
        screen
            .lines()
            .rfind(|l| l.contains("cargo te") && l.contains("s · ") && l.contains(uses))
            .map(String::from)
    };
    wait_for("the input", || main().contains("→ new chat · claude"));
    t.type_line(&ws.main, "run the tests").unwrap();

    wait_for("the command's CPU in the sidebar", || {
        line(side(), "s · cpu ").is_some()
    });
    let first = mark().unwrap();
    assert!(turns(&first), "{}", side());
    wait_for("the next frame", || mark().is_some_and(|m| turns(&m) && m != first));
    wait_for("the same above the prompt", || line(main(), "s · cpu ").is_some());

    wait_for("idle in the sidebar", || line(side(), "s · idle").is_some());
    wait_for("a mark at rest", || mark().is_some_and(|m| m.contains('●')));
    wait_for("idle above the prompt", || line(main(), "s · idle").is_some());

    wait_for("the answer", || main().contains("all green"));
    wait_for("no command any more", || {
        line(side(), "").is_none() && line(main(), "").is_none()
    });
}
