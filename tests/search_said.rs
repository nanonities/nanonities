//! Search in the conversations, end to end: `n8s search`, and Enter in the
//! sidebar's filter. One test: it sets the environment.

mod common;

use common::wait_for;
use nanonities::app::run;
use nanonities::domain::harness::Harness;
use nanonities::domain::nitty::Session;
use std::process::Command;

#[test]
fn the_conversations_are_searched_without_tool_output() {
    let Some(env) = common::setup() else { return };
    let (ctx, t) = (&env.ctx, &env.ctx.tmux);
    let store = &ctx.store;
    let n = store.create(None, "Bar", "the bar").unwrap();
    let session = "S255".parse().unwrap();
    store.start(n.id, Session::on(Harness::Claude, session)).unwrap();
    store.close(n.id).unwrap();
    store.create(None, "Lamp in the title", "x").unwrap();
    let root = store.root.canonicalize().unwrap();
    let claude = env.dir.path().join("claude");
    let folder: String = root
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let folder = claude.join("projects").join(folder);
    std::fs::create_dir_all(&folder).unwrap();
    let lines = [
        serde_json::json!({"type":"user","message":{"role":"user","content":"which walrus"}}),
        serde_json::json!({"type":"assistant","message":{"content":[{"type":"text","text":"A brass lamp."},
            {"type":"tool_use","id":"a","name":"Bash","input":{"command":"echo zeppelin","description":"zeppelin"}}]}}),
        serde_json::json!({"type":"user","message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":"a","content":"zeppelin"}]}}),
    ];
    std::fs::write(folder.join("S255.jsonl"), lines.map(|l| l.to_string()).join("\n")).unwrap();

    let search = |word: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_n8s"))
            .args(["search", word])
            .current_dir(&store.root)
            .env("CLAUDE_CONFIG_DIR", &claude)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    assert!(search("walrus").contains("Bar  [said: "), "{}", search("walrus"));
    let lamp = search("lamp");
    let hits: Vec<&str> = lamp.lines().collect();
    assert!(
        hits.len() == 2 && hits[0].ends_with("[title]") && hits[1].contains("Bar  [said: "),
        "{lamp}"
    );
    assert_eq!(search("zeppelin"), "", "neither a tool's call nor its output");

    // Before the tmux server starts, so its panes have it too.
    // SAFETY: the only test of this binary, and no thread of its own yet.
    unsafe { std::env::set_var("CLAUDE_CONFIG_DIR", &claude) };
    let ws = run::workspace(ctx).unwrap();
    let side = || t.capture(&ws.sidebar).unwrap();
    wait_for("the lists", || side().contains("RECENT CHATS"));
    t.select(&ws.sidebar).unwrap();
    t.literal(&ws.sidebar, "/").unwrap();
    wait_for("the input", || side().contains("esc back"));
    t.literal(&ws.sidebar, "walrus").unwrap();
    wait_for("nothing while typing", || {
        side().contains("NOTHING FOUND") && side().contains("›search the conversations")
    });
    t.keys(&ws.sidebar, &["Enter"]).unwrap();
    wait_for("the hit", || side().contains("1 FOUND") && side().contains("›Bar"));
    t.keys(&ws.sidebar, &["Enter"]).unwrap();
    wait_for("the chat's card", || {
        let main = t.workspace().unwrap().unwrap().main;
        t.pane_of(n.id).unwrap().is_some_and(|p| p.id == main)
    });
    wait_for("the lists after Enter", || !side().contains("esc back"));
}
