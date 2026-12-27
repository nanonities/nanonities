//! The chat the prompt writes to, and the ones being started, in files the
//! panes share.

use crate::domain::harness::Harness;
use crate::domain::nitty::NittyId;
use crate::store::Store;
use anyhow::Result;
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

/// Where the next line goes: written by the sidebar and by the pane itself.
const TARGET: &str = "target";

/// The last empty start: when it was, then a line for each chat chosen since.
const START: &str = "start";

/// Where the input's next line goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Chat(NittyId),
    /// A new chat, on another harness than the configured one if `on` has it.
    New {
        on: Option<Harness>,
    },
}

fn target_path(store: &Store) -> PathBuf {
    store.dir().join(TARGET)
}

pub fn target(store: &Store) -> Option<Target> {
    match fs::read_to_string(target_path(store)).ok()?.trim() {
        "new" => Some(Target::New { on: None }),
        t => match t.strip_prefix("new ") {
            Some(h) => h.parse().ok().map(|h| Target::New { on: Some(h) }),
            None => t.parse().ok().map(Target::Chat),
        },
    }
}

/// An empty start of `n8s`. The right side shows only the conversations
/// written in or chosen since.
#[derive(Debug, Clone, PartialEq)]
pub struct Start {
    /// In milliseconds since the epoch, as [`Nitty::last_write`].
    pub at: u64,
    pub chosen: BTreeSet<NittyId>,
}

/// None when n8s never started empty here: every conversation is shown.
pub fn started(store: &Store) -> Option<Start> {
    let text = fs::read_to_string(store.dir().join(START)).ok()?;
    let mut lines = text.lines();
    let at = lines.next()?.parse().ok()?;
    Some(Start {
        at,
        chosen: lines.filter_map(|l| l.parse().ok()).collect(),
    })
}

/// Starts empty: a new prompt, and nothing chosen. The panes may be running;
/// they see it by its time. The target goes first: whoever sees the start
/// finds the new prompt there.
pub fn begin(store: &Store) -> Result<()> {
    set_target(store, Target::New { on: None })?;
    crate::store::selected::select(store, None)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    Ok(crate::store::replace(&store.dir().join(START), &format!("{now}\n"))?)
}

pub fn set_target(store: &Store, t: Target) -> Result<()> {
    // Every choice of a chat comes through here.
    if let Target::Chat(id) = t
        && started(store).is_some_and(|s| !s.chosen.contains(&id))
    {
        writeln!(fs::File::options().append(true).open(store.dir().join(START))?, "{id}")?;
    }
    let text = match t {
        Target::Chat(id) => id.to_string(),
        Target::New { on: None } => "new".into(),
        Target::New { on: Some(h) } => format!("new {h}"),
    };
    Ok(fs::write(target_path(store), text)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_target_is_kept_for_both_panes() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        assert_eq!(target(&store), None);
        for t in [
            Target::Chat(NittyId(7)),
            Target::New {
                on: Some(Harness::Codex),
            },
            Target::New { on: None },
        ] {
            set_target(&store, t).unwrap();
            assert_eq!(target(&store), Some(t));
        }
    }

    #[test]
    fn a_start_forgets_what_was_chosen_and_the_target_adds_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        set_target(&store, Target::Chat(NittyId(7))).unwrap();
        assert_eq!(started(&store), None, "never started empty: nothing is hidden");
        begin(&store).unwrap();
        assert_eq!(target(&store), Some(Target::New { on: None }));
        let first = started(&store).unwrap();
        assert!(first.chosen.is_empty() && first.at > 0);
        for id in [7, 9, 7] {
            set_target(&store, Target::Chat(NittyId(id))).unwrap();
        }
        assert_eq!(
            started(&store),
            Some(Start {
                chosen: [NittyId(7), NittyId(9)].into(),
                ..first
            })
        );
        begin(&store).unwrap();
        assert!(started(&store).unwrap().chosen.is_empty());
    }
}
