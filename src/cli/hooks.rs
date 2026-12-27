//! The hooks of a chat's session: claude's own, and `edited`, which pi calls
//! too. The harness starts each as a process of its own and gives it the tool
//! call or the line as JSON on stdin; which chat it is comes from the
//! environment n8s started the harness with.
//!
//! A hook never fails the turn: what goes wrong is told on stderr, and the
//! session goes on as if there were no hook.

use anyhow::Result;
use nanonities::app::ctx::Ctx;
use nanonities::app::{relay, shift};
use nanonities::domain::nitty::{ASKING, NittyId, WAITING};
use nanonities::harness::{approve, drive};
use nanonities::store::{Store, notice};
use std::path::{Path, PathBuf};

/// None outside a chat's session.
pub fn chat() -> Option<NittyId> {
    std::env::var("N8S_NITTY").ok()?.parse().ok()
}

fn return_file() -> Option<PathBuf> {
    std::env::var_os("N8S_RETURN").map(PathBuf::from)
}

/// The chat's own folder.
fn chat_dir() -> Option<PathBuf> {
    Some(return_file()?.parent()?.to_path_buf())
}

/// The project of the chat, wherever its session works now.
fn store(cwd: &Path) -> Result<Store> {
    Ok(Store::find(&return_file().unwrap_or_else(|| cwd.to_path_buf()))?)
}

fn input() -> String {
    std::io::read_to_string(std::io::stdin()).unwrap_or_default()
}

fn answer(out: Result<Option<String>>) {
    match out {
        Ok(Some(json)) => println!("{json}"),
        Ok(None) => {}
        Err(e) => eprintln!("n8s: {e:#}"),
    }
}

/// An error lets the prompt through.
pub fn submit(cwd: &Path) {
    let raw = input();
    let judged = |id| shift::claude_submit(&Ctx::new(store(cwd)?)?, id, &raw);
    answer(chat().map_or(Ok(None), judged));
}

/// The turn ended. A driver marks the end itself, once no line is queued.
pub fn stop() {
    if let Some(dir) = chat_dir().filter(|_| !driven()) {
        let _ = std::fs::remove_file(dir.join(ASKING));
        let _ = std::fs::write(dir.join(WAITING), "");
        // Without it the reply is compared when the next line comes.
        let _ = warm();
    }
}

fn warm() -> Option<()> {
    let call: serde_json::Value = serde_json::from_str(&input()).ok()?;
    let transcript = std::fs::read_to_string(call["transcript_path"].as_str()?).ok()?;
    let n = store(&std::env::current_dir().ok()?).ok()?.get(chat()?).ok()?;
    nanonities::harness::thread::warm(&n, &transcript);
    Some(())
}

/// Prints nothing: the decision stays the user's. A driver has the questions
/// of its own chat.
pub fn ask() {
    if let Some(dir) = chat_dir().filter(|_| !driven()) {
        let _ = std::fs::write(dir.join(ASKING), "");
    }
}

fn driven() -> bool {
    std::env::var_os(drive::DRIVEN).is_some()
}

/// On any error the user is asked, or auto mode would run it.
pub fn gate(cwd: &Path) {
    let root = store(cwd).ok().map(|s| s.root);
    answer(Ok(approve::gate(&input(), root.as_deref())));
}

pub fn before_tool() {
    let raw = input();
    answer(Ok(chat_dir().and_then(|dir| relay::before_tool(&dir, &raw))));
}

/// The reason to refuse a large read or a dumping command, or nothing. Pi's
/// `tool_call` calls it before the tool runs. A failure lets the tool run.
pub fn read_guard() {
    let call: serde_json::Value = serde_json::from_str(&input()).unwrap_or_default();
    let cwd = std::env::current_dir().unwrap_or_default();
    if let Some(why) = nanonities::app::read_guard::refuse(&call, &cwd) {
        println!("{why}");
    }
}

/// At worst the chat is not handed over.
pub fn after_tool(cwd: &Path) {
    let raw = input();
    let asked = |id| relay::after_tool(&Ctx::new(store(cwd)?)?, id, &raw);
    answer(chat().map_or(Ok(None), asked));
}

/// At worst the edit is noted back to the session that made it.
pub fn edited(cwd: &Path) {
    let raw = input();
    let noted = |id| -> Result<()> {
        if let Some((path, edit)) = notice::parse_edit(&raw)? {
            let store = store(cwd)?;
            notice::own_edit(&store, &store.get(id)?, &path, &edit)?;
        }
        Ok(())
    };
    answer(chat().map_or(Ok(()), noted).map(|()| None));
}
