//! Pi at its limit without a `[fallback]`: the chat goes on on claude, once
//! claude is installed, and "never ask" ends the question.

mod common;

use common::{lines, not_asked, sees, wait_for};
use nanonities::app::run;
use nanonities::domain::harness::Harness;
use nanonities::domain::keys::Verb;
use nanonities::domain::nitty::NittyId;
use nanonities::harness::drive::Live;
use std::fs;
use std::time::Duration;

#[test]
fn a_chat_stopped_on_pi_goes_on_on_claude_until_the_user_says_never() {
    let Some(env) = common::setup() else { return };
    let (env, fake) = common::headless(env);
    let pi = common::fake_pi(&env, true);
    let claude = env.dir.path().join("claude-later");
    let config = env.ctx.global_path.clone().unwrap();
    let commands = format!("pi = \"{}\"\nclaude = \"{}\"\n", pi.display(), claude.display());
    fs::write(
        &config,
        format!("harness = \"pi\"\nheadless = true\n[commands]\n{commands}"),
    )
    .unwrap();
    let (store, t) = (&env.ctx.store, &env.ctx.tmux);
    let ws = run::workspace(&env.ctx).unwrap();
    let home = ws.main.as_str();
    let limited = |id| store.get(id).is_ok_and(|n| Live::load(&n).limit.is_some());

    // An overload is no limit.
    sees(&env, home, "→ new chat · pi");
    t.type_line(home, "Parsers meet an overload").unwrap();
    sees(&env, home, "529 overloaded");
    not_asked(&env, home);
    assert!(!limited(NittyId(1)));

    // Claude is not there: n8s says so, and a yes does nothing.
    t.sign(home, Verb::New, 0).unwrap();
    sees(&env, home, "→ new chat · pi");
    t.type_line(home, "Printers reach the limit").unwrap();
    wait_for("the limit", || limited(NittyId(2)));
    sees(&env, home, "claude could go on, but it is not installed.");
    std::thread::sleep(Duration::from_secs(1));
    t.literal(home, "\x1by").unwrap();
    sees(&env, home, "claude is not installed");
    assert_eq!(store.all().unwrap().len(), 2);

    common::program(&claude, &fs::read_to_string(fake).unwrap());
    sees(&env, home, "Should I switch to claude?");
    std::thread::sleep(Duration::from_secs(1));
    t.literal(home, "\x1by").unwrap();
    wait_for("the chat on claude", || {
        store
            .get(NittyId(3))
            .is_ok_and(|n| n.harness() == Some(Harness::Claude) && lines(store, n.id).len() > 1)
    });
    assert_eq!(store.get(NittyId(3)).unwrap().parent(), Some(NittyId(2)));
    let sent = lines(store, NittyId(3)).join("\n");
    assert!(sent.contains("stopped mid-turn at pi's usage limit"), "{sent}");
    sees(&env, home, "going on");

    // That yes was for the stopped turn: new chats stay on pi, and ask again.
    t.sign(home, Verb::New, 0).unwrap();
    sees(&env, home, "→ new chat · pi");
    t.type_line(home, "Lexers reach the limit").unwrap();
    sees(&env, home, "Should I switch to claude?");
    std::thread::sleep(Duration::from_secs(1));
    t.literal(home, "\x1bq").unwrap();
    wait_for("the answer in the user's file", || {
        fs::read_to_string(&config).unwrap().contains("switch_at_limit = false")
    });
    assert!(fs::read_to_string(&config).unwrap().contains(&commands));
    t.type_line(home, "Again, reach the limit").unwrap();
    wait_for("the second turn", || lines(store, NittyId(4)).len() > 2);
    not_asked(&env, home);
    assert_eq!(store.all().unwrap().len(), 4);
}
