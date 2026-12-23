//! What is carried from one chat to the next, on claude and on pi: a
//! subject cut keeps the last reply above it, and a closed chat's return is
//! collected from its transcript. One test: it sets the environment.

mod common;

use common::{args, wait_for};
use nanonities::config::Layer;
use nanonities::nitty::ABOVE;
use nanonities::{run, shift, thread};
use std::fs;

#[test]
fn a_cut_keeps_the_last_reply_and_a_close_collects_it() {
    let Some(env) = common::setup() else { return };
    let (ctx, store) = (&env.ctx, &env.ctx.store);
    let pi_dir = env.dir.path().join("pi");
    // Before the tmux server starts, so its panes have them too.
    // SAFETY: the only test of this binary, and no thread of its own yet.
    unsafe {
        std::env::set_var("CLAUDE_CONFIG_DIR", env.dir.path().join("claude"));
        std::env::set_var("PI_CODING_AGENT_DIR", &pi_dir);
    }
    run::workspace(ctx).unwrap();
    let root = store.root.canonicalize().unwrap();

    for harness in ["claude", "pi"] {
        let n = store.create(None, &format!("Parsers on {harness}"), "about parsers").unwrap();
        run::open(ctx, n.id, Layer { harness: Some(harness.into()), ..Layer::default() }).unwrap();
        wait_for("the fake", || !args(store, n.id).is_empty());
        let n = store.get(n.id).unwrap();
        let session = n.meta.session.clone().unwrap();

        // The transcript the harness would write.
        let (path, lines) = if harness == "claude" {
            let path = nanonities::usage::claude_transcript(&root, &session).unwrap();
            let lines = [
                serde_json::json!({"type":"user","message":{"role":"user","content":"which parser"}}),
                serde_json::json!({"type":"assistant","message":{"content":[{"type":"text","text":"Looking."},
                    {"type":"tool_use","id":"a","name":"Write","input":{"file_path":root.join("src/p.rs")}}]}}),
                serde_json::json!({"type":"assistant","message":{"content":[{"type":"text","text":"1. Use the claude parser."}]}}),
            ];
            (path, lines)
        } else {
            let folder = format!("--{}--", root.to_string_lossy().trim_start_matches('/').replace('/', "-"));
            let path = pi_dir.join("sessions").join(folder).join(format!("2026_{session}.jsonl"));
            let lines = [
                serde_json::json!({"type":"message","message":{"role":"user","content":[{"type":"text","text":"which parser"}]}}),
                serde_json::json!({"type":"message","message":{"role":"assistant","content":[{"type":"text","text":"Looking."},
                    {"type":"toolCall","id":"a","name":"write","arguments":{"path":"src/p.rs","content":""}}]}}),
                serde_json::json!({"type":"message","message":{"role":"assistant","content":[{"type":"text","text":"1. Use the pi parser."}]}}),
            ];
            (path, lines)
        };
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, lines.map(|l| l.to_string()).join("\n")).unwrap();
        assert_eq!(thread::path_of(&store.root, &n).as_ref(), Some(&path));
        let reply = format!("1. Use the {harness} parser.");

        // The sidebar opens the new chat once the line has waited.
        shift::offer(store, n.id, "do the holiday trip as you said").unwrap();
        let child = n.id + 1;
        wait_for("the new chat", || !shift::waiting(store, n.id) && store.get(child).is_ok() && !args(store, child).is_empty());
        let c = store.get(child).unwrap();
        let above = fs::read_to_string(c.file(ABOVE)).unwrap();
        assert!(above.contains(&n.meta.title) && above.ends_with(&format!("{reply}\n")) && !above.contains("Looking."), "{above}");
        let first = args(store, child).pop().unwrap();
        assert!(first.contains(&c.file(ABOVE).display().to_string()), "{first}");
        assert!(!first.contains(&reply) && !c.seed.contains(ABOVE), "a pointer only, and not in the seed: {first}");

        run::close(ctx, n.id, true).unwrap();
        let ret = store.get(n.id).unwrap().read_return().unwrap().unwrap();
        for part in ["- `src/p.rs`", &format!("## Last reply\n\n{reply}"), &path.display().to_string()] {
            assert!(ret.contains(part), "{part} in {ret}");
        }
    }
}
