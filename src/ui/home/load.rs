//! Reads the store, the transcripts and what the drivers write into the state.

use super::Home;
use super::known::{ChatSnapshot, Host, overlay};
use crate::app::ctx::Ctx;
use crate::app::fallback;
use crate::app::shift;
use crate::app::target::{self, Target};
use crate::domain::activity::Phase;
use crate::domain::nitty::{ASKING, Nitty, NittyId, State, WAITING};
use crate::harness::drive::{self, LIVE, Live};
use crate::store::Store;
use crate::store::flow::Flows;
use crate::store::topics::Topics;
use crate::ui::band;
use crate::ui::map;
use crate::ui::stats_box;
use crate::ui::timeline::{Chat, Reader};
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::time::Instant;

impl Home {
    /// Reads the store, the transcripts and tmux.
    pub(super) fn load(&mut self, ctx: &Ctx, reader: &mut Reader) -> Result<()> {
        let all = ctx.store.all()?;
        let panes = ctx.tmux.panes()?;
        let topics = Topics::load(&ctx.store).unwrap_or_default();
        let mut known = BTreeMap::new();
        self.stats.chats = all
            .iter()
            .filter_map(|n| {
                Some(stats_box::Counted {
                    id: n.id,
                    title: n.title.clone(),
                    usage: crate::harness::usage::of(&ctx.store.root, n)?,
                })
            })
            .collect();
        for n in &all {
            // A proposal is only there to be started.
            if n.state() == State::Proposed && self.target != Some(Target::Chat(n.id)) {
                continue;
            }
            let driven = drive::driven(n);
            let screen = !driven
                && panes
                    .iter()
                    .any(|p| p.nitty == Some(n.id) && p.state == "running" && !p.dead);
            let old = self.known.remove(&n.id);
            let (live, stamp) = old.filter(|_| driven).map_or((None, None), |k| (k.live, k.stamp));
            let live = if driven {
                live.or_else(|| Some(Live::default()))
            } else {
                Self::left(n)
            };
            let waiting = n.file(WAITING).exists();
            let question =
                (driven || screen) && waiting && crate::harness::thread::question(&ctx.store.root, n).is_some();
            let host = if driven {
                Host::Driver { question }
            } else if !screen {
                Host::None
            } else if n.file(ASKING).exists() {
                Host::Screen(Phase::Asks)
            } else if waiting {
                Host::Screen(Phase::Over { question })
            } else {
                Host::Screen(Phase::Runs)
            };
            let k = ChatSnapshot {
                nitty: n.clone(),
                base: reader.turns(&ctx.store, n),
                host,
                live,
                stamp,
            };
            if let Some(p) = crate::harness::usage::of(&ctx.store.root, n).and_then(|u| u.percent()) {
                self.usage.insert(n.id, p);
            }
            known.insert(n.id, k);
        }
        self.known = known;
        self.mode = ctx.launch_settings()?.permission_mode;
        self.switched = ctx.switched()?;
        let since = self.offer.take();
        self.offer = fallback::offer(ctx, &all)?.filter(|_| !self.switching).map(|o| {
            let since = since
                .filter(|(old, _)| old.reads_as(&o))
                .map_or_else(Instant::now, |s| s.1);
            (o, since)
        });
        self.app.chats = self
            .known
            .values()
            .map(|k| (k.nitty.id, Chat::of(&k.nitty, &all, &topics, k.doing())))
            .collect();
        self.app.turns.retain(|id, _| self.known.contains_key(id));
        self.app.set_flows(Flows::new(self.known.values().map(|k| &k.nitty)));
        self.pin();
        // The time of the last line is only for chats of before it was kept.
        let line = |k: &ChatSnapshot| k.base.last().and_then(|t| t.at);
        self.app.opened = self
            .known
            .values()
            .filter_map(|k| Some((k.nitty.id, k.nitty.last_open(line(k))?)))
            .collect();
        self.app.visible = target::started(&ctx.store).map(|s| self.since(&s));
        self.remap();
        self.new_waits = shift::new_waits(&ctx.store);
        self.held = shift::waiting_ids(&ctx.store)?.iter().map(|w| w.0).collect();
        self.poll(true);
        Ok(())
    }

    /// The chats of the map: all of them, also what a start hides.
    pub(super) fn remap(&mut self) {
        let node = |n: &Nitty| map::Node {
            id: n.id,
            title: n.title.clone(),
            up: n.parent(),
            wrote: n.last_write(),
        };
        self.map.nodes = self.known.values().map(|k| node(&k.nitty)).collect();
    }

    /// The band as the store has it: the left pane changes it too.
    pub(super) fn follow_band(&mut self, store: &Store) {
        let (map, stats) = (band::has_map(store), band::has_stats(store));
        if (map, stats) != (self.map.on, self.stats.is_open()) {
            self.map.on = map;
            self.stats.set_open(stats);
            self.status = match (map, stats) {
                (_, true) if !self.tall => "the statistics are open, and show when the window is higher".into(),
                (true, _) if !self.tall => "the map is on, and shows when the window is higher".into(),
                _ => String::new(),
            };
        }
    }

    /// The chats written in or chosen since a start.
    pub(super) fn since(&self, s: &target::Start) -> BTreeSet<NittyId> {
        let mut out = s.chosen.clone();
        out.extend(
            self.known
                .values()
                .filter(|k| k.nitty.last_write() >= s.at)
                .map(|k| k.nitty.id),
        );
        if let Some(Target::Chat(id)) = self.target {
            out.extend([id, self.end(id)]);
        }
        out
    }

    /// What the driver says, with the lines that wait for a newer driver.
    fn live_of(n: &Nitty) -> Live {
        let mut live = Live::load(n);
        live.queue.extend(drive::held_back(n));
        live
    }

    /// What a process that ended left to tell: its note and what it did not
    /// send. Its turn is in the transcript.
    pub(super) fn left(n: &Nitty) -> Option<Live> {
        let live = Self::live_of(n);
        (!live.note.is_empty() || !live.queue.is_empty()).then(|| Live {
            busy: false,
            turn: None,
            asks: Vec::new(),
            jobs: Vec::new(),
            calls: Vec::new(),
            ..live
        })
    }

    /// Reads what the drivers wrote since the last time. Lays the timeline
    /// out if anything changed.
    pub(super) fn poll(&mut self, all: bool) {
        let mut changed = all;
        for (id, k) in &mut self.known {
            if k.nitty.state() != State::Open && !all {
                continue;
            }
            let changed_at = |f: &str| fs::metadata(k.nitty.file(f)).and_then(|m| m.modified()).ok();
            let stamp = changed_at(LIVE).max(changed_at(drive::NEXT));
            let fresh = stamp != k.stamp && stamp.is_some() && drive::driven(&k.nitty);
            if fresh {
                k.stamp = stamp;
                k.live = Some(Self::live_of(&k.nitty));
            }
            if !fresh && !all {
                continue;
            }
            changed = true;
            let turns = match &k.live {
                Some(l) if l.turn.is_some() => overlay(&k.nitty, &k.base, l),
                _ => k.base.clone(),
            };
            self.app.turns.insert(*id, turns);
            if let Some(c) = self.app.chats.get_mut(id) {
                c.doing = k.doing();
                c.asks = k.waits_for();
                c.auto = k.auto();
            }
        }
        if changed {
            self.app.relayout();
            // Where the user writes is never folded.
            if let Target::Chat(id) = self.destination() {
                self.app.unfold(id);
            }
        }
        self.sync(Instant::now());
    }
}
