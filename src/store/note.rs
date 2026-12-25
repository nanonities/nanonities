//! `n8s note <chat> <text>`: a message queued for one chat. The hook that
//! adds the notice adds it after the chat's next line, once; nothing is
//! sent while the user is not writing. On reopen or resume the first
//! message passes the same hook, so a closed chat gets its notes then.

use crate::domain::nitty::Nitty;
use crate::domain::turn::NOTE_MARK;
use crate::store;
use crate::store::error::{Error, OnFile, Result};
use std::fs;
use std::io::Write;

/// The queue in the nitty's folder: one JSON string per line, oldest first.
pub const NOTES: &str = "notes.jsonl";

/// Adds a note at the end of nitty `n`'s queue.
pub fn queue(n: &Nitty, text: &str) -> Result<()> {
    let text = text.trim();
    if text.is_empty() {
        return Err(Error::EmptyNote);
    }
    let _lock = store::lock(n)?;
    let path = n.file(NOTES);
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .on("writing", &path)?;
    f.write_all(format!("{}\n", serde_json::to_string(text)?).as_bytes())
        .on("writing", &path)?;
    Ok(())
}

/// The queued notes as added after a line, oldest first; the queue is then
/// empty. Under the same lock as [`queue`], so a note queued meanwhile
/// stays for the next line.
pub fn take(n: &Nitty) -> Result<Option<String>> {
    let path = n.file(NOTES);
    if !path.exists() {
        return Ok(None);
    }
    let _lock = store::lock(n)?;
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        // Another line took them.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).on("reading", &path),
    };
    let notes: Vec<String> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|_| l.to_string()))
        .map(|t: String| format!("{NOTE_MARK} left for this chat with `n8s note`, not part of the line above:\n{t}"))
        .collect();
    fs::remove_file(&path).on("removing", &path)?;
    Ok((!notes.is_empty()).then(|| notes.join("\n\n")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::turn::{self, NOTE_MARK};
    use crate::store::Store;

    #[test]
    fn notes_keep_their_order_and_are_given_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let n = store.create(None, "c", "").unwrap();
        assert_eq!(take(&n).unwrap(), None);
        assert!(queue(&n, "  ").is_err());
        queue(&n, "first\nin two lines").unwrap();
        queue(&n, "second").unwrap();
        let note = take(&n).unwrap().unwrap();
        assert!(note.starts_with(NOTE_MARK), "{note}");
        assert_eq!(note.matches(NOTE_MARK).count(), 2);
        assert!(
            note.find("first\nin two lines").unwrap() < note.find("second").unwrap(),
            "{note}"
        );
        assert_eq!(take(&n).unwrap(), None);
        assert_eq!(turn::strip(&format!("go on\n\n{note}")), "go on");
    }

    #[test]
    fn a_note_queued_during_a_delivery_is_not_lost() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let n = store.create(None, "c", "").unwrap();
        let writer = {
            let n = n.clone();
            std::thread::spawn(move || (0..200).for_each(|i| queue(&n, &format!("note-{i};")).unwrap()))
        };
        let mut got = String::new();
        while !writer.is_finished() {
            got.extend(take(&n).unwrap());
        }
        writer.join().unwrap();
        got.extend(take(&n).unwrap());
        let ids: Vec<usize> = got
            .lines()
            .filter_map(|l| l.strip_prefix("note-")?.split(';').next()?.parse().ok())
            .collect();
        assert_eq!(ids, (0..200).collect::<Vec<_>>());
    }
}
