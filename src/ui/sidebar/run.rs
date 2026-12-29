//! The loop of the pane: rereads, draws, and starts what is due.

use super::draw::draw;
use super::input::Action;
use super::perform::{ids_of, perform, place, select_main, stay_key};
use super::work::Work;
use super::{App, Place, per_day};
use crate::app::closing;
use crate::app::ctx::Ctx;
use crate::app::fallback;
use crate::app::feedback;
use crate::app::finished::Finished;
use crate::app::headless;
use crate::app::home_pane::{self, Report};
use crate::app::idle::{Idle, Memory};
use crate::app::lock;
use crate::app::monitor::Sampler;
use crate::app::net::Watched;
use crate::app::regroup;
use crate::app::relay;
use crate::app::rows::{Item, gather};
use crate::app::shift::{self, Done};
use crate::app::target::{self, Target};
use crate::domain::activity::Run;
use crate::domain::clock;
use crate::domain::config::Settings;
use crate::domain::nitty::NittyId;
use crate::store::left_hidden;
use crate::store::oversize::oversize;
use crate::store::selected;
use crate::ui::band;
use crate::ui::keys::{Bar, Fresh, asked};
use anyhow::Result;
use ratatui::crossterm::event::{self, Event};
use ratatui::crossterm::execute;
use std::collections::BTreeMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

const REFRESH: Duration = Duration::from_secs(1);
/// A chat whose driver could not be replaced is asked about again after so long.
const RENEW_AGAIN: Duration = Duration::from_secs(5);
const FRAME: Duration = Duration::from_millis(100);

/// Writes the status bar's two lines into tmux: the shown nitty's on the
/// main pane, the global one on the session. Only what changed is sent.
pub fn publish(ctx: &Ctx, rows: &[Item], sent: &mut (String, String, String)) -> Result<()> {
    let Some(ws) = ctx.tmux.workspace()? else { return Ok(()) };
    let now = clock::seconds();
    // tmux reads `#` in a border line as a format.
    let line = rows
        .iter()
        .find(|r| r.shown)
        .map(|r| crate::ui::stats::nitty_line(&r.stats, now).replace('#', ""))
        .unwrap_or_default();
    if (ws.main.as_str(), line.as_str()) != (sent.0.as_str(), sent.1.as_str()) {
        ctx.tmux.set(&ws.main, crate::app::tmux::STATS, &line)?;
        sent.0 = ws.main.clone();
        sent.1 = line;
    }
    let all: Vec<crate::app::rows::Row> = rows.iter().map(|r| r.stats.clone()).collect();
    let global = crate::ui::stats::global_line(&all, now);
    if global != sent.2 {
        ctx.tmux.set_session(crate::app::tmux::GLOBAL, &global)?;
        sent.2 = global;
    }
    Ok(())
}

pub fn run(ctx: &Ctx) -> Result<()> {
    let mut terminal = ratatui::init();
    let _ = execute!(
        std::io::stdout(),
        event::EnableMouseCapture,
        event::EnableFocusChange,
        event::EnableBracketedPaste
    );
    let result = Pane::new(ctx).run(&mut terminal);
    let _ = execute!(
        std::io::stdout(),
        event::DisableMouseCapture,
        event::DisableFocusChange,
        event::DisableBracketedPaste
    );
    ratatui::restore();
    result
}

/// What to sample of a chat whose harness runs.
fn watch(r: &Item) -> Option<Watched> {
    let pane = r.pid?;
    let works = r.works();
    let harness = match r.harness {
        0 if works => crate::app::monitor::harness_of(pane),
        h => h,
    };
    Some(Watched {
        id: r.id,
        pane,
        harness,
        works,
    })
}

/// Whether the user has neither typed nor navigated for a while. Without a
/// terminal nobody would see what moved.
fn quiet(ctx: &Ctx) -> bool {
    let last = ctx.tmux.last_key();
    last.is_some_and(|at| clock::seconds().saturating_sub(at) >= regroup::QUIET)
}

/// What the loop keeps from one turn to the next.
struct Pane<'a> {
    ctx: &'a Ctx,
    app: App,
    /// The name in the title bar.
    project: String,
    /// As they were when the pane opened; None when they could not be read.
    settings: Option<Settings>,
    rows: Vec<Item>,
    /// When the rows were last read; None: read them now.
    loaded: Option<Instant>,
    /// Known once the rows were read.
    finished: Option<Finished>,
    memory: Memory,
    idle: Idle,
    /// When a chat's driver was last asked to be replaced.
    renewed: BTreeMap<NittyId, Instant>,
    work: Work,
    sampler: Sampler,
    watched: Vec<Watched>,
    /// The chats whose line waits; true for a budget cut.
    waiting: Vec<(NittyId, bool)>,
    /// What `publish` sent last.
    sent: (String, String, String),
    /// The cursor, as last written for the other panes.
    selected: Option<Option<NittyId>>,
    opened: Instant,
    /// The start of `n8s` this pane goes on with.
    last_start: Option<u64>,
    fresh: Fresh,
    bar: Bar,
}

impl<'a> Pane<'a> {
    fn new(ctx: &'a Ctx) -> Self {
        let root = ctx.store.root.file_name();
        let settings = ctx.launch_settings().ok();
        let mut app = App {
            build: crate::app::build::short(),
            ..App::default()
        };
        if let Some(s) = &settings {
            app.budget = (s.budget_warn, s.budget_cut);
        }
        Pane {
            ctx,
            app,
            project: root.map_or("nanonities".into(), |n| n.to_string_lossy().into_owned()),
            settings,
            rows: Vec::new(),
            loaded: None,
            finished: None,
            memory: Memory::default(),
            idle: Idle::default(),
            renewed: BTreeMap::new(),
            work: Work::default(),
            sampler: Sampler::start(),
            watched: Vec::new(),
            waiting: Vec::new(),
            sent: Default::default(),
            selected: None,
            opened: Instant::now(),
            last_start: None,
            fresh: Fresh::default(),
            bar: Bar::default(),
        }
    }

    fn run(mut self, terminal: &mut ratatui::DefaultTerminal) -> Result<()> {
        loop {
            self.shortcuts();
            self.start_over();
            if self.work.tell(self.ctx, &mut self.app, &self.rows) {
                self.loaded = None;
            }
            if self.loaded.is_none_or(|t| t.elapsed() >= REFRESH) {
                self.reread();
            }
            self.app.stops(&self.rows, Instant::now());
            self.bar.show(self.ctx, &self.app.tips());
            self.sample();
            terminal.draw(|f| draw(f, &mut self.app, &self.rows, &self.project))?;
            self.select();
            self.input()?;
        }
    }

    /// The shortcuts as configured now.
    fn shortcuts(&mut self) {
        if let Some(wrong) = self.fresh.read(self.ctx) {
            self.app.status = wrong;
        }
        if self.app.keys != self.fresh.keys {
            self.app.keys = self.fresh.keys.clone();
        }
    }

    /// Asks tmux whether this pane has the keyboard: a window that lost it
    /// says the same as a pane that did.
    fn focus(&mut self) {
        let ctx = self.ctx;
        if let Ok(on) = ctx.tmux.this_pane_active() {
            self.app.focus(on, || place(ctx).ok().flatten());
        }
    }

    /// `n8s` started again while this pane was running.
    fn start_over(&mut self) {
        let store = &self.ctx.store;
        let start = target::started(store).map(|s| s.at);
        if start == self.last_start {
            return;
        }
        self.last_start = start;
        // One that starts over in the middle keeps the chat shown.
        let new = matches!(target::target(store), Some(Target::New { .. }));
        if new && self.ctx.launch_settings().is_ok_and(|s| s.headless) {
            self.app.start_empty();
            self.loaded = None;
        }
    }

    /// The rows, and all that is computed from them.
    fn reread(&mut self) {
        let ctx = self.ctx;
        match gather(ctx) {
            Ok(rows) => {
                self.rows = rows;
                self.mark_finished();
            }
            Err(e) => self.app.status = format!("{e:#}"),
        }
        self.app.per_day = per_day(&self.rows, 30, clock::seconds());
        self.app.locks = lock::waiting(&ctx.store);
        self.app.oversize = oversize(&ctx.store);
        self.watched = self.rows.iter().filter_map(watch).collect();
        self.memory.fill(&mut self.rows);
        if let Err(e) = publish(ctx, &self.rows, &mut self.sent) {
            self.app.status = format!("{e:#}");
        }
        self.focus();
        self.loaded = Some(Instant::now());
        self.app.settle(&self.rows);
        self.say_what_waits();
    }

    fn mark_finished(&mut self) {
        let Some(s) = &self.settings else { return };
        let (store, rows) = (&self.ctx.store, &mut self.rows);
        let kept = self.finished.get_or_insert_with(|| Finished::load(store, rows));
        if let Err(e) = kept.tick(store, rows, self.ctx.tmux.last_key(), s.finished, clock::seconds()) {
            self.app.status = format!("{e:#}");
        }
    }

    /// A held line opens its chat by itself: the key that stops it is told,
    /// unless something else is.
    fn say_what_waits(&mut self) {
        let store = &self.ctx.store;
        let new_waits = shift::new_waits(store);
        let ids = shift::waiting_ids(store).unwrap_or_default();
        self.app.waits = new_waits || !ids.is_empty();
        let key = stay_key(&self.app.keys);
        let says = if new_waits {
            Some(format!("New prompt: a chat per subject; {key} keeps one."))
        } else {
            ids.first().map(|(id, budget)| {
                if *budget {
                    format!("{id}: over budget, handoff first; {key} stays here.")
                } else {
                    format!("{id}: new subject; {key} stays here.")
                }
            })
        };
        self.app.tell_waiting(says);
        self.waiting = ids;
    }

    /// What moves between two rereads.
    fn sample(&mut self) {
        let store = &self.ctx.store;
        self.sampler.tick(&self.watched, store);
        self.app.moving.clone_from(&self.sampler.traffic);
        self.app.readings.clone_from(&self.sampler.readings);
        self.app.hidden = left_hidden::is_hidden(store);
        self.app.map = band::has_map(store);
        self.app.stats = band::has_stats(store);
        self.app.frame = (self.opened.elapsed().as_millis() / FRAME.as_millis()) as usize;
    }

    /// Writes for the other panes which chat is selected.
    fn select(&mut self) {
        let cursor = self.app.cursor;
        if self.selected != Some(cursor) {
            match selected::select(&self.ctx.store, cursor) {
                Ok(()) => self.selected = Some(cursor),
                Err(e) => self.app.status = format!("{e:#}"),
            }
        }
    }

    /// Waits a moment for input and does it; without any, starts what is due.
    fn input(&mut self) -> Result<()> {
        let mut action = Action::None;
        // Asked from the right side: what comes of it is told there too.
        let mut right = false;
        let wait = self.sampler.due(&self.watched);
        if event::poll(wait.clamp(Duration::from_millis(10), FRAME))? {
            let e = event::read()?;
            right = matches!(&e, Event::Key(k) if asked(&self.app.keys, k, true).is_some_and(|a| a.sign));
            if right {
                self.look_right();
            }
            if matches!(e, Event::FocusGained | Event::FocusLost) {
                self.focus();
            }
            action = self.app.event(e, &self.rows, Instant::now());
        }
        // The answer to what was typed for the right side is told there too.
        let give_back = std::mem::take(&mut self.app.give_back);
        right |= give_back;
        // A close tells it itself.
        right &= !matches!(action, Action::Close(_));
        if action == Action::None {
            if give_back {
                let _ = select_main(self.ctx);
            }
            self.report(right);
            self.start_due();
        } else {
            if let Err(e) = perform(self.ctx, &mut self.app, &mut self.work, action, &self.rows, right) {
                self.app.status = format!("{e:#}");
            }
            if give_back {
                let _ = select_main(self.ctx);
            }
            self.report(right);
            self.loaded = None;
        }
        Ok(())
    }

    /// What the right side shows may have changed since the last reread.
    fn look_right(&mut self) {
        let Ok(at) = place(self.ctx) else { return };
        if let Some(Place::Chat(id)) = at
            && !self.rows.iter().any(|r| r.id == id)
            && let Ok(all) = gather(self.ctx)
        {
            self.rows = all;
        }
        for r in &mut self.rows {
            r.shown = at == Some(Place::Chat(r.id));
        }
    }

    fn report(&self, right: bool) {
        if right && !self.app.status.is_empty() {
            let _ = home_pane::report(self.ctx, &Report::Note(self.app.status.clone()));
        }
    }

    /// Something was started, or was not: the rows are read again.
    fn came_of(&mut self, says: String) {
        self.app.status = says;
        self.loaded = None;
    }

    fn start_due(&mut self) {
        self.start_splits();
        self.start_shifts();
        self.start_handed_off();
        self.offer_feedback();
        self.start_builds();
        self.start_relays();
        self.start_fallbacks();
        self.start_renewals();
        self.work.check_late(self.ctx);
        self.regroup();
        // Last, so that nothing above is still pending.
        self.end_idle();
    }

    fn start_splits(&mut self) {
        if let Some(done) = shift::split_new(self.ctx).transpose() {
            self.came_of(match done {
                Ok(new) => format!("new prompt opened {}.", ids_of(&new)),
                Err(e) => format!("{e:#}"),
            });
        }
    }

    fn start_shifts(&mut self) {
        for id in shift::due(&self.ctx.store).unwrap_or_default() {
            self.came_of(match shift::accept(self.ctx, id) {
                Ok(Done::HandingOff) => format!("{id}: over budget; writing its handoff."),
                Ok(Done::Moved(new)) => format!("{id}: its line was a new subject; it moved to {new}."),
                Ok(Done::Opened(new)) => format!("{id}: new subject opened {}.", ids_of(&new)),
                Err(e) => format!("{e:#}"),
            });
        }
    }

    fn start_handed_off(&mut self) {
        for id in shift::handoffs_ready(&self.ctx.store).unwrap_or_default() {
            self.came_of(match shift::commit_handoff(self.ctx, id) {
                Ok(child) => format!("{id}: handed off to {child}."),
                Err(e) => format!("{e:#}"),
            });
        }
    }

    fn offer_feedback(&mut self) {
        match feedback::offered(self.ctx) {
            Ok(None) => {}
            Ok(Some(id)) => self.app.status = format!("{id}: a draft of feedback about n8s."),
            Err(e) => self.app.status = format!("feedback: {e:#}"),
        }
    }

    fn start_builds(&mut self) {
        for id in closing::builds_ready(&self.ctx.store).unwrap_or_default() {
            self.work.build(self.ctx, id);
        }
    }

    fn start_relays(&mut self) {
        for id in relay::ready(&self.ctx.store).unwrap_or_default() {
            self.came_of(match relay::start(self.ctx, id) {
                Ok(child) => format!("{id}: over budget; {child} goes on."),
                Err(e) => format!("{id}: the relay did not start: {e:#}"),
            });
        }
    }

    /// A driver of an older build came to rest, and a line waits for the
    /// current one. In processes of their own, which take turns; asked again
    /// for one that did not end well.
    fn start_renewals(&mut self) {
        self.renewed.retain(|_, at| at.elapsed() < RENEW_AGAIN);
        for n in self.ctx.store.all().unwrap_or_default() {
            if self.renewed.contains_key(&n.id) || !headless::renewable(self.ctx, &n).unwrap_or(false) {
                continue;
            }
            self.renewed.insert(n.id, Instant::now());
            if let Ok(mut c) = headless::renew_command(self.ctx, n.id).spawn() {
                std::thread::spawn(move || c.wait());
            }
        }
    }

    /// A harness is at its limit, and the user said yes to the other one.
    fn start_fallbacks(&mut self) {
        for id in fallback::due(self.ctx).unwrap_or_default() {
            self.came_of(match fallback::start(self.ctx, id) {
                Ok(child) => format!("{id}: at its usage limit; {child} goes on."),
                Err(e) => format!("{id}: the switch did not start: {e:#}"),
            });
        }
    }

    /// Only when a chat, its place, a line, the chat shown or those running
    /// are new.
    fn regroup(&mut self) {
        let Some(s) = &self.settings else { return };
        // A line that waits holds back only its own chat (`work.rs`).
        if self.rows.is_empty() || self.app.is_unread() {
            return;
        }
        let mut h = DefaultHasher::new();
        self.waiting.hash(&mut h);
        for r in &self.rows {
            (r.id, r.parent, &r.title, r.wrote, r.shown, r.run == Run::Running).hash(&mut h);
        }
        self.work.regroup(self.ctx, s, h.finish(), quiet);
    }

    /// The row's mark tells which ended.
    fn end_idle(&mut self) {
        let Some(s) = &self.settings else { return };
        let ended = self
            .idle
            .tick(self.ctx, &self.rows, &self.app.moving, s.idle, clock::seconds());
        if ended.is_ok_and(|ids| !ids.is_empty()) {
            self.loaded = None;
        }
    }
}
