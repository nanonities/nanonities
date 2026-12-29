//! `n8s shift`, run by a driven claude in its own turn: the user's line moves
//! to a chat of its own, or stays when they keep it. pi and codex are in their
//! own files, harnesses in their own screen in `shift_command_screen.rs`.

mod common;

use common::wait_for;
use nanonities::app::{run, submit, target::Target};
use nanonities::domain::nitty::{NittyId, WAITING};

#[test]
fn an_agent_moves_a_line_and_never_its_seed() {
    let Some(env) = common::setup() else { return };
    let (env, _) = common::headless(env);
    let (ctx, store) = (&env.ctx, &env.ctx.store);
    run::workspace(ctx).unwrap();
    submit::submit(ctx, Target::New { on: None }, "the first subject, move this", false).unwrap();
    let file = |id, name: &str| store.get(NittyId(id)).unwrap().file(name);
    let said = |id| std::fs::read_to_string(file(id, "return.md.shift")).unwrap_or_default();
    wait_for("the first turn", || file(1, WAITING).exists());
    assert!(said(1).contains("only the line it started from"), "{}", said(1));
    assert!(!file(1, "shift").exists());

    common::agent_moves_a_line(&env, NittyId(1), NittyId(2));
    assert!(said(2).contains("only the line it started from"), "{}", said(2));
    assert!(store.get(NittyId(3)).is_err(), "it moves once");
}
