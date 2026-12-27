//! A chat whose prompt cache is cold, end to end: the line for it comes back
//! with a hint, and is then sent there anyway or goes on in a new chat.

mod common;

use common::{sees, wait_for};
use nanonities::app::home_pane;
use nanonities::app::run;
use nanonities::app::target::{self, Target};
use nanonities::domain::nitty::{NittyId, State, WAITING};
use nanonities::harness::thread;
use std::fs;
use std::io::Write;

#[test]
fn a_line_for_a_large_cold_chat_suggests_to_continue() {
    let Some(env) = common::setup() else { return };
    let (env, _fake) = common::headless(env);
    let ctx = &env.ctx;
    let (store, t) = (&ctx.store, &ctx.tmux);
    let home = run::workspace(ctx).unwrap().main;
    let n = store.create(None, "Parsers", "about parsers").unwrap();
    run::open(ctx, n.id, Default::default()).unwrap();
    let ended = |id: NittyId| wait_for("the turn's end", || store.get(id).unwrap().file(WAITING).exists());
    ended(n.id);
    home_pane::show(ctx, Target::Chat(n.id), true).unwrap();
    // Its last request is long ago. The lines are too short to be judged a new
    // subject.
    let cool = || {
        let n = store.get(n.id).unwrap();
        let root = store.root.canonicalize().unwrap();
        let path = thread::claude_transcript(&root, &n.session().unwrap().id).unwrap();
        let old = serde_json::json!({
            "type": "assistant", "timestamp": "2026-12-01T10:00:00Z",
            "message": { "role": "assistant", "content": [], "usage": {
                "input_tokens": 82_000, "cache_creation": { "ephemeral_1h_input_tokens": 9 } } }
        });
        let mut f = fs::File::options().append(true).open(path).unwrap();
        writeln!(f, "{old}").unwrap();
    };
    sees(&env, &home, "→ Parsers");
    cool();
    t.type_line(&home, "go on").unwrap();
    sees(&env, &home, "cold cache, 82k tokens");
    assert!(!common::lines(store, n.id).iter().any(|l| l.contains("go on")));
    t.keys(&home, &["Enter"]).unwrap();
    sees(&env, &home, "you said go on");
    ended(n.id);
    assert_eq!(store.all().unwrap().len(), 1, "the same session");

    // That request made it warm again.
    cool();
    t.type_line(&home, "and then").unwrap();
    sees(&env, &home, "cold cache, 82k tokens");
    t.keys(&home, &["M-c"]).unwrap();
    wait_for("the new chat", || store.all().unwrap().len() == 2);
    let new = NittyId(n.id.0 + 1);
    wait_for("its target", || target::target(store) == Some(Target::Chat(new)));
    ended(new);
    assert_eq!(store.get(n.id).unwrap().state(), State::Closed);
    let new = store.get(new).unwrap();
    assert_eq!(new.parent(), Some(n.id));
    assert!(new.seed.contains("Its return:\n\n# Return: chat 1"), "{}", new.seed);
    assert!(new.seed.ends_with("and then"), "{}", new.seed);
}
