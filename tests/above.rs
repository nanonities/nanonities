//! What is carried from one chat to the next, on claude and on pi: a new
//! chat can read the conversations it came from, and a closed chat's return
//! is collected from its transcript. One test: it sets the environment.

mod common;

use common::{args, wait_for};
use nanonities::app::conversation::CONVERSATION;
use nanonities::app::run;
use nanonities::app::shift;
use nanonities::domain::config::Layer;
use nanonities::domain::harness::Harness;
use nanonities::domain::nitty::NittyId;
use nanonities::harness::thread;
use nanonities::store::flow::Flows;
use std::fs;

#[test]
fn a_new_chat_can_read_those_before_it_and_a_close_collects_the_last_reply() {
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

    for harness in [Harness::Claude, Harness::Pi] {
        let n = store
            .create(None, &format!("Parsers on {harness}"), "about parsers")
            .unwrap();
        run::open(
            ctx,
            n.id,
            Layer {
                harness: Some(harness),
                ..Layer::default()
            },
        )
        .unwrap();
        wait_for("the fake", || !args(store, n.id).is_empty());
        let n = store.get(n.id).unwrap();
        let session = n.session().unwrap().id.clone();

        // The transcript the harness would write.
        let (path, lines) = if harness == Harness::Claude {
            let path = nanonities::harness::thread::claude_transcript(&root, &session).unwrap();
            let lines = [
                serde_json::json!({"type":"user","message":{"role":"user","content":"which parser"}}),
                serde_json::json!({"type":"assistant","message":{"content":[{"type":"text","text":"Looking."},
                    {"type":"tool_use","id":"a","name":"Write","input":{"file_path":root.join("src/p.rs")}}]}}),
                serde_json::json!({"type":"assistant","message":{"content":[{"type":"text","text":"1. Use the claude parser."}]}}),
            ];
            (path, lines)
        } else {
            let folder = format!(
                "--{}--",
                root.to_string_lossy().trim_start_matches('/').replace('/', "-")
            );
            let path = pi_dir
                .join("sessions")
                .join(folder)
                .join(format!("2026_{session}.jsonl"));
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
        let child = NittyId(n.id.0 + 1);
        wait_for("the new chat", || {
            !shift::waiting(store, n.id) && store.get(child).is_ok() && !args(store, child).is_empty()
        });
        let c = store.get(child).unwrap();
        let said = fs::read_to_string(n.file(CONVERSATION)).unwrap();
        assert!(
            said.contains(&n.title)
                && said.contains("which parser")
                && said.ends_with(&format!("Looking.\n\n{reply}\n")),
            "{said}"
        );
        assert!(!said.contains("p.rs"), "no tool calls: {said}");
        let first = args(store, child).pop().unwrap();
        assert!(
            first.contains(&n.file(CONVERSATION).display().to_string()) && first.contains("  > which parser\n"),
            "{first}"
        );
        assert!(
            !first.contains(&reply) && !c.seed.contains(CONVERSATION),
            "a pointer only, and not in the seed: {first}"
        );

        // A third in a row: the nearest is listed first.
        shift::offer(store, c.id, "buy a new bicycle").unwrap();
        let third = NittyId(child.0 + 1);
        wait_for("the third chat", || {
            store.get(third).is_ok() && !args(store, third).is_empty()
        });
        let first = args(store, third).pop().unwrap();
        let at = |id: NittyId| {
            first
                .find(&store.get(id).unwrap().file(CONVERSATION).display().to_string())
                .unwrap_or_else(|| panic!("{id} in {first}"))
        };
        assert!(at(child) < at(n.id), "{first}");
        assert!(first.ends_with("\n\nbuy a new bicycle"), "{first}");
        let flows = Flows::new(&store.all().unwrap());
        for id in [child, third] {
            let c = store.get(id).unwrap();
            let shown = [c.ancestors.clone(), vec![id]].concat();
            assert_eq!(flows.path(id), shown, "by parent, wherever the line was typed");
        }
        assert_eq!(
            [child, third].map(|id| store.get(id).unwrap().from),
            [Some(n.id), Some(child)]
        );

        run::close(ctx, n.id, true).unwrap();
        let ret = store.get(n.id).unwrap().read_return().unwrap().unwrap();
        for part in [
            "- `src/p.rs`",
            &format!("## Last reply\n\n{reply}"),
            &path.display().to_string(),
        ] {
            assert!(ret.contains(part), "{part} in {ret}");
        }
    }
}
