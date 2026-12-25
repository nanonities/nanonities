//! The loop of the pane: reads, draws, and does what the input asks for.

use super::Home;
use super::input::Act;
use crate::app::ctx::Ctx;
use crate::app::home_pane;
use crate::app::mode;
use crate::app::monitor;
use crate::app::run;
use crate::app::submit::{self, Sent};
use crate::app::target::{self, Target};
use crate::domain::nitty::NittyId;
use crate::harness::approve;
use crate::harness::drive::{self, Request};
use crate::store::Store;
use crate::ui::band;
use crate::ui::compose::{self, Editor};
use crate::ui::timeline::Reader;
use anyhow::Result;
use ratatui::crossterm::event::{self, Event};
use ratatui::crossterm::execute;
use std::fs;
use std::sync::mpsc::{self, Receiver};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const REFRESH: Duration = Duration::from_secs(1);
pub(super) const TICK: Duration = Duration::from_millis(100);
impl Home {
    pub(super) fn tell(&self, all: &[(NittyId, Request)]) -> Result<()> {
        all.iter()
            .filter_map(|(id, r)| Some((self.known.get(id)?, r)))
            .try_for_each(|(k, r)| drive::request(&k.nitty.dir, r))
    }
}

/// A line on its way: what was written, and what became of it.
type Way = Receiver<(String, Result<Sent>)>;

/// Judging may load the model, and starting takes a moment: not on the
/// thread that draws.
pub(super) fn send(store: &Store, t: Target, text: String) -> Way {
    let (tx, rx) = mpsc::channel();
    let root = store.root.clone();
    std::thread::spawn(move || {
        let sent = Ctx::new(Store { root }).and_then(|ctx| submit::submit(&ctx, t, &text));
        let _ = tx.send((text, sent));
    });
    rx
}

/// Ending the process takes a moment: not on the thread that draws. What
/// came of it is told as for a close asked in the left pane.
pub(super) fn close(store: &Store, id: NittyId) -> JoinHandle<()> {
    let root = store.root.clone();
    std::thread::spawn(move || {
        if let Ok(ctx) = Ctx::new(Store { root }) {
            submit::ask_close(&ctx, id);
        }
    })
}

pub fn run(ctx: &Ctx) -> Result<()> {
    let mut terminal = ratatui::init();
    let _ = execute!(
        std::io::stdout(),
        event::EnableMouseCapture,
        event::EnableBracketedPaste,
        event::EnableFocusChange
    );
    let result = event_loop(ctx, &mut terminal);
    let _ = execute!(
        std::io::stdout(),
        event::DisableMouseCapture,
        event::DisableBracketedPaste,
        event::DisableFocusChange
    );
    ratatui::restore();
    result
}

fn event_loop(ctx: &Ctx, terminal: &mut ratatui::DefaultTerminal) -> Result<()> {
    let default = ctx.default_harness().unwrap_or_default();
    let second = default.other();
    let draft = ctx.store.dir().join(compose::DRAFT);
    let mut home = Home {
        editor: Editor::new(&fs::read_to_string(&draft).unwrap_or_default(), default, false),
        ..Home::default()
    };
    home.app.follow = true;
    home.app.accordion = true;
    home.map.on = band::has_map(&ctx.store);
    home.stats.set_open(band::has_stats(&ctx.store));
    home.editor.focused = ctx.tmux.this_pane_active().unwrap_or(true);
    let mut reader = Reader::default();
    reader.commands = true;
    let mut told: Option<Target> = None;
    let mut loaded: Option<Instant> = None;
    let mut way: Option<Way> = None;
    let mut closing: Option<JoinHandle<()>> = None;
    let mut heard = home_pane::last_told(&ctx.store).map(|t| t.0);
    // A pane that starts over goes on with the start it finds.
    let start = || target::started(&ctx.store).map(|s| s.at);
    let mut began = start();
    loop {
        let at = start();
        if at != began {
            began = at;
            home.begin();
            // Read again below, as if just chosen here.
            (told, loaded) = (home.target, None);
        }
        // Before the target, which a close writes first.
        let news = home_pane::last_told(&ctx.store).filter(|t| Some(&t.0) != heard.as_ref());
        let now = target::target(&ctx.store);
        let moved = now != told;
        // Chosen here: it is in its place already.
        let here = now == home.target;
        if moved {
            told = now;
            home.target = now;
        }
        if moved || news.is_some() || loaded.is_none_or(|t| t.elapsed() >= REFRESH) {
            // A failed read shows the last one; the next may succeed.
            let _ = home.load(ctx, &mut reader);
            loaded = Some(Instant::now());
        } else {
            home.poll(false);
        }
        home.readings = monitor::load(&ctx.store);
        if moved
            && !here
            && let Some(t) = now
        {
            home.set(t);
        }
        if let Some((at, told)) = news {
            heard = Some(at);
            home.reported(told, Instant::now());
        }
        if let Some((text, sent)) = way.as_ref().and_then(|w| w.try_recv().ok()) {
            way = None;
            home.sending = false;
            loaded = None;
            home.cut = matches!(sent, Ok(Sent::Cut)).then(Instant::now);
            home.status = match sent {
                Ok(Sent::Here | Sent::New(_) | Sent::Cut | Sent::Feedback) => String::new(),
                Ok(Sent::Split) => "several subjects: each opens a chat; alt+shift+s keeps one chat".into(),
                Ok(Sent::Budget) => "over budget: a handoff first, then a new chat; alt+shift+s keeps it here".into(),
                Ok(Sent::Screen(id)) => format!("{id} has its own screen; the line is typed there"),
                Err(e) => {
                    // Not lost: back in the input, before what was typed since.
                    home.editor.restore(&text);
                    format!("{e:#}")
                }
            };
        }
        home.follow_band(&ctx.store);
        terminal.draw(|f| home.draw(f, (default, second)))?;
        let before = home.editor.text();
        let mut wait = TICK;
        while event::poll(wait)? {
            wait = Duration::ZERO;
            let act = match event::read()? {
                Event::Key(k) => home.key(k, Instant::now()),
                Event::Paste(s) => {
                    home.editor.insert(&s);
                    Act::None
                }
                Event::FocusGained => {
                    home.editor.focused = true;
                    Act::None
                }
                Event::FocusLost => {
                    home.editor.focused = false;
                    Act::None
                }
                Event::Mouse(m) => home.mouse(m, Instant::now()),
                _ => Act::None,
            };
            let chosen = if let Act::Aim(id) | Act::Open(id) | Act::Step(id) = act {
                Some(id)
            } else {
                None
            };
            let done = match act {
                Act::None => Ok(()),
                Act::Send(text) => {
                    home.sent();
                    way = Some(send(&ctx.store, home.aim(), text));
                    // The left pane follows; a stay is for the chat shown.
                    match home.aim() {
                        t @ Target::Chat(id) => ctx.store.opened(id).map_err(anyhow::Error::from).and_then(|()| {
                            if target::target(&ctx.store) == Some(t) {
                                Ok(())
                            } else {
                                target::set_target(&ctx.store, t)
                            }
                        }),
                        Target::New { .. } => Ok(()),
                    }
                }
                Act::Tell(all) => home.tell(&all),
                // Approved for good or not, this one was allowed.
                Act::Approve(kinds, id, r) => {
                    let saved = approve::add(&ctx.store, &kinds);
                    home.tell(&[(id, r)]).and(saved)
                }
                // A chat with a screen of its own is shown there.
                Act::Aim(id) => run::show(ctx, id, true).map(drop),
                Act::Open(id) => ctx
                    .store
                    .opened(id)
                    .map_err(anyhow::Error::from)
                    .and_then(|()| run::show(ctx, id, true))
                    .map(drop),
                Act::Step(id) => run::show(ctx, id, false).map(drop),
                Act::Mode => mode::toggle(ctx).and_then(|says| {
                    home.status = says;
                    home.mode = ctx.launch_settings()?.permission_mode;
                    Ok(())
                }),
                Act::Map => band::toggle_map(&ctx.store).map(|_| home.follow_band(&ctx.store)),
                Act::Close(id) => {
                    if closing.as_ref().is_none_or(JoinHandle::is_finished) {
                        closing = Some(close(&ctx.store, id));
                    }
                    Ok(())
                }
            };
            if let Err(e) = done {
                home.status = format!("{e:#}");
            }
            // Shown in its own screen, or not at all: the input stays with
            // the target both panes know.
            if chosen.is_some_and(|id| target::target(&ctx.store) != Some(Target::Chat(id))) {
                home.target = told;
            }
        }
        if home.editor.text() != before {
            let _ = fs::write(&draft, home.editor.text());
        }
    }
}
