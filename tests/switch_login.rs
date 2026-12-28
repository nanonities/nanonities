//! Claude at its limit without a `[fallback]`, and a pi without a login: the
//! yes waits for pi's own login, in a popup.

mod common;

use common::{Terminals, lines, not_asked, sees, wait_for};
use nanonities::app::run;
use nanonities::domain::harness::Harness;
use nanonities::domain::keys::Verb;
use nanonities::domain::nitty::NittyId;
use nanonities::harness::drive::Live;
use std::fs;
use std::time::Duration;

#[test]
fn a_yes_waits_for_the_login_of_the_other_harness() {
    let Some(env) = common::setup() else { return };
    let (env, _) = common::headless(env);
    let pi = common::fake_pi(&env, false);
    let config = env.ctx.global_path.clone().unwrap();
    let text = fs::read_to_string(&config).unwrap();
    fs::write(&config, format!("{text}pi = \"{}\"\n", pi.display())).unwrap();
    let (store, t) = (&env.ctx.store, &env.ctx.tmux);
    let terms = Terminals::new(&env);
    terms.n8s();
    let ws = run::workspace(&env.ctx).unwrap();
    let home = ws.main.as_str();
    let limited = |id| store.get(id).is_ok_and(|n| Live::load(&n).limit.is_some());

    // An overload is no limit.
    sees(&env, home, "→ new chat · claude");
    t.type_line(home, "Parsers meet an overload").unwrap();
    sees(&env, home, "529 overloaded");
    not_asked(&env, home);
    assert!(!limited(NittyId(1)));
    t.sign(home, Verb::New, 0).unwrap();
    sees(&env, home, "→ new chat · claude");
    t.type_line(home, "Lexers reach the limit").unwrap();
    wait_for("the limit", || limited(NittyId(2)));
    let yes = || {
        sees(&env, home, "Should I switch to pi?");
        std::thread::sleep(Duration::from_secs(1));
        t.literal(home, "\x1by").unwrap();
        terms.sees("pi logs in to one of these providers:");
        terms.sees("2  xai");
    };

    // Left without a login, nothing moves and the question is back.
    yes();
    terms.press(&["Enter"]);
    terms.sees("pi still has no login. Press enter to close.");
    assert_eq!(store.all().unwrap().len(), 2);
    terms.press(&["Enter"]);

    yes();
    terms.press(&["2", "Enter"]);
    terms.sees("fake key of xai:");
    assert_eq!(store.all().unwrap().len(), 2, "the yes waits");
    terms.press(&["k", "Enter"]);
    wait_for("the chat on pi", || {
        store
            .get(NittyId(3))
            .is_ok_and(|n| n.harness() == Some(Harness::Pi) && lines(store, n.id).len() > 1)
    });
    assert_eq!(store.get(NittyId(3)).unwrap().parent(), Some(NittyId(2)));
    assert_eq!(fs::read_to_string(pi.with_extension("login")).unwrap(), "xai k\n");
    // It goes when the pane next reads the chats, and stays away.
    wait_for("the question to go", || {
        !t.capture(home).unwrap().contains("Should I switch")
    });
    not_asked(&env, home);
}
