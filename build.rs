//! Tells the binary which build it is (`src/app/build.rs`): the time, and the
//! commit when this is n8s's own repository. A crate from crates.io has none.

use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

/// What the binary is made from: a change elsewhere, as in the files with
/// decisions, is not a change of the build.
const SOURCES: [&str; 5] = ["src", "crates", "build.rs", "Cargo.toml", "Cargo.lock"];

fn git(root: &str, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(["--no-optional-locks", "-C", root])
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The short commit, with a `+` when the sources have uncommitted changes.
fn commit(root: &str) -> Option<String> {
    // Unpacked inside another repository, its commit says nothing of n8s.
    let top = git(root, &["rev-parse", "--show-toplevel"])?;
    if Path::new(&top).canonicalize().ok()? != Path::new(root).canonicalize().ok()? {
        return None;
    }
    let commit = git(root, &["rev-parse", "--short", "HEAD"])?;
    let mut status = vec!["status", "--porcelain", "--"];
    status.extend(SOURCES);
    let changed = git(root, &status).is_none_or(|s| !s.is_empty());
    Some(format!("{commit}{}", if changed { "+" } else { "" }))
}

fn main() {
    let root = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into());
    let built = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let commit = commit(&root);
    println!("cargo::rustc-env=N8S_BUILT={built}");
    println!("cargo::rustc-env=N8S_COMMIT={}", commit.as_deref().unwrap_or_default());
    let mut watched: Vec<String> = SOURCES.map(String::from).to_vec();
    if commit.is_some() {
        // A commit changes no source, only this.
        watched.extend(
            ["HEAD", "logs/HEAD"]
                .iter()
                .filter_map(|f| git(&root, &["rev-parse", "--git-path", f])),
        );
    }
    // A path that is not there would run this at every build.
    for path in watched.iter().filter(|p| Path::new(&root).join(p).exists()) {
        println!("cargo::rerun-if-changed={path}");
    }
}
