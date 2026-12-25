//! Harness adapters: how each agent CLI starts and resumes a session.
//! Flags checked against `pi --help` (pi 1.9.1) and `claude --help`.

use anyhow::{Result, bail};
use std::path::Path;

/// The fixed instructions appended to every session's system prompt. The
/// same text for every nitty, so the prefix can be cached across nitties.

/// How the prompt n8s typed on close used to start, before it collected the
/// return itself. The timeline still finds it in older transcripts.
pub const CLOSING_PREFIX: &str = "Close this nitty:";

/// How the budget prompt starts. The subject shift never cuts it.
pub const HANDOFF_PREFIX: &str = "Hand this nitty off:";

/// What n8s types into a session whose context is over budget. Not a
/// return: a handoff is for whoever goes on, not for a finished chat.
pub fn handoff_prompt(handoff_path: &Path) -> String {
    format!(
        "{HANDOFF_PREFIX} its context is over budget. Write a handoff to {}, at most 30 lines, for a reader who never saw this session: the files changed, what failed, what to do next, and the decisions made. Then stop: the work goes on in a new nitty.",
        handoff_path.display()
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Harness {
    Pi,
    Claude,
}

impl Harness {
    pub fn parse(name: &str) -> Result<Harness> {
        match name {
            "pi" => Ok(Harness::Pi),
            "claude" => Ok(Harness::Claude),
            "grok" | "cursor" => bail!("no adapter for harness `{name}` yet"),
            _ => bail!("unknown harness `{name}`; known: pi, claude"),
        }
    }

    pub fn default_command(self) -> &'static str {
        match self {
            Harness::Pi => "pi",
            Harness::Claude => "claude",
        }
    }

    /// The model as the harness takes it, or an error for an impossible pair.
    /// pi takes any `provider/id`; claude takes Anthropic models only.
    pub fn model(self, llm: &str) -> Result<String> {
        match self {
            Harness::Pi => Ok(llm.to_string()),
            Harness::Claude => match llm.split_once('/') {
                None => Ok(llm.to_string()),
                Some(("anthropic", id)) => Ok(id.to_string()),
                Some((provider, _)) => bail!("claude runs Anthropic models only, not `{provider}`"),
            },
        }
    }
}

/// One start or resume of a session.
pub struct Launch<'a> {
    pub program: &'a str,
    pub session: &'a str,
    /// Resume an existing session rather than start it.
    pub resume: bool,
    pub name: &'a str,
    /// Fixed text appended to the system prompt, the same for every nitty
    /// of a kind ([`crate::kind::instructions`]).
    pub protocol: &'a str,
    /// Given to the session as `N8S_NITTY`, for hooks.
    pub nitty: u32,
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
            add(&["--session-id", l.session, "--name", l.name]);
        }
        Harness::Claude => {
            if l.resume {
                add(&["--resume", l.session]);
            } else {
                add(&["--session-id", l.session, "--name", l.name]);
            }
            if !l.without.is_empty() {
                // It takes every argument up to the next flag: one follows.
                add(&["--disallowedTools", &l.without.join(",")]);
            }
        }
    }
    add(&["--append-system-prompt", l.protocol]);
    if let Some(llm) = l.llm {
        add(&["--model", &harness.model(llm)?]);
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
            session: "S",
            resume,
            name: "N",
            protocol: "P",
            nitty: 7,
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
        assert!(Harness::parse("grok").is_err());
    }
}
