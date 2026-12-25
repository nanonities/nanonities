//! The workspace end to end: the sidebar, driven with tmux keys on a private
//! server, with the fake harness in place of pi (see `common`).

mod common;

use common::{Env, args, wait_for};
use nanonities::app::run;
<<<<<<< HEAD:tests/m2.rs
use nanonities::domain::keys::Verb;
=======
use nanonities::domain::harness::Harness;
use nanonities::domain::nitty::NittyId;
>>>>>>> main:tests/workspace.rs
use nanonities::domain::nitty::{RETURN, State};
use std::process::Command;

fn tmux(env: &Env, args: &[&str]) -> String {
    let out = Command::new("tmux")
        .args(["-S", &env.server.0])
        .args(args)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

fn main_pane(env: &Env) -> String {
    env.ctx.tmux.workspace().unwrap().unwrap().main
}

fn sidebar(env: &Env) -> String {
    env.ctx.tmux.workspace().unwrap().unwrap().sidebar
}

fn screen(env: &Env, pane: &str) -> String {
    env.ctx.tmux.capture(pane).unwrap()
}

fn shown(env: &Env, id: NittyId) -> bool {
    env.ctx
        .tmux
        .pane_of(id)
        .unwrap()
        .is_some_and(|p| p.id == main_pane(env))
}

/// Moves the sidebar's cursor (`›`) to the first row with `title`. The line
/// under a title and the blank ones are not rows: the cursor skips them.
fn select(env: &Env, title: &str) {
    let side = sidebar(env);
    // The cursor's row and the title's, from one capture: the sidebar may
    // be in the middle of a redraw.
    let places = || {
        let text = screen(env, &side);
        // A row has its mark after the cursor's column and its indent.
        let row = |l: &&str| {
            l.trim_start_matches(['›', ' '])
                .chars()
                .next()
                .is_some_and(|c| !c.is_alphanumeric())
                || l.starts_with('›')
        };
        let rows: Vec<&str> = text
            .lines()
            .skip_while(|l| !l.starts_with(" RECENT CHATS"))
            .skip(1)
            .filter(row)
            .collect();
        let at = rows.iter().position(|l| l.starts_with('›'))?;
        let to = rows.iter().position(|l| l.contains(title))?;
        Some((at, to))
    };
    // One key at a time, each from what is on the screen by then: the rows may
    // change places while the cursor is on its way.
    let mut pressed_at = None;
    wait_for(&format!("the cursor on {title}"), || {
        let Some((at, to)) = places() else { return false };
        if at != to && pressed_at != Some((at, to)) {
            env.ctx
                .tmux
                .keys(&side, &[if to > at { "Down" } else { "Up" }])
                .unwrap();
            pressed_at = Some((at, to));
        }
        at == to
    });
}

fn state(env: &Env, id: NittyId) -> State {
    env.ctx.store.get(id).unwrap().state()
}

#[test]
fn the_sidebar_drives_the_workspace() {
    let Some(env) = common::setup() else { return };
    let ctx = &env.ctx;
    let store = &ctx.store;
    let t = &ctx.tmux;

    // The workspace: the sidebar, 30 columns wide, beside the new prompt;
    // n8s's own settings, with the focus key and no prefix.
    let ws = run::workspace(ctx).unwrap();
    // Nothing is above the sidebar.
    assert_eq!(
        tmux(
            &env,
            &["display-message", "-p", "-t", &ws.sidebar, "#{pane_width} #{pane_top}"]
        ),
        "30 0"
    );
    let keys = tmux(&env, &["list-keys", "-T", "root"]);
    for k in [
        "M-s",
        "M-S-Left",
        "M-S-Right",
        "M-S-Up",
        "M-S-Down",
        "M-N",
        "M-X",
        "M-C",
        "M-H",
        "M-S",
        "M-S-PPage",
    ] {
        assert!(keys.contains(&format!(" {k} ")), "{k} in {keys}");
    }
    // The global keys reach the sidebar as the left pane, the main area as
    // the right one.
    assert_eq!(
        tmux(&env, &["display-message", "-p", "-t", "{bottom-left}", "#{pane_id}"]),
        ws.sidebar
    );
    assert_eq!(
        tmux(&env, &["display-message", "-p", "-t", "{bottom-right}", "#{pane_id}"]),
        ws.main
    );
    assert_eq!(tmux(&env, &["show-options", "-gv", "prefix"]), "None");
    assert_eq!(
        run::workspace(ctx).unwrap(),
        ws,
        "a second call joins the same workspace"
    );
    // The prompt box an older n8s left across the top goes.
    let old = tmux(
        &env,
        &[
            "split-window",
            "-v",
            "-b",
            "-f",
            "-d",
            "-l",
            "3",
            "-t",
            &ws.sidebar,
            "-P",
            "-F",
            "#{pane_id}",
            "--",
            "sleep",
            "60",
        ],
    );
    t.set(&old, "@n8s_role", "prompt").unwrap();
    assert_eq!(run::workspace(ctx).unwrap(), ws);
    assert!(t.panes().unwrap().iter().all(|p| p.id != old));

    // First run: the new prompt has the keyboard; what the user types is the first chat, started at once and
    // shown in the main area.
    let active = |p: &str| tmux(&env, &["display-message", "-p", "-t", p, "#{pane_active}"]) == "1";
    let composing = || screen(&env, &main_pane(&env)).contains("New prompt ·");
    wait_for("the new prompt", composing);
    assert!(active(&ws.main));
    t.type_line(&ws.main, "First topic").unwrap();
    wait_for("nitty 1 shown", || {
        store.all().unwrap().len() == 1 && shown(&env, NittyId(1))
    });
    wait_for("the fake of 1", || !args(store, NittyId(1)).is_empty());
    assert!(args(store, NittyId(1)).last().unwrap().ends_with("\n\nFirst topic"));
    assert_eq!(state(&env, NittyId(1)), State::Open);
    wait_for("the keyboard on 1", || active(&main_pane(&env)));
    wait_for("where it went", || {
        screen(&env, &ws.sidebar).contains("1 → # First topic")
    });

    // n: another chat takes the main area; the first keeps running.
    t.select(&ws.sidebar).unwrap();
    t.keys(&ws.sidebar, &["C-n"]).unwrap();
    wait_for("the new prompt again", composing);
    wait_for("the keyboard on it", || active(&main_pane(&env)));
    t.type_line(&main_pane(&env), "Second topic").unwrap();
    wait_for("nitty 2 shown", || {
        store.all().unwrap().len() == 2 && shown(&env, NittyId(2))
    });
    assert_eq!(
        t.live().unwrap().keys().copied().collect::<Vec<_>>(),
        [NittyId(1), NittyId(2)]
    );

    // The timeline, above the main area: both chats, the first still there
    // after the second one opened, and where the next line goes.
    let timeline = t.workspace().unwrap().unwrap().timeline.expect("a timeline");
    assert_eq!(
        tmux(&env, &["display-message", "-p", "-t", "{bottom-right}", "#{pane_id}"]),
        main_pane(&env)
    );
    assert_eq!(
        tmux(&env, &["display-message", "-p", "-t", &timeline, "#{pane_left}"]),
        "31"
    );
    let line = |text: &str| screen(&env, &timeline).lines().position(|l| l.contains(text));
    wait_for("both chats in the timeline", || {
        line("1 · new chat").is_some() && line("2 · new chat").is_some()
    });
    assert!(line("› First topic") < line("2 · new chat") && line("2 · new chat") < line("› Second topic"));
    wait_for("the target", || line("→ 2 · Second topic").is_some());
    // A click on a divider gives that chat the keyboard.
    t.select(&timeline).unwrap();
    let click = format!("\x1b[<0;5;{}M", line("1 · new chat").unwrap() + 1);
    t.literal(&timeline, &click).unwrap();
    wait_for("nitty 1 from the timeline", || {
        shown(&env, NittyId(1)) && active(&main_pane(&env))
    });
    wait_for("the target again", || line("→ 1 · First topic").is_some());
    // What is typed in the timeline goes to the main area.
    t.select(&timeline).unwrap();
    for k in ["a", ";", "-"] {
        t.literal(&timeline, k).unwrap();
    }
    wait_for("the keyboard back", || active(&main_pane(&env)));
    wait_for("the typed text", || screen(&env, &main_pane(&env)).contains("a;-"));
    t.keys(&main_pane(&env), &["Enter"]).unwrap();
    wait_for("the line in 1", || {
        common::lines(store, NittyId(1)).last().map(String::as_str) == Some("a;-")
    });
    run::show(ctx, NittyId(2), true).unwrap();
    wait_for("the sidebar on 2", || {
        std::fs::read_to_string(nanonities::store::selected::selected_path(store)).unwrap() == "2"
    });

    // Alt+Shift+n, as tmux forwards it; esc goes back to the chat
    // and keeps the draft.
    t.sign(&ws.sidebar, Verb::New, 0).unwrap();
    wait_for("the input", composing);
    t.keys(&main_pane(&env), &["d", "r", "a", "f", "t"]).unwrap();
    wait_for("the draft", || screen(&env, &main_pane(&env)).contains("> draft"));
    t.keys(&main_pane(&env), &["Escape"]).unwrap();
    wait_for("2 back", || shown(&env, NittyId(2)));
    assert!(active(&main_pane(&env)));
    t.keys(&ws.sidebar, &["C-n"]).unwrap();
    wait_for("the draft again", || screen(&env, &main_pane(&env)).contains("> draft"));
    t.keys(&main_pane(&env), &["C-u"]).unwrap();

    // A long prompt: the timeline shows all of it.
    let long = format!("A message {}and its end", "with many words ".repeat(30));
    t.type_line(&main_pane(&env), &long).unwrap();
    wait_for("nitty 3 shown", || {
        store.all().unwrap().len() == 3 && shown(&env, NittyId(3))
    });
    assert_eq!(
        store.get(NittyId(3)).unwrap().parent(),
        None,
        "a new prompt is never a reply"
    );
    wait_for("the fake of 3", || !args(store, NittyId(3)).is_empty());
    wait_for("the whole prompt", || {
        screen(&env, &timeline).replace("\n› ", " ").contains("and its end")
    });

    // Moving the cursor shows the nitty; the keyboard stays in the sidebar.
    // Enter (or →) gives it the keyboard. The others stay where they were.
    t.select(&ws.sidebar).unwrap();
    select(&env, "First topic");
    wait_for("nitty 1 shown again", || shown(&env, NittyId(1)));
    assert!(active(&ws.sidebar));
    wait_for("the sidebar shows it has the keyboard", || {
        screen(&env, &ws.sidebar)
            .lines()
            .next()
            .is_some_and(|l| l.contains('\u{258c}'))
    });
    t.keys(&ws.sidebar, &["Right"]).unwrap();
    wait_for("the main area focused", || active(&main_pane(&env)));
    wait_for("the sidebar shows the keyboard left", || {
        screen(&env, &ws.sidebar)
            .lines()
            .next()
            .is_some_and(|l| !l.contains('\u{258c}'))
    });
    // Alt+Shift+↑/↓ from the main area, as tmux forwards it: the next chat is
    // shown and keeps the keyboard.
    t.keys(&ws.sidebar, &["Up"]).unwrap();
    wait_for("another nitty shown", || !shown(&env, NittyId(1)));
    assert!(active(&main_pane(&env)) && !active(&ws.sidebar));
    t.keys(&ws.sidebar, &["Down"]).unwrap();
    wait_for("nitty 1 back", || shown(&env, NittyId(1)));
    t.select(&ws.sidebar).unwrap();
    assert_eq!(t.live().unwrap().len(), 3);

    // The session is asked for its return; then x closes at once and keeps
    // it. It is in the main area: it shows the card.
    select(&env, "A message");
    wait_for("3 shown", || shown(&env, NittyId(3)));
    t.type_line(&main_pane(&env), "write the return").unwrap();
    wait_for("the return of 3", || {
        store.get(NittyId(3)).unwrap().file(RETURN).exists()
    });
    wait_for("the ↩ mark", || {
        screen(&env, &ws.sidebar)
            .lines()
            .any(|l| l.contains("A message") && l.contains('↩'))
    });
<<<<<<< HEAD:tests/m2.rs
    t.keys(&ws.sidebar, &["M-x"]).unwrap();
    wait_for("3 closed", || state(&env, 3) == State::Closed);
=======
    t.keys(&ws.sidebar, &["x"]).unwrap();
    wait_for("3 closed", || state(&env, NittyId(3)) == State::Closed);
>>>>>>> main:tests/workspace.rs

    // Enter on a closed nitty: its card, with its return and a prompt.
    t.keys(&ws.sidebar, &["Enter"]).unwrap();
    wait_for("3's card", || {
        shown(&env, NittyId(3)) && screen(&env, &main_pane(&env)).contains("- Decided: fake 3")
    });
    assert!(screen(&env, &main_pane(&env)).contains("Write to reopen it"));

    // c: continue from it; the proposal shows its seed; writing starts it.
<<<<<<< HEAD:tests/m2.rs
    t.keys(&ws.sidebar, &["M-c"]).unwrap();
    wait_for("4's card", || store.all().unwrap().len() == 4 && shown(&env, 4));
    assert_eq!(store.get(4).unwrap().parent(), Some(3));
=======
    t.keys(&ws.sidebar, &["c"]).unwrap();
    wait_for("4's card", || {
        store.all().unwrap().len() == 4 && shown(&env, NittyId(4))
    });
    assert_eq!(store.get(NittyId(4)).unwrap().parent(), Some(NittyId(3)));
>>>>>>> main:tests/workspace.rs
    wait_for("4's seed", || {
        screen(&env, &main_pane(&env)).contains("Continues nitty 3")
    });
    t.type_line(&main_pane(&env), "and one more thing").unwrap();
    wait_for("4 started", || !args(store, NittyId(4)).is_empty());
    let first = args(store, NittyId(4)).last().unwrap().clone();
    assert!(
        first.contains("- Decided: fake 3") && first.ends_with("\n\nand one more thing"),
        "{first}"
    );
    assert_eq!(state(&env, NittyId(4)), State::Open);

    // Writing in a closed nitty's card reopens the same session with that
    // message.
    let session = store.get(NittyId(3)).unwrap().session().unwrap().id.to_string();
    // The row of its conversation is that of 4, the latest.
    run::show(ctx, NittyId(3), true).unwrap();
    wait_for("3's card again", || shown(&env, NittyId(3)));
    t.type_line(&main_pane(&env), "go on").unwrap();
    wait_for("3 reopened", || {
        args(store, NittyId(3)).last().map(String::as_str) == Some("go on")
    });
    assert_eq!(args(store, NittyId(3))[..2], ["--session-id".to_string(), session]);
    assert_eq!(state(&env, NittyId(3)), State::Open);
    assert!(!store.get(NittyId(3)).unwrap().file(RETURN).exists());

    // A harness that ends by itself leaves its screen and a prompt; writing
    // there resumes it.
    t.type_line(&main_pane(&env), "exit").unwrap();
    // Its row has the mark of 4, which still runs in the same conversation.
    wait_for("the ended mark", || {
        nanonities::app::rows::gather(ctx)
            .unwrap()
            .iter()
            .any(|r| r.id == NittyId(3) && r.mark() == "◌")
    });
    let s = screen(&env, &main_pane(&env));
    assert!(
        s.contains("fake harness of nitty 3") && s.contains("the session ended"),
        "{s}"
    );
    t.type_line(&main_pane(&env), "back").unwrap();
    wait_for("3 resumed", || {
        args(store, NittyId(3)).last().map(String::as_str) == Some("back")
    });
    wait_for("3 running", || t.live().unwrap().contains_key(&NittyId(3)));

    // x twice closes in the middle of a turn, with a collected return. The
    // pane was in the main area: it shows the card.
<<<<<<< HEAD:tests/m2.rs
    t.keys(&ws.sidebar, &["M-x", "M-x"]).unwrap();
    wait_for("3 closed again", || state(&env, 3) == State::Closed);
=======
    t.keys(&ws.sidebar, &["x", "x"]).unwrap();
    wait_for("3 closed again", || state(&env, NittyId(3)) == State::Closed);
>>>>>>> main:tests/workspace.rs
    assert!(
        store
            .get(NittyId(3))
            .unwrap()
            .read_return()
            .unwrap()
            .unwrap()
            .contains("Collected by n8s")
    );
    wait_for("the closed card", || {
        screen(&env, &main_pane(&env)).contains("Collected by n8s")
    });
    assert!(shown(&env, NittyId(3)));

    // `n8s open` from the command line shows the nitty in the same place.
    run::show(ctx, NittyId(2), false).unwrap();
    assert!(shown(&env, NittyId(2)));
    assert_eq!(
        t.live().unwrap().keys().copied().collect::<Vec<_>>(),
        [NittyId(1), NittyId(2), NittyId(4)]
    );

    // A sidebar that died is started again by the next `n8s`.
    t.kill(&ws.sidebar).unwrap();
    let again = run::workspace(ctx).unwrap();
    assert!(shown(&env, NittyId(2)), "the main area is kept");
    wait_for("the new sidebar", || {
        screen(&env, &again.sidebar).contains("First topic")
    });

    // Alt+Shift+h opens the new prompt on claude, then Enter starts it.
    t.sign(&again.sidebar, Verb::Harness, 0).unwrap();
    wait_for("claude instead of pi", || {
        screen(&env, &main_pane(&env)).contains("New prompt · claude")
    });
    t.type_line(&main_pane(&env), "On claude").unwrap();
    wait_for("nitty 5 on claude", || {
        store
            .get(NittyId(5))
            .map(|n| n.harness() == Some(Harness::Claude))
            .unwrap_or(false)
    });
    assert_eq!(store.get(NittyId(5)).unwrap().parent(), None);

    // A yes to a build: its return has a `Next`; when the turn ends the chat
    // closes and the build starts under it, shown in its place.
    wait_for("5 shown", || shown(&env, NittyId(5)));
    wait_for("the fake of 5", || !args(store, NittyId(5)).is_empty());
    t.type_line(&main_pane(&env), "y, build it").unwrap();
    wait_for("the build", || {
        store.get(NittyId(6)).is_ok_and(|n| n.state() == State::Open) && shown(&env, NittyId(6))
    });
    assert_eq!(state(&env, NittyId(5)), State::Closed);
    let build = store.get(NittyId(6)).unwrap();
    assert_eq!(
        (build.parent(), build.title.as_str(), build.harness()),
        (Some(NittyId(5)), "Build the thing", Some(Harness::Claude))
    );
    assert_eq!(
        (store.get(NittyId(5)).unwrap().kind.name(), build.kind.name()),
        ("talk", "task")
    );
    wait_for("the fake of 6", || !args(store, NittyId(6)).is_empty());
    let first = args(store, NittyId(6)).last().unwrap().clone();
    assert!(
        first.contains("- Decided: fake 5") && first.ends_with("Build this now:\n\nBuild the thing"),
        "{first}"
    );
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(store.all().unwrap().len(), 6, "one build only");
}
