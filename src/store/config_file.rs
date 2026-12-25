//! The configuration's files: where the global one is, reading a layer,
//! and changing one key.

use crate::domain::config::{CONFIG_ENV, Layer};
use crate::store::error::{Error, OnFile, Result};
use std::fs;
use std::path::{Path, PathBuf};

/// `$N8S_CONFIG`, else `$XDG_CONFIG_HOME/nanonities/config.toml`, else
/// `~/.config/nanonities/config.toml`.
pub fn global_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(CONFIG_ENV).filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let base = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(std::env::var_os("HOME")?).join(".config"),
    };
    Some(base.join("nanonities").join("config.toml"))
}

/// The configuration `text` with `key` at `new`, as TOML writes it; `change`
/// does the same to the parsed one. Nothing else in the text changes, its
/// comments included; what cannot be changed that way is an error.
pub(crate) fn set_key(text: &str, key: &str, new: &str, change: impl FnOnce(&mut Layer)) -> Result<String> {
    let mut lines: Vec<String> = text.split_inclusive('\n').map(String::from).collect();
    let trimmed = |l: &String| l.trim_start().to_string();
    // The key belongs to no table: it stands before the first one.
    let top = lines
        .iter()
        .position(|l| trimmed(l).starts_with('['))
        .unwrap_or(lines.len());
    let value = |l: &str| {
        Some(
            l.trim_start()
                .strip_prefix(key)?
                .trim_start()
                .strip_prefix('=')?
                .trim_start()
                .to_string(),
        )
    };
    if let Some((line, old)) = lines[..top].iter_mut().find_map(|l| value(l).map(|v| (l, v))) {
        let end = match old.chars().next().filter(|c| matches!(c, '"' | '\'')) {
            Some(quote) => {
                old[1..]
                    .find(quote)
                    .ok_or_else(|| Error::NotOnOneLine(key.to_string()))?
                    + 2
            }
            None => old.find(|c: char| c.is_whitespace() || c == '#').unwrap_or(old.len()),
        };
        let before = line.len() - old.len();
        line.replace_range(before..before + end, new);
    } else {
        // After the last key, so that a comment above a table stays with it.
        let at = lines[..top]
            .iter()
            .rposition(|l| !trimmed(l).is_empty() && !trimmed(l).starts_with('#'))
            .map_or(top, |i| i + 1);
        if let Some(l) = at.checked_sub(1).map(|i| &mut lines[i]).filter(|l| !l.ends_with('\n')) {
            l.push('\n');
        }
        lines.insert(at, format!("{key} = {new}\n"));
    }
    let out = lines.concat();
    let mut want: Layer = toml::from_str(text).map_err(|e| Error::BadConfig(e.into()))?;
    change(&mut want);
    if !toml::from_str::<Layer>(&out).is_ok_and(|l| l == want) {
        return Err(Error::CannotChange(key.to_string()));
    }
    Ok(out)
}

/// Whole or not at all: other processes read it at any time.
pub(crate) fn write_config(path: &Path, text: &str) -> Result<()> {
    // Followed, or a link would be replaced by a file.
    let path = path.canonicalize().unwrap_or(path.to_path_buf());
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).on("creating", dir)?;
    }
    let tmp = path.with_extension("toml.new");
    fs::write(&tmp, text).on("writing", &tmp)?;
    fs::rename(&tmp, &path).on("writing", &path)
}

impl Layer {
    /// Reads a layer from a TOML file; a missing file is an empty layer.
    pub fn load(path: &Path) -> Result<Layer> {
        if !path.exists() {
            return Ok(Layer::default());
        }
        let text = std::fs::read_to_string(path).on("reading", path)?;
        toml::from_str(&text).map_err(|why| Error::Toml {
            doing: "parsing",
            path: path.to_path_buf(),
            why: why.into(),
        })
    }
}
