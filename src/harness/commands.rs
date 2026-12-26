//! The slash commands each harness said it has, kept for the list in the
//! input (`.nanonities/commands-<harness>.json`): a new chat has no process to
//! ask yet.

use crate::domain::harness::Harness;
use crate::domain::slash::Slash;
use crate::store::Store;
use anyhow::{Context, Result};
use std::fs;
use std::path::PathBuf;

fn path(store: &Store, harness: Harness) -> PathBuf {
    store.dir().join(format!("commands-{harness}.json"))
}

/// Whole or not at all: it is read while it is written.
pub fn save(store: &Store, harness: Harness, all: &[Slash]) -> Result<()> {
    let to = path(store, harness);
    let tmp = to.with_extension(format!("{}.new", std::process::id()));
    fs::write(&tmp, serde_json::to_string(all)?).with_context(|| format!("writing {}", tmp.display()))?;
    fs::rename(&tmp, &to).with_context(|| format!("writing {}", to.display()))
}

/// None before the harness ran in this project.
pub fn load(store: &Store, harness: Harness) -> Vec<Slash> {
    fs::read_to_string(path(store, harness))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}
