//! A chat's turns: each prompt of the user's, without what n8s added to it,
//! with what followed.

use crate::domain::clock::Timestamp;
use crate::domain::entry::Entry;
use crate::domain::nitty::{Nitty, without_header};
use crate::domain::prompt::{CLOSING_PREFIX, HANDOFF_PREFIX, KEPT_PREFIX, prompt_of};

/// What n8s writes of itself in a chat; what follows it is another answer.
pub(crate) const ASKED: &str = "n8s asked for";

/// Every delivered note starts with this.
pub const NOTE_MARK: &str = "[n8s note]";

/// Every notice starts with this, so a hook can tell it from the user's line.
pub const MARK: &str = "[n8s notice]";

/// The user's own line, without what the hook appended to it.
pub fn strip(line: &str) -> &str {
    match [MARK, crate::domain::turn::NOTE_MARK]
        .iter()
        .filter_map(|m| line.find(m))
        .min()
    {
        Some(i) => line[..i].trim_end(),
        None => line,
    }
}

/// A line of the user, and what followed it.
#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    /// Not known when the transcript does not say it.
    pub at: Option<Timestamp>,
    pub prompt: String,
    pub entries: Vec<Entry>,
}

impl Turn {
    /// The harness's own words, without its tool calls.
    pub fn reply(&self) -> String {
        let said = self.entries.iter().filter_map(|e| match e {
            Entry::Assistant(t) => Some(t.as_str()),
            _ => None,
        });
        said.collect::<Vec<_>>().join("\n")
    }
}

/// What the user wrote, without what n8s put around it.
pub(crate) fn clean(n: &Nitty, text: &str) -> String {
    let text = crate::domain::turn::strip(text);
    if !text.starts_with("[nanonities] nitty ") {
        return text.trim().to_string();
    }
    // The first message: the header, the seed, then what was added to it. The
    // header may hold the seed's words too.
    let added = without_header(text)
        .strip_prefix(n.seed.as_str())
        .unwrap_or_default()
        .trim();
    let prompt = prompt_of(n);
    if added.is_empty() {
        prompt.to_string()
    } else {
        format!("{prompt}\n\n{added}")
    }
}

/// A chat's turns. Without entries, its seed alone.
pub fn turns(n: &Nitty, entries: Vec<(Option<Timestamp>, Entry)>) -> Vec<Turn> {
    let start = |at: Option<Timestamp>| Turn {
        at,
        prompt: prompt_of(n).to_string(),
        entries: Vec::new(),
    };
    let mut out: Vec<Turn> = Vec::new();
    for (at, e) in entries {
        let e = match e {
            Entry::User(t) if t.starts_with(CLOSING_PREFIX) => Entry::Tool(format!("{ASKED} the return")),
            Entry::User(t) if t.starts_with(HANDOFF_PREFIX) => Entry::Tool(format!("{ASKED} a handoff")),
            Entry::User(t) if t.starts_with(KEPT_PREFIX) => Entry::Tool(format!("{ASKED} an answer here")),
            Entry::User(t) if t.starts_with("[Request interrupted") => Entry::Tool("interrupted".into()),
            Entry::User(t) => {
                out.push(Turn {
                    at,
                    prompt: clean(n, &t),
                    entries: Vec::new(),
                });
                continue;
            }
            e => e,
        };
        if out.is_empty() {
            out.push(start(at));
        }
        out.last_mut().expect("a turn").entries.push(e);
    }
    if out.is_empty() {
        out.push(start(Some(n.created)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::create;
    use crate::domain::nitty::NittyId;
    use crate::domain::prompt::kept_prompt;
    use crate::store::Store;

    #[test]
    fn a_prompt_is_what_the_user_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let n = store
            .create(None, "t", "New subject, from nitty 1 \"x\".\nParent: /p\n\nthe line")
            .unwrap();
        let user = |t: &str| (None, Entry::User(t.to_string()));
        let first = format!("{}\n\nand more", create::first_message(&store, &n));
        let t = turns(
            &n,
            vec![
                user(&first),
                user(&format!("{CLOSING_PREFIX} x")),
                user("go on\n\n[n8s notice] `AGENTS.md` changed"),
                user(&kept_prompt("go on")),
            ],
        );
        assert_eq!(
            t.iter().map(|t| t.prompt.as_str()).collect::<Vec<_>>(),
            ["the line\n\nand more", "go on"]
        );
        assert_eq!(t[0].entries, [Entry::Tool("n8s asked for the return".into())]);
        assert_eq!(t[1].entries, [Entry::Tool("n8s asked for an answer here".into())]);
        assert_eq!(turns(&n, Vec::new())[0].prompt, "the line");
        let on = create::create_from(
            &store,
            None,
            "u",
            "New subject, from nitty 1 \"t\".\nParent: /p\n\nthe line",
            Some(NittyId(1)),
        )
        .unwrap();
        let first = create::first_message(&store, &on);
        assert!(first.contains("  > the line\n"), "{first}");
        assert_eq!(
            clean(&on, &format!("{first}\n\nand more")),
            "the line\n\nand more",
            "what was written before is not shown"
        );
        let same = store.create(None, "short", "short").unwrap();
        assert_eq!(clean(&same, &create::first_message(&store, &same)), "short");
    }

    #[test]
    fn strip_keeps_the_users_line() {
        assert_eq!(strip("fix it\n\n[n8s notice] `AGENTS.md` changed"), "fix it");
        assert_eq!(strip("fix it"), "fix it");
    }
}
