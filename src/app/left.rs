//! Hides the left pane to a strip and shows it again. Its process keeps
//! running: it writes the status bar and answers the alt+shift keys.

use crate::app::ctx::Ctx;
use crate::store::left_hidden::{is_hidden, set_hidden};
use anyhow::Result;

/// Hides or shows it. Hidden, it cannot keep the keyboard.
pub fn hide(ctx: &Ctx, hidden: bool) -> Result<()> {
    // First: what opens the workspace meanwhile takes the width from it.
    set_hidden(&ctx.store, hidden)?;
    let Some(ws) = ctx.tmux.workspace()? else { return Ok(()) };
    if hidden && ctx.tmux.panes()?.iter().any(|p| p.id == ws.sidebar && p.active) {
        ctx.tmux.select(&ws.main)?;
    }
    ctx.tmux.size_sidebar(&ws.sidebar, hidden)
}

/// Gives the left pane the keyboard, shown.
pub fn select(ctx: &Ctx) -> Result<()> {
    if is_hidden(&ctx.store) {
        hide(ctx, false)?;
    }
    match ctx.tmux.workspace()? {
        Some(ws) => ctx.tmux.select(&ws.sidebar),
        None => Ok(()),
    }
}
