//! The pane beside the sidebar that holds the timeline and the prompt: which one
//! is shown, and what n8s says there.

use crate::app::ctx::Ctx;
use crate::app::target::{Target, set_target, target};
use crate::app::tmux::{BUILD, ROLE, build_of};
use crate::domain::nitty::NittyId;
use crate::store::Store;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;

/// The role of the pane with the timeline and n8s's input.
pub const HOME: &str = "home";

/// The last thing the line under the input has to say.
const FILE: &str = "told.json";

/// What the line under the input tells, whichever pane or key asked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Report {
    /// The chat closed: it folds.
    Closed(NittyId),
    /// Its turn runs: asked again within [`CONFIRM`], it is cut.
    Running(NittyId),
    Note(String),
}

impl Report {
    pub fn says(&self) -> String {
        match self {
            Report::Closed(id) => format!("{id} closed"),
            Report::Running(id) => format!("{id}: a turn is running: again to cut it and close"),
            Report::Note(s) => s.clone(),
        }
    }
}

/// Shows it under the input, when the timeline has the right side.
pub fn report(ctx: &Ctx, report: &Report) -> Result<()> {
    if !in_main(ctx)? {
        return Ok(());
    }
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let path = ctx.store.dir().join(FILE);
    let tmp = path.with_extension(format!("{}.new", std::process::id()));
    fs::write(&tmp, serde_json::to_string(&(at.to_string(), report))?)?;
    Ok(fs::rename(&tmp, path)?)
}

/// What was reported last, and a stamp that is new each time.
pub fn last_report(store: &Store) -> Option<(String, Report)> {
    serde_json::from_str(&fs::read_to_string(store.dir().join(FILE)).ok()?).ok()
}

/// Whether the timeline has the right side.
pub fn in_main(ctx: &Ctx) -> Result<bool> {
    let main = ctx.tmux.workspace()?.map(|w| w.main);
    Ok(ctx
        .tmux
        .panes()?
        .iter()
        .any(|p| p.role == HOME && Some(&p.id) == main.as_ref()))
}

/// The chat the input writes to, when the timeline has the right side.
pub fn shown(ctx: &Ctx) -> Result<Option<NittyId>> {
    let home = in_main(ctx)?;
    Ok(match target(&ctx.store) {
        Some(Target::Chat(id)) if home => Some(id),
        _ => None,
    })
}

/// Puts the timeline in the main area. Returns its pane.
pub fn home(ctx: &Ctx, focus: bool) -> Result<String> {
    let pane = match ctx.tmux.panes()?.into_iter().find(|p| p.role == HOME && !p.dead) {
        Some(p) => p.id,
        None => {
            let build = build_of(&ctx.exe()).unwrap_or_default();
            ctx.tmux.launch(
                "timeline",
                &ctx.store.root,
                &[ctx.exe(), HOME.into()],
                &ctx.pane_env(),
                &[(BUILD, &build), (ROLE, HOME)],
            )?
        }
    };
    ctx.tmux.show(&pane, focus)?;
    Ok(pane)
}

/// Shows the timeline with this target, and gives it the keyboard if `focus`.
pub fn show(ctx: &Ctx, t: Target, focus: bool) -> Result<String> {
    set_target(&ctx.store, t)?;
    home(ctx, focus)
}
