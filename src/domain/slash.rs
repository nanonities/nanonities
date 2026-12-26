//! The slash commands of n8s's own input: those n8s does itself, and the list
//! that opens while one is typed.

use serde::{Deserialize, Serialize};

/// A command as the list shows it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Slash {
    /// Without the `/`.
    pub name: String,
    /// What it takes: `<model>`.
    #[serde(default)]
    pub hint: String,
    #[serde(default)]
    pub what: String,
    /// It needs the harness's own screen.
    #[serde(default)]
    pub screen: bool,
}

impl Slash {
    pub fn new(name: &str, hint: &str, what: &str) -> Slash {
        Slash {
            name: name.into(),
            hint: hint.into(),
            what: what.into(),
            screen: false,
        }
    }
}

/// What n8s does itself, whichever chat the line is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Own {
    Login,
    Logout,
    /// A new chat; the old one keeps its session.
    Clear,
    Close,
    Help,
    Feedback,
}

impl Own {
    fn of(name: &str) -> Option<Own> {
        Some(match name {
            "login" => Own::Login,
            "logout" => Own::Logout,
            "clear" | "new" | "reset" => Own::Clear,
            "close" => Own::Close,
            "help" => Own::Help,
            "feedback" => Own::Feedback,
            _ => return None,
        })
    }
}

/// The command of n8s in this line, and what follows it.
pub fn own(line: &str) -> Option<(Own, &str)> {
    let line = line.trim().strip_prefix('/')?;
    let (name, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    Some((Own::of(name)?, rest.trim()))
}

/// n8s's commands, and the two every harness has.
const FIRST: [(&str, &str, &str); 9] = [
    ("login", "", "log in to this chat's harness"),
    ("logout", "", "log out of this chat's harness"),
    ("clear", "", "a new chat; this one keeps its session"),
    ("new", "", "a new chat; this one keeps its session"),
    ("model", "<model>", "the model of this chat"),
    ("compact", "", "make the context of this chat smaller"),
    ("close", "", "close this chat"),
    ("help", "", "all actions and their keys"),
    ("feedback", "<text>", "send a suggestion about n8s"),
];

/// All of them: n8s's first, then the harness's. `own_only`: what is typed is
/// an answer, which only a command of n8s is not.
pub fn all(theirs: &[Slash], own_only: bool) -> Vec<Slash> {
    let mut out = Vec::new();
    for (name, hint, what) in FIRST {
        let own = Own::of(name).is_some();
        if own || !own_only {
            let said = theirs.iter().find(|s| !own && s.name == name).cloned();
            out.push(said.unwrap_or_else(|| Slash::new(name, hint, what)));
        }
    }
    let rest = theirs.iter().filter(|s| {
        // `_`: not for a user to type.
        !own_only && Own::of(&s.name).is_none() && !s.name.starts_with('_') && FIRST.iter().all(|f| f.0 != s.name)
    });
    out.extend(rest.cloned());
    out
}

/// Those that `line` may become while its name is typed: first the ones that
/// start with it, then the ones that have it elsewhere.
pub fn matching(all: Vec<Slash>, line: &str) -> Vec<Slash> {
    let Some(typed) = line.strip_prefix('/').filter(|t| !t.contains(char::is_whitespace)) else {
        return Vec::new();
    };
    let typed = typed.to_lowercase();
    let at = |s: &Slash| s.name.to_lowercase().find(&typed);
    let (starts, others): (Vec<_>, Vec<_>) = all
        .into_iter()
        .filter(|s| at(s).is_some())
        .partition(|s| at(s) == Some(0));
    starts.into_iter().chain(others).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_n8ss_own_command_or_not() {
        assert_eq!(own("/login"), Some((Own::Login, "")));
        assert_eq!(own(" /new  fix the\nparser "), Some((Own::Clear, "fix the\nparser")));
        for no in [
            "/logins",
            "login",
            "see /login",
            "/model x",
            "/home/v is a path",
            "/",
            "",
        ] {
            assert_eq!(own(no), None, "{no}");
        }
    }

    #[test]
    fn the_list_is_filtered_while_the_name_is_typed() {
        let mut doctor = Slash::new("doctor", "", "checks");
        doctor.screen = true;
        let theirs = [
            Slash::new("clear", "[name]", "theirs"),
            Slash::new("model", "<m>", "theirs"),
            Slash::new("recompact", "", ""),
            Slash::new("__hidden", "", ""),
            doctor.clone(),
        ];
        let names = |line: &str| {
            let found = matching(all(&theirs, false), line);
            found.into_iter().map(|s| s.name).collect::<Vec<_>>()
        };
        assert_eq!(names("/").len(), FIRST.len() + 2, "each once, the hidden one not");
        assert_eq!(names("/LOG"), ["login", "logout"]);
        assert_eq!(names("/comp"), ["compact", "recompact"]);
        for none in ["", "x", "/zzz", "/login ", "/home/v", " /login"] {
            assert!(names(none).is_empty(), "{none}");
        }

        let found = |name: &str| all(&theirs, false).into_iter().find(|s| s.name == name).unwrap();
        assert_eq!((found("model").what, found("doctor")), ("theirs".into(), doctor));
        assert_ne!(found("clear").what, "theirs", "n8s does it");
        assert!(all(&theirs, true).iter().all(|s| Own::of(&s.name).is_some()));
    }
}
