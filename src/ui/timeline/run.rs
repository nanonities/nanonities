//! The loop of the pane.

use super::App;
use super::input::Action;
use super::reader::Reader;
use crate::app::ctx::Ctx;
use crate::app::run;
use crate::domain::nitty::NittyId;
use crate::store::selected::selected_path;
use crate::ui::QUEUED;
use crate::ui::keys::{asked, pass};
use anyhow::Result;
use ratatui::crossterm::event::{self, Event, MouseButton, MouseEventKind};
use ratatui::crossterm::execute;
use std::time::{Duration, Instant};

const REFRESH: Duration = Duration::from_secs(1);
const WHEEL: usize = 3;

pub fn run(ctx: &Ctx) -> Result<()> {
    let mut terminal = ratatui::init();
    let _ = execute!(
        std::io::stdout(),
        event::EnableMouseCapture,
        event::EnableBracketedPaste
    );
    let result = event_loop(ctx, &mut terminal);
    let _ = execute!(
        std::io::stdout(),
        event::DisableMouseCapture,
        event::DisableBracketedPaste
    );
    ratatui::restore();
    result
}

fn event_loop(ctx: &Ctx, terminal: &mut ratatui::DefaultTerminal) -> Result<()> {
    let selected = || {
        std::fs::read_to_string(selected_path(&ctx.store))
            .ok()
            .and_then(|s| s.trim().parse::<NittyId>().ok())
    };
    let mut app = App {
        follow: true,
        ..App::default()
    };
    let mut reader = Reader::default();
    let mut at = selected();
    let mut loaded: Option<Instant> = None;
    loop {
        let now = selected();
        if now != at || loaded.is_none_or(|t| t.elapsed() >= REFRESH) {
            // A failed read shows the last one; the next may succeed.
            let _ = reader.load(ctx, &mut app);
            loaded = Some(Instant::now());
            if now != at
                && let Some(id) = now
            {
                app.go_to(id);
            }
            at = now;
        }
        terminal.draw(|f| app.draw(f))?;
        let mut wait = Duration::from_millis(100);
        // All that is queued, then one draw: the wheel sends many events.
        while event::poll(wait)? {
            wait = QUEUED;
            // tmux may refuse, for a pane that just went away.
            match event::read()? {
                Event::Key(k) if let Some(a) = asked(&ctx.keys().unwrap_or_default(), &k, false) => {
                    let _ = pass(ctx, a.verb, a.i);
                }
                Event::Key(k) => match app.key(k) {
                    Action::None => {}
                    Action::Main => drop(to_main(ctx, |_| Ok(()))),
                    Action::Type(c) => drop(to_main(ctx, |main| ctx.tmux.literal(main, &c.to_string()))),
                },
                Event::Paste(s) => drop(to_main(ctx, |main| ctx.tmux.paste(main, &s))),
                Event::Mouse(m) => match m.kind {
                    MouseEventKind::ScrollUp => app.scroll(-(WHEEL as isize)),
                    MouseEventKind::ScrollDown => app.scroll(WHEEL as isize),
                    MouseEventKind::Down(MouseButton::Left) => {
                        if let Some(id) = app.click(m.row)
                            && run::show(ctx, id, true).is_ok()
                        {
                            // The sidebar will select it: stay where the click was.
                            at = Some(id);
                            let until = Instant::now() + REFRESH * 2;
                            while selected() != at && Instant::now() < until {
                                std::thread::sleep(Duration::from_millis(50));
                            }
                            loaded = None;
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }
}

/// Gives the keyboard to the main area, then `then` with its pane.
fn to_main(ctx: &Ctx, then: impl Fn(&str) -> Result<()>) -> Result<()> {
    if let Some(ws) = ctx.tmux.workspace()? {
        ctx.tmux.select(&ws.main)?;
        then(&ws.main)?;
    }
    Ok(())
}
