//! How alike two texts are: the cosine of their embeddings, made on this
//! machine. What a score means: `classify.rs`.
//!
//! The model is too large to load for every line, so one background process
//! holds it for all projects (`embedding/server.rs`) and is asked over a
//! socket. It starts by itself and ends when nobody asks. A score may be
//! missing: the model is being downloaded, or there was no time. Whoever asks
//! does then what is safe.

pub mod model;
pub mod server;
mod vectors;

use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// The model's name, which changes with it.
pub const MODEL: &str = model::NAME;
/// Turned off with `N8S_SIMILARITY=off`: no line is cut by its subject then.
pub const SWITCH: &str = "N8S_SIMILARITY";

/// The time for a line of the user, whose answer decides where it goes.
pub const FOR_A_LINE: Duration = Duration::from_secs(2);
/// The time where a screen waits.
pub const FOR_A_SCREEN: Duration = Duration::from_millis(300);

/// How often typing asks for the model: far less than the process idles.
const PRELOAD_EVERY: Duration = Duration::from_mins(1);

/// Only the start of a text is read: more made no better match, and takes
/// longer.
const READ: usize = 300;

/// The texts one question may leave to be made for the next ones.
const LEFT_FOR_LATER: usize = 300;

/// What is asked, as one line of JSON.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Ask {
    /// None: the texts are only made, for a question to come.
    line: Option<String>,
    texts: Vec<String>,
    /// How many of the texts, from the first, are waited for.
    need: usize,
    /// In milliseconds.
    within: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Told {
    scores: Vec<Option<f32>>,
    /// What is missing comes by itself: asking again helps.
    later: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Alike {
    /// Of each text; none where it was not made in time.
    Scores(Vec<Option<f32>>),
    /// The model is being downloaded or loaded.
    Later,
    /// There is no model, and none to wait for.
    Never,
}

/// The binary that is started for the background process.
static BINARY: OnceLock<PathBuf> = OnceLock::new();

/// Without this nothing is asked nor started: only the `n8s` binary says it,
/// so a library test never reaches the user's process.
pub fn enable(binary: PathBuf) {
    if std::env::var_os(SWITCH).is_none_or(|v| v != "off") {
        let _ = BINARY.set(binary);
    }
}

/// False when it is turned off: no score is on its way then.
pub fn enabled() -> bool {
    BINARY.get().is_some()
}

/// The start of a text, as the model reads it.
pub fn start_of(text: &str) -> String {
    let start: String = text.trim().chars().take(READ).collect();
    start.trim().to_string()
}

/// How alike `line` is to each of `texts`. It waits for the first `need` of
/// them, at most `within`; the others are given if they were made before.
pub fn scores(line: &str, texts: &[String], need: usize, within: Duration) -> Alike {
    let ask = Ask {
        line: Some(start_of(line)),
        texts: texts.iter().map(|t| start_of(t)).collect(),
        need,
        ..Ask::default()
    };
    match send(ask, within) {
        Ok(told) if !texts.is_empty() && told.scores.len() == texts.len() => Alike::Scores(told.scores),
        Ok(told) if told.later => Alike::Later,
        Ok(_) | Err(Missing::Process) => Alike::Never,
        Err(Missing::Answer) => Alike::Later,
    }
}

/// Has `texts` made for a question to come; nothing is waited for.
pub fn warm(texts: &[String]) {
    let ask = Ask {
        texts: texts.iter().map(|t| start_of(t)).collect(),
        ..Ask::default()
    };
    if !texts.is_empty() {
        // Without it the texts are made when they are asked for.
        let _ = send(ask, FOR_A_SCREEN);
    }
}

/// Has the model loaded, in the background, for a line that is about to come:
/// n8s opens, or the user types. Cheap enough for every key.
pub fn preload() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    if BINARY.get().is_none() {
        return;
    }
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if due(*last, Instant::now()) {
        *last = Some(Instant::now());
        // A question about nothing: it starts the process, or keeps it.
        std::thread::spawn(|| send(Ask::default(), FOR_A_LINE).is_ok());
    }
}

fn due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|l| now.saturating_duration_since(l) >= PRELOAD_EVERY)
}

/// Why there is no answer.
enum Missing {
    /// No process can be reached: asking again does not help.
    Process,
    /// It did not come in time.
    Answer,
}

fn send(mut ask: Ask, within: Duration) -> Result<Told, Missing> {
    let until = Instant::now() + within;
    let binary = BINARY.get().ok_or(Missing::Process)?;
    let socket = server::socket().ok_or(Missing::Process)?;
    let to = match UnixStream::connect(&socket) {
        Ok(s) => s,
        Err(_) => started(binary, &socket, until)?,
    };
    // What is left of the time, if it had to be started first.
    let left = until.saturating_duration_since(Instant::now());
    ask.within = u64::try_from(left.as_millis()).unwrap_or(u64::MAX);
    exchange(to, &ask, left).ok_or(Missing::Answer)
}

fn exchange(mut to: UnixStream, ask: &Ask, within: Duration) -> Option<Told> {
    // A little longer than it was given: it answers at its own deadline.
    let patience = Some(within + Duration::from_millis(200));
    to.set_read_timeout(patience).ok()?;
    to.set_write_timeout(patience).ok()?;
    let mut text = serde_json::to_string(ask).ok()?;
    text.push('\n');
    to.write_all(text.as_bytes()).ok()?;
    let mut answer = String::new();
    BufReader::new(to).read_line(&mut answer).ok()?;
    serde_json::from_str(&answer).ok()
}

/// Starts the background process and waits until it listens.
fn started(binary: &Path, socket: &Path, until: Instant) -> Result<UnixStream, Missing> {
    use std::os::unix::process::CommandExt;
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let mut command = Command::new(binary);
    command
        .arg("similarity")
        .current_dir("/")
        .env("RAYON_NUM_THREADS", model::THREADS.min(cores).to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: only setsid, which is async-signal-safe. In its own session it
    // outlives the pane or the hook that needed it first.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = command.spawn().map_err(|_| Missing::Process)?;
    let out = loop {
        if let Ok(s) = UnixStream::connect(socket) {
            break Ok(s);
        }
        // One that ends well found another one running, which listens soon.
        if child.try_wait().is_ok_and(|s| s.is_some_and(|s| !s.success())) {
            break Err(Missing::Process);
        }
        if Instant::now() >= until {
            break Err(Missing::Answer);
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    std::thread::spawn(move || child.wait());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_test_asks_no_process() {
        assert_eq!(scores("a", &["b".into()], 1, FOR_A_LINE), Alike::Never);
    }

    #[test]
    fn typing_asks_for_the_model_once_a_minute() {
        let start = Instant::now();
        assert!(due(None, start));
        assert!(!due(Some(start), start + Duration::from_secs(59)));
        assert!(due(Some(start), start + PRELOAD_EVERY));
    }

    #[test]
    fn only_the_start_of_a_text_is_read() {
        assert_eq!(start_of("  a b \n"), "a b");
        assert_eq!(start_of(&"é".repeat(400)).chars().count(), READ);
    }
}
