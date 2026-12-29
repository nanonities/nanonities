//! A chat's prompt: what the user wrote to start it, and how it wraps.

use crate::domain::nitty::Nitty;
use std::path::Path;

/// In the seed of a chat that takes over after a handoff: the user's line
/// follows.
pub const LINE: &str = "The user's line:";
/// In the seed of a build: the task follows.
pub const BUILD: &str = "Build this now:";
/// In the seed of a chat that goes on with a turn's work after a relay: what
/// is left follows.
pub const REST: &str = "Go on with it now. What is left:";

/// In the seed of a chat that takes over from a session that a usage limit
/// stopped (`fallback.rs`): the user's last line follows.
pub const STOPPED: &str = "The previous session stopped mid-turn: check the state, then go on. The user's last line:";

/// What the user wrote to start a chat: its seed, without the header a
/// subject cut or a split puts before the line, and without the handoff or
/// the return before it, which the conversation above already has.
pub fn prompt_of(n: &Nitty) -> &str {
    parts(n).0
}

/// Whether n8s wrote what [`prompt_of`] gives: the task of a build, or what a
/// relay left to do.
pub fn is_task(n: &Nitty) -> bool {
    parts(n).1
}

/// The prompt, and whether it is a task that n8s wrote.
fn parts(n: &Nitty) -> (&str, bool) {
    if n.seed.starts_with("New subject, from nitty ")
        && let Some((_, line)) = n.seed.split_once("\n\n")
    {
        return (line, false);
    }
    // Before the others, and the last one: the seed it quotes may hold any.
    if n.seed.starts_with("Continues nitty ")
        && let Some((_, line)) = n.seed.rsplit_once(&format!("\n\n{STOPPED}\n\n"))
    {
        return (line, false);
    }
    let after = |mark: &str| n.seed.split_once(&format!("\n\n{mark}\n\n")).map(|(_, rest)| rest);
    if n.seed.starts_with("Continues nitty ")
        && let Some(found) = after(LINE)
            .map(|line| (line, false))
            .or_else(|| after(REST).map(|task| (task, true)))
    {
        return found;
    }
    if n.seed.starts_with("The user said yes to building what nitty ")
        && let Some(task) = after(BUILD)
    {
        return (task, true);
    }
    if let Some(line) = n.seed.strip_prefix(crate::domain::split::NOTE) {
        return (line.trim_start(), false);
    }
    (&n.seed, false)
}

/// How the prompt n8s typed on close used to start, before it collected the
/// return itself. The timeline still finds it in older transcripts.
pub const CLOSING_PREFIX: &str = "Close this nitty:";

/// How the budget prompt starts. The subject shift never cuts it.
pub const HANDOFF_PREFIX: &str = "Hand this nitty off:";

/// How [`kept_prompt`] starts.
pub const KEPT_PREFIX: &str = "The user keeps this line in this chat:";

/// Whether n8s typed `text` into a running session itself.
pub fn is_own(text: &str) -> bool {
    let text = text.trim_start();
    [HANDOFF_PREFIX, KEPT_PREFIX].iter().any(|p| text.starts_with(p))
}

/// Typed into a session whose agent wanted to move `line` with `n8s shift`,
/// and left it unanswered.
pub fn kept_prompt(line: &str) -> String {
    format!(
        "{KEPT_PREFIX} \"{}\". Answer it now, here. `n8s shift` cannot move it any more.",
        crate::domain::text::title_of(line)
    )
}

/// What n8s types into a session whose context is over budget. Not a
/// return: a handoff is for whoever goes on, not for a finished chat.
pub fn handoff_prompt(handoff_path: &Path) -> String {
    format!(
        "{HANDOFF_PREFIX} its context is over budget. Write a handoff to {}, at most 30 lines, for a reader who never saw this session: the files changed, what failed, what to do next, and the decisions made. Then stop: the work goes on in a new nitty.",
        handoff_path.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    #[test]
    fn the_prompt_is_the_users_line() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let a = store
            .create(
                None,
                "t",
                "New subject, from nitty 1 \"x\".\nParent: /p\n\nthe line\n\nand more",
            )
            .unwrap();
        assert_eq!(prompt_of(&a), "the line\n\nand more");
        let b = store.create(None, "t", "a prompt\n\nin two parts").unwrap();
        assert_eq!(prompt_of(&b), "a prompt\n\nin two parts");
        let c = store
            .create(
                None,
                "t",
                &format!(
                    "Continues nitty 1 \"x\", whose context went over budget. Its handoff:\n\n- a\n\n{LINE}\n\ngo on"
                ),
            )
            .unwrap();
        assert_eq!(prompt_of(&c), "go on");
        let relay = store
            .create(
                None,
                "t",
                &format!("Continues nitty 1 \"x\". Its handoff:\n\n- a\n\n{REST}\n\nthe rest"),
            )
            .unwrap();
        assert_eq!((prompt_of(&relay), is_task(&relay)), ("the rest", true));
        let d = store.create(None, "t", &format!("The user said yes to building what nitty 1 \"x\" settled. Its return:\n\n- a\n\n{BUILD}\n\nthe thing")).unwrap();
        assert_eq!(prompt_of(&d), "the thing");
        assert!(is_task(&d) && ![&a, &b, &c].into_iter().any(is_task));
        let quoted = format!("{}\n\n{STOPPED}\n\nthe last line", c.seed);
        let e = store.create(None, "t", &quoted).unwrap();
        assert_eq!((prompt_of(&e), is_task(&e)), ("the last line", false));
    }
}
