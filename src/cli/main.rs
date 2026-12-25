use anyhow::Result;
use clap::{Parser, Subcommand};
use nanonities::app::create;
use nanonities::app::ctx::Ctx;
use nanonities::app::launch::Opened;
use nanonities::app::run::{self, Closed};
use nanonities::app::shift;
use nanonities::domain::classify::Verdict;
use nanonities::domain::config::Layer;
use nanonities::domain::harness::Harness;
use nanonities::domain::nitty::NittyId;
use nanonities::domain::nitty::{RETURN, State};
use nanonities::store::Store;
use nanonities::store::held;
use nanonities::store::topics::Id;
use nanonities::ui::pane;
use nanonities::ui::sidebar;

/// A tree of short LLM agent sessions: one subject per session. Alone, opens
/// the project's workspace, and creates `.nanonities/` on first run.
#[derive(Parser)]
#[command(name = "n8s", version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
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
        command: Vec<std::ffi::OsString>,
    },
    /// The workspace's sidebar.
    #[command(hide = true)]
    Sidebar,
    /// Whether the next line is still this nitty's subject. The pi hook
    /// calls it; the message is JSON on stdin. Prints `same`, `shift`,
    /// `budget`, or `split` and where the parts go.
    #[command(hide = true)]
    Classify { id: NittyId },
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
    /// past the relay's second limit.
    #[command(hide = true)]
    ClaudeBefore,
    /// Claude's hook after every tool: the relay's request for a handoff.
    #[command(hide = true)]
    ClaudeAfter,
    /// After a session's own file edit: a watched file's edit is not noted
    /// back to it. The tool call is JSON on stdin; the nitty is `N8S_NITTY`.
    #[command(hide = true)]
    Edited,
    /// The popup of `/feedback`, on the draft of a chat or of a new prompt.
    /// With --take, takes the text on stdin as the draft and opens the popup;
    /// pi's own screen calls it.
    #[command(hide = true)]
    Feedback {
        id: Option<NittyId>,
        #[arg(long)]
        take: bool,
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
        split: Option<nanonities::domain::split::Plan>,
    },
    /// What a nitty's pane runs: the harness command after `--`, then a
    /// prompt; without an id, the new prompt, on the other harness with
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
enum ApprovalsCmd {
    /// Each kind, as `cargo test …`; also without a subcommand.
    List,
    /// Takes one out, as it is listed: the chats ask about it again.
    Remove {
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        kind: Vec<String>,
    },
}

#[derive(Subcommand)]
enum TopicCmd {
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

#[derive(serde::Deserialize)]
struct ClassifyIn {
    #[serde(default)]
    lines: Vec<String>,
    /// The session's last reply, for the answer check.
    #[serde(default)]
    reply: String,
    #[serde(default)]
    message: String,
}

fn main() -> Result<()> {
    let cwd = std::env::current_dir()?;
    let Some(command) = Cli::parse().command else {
        let store = Store::find(&cwd).or_else(|_| Store::init(&cwd))?;
        let ctx = Ctx::new(store)?;
        run::start(&ctx)?;
        return ctx.tmux.attach();
    };
    match command {
        Cmd::Init => {
            let store = Store::init(&cwd)?;
            println!("initialised {}", store.dir().display());
        }
        Cmd::New { title, under, seed } => {
            let n = Store::find(&cwd)?.create(under, &title, &seed)?;
            println!("{} {}", n.id, n.title);
        }
        Cmd::List => {
            let ctx = Ctx::new(Store::find(&cwd)?)?;
            let live = ctx.tmux.live()?;
            let mut all = ctx.store.all()?;
            // Tree order: each nitty under its parent.
            all.sort_by_key(|n| [n.ancestors.as_slice(), &[n.id]].concat());
            for n in all {
                let indent = "  ".repeat(n.level() - 1);
                let star = if live.contains_key(&n.id) { "*" } else { " " };
                let ret = if n.state() == State::Open && n.file(RETURN).exists() {
                    "  (return written)"
                } else {
                    ""
                };
                println!("{indent}{}{star}{:>3} {}{ret}", n.state().mark(), n.id, n.title);
            }
        }
        Cmd::Search { words } => {
            use nanonities::domain::search::{self, Field};
            let store = Store::find(&cwd)?;
            let hits = search::search(&store.docs()?, &words.join(" "), search::EXCERPT);
            if hits.is_empty() {
                eprintln!("nothing found");
            }
            let states: std::collections::BTreeMap<NittyId, State> =
                store.all()?.iter().map(|n| (n.id, n.state())).collect();
            for h in hits {
                let state = states.get(&h.id).map_or("", |s| s.name());
                // The title is already on the line.
                let excerpt = if h.field == Field::Title {
                    String::new()
                } else {
                    format!(": {}", h.excerpt)
                };
                println!("{:>3} {state:<8} {}  [{}{excerpt}]", h.id, h.title, h.field.name());
            }
        }
        Cmd::Find { words } => {
            let me = std::env::var("N8S_NITTY").ok().and_then(|v| v.parse().ok());
            let found = nanonities::app::find::run(&Store::find(&cwd)?, me, &words.join(" "))?;
            if found.is_empty() {
                eprintln!("nothing found");
            }
            for f in found {
                let alike = if f.alike { " (similar)" } else { "" };
                println!("{} \"{}\"{alike}: {}", f.id, f.title, f.excerpt);
            }
        }
        Cmd::Open {
            id,
            detached,
            harness,
            llm,
        } => {
            let ctx = Ctx::new(Store::find(&cwd)?)?;
            let cli = Layer {
                harness,
                llm,
                ..Layer::default()
            };
            let (opened, _) = run::open(&ctx, id, cli)?;
            let what = match opened {
                Opened::Started => "started",
                Opened::Resumed => "resumed",
                Opened::Live => "already running",
            };
            println!("nitty {id}: {what}, tmux session {}", ctx.tmux.session);
            if !detached {
                run::show(&ctx, id, true)?;
                ctx.tmux.attach()?;
            }
        }
        Cmd::Close { id, now } => {
            let ctx = Ctx::new(Store::find(&cwd)?)?;
            match run::close(&ctx, id, now)? {
                Closed::Done => println!("nitty {id}: closed with its return"),
                Closed::Busy => println!("nitty {id}: a turn is running; `n8s close --now {id}` cuts it and closes"),
            }
        }
        Cmd::Continue { id, title } => {
            let n = create::continue_from(&Store::find(&cwd)?, id, title.as_deref())?;
            println!("{} {}", n.id, n.title);
        }
        Cmd::Move { id, parent } => {
            nanonities::app::moves::to(&Store::find(&cwd)?, id, parent)?;
            match parent {
                Some(p) => println!("{id} is under {p}"),
                None => println!("{id} is a top-level chat"),
            }
        }
        Cmd::Note { id, text } => {
            nanonities::store::note::queue(&Store::find(&cwd)?.get(id)?, &text.join(" "))?;
            println!("chat {id}: the note goes with the next line written there");
        }
        Cmd::Approvals { cmd } => {
            let store = Store::find(&cwd)?;
            match cmd.unwrap_or(ApprovalsCmd::List) {
                ApprovalsCmd::List => {
                    let all = nanonities::harness::approve::list(&store)?;
                    if all.is_empty() {
                        eprintln!("no kind of command is approved");
                    }
                    all.iter().for_each(|k| println!("{k} …"));
                }
                ApprovalsCmd::Remove { kind } => nanonities::harness::approve::remove(&store, &kind.join(" "))?,
            }
        }
        Cmd::Classify { id } => {
            let ctx = Ctx::new(Store::find(&cwd)?)?;
            let raw = std::io::read_to_string(std::io::stdin())?;
            let input: ClassifyIn = serde_json::from_str(&raw).unwrap_or(ClassifyIn {
                lines: Vec::new(),
                reply: String::new(),
                message: raw,
            });
            let v = shift::judge(&ctx, id, &input.lines, &input.reply, &input.message)?;
            println!(
                "{}",
                match v {
                    Verdict::Same => "same".to_string(),
                    Verdict::Shift => "shift".to_string(),
                    Verdict::Budget => "budget".to_string(),
                    Verdict::Split(plan) => format!("split {plan}"),
                }
            );
        }
        Cmd::ClaudeSubmit => {
            // A hook never stops the prompt by failing: any error lets it through.
            let raw = std::io::read_to_string(std::io::stdin()).unwrap_or_default();
            let out = (|| -> Result<Option<String>> {
                let Some(id) = std::env::var("N8S_NITTY").ok().and_then(|v| v.parse().ok()) else {
                    return Ok(None);
                };
                let from = std::env::var_os("N8S_RETURN")
                    .map(std::path::PathBuf::from)
                    .unwrap_or(cwd.clone());
                let ctx = Ctx::new(Store::find(&from)?)?;
                shift::claude_submit(&ctx, id, &raw)
            })();
            match out {
                Ok(Some(json)) => println!("{json}"),
                Ok(None) => {}
                Err(e) => eprintln!("n8s: {e:#}"),
            }
        }
        Cmd::ClaudeStop => {
            // Never fails the turn.
            // A driver marks the end itself, once no line is queued.
            if std::env::var_os(nanonities::harness::drive::DRIVEN).is_none()
                && let Some(dir) = std::env::var_os("N8S_RETURN")
                    .map(std::path::PathBuf::from)
                    .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            {
                let _ = std::fs::remove_file(dir.join(nanonities::domain::nitty::ASKING));
                let _ = std::fs::write(dir.join(nanonities::domain::nitty::WAITING), "");
            }
        }
        Cmd::ClaudeAsk => {
            // Prints nothing: the decision stays the user's. A driver has the
            // questions of its own chat.
            if std::env::var_os(nanonities::harness::drive::DRIVEN).is_none()
                && let Some(dir) = std::env::var_os("N8S_RETURN")
                    .map(std::path::PathBuf::from)
                    .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            {
                let _ = std::fs::write(dir.join(nanonities::domain::nitty::ASKING), "");
            }
        }
        Cmd::ClaudeGate => {
            // On any error the user is asked, or auto mode would run it.
            let from = std::env::var_os("N8S_RETURN")
                .map(std::path::PathBuf::from)
                .unwrap_or(cwd.clone());
            let raw = std::io::read_to_string(std::io::stdin()).unwrap_or_default();
            if let Some(json) =
                nanonities::harness::approve::gate(&raw, Store::find(&from).ok().as_ref().map(|s| s.root.as_path()))
            {
                println!("{json}");
            }
        }
        Cmd::ClaudeBefore => {
            let raw = std::io::read_to_string(std::io::stdin()).unwrap_or_default();
            if let Some(json) = std::env::var_os("N8S_RETURN")
                .map(std::path::PathBuf::from)
                .and_then(|p| nanonities::app::relay::before_tool(p.parent()?, &raw))
            {
                println!("{json}");
            }
        }
        Cmd::ClaudeAfter => {
            // Never fails the turn: at worst it is not handed over.
            let raw = std::io::read_to_string(std::io::stdin()).unwrap_or_default();
            let out = (|| -> Result<Option<String>> {
                let Some(id) = std::env::var("N8S_NITTY").ok().and_then(|v| v.parse().ok()) else {
                    return Ok(None);
                };
                let from = std::env::var_os("N8S_RETURN")
                    .map(std::path::PathBuf::from)
                    .unwrap_or(cwd.clone());
                nanonities::app::relay::after_tool(&Ctx::new(Store::find(&from)?)?, id, &raw)
            })();
            match out {
                Ok(Some(json)) => println!("{json}"),
                Ok(None) => {}
                Err(e) => eprintln!("n8s: {e:#}"),
            }
        }
        Cmd::Edited => {
            // Never fails the turn: at worst the edit is noted back.
            let raw = std::io::read_to_string(std::io::stdin()).unwrap_or_default();
            let done = (|| -> Result<()> {
                let Some(id) = std::env::var("N8S_NITTY").ok().and_then(|v| v.parse().ok()) else {
                    return Ok(());
                };
                let Some((path, edit)) = nanonities::store::notice::parse_edit(&raw)? else {
                    return Ok(());
                };
                let from = std::env::var_os("N8S_RETURN")
                    .map(std::path::PathBuf::from)
                    .unwrap_or(cwd.clone());
                let store = Store::find(&from)?;
                Ok(nanonities::store::notice::own_edit(
                    &store,
                    &store.get(id)?,
                    &path,
                    &edit,
                )?)
            })();
            if let Err(e) = done {
                eprintln!("n8s: {e:#}");
            }
        }
        Cmd::Feedback { id, take } => {
            let ctx = Ctx::new(Store::find(&cwd)?)?;
            if take {
                let text = std::io::read_to_string(std::io::stdin())?;
                nanonities::app::feedback::taken(&ctx, id, &format!("/feedback {text}"))?;
            } else {
                nanonities::ui::feedback_popup::run(&ctx, id)?;
            }
        }
        Cmd::Timeline => nanonities::ui::timeline::run(&Ctx::new(Store::find(&cwd)?)?)?,
        Cmd::Home => nanonities::ui::home::run(&Ctx::new(Store::find(&cwd)?)?)?,
        Cmd::Drive { id, argv } => {
            let ctx = Ctx::new(Store::find(&cwd)?)?;
            nanonities::harness::drive::run(&ctx.store, id, argv, || Ok(ctx.launch_settings()?.permission_mode))?
        }
        Cmd::Notice { id } => {
            let store = Store::find(&cwd)?;
            let line = std::io::read_to_string(std::io::stdin()).unwrap_or_default();
            held::through(&store, id, &line)?;
            let n = store.get(id)?;
            if let Some(note) = nanonities::store::notice::added(&store, &n)? {
                print!("{note}");
            }
        }
        Cmd::Offer { id, budget, split } => {
            let store = Store::find(&cwd)?;
            let message = std::io::read_to_string(std::io::stdin())?;
            if let Some(plan) = split {
                shift::offer_split(&store, id, &message, &plan)?;
            } else if budget {
                shift::offer_budget(&store, id, &message)?;
            } else {
                shift::offer(&store, id, &message)?;
            }
        }
        Cmd::View => {
            let ctx = Ctx::new(Store::find(&cwd)?)?;
            nanonities::ui::view::run(&ctx.store, ctx.launch_settings()?.join_above)?
        }
        Cmd::Topic { cmd } => {
            let ctx = Ctx::new(Store::find(&cwd)?)?;
            let (all, mut ch) = nanonities::store::topics::load_synced(&ctx.store, ctx.launch_settings()?.join_above)?;
            match cmd {
                TopicCmd::List => {
                    for c in &ch.list {
                        let ids = c.nitties.iter().map(NittyId::to_string).collect::<Vec<_>>().join(" ");
                        println!(
                            "{}  # {}  [{ids}]",
                            c.id,
                            nanonities::store::topics::Topics::title(c, &all)
                        );
                    }
                }
                TopicCmd::Move { nitty, to } => {
                    let to = ch.move_to(nitty, to)?;
                    ch.save(&ctx.store)?;
                    println!("{nitty} is in topic {to}");
                }
                TopicCmd::Rename { topic, title } => {
                    ch.rename(&ctx.store, &topic, &title.join(" "))?;
                }
                TopicCmd::Share { topic, name } => {
                    let id = nanonities::store::topics::share(&ctx.store, topic, &name)?;
                    println!(
                        "topic {topic} is now {id}: {}",
                        nanonities::store::topics::agents_rel(&id).display()
                    );
                }
            }
        }
        Cmd::Lock { name, command } => std::process::exit(nanonities::app::lock::run(&cwd, &name, &command)?),
        Cmd::Sidebar => sidebar::run(&Ctx::new(Store::find(&cwd)?)?)?,
        Cmd::Pane { id, other, argv } => pane::run(&Ctx::new(Store::find(&cwd)?)?, id, other, argv)?,
    }
    Ok(())
}
