//! Does what the input asked for.

use super::input::Action;
use super::{App, Place, went};
use crate::app::create;
use crate::app::ctx::Ctx;
use crate::app::home_pane::{self, Report};
use crate::app::rows::Item;
use crate::app::run;
use crate::app::submit;
use crate::app::target;
use crate::domain::keys::{Keys, Verb};
use crate::domain::nitty::NittyId;
use crate::store::topics::{Id, Topics};
use anyhow::Result;
use std::time::Instant;

pub(super) fn ids_of(ids: &[NittyId]) -> String {
    ids.iter().map(NittyId::to_string).collect::<Vec<_>>().join(", ")
}

fn load_topics(ctx: &Ctx) -> Result<(Vec<crate::domain::nitty::Nitty>, Topics)> {
    let above = ctx
        .launch_settings()
        .map_or(crate::domain::config::ShiftCfg::JOIN_ABOVE, |s| s.join_above);
    Ok(crate::store::topics::load_synced(&ctx.store, above)?)
}

/// The topic typed: its number or shared name, else the first whose title holds the text,
/// ignoring case.
pub fn find_topic(topics: &Topics, all: &[crate::domain::nitty::Nitty], text: &str) -> Option<Id> {
    if let Some(c) = text.parse().ok().and_then(|id| topics.get(&id)) {
        return Some(c.id.clone());
    }
    let text = text.to_lowercase();
    let holds = |c: &&crate::store::topics::Topic| Topics::title(c, all).to_lowercase();
    let exact = topics.list.iter().find(|c| holds(c) == text);
    exact
        .or_else(|| topics.list.iter().find(|c| holds(c).contains(&text)))
        .map(|c| c.id.clone())
}

/// What the right side shows now.
pub(super) fn place(ctx: &Ctx) -> Result<Option<Place>> {
    if home_pane::in_main(ctx)? {
        return Ok(target::target(&ctx.store).map(|t| match t {
            target::Target::Chat(id) => Place::Chat(id),
            target::Target::New { other } => Place::New { other },
        }));
    }
    let main = ctx.tmux.workspace()?.map(|w| w.main);
    let pane = ctx.tmux.panes()?.into_iter().find(|p| Some(&p.id) == main.as_ref());
    Ok(pane.map(|p| p.nitty.map_or(Place::New { other: false }, Place::Chat)))
}

/// Gives the right side the keyboard.
pub(super) fn select_main(ctx: &Ctx) -> Result<()> {
    match ctx.tmux.workspace()? {
        Some(ws) => ctx.tmux.select(&ws.main),
        None => Ok(()),
    }
}

/// The key that keeps a line in its chat, whichever pane has the screen.
pub(super) fn stay_key(keys: &Keys) -> String {
    keys.on_screen("stay").unwrap_or_else(|| keys.label(Verb::Stay))
}

/// Does what a key asked for.
pub(super) fn perform(ctx: &Ctx, app: &mut App, action: Action, rows: &[Item]) -> Result<()> {
    match action {
        Action::None => {}
        // First the time: the timeline reads it once it sees the choice. The
        // arrows only step, as alt+↑/↓ there, and leave no time.
        Action::Show(id) => {
            ctx.store.opened(id)?;
            run::show(ctx, id, true)?;
        }
        Action::Preview(id) => drop(run::show(ctx, id, false)?),
        Action::Sign(verb, i) => {
            if home_pane::in_main(ctx)?
                && let Some(ws) = ctx.tmux.workspace()?
            {
                ctx.tmux.sign(&ws.main, verb, i)?;
            } else {
                app.status = "Only in the timeline; this chat has its own screen.".into();
            }
        }
        Action::Pane => select_main(ctx)?,
        Action::Leave => {
            // A second esc, pressed to be sure, would interrupt the turn there.
            ctx.tmux.hold_esc()?;
            let Some((to, cursor)) = app.origin.filter(|o| place(ctx).ok().flatten() != Some(o.0)) else {
                return select_main(ctx);
            };
            match to {
                Place::Chat(id) => drop(run::show(ctx, id, true)?),
                Place::New { other } if ctx.launch_settings()?.headless => {
                    home_pane::show(ctx, target::Target::New { other }, true)?;
                }
                Place::New { .. } => run::compose(ctx, false)?,
            }
            app.cursor = cursor;
        }
        Action::Menu => {
            // It has the answers, and more room.
            if home_pane::in_main(ctx)?
                && let Some(ws) = ctx.tmux.workspace()?
            {
                app.menu = None;
                ctx.tmux.select(&ws.main)?;
                ctx.tmux.sign(&ws.main, Verb::Menu, 0)?;
            }
        }
        Action::Compose { other } => {
            // Esc there goes back to the selected chat: the one shown now,
            // which the last reread may not have seen yet.
            if let Some(ws) = ctx.tmux.workspace()?
                && let Some(id) = ctx
                    .tmux
                    .panes()?
                    .into_iter()
                    .find(|p| p.id == ws.main)
                    .and_then(|p| p.nitty)
            {
                app.cursor = Some(id);
            }
            run::compose(ctx, other)?;
        }
        Action::Move { id, to } => {
            let (all, mut topics) = load_topics(ctx)?;
            let named = if to.is_empty() {
                None
            } else {
                let Some(c) = find_topic(&topics, &all, &to) else {
                    app.status = format!("no topic like \"{to}\"");
                    return Ok(());
                };
                Some(c)
            };
            let now = topics.move_to(id, named)?;
            topics.save(&ctx.store)?;
            if let Some(c) = topics.get(&now) {
                app.status = went(id, &Topics::title(c, &all));
            }
        }
        Action::MoveUnder { id, parent } => {
            crate::app::moves::move_to(&ctx.store, id, parent)?;
            app.status = match parent {
                Some(p) => format!("{id} → under {p}"),
                None => format!("{id} → top level"),
            };
        }
        Action::Rename { topic, title } => {
            let (_, mut topics) = load_topics(ctx)?;
            topics.rename(&ctx.store, &topic, &title)?;
        }
        Action::Map => {
            app.map = crate::ui::band::toggle_map(&ctx.store)?;
            app.status = if app.map && !home_pane::in_main(ctx)? {
                "The map is on; it shows above the timeline only.".into()
            } else {
                String::new()
            };
        }
        Action::Stats => {
            let open = crate::ui::band::toggle_stats(&ctx.store)?;
            app.status = if open && !home_pane::in_main(ctx)? {
                "The statistics are open; they show above the timeline only.".into()
            } else {
                String::new()
            };
        }
        Action::Search(text) => app.start_search(ctx.store.docs()?, &text, rows),
        Action::SearchSaid => app.found_said(&crate::app::conversation::docs_with_said(&ctx.store)?),
        Action::Close(id) => {
            let report = submit::ask_close(ctx, id);
            let flow = |id| rows.iter().find(|r| r.id == id).map(|r| r.flow);
            if matches!(report, Report::Closed(_))
                && let Some((Place::Chat(from), _)) = app.origin
                && flow(from) == flow(id)
            {
                app.origin = None;
            }
            app.status = report.says();
        }
        Action::Continue(id) => {
            let n = create::continue_from(&ctx.store, id, None)?;
            app.cursor = Some(n.id);
            run::show(ctx, n.id, true)?;
        }
        Action::Screen { id, now } => {
            use crate::app::submit::Toggled;
            // One that a filter found is not shown yet.
            if let Some(id) = id
                && place(ctx)? != Some(Place::Chat(id))
            {
                run::show(ctx, id, false)?;
            }
            app.status = match crate::app::submit::toggle(ctx, id, now)? {
                Toggled::Busy => {
                    app.pending_r = Some(Instant::now());
                    format!("A turn is running; {} again cuts it.", app.keys.label(Verb::Screen))
                }
                Toggled::Off => "`headless` is off: each chat has its own screen.".into(),
                Toggled::Screen => {
                    let key = app.keys.on_screen("screen");
                    let key = key.unwrap_or_else(|| app.keys.label(Verb::Screen));
                    format!("Its own screen; {key} goes back.")
                }
                Toggled::Timeline => String::new(),
            };
        }
        Action::Detach => ctx.tmux.detach()?,
        Action::KeepHere(id) => {
            // The chat that takes the line now: the last reread may be older.
            // The line may be another's of its conversation.
            let id = home_pane::shown(ctx)?.or(id);
            let flow = |id: NittyId| rows.iter().find(|r| r.id == id).map(|r| r.flow);
            let waiting = crate::app::shift::waiting_ids(&ctx.store)?;
            let one = |want: &dyn Fn(NittyId) -> bool| waiting.iter().map(|w| w.0).find(|w| want(*w));
            let id = id.map(|id| one(&|w| w == id).or(one(&|w| flow(w) == flow(id))).unwrap_or(id));
            if let Some(one) = crate::app::shift::keep_new(ctx)? {
                app.status = format!("{one}: one chat for the whole prompt.");
            } else if let Some(id) = id
                && crate::app::shift::keep_here(ctx, id)?
            {
                app.status = format!("{id}: staying in this session.");
            }
        }
    }
    Ok(())
}
