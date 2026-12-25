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
use crate::domain::harness::Harness;
use crate::domain::nitty::NittyId;
use crate::harness::approve;
use crate::harness::drive::{self, Request};
use crate::store::Store;
use crate::ui::band;
use crate::ui::compose::{self, Editor};
use crate::ui::timeline::Reader;
use anyhow::Result;
use ratatui::crossterm::event;
use ratatui::crossterm::execute;
use std::fs;
use std::path::PathBuf;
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
    let result = Pane::new(ctx).run(&mut terminal);
    let _ = execute!(
        std::io::stdout(),
        event::DisableMouseCapture,
        event::DisableBracketedPaste,
        event::DisableFocusChange
    );
    ratatui::restore();
    result
}

/// When `n8s` was last started.
fn start(ctx: &Ctx) -> Option<u64> {
    target::started(&ctx.store).map(|s| s.at)
}

/// What the loop keeps from one turn to the next.
struct Pane<'a> {
    ctx: &'a Ctx,
    home: Home,
    reader: Reader,
    /// Where the unsent text is kept.
    draft: PathBuf,
    /// The harness of a new chat, and the other one.
    harnesses: (Harness, Harness),
    /// The target both panes know, as last read.
    told: Option<Target>,
    /// When the chats were last read; None: read them now.
    loaded: Option<Instant>,
    way: Option<Way>,
    closing: Option<JoinHandle<()>>,
    /// The last thing told that was shown here.
    heard: Option<String>,
    /// The start this pane goes on with.
    began: Option<u64>,
}

impl<'a> Pane<'a> {
    fn new(ctx: &'a Ctx) -> Self {
        let default = ctx.default_harness().unwrap_or_default();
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
        Pane {
            ctx,
            home,
            reader,
            draft,
            harnesses: (default, default.other()),
            told: None,
            loaded: None,
            way: None,
            closing: None,
            heard: home_pane::last_told(&ctx.store).map(|t| t.0),
            began: start(ctx),
        }
    }

    fn run(mut self, terminal: &mut ratatui::DefaultTerminal) -> Result<()> {
        loop {
            self.start_over();
            self.read();
            self.arrived();
            self.home.follow_band(&self.ctx.store);
            terminal.draw(|f| self.home.draw(f, self.harnesses))?;
            self.input()?;
        }
    }

    /// A pane that starts over goes on with the start it finds.
    fn start_over(&mut self) {
        let at = start(self.ctx);
        if at != self.began {
            self.began = at;
            self.home.begin();
            // Read again after this, as if just chosen here.
            (self.told, self.loaded) = (self.home.target, None);
        }
    }

    /// The target, the chats and what was told, as they are now.
    fn read(&mut self) {
        let store = &self.ctx.store;
        // Before the target, which a close writes first.
        let news = home_pane::last_told(store).filter(|t| Some(&t.0) != self.heard.as_ref());
        let now = target::target(store);
        let moved = now != self.told;
        // Chosen here: it is in its place already.
        let here = now == self.home.target;
        if moved {
            self.told = now;
            self.home.target = now;
        }
        if moved || news.is_some() || self.loaded.is_none_or(|t| t.elapsed() >= REFRESH) {
            // A failed read shows the last one; the next may succeed.
            let _ = self.home.load(self.ctx, &mut self.reader);
            self.loaded = Some(Instant::now());
        } else {
            self.home.poll(false);
        }
        self.home.readings = monitor::load(store);
        if moved
            && !here
            && let Some(t) = now
        {
            self.home.set(t);
        }
        if let Some((at, told)) = news {
            self.heard = Some(at);
            self.home.reported(told, Instant::now());
        }
    }

    /// What became of the line on its way, once it is known.
    fn arrived(&mut self) {
        if let Some((text, sent)) = self.way.as_ref().and_then(|w| w.try_recv().ok()) {
            self.way = None;
            self.loaded = None;
            self.home.arrived(&text, sent, Instant::now());
        }
    }

    /// Waits one `TICK` for input, and does all that has come.
    fn input(&mut self) -> Result<()> {
        let before = self.home.editor.text();
        let mut wait = TICK;
        while event::poll(wait)? {
            wait = Duration::ZERO;
            let act = self.home.event(event::read()?, Instant::now());
            let chosen = act.chosen();
            if let Err(e) = self.perform(act) {
                self.home.status = format!("{e:#}");
            }
            // Shown in its own screen, or not at all: the input stays with
            // the target both panes know.
            if chosen.is_some_and(|id| target::target(&self.ctx.store) != Some(Target::Chat(id))) {
                self.home.target = self.told;
            }
        }
        if self.home.editor.text() != before {
            let _ = fs::write(&self.draft, self.home.editor.text());
        }
        Ok(())
    }

    fn perform(&mut self, act: Act) -> Result<()> {
        let ctx = self.ctx;
        match act {
            Act::None => Ok(()),
            Act::Send(text) => self.send(text),
            Act::Tell(all) => self.home.tell(&all),
            // Approved for good or not, this one was allowed.
            Act::Approve(kinds, id, r) => {
                let saved = approve::add(&ctx.store, &kinds);
                self.home.tell(&[(id, r)]).and(saved)
            }
            // A chat with a screen of its own is shown there.
            Act::Aim(id) => run::show(ctx, id, true).map(drop),
            Act::Open(id) => {
                ctx.store.opened(id)?;
                run::show(ctx, id, true).map(drop)
            }
            Act::Step(id) => run::show(ctx, id, false).map(drop),
            Act::Mode => {
                self.home.status = mode::toggle(ctx)?;
                self.home.mode = ctx.launch_settings()?.permission_mode;
                Ok(())
            }
            Act::Map => {
                band::toggle_map(&ctx.store)?;
                self.home.follow_band(&ctx.store);
                Ok(())
            }
            Act::Close(id) => {
                if self.closing.as_ref().is_none_or(JoinHandle::is_finished) {
                    self.closing = Some(close(&ctx.store, id));
                }
                Ok(())
            }
        }
    }

    fn send(&mut self, text: String) -> Result<()> {
        let store = &self.ctx.store;
        self.home.sent();
        let to = self.home.aim();
        self.way = Some(send(store, to, text));
        // The left pane follows; a stay is for the chat shown.
        if let Target::Chat(id) = to {
            store.opened(id)?;
            if target::target(store) != Some(to) {
                target::set_target(store, to)?;
            }
        }
        Ok(())
    }
}
