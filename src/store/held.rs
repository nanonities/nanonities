//! The files that hold a line back, or a turn: `shift`, `shift-pass`,
//! `handoff-wait`, `handoff.md` and `relay`, in the nitty's folder. What is done
//! with them: `shift.rs` and `relay.rs`.

use crate::domain::nitty::NittyId;
use crate::domain::nitty::{ASKING, Nitty, WAITING};
use crate::store::Store;
use crate::store::error::{OnFile, Result};
use std::fs;
use std::time::Duration;

pub const RELAY: &str = "relay";

/// The handoff was asked for.
pub(crate) const ASKED: &str = "asked";

/// Past the second limit: tools are refused.
pub(crate) const STOPPED: &str = "stopped";

/// The user refused the cut: the line about to be sent, then its turn.
const STAY: &str = "stay";

const STAYS: &str = "stays";

pub(crate) fn state(n: &Nitty) -> Option<String> {
    fs::read_to_string(n.file(RELAY)).ok()
}

/// A line of the user's went through: a new turn, which may be asked again,
/// unless the user has just refused the cut for it.
pub fn new_turn(n: &Nitty) -> Result<()> {
    let path = n.file(RELAY);
    match state(n).as_deref() {
        None => Ok(()),
        Some(STAY) => fs::write(&path, STAYS).on("writing", &path),
        Some(_) => fs::remove_file(&path).on("removing", &path),
    }
}

/// The user keeps the next line in this session.
pub fn stay(n: &Nitty) -> Result<()> {
    let path = n.file(RELAY);
    fs::write(&path, STAY).on("writing", &path)
}

pub const SHIFT: &str = "shift";

pub const PASS: &str = "shift-pass";

/// The line waiting for its session's handoff.
pub const HANDOFF_WAIT: &str = "handoff-wait";

/// The handoff the session writes when its context is over budget.
pub const HANDOFF: &str = "handoff.md";

/// How long a withheld line waits for Alt+Shift+s.
pub const WAIT: Duration = Duration::from_secs(1);

/// A line went through to nitty `id`'s session: the session is no longer
/// waiting, and a line the user wrote moves the chat up in "Recent chats".
/// The prompts n8s types itself and agents' messages do not.
pub fn through(store: &Store, id: NittyId, line: &str) -> Result<()> {
    let n = store.get(id)?;
    for f in [WAITING, ASKING].map(|f| n.file(f)) {
        if f.exists() {
            fs::remove_file(&f).on("removing", &f)?;
        }
    }
    let line = line.trim_start();
    let typed = ["[nanonities]", crate::domain::prompt::HANDOFF_PREFIX];
    if !line.is_empty() && !typed.iter().any(|p| line.starts_with(p)) && !crate::domain::entry::from_agent(line) {
        store.wrote(&n)?;
        crate::store::held::new_turn(&n)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::harness::Harness;
    use crate::domain::nitty::Session;

    fn open() -> (tempfile::TempDir, Store, Nitty) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let n = store.create(None, "a build", "build it").unwrap();
        let n = store
            .start(n.id, Session::on(Harness::Claude, "S".parse().unwrap()))
            .unwrap();
        (dir, store, n)
    }

    #[test]
    fn a_new_line_starts_over_and_a_refused_cut_holds_for_its_turn() {
        let (_d, _s, n) = open();
        fs::write(n.file(RELAY), STOPPED).unwrap();
        new_turn(&n).unwrap();
        assert_eq!(state(&n), None);
        stay(&n).unwrap();
        new_turn(&n).unwrap();
        assert_eq!(state(&n).as_deref(), Some(STAYS));
        new_turn(&n).unwrap();
        assert_eq!(state(&n), None);
    }
}
