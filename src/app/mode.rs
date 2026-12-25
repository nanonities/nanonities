//! alt+m: claude's auto mode on or off, for the whole project (The composer,
//! point 16). It is `permission_mode` in the project's configuration, which
//! each claude session starts with; the running ones are told to switch.
//!
//! In auto mode claude runs commands without asking n8s, so a session goes
//! into it only when it was started with the hook that still has `git push`,
//! `sudo` and `rm -r` outside the project asked (`drive::Live::gated`).

use crate::app::ctx::Ctx;
use crate::domain::config::{AUTO, OFF};
use crate::domain::harness::Harness;
use crate::domain::nitty::NittyId;
use crate::domain::nitty::State;
use crate::harness::drive::{self, Live, Request};
use crate::store::config_file::{set_key, write_config};
use anyhow::{Context, Result};
use std::fs;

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
    let new = format!("\"{mode}\"");
    Ok(set_key(text, KEY, &new, |l| l.permission_mode = Some(mode.into()))?)
}

fn save(ctx: &Ctx, mode: &str) -> Result<()> {
    let path = ctx.store.config_path();
    let text = if path.exists() {
        fs::read_to_string(&path)?
    } else {
        String::new()
    };
    let new = edit(&text, mode).with_context(|| format!("in {}", path.display()))?;
    Ok(write_config(&path, &new)?)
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
        if n.state() != State::Open || n.harness() != Some(Harness::Claude) {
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

fn says(on: bool, later: &[NittyId]) -> String {
    let what = if on {
        "auto mode is on: git push, sudo and rm -r outside the project still ask"
    } else {
        "auto mode is off: claude asks"
    };
    match later {
        [] => what.into(),
        ids => {
            let ids: Vec<String> = ids.iter().map(NittyId::to_string).collect();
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
    use crate::domain::config::{Layer, resolve};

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
        assert_eq!(
            says(false, &[NittyId(3), NittyId(7)]),
            "auto mode is off; at its next start: 3, 7"
        );
    }
}
