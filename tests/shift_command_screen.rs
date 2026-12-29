//! `n8s shift` in a harness's own screen, on claude and on pi: the line is
//! read from the transcript, and a kept one is typed back into the pane. One
//! test: it sets the environment.

mod common;

use common::{args, lines, wait_for};
use nanonities::app::{run, shift};
use nanonities::domain::config::Layer;
use nanonities::domain::harness::Harness;
use nanonities::domain::nitty::{NittyId, RETURN, State};
use nanonities::domain::prompt::kept_prompt;
use nanonities::harness::thread;
use std::fs;
use std::process::Command;

/// What the harness would write for one turn.
fn turn(harness: Harness, line: &str) -> String {
    let said = |role: &str, text: &str| {
        let message = serde_json::json!({"role": role, "content": [{"type": "text", "text": text}]});
        let kind = if harness == Harness::Pi { "message" } else { role };
        format!("{}\n", serde_json::json!({"type": kind, "message": message}))
    };
    said("user", line) + &said("assistant", "It moves.")
}

#[test]
fn a_line_moves_out_of_a_screen_and_a_kept_one_is_typed_back() {
    let Some(env) = common::setup() else { return };
    let (ctx, store) = (&env.ctx, &env.ctx.store);
    let (claude_dir, pi_dir) = (env.dir.path().join("claude"), env.dir.path().join("pi"));
    // Before the tmux server starts, so its panes have them too.
    // SAFETY: the only test of this binary, and no thread of its own yet.
    unsafe {
        std::env::set_var("CLAUDE_CONFIG_DIR", &claude_dir);
        std::env::set_var("PI_CODING_AGENT_DIR", &pi_dir);
    }
    run::workspace(ctx).unwrap();
    let root = store.root.canonicalize().unwrap();

    for harness in [Harness::Claude, Harness::Pi] {
        let id = store.create(None, "Parsers", "about parsers").unwrap().id;
        let on = Layer {
            harness: Some(harness),
            ..Layer::default()
        };
        run::open(ctx, id, on).unwrap();
        wait_for("the fake", || !args(store, id).is_empty());
        let n = store.get(id).unwrap();
        let session = n.session().unwrap().id.clone();
        let path = if harness == Harness::Claude {
            thread::claude_transcript(&root, &session).unwrap()
        } else {
            let folder = root.to_string_lossy().trim_start_matches('/').replace('/', "-");
            pi_dir.join(format!("sessions/--{folder}--/2026_{session}.jsonl"))
        };
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut transcript = turn(harness, "about parsers");
        let mut say = |line: &str| {
            transcript += &turn(harness, line);
            fs::write(&path, &transcript).unwrap();
        };
        // As the agent runs it, in its own shell.
        let shift = || {
            let out = Command::new(env!("CARGO_BIN_EXE_n8s"))
                .arg("shift")
                .current_dir(&root)
                .envs(ctx.pane_env())
                .env("N8S_NITTY", id.to_string())
                .env("N8S_RETURN", n.file(RETURN))
                .output()
                .unwrap();
            let said = [out.stdout, out.stderr].concat();
            (out.status.success(), String::from_utf8(said).unwrap())
        };

        say("plan the holiday trip");
        let (ok, said) = shift();
        assert!(ok && said.contains("End your turn now"), "{harness}: {said}");
        assert!(shift::keep_here(ctx, id).unwrap());
        let asked = kept_prompt("plan the holiday trip");
        wait_for("the kept line in the pane", || lines(store, id).contains(&asked));
        let (ok, said) = shift();
        assert!(!ok && said.contains("the user kept this line"), "{harness}: {said}");

        say("water the tomatoes");
        let (ok, said) = shift();
        assert!(ok, "{harness}: {said}");
        let child = NittyId(id.0 + 1);
        wait_for("the new chat", || {
            store.get(child).is_ok_and(|c| c.state() == State::Open)
        });
        let c = store.get(child).unwrap();
        assert_eq!(c.from, Some(id));
        assert!(
            c.seed.ends_with("\n\nwater the tomatoes") && c.seed.contains("left it unanswered"),
            "{}",
            c.seed
        );
        assert_eq!(lines(store, id).iter().filter(|l| **l == asked).count(), 1);
    }
}
