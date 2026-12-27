//! What a line of the prompt does: it goes to a chat, opens one, or closes one.

use crate::app::create;
use crate::app::ctx::Ctx;
use crate::app::headless::{CONFIRM, PATIENCE, drives, running, send, stop, takes, wait};
use crate::app::home_pane::{self, HOME, Report, home, in_main, show};
use crate::app::login;
use crate::app::returns;
use crate::app::run::{self, closed};
use crate::app::shift;
use crate::app::target::Target;
use crate::app::tmux::Pane;
use crate::domain::classify::Verdict;
use crate::domain::clock;
use crate::domain::config::Layer;
use crate::domain::entry::Entry;
use crate::domain::nitty::NittyId;
use crate::domain::nitty::{Nitty, State, WAITING};
use crate::domain::slash::{self, Own};
use crate::harness::drive::{Live, driven};
use crate::harness::driver;
use crate::harness::thread;
use crate::harness::usage;
use crate::store::Store;
use crate::store::flow::Flows;
use anyhow::{Context, Result, bail};
use std::fs;

/// The conversation whose close was asked for while a turn ran; the file's time is
/// when.
const ASKED: &str = "close-asked";

/// Whether this chat's close was asked for just before. It counts once.
fn asked(store: &Store, id: NittyId) -> bool {
    let path = store.dir().join(ASKED);
    let soon = fs::metadata(&path)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|e| e < CONFIRM));
    let same = fs::read_to_string(&path).is_ok_and(|s| s.trim() == id.to_string());
    let _ = fs::remove_file(path);
    soon && same
}

/// The one way the user closes a conversation, by any of its chats: `x` in
/// the left pane, Alt+Shift+x and the `✕`s. In the middle of a turn it asks to
/// be called again, from wherever. A closed one only folds, and gives a new
/// prompt. With `headless` off, each chat has its own screen and closes alone.
pub fn ask_close(ctx: &Ctx, id: NittyId) -> Report {
    let act = || -> Result<Report> {
        let all = ctx.store.all()?;
        let state = all
            .iter()
            .find(|n| n.id == id)
            .with_context(|| format!("no nitty {id}"))?
            .state();
        let flows = Flows::new(&all);
        let whole = ctx.launch_settings()?.headless;
        let goes = |n: &&Nitty| n.state() == State::Open && if whole { flows.together(n.id, id) } else { n.id == id };
        let open: Vec<&Nitty> = all.iter().filter(goes).collect();
        let timeline = in_main(ctx)?;
        if open.is_empty() && !(state == State::Closed && timeline) {
            let report = Report::Note(format!("{id} is not open."));
            home_pane::report(ctx, &report)?;
            return Ok(report);
        }
        if !asked(&ctx.store, flows.of(id)) {
            for n in &open {
                if run::busy(ctx, n)? {
                    fs::write(ctx.store.dir().join(ASKED), flows.of(id).to_string())?;
                    let report = Report::Running(n.id);
                    home_pane::report(ctx, &report)?;
                    return Ok(report);
                }
            }
        }
        for n in open {
            run::end(ctx, n.id)?;
        }
        if timeline {
            closed(ctx, id)?;
        }
        Ok(Report::Closed(id))
    };
    act().unwrap_or_else(|e| {
        let report = Report::Note(format!("{e:#}"));
        let _ = home_pane::report(ctx, &report);
        report
    })
}

/// What became of a line.
#[derive(Debug, Clone, PartialEq)]
pub enum Sent {
    /// It went to the chat.
    Here,
    /// A new subject, or several: it waits a second, then opens a chat.
    NewSubject,
    /// Over budget: the chat writes a handoff first.
    Budget,
    /// A new prompt with several subjects: it waits a second, then opens a
    /// chat for each.
    Split,
    /// Not sent: this chat's cache is cold, and it would send so many tokens
    /// again. Continuing is suggested first.
    Cold(NittyId, u64),
    /// It opened this chat.
    New(NittyId),
    /// The chat's harness has its own screen, with the line typed in it.
    Screen(NittyId),
    /// It was a command of n8s: its popup opens.
    Popup,
}

/// Takes the line if it is a command of n8s that has a popup.
pub fn popup(ctx: &Ctx, t: Target, text: &str) -> Result<bool> {
    match slash::own(text) {
        Some((Own::Feedback, _)) => {
            let from = if let Target::Chat(id) = t { Some(id) } else { None };
            crate::app::feedback::taken(ctx, from, text)
        }
        Some((Own::Login, rest)) => login::asked(ctx, t, rest, false).map(|()| true),
        Some((Own::Logout, rest)) => login::asked(ctx, t, rest, true).map(|()| true),
        _ => Ok(false),
    }
}

/// A line of the user, for a chat or for a new one. It is judged here,
/// before any harness has it. `anyway`: also to a large chat whose cache is
/// cold.
pub fn submit(ctx: &Ctx, t: Target, text: &str, anyway: bool) -> Result<Sent> {
    if popup(ctx, t, text)? {
        return Ok(Sent::Popup);
    }
    let id = match t {
        Target::Chat(id) => id,
        Target::New { other } => {
            let harness = match other {
                true => Some(ctx.default_harness()?.other()),
                false => None,
            };
            return Ok(shift::new_prompt(ctx, text, harness, || {})?.map_or(Sent::Split, Sent::New));
        }
    };
    let n = ctx.store.get(id)?;
    if !takes(ctx, &n)? {
        let pane = run::show(ctx, id, true)?;
        ctx.tmux.paste(&pane, text)?;
        return Ok(Sent::Screen(id));
    }
    if n.state() != State::Proposed && driver::command(text).is_none() {
        if shift::waiting(&ctx.store, id) {
            bail!("the line before this one still waits for its new chat");
        }
        let transcript = thread::path_of(&ctx.store.root, &n)
            .and_then(|p| fs::read_to_string(p).ok())
            .unwrap_or_default();
        let entries: Vec<Entry> = thread::timed(&n, &transcript).into_iter().map(|(_, e)| e).collect();
        let lines: Vec<String> = entries
            .iter()
            .filter_map(|e| if let Entry::User(t) = e { Some(t.clone()) } else { None })
            .collect();
        let verdict = shift::judge(ctx, id, &lines, &shift::last_reply(&entries, text), text)?;
        // A new subject leaves the chat by itself; a handoff would be written
        // by the cold session.
        if !anyway
            && matches!(verdict, Verdict::Same | Verdict::Budget)
            && let Some(tokens) = cold(ctx, &n)?
        {
            return Ok(Sent::Cold(id, tokens));
        }
        match verdict {
            Verdict::Same => {}
            Verdict::Shift => {
                shift::offer(&ctx.store, id, text)?;
                return Ok(Sent::NewSubject);
            }
            Verdict::Split(plan) => {
                shift::offer_split(&ctx.store, id, text, &plan)?;
                return Ok(Sent::NewSubject);
            }
            Verdict::Budget => {
                shift::offer_budget(&ctx.store, id, text)?;
                return Ok(Sent::Budget);
            }
        }
    }
    send(ctx, id, text)?;
    Ok(Sent::Here)
}

/// The tokens a line would send again, when that is worth a hint.
fn cold(ctx: &Ctx, n: &Nitty) -> Result<Option<u64>> {
    if in_turn(ctx, n)? {
        return Ok(None);
    }
    let from = ctx.launch_settings()?.budget_cold;
    Ok(usage::of(&ctx.store.root, n).and_then(|u| u.resent(clock::seconds(), from)))
}

fn in_turn(ctx: &Ctx, n: &Nitty) -> Result<bool> {
    Ok(run::busy(ctx, n)? || (driven(n) && Live::load(n).busy))
}

/// Continues chat `id` in a new one that answers `text`: an open one closes
/// first, which writes its return without a model.
pub fn continue_with(ctx: &Ctx, id: NittyId, text: &str) -> Result<Sent> {
    let n = ctx.store.get(id)?;
    if in_turn(ctx, &n)? {
        bail!("{id} is in the middle of a turn");
    }
    match n.state() {
        State::Open => run::end(ctx, id)?,
        _ => returns::write(&ctx.store.root, &n)?,
    }
    let child = create::continue_with(&ctx.store, id, text)?.id;
    shift::start(ctx, &n, child)?;
    run::show(ctx, child, true)?;
    Ok(Sent::New(child))
}

#[derive(Debug, PartialEq)]
pub enum Toggled {
    /// The harness's own screen is in the main area.
    Screen,
    Timeline,
    /// Nothing done: a turn runs, which the change would cut.
    Busy,
    /// `headless` is off: every chat has its harness's screen.
    Off,
}

/// Alt+Shift+r: from the timeline to the harness's own screen of chat `id`,
/// and back. The session ends in one and resumes in the other; one without a
/// driver only goes out of view. A turn is cut only if `now`.
pub fn toggle(ctx: &Ctx, id: Option<NittyId>, now: bool) -> Result<Toggled> {
    let ws = run::workspace(ctx)?;
    if !ctx.launch_settings()?.headless {
        return Ok(Toggled::Off);
    }
    let main = ctx.tmux.panes()?.into_iter().find(|p| p.id == ws.main);
    let busy = |n: &Nitty| !now && !n.file(WAITING).exists();
    if let Some(p) = main.filter(|p| p.role != HOME) {
        let Some(n) = p.nitty.and_then(|id| ctx.store.get(id).ok()) else {
            home(ctx, true)?;
            return Ok(Toggled::Timeline);
        };
        if drives(ctx, &n, &Layer::default())? {
            if running(&p) {
                if busy(&n) {
                    return Ok(Toggled::Busy);
                }
                end_screen(ctx, &p)?;
            }
            show(ctx, Target::Chat(n.id), true)?;
            if ctx.tmux.pane_of(n.id)?.is_some_and(|q| q.id == p.id) {
                ctx.tmux.kill(&p.id)?;
            }
        } else {
            show(ctx, Target::Chat(n.id), true)?;
        }
        return Ok(Toggled::Timeline);
    }
    let Some(id) = id else { return Ok(Toggled::Timeline) };
    let n = ctx.store.get(id)?;
    if driven(&n) {
        if busy(&n) {
            return Ok(Toggled::Busy);
        }
        stop(ctx, &n)?;
    }
    if takes(ctx, &n)? {
        run::open_screen(ctx, id, Layer::default())?;
    }
    run::show(ctx, id, true)?;
    Ok(Toggled::Screen)
}

/// Ends the harness in its own screen, and waits until the pane says so.
fn end_screen(ctx: &Ctx, p: &Pane) -> Result<()> {
    ctx.tmux.end_harness(p)?;
    wait("ending the harness", PATIENCE, || {
        Ok(!ctx.tmux.panes()?.iter().any(|q| q.id == p.id && running(q)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_close_is_confirmed_once_soon_enough_and_for_the_same_chat() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let path = store.dir().join(ASKED);
        let ask = |ago: Duration| {
            fs::write(&path, "7").unwrap();
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(std::time::SystemTime::now() - ago)
                .unwrap();
        };
        assert!(!asked(&store, NittyId(7)));
        ask(Duration::ZERO);
        assert!(asked(&store, NittyId(7)) && !asked(&store, NittyId(7)));
        ask(Duration::ZERO);
        assert!(!asked(&store, NittyId(8)));
        ask(CONFIRM);
        assert!(!asked(&store, NittyId(7)));
    }
}
