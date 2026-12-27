//! `n8s pane [<id>] [-- <harness command>]`: what every pane of the
//! workspace runs, except the sidebar.
//!
//! With a command, it runs the harness as its child. When the harness ends,
//! or from the start for a nitty without a running session, it shows a
//! prompt: what the user writes there starts, resumes or reopens the
//! session with that message. Without an id it is the new
//! prompt (`compose.rs`).

use crate::app::ctx::Ctx;
use crate::app::launch;
use crate::app::tmux::{KEYS, STATE};
use crate::domain::config::Layer;
use crate::domain::keys::Verb;
use crate::domain::nitty::NittyId;
use crate::domain::nitty::{Nitty, State};
use crate::domain::prompt;
use crate::harness::Spec;
use crate::ui::keys::{Bar, Fresh, asked, pass, tip};
use anyhow::Result;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind, KeyModifiers,
};
use ratatui::crossterm::{execute, terminal};
use std::io::{Write, stdout};
use std::process::Command;

pub fn run(ctx: &Ctx, id: Option<NittyId>, other: bool, argv: Vec<String>) -> Result<()> {
    keep_on_signals();
    let Some(id) = id else {
        return crate::ui::compose::run(ctx, other);
    };
    let me = std::env::var("TMUX_PANE").ok();
    let set_state = |s: &str| {
        if let Some(p) = &me {
            let _ = ctx.tmux.set(p, STATE, s);
        }
    };
    let mut next = (!argv.is_empty()).then(|| Spec { argv, env: Vec::new() });
    let mut first = true;
    loop {
        if let Some(spec) = next.take() {
            set_state("running");
            // On its own screen the bar has the keys that work there.
            if let Some(p) = &me {
                let _ = ctx.tmux.set(p, KEYS, "");
            }
            let status = Command::new(&spec.argv[0])
                .args(&spec.argv[1..])
                .envs(spec.env)
                .status();
            reset_terminal();
            // Left in its own screen: back to the timeline, which goes on.
            if status.as_ref().is_ok_and(|s| s.success())
                && crate::app::headless::drives(ctx, &ctx.store.get(id)?, &Layer::default())?
            {
                set_state("ended");
                if me.is_some() && ctx.tmux.workspace()?.map(|w| w.main) == me {
                    crate::app::home_pane::show(ctx, crate::app::target::Target::Chat(id), true)?;
                }
                return Ok(());
            }
            match status {
                Ok(_) => println!("\r\n\x1b[2m── the session ended ──\x1b[0m"),
                Err(e) => println!("\r\ncould not run {}: {e}", spec.argv[0]),
            }
        } else if first {
            // A fresh pane: the card alone.
            print!("\x1b[2J\x1b[H");
            print!("{}", card(&ctx.store.get(id)?).replace('\n', "\r\n"));
        }
        first = false;
        let n = ctx.store.get(id)?;
        set_state(if n.state() == State::Open { "ended" } else { "card" });
        println!("\r\n\x1b[2m{}\x1b[0m", hint(n.state()));
        let line = prompt(ctx)?;
        match crate::app::feedback::taken(ctx, Some(id), &line) {
            Ok(false) => {}
            Ok(true) => continue,
            Err(e) => {
                println!("\r\n{e:#}");
                continue;
            }
        }
        match launch::prepare(ctx, id, Layer::default(), Some(&line)) {
            Ok((_, spec)) => next = Some(spec),
            Err(e) => println!("\r\n{e:#}"),
        }
    }
}

/// The card of a nitty without a running session.
pub fn card(n: &Nitty) -> String {
    let state = match n.state() {
        State::Proposed => "proposed",
        State::Open => "open, its session is not running",
        State::Closed => "closed",
    };
    // The whole prompt: the cut title is for the sidebar only.
    let mut out = format!("\x1b[1mchat {}\x1b[0m · {state}", n.id);
    if let Some(h) = &n.harness() {
        out.push_str(&format!(" · {h}"));
    }
    out.push_str("\n\n");
    if n.state() != State::Proposed {
        out.push_str(&format!("Prompt:\n{}\n\n", prompt::prompt_of(n)));
    }
    match (n.state(), n.read_return().ok().flatten()) {
        (State::Proposed, _) => out.push_str(&format!("Seed:\n{}\n", n.seed)),
        (State::Closed, Some(ret)) => out.push_str(&format!("Return:\n{ret}\n")),
        (State::Closed, None) => out.push_str("Closed without a return.\n"),
        (State::Open, Some(ret)) => out.push_str(&format!("Return written:\n{ret}\n")),
        (State::Open, None) => {}
    }
    out
}

fn hint(state: State) -> &'static str {
    match state {
        State::Proposed => "Enter starts its session; what you write first is added after the seed.",
        State::Open => "Write to resume the session with that message; Enter alone resumes it.",
        State::Closed => "Write to reopen it with that message; Enter alone reopens it.",
    }
}

/// One line, read in raw mode, so that ctrl+c cannot end the pane.
fn prompt(ctx: &Ctx) -> Result<String> {
    terminal::enable_raw_mode()?;
    let _ = execute!(stdout(), EnableBracketedPaste);
    let mut line = String::new();
    let mut fresh = Fresh::default();
    let _ = fresh.read(ctx);
    let tips = [
        (Verb::Pane, "left pane"),
        (Verb::New, "new"),
        (Verb::Find, "find"),
        (Verb::Close, "close"),
        (Verb::Menu, "all keys"),
    ];
    let tips: Vec<String> = tips.iter().filter_map(|(v, what)| tip(&fresh.keys, *v, what)).collect();
    Bar::default().show(ctx, &tips);
    let result = (|| -> Result<String> {
        draw(&line);
        loop {
            match event::read()? {
                Event::Key(k) if let Some(a) = asked(&fresh.keys, &k, !line.is_empty()) => {
                    // An error must not end the pane.
                    let _ = pass(ctx, a.verb, a.i);
                    let _ = fresh.read(ctx);
                }
                Event::Key(k) if k.kind != KeyEventKind::Release => {
                    crate::store::embedding::preload();
                    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
                    match k.code {
                        KeyCode::Enter => return Ok(line.clone()),
                        KeyCode::Backspace => drop(line.pop()),
                        KeyCode::Esc => line.clear(),
                        KeyCode::Char('u') if ctrl => line.clear(),
                        KeyCode::Char(c) if !ctrl && !k.modifiers.contains(KeyModifiers::ALT) => line.push(c),
                        _ => {}
                    }
                }
                Event::Paste(s) => line.push_str(&s),
                _ => {}
            }
            draw(&line);
        }
    })();
    let _ = execute!(stdout(), DisableBracketedPaste);
    terminal::disable_raw_mode()?;
    println!();
    result
}

/// The prompt and the end of the line that fits.
fn draw(line: &str) {
    let width = terminal::size()
        .map(|(w, _)| w as usize)
        .unwrap_or(80)
        .saturating_sub(3)
        .max(1);
    let shown: String = line.replace('\n', "⏎");
    let count = shown.chars().count();
    let tail: String = shown.chars().skip(count.saturating_sub(width)).collect();
    print!("\r\x1b[K\x1b[1m>\x1b[0m {tail}");
    let _ = stdout().flush();
}

/// Undoes what a harness may have left on: raw mode, a hidden cursor, the
/// alternate screen, bracketed paste, mouse reports, a keyboard protocol.
fn reset_terminal() {
    let _ = terminal::disable_raw_mode();
    print!("\x1b[?25h\x1b[?2004l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[<u");
    let _ = stdout().flush();
}

extern "C" fn ignore(_: libc::c_int) {}

/// ctrl+c and ctrl+\ reach the pane's whole process group: the harness
/// handles them, the pane must not end. A handler, unlike SIG_IGN, is reset
/// for the child when it starts.
fn keep_on_signals() {
    let handler = ignore as extern "C" fn(libc::c_int) as libc::sighandler_t;
    // SAFETY: installs a handler that does nothing.
    unsafe {
        libc::signal(libc::SIGINT, handler);
        libc::signal(libc::SIGQUIT, handler);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::harness::Harness;
    use crate::domain::nitty::Session;
    use crate::store::Store;

    #[test]
    fn a_card_shows_the_seed_or_the_return() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let n = store.create(None, "Topic", "Do the thing.").unwrap();
        let c = card(&n);
        assert!(
            c.contains("chat 1\x1b[0m · proposed") && c.ends_with("Seed:\nDo the thing.\n"),
            "{c}"
        );
        store
            .start(NittyId(1), Session::on(Harness::Pi, "S".parse().unwrap()))
            .unwrap();
        std::fs::write(n.file(crate::domain::nitty::RETURN), "- Decided: x").unwrap();
        let c = card(&store.close(NittyId(1)).unwrap());
        assert!(
            c.contains("chat 1\x1b[0m · closed · pi")
                && c.contains("Prompt:\nDo the thing.")
                && c.ends_with("Return:\n- Decided: x\n"),
            "{c}"
        );
    }
}
