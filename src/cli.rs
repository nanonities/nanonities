//! The command line of `n8s`: one function per command. What a command does is in
//! the other layers; here its arguments go in and what came of it is printed.

mod args;
mod hooks;

use self::args::{ApprovalsCmd, Cli, Cmd, TopicCmd};
use crate::app::ctx::{Ctx, this_binary};
use crate::app::launch::Opened;
use crate::app::login::Login;
use crate::app::run::{self, Closed};
use crate::app::{create, feedback, headless, lock, moves, regroup, shift};
use crate::domain::classify::Verdict;
use crate::domain::config::Layer;
use crate::domain::nitty::{NittyId, RETURN, State};
use crate::domain::search::{self, Field};
use crate::domain::split::Plan;
use crate::harness::{approve, drive};
use crate::store::topics::{self, Topics};
use crate::store::{Store, embedding, held, note, notice};
use crate::ui::{feedback_popup, home, login_popup, pane, sidebar, timeline, view};
use anyhow::{Context, Result};
use clap::Parser;
use std::collections::BTreeMap;
use std::path::Path;

/// Runs the command line of this process. The binary `n8s` is only a call to it,
/// in this package and in the package `n8s`.
pub fn main() -> Result<()> {
    let cwd = std::env::current_dir()?;
    let store = || Store::find(&cwd);
    let ctx = || Ctx::new(Store::find(&cwd)?);
    let command = Cli::parse().command;
    embedding::enable(this_binary()?);
    let Some(command) = command else {
        return workspace(&cwd);
    };
    match command {
        Cmd::Init => init(&cwd)?,
        Cmd::New { title, under, seed } => new(&store()?, under, &title, &seed)?,
        Cmd::List => list(&ctx()?)?,
        Cmd::Search { words } => search(&store()?, &words.join(" "))?,
        Cmd::Find { words } => find(&store()?, &words.join(" "))?,
        Cmd::Shift => shift_line(&cwd)?,
        Cmd::Open {
            id,
            detached,
            harness,
            llm,
        } => {
            let cli = Layer {
                harness,
                llm,
                ..Layer::default()
            };
            open(&ctx()?, id, cli, detached)?;
        }
        Cmd::Close { id, now } => close(&ctx()?, id, now)?,
        Cmd::Continue { id, title } => continue_from(&store()?, id, title.as_deref())?,
        Cmd::Move { id, parent } => move_to(&store()?, id, parent)?,
        Cmd::Note { id, text } => leave_note(&store()?, id, &text.join(" "))?,
        Cmd::Approvals { cmd } => approvals(&store()?, cmd.unwrap_or(ApprovalsCmd::List))?,
        Cmd::View => {
            let ctx = ctx()?;
            view::run(&ctx.store, ctx.launch_settings()?.join_above)?;
        }
        Cmd::Topic { cmd } => topic(&ctx()?, cmd)?,
        Cmd::Lock { name, command } => std::process::exit(lock::run(&cwd, &name, &command)?),
        Cmd::Sidebar => sidebar::run(&ctx()?)?,
        Cmd::Classify { id } => classify(&ctx()?, id)?,
        Cmd::Login {
            harness,
            provider,
            switch,
            out,
            api_key,
        } => {
            let ctx = ctx()?;
            let mut login = Login::at(&ctx, harness, provider)?;
            login.api_key = api_key;
            login_popup::run(&ctx, login, switch, out)?
        }
        Cmd::Feedback { id, take } => write_feedback(&ctx()?, id, take)?,
        Cmd::Timeline => timeline::run(&ctx()?)?,
        Cmd::Home => home::run(&ctx()?)?,
        Cmd::Drive { id, argv } => {
            let ctx = ctx()?;
            let mode = || Ok(ctx.launch_settings()?.permission_mode);
            drive::run(&ctx.store, id, argv, crate::app::build::running(), mode)?;
        }
        Cmd::Renew { id } => headless::renew(&ctx()?, id)?,
        Cmd::Notice { id } => print_notice(&store()?, id)?,
        Cmd::Offer { id, budget, split } => offer(&store()?, id, budget, split)?,
        Cmd::Pane { id, other, argv } => pane::run(&ctx()?, id, other, argv)?,
        Cmd::Similarity => embedding::server::run()?,
        Cmd::ClaudeSubmit => hooks::submit(&cwd),
        Cmd::ClaudeStop => hooks::stop(),
        Cmd::ClaudeAsk => hooks::ask(),
        Cmd::ClaudeGate => hooks::gate(&cwd),
        Cmd::ClaudeBefore => hooks::before_tool(),
        Cmd::ClaudeAfter => hooks::after_tool(&cwd),
        Cmd::Edited => hooks::edited(&cwd),
        Cmd::ReadGuard => hooks::read_guard(),
    }
    Ok(())
}

/// `n8s` alone.
fn workspace(cwd: &Path) -> Result<()> {
    let store = Store::find(cwd).or_else(|_| Store::init(cwd))?;
    let ctx = Ctx::new(store)?;
    embedding::preload();
    run::start(&ctx)?;
    ctx.tmux.attach()
}

/// What it prints, also as an error, is for the agent that ran it.
fn shift_line(cwd: &Path) -> Result<()> {
    let id = hooks::chat().context("`n8s shift` is for the agent of a chat, in its session")?;
    shift::by_agent(&hooks::store(cwd)?, id)?;
    println!("n8s moves this line to a chat of its own. End your turn now, without answering it.");
    Ok(())
}

fn init(cwd: &Path) -> Result<()> {
    let store = Store::init(cwd)?;
    println!("initialised {}", store.dir().display());
    Ok(())
}

fn new(store: &Store, under: Option<NittyId>, title: &str, seed: &str) -> Result<()> {
    let n = store.create(under, title, seed)?;
    println!("{} {}", n.id, n.title);
    Ok(())
}

fn list(ctx: &Ctx) -> Result<()> {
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
    Ok(())
}

fn search(store: &Store, words: &str) -> Result<()> {
    let hits = search::search(
        &crate::app::conversation::docs_with_said(store)?,
        words,
        search::EXCERPT,
    );
    if hits.is_empty() {
        eprintln!("nothing found");
    }
    let states: BTreeMap<NittyId, State> = store.all()?.iter().map(|n| (n.id, n.state())).collect();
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
    Ok(())
}

fn find(store: &Store, words: &str) -> Result<()> {
    let me = hooks::chat();
    let found = crate::app::find::run(store, me, words)?;
    if found.is_empty() {
        eprintln!("nothing found");
    }
    for f in found {
        let alike = if f.alike { " (similar)" } else { "" };
        println!("{} \"{}\"{alike}: {}", f.id, f.title, f.excerpt);
    }
    Ok(())
}

fn open(ctx: &Ctx, id: NittyId, cli: Layer, detached: bool) -> Result<()> {
    let (opened, _) = run::open(ctx, id, cli)?;
    let what = match opened {
        Opened::Started => "started",
        Opened::Resumed => "resumed",
        Opened::Live => "already running",
    };
    println!("nitty {id}: {what}, tmux session {}", ctx.tmux.session);
    if !detached {
        run::show(ctx, id, true)?;
        ctx.tmux.attach()?;
    }
    Ok(())
}

fn close(ctx: &Ctx, id: NittyId, now: bool) -> Result<()> {
    match run::close(ctx, id, now)? {
        Closed::Done => println!("nitty {id}: closed with its return"),
        Closed::Busy => println!("nitty {id}: a turn is running; `n8s close --now {id}` cuts it and closes"),
    }
    Ok(())
}

fn continue_from(store: &Store, id: NittyId, title: Option<&str>) -> Result<()> {
    let n = create::continue_from(store, id, title)?;
    println!("{} {}", n.id, n.title);
    Ok(())
}

fn move_to(store: &Store, id: NittyId, parent: Option<NittyId>) -> Result<()> {
    moves::move_to(store, id, parent)?;
    match parent {
        Some(p) => println!("{id} is under {p}"),
        None => println!("{id} is a top-level chat"),
    }
    Ok(())
}

fn leave_note(store: &Store, id: NittyId, text: &str) -> Result<()> {
    note::queue(&store.get(id)?, text)?;
    println!("chat {id}: the note goes with the next line written there");
    Ok(())
}

fn approvals(store: &Store, cmd: ApprovalsCmd) -> Result<()> {
    match cmd {
        ApprovalsCmd::List => {
            let all = approve::list(store)?;
            if all.is_empty() {
                eprintln!("no kind of command is approved");
            }
            all.iter().for_each(|k| println!("{k} …"));
        }
        ApprovalsCmd::Remove { kind } => approve::remove(store, &kind.join(" "))?,
    }
    Ok(())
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

fn classify(ctx: &Ctx, id: NittyId) -> Result<()> {
    let raw = std::io::read_to_string(std::io::stdin())?;
    let input: ClassifyIn = serde_json::from_str(&raw).unwrap_or(ClassifyIn {
        lines: Vec::new(),
        reply: String::new(),
        message: raw,
    });
    let v = shift::judge(ctx, id, &input.lines, &input.reply, &input.message)?;
    println!(
        "{}",
        match v {
            Verdict::Same => "same".to_string(),
            Verdict::Shift => "shift".to_string(),
            Verdict::Budget => "budget".to_string(),
            Verdict::Split(plan) => format!("split {plan}"),
        }
    );
    Ok(())
}

fn write_feedback(ctx: &Ctx, id: Option<NittyId>, take: bool) -> Result<()> {
    if take {
        let text = std::io::read_to_string(std::io::stdin())?;
        feedback::taken(ctx, id, &format!("/feedback {text}"))?;
    } else {
        feedback_popup::run(ctx, id)?;
    }
    Ok(())
}

fn print_notice(store: &Store, id: NittyId) -> Result<()> {
    let line = std::io::read_to_string(std::io::stdin()).unwrap_or_default();
    held::through(store, id, &line)?;
    let n = store.get(id)?;
    if let Some(note) = notice::added(store, &n)? {
        print!("{note}");
    }
    Ok(())
}

fn offer(store: &Store, id: NittyId, budget: bool, split: Option<Plan>) -> Result<()> {
    let message = std::io::read_to_string(std::io::stdin())?;
    if let Some(plan) = split {
        shift::offer_split(store, id, &message, &plan)?;
    } else if budget {
        shift::offer_budget(store, id, &message)?;
    } else {
        shift::offer(store, id, &message)?;
    }
    Ok(())
}

fn topic(ctx: &Ctx, cmd: TopicCmd) -> Result<()> {
    let (all, mut ch) = topics::load_synced(&ctx.store, ctx.launch_settings()?.join_above)?;
    match cmd {
        TopicCmd::List => {
            for c in &ch.list {
                let ids = c.nitties.iter().map(NittyId::to_string).collect::<Vec<_>>().join(" ");
                println!("{}  # {}  [{ids}]", c.id, Topics::title(c, &all));
            }
        }
        TopicCmd::Move { nitty, to } => {
            let to = ch.move_to(nitty, to)?;
            ch.save(&ctx.store)?;
            regroup::pin(&ctx.store, nitty)?;
            println!("{nitty} is in topic {to}");
        }
        TopicCmd::Rename { topic, title } => {
            ch.rename(&ctx.store, &topic, &title.join(" "))?;
        }
        TopicCmd::Share { topic, name } => {
            let id = topics::share(&ctx.store, topic, &name)?;
            println!("topic {topic} is now {id}: {}", topics::agents_rel(&id).display());
        }
    }
    Ok(())
}
