//! What waits for a harness to end: on threads of its own, so that the pane
//! goes on drawing and reading keys.

use super::perform::{ids_of, place};
use super::{App, Place};
use crate::app::closing;
use crate::app::ctx::Ctx;
use crate::app::home_pane::{self, Report};
use crate::app::late_line;
use crate::app::regroup::{self, Came};
use crate::app::rows::Item;
use crate::app::shift;
use crate::app::submit::{self, Toggled};
use crate::domain::config::Settings;
use crate::domain::keys::Verb;
use crate::domain::nitty::NittyId;
use crate::store::Store;
use crate::store::embedding;
use anyhow::Result;
use std::collections::BTreeSet;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

/// A check that could not end is asked again after so long.
const AGAIN: Duration = Duration::from_secs(10);
/// The lines without a score are asked about again after so long.
const LATE_AGAIN: Duration = Duration::from_secs(3);
/// Without a model it is tried again after so long, though nothing changed.
const MODEL_AGAIN: Duration = Duration::from_mins(10);

enum Done {
    Closed(NittyId, Report),
    Toggled { came: Result<Toggled>, right: bool },
    Regrouped { came: Result<Came>, sign: u64 },
    Undone(Result<Vec<NittyId>>),
    Late(Result<late_line::Came>),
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
    /// Whether that check had no model, so that it is not the last word.
    no_model: bool,
    asked: Option<Instant>,
    /// The lines without a score are being asked about.
    late: bool,
    /// When they are asked about again.
    late_next: Option<Instant>,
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
            no_model: false,
            asked: None,
            late: false,
            late_next: None,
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

    fn is_due(&self, sign: u64) -> bool {
        let since = self.asked.map(|at| at.elapsed());
        let settled = self.settled == Some(sign) && !(self.no_model && since.is_none_or(|s| s >= MODEL_AGAIN));
        !self.regrouping && !settled && since.is_none_or(|s| s >= AGAIN)
    }

    /// Has every chat's place checked, when the project is not what it was:
    /// `sign` says what it is. `quiet`: whether the user is away from the keys.
    pub(super) fn regroup(&mut self, ctx: &Ctx, s: &Settings, sign: u64, quiet: fn(&Ctx) -> bool) {
        if !self.is_due(sign) || !quiet(ctx) {
            return;
        }
        self.regrouping = true;
        self.asked = Some(Instant::now());
        let s = s.clone();
        self.start(ctx, move |ctx| Done::Regrouped {
            came: ctx.and_then(|ctx| {
                let stay = || {
                    quiet(&ctx)
                        .then(|| Some(with_waiting(&ctx.store, in_use(&ctx)?)))
                        .flatten()
                };
                regroup::check(&ctx.store, &s, &stay)
            }),
            sign,
        });
    }

    /// Asks again about the lines that went into their chat without a score,
    /// also while the user is at work: only the line's own chat changes.
    pub(super) fn check_late(&mut self, ctx: &Ctx) {
        let wait = self.late_next.is_some_and(|at| Instant::now() < at);
        if self.late || wait || !embedding::enabled() || !late_line::any(&ctx.store) {
            return;
        }
        self.late = true;
        self.start(ctx, |ctx| Done::Late(ctx.and_then(|ctx| late_line::check(&ctx))));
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
                    self.no_model = matches!(came, Ok(Came::NoModel)) && embedding::enabled();
                    match came {
                        Ok(Came::Moved(ids)) => {
                            let key = app.keys.label(Verb::Undo);
                            app.status = format!("{} regrouped; {key} undoes it.", chats(ids.len()));
                        }
                        Ok(Came::Settled | Came::NoModel) => self.settled = Some(sign),
                        Ok(Came::Later) => {}
                        Err(e) => {
                            self.settled = Some(sign);
                            app.status = format!("regrouping: {e:#}");
                        }
                    }
                }
                Done::Late(came) => {
                    self.late = false;
                    let no_model = matches!(came, Ok(late_line::Came::NoModel));
                    self.late_next = Some(Instant::now() + if no_model { MODEL_AGAIN } else { LATE_AGAIN });
                    if let Err(e) = came {
                        app.status = format!("late lines: {e:#}");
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

/// And those whose line waits: its chat opens or hands off from where it is.
/// The others are free.
fn with_waiting(store: &Store, mut ids: BTreeSet<NittyId>) -> BTreeSet<NittyId> {
    ids.extend(shift::waiting_ids(store).unwrap_or_default().into_iter().map(|w| w.0));
    ids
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_waiting_line_holds_back_only_its_own_chat() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        for title in ["shown", "waits", "hands off", "free"] {
            store.create(None, title, "").unwrap();
        }
        shift::offer(&store, NittyId(2), "a line").unwrap();
        let third = store.get(NittyId(3)).unwrap();
        std::fs::write(third.file(crate::store::held::HANDOFF_WAIT), "a line").unwrap();
        let stay = with_waiting(&store, BTreeSet::from([NittyId(1)]));
        assert_eq!(stay, [1, 2, 3].map(NittyId).into());
    }

    #[test]
    fn a_check_without_all_scores_is_asked_again() {
        let ago = |s| Instant::now().checked_sub(Duration::from_secs(s));
        let mut w = Work::default();
        assert!(w.is_due(1));
        // `Came::Later`: nothing is settled.
        w.asked = ago(5);
        assert!(!w.is_due(1));
        w.asked = ago(11);
        assert!(w.is_due(1));
        w.settled = Some(1);
        assert!(!w.is_due(1) && w.is_due(2));
        w.no_model = true;
        assert!(!w.is_due(1));
        w.asked = ago(601);
        assert!(w.is_due(1), "the model may be there now");
    }
}
