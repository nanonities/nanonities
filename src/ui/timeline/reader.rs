//! The transcripts and the store, read into the state.

use super::{App, Chat};
use crate::app::ctx::Ctx;
use crate::domain::activity::Doing;
use crate::domain::harness::Harness;
use crate::domain::nitty::{Nitty, NittyId, State, WAITING};
use crate::domain::turn::{Turn, turns};
use crate::harness::thread;
use crate::store::Store;
use crate::store::flow::Flows;
use crate::store::topics::Topics;
use anyhow::Result;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::SystemTime;

/// A transcript's size and time when it was read, and its turns.
type Seen = (u64, Option<SystemTime>, Rc<Vec<Turn>>);

/// The transcripts as last read: a file is read again only when its size or
/// time changed.
#[derive(Default)]
pub(crate) struct Reader {
    /// Slash commands and what they printed are part of the story.
    pub(crate) commands: bool,
    pub(super) paths: HashMap<NittyId, PathBuf>,
    pub(super) seen: HashMap<NittyId, Seen>,
}
impl Reader {
    pub(super) fn path(&mut self, store: &Store, n: &Nitty) -> Option<PathBuf> {
        if let Some(p) = self.paths.get(&n.id) {
            return Some(p.clone());
        }
        let path = thread::path_of(&store.root, n)?;
        self.paths.insert(n.id, path.clone());
        Some(path)
    }

    pub(crate) fn turns(&mut self, store: &Store, n: &Nitty) -> Rc<Vec<Turn>> {
        let path = self.path(store, n);
        let meta = path.as_ref().and_then(|p| std::fs::metadata(p).ok());
        let stamp = meta.map_or((0, None), |m| (m.len(), m.modified().ok()));
        if let Some((len, time, turns)) = self.seen.get(&n.id)
            && (*len, *time) == stamp
        {
            return turns.clone();
        }
        let text = path.and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let claude = n.harness() == Some(Harness::Claude);
        let entries = if self.commands && claude {
            thread::claude_entries(&text, true)
        } else {
            thread::timed(n, &text)
        };
        let turns = Rc::new(turns(n, entries));
        self.seen.insert(n.id, (stamp.0, stamp.1, turns.clone()));
        turns
    }

    /// Reads the store and tmux into the app; lays it out if it changed.
    pub(super) fn load(&mut self, ctx: &Ctx, app: &mut App) -> Result<()> {
        let panes = ctx.tmux.panes()?;
        let main = ctx.tmux.workspace()?.map(|w| w.main);
        app.target = panes
            .iter()
            .find(|p| Some(&p.id) == main.as_ref())
            .and_then(|p| p.nitty);
        let all = ctx.store.all()?;
        // Read only: the sidebar puts new chats in their topic.
        let topics = Topics::load(&ctx.store).unwrap_or_default();
        let flows = Flows::new(all.iter().filter(|n| n.state() != State::Proposed));
        let (mut chats, mut turns) = (BTreeMap::new(), BTreeMap::new());
        for n in all.iter().filter(|n| n.state() != State::Proposed) {
            let live = panes
                .iter()
                .any(|p| p.nitty == Some(n.id) && p.state == "running" && !p.dead);
            chats.insert(
                n.id,
                Chat::of(
                    n,
                    &all,
                    &topics,
                    if live && !n.file(WAITING).exists() {
                        Doing::Running
                    } else {
                        Doing::Ended
                    },
                ),
            );
            turns.insert(n.id, self.turns(&ctx.store, n));
        }
        let same = chats == app.chats
            && flows == app.flows
            && turns.len() == app.turns.len()
            && turns
                .iter()
                .all(|(id, t)| app.turns.get(id).is_some_and(|o| Rc::ptr_eq(o, t)));
        if !same {
            app.chats = chats;
            app.set_flows(flows);
            app.turns = turns;
            app.layout(app.width);
        }
        Ok(())
    }
}
