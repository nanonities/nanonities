//! Harness adapters: how each agent CLI starts and resumes a session.
//! Flags checked against `pi --help` (pi 1.9.1) and `claude --help`.

pub mod approve;
pub mod codex;
pub mod commands;
pub mod drive;
pub mod drive_claude;
pub mod drive_codex;
pub mod drive_pi;
pub mod driver;
pub mod end;
pub mod hooks;
pub mod thread;
pub mod usage;

use crate::domain::config::codex_model;
use crate::domain::harness::Harness;
use crate::domain::nitty::NittyId;
use crate::domain::nitty::SessionId;
use anyhow::{Result, bail};
use std::path::Path;

/// codex's setting for the text it adds to its own instructions.
pub(crate) const INSTRUCTIONS: &str = "developer_instructions=";

/// The program that runs a harness when the configuration names none.
pub fn default_command(harness: Harness) -> &'static str {
    match harness {
        Harness::Pi => "pi",
        Harness::Claude => "claude",
        Harness::Codex => "codex",
    }
}

/// The model as the harness takes it, or an error for an impossible pair.
/// pi takes any `provider/id`; claude takes Anthropic models only,
/// codex OpenAI's only.
fn model(harness: Harness, llm: &str) -> Result<&str> {
    match harness {
        Harness::Pi => Ok(llm),
        Harness::Claude => match llm.split_once('/') {
            None => Ok(llm),
            Some(("anthropic", id)) => Ok(id),
            Some((provider, _)) => bail!("claude runs Anthropic models only, not `{provider}`"),
        },
        Harness::Codex => match codex_model(llm) {
            Some(id) => Ok(id),
            None => bail!("codex runs OpenAI models only, not `{llm}`"),
        },
    }
}

/// One start or resume of a session.
pub struct Launch<'a> {
    pub program: &'a str,
    pub session: &'a SessionId,
    /// Resume an existing session rather than start it.
    pub resume: bool,
    pub name: &'a str,
    /// Fixed text appended to the system prompt, the same for every nitty
    /// of a kind ([`crate::domain::kind::instructions`]).
    pub protocol: &'a str,
    /// Given to the session as `N8S_NITTY`, for hooks.
    pub nitty: NittyId,
    /// Given to the session as `N8S_RETURN`, for hooks.
    pub return_path: &'a Path,
    pub llm: Option<&'a str>,
    /// claude's `--permission-mode`; pi has none.
    pub permission_mode: Option<&'a str>,
    /// Tools claude does not get (`--disallowedTools`); pi has none.
    pub without: &'a [String],
    /// The first user message: on start, the header and the seed; on
    /// resume, what the user wrote at the pane's prompt, if anything.
    pub first: Option<&'a str>,
}

/// A process to run: given to tmux, not spawned here.
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    /// The program first, then its arguments.
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
}

pub fn command(harness: Harness, l: &Launch) -> Result<Spec> {
    let mut argv = vec![l.program.to_string()];
    let mut add = |args: &[&str]| argv.extend(args.iter().map(|a| a.to_string()));
    match harness {
        Harness::Pi => {
            // pi finds or creates the session by id in the current folder.
            add(&["--session-id", l.session.as_str(), "--name", l.name]);
        }
        Harness::Claude => {
            if l.resume {
                add(&["--resume", l.session.as_str()]);
            } else {
                add(&["--session-id", l.session.as_str(), "--name", l.name]);
            }
            if !l.without.is_empty() {
                // It takes every argument up to the next flag: one follows.
                add(&["--disallowedTools", &l.without.join(",")]);
            }
        }
        // It gives the id itself, so its own screen can only resume; without
        // one, `drive_codex.rs` turns this into its headless start.
        Harness::Codex => add(&["resume", l.session.as_str()]),
    }
    match harness {
        Harness::Pi | Harness::Claude => add(&["--append-system-prompt", l.protocol]),
        // A value of `-c` is TOML, whose one-line string JSON's is too.
        Harness::Codex => add(&["-c", &format!("{INSTRUCTIONS}{}", serde_json::json!(l.protocol))]),
    }
    if let Some(llm) = l.llm {
        add(&["--model", model(harness, llm)?]);
    }
    if let (Harness::Claude, Some(mode)) = (harness, l.permission_mode) {
        add(&["--permission-mode", mode]);
    }
    if let Some(first) = l.first {
        add(&["--", first]);
    }
    let env = vec![
        ("N8S_NITTY".to_string(), l.nitty.to_string()),
        ("N8S_RETURN".to_string(), l.return_path.display().to_string()),
    ];
    Ok(Spec { argv, env })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(c: &Spec) -> Vec<String> {
        assert_eq!(c.argv[0], "x");
        c.argv[1..].to_vec()
    }

    fn launch(resume: bool, llm: Option<&'static str>) -> Launch<'static> {
        Launch {
            program: "x",
            session: Box::leak(Box::new("S".parse().unwrap())),
            resume,
            name: "N",
            protocol: "P",
            nitty: NittyId(7),
            return_path: Path::new("/r.md"),
            llm,
            permission_mode: None,
            without: &[],
            first: if resume { None } else { Some("hi") },
        }
    }

    #[test]
    fn the_session_gets_its_nitty_and_return_path() {
        let c = command(Harness::Pi, &launch(false, None)).unwrap();
        assert_eq!(
            c.env,
            [
                ("N8S_NITTY".to_string(), "7".to_string()),
                ("N8S_RETURN".to_string(), "/r.md".to_string())
            ]
        );
    }

    #[test]
    fn codex_resumes_with_the_instructions_as_a_setting() {
        let l = Launch {
            protocol: "say \"hi\"\nthen stop",
            ..launch(true, Some("openai/gpt-5.5"))
        };
        assert_eq!(
            args(&command(Harness::Codex, &l).unwrap()),
            [
                "resume",
                "S",
                "-c",
                r#"developer_instructions="say \"hi\"\nthen stop""#,
                "--model",
                "gpt-5.5"
            ]
        );
        for no in ["anthropic/claude-opus-5-5", "opus", "xai/grok-4.7"] {
            assert!(command(Harness::Codex, &launch(true, Some(no))).is_err(), "{no}");
        }
    }

    #[test]
    fn pi_starts_and_resumes_by_the_same_id() {
        let start = command(Harness::Pi, &launch(false, Some("openai/gpt-5"))).unwrap();
        assert_eq!(
            args(&start),
            [
                "--session-id",
                "S",
                "--name",
                "N",
                "--append-system-prompt",
                "P",
                "--model",
                "openai/gpt-5",
                "--",
                "hi"
            ]
        );
        let resume = command(Harness::Pi, &launch(true, None)).unwrap();
        assert_eq!(
            args(&resume),
            ["--session-id", "S", "--name", "N", "--append-system-prompt", "P"]
        );
        let with = Launch {
            first: Some("go on"),
            ..launch(true, None)
        };
        assert_eq!(args(&command(Harness::Pi, &with).unwrap()).last().unwrap(), "go on");
    }

    #[test]
    fn claude_resumes_with_resume() {
        let start = command(Harness::Claude, &launch(false, Some("anthropic/opus"))).unwrap();
        assert_eq!(
            args(&start),
            [
                "--session-id",
                "S",
                "--name",
                "N",
                "--append-system-prompt",
                "P",
                "--model",
                "opus",
                "--",
                "hi"
            ]
        );
        let resume = command(Harness::Claude, &launch(true, None)).unwrap();
        assert_eq!(args(&resume), ["--resume", "S", "--append-system-prompt", "P"]);
    }

    #[test]
    fn the_permission_mode_goes_to_claude_only() {
        let with = |h, resume| {
            args(
                &command(
                    h,
                    &Launch {
                        permission_mode: Some("auto"),
                        ..launch(resume, None)
                    },
                )
                .unwrap(),
            )
        };
        assert_eq!(
            with(Harness::Claude, false)[6..],
            ["--permission-mode", "auto", "--", "hi"]
        );
        assert_eq!(with(Harness::Claude, true)[4..], ["--permission-mode", "auto"]);
        assert!(!with(Harness::Pi, false).contains(&"auto".to_string()));
    }

    #[test]
    fn the_tools_left_out_go_to_claude_only_and_before_another_flag() {
        let without = ["Skill".to_string(), "CronList".to_string()];
        let with = |h, resume| {
            args(
                &command(
                    h,
                    &Launch {
                        without: &without,
                        ..launch(resume, None)
                    },
                )
                .unwrap(),
            )
        };
        assert_eq!(
            with(Harness::Claude, false)[4..7],
            ["--disallowedTools", "Skill,CronList", "--append-system-prompt"]
        );
        assert_eq!(
            with(Harness::Claude, true)[2..5],
            ["--disallowedTools", "Skill,CronList", "--append-system-prompt"]
        );
        assert!(!with(Harness::Pi, false).contains(&"--disallowedTools".to_string()));
    }

    #[test]
    fn an_impossible_pair_is_refused() {
        assert!(command(Harness::Claude, &launch(false, Some("openai/gpt-5"))).is_err());
        assert!("grok".parse::<Harness>().is_err());
    }
}
