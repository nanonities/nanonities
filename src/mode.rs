//! alt+m: claude's auto mode on or off, for the whole project (The composer,
//! point 16). It is `permission_mode` in the project's configuration, which
//! each claude session starts with; the running ones are told to switch.
//!
//! In auto mode claude runs commands without asking n8s, so a session goes
//! into it only when it was started with the hook that still has `git push`,
//! `sudo` and `rm -r` outside the project asked (`drive::Live::gated`).

use crate::config::Layer;
use crate::drive::{self, Live, Request};
use crate::nitty::State;
use crate::run::Ctx;
use anyhow::{Context, Result, ensure};
use std::fs;
use std::path::Path;

pub const AUTO: &str = "auto";
/// Written, not left out: it also wins over a global `auto`.
pub const OFF: &str = "default";
const KEY: &str = "permission_mode";

/// The mode in one word. Unset is taken as claude's usual default.
pub fn name(mode: Option<&str>) -> &str {
    match mode {
        None | Some(OFF | "manual") => "asks",
        Some(m) => m,
    }
}

/// The configuration `text` with this mode.
pub fn edit(text: &str, mode: &str) -> Result<String> {
    set_key(text, KEY, &format!("\"{mode}\""), |l| {
        l.permission_mode = Some(mode.into())
    })
}

/// The configuration `text` with `key` at `new`, as TOML writes it; `change`
/// does the same to the parsed one. Nothing else in the text changes, its
/// comments included; what cannot be changed that way is an error.
pub(crate) fn set_key(text: &str, key: &str, new: &str, change: impl FnOnce(&mut Layer)) -> Result<String> {
    let mut lines: Vec<String> = text.split_inclusive('\n').map(String::from).collect();
    let trimmed = |l: &String| l.trim_start().to_string();
    // The key belongs to no table: it stands before the first one.
    let top = lines
        .iter()
        .position(|l| trimmed(l).starts_with('['))
        .unwrap_or(lines.len());
    let value = |l: &str| {
        Some(
            l.trim_start()
                .strip_prefix(key)?
                .trim_start()
                .strip_prefix('=')?
                .trim_start()
                .to_string(),
        )
    };
    if let Some((line, old)) = lines[..top].iter_mut().find_map(|l| value(l).map(|v| (l, v))) {
        let end = match old.chars().next().filter(|c| matches!(c, '"' | '\'')) {
            Some(quote) => {
                old[1..]
                    .find(quote)
                    .with_context(|| format!("{key} is not on one line"))?
                    + 2
            }
            None => old.find(|c: char| c.is_whitespace() || c == '#').unwrap_or(old.len()),
        };
        let before = line.len() - old.len();
        line.replace_range(before..before + end, new);
    } else {
        // After the last key, so that a comment above a table stays with it.
        let at = lines[..top]
            .iter()
            .rposition(|l| !trimmed(l).is_empty() && !trimmed(l).starts_with('#'))
            .map_or(top, |i| i + 1);
        if let Some(l) = at.checked_sub(1).map(|i| &mut lines[i]).filter(|l| !l.ends_with('\n')) {
            l.push('\n');
        }
        lines.insert(at, format!("{key} = {new}\n"));
    }
    let out = lines.concat();
    let mut want: Layer = toml::from_str(text)?;
    change(&mut want);
    ensure!(
        toml::from_str::<Layer>(&out).is_ok_and(|l| l == want),
        "{key} could not be changed in the configuration; edit it by hand"
    );
    Ok(out)
}

fn save(ctx: &Ctx, mode: &str) -> Result<()> {
    let path = ctx.store.config_path();
    let text = if path.exists() {
        fs::read_to_string(&path)?
    } else {
        String::new()
    };
    let new = edit(&text, mode).with_context(|| format!("in {}", path.display()))?;
    write_config(&path, &new)
}

/// Whole or not at all: other processes read it at any time.
pub(crate) fn write_config(path: &Path, text: &str) -> Result<()> {
    // Followed, or a link would be replaced by a file.
    let path = path.canonicalize().unwrap_or(path.to_path_buf());
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("toml.new");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, &path).with_context(|| format!("writing {}", path.display()))
}

/// Turns auto mode on, or off when it is on, and tells the running chats.
/// What to say of it.
pub fn toggle(ctx: &Ctx) -> Result<String> {
    let on = ctx.launch_settings()?.permission_mode.as_deref() != Some(AUTO);
    let mode = if on { AUTO } else { OFF };
    // Before the chats are told: one that starts now reads it (`drive::run`).
    save(ctx, mode)?;
    let mut later = Vec::new();
    let panes = ctx.tmux.panes().unwrap_or_default();
    for n in ctx.store.all()? {
        // pi has no permission mode.
        if n.meta.state != State::Open || n.meta.harness.as_deref() != Some("claude") {
            continue;
        }
        if drive::driven(&n) {
            drive::request(&n.dir, &Request::Mode(mode.into()))?;
            if !Live::load(&n).gated {
                later.push(n.id);
            }
        } else if panes
            .iter()
            .any(|p| p.nitty == Some(n.id) && p.state == "running" && !p.dead)
        {
            later.push(n.id);
        }
    }
    Ok(says(on, &later))
}

fn says(on: bool, later: &[u32]) -> String {
    let what = if on {
        "auto mode is on: git push, sudo and rm -r outside the project still ask"
    } else {
        "auto mode is off: claude asks"
    };
    match later {
        [] => what.into(),
        ids => {
            let ids: Vec<String> = ids.iter().map(u32::to_string).collect();
            format!(
                "{}; at its next start: {}",
                what.split(':').next().unwrap_or(what),
                ids.join(", ")
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::resolve;

    #[test]
    fn only_the_value_changes_and_comments_stay() {
        let text = "# Top.\nharness = \"claude\"  # which\npermission_mode = \"auto\"           # claude decides\n# pi = 1\n[commands]\npi = \"/opt/pi\" # mine\n";
        let off = edit(text, OFF).unwrap();
        assert_eq!(off, text.replace("\"auto\"", "\"default\""));
        assert_eq!(edit(&off, AUTO).unwrap(), text);
        assert_eq!(
            edit("permission_mode='plan'", AUTO).unwrap(),
            "permission_mode=\"auto\""
        );
    }

    #[test]
    fn a_missing_line_goes_after_the_last_key_before_the_tables() {
        assert_eq!(edit("", AUTO).unwrap(), "permission_mode = \"auto\"\n");
        assert_eq!(
            edit("headless = true", AUTO).unwrap(),
            "headless = true\npermission_mode = \"auto\"\n"
        );
        let text =
            "# Top.\nheadless = true\n# permission_mode = \"plan\"\n\n# The programs.\n[commands]\npi = \"pi\"\n";
        assert_eq!(
            edit(text, AUTO).unwrap(),
            text.replace("true\n", "true\npermission_mode = \"auto\"\n")
        );
        assert_eq!(
            edit("# None.\n[budget]\ncut = 0\n", AUTO).unwrap(),
            "# None.\npermission_mode = \"auto\"\n[budget]\ncut = 0\n"
        );
    }

    #[test]
    fn what_cannot_be_changed_safely_is_left_alone() {
        for text in [
            "\"permission_mode\" = \"auto\"\n",
            "permission_mode = \"\"\"auto\"\"\"\n",
            "harness = \n",
        ] {
            assert!(edit(text, OFF).is_err(), "{text}");
        }
    }

    #[test]
    fn off_wins_over_a_global_auto() {
        let layer = |t: &str| toml::from_str::<Layer>(t).unwrap();
        let s = resolve([
            layer("permission_mode = \"auto\""),
            layer(&edit("headless = true\n", OFF).unwrap()),
        ]);
        assert_eq!(name(s.permission_mode.as_deref()), "asks");
        assert_eq!(
            [name(None), name(Some(AUTO)), name(Some("plan"))],
            ["asks", "auto", "plan"]
        );
    }

    #[test]
    fn chats_that_cannot_switch_now_are_named() {
        assert_eq!(
            says(true, &[]),
            "auto mode is on: git push, sudo and rm -r outside the project still ask"
        );
        assert_eq!(says(false, &[3, 7]), "auto mode is off; at its next start: 3, 7");
    }
}
