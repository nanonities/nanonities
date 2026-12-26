//! The files of shared decisions that have grown too large: every chat reads
//! them, so their size is paid again and again. n8s only says so; the user
//! starts a chat that moves history out of them.

use crate::domain::nitty::AGENTS;
use crate::store::Store;
use crate::store::topics;
use std::fs;
use std::path::Path;

const KB: u64 = 1024;
/// The most the root's `AGENTS.md` should have, in KB.
const ROOT: u64 = 8;
/// The most a topic's file should have, in KB.
const TOPIC: u64 = 40;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Oversize {
    /// `AGENTS.md`, or `<topic>/AGENTS.md`.
    pub name: String,
    /// In KB, rounded up: never the same as the limit.
    pub size: u64,
    pub limit: u64,
}

/// The files above their limit: the root's first, then the topics' by name.
/// One that is missing or cannot be read is not too large.
pub fn oversize(store: &Store) -> Vec<Oversize> {
    let mut found: Vec<Oversize> = above(&store.root.join(AGENTS), AGENTS.into(), ROOT)
        .into_iter()
        .collect();
    let Ok(dir) = fs::read_dir(store.root.join(topics::DIR)) else {
        return found;
    };
    // A link is another name of a topic that is listed already.
    let mut names: Vec<String> = dir
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    found.extend(names.iter().filter_map(|n| {
        let file = store.root.join(topics::DIR).join(n).join(AGENTS);
        above(&file, format!("{n}/{AGENTS}"), TOPIC)
    }));
    found
}

fn above(file: &Path, name: String, limit: u64) -> Option<Oversize> {
    let bytes = fs::metadata(file).ok().filter(|m| m.is_file())?.len();
    (bytes > limit * KB).then(|| Oversize {
        name,
        size: bytes.div_ceil(KB),
        limit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(store: &Store, file: &str, bytes: u64) {
        let path = store.root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x".repeat(bytes as usize)).unwrap();
    }

    fn found(store: &Store) -> Vec<(String, u64, u64)> {
        oversize(store).into_iter().map(|o| (o.name, o.size, o.limit)).collect()
    }

    #[test]
    fn a_missing_file_is_not_too_large() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        assert_eq!(found(&store), []);
        fs::create_dir_all(dir.path().join(topics::DIR).join("empty")).unwrap();
        assert_eq!(found(&store), []);
    }

    #[test]
    fn each_limit_is_the_last_size_without_a_hint() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let topic = "nanonities/topics/n8s/AGENTS.md";
        write(&store, AGENTS, 8 * KB);
        write(&store, topic, 40 * KB);
        assert_eq!(found(&store), []);
        write(&store, AGENTS, 8 * KB + 1);
        assert_eq!(found(&store), [("AGENTS.md".into(), 9, 8)]);
        write(&store, topic, 40 * KB + 1);
        assert_eq!(
            found(&store),
            [("AGENTS.md".into(), 9, 8), ("n8s/AGENTS.md".into(), 41, 40)]
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_link_to_a_topic_is_not_told_twice() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        write(&store, "nanonities/topics/n8s/AGENTS.md", 41 * KB);
        std::os::unix::fs::symlink("n8s", dir.path().join(topics::DIR).join("1")).unwrap();
        assert_eq!(found(&store), [("n8s/AGENTS.md".into(), 41, 40)]);
    }
}
