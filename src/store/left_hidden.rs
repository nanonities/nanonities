//! Whether the left pane is hidden to a strip: a file that is there while it
//! is, so that the next start finds it as it was left.

use crate::store::Store;
use crate::store::error::{OnFile, Result};
use std::fs;
use std::io::ErrorKind;

const HIDDEN: &str = "left-hidden";

pub fn is_hidden(store: &Store) -> bool {
    store.dir().join(HIDDEN).exists()
}

pub fn set_hidden(store: &Store, hidden: bool) -> Result<()> {
    let path = store.dir().join(HIDDEN);
    if hidden {
        return fs::write(&path, "").on("writing", &path);
    }
    match fs::remove_file(&path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e).on("removing", &path),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_remembered_until_it_is_shown() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        assert!(!is_hidden(&store));
        set_hidden(&store, false).unwrap();
        for _ in 0..2 {
            set_hidden(&store, true).unwrap();
        }
        assert!(is_hidden(&Store {
            root: store.root.clone()
        }));
        set_hidden(&store, false).unwrap();
        assert!(!is_hidden(&store));
    }
}
