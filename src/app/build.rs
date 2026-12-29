//! Which build of n8s this is, for the user and for the chats' drivers.

use crate::app::ctx::this_binary;
use crate::app::tmux::build_of;
use crate::domain::clock;
use std::sync::LazyLock;

/// The commit it was built from, with a `+` for uncommitted changes; empty
/// for a build without n8s's repository.
const COMMIT: &str = env!("N8S_COMMIT");

fn built() -> String {
    let at = env!("N8S_BUILT").parse().unwrap_or(0);
    format!("{} {}", clock::date(at), clock::time(at))
}

/// For the sidebar: `aa63745+ 29 Dec 21:47`.
pub fn short() -> String {
    format!("{COMMIT} {}", built()).trim_start().to_string()
}

/// For `n8s --version`: `0.1.1 (aa63745, uncommitted changes, built 29 Dec 21:47)`.
pub fn version() -> &'static str {
    static TEXT: LazyLock<String> = LazyLock::new(|| {
        let commit = match COMMIT.strip_suffix('+') {
            Some(c) => format!("{c}, uncommitted changes, "),
            None if COMMIT.is_empty() => String::new(),
            None => format!("{COMMIT}, "),
        };
        format!("{} ({commit}built {})", env!("CARGO_PKG_VERSION"), built())
    });
    &TEXT
}

/// The build this process runs, also when its file was replaced since it
/// started, where the system can tell.
pub fn running() -> Option<String> {
    build_of("/proc/self/exe").or_else(|| build_of(this_binary().ok()?.to_str()?))
}
