//! What follows a close. A return (`returns.rs`) with a last section
//! `## Next` starts a build: the user said yes to what a discussion settled.
//! When that turn ends, n8s closes the chat and opens a reply seeded with
//! the return.

use crate::app::create;
use crate::app::ctx::Ctx;
use crate::app::returns::split_next;
use crate::app::run;
use crate::domain::config::Layer;
use crate::domain::nitty::NittyId;
use crate::domain::nitty::{RETURN, State, WAITING};
use crate::store::Store;
use anyhow::{Context, Result};
use std::fs;

/// Open nitties whose session wrote a return with a `Next` section in the
/// turn that has just ended. A return older than the user's last line is
/// from before a change of mind, and a turn cut short never ends. The build
/// closes the chat, so it waits for the jobs in the background.
pub fn builds_ready(store: &Store) -> Result<Vec<NittyId>> {
    let mut out = Vec::new();
    for n in store.all()? {
        let ended = || fs::metadata(n.file(WAITING)).is_ok_and(|m| m.len() == 0);
        if n.state() != State::Open || !n.file(RETURN).is_file() || !ended() {
            continue;
        }
        let written = fs::metadata(n.file(RETURN))?.modified()?;
        let written = written
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        if written >= u128::from(n.last_write())
            && n.read_return()?.is_some_and(|r| split_next(&r).is_some())
            && !crate::harness::drive::has_jobs(&n)
        {
            out.push(n.id);
        }
    }
    Ok(out)
}

/// Closes the nitty and starts the build under it, on the same harness and
/// model, as a task or the kind it names. The build takes the main area only
/// from the chat it came from. Closed first: a build that fails to start is
/// never tried twice, and the return stays to continue from.
pub fn start_build(ctx: &Ctx, id: NittyId) -> Result<NittyId> {
    let n = ctx.store.get(id)?;
    let ret = n.read_return()?.unwrap_or_default();
    let (settled, task) = split_next(&ret).with_context(|| format!("nitty {id}: no `Next` in its return"))?;
    let (kind, task) = crate::store::of_task(&ctx.store.root, task);
    let seed = format!(
        "The user said yes to building what nitty {id} \"{}\" settled. Its return:\n\n{settled}\n\n{}\n\n{task}",
        n.title,
        crate::domain::prompt::BUILD,
    );
    let shown = run::is_shown(ctx, id)?;
    // Not told: the conversation goes on in the build.
    run::end(ctx, id)?;
    let title = crate::domain::text::title_of(task.trim_start_matches(['#', '-', '*', ' ']));
    let child = create::create_kind(&ctx.store, Some(id), &title, &seed, Some(id), kind)?;
    run::open(
        ctx,
        child.id,
        Layer {
            harness: n.harness(),
            llm: n.llm().map(String::from),
            ..Layer::default()
        },
    )?;
    if shown {
        run::show(ctx, child.id, true)?;
    }
    Ok(child.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::harness::Harness;
    use crate::domain::nitty::Session;

    #[test]
    fn a_build_is_ready_only_when_its_own_turn_ended() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let n = store.create(None, "t", "").unwrap();
        store
            .start(n.id, Session::on(Harness::Claude, "S".parse().unwrap()))
            .unwrap();
        let ready = || builds_ready(&store).unwrap() == [n.id];
        // The clock of files is some milliseconds behind.
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(n.file(RETURN), "- Decided: x\n\n## Next\n\nBuild x").unwrap();
        assert!(!ready(), "the turn is running");
        fs::write(n.file(WAITING), crate::domain::nitty::RESUMED).unwrap();
        assert!(!ready(), "resumed, no turn ended");
        fs::write(n.file(WAITING), "").unwrap();
        assert!(ready());
        let lock = fs::File::create(n.file(crate::harness::drive::LOCK)).unwrap();
        lock.lock().unwrap();
        assert!(ready(), "driven, without jobs");
        crate::harness::drive::Live {
            jobs: vec![Default::default()],
            ..Default::default()
        }
        .save(&n.dir)
        .unwrap();
        assert!(!ready(), "a job runs in the background");
        drop(lock);
        assert!(ready(), "its session ended, and the job with it");
        std::thread::sleep(std::time::Duration::from_millis(5));
        store.wrote(&n).unwrap();
        assert!(!ready(), "the user wrote after it");
        fs::write(n.file(RETURN), "- Decided: x").unwrap();
        assert!(!ready(), "no Next");
    }
}
