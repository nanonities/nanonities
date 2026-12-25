//! alt+m end to end, on a private tmux server with the fake claude: it is
//! saved in the project's configuration, running chats are told, and the next
//! start has it.

mod common;

use common::{args, lines, wait_for};
use nanonities::app::{headless, run};
<<<<<<< HEAD
use nanonities::domain::keys::Verb;
=======
use nanonities::domain::nitty::NittyId;
>>>>>>> main
use nanonities::domain::nitty::WAITING;
use nanonities::harness::drive;
use std::fs;

#[test]
fn alt_m_switches_the_project_and_its_running_chats() {
    let Some(env) = common::setup() else { return };
    let (env, _) = common::headless(env);
    let ctx = &env.ctx;
    let (store, t) = (&ctx.store, &ctx.tmux);
    let ws = run::workspace(ctx).unwrap();
    let sees = |text: &str| wait_for(text, || t.capture(&ws.main).unwrap().contains(text));
    let config = || fs::read_to_string(store.config_path()).unwrap();
    let before = config();
    let mode_of = |a: Vec<String>| {
        a.iter()
            .position(|x| x == "--permission-mode")
            .map(|i| a[i + 1].clone())
    };
    let told = |id: NittyId, mode: &str| {
        lines(store, id)
            .iter()
            .filter(|l| l.contains("set_permission_mode") && l.contains(&format!("\"{mode}\"")))
            .count()
    };
    let waiting = |id: NittyId| store.get(id).unwrap().file(WAITING).exists();

    sees("asks (alt+m)");
    t.type_line(&ws.main, "First subject").unwrap();
    sees("→ First subject · claude");
    wait_for("the turn's end", || waiting(NittyId(1)));
    assert_eq!(mode_of(args(store, NittyId(1))), None);

    t.keys(&ws.main, &["M-m"]).unwrap();
    sees("auto (alt+m)");
    sees("auto mode is on: git push");
    assert!(config().contains("permission_mode = \"auto\"\n"));
    assert_eq!(config().replace("permission_mode = \"auto\"\n", ""), before);
    wait_for("the switch", || told(NittyId(1), "auto") == 1);

    // From the left pane too.
    t.keys(&ws.sidebar, &["M-m"]).unwrap();
    sees("asks (alt+m)");
    wait_for("the switch back", || told(NittyId(1), "default") == 1);
    assert!(config().contains("permission_mode = \"default\"\n"));

    // The next process starts with it.
    t.keys(&ws.main, &["M-m"]).unwrap();
    sees("auto (alt+m)");
    headless::stop(ctx, &store.get(NittyId(1)).unwrap()).unwrap();
    t.type_line(&ws.main, "go on").unwrap();
    sees("you said go on");
    assert_eq!(mode_of(args(store, NittyId(1))).as_deref(), Some("auto"));

    // In its own screen it cannot be told.
<<<<<<< HEAD
    wait_for("the turn's end", || waiting(1));
    t.sign(&ws.sidebar, Verb::Screen, 0).unwrap();
=======
    wait_for("the turn's end", || waiting(NittyId(1)));
    t.keys(&ws.sidebar, &["M-R"]).unwrap();
>>>>>>> main
    wait_for("its own screen", || {
        !drive::driven(&store.get(NittyId(1)).unwrap()) && !args(store, NittyId(1)).contains(&"-p".into())
    });
    let says = nanonities::app::mode::toggle(ctx).unwrap();
    assert_eq!(says, "auto mode is off; at its next start: 1");
}
