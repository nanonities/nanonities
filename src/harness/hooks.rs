//! The hooks n8s gives the harnesses: pi's extension and claude's settings.

use crate::store::Store;
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

pub const EXTENSION: &str = include_str!("pi-shift.ts");

pub fn extension_path(store: &Store) -> PathBuf {
    store.dir().join("pi-shift.ts")
}

/// Writes the pi hook next to the nitties. The same text every time.
pub fn install_extension(store: &Store) -> Result<PathBuf> {
    let path = extension_path(store);
    fs::write(&path, EXTENSION).with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

/// The claude hook's settings, given with `--settings`: `n8s claude-submit`
/// on every prompt, `n8s claude-stop` at the end of every turn,
/// `n8s claude-ask` when it asks the user, `n8s claude-gate` before every
/// shell command, `n8s edited` after every file edit, and `n8s claude-before`
/// and `n8s claude-after` around every tool. `claude-before` is the relay's
/// refusal and the read guard. With
/// `connectors` off, the claude.ai ones are not loaded. Written at each
/// launch, since the path of the binary may change.
pub fn install_claude_settings(store: &Store, exe: &Path, connectors: bool) -> Result<PathBuf> {
    let path = store.dir().join("claude-settings.json");
    let exe = sh_quote(&exe.display().to_string());
    let hook =
        |sub: &str| serde_json::json!([ { "hooks": [ { "type": "command", "command": format!("{exe} {sub}") } ] } ]);
    let mut edited = hook("edited");
    edited[0]["matcher"] = "Edit|Write".into();
    // claude goes on when a hook fails: a gate that cannot run asks.
    let unsure = sh_quote(&crate::harness::approve::asks("n8s could not check this command"));
    let mut gate = hook("claude-gate");
    gate[0]["matcher"] = "Bash".into();
    gate[0]["hooks"][0]["command"] = format!("{exe} claude-gate || echo {unsure}").into();
    let both = |a: serde_json::Value, sub: &str| serde_json::json!([a[0], hook(sub)[0]]);
    let (before, after) = (both(gate, "claude-before"), both(edited, "claude-after"));
    let mut json = serde_json::json!({
        "permissions": { "allow": [format!("Bash({})", crate::harness::approve::SHIFT)] },
        "hooks": { "UserPromptSubmit": hook("claude-submit"), "Stop": hook("claude-stop"), "PermissionRequest": hook("claude-ask"), "PreToolUse": before, "PostToolUse": after, "PostToolUseFailure": hook("claude-after") }
    });
    if !connectors {
        json["disableClaudeAiConnectors"] = true.into();
    }
    fs::write(&path, serde_json::to_string_pretty(&json)?).with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

/// Whether this claude command has the settings with the hook that has some
/// commands always asked, whatever claude's mode.
pub fn gated(argv: &[String]) -> bool {
    let file = argv
        .iter()
        .position(|a| a == "--settings")
        .and_then(|i| argv.get(i + 1));
    let json = file
        .and_then(|f| fs::read_to_string(f).ok())
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .unwrap_or_default();
    let list = |v: &serde_json::Value| v.as_array().cloned().unwrap_or_default();
    list(&json["hooks"]["PreToolUse"])
        .iter()
        .filter(|g| g["matcher"] == "Bash")
        .flat_map(|g| list(&g["hooks"]))
        .any(|h| h["command"].as_str().is_some_and(|c| c.contains(" claude-gate")))
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_claude_settings_run_this_binary_on_every_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let path = install_claude_settings(&store, Path::new("/opt/it's/n8s"), true).unwrap();
        let read = |p: PathBuf| serde_json::from_str::<serde_json::Value>(&fs::read_to_string(p).unwrap()).unwrap();
        let v = read(path);
        assert!(v.get("disableClaudeAiConnectors").is_none());
        let off = read(install_claude_settings(&store, Path::new("/opt/it's/n8s"), false).unwrap());
        assert_eq!(off["disableClaudeAiConnectors"], true);
        assert_eq!(off["hooks"], v["hooks"]);
        let cmd = &v["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"];
        assert_eq!(cmd, r#"'/opt/it'\''s/n8s' claude-submit"#);
        assert_eq!(
            v["hooks"]["PermissionRequest"][0]["hooks"][0]["command"],
            r#"'/opt/it'\''s/n8s' claude-ask"#
        );
        assert_eq!(v["hooks"]["PreToolUse"][0]["matcher"], "Bash");
        let with = |f: &Path| gated(&["claude".into(), "--settings".into(), f.display().to_string()]);
        assert!(with(&store.dir().join("claude-settings.json")));
        fs::write(dir.path().join("old.json"), r#"{"hooks":{"Stop":[]}}"#).unwrap();
        assert!(
            !with(&dir.path().join("old.json")) && !with(&dir.path().join("none.json")) && !gated(&["claude".into()])
        );
        // The binary is not there: the gate asks.
        let gate = v["hooks"]["PreToolUse"][0]["hooks"][0]["command"].as_str().unwrap();
        assert!(gate.starts_with(r#"'/opt/it'\''s/n8s' claude-gate || "#), "{gate}");
        let out = std::process::Command::new("sh").args(["-c", gate]).output().unwrap();
        let said: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(out.status.success() && said["hookSpecificOutput"]["permissionDecision"] == "ask");
        assert_eq!(v["hooks"]["PostToolUse"][0]["matcher"], "Edit|Write");
        // The relay's run for every tool, beside those two.
        for (event, i, sub) in [
            ("PreToolUse", 1, "claude-before"),
            ("PostToolUse", 1, "claude-after"),
            ("PostToolUseFailure", 0, "claude-after"),
        ] {
            let h = &v["hooks"][event][i];
            assert!(
                h.get("matcher").is_none() && h["hooks"][0]["command"].as_str().unwrap().ends_with(sub),
                "{event}"
            );
        }
        assert_eq!(
            v["hooks"]["PostToolUse"][0]["hooks"][0]["command"],
            r#"'/opt/it'\''s/n8s' edited"#
        );
    }

    #[test]
    fn the_pi_extension_blocks_a_large_read_before_the_tool() {
        assert!(
            EXTENSION.contains("read-guard") && EXTENSION.contains("tool_call") && EXTENSION.contains("block: true")
        );
        let call = EXTENSION.find("tool_call").unwrap();
        let result = EXTENSION.find("tool_result").unwrap();
        assert!(call < result, "the guard runs before the result exists");
    }
}
