//! The command that starts or resumes a chat's session, and the window it runs in.

use crate::app::create;
use crate::app::ctx::Ctx;
use crate::domain::config::Layer;
use crate::domain::harness::Harness;
use crate::domain::nitty::Lifecycle;
use crate::domain::nitty::NittyId;
use crate::domain::nitty::Session;
use crate::domain::nitty::{ASKING, Nitty, RESUMED, RETURN, State, WAITING};
use crate::harness::hooks;
use crate::harness::{self, Launch, Spec};
use anyhow::Result;
use std::fs;

#[derive(Debug, PartialEq)]
pub enum Opened {
    /// A proposal's session was started.
    Started,
    /// An ended or closed session was resumed.
    Resumed,
    /// It was already running.
    Live,
}

/// The harness command for a nitty's next run, and its state moved on: a
/// proposal starts, a closed nitty reopens. `message`, if any, is sent as
/// the user's first message: after the header and the seed on start, alone
/// on resume.
pub fn prepare(ctx: &Ctx, id: NittyId, cli: Layer, message: Option<&str>) -> Result<(Opened, Spec)> {
    let n = ctx.store.get(id)?;
    let settings = ctx.settings(&n, cli)?;
    let h = settings.harness;
    let program = settings
        .command
        .clone()
        .unwrap_or_else(|| crate::harness::default_command(h).to_string());
    let message = message.map(str::trim).filter(|m| !m.is_empty());
    let (resume, session, first) = match &n.lifecycle {
        Lifecycle::Proposed(_) => {
            // A new top-level nitty joins its topic now, so the first
            // message can point to the topic's file.
            if n.ancestors.is_empty() {
                crate::store::topics::sync(
                    &ctx.store,
                    &ctx.store.all()?,
                    settings.join_above,
                    crate::store::embedding::FOR_A_LINE,
                )
                .ok();
            }
            let mut first = create::first_message(&ctx.store, &n);
            if let Some(m) = message {
                first = format!("{first}\n\n{m}");
            }
            let session = Session {
                id: uuid::Uuid::new_v4().into(),
                harness: h,
                llm: settings.llm.clone(),
            };
            (false, session, Some(first))
        }
        // A resume message carries the notice: what changed in the shared
        // files since the session last saw them, closed time included.
        // Without a message it stays for the next line, as queued notes do:
        // the hook, which this message passes too, adds those.
        Lifecycle::Open(session) | Lifecycle::Closed(session) => {
            let first = match message {
                Some(m) => Some(match crate::store::notice::take(&ctx.store, &n)? {
                    Some(note) => format!("{m}\n\n{note}"),
                    None => m.to_string(),
                }),
                None => None,
            };
            (true, session.clone(), first)
        }
    };
    // A question of the last process went with it.
    let _ = fs::remove_file(n.file(ASKING));
    if message.is_some() {
        ctx.store.wrote(&n)?;
    } else if resume {
        // Resumed with nothing to do: it waits for the user.
        fs::write(n.file(WAITING), RESUMED)?;
    }
    let name = format!("n8s {}: {}", n.id, n.title);
    let return_path = n.file(RETURN);
    let mut spec = harness::command(
        h,
        &Launch {
            program: &program,
            session: &session.id,
            resume,
            name: &name,
            protocol: crate::domain::kind::instructions(&n.kind, crate::app::ctx::enabled(ctx)),
            nitty: n.id,
            return_path: &return_path,
            llm: settings.llm.as_deref(),
            permission_mode: settings.permission_mode.as_deref(),
            without: &settings.without,
            first: first.as_deref(),
        },
    )?;
    spec.env.push(("N8S_EXE".to_string(), ctx.exe()));
    if h == Harness::Pi {
        let ext = hooks::install_extension(&ctx.store)?;
        let at = spec.argv.iter().position(|a| a == "--").unwrap_or(spec.argv.len());
        spec.argv.insert(at, ext.display().to_string());
        spec.argv.insert(at, "-e".to_string());
    }
    if h == Harness::Claude {
        let file = hooks::install_claude_settings(&ctx.store, &ctx.exe, settings.connectors)?;
        let at = spec.argv.iter().position(|a| a == "--").unwrap_or(spec.argv.len());
        spec.argv.insert(at, file.display().to_string());
        spec.argv.insert(at, "--settings".to_string());
    }
    let opened = match n.state() {
        State::Proposed => {
            let n = ctx.store.start(id, session)?;
            crate::store::notice::snapshot(&ctx.store, &n)?;
            Opened::Started
        }
        State::Closed => {
            ctx.store.reopen(id)?;
            Opened::Resumed
        }
        State::Open => Opened::Resumed,
    };
    Ok((opened, spec))
}

/// The hidden window's name: the id and the start of the title.
pub(crate) fn window_name(n: &Nitty) -> String {
    let title: String = n.title.chars().take(20).collect();
    format!("{} {title}", n.id)
}
