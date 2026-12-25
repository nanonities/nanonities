//! The loop of the pane: rereads, draws, and starts what is due.

use super::draw::draw;
use super::input::Action;
use super::perform::{ids_of, perform};
use super::{App, foot};
use crate::app::ctx::Ctx;
use crate::app::finished::Finished;
use crate::app::home_pane::{self, Told};
use crate::app::monitor::Sampler;
use crate::app::net::Watched;
use crate::app::rows::{Item, gather};
use crate::app::target;
use crate::domain::nitty::NittyId;
use crate::store::selected;
use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::crossterm::execute;
use std::time::{Duration, Instant};

const REFRESH: Duration = Duration::from_secs(1);
const FRAME: Duration = Duration::from_millis(100);

/// Writes the status bar's two lines into tmux: the shown nitty's on the
/// main pane, the global one on the session. Only what changed is sent.
pub fn publish(ctx: &Ctx, rows: &[Item], sent: &mut (String, String, String)) -> Result<()> {
    let Some(ws) = ctx.tmux.workspace()? else { return Ok(()) };
    let now = crate::domain::clock::seconds();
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
    let result = event_loop(ctx, &mut terminal);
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

fn event_loop(ctx: &Ctx, terminal: &mut ratatui::DefaultTerminal) -> Result<()> {
    let project = ctx
        .store
        .root
        .file_name()
        .map_or("nanonities".into(), |n| n.to_string_lossy().into_owned());
    let mut app = App::default();
    let settings = ctx.launch_settings();
    if let Ok(s) = &settings {
        app.budget = (s.budget_warn, s.budget_cut);
    }
    let mut idle = crate::app::idle::Idle::default();
    let mut finished: Option<Finished> = None;
    let mut memory = crate::app::idle::Memory::default();
    let mut rows = Vec::new();
    let mut loaded: Option<Instant> = None;
    let mut sent = (String::new(), String::new(), String::new());
    let mut selected: Option<Option<NittyId>> = None;
    let mut sampler = Sampler::start();
    let mut watched: Vec<Watched> = Vec::new();
    let started = Instant::now();
    let mut began: Option<u64> = None;
    loop {
        let start = target::started(&ctx.store).map(|s| s.at);
        if start != began {
            began = start;
            // One that starts over in the middle keeps the chat shown.
            let new = matches!(target::target(&ctx.store), Some(target::Target::New { .. }));
            if new && ctx.launch_settings().is_ok_and(|s| s.headless) {
                app.begin();
                loaded = None;
            }
        }
        if loaded.is_none_or(|t| t.elapsed() >= REFRESH) {
            let mut gathered = false;
            match gather(ctx) {
                Ok(r) => (rows, gathered) = (r, true),
                Err(e) => app.status = format!("{e:#}"),
            }
            if let (Ok(s), true) = (&settings, gathered) {
                let kept = finished.get_or_insert_with(|| Finished::load(&ctx.store, &rows));
                let now = crate::domain::clock::seconds();
                if let Err(e) = kept.tick(&ctx.store, &mut rows, ctx.tmux.last_key(), s.finished, now) {
                    app.status = format!("{e:#}");
                }
            }
            app.foot = foot(&rows, 30, crate::domain::clock::seconds());
            app.locks = crate::app::lock::waiting(&ctx.store);
            watched = rows.iter().filter_map(watch).collect();
            memory.fill(&mut rows);
            if let Err(e) = publish(ctx, &rows, &mut sent) {
                app.status = format!("{e:#}");
            }
            if let Ok(on) = ctx.tmux.this_pane_active() {
                app.focused = on;
            }
            loaded = Some(Instant::now());
            app.settle(&rows);
            if app.status.is_empty() && crate::app::shift::new_waits(&ctx.store) {
                app.status = "New prompt: a chat per subject; alt+shift+s keeps one.".into();
            }
            if app.status.is_empty()
                && let Ok(ids) = crate::app::shift::waiting_ids(&ctx.store)
                && let Some((id, budget)) = ids.first()
            {
                app.status = if *budget {
                    format!("{id}: over budget, handoff first; alt+shift+s stays here.")
                } else {
                    format!("{id}: new subject; alt+shift+s stays here.")
                };
            }
        }
        sampler.tick(&watched, &ctx.store);
        app.moving.clone_from(&sampler.traffic);
        app.readings.clone_from(&sampler.readings);
        app.map = crate::ui::band::has_map(&ctx.store);
        app.frame = (started.elapsed().as_millis() / FRAME.as_millis()) as usize;
        terminal.draw(|f| draw(f, &mut app, &rows, &project))?;
        if selected != Some(app.cursor) {
            match selected::select(&ctx.store, app.cursor) {
                Ok(()) => selected = Some(app.cursor),
                Err(e) => app.status = format!("{e:#}"),
            }
        }
        let mut action = Action::None;
        // Asked from the right side: what comes of it is told there too.
        let mut right = false;
        if event::poll(sampler.due(&watched).clamp(Duration::from_millis(10), FRAME))? {
            match event::read()? {
                Event::Key(k) => {
                    right = k.modifiers.contains(KeyModifiers::ALT) && app.input.is_none();
                    if right {
                        app.status.clear();
                    }
                    action = app.key(k, &rows, Instant::now());
                }
                Event::Mouse(m) => match m.kind {
                    MouseEventKind::Down(MouseButton::Left) => action = app.click_at(m.column, m.row, &rows),
                    MouseEventKind::ScrollDown if app.input.is_none() => action = app.step(&rows, 1),
                    MouseEventKind::ScrollUp if app.input.is_none() => action = app.step(&rows, -1),
                    _ => {}
                },
                Event::Paste(s) => app.paste(&s),
                Event::FocusGained => app.focused = true,
                Event::FocusLost => app.focused = false,
                _ => {}
            }
        }
        // A close tells it itself.
        right &= !matches!(action, Action::Close(_));
        let tell = |app: &App| {
            if right && !app.status.is_empty() {
                let _ = home_pane::tell(ctx, &Told::Note(app.status.clone()));
            }
        };
        if action == Action::None {
            tell(&app);
            if let Some(done) = crate::app::shift::split_new(ctx).transpose() {
                app.status = done.map_or_else(
                    |e| format!("{e:#}"),
                    |new| format!("new prompt opened {}.", ids_of(&new)),
                );
                loaded = None;
            }
            if let Ok(due) = crate::app::shift::due(&ctx.store) {
                for id in due {
                    use crate::app::shift::Done;
                    let done = crate::app::shift::accept(ctx, id).map(|done| match done {
                        Done::HandingOff => format!("{id}: over budget; writing its handoff."),
                        Done::Opened(new) => format!("{id}: new subject opened {}.", ids_of(&new)),
                    });
                    app.status = done.unwrap_or_else(|e| format!("{e:#}"));
                    loaded = None;
                }
            }
            if let Ok(ready) = crate::app::shift::handoffs_ready(&ctx.store) {
                for id in ready {
                    app.status = match crate::app::shift::commit_handoff(ctx, id) {
                        Ok(child) => format!("{id}: handed off to {child}."),
                        Err(e) => format!("{e:#}"),
                    };
                    loaded = None;
                }
            }
            match crate::app::feedback::offered(ctx) {
                Ok(None) => {}
                Ok(Some(id)) => app.status = format!("{id}: a draft of feedback about n8s."),
                Err(e) => app.status = format!("feedback: {e:#}"),
            }
            if let Ok(ready) = crate::app::closing::builds_ready(&ctx.store) {
                for id in ready {
                    app.status = match crate::app::closing::start_build(ctx, id) {
                        Ok(child) => format!("{id} closed; {child} builds it."),
                        Err(e) => format!("{id}: the build did not start: {e:#}"),
                    };
                    loaded = None;
                }
            }
            if let Ok(ready) = crate::app::relay::ready(&ctx.store) {
                for id in ready {
                    app.status = match crate::app::relay::start(ctx, id) {
                        Ok(child) => format!("{id}: over budget; {child} goes on."),
                        Err(e) => format!("{id}: the relay did not start: {e:#}"),
                    };
                    loaded = None;
                }
            }
            // Last, so that nothing above is still pending. The row's mark
            // tells which ended.
            if let Ok(s) = &settings
                && idle
                    .tick(ctx, &rows, &app.moving, s.idle, crate::domain::clock::seconds())
                    .is_ok_and(|ended| !ended.is_empty())
            {
                loaded = None;
            }
        }
        if action != Action::None {
            if let Err(e) = perform(ctx, &mut app, action) {
                app.status = format!("{e:#}");
            }
            tell(&app);
            loaded = None;
        }
    }
}
