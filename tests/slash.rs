//! The slash commands of the input, with real panes: `/clear` keeps the old
//! session, and `/login` and `/logout` run the harness's own in a popup.

mod common;

use common::{Terminals, lines, sees, wait_for};
use nanonities::app::run;
use nanonities::domain::harness::Harness;
use nanonities::domain::keys::Verb;
use nanonities::domain::nitty::{NittyId, State};
use std::fs;
use std::time::Duration;

#[test]
fn clear_starts_a_new_chat_and_login_asks_the_harness() {
    let Some(env) = common::setup() else { return };
    let (env, claude) = common::headless(env);
    let pi = common::fake_pi(&env, false);
    let config = env.ctx.global_path.clone().unwrap();
    let text = fs::read_to_string(&config).unwrap();
    fs::write(&config, format!("{text}pi = \"{}\"\n", pi.display())).unwrap();
    let (store, t) = (&env.ctx.store, &env.ctx.tmux);
    let terms = Terminals::new(&env);
    terms.n8s();
    let ws = run::workspace(&env.ctx).unwrap();
    let home = ws.main.as_str();
    // While the line before it is on its way, enter leaves the text there.
    let line = |text: &str| {
        t.literal(home, text).unwrap();
        let typed = format!("> {text}");
        sees(&env, home, &typed);
        wait_for("the line to be taken", || {
            t.keys(home, &["Enter"]).unwrap();
            std::thread::sleep(Duration::from_millis(200));
            !t.capture(home).unwrap().contains(&typed)
        });
    };

    sees(&env, home, "→ new chat · claude");
    line("Parsers are slow");
    sees(&env, home, "you said [nanonities] nitty 1: Parsers are slow");

    // What claude said it has is in the list now.
    t.literal(home, "/cont").unwrap();
    sees(&env, home, "commands · 1 of 1");
    sees(&env, home, "/context");
    t.keys(home, &["C-u"]).unwrap();

    // The old chat stays open, with its session.
    let session = || store.get(NittyId(1)).unwrap().session().map(|s| s.id.clone());
    let before = session();
    assert!(before.is_some());
    line("/clear");
    sees(&env, home, "→ new chat · claude");
    assert_eq!(store.all().unwrap().len(), 1);
    line("/clear Lexers are slow");
    wait_for("the new chat", || {
        store.get(NittyId(2)).is_ok() && lines(store, NittyId(2)).len() > 1
    });
    let old = store.get(NittyId(1)).unwrap();
    assert_eq!((old.state(), session()), (State::Open, before));
    assert_eq!(store.get(NittyId(2)).unwrap().parent(), None);
    assert!(!lines(store, NittyId(1)).iter().any(|l| l.contains("/clear")));

    // Claude has one login.
    let out = claude.with_extension("logout");
    line("/logout");
    sees(&env, home, "claude: logged out");
    assert!(out.exists());
    line("/login");
    terms.sees("fake login of claude:");
    terms.press(&["Enter"]);
    sees(&env, home, "claude: logged in");
    assert!(!out.exists());

    // pi has one for each provider, and the line may name it.
    let login = pi.with_extension("login");
    for name in ["codex", "pi"] {
        t.sign(home, Verb::Harness, 0).unwrap();
        sees(&env, home, &format!("→ new chat · {name}"));
    }
    line("/login xai --api-key");
    terms.sees("fake key of xai:");
    terms.press(&["k", "Enter"]);
    sees(&env, home, "pi: logged in");
    assert_eq!(fs::read_to_string(&login).unwrap(), "xai k --api-key\n");
    line("/logout");
    terms.sees("pi logs out of one of these providers:");
    terms.press(&["xai", "Enter"]);
    sees(&env, home, "pi: logged out");
    assert!(!login.exists());
    assert_eq!(store.get(NittyId(2)).unwrap().harness(), Some(Harness::Claude));
    assert_eq!(store.all().unwrap().len(), 2, "no command became a chat");
}
