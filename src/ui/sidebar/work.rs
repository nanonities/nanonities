//! What waits for a harness to end: on threads of its own, so that the pane
//! goes on drawing and reading keys.

use super::perform::{ids_of, place};
use super::{App, Place};
use crate::app::closing;
use crate::app::ctx::Ctx;
use crate::app::home_pane::{self, Report};
use crate::app::regroup::{self, Came};
use crate::app::rows::Item;
use crate::app::submit::{self, Toggled};
use crate::domain::config::Settings;
use crate::domain::keys::Verb;
use crate::domain::nitty::NittyId;
use crate::store::Store;
use anyhow::Result;
use std::collections::BTreeSet;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

/// A check that could not end is asked again after so long.
const AGAIN: Duration = Duration::from_secs(10);

enum Done {
    Closed(NittyId, Report),
    Toggled { came: Result<Toggled>, right: bool },
    Regrouped { came: Result<Came>, sign: u64 },
    Undone(Result<Vec<NittyId>>),
    Built(NittyId, Result<Vec<NittyId>>),
}

/// The screen key: the chat, whether a running turn is cut, and whether it
/// was asked from the right side, and is told there too.
pub(super) struct Toggle {
    pub id: Option<NittyId>,
    pub now: bool,
    pub right: bool,
}

pub(super) struct Work {
    to: Sender<Done>,
    from: Receiver<Done>,
    /// The chats whose builds are being started.
    building: BTreeSet<NittyId>,
    toggling: bool,
    regrouping: bool,
    /// The project as it was at the last check that needs no other.
    settled: Option<u64>,
    asked: Option<Instant>,
    /// Asked while one was on its way: it comes after.
    next: Option<Toggle>,
}

impl Default for Work {
    fn default() -> Self {
        let (to, from) = mpsc::channel();
        Work {
            to,
            from,
            building: BTreeSet::new(),
            toggling: false,
            regrouping: false,
            settled: None,
            asked: None,
            next: None,
        }
    }
}

impl Work {
    fn start(&self, ctx: &Ctx, work: impl FnOnce(Result<Ctx>) -> Done + Send + 'static) {
        let (to, root) = (self.to.clone(), ctx.store.root.clone());
        std::thread::spawn(move || {
            // Nobody listens when the pane has ended.
            let _ = to.send(work(Ctx::new(Store { root })));
        });
    }

    pub(super) fn close(&self, ctx: &Ctx, id: NittyId) {
        self.start(ctx, move |ctx| {
            let report = ctx.map_or_else(|e| Report::Note(format!("{e:#}")), |ctx| submit::ask_close(&ctx, id));
            Done::Closed(id, report)
        });
    }

    /// One at a time, in the order asked.
    pub(super) fn toggle(&mut self, ctx: &Ctx, t: Toggle) {
        if self.toggling {
            self.next = Some(t);
            return;
        }
        self.toggling = true;
        self.start(ctx, move |ctx| Done::Toggled {
            came: ctx.and_then(|ctx| submit::toggle(&ctx, t.id, t.now)),
            right: t.right,
        });
    }

    pub(super) fn build(&mut self, ctx: &Ctx, id: NittyId) {
        if self.building.insert(id) {
            self.start(ctx, move |ctx| {
                Done::Built(id, ctx.and_then(|ctx| closing::start_builds(&ctx, id)))
            });
        }
    }

    /// Has every chat's place checked, when the project is not what it was:
    /// `sign` says what it is. `quiet`: whether the user is away from the keys.
    pub(super) fn regroup(&mut self, ctx: &Ctx, s: &Settings, sign: u64, quiet: fn(&Ctx) -> bool) {
        let soon = self.asked.is_some_and(|at| at.elapsed() < AGAIN);
        if self.regrouping || soon || self.settled == Some(sign) || !quiet(ctx) {
            return;
        }
        self.regrouping = true;
        self.asked = Some(Instant::now());
        let s = s.clone();
        self.start(ctx, move |ctx| Done::Regrouped {
            came: ctx.and_then(|ctx| {
                let stay = || quiet(&ctx).then(|| in_use(&ctx)).flatten();
                regroup::check(&ctx.store, &s, &stay)
            }),
            sign,
        });
    }

    pub(super) fn undo(&self, ctx: &Ctx) {
        self.start(ctx, |ctx| Done::Undone(ctx.and_then(|ctx| regroup::undo(&ctx.store))));
    }

    /// Tells what is done since the last look; false when nothing is.
    pub(super) fn tell(&mut self, ctx: &Ctx, app: &mut App, rows: &[Item]) -> bool {
        let mut any = false;
        while let Ok(done) = self.from.try_recv() {
            any = true;
            match done {
                Done::Closed(id, report) => closed(app, rows, id, &report),
                Done::Toggled { came, right } => {
                    self.toggling = false;
                    app.status = came.map_or_else(|e| format!("{e:#}"), |t| toggled(app, &t));
                    if right && !app.status.is_empty() {
                        let _ = home_pane::report(ctx, &Report::Note(app.status.clone()));
                    }
                    if let Some(t) = self.next.take() {
                        self.toggle(ctx, t);
                    }
                }
                Done::Regrouped { came, sign } => {
                    self.regrouping = false;
                    match came {
                        Ok(Came::Moved(ids)) => {
                            let key = app.keys.label(Verb::Undo);
                            app.status = format!("{} regrouped; {key} undoes it.", chats(ids.len()));
                        }
                        Ok(Came::Settled) => self.settled = Some(sign),
                        Ok(Came::Later) => {}
                        Err(e) => {
                            self.settled = Some(sign);
                            app.status = format!("regrouping: {e:#}");
                        }
                    }
                }
                Done::Undone(came) => {
                    app.status = match came {
                        Ok(ids) if ids.is_empty() => "No regrouping to undo.".into(),
                        Ok(ids) => format!("{} put back; they stay there.", chats(ids.len())),
                        Err(e) => format!("{e:#}"),
                    };
                }
                Done::Built(id, came) => {
                    self.building.remove(&id);
                    app.status = match came.as_deref() {
                        Ok([child]) => format!("{id} closed; {child} builds it."),
                        Ok(all) => format!("{id} closed; {} build it.", ids_of(all)),
                        Err(e) => format!("{id}: the build did not start: {e:#}"),
                    };
                }
            }
        }
        any
    }
}

fn chats(n: usize) -> String {
    format!("{n} chat{}", if n == 1 { "" } else { "s" })
}

/// The chats that have a pane, whichever window shows it, and the one shown.
fn in_use(ctx: &Ctx) -> Option<BTreeSet<NittyId>> {
    let mut ids: BTreeSet<NittyId> = ctx.tmux.panes().ok()?.into_iter().filter_map(|p| p.nitty).collect();
    if let Some(Place::Chat(id)) = place(ctx).ok()? {
        ids.insert(id);
    }
    Some(ids)
}

fn closed(app: &mut App, rows: &[Item], id: NittyId, report: &Report) {
    let flow = |id| rows.iter().find(|r| r.id == id).map(|r| r.flow);
    if matches!(report, Report::Closed(_))
        && let Some((Place::Chat(from), _)) = app.origin
        && flow(from) == flow(id)
    {
        app.origin = None;
    }
    app.status = report.says();
}

fn toggled(app: &mut App, t: &Toggled) -> String {
    match t {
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
    }
}
