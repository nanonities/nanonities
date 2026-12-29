//! The files that hold a line back, or a turn, in the nitty's folder: `shift`
//! and `handoff-wait` for a [`SubjectShift`], `relay` for a [`Relay`], and
//! `handoff.md`, which both wait for. `shift-pass` is no state: it lets the
//! next line through its hook, once. What is done with them: `app/shift.rs`
//! and `app/relay.rs`.

use crate::domain::nitty::NittyId;
use crate::domain::nitty::{ASKING, Nitty, WAITING};
use crate::domain::relay::Relay;
use crate::domain::shift::{HandingOff, HoldReason, Offer, SubjectShift};
use crate::domain::split::BadPlan;
use crate::store::Store;
use crate::store::error::{Error, OnFile, Result};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

pub const RELAY: &str = "relay";

/// The line on offer: `<milliseconds>`, then nothing, ` budget` or
/// ` split <plan>`, ` late` or ` agent`; the line itself from the second line on.
pub const SHIFT: &str = "shift";

pub const PASS: &str = "shift-pass";

/// The line its agent wanted to move and the user kept: it is not moved again.
const KEPT: &str = "shift-kept";

/// The line waiting for its session's handoff.
pub const HANDOFF_WAIT: &str = "handoff-wait";

/// The handoff the session writes when its context is over budget.
pub const HANDOFF: &str = "handoff.md";

const ASKED: &str = "asked";
const STOPPED: &str = "stopped";
const STAY: &str = "stay";
const STAYS: &str = "stays";

/// The relay of the nitty whose folder is `dir`. A word that is not known, or
/// not written yet, asks nothing until the next turn.
pub fn relay(dir: &Path) -> Relay {
    match fs::read_to_string(dir.join(RELAY)).as_deref() {
        Err(_) => Relay::Watching,
        Ok(ASKED) => Relay::Asked,
        Ok(STOPPED) => Relay::Stopped,
        Ok(STAY) => Relay::Kept,
        Ok(_) => Relay::KeptTurn,
    }
}

/// Watching has no file. Going back to it fails when the file is already gone:
/// of two that hand the same work over, only one goes on.
pub fn set_relay(n: &Nitty, relay: &Relay) -> Result<()> {
    let path = n.file(RELAY);
    let word = match relay {
        Relay::Watching => return fs::remove_file(&path).on("removing", &path),
        Relay::Asked => ASKED,
        Relay::Stopped => STOPPED,
        Relay::Kept => STAY,
        Relay::KeptTurn => STAYS,
    };
    fs::write(&path, word).on("writing", &path)
}

/// Moves the relay from watching to asked, and drops an older handoff. False
/// when another tool that ended at the same time did it.
pub fn begin_relay(n: &Nitty) -> Result<bool> {
    let path = n.file(RELAY);
    let Ok(mut f) = fs::File::create_new(&path) else {
        return Ok(false);
    };
    f.write_all(ASKED.as_bytes()).on("writing", &path)?;
    remove(&n.file(HANDOFF))?;
    Ok(true)
}

/// A line of the user's went through: a new turn, which may be asked again,
/// unless the user has just refused the cut for it.
pub fn new_turn(n: &Nitty) -> Result<()> {
    match relay(&n.dir) {
        Relay::Watching => Ok(()),
        old => set_relay(n, &old.new_turn()),
    }
}

/// Why a `shift` file cannot be read. Only a hand edit makes one.
#[derive(Debug, thiserror::Error)]
pub enum BadOffer {
    #[error("`{0}` is not a time")]
    NotATime(String),
    #[error(transparent)]
    Plan(#[from] BadPlan),
}

/// The text of a file, or none when it is not there.
fn text(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        read => read.map(Some).on("reading", path),
    }
}

fn remove(path: &Path) -> Result<()> {
    if path.exists() {
        fs::remove_file(path).on("removing", path)?;
    }
    Ok(())
}

/// None also while the file is being written, when it has no line yet.
fn parse_offer(text: &str) -> Result<Option<Offer>, BadOffer> {
    let Some((head, line)) = text.split_once('\n') else {
        return Ok(None);
    };
    let (since, reason) = head.split_once(' ').unwrap_or((head, ""));
    let reason = match reason.split_once(' ') {
        _ if reason == "budget" => HoldReason::Budget,
        _ if reason == "late" => HoldReason::Late,
        _ if reason == "agent" => HoldReason::Agent,
        Some(("split", plan)) => HoldReason::Split(plan.parse()?),
        _ => HoldReason::NewSubject,
    };
    Ok(Some(Offer {
        since: since.parse().map_err(|_| BadOffer::NotATime(since.to_string()))?,
        line: line.to_string(),
        reason,
    }))
}

/// The line on offer, if any.
pub fn offer(n: &Nitty) -> Result<Option<Offer>> {
    let path = n.file(SHIFT);
    let Some(text) = text(&path)? else { return Ok(None) };
    parse_offer(&text).map_err(|why| Error::Offer { path, why })
}

/// Holds a line; it replaces the one on offer, and no line is let through any more.
pub fn hold(n: &Nitty, offer: &Offer) -> Result<()> {
    let reason = match &offer.reason {
        HoldReason::NewSubject => String::new(),
        HoldReason::Budget => " budget".into(),
        HoldReason::Split(plan) => format!(" split {plan}"),
        HoldReason::Late => " late".into(),
        HoldReason::Agent => " agent".into(),
    };
    let path = n.file(SHIFT);
    fs::write(&path, format!("{}{reason}\n{}", offer.since, offer.line)).on("writing", &path)?;
    remove(&n.file(PASS))
}

/// The line that waits for the handoff, if any.
pub fn handing_off(n: &Nitty) -> Result<Option<HandingOff>> {
    Ok(text(&n.file(HANDOFF_WAIT))?.map(|line| HandingOff { line }))
}

/// The held line. A line written while another waits for the handoff is on
/// offer beside it: the one that waits longer comes first.
pub fn shift(n: &Nitty) -> Result<Option<SubjectShift>> {
    if let Some(waits) = handing_off(n)? {
        return Ok(Some(SubjectShift::HandingOff(waits)));
    }
    Ok(offer(n)?.map(SubjectShift::Offered))
}

/// The line on offer waits for the handoff from now on; an older handoff is
/// dropped. Returns where the new one goes.
pub fn wait_for_handoff(n: &Nitty, line: &HandingOff) -> Result<PathBuf> {
    let handoff = n.file(HANDOFF);
    remove(&handoff)?;
    let path = n.file(HANDOFF_WAIT);
    fs::write(&path, &line.line).on("writing", &path)?;
    drop_offer(n)?;
    Ok(handoff)
}

pub fn drop_offer(n: &Nitty) -> Result<()> {
    let path = n.file(SHIFT);
    fs::remove_file(&path).on("removing", &path)
}

pub fn drop_handing_off(n: &Nitty) -> Result<()> {
    let path = n.file(HANDOFF_WAIT);
    fs::remove_file(&path).on("removing", &path)
}

/// Whether the nitty whose folder is `dir` was asked for a handoff that a
/// line waits for. Cheap: it is asked before every tool.
pub fn is_handing_off(dir: &Path) -> bool {
    dir.join(HANDOFF_WAIT).is_file()
}

/// Whether a line is held, also one still being written.
pub fn holds_line(n: &Nitty) -> bool {
    n.file(SHIFT).is_file() || is_handing_off(&n.dir)
}

/// Whether the session wrote something as its handoff.
pub fn has_handoff(n: &Nitty) -> bool {
    fs::metadata(n.file(HANDOFF)).is_ok_and(|m| m.len() > 0)
}

pub fn handoff(n: &Nitty) -> Result<String> {
    let path = n.file(HANDOFF);
    fs::read_to_string(&path).on("reading", &path)
}

/// Lets the next line through its hook.
pub fn let_pass(n: &Nitty) -> Result<()> {
    let path = n.file(PASS);
    fs::write(&path, "").on("writing", &path)
}

pub fn may_pass(n: &Nitty) -> bool {
    n.file(PASS).exists()
}

/// The user kept `line` when its agent wanted to move it.
pub fn set_kept(n: &Nitty, line: &str) -> Result<()> {
    let path = n.file(KEPT);
    fs::write(&path, line).on("writing", &path)
}

pub fn is_kept(n: &Nitty, line: &str) -> Result<bool> {
    Ok(text(&n.file(KEPT))?.is_some_and(|kept| kept.trim() == line.trim()))
}

/// Uses the permission up: true once after [`let_pass`].
pub fn take_pass(n: &Nitty) -> Result<bool> {
    let may = may_pass(n);
    remove(&n.file(PASS))?;
    Ok(may)
}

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
    let typed = line.starts_with("[nanonities]") || crate::domain::prompt::is_own(line);
    if !line.is_empty() && !typed && !crate::domain::entry::from_agent(line) {
        store.wrote(&n)?;
        new_turn(&n)?;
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
        set_relay(&n, &Relay::Stopped).unwrap();
        new_turn(&n).unwrap();
        assert_eq!(relay(&n.dir), Relay::Watching);
        set_relay(&n, &Relay::Kept).unwrap();
        new_turn(&n).unwrap();
        assert_eq!(relay(&n.dir), Relay::KeptTurn);
        new_turn(&n).unwrap();
        assert_eq!(relay(&n.dir), Relay::Watching);
    }

    #[test]
    fn an_agents_offer_and_a_kept_line_are_read_back() {
        let (_d, _s, n) = open();
        fs::write(n.file(SHIFT), "5 agent\ntwo\nlines").unwrap();
        let o = offer(&n).unwrap().unwrap();
        assert_eq!(
            (o.since, o.line.as_str(), &o.reason),
            (5, "two\nlines", &HoldReason::Agent)
        );
        hold(&n, &o).unwrap();
        assert_eq!(offer(&n).unwrap(), Some(o));
        assert!(!is_kept(&n, "go on").unwrap());
        set_kept(&n, "go on").unwrap();
        assert!(is_kept(&n, " go on\n").unwrap() && !is_kept(&n, "go").unwrap());
    }

    #[test]
    fn an_impossible_offer_is_refused_by_name() {
        let (_d, _s, n) = open();
        for (text, why) in [
            ("soon\nx", "`soon` is not a time"),
            ("1 split 0\nx", "a split without a new part: 0"),
        ] {
            fs::write(n.file(SHIFT), text).unwrap();
            let error = offer(&n).unwrap_err().to_string();
            assert!(error.contains("/1/shift: ") && error.ends_with(why), "{error}");
        }
    }
}
