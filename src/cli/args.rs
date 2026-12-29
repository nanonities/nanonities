//! The command line, as clap reads it.

use crate::domain::harness::Harness;
use crate::domain::nitty::NittyId;
use crate::domain::split::Plan;
use crate::store::topics::Id;
use clap::{Parser, Subcommand};
use std::ffi::OsString;

/// A tree of short LLM agent sessions: one subject per session. Alone, opens
/// the project's workspace, and creates `.nanonities/` on first run.
#[derive(Parser)]
#[command(name = "n8s", version = crate::app::build::version())]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Cmd>,
}

#[derive(Subcommand)]
pub enum Cmd {
    /// Create `.nanonities/` in the current folder.
    Init,
    /// Propose a chat, or with --under a reply to another one.
    New {
        title: String,
        /// The parent's id.
        #[arg(long)]
        under: Option<NittyId>,
        /// The seed; the title when left out.
        #[arg(long, default_value = "")]
        seed: String,
    },
    /// Show the tree; `*` marks a live session.
    List,
    /// Find chats by their title, seed or return: all the words, in any case.
    Search {
        #[arg(required = true)]
        words: Vec<String>,
    },
    /// Find what was said in the other chats: short passages with all the
    /// words, then similar ones. Inside a chat, the nearest chats come first.
    Find {
        #[arg(required = true)]
        words: Vec<String>,
    },
    /// Run by a chat's agent: the user's latest line opens a new subject. n8s
    /// moves it to a chat of its own, unless the user keeps it.
    Shift,
    /// Start or resume a nitty's session, and show it in the workspace.
    Open {
        id: NittyId,
        /// Do not show the workspace.
        #[arg(long)]
        detached: bool,
        #[arg(long)]
        harness: Option<Harness>,
        #[arg(long)]
        llm: Option<String>,
    },
    /// Close a nitty and write its return from the transcript, unless its
    /// session wrote one.
    Close {
        id: NittyId,
        /// Close even in the middle of a turn.
        #[arg(long)]
        now: bool,
    },
    /// Propose a new nitty seeded with a closed nitty's return.
    Continue {
        id: NittyId,
        #[arg(long)]
        title: Option<String>,
    },
    /// Move a chat, with its replies, under another one; without a parent,
    /// to the top level, in the topic it was in. Sessions go on unchanged.
    Move { id: NittyId, parent: Option<NittyId> },
    /// Leave a note for a chat: its session gets it once, after the next
    /// line written there, also when that line reopens or resumes it.
    Note {
        id: NittyId,
        #[arg(required = true)]
        text: Vec<String>,
    },
    /// The kinds of command that no chat asks about any more (alt+g).
    Approvals {
        #[command(subcommand)]
        cmd: Option<ApprovalsCmd>,
    },
    /// The conversations, read-only: one row per nitty; Enter opens its
    /// thread from its transcript.
    View,
    /// The topics: groups of top-level nitties made by similarity.
    Topic {
        #[command(subcommand)]
        cmd: TopicCmd,
    },
    /// Run a command while holding the project's lock of that name; a second
    /// one waits for the first, from any of the project's git worktrees.
    Lock {
        name: String,
        #[arg(last = true, required = true)]
        command: Vec<OsString>,
    },
    /// The workspace's sidebar.
    #[command(hide = true)]
    Sidebar,
    /// Whether the next line is still this nitty's subject. The pi hook
    /// calls it; the message is JSON on stdin. Prints `same`, `shift`,
    /// `budget`, or `split` and where the parts go.
    #[command(hide = true)]
    Classify { id: NittyId },
    /// The background process that says how alike two texts are, for all
    /// projects. It is started when it is needed.
    #[command(hide = true)]
    Similarity,
    /// Claude's UserPromptSubmit hook: the hook's JSON on stdin; prints a
    /// block on a new subject. The nitty is `N8S_NITTY`.
    #[command(hide = true)]
    ClaudeSubmit,
    /// Claude's Stop hook: the turn ended, the session waits for the user.
    #[command(hide = true)]
    ClaudeStop,
    /// Claude's PermissionRequest hook: the session asks the user something.
    #[command(hide = true)]
    ClaudeAsk,
    /// Claude's PreToolUse hook for a shell command: what is always asked is
    /// asked in auto mode too.
    #[command(hide = true)]
    ClaudeGate,
    /// Claude's PreToolUse hook for every tool: refused when the context is
    /// past the relay's second limit, or by the read guard.
    #[command(hide = true)]
    ClaudeBefore,
    /// Claude's hook after every tool: the relay's request for a handoff.
    #[command(hide = true)]
    ClaudeAfter,
    /// After a session's own file edit: a watched file's edit is not noted
    /// back to it. The tool call is JSON on stdin; the nitty is `N8S_NITTY`.
    #[command(hide = true)]
    Edited,
    /// Before a read or a shell command: the reason to refuse a large read or
    /// a dumping command, or nothing. Pi's `tool_call` calls it. JSON on stdin.
    #[command(hide = true)]
    ReadGuard,
    /// The popup of `/feedback`, on the draft of a chat or of a new prompt.
    /// With --take, takes the text on stdin as the draft and opens the popup;
    /// pi's own screen calls it.
    #[command(hide = true)]
    Feedback {
        id: Option<NittyId>,
        #[arg(long)]
        take: bool,
    },
    /// The popup with a harness's own login. With --switch, a yes to go on
    /// there at a usage limit waits for it.
    #[command(hide = true)]
    Login {
        harness: Harness,
        #[arg(long)]
        provider: Option<String>,
        #[arg(long)]
        switch: bool,
        /// Its logout instead.
        #[arg(long, conflicts_with = "switch")]
        out: bool,
        /// pi saves a key instead of signing in with an account.
        #[arg(long)]
        api_key: bool,
    },
    /// Every chat in one scroll, above the main area.
    #[command(hide = true)]
    Timeline,
    /// The timeline with n8s's own input: the main area when `headless` is on.
    #[command(hide = true)]
    Home,
    /// Runs a chat's harness headless: its command after `--`.
    #[command(hide = true)]
    Drive {
        id: NittyId,
        #[arg(last = true)]
        argv: Vec<String>,
    },
    /// Gives a driven chat the lines that wait for a driver of the current
    /// build, restarting its driver when it can.
    #[command(hide = true)]
    Renew { id: NittyId },
    /// What to add after the line about to be sent: what changed in the
    /// shared files since nitty `id` last saw them, and the notes queued for
    /// it. The pi hook calls it with the
    /// line on stdin; prints nothing when there is nothing to add.
    #[command(hide = true)]
    Notice { id: NittyId },
    /// Holds a withheld line for a second, then a child opens unless stayed.
    /// With --budget, the session is first asked for a handoff.
    #[command(hide = true)]
    Offer {
        id: NittyId,
        #[arg(long)]
        budget: bool,
        /// Where the line's parts go, as `classify` printed it.
        #[arg(long, conflicts_with = "budget")]
        split: Option<Plan>,
    },
    /// What a nitty's pane runs: the harness command after `--`, then a
    /// prompt; without an id, the new prompt, on the next harness with
    /// --other.
    #[command(hide = true)]
    Pane {
        id: Option<NittyId>,
        #[arg(long)]
        other: bool,
        #[arg(last = true)]
        argv: Vec<String>,
    },
}

#[derive(Subcommand)]
pub enum ApprovalsCmd {
    /// Each kind, as `cargo test …`; also without a subcommand.
    List,
    /// Takes one out, as it is listed: the chats ask about it again.
    Remove {
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        kind: Vec<String>,
    },
}

#[derive(Subcommand)]
pub enum TopicCmd {
    /// Each topic: its id (a number, or a shared topic's name), its title, its top-level nitties.
    List,
    /// Moves a top-level nitty into another topic, or into a new one.
    Move { nitty: NittyId, to: Option<Id> },
    /// Renames a topic; an empty title goes back to its first nitty's, or
    /// to a shared topic's name. The id stays.
    Rename { topic: Id, title: Vec<String> },
    /// Turns a local topic, by its number, into a shared one: a folder in
    /// git, `nanonities/topics/<name>/`, which every clone sees.
    Share { topic: u32, name: String },
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;
    use clap::error::ErrorKind;

    fn parse(args: &[&str]) -> Result<Option<Cmd>, ErrorKind> {
        let all = std::iter::once(&"n8s").chain(args);
        Cli::try_parse_from(all).map(|c| c.command).map_err(|e| e.kind())
    }

    fn refused(args: &[&str]) -> ErrorKind {
        parse(args).err().unwrap_or_else(|| panic!("{args:?} was taken"))
    }

    #[test]
    fn the_definition_holds() {
        Cli::command().debug_assert();
    }

    #[test]
    fn alone_it_opens_the_workspace() {
        assert!(parse(&[]).unwrap().is_none());
    }

    #[test]
    fn ids_and_harnesses_are_parsed_here() {
        let Ok(Some(Cmd::Open {
            id,
            detached,
            harness,
            llm,
        })) = parse(&["open", "7", "--detached", "--harness", "pi"])
        else {
            panic!("not open");
        };
        assert_eq!(
            (id, detached, harness, llm),
            (NittyId(7), true, Some(Harness::Pi), None)
        );
        assert_eq!(refused(&["open", "seven"]), ErrorKind::ValueValidation);
        assert_eq!(refused(&["open", "7", "--harness", "vim"]), ErrorKind::ValueValidation);
        assert_eq!(refused(&["open"]), ErrorKind::MissingRequiredArgument);
    }

    #[test]
    fn a_move_without_a_parent_goes_to_the_top() {
        assert!(matches!(
            parse(&["move", "7"]),
            Ok(Some(Cmd::Move {
                id: NittyId(7),
                parent: None
            }))
        ));
        assert!(matches!(
            parse(&["move", "7", "3"]),
            Ok(Some(Cmd::Move {
                id: NittyId(7),
                parent: Some(NittyId(3))
            }))
        ));
    }

    #[test]
    fn a_command_to_run_comes_after_two_dashes_with_its_own_options() {
        let Ok(Some(Cmd::Lock { name, command })) = parse(&["lock", "db", "--", "cargo", "test", "--lib"]) else {
            panic!("not lock");
        };
        assert_eq!(name, "db");
        assert_eq!(command, ["cargo", "test", "--lib"]);
        assert_eq!(refused(&["lock", "db"]), ErrorKind::MissingRequiredArgument);
        assert_eq!(refused(&["lock", "db", "cargo"]), ErrorKind::UnknownArgument);
        let Ok(Some(Cmd::Pane { id, other, argv })) = parse(&["pane", "7", "--", "claude", "--resume"]) else {
            panic!("not pane");
        };
        assert_eq!((id, other), (Some(NittyId(7)), false));
        assert_eq!(argv, ["claude", "--resume"]);
    }

    #[test]
    fn a_kind_of_command_is_taken_out_with_its_options() {
        let Ok(Some(Cmd::Approvals {
            cmd: Some(ApprovalsCmd::Remove { kind }),
        })) = parse(&["approvals", "remove", "git", "-C", "x"])
        else {
            panic!("not remove");
        };
        assert_eq!(kind, ["git", "-C", "x"]);
        assert!(matches!(parse(&["approvals"]), Ok(Some(Cmd::Approvals { cmd: None }))));
    }

    #[test]
    fn a_line_over_budget_is_not_split_too() {
        assert!(matches!(
            parse(&["offer", "7", "--budget"]),
            Ok(Some(Cmd::Offer {
                budget: true,
                split: None,
                ..
            }))
        ));
        assert_eq!(
            refused(&["offer", "7", "--budget", "--split", "0|1"]),
            ErrorKind::ArgumentConflict
        );
    }

    /// The names the harnesses' settings and extensions call.
    #[test]
    fn the_hooks_keep_their_names() {
        for name in [
            "claude-submit",
            "claude-stop",
            "claude-ask",
            "claude-gate",
            "claude-before",
            "claude-after",
            "edited",
            "read-guard",
        ] {
            assert!(parse(&[name]).is_ok(), "{name}");
        }
    }
}
