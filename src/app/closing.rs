//! What follows a close. A return (`returns.rs`) with a last section
//! `## Next` starts a build: the user said yes to what a discussion settled.
//! When that turn ends, n8s closes the chat and opens a reply seeded with
//! the return. Several such sections start as many replies, one each.

use crate::app::create;
use crate::app::ctx::Ctx;
use crate::app::returns::{split_all, split_next};
use crate::app::run;
use crate::domain::kind::Kind;
use crate::domain::nitty::{Nitty, NittyId, RETURN, State, WAITING};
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

/// Closes the nitty and starts its builds under it, one chat for each `Next`
/// section, on the same harness and model, as a task or the kind it names.
/// The first takes the main area, only from the chat it came from. Closed
/// first: a build that fails to start is never tried twice, and the return
/// stays to continue from. All are created before one opens, so a failure
/// leaves the rest as proposals.
pub fn start_builds(ctx: &Ctx, id: NittyId) -> Result<Vec<NittyId>> {
    let n = ctx.store.get(id)?;
    let ret = n.read_return()?.unwrap_or_default();
    let shown = run::is_shown(ctx, id)?;
    let builds = seeds(&ctx.store, &n, &ret).with_context(|| format!("nitty {id}: no `Next` in its return"))?;
    // Not told: the conversation goes on in the build.
    run::end(ctx, id)?;
    let mut out = Vec::new();
    for (title, seed, kind) in builds {
        out.push(create::create_kind(&ctx.store, Some(id), &title, &seed, Some(id), kind)?.id);
    }
    for child in &out {
        run::open(ctx, *child, ctx.same_as(&n))?;
    }
    if shown && let Some(first) = out.first() {
        run::show(ctx, *first, true)?;
    }
    Ok(out)
}

/// The title, the seed and the kind of each build a return asks for. Each is
/// told the titles of the others, so that it leaves them alone.
fn seeds(store: &Store, n: &Nitty, ret: &str) -> Option<Vec<(String, String, Kind)>> {
    let (settled, tasks) = split_all(ret)?;
    let tasks: Vec<(String, String, Kind)> = tasks
        .into_iter()
        .map(|t| {
            let (kind, task) = crate::store::of_task(&store.root, t);
            let title = crate::domain::text::title_of(task.trim_start_matches(['#', '-', '*', ' ']));
            (title, task, kind)
        })
        .collect();
    let seed = |i: usize, task: &str| {
        let others: Vec<String> = (tasks.iter().enumerate())
            .filter(|(j, _)| *j != i)
            .map(|(_, (title, ..))| format!("\"{title}\""))
            .collect();
        let others = if others.is_empty() {
            String::new()
        } else {
            format!(
                "Built at the same time in other chats, not here: {}.\n\n",
                others.join(", ")
            )
        };
        format!(
            "The user said yes to building what nitty {} \"{}\" settled. Its return:\n\n{settled}\n\n{others}{}\n\n{task}",
            n.id,
            n.title,
            crate::domain::prompt::BUILD,
        )
    };
    let all = tasks.iter().enumerate();
    Some(
        all.map(|(i, (title, task, kind))| (title.clone(), seed(i, task), kind.clone()))
            .collect(),
    )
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

    #[test]
    fn each_next_section_is_a_build_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let n = store.create(None, "t", "").unwrap();
        let one = seeds(&store, &n, "- a\n\n## Next\n\nThe keys").unwrap();
        assert_eq!(one.len(), 1);
        assert!(!one[0].1.contains("other chats"));

        let two = seeds(&store, &n, "- a\n\n## Next\n\nThe keys\nk\n\n## Next\n\nThe list\nl").unwrap();
        assert_eq!([&*two[0].0, &*two[1].0], ["The keys", "The list"]);
        assert!(two[0].1.contains("- a") && two[0].1.ends_with("Build this now:\n\nThe keys\nk"));
        assert!(two[0].1.contains("not here: \"The list\".") && two[1].1.contains("not here: \"The keys\"."));
        assert!(two.iter().all(|b| b.2 == Kind::Task));
        assert!(seeds(&store, &n, "- a").is_none());
    }
}
