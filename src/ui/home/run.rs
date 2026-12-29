//! The loop of the pane: reads, draws, and does what the input asks for.

use super::Home;
use super::input::Action;
use crate::app::ctx::Ctx;
use crate::app::fallback::{self, Choice, Offer};
use crate::app::home_pane;
use crate::app::left;
use crate::app::mode;
use crate::app::monitor;
use crate::app::run;
use crate::app::submit::{self, Sent};
use crate::app::target::{self, Target};
use crate::domain::harness::Harness;
use crate::domain::keys::Verb;
use crate::domain::nitty::NittyId;
use crate::harness::approve;
use crate::harness::drive::{self, Request};
use crate::store::Store;
use crate::ui::QUEUED;
use crate::ui::band;
use crate::ui::compose::{self, Editor};
use crate::ui::keys::{Bar, Fresh, pass};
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
type InFlight = Receiver<(String, Result<Sent>)>;

/// Judging may load the model, and starting takes a moment: not on the
/// thread that draws.
fn in_flight(store: &Store, text: String, go: impl FnOnce(&Ctx, &str) -> Result<Sent> + Send + 'static) -> InFlight {
    let (tx, rx) = mpsc::channel();
    let root = store.root.clone();
    std::thread::spawn(move || {
        let sent = Ctx::new(Store { root }).and_then(|ctx| go(&ctx, &text));
        let _ = tx.send((text, sent));
    });
    rx
}

pub(super) fn send(store: &Store, t: Target, text: String, anyway: bool) -> InFlight {
    in_flight(store, text, move |ctx, text| submit::submit(ctx, t, text, anyway))
}

/// Asking a harness for its login takes a moment: not on the thread that draws.
fn switch(store: &Store, offer: Offer) -> Receiver<Result<String>> {
    let (tx, rx) = mpsc::channel();
    let root = store.root.clone();
    std::thread::spawn(move || {
        let done = Ctx::new(Store { root }).and_then(|ctx| fallback::choose(&ctx, &offer, Choice::Yes));
        let _ = tx.send(done);
    });
    rx
}

/// The keyboard goes back to the left pane, which keeps the place it came from.
fn back(ctx: &Ctx) -> Result<()> {
    let Some(ws) = ctx.tmux.workspace()? else { return Ok(()) };
    left::select(ctx)?;
    ctx.tmux.sign(&ws.sidebar, Verb::Pane, 0)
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
    default: Harness,
    /// The target both panes know, as last read.
    shared_target: Option<Target>,
    /// When the chats were last read; None: read them now.
    loaded: Option<Instant>,
    in_flight: Option<InFlight>,
    /// A yes to the other harness, and what came of it.
    switching: Option<Receiver<Result<String>>>,
    closing: Option<JoinHandle<()>>,
    /// The stamp of the last report shown here.
    last_report: Option<String>,
    /// The start this pane goes on with.
    last_start: Option<u64>,
    fresh: Fresh,
    bar: Bar,
}

impl<'a> Pane<'a> {
    fn new(ctx: &'a Ctx) -> Self {
        let default = ctx.default_harness().unwrap_or_default();
        let draft = ctx.store.dir().join(compose::DRAFT);
        let mut home = Home {
            editor: Editor::new(&fs::read_to_string(&draft).unwrap_or_default(), default, None),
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
            default,
            shared_target: None,
            loaded: None,
            in_flight: None,
            switching: None,
            closing: None,
            last_report: home_pane::last_report(&ctx.store).map(|t| t.0),
            last_start: start(ctx),
            fresh: Fresh::default(),
            bar: Bar::default(),
        }
    }

    fn run(mut self, terminal: &mut ratatui::DefaultTerminal) -> Result<()> {
        loop {
            self.start_over();
            self.read();
            self.entered();
            self.arrived();
            self.home.follow_band(&self.ctx.store);
            self.shortcuts();
            terminal.draw(|f| self.home.draw(f, self.default))?;
            self.input()?;
        }
    }

    /// A pane that starts over goes on with the start it finds.
    fn start_over(&mut self) {
        let at = start(self.ctx);
        if at != self.last_start {
            self.last_start = at;
            self.home.start_empty();
            // Read again after this, as if just chosen here.
            (self.shared_target, self.loaded) = (self.home.target, None);
        }
    }

    /// The target, the chats and what was reported, as they are now.
    fn read(&mut self) {
        let store = &self.ctx.store;
        // Before the target, which a close writes first.
        let news = home_pane::last_report(store).filter(|t| Some(&t.0) != self.last_report.as_ref());
        let now = target::target(store);
        let moved = now != self.shared_target;
        // Chosen here: it is in its place already.
        let here = now == self.home.target;
        if moved {
            self.shared_target = now;
            self.home.target = now;
        }
        if moved || news.is_some() || self.loaded.is_none_or(|t| t.elapsed() >= REFRESH) {
            // A failed read shows the last one; the next may succeed.
            let _ = self.home.load(self.ctx, &mut self.reader);
            // A switch at a usage limit changes it, and its end.
            if let Ok(default) = self.ctx.default_harness() {
                self.default = default;
                self.home.editor.default_harness = default;
            }
            self.loaded = Some(Instant::now());
        } else {
            self.home.poll(false);
        }
        self.home.suggestions.load(store, &self.home.editor.text());
        self.home.readings = monitor::load(store);
        if moved
            && !here
            && let Some(t) = now
        {
            self.home.set_target(t);
        }
        if let Some((at, report)) = news {
            self.last_report = Some(at);
            self.home.reported(report, Instant::now());
        }
    }

    /// The shortcuts as configured now, and those of the key bar.
    fn shortcuts(&mut self) {
        if let Some(wrong) = self.fresh.read(self.ctx) {
            self.home.status = wrong;
        }
        if self.home.keys != self.fresh.keys {
            self.home.keys = self.fresh.keys.clone();
        }
        self.bar.show(self.ctx, &self.home.tips());
    }

    /// What became of the line on its way, once it is known.
    fn arrived(&mut self) {
        if let Some((text, sent)) = self.in_flight.as_ref().and_then(|w| w.try_recv().ok()) {
            self.in_flight = None;
            self.loaded = None;
            self.home.arrived(&text, sent, Instant::now());
            // It may be back in the input.
            let _ = fs::write(&self.draft, self.home.editor.text());
        }
        if let Some(done) = self.switching.as_ref().and_then(|w| w.try_recv().ok()) {
            (self.switching, self.loaded) = (None, None);
            self.home.switching = false;
            self.home.status = done.unwrap_or_else(|e| format!("no switch: {e:#}"));
        }
    }

    /// Sends the line entered while the one before it was on its way. After
    /// [`Run::read`]: that line may have opened the chat this one goes to.
    fn entered(&mut self) {
        if let Some(text) = self.home.entered_due() {
            if let Err(e) = self.send(text.clone(), false) {
                self.home.sending = self.in_flight.is_some();
                if self.in_flight.is_none() {
                    self.home.editor.restore(&text);
                }
                self.home.status = format!("{e:#}");
            }
            let _ = fs::write(&self.draft, self.home.editor.text());
        }
    }

    /// Waits one `TICK` for input, and does all that has come.
    fn input(&mut self) -> Result<()> {
        let before = self.home.editor.text();
        let mut wait = TICK;
        while event::poll(wait)? {
            wait = QUEUED;
            let action = self.home.event(event::read()?, Instant::now());
            let chosen = action.chosen();
            if let Err(e) = self.perform(action) {
                self.home.status = format!("{e:#}");
            }
            // Shown in its own screen, or not at all: the input stays with
            // the target both panes know.
            if chosen.is_some_and(|id| target::target(&self.ctx.store) != Some(Target::Chat(id))) {
                self.home.target = self.shared_target;
            }
        }
        if self.home.editor.text() != before {
            let _ = fs::write(&self.draft, self.home.editor.text());
        }
        Ok(())
    }

    fn perform(&mut self, action: Action) -> Result<()> {
        let ctx = self.ctx;
        match action {
            Action::None => Ok(()),
            Action::Send(text) => self.send(text, false),
            Action::Anyway(text) => self.send(text, true),
            Action::Continue(id, text) => {
                self.home.sent();
                self.in_flight = Some(in_flight(&ctx.store, text, move |ctx, text| {
                    submit::continue_with(ctx, id, text)
                }));
                Ok(())
            }
            Action::Tell(all) => self.home.tell(&all),
            // Approved for good or not, this one was allowed.
            Action::Approve(kinds, id, r) => {
                let saved = approve::add(&ctx.store, &kinds);
                self.home.tell(&[(id, r)]).and(saved)
            }
            // A chat with a screen of its own is shown there.
            Action::Focus(id) => run::show(ctx, id, true).map(drop),
            Action::Open(id) => {
                ctx.store.opened(id)?;
                run::show(ctx, id, true).map(drop)
            }
            Action::Step(id) => run::show(ctx, id, false).map(drop),
            Action::Fallback(offer, Choice::Yes) => {
                self.home.switching = true;
                self.home.status = format!("switching to {}…", offer.to);
                self.switching = Some(switch(&ctx.store, offer));
                Ok(())
            }
            Action::Fallback(offer, choice) => {
                self.loaded = None;
                self.home.status = fallback::choose(ctx, &offer, choice)?;
                Ok(())
            }
            Action::Mode => {
                self.home.status = mode::toggle(ctx)?;
                self.home.mode = ctx.launch_settings()?.permission_mode;
                Ok(())
            }
            Action::Map => {
                band::toggle_map(&ctx.store)?;
                self.home.follow_band(&ctx.store);
                Ok(())
            }
            Action::Stats => {
                band::toggle_stats(&ctx.store)?;
                self.home.follow_band(&ctx.store);
                Ok(())
            }
            Action::Start(text) => {
                home_pane::show(ctx, Target::New { on: None }, true)?;
                self.send(text, false)
            }
            Action::New(on) => home_pane::show(ctx, Target::New { on }, true).map(drop),
            // A second esc, pressed to be sure, would interrupt the turn.
            Action::KeepHere => ctx.tmux.hold_esc().and_then(|()| pass(ctx, Verb::Stay, 0)),
            Action::Pass(verb, i) => pass(ctx, verb, i),
            Action::Back => back(ctx),
            Action::Close(id) => {
                if self.closing.as_ref().is_none_or(JoinHandle::is_finished) {
                    self.closing = Some(close(&ctx.store, id));
                }
                Ok(())
            }
        }
    }

    fn send(&mut self, text: String, anyway: bool) -> Result<()> {
        let store = &self.ctx.store;
        self.home.sent();
        let to = self.home.destination();
        self.in_flight = Some(send(store, to, text, anyway));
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
