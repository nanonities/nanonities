//! The background process that holds the model: one for all projects of the
//! user. It makes one vector at a time: first for a line that waits, then for
//! the reply a line may answer next, then for the older texts.

use super::vectors::{Key, Vectors, key};
use super::{Ask, LEFT_FOR_LATER, Told, model};
use crate::store::error::{Error, OnFile, Result};
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// It ends after this long without a question, and frees its memory.
const IDLE: Duration = Duration::from_mins(10);
/// So long it says that there is no model, before the next one tries again.
const FAILED: Duration = Duration::from_mins(1);
/// The older texts that may wait to be made.
const MOST_OLD: usize = 3000;

fn dir() -> Option<PathBuf> {
    let set = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let cache = set("XDG_CACHE_HOME").or_else(|| Some(set("HOME")?.join(".cache")))?;
    Some(cache.join("nanonities"))
}

/// Its name says which model answers: another build may use another one.
pub(super) fn socket() -> Option<PathBuf> {
    Some(dir()?.join(format!("{}.sock", model::NAME)))
}

/// Which file is at `path` now; a build puts another one there.
fn file_at(path: &Path) -> Option<(u64, u64, i64, i64)> {
    let m = fs::metadata(path).ok()?;
    Some((m.dev(), m.ino(), m.mtime(), m.mtime_nsec()))
}

/// The binary of this process, as it was when the process started.
struct Binary {
    path: PathBuf,
    was: (u64, u64, i64, i64),
}

impl Binary {
    fn at(path: PathBuf) -> Option<Binary> {
        let was = file_at(&path)?;
        Some(Binary { path, was })
    }

    /// Whether a new build took its place. While it is missing, none has yet.
    fn replaced(&self) -> bool {
        file_at(&self.path).is_some_and(|now| now != self.was)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Model {
    #[default]
    Downloading,
    Loading,
    Ready,
    Failed,
}

#[derive(Default)]
struct State {
    model: Model,
    vectors: Vectors,
    /// To be made, the most urgent first: [`Ask::need`], a reply, the rest.
    queues: [VecDeque<(Key, String)>; 3],
}

impl State {
    /// The next text without a vector.
    fn next(&mut self) -> Option<(Key, String)> {
        for q in &mut self.queues {
            while let Some((k, t)) = q.pop_front() {
                if self.vectors.get(k).is_none() {
                    return Some((k, t));
                }
            }
        }
        None
    }

    fn queue(&mut self, which: usize, texts: impl Iterator<Item = (Key, String)>) {
        for (k, t) in texts {
            if !t.is_empty() && self.vectors.get(k).is_none() && !self.queues[which].iter().any(|(q, _)| *q == k) {
                self.queues[which].push_back((k, t));
            }
        }
    }

    fn told(&self, line: Key, keys: &[Key]) -> Told {
        let line = self.vectors.get(line);
        let scores: Vec<Option<f32>> = keys.iter().map(|k| Some(line?.cosine(self.vectors.get(*k)?))).collect();
        Told { scores, later: true }
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    /// A vector was made, a text was queued, or the model changed.
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, model: Model) {
        self.lock().model = model;
        self.changed.notify_all();
    }

    fn answer(&self, ask: Ask) -> Told {
        let until = Instant::now() + Duration::from_millis(ask.within);
        let texts: Vec<(Key, String)> = ask.texts.into_iter().map(|t| (key(&t), t)).collect();
        let mut s = self.lock();
        let Some(line) = ask.line else {
            s.queue(1, texts.into_iter());
            self.changed.notify_all();
            return Told::default();
        };
        let line = (key(&line), line);
        let keys: Vec<Key> = texts.iter().map(|(k, _)| *k).collect();
        let need = ask.need.min(keys.len());
        let waited: Vec<Key> = std::iter::once(&line)
            .chain(&texts[..need])
            .filter(|(_, t)| !t.is_empty())
            .map(|(k, _)| *k)
            .collect();
        let mut texts = texts.into_iter();
        s.queue(0, std::iter::once(line.clone()).chain(texts.by_ref().take(need)));
        let free = MOST_OLD.saturating_sub(s.queues[2].len()).min(LEFT_FOR_LATER);
        let old: Vec<_> = texts.filter(|(k, _)| s.vectors.get(*k).is_none()).take(free).collect();
        s.queue(2, old.into_iter());
        self.changed.notify_all();
        loop {
            match s.model {
                Model::Failed => return Told::default(),
                Model::Downloading => {
                    return Told {
                        later: true,
                        ..Told::default()
                    };
                }
                Model::Ready if waited.iter().all(|k| s.vectors.get(*k).is_some()) => break,
                Model::Ready | Model::Loading => {}
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            s = self
                .changed
                .wait_timeout(s, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        s.told(line.0, &keys)
    }

    /// Makes what is queued, one text at a time, until nothing is and `idle`
    /// says so. `replaced` ends it also with texts left, which are made when
    /// they are asked for again: a busy process would never be idle.
    fn work(&self, embed: &mut model::Embed, replaced: impl Fn() -> bool, idle: impl Fn() -> bool) {
        let mut s = self.lock();
        loop {
            if replaced() {
                return;
            }
            if let Some((k, text)) = s.next() {
                drop(s);
                let made = embed(&text);
                s = self.lock();
                // One that cannot be made is like no other.
                s.vectors.add(k, &made.unwrap_or_default());
                self.changed.notify_all();
            } else if idle() {
                return;
            } else {
                s = self
                    .changed
                    .wait_timeout(s, Duration::from_secs(1))
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
        }
    }
}

fn serve(shared: &Shared, stream: UnixStream) -> std::io::Result<()> {
    let limit = Some(Duration::from_secs(5));
    stream.set_read_timeout(limit)?;
    stream.set_write_timeout(limit)?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line)?;
    let ask: Ask = serde_json::from_str(&line)?;
    let mut told = serde_json::to_string(&shared.answer(ask))?;
    told.push('\n');
    (&stream).write_all(told.as_bytes())
}

/// The process: `n8s similarity`. It returns at once when another one runs. It
/// ends when its binary is replaced, and the next question starts the new one.
pub fn run() -> Result<()> {
    let binary = std::env::current_exe().ok().and_then(Binary::at);
    let dir = dir().ok_or(Error::NoCache)?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .on("creating", &dir)?;
    let lock = dir.join(format!("{}.lock", model::NAME));
    // Held until the process ends.
    let held = File::create(&lock).on("creating", &lock)?;
    if held.try_lock().is_err() {
        return Ok(());
    }
    // SAFETY: only this process's own priority changes.
    unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 10) };
    let shared = Arc::new(Shared::default());
    {
        let mut s = shared.lock();
        s.vectors = Vectors::open(&dir.join(format!("{}.vectors", model::NAME)));
        if model::downloaded() {
            s.model = Model::Loading;
        }
    }
    let socket = socket().ok_or(Error::NoCache)?;
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).on("listening on", &socket)?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).on("changing", &socket)?;
    let asked = Arc::new(Mutex::new(Instant::now()));
    {
        let (shared, asked) = (Arc::clone(&shared), Arc::clone(&asked));
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                *asked.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
                let shared = Arc::clone(&shared);
                std::thread::spawn(move || serve(&shared, stream));
            }
        });
    }
    let failed = dir.join("similarity-error");
    let out = match model::load() {
        Ok(mut embed) => {
            let _ = fs::remove_file(&failed);
            shared.set(Model::Ready);
            let replaced = || binary.as_ref().is_some_and(Binary::replaced);
            let idle = || asked.lock().unwrap_or_else(PoisonError::into_inner).elapsed() >= IDLE;
            shared.work(&mut embed, replaced, idle);
            Ok(())
        }
        Err(why) => {
            // Nobody reads what this process prints.
            let _ = fs::write(&failed, format!("{why}\n"));
            shared.set(Model::Failed);
            std::thread::sleep(FAILED);
            Err(Error::Model(why))
        }
    };
    let _ = fs::remove_file(&socket);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two texts with the same first letter are the same.
    fn fake(made: &Arc<Mutex<Vec<String>>>) -> model::Embed {
        let made = Arc::clone(made);
        Box::new(move |t| {
            made.lock().unwrap().push(t.to_string());
            let mut v = vec![0.0; super::super::vectors::SIZE];
            v[usize::from(t.as_bytes()[0])] = 1.0;
            Ok(v)
        })
    }

    fn ask(line: Option<&str>, texts: &[&str], need: usize, within: u64) -> Ask {
        Ask {
            line: line.map(Into::into),
            texts: texts.iter().map(ToString::to_string).collect(),
            need,
            within,
        }
    }

    #[test]
    fn a_line_goes_before_a_reply_and_that_before_the_old_texts() {
        let shared = Arc::new(Shared::default());
        shared.set(Model::Ready);
        let made = Arc::new(Mutex::new(Vec::new()));
        let old = shared.answer(ask(Some("line"), &["lone", "other", "old"], 1, 0));
        assert_eq!((old.scores, old.later), (vec![None; 3], true), "nothing is made yet");
        assert!(shared.answer(ask(None, &["reply"], 0, 0)).scores.is_empty());
        // It ends when nothing is left.
        shared.work(&mut fake(&made), || false, || true);
        assert_eq!(*made.lock().unwrap(), ["line", "lone", "reply", "other", "old"]);
        let told = shared.answer(ask(Some("line"), &["lone", "other", ""], 3, 60_000));
        assert_eq!(told.scores, [Some(1.0), Some(0.0), None]);
    }

    #[test]
    fn a_busy_process_ends_when_its_binary_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("n8s");
        fs::write(&path, "old").unwrap();
        let binary = Binary::at(path.clone()).unwrap();
        assert!(!binary.replaced());
        fs::rename(&path, dir.path().join("kept")).unwrap();
        assert!(!binary.replaced(), "a build is still writing the new one");
        fs::write(&path, "new").unwrap();
        assert!(binary.replaced());

        let shared = Shared::default();
        shared.set(Model::Ready);
        shared.answer(ask(Some("line"), &["text"], 1, 0));
        let made = Arc::new(Mutex::new(Vec::new()));
        shared.work(&mut fake(&made), || binary.replaced(), || false);
        assert!(made.lock().unwrap().is_empty());
    }

    #[test]
    fn a_model_on_its_way_is_told_at_once_and_one_that_failed_too() {
        let shared = Shared::default();
        let at = Instant::now();
        let told = shared.answer(ask(Some("l"), &["x"], 1, 60_000));
        assert_eq!((told.scores.len(), told.later), (0, true));
        shared.set(Model::Failed);
        let told = shared.answer(ask(Some("l"), &["x"], 1, 60_000));
        assert_eq!((told.scores.len(), told.later), (0, false));
        assert!(at.elapsed() < Duration::from_secs(5));
    }
}
