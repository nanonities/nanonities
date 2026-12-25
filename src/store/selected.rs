//! The chat selected in the sidebar, in a file: the composer's lines go to it.

use crate::domain::nitty::NittyId;
use crate::store::Store;
use crate::store::error::{OnFile, Result};
use std::fs;
use std::path::PathBuf;

/// The selected nitty's id, under `.nanonities/`.
pub const SELECTED: &str = "selected";

pub fn selected_path(store: &Store) -> PathBuf {
    store.dir().join(SELECTED)
}

/// Tells the other panes which nitty is selected; writes only a change.
pub fn select(store: &Store, id: Option<NittyId>) -> Result<()> {
    let text = id.map(|i| i.to_string()).unwrap_or_default();
    let path = selected_path(store);
    if fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
        fs::write(&path, text).on("writing", &path)?;
    }
    Ok(())
}
