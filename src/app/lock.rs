//! `n8s lock <name> -- <command>`: the command runs while this process holds
//! the project's lock of that name, so chats that share something (a test
//! pipeline, a database) take turns. Nothing is locked unless a script or a
//! chat asks.
//!
//! The lock is an OS lock on `.nanonities/locks/<name>.lock`: the kernel
//! frees it when this process ends, however it ends. n8s stays the command's
//! parent and keeps the lock to itself (the file closes on exec), so what the
//! command leaves in the background does not hold it.
//!
//! A chat that waits leaves a file in `.nanonities/locks/waiting/`, locked
//! for as long as it waits: a file nobody locks is left over from a killed
//! process, and is not shown.

use crate::domain::nitty::NittyId;
use crate::store::Store;
use anyhow::{Context, Result, bail};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

const NAME_MAX: usize = 64;
/// How much of a holder's command the others are told.
const COMMAND_MAX: usize = 80;

/// The project of `start`. In a git worktree it is the one of the main
/// working tree, wherever the worktree is, so all of them share the locks.
pub fn store(start: &Path) -> Result<Store> {
    if let Some(main) = in_main_tree(start)
        && let Ok(store) = Store::find(&main)
    {
        return Ok(store);
    }
    Ok(Store::find(start)?)
}

/// Where `start` would be in the main working tree, when it is in a linked
/// worktree: there `.git` is a file naming a git folder with a `commondir`.
fn in_main_tree(start: &Path) -> Option<PathBuf> {
    let top = start.ancestors().find(|d| d.join(".git").exists())?;
    let text = fs::read_to_string(top.join(".git")).ok()?;
    let git = top.join(text.strip_prefix("gitdir:")?.trim());
    let common = fs::read_to_string(git.join("commondir")).ok()?;
    let common = git.join(common.trim()).canonicalize().ok()?;
    Some(common.parent()?.join(start.strip_prefix(top).ok()?))
}

/// A name is a file's name: letters, digits, `-`, `_` and `.`.
fn check(name: &str) -> Result<()> {
    let ok = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    if name.is_empty() || name.len() > NAME_MAX || name.starts_with(['.', '-']) || !name.chars().all(ok) {
        bail!(
            "bad lock name {name:?}: letters, digits, - _ . only, at most {NAME_MAX}, starting with a letter, a digit or _"
        );
    }
    Ok(())
}

fn dir(store: &Store) -> PathBuf {
    store.dir().join("locks")
}

/// Runs `command` under the lock; its exit code, 128 + N when signal N ended
/// it, 127 when it does not exist, 126 when it cannot run, as in a shell.
pub fn run(cwd: &Path, name: &str, command: &[OsString]) -> Result<i32> {
    check(name)?;
    let store = store(cwd)?;
    let (program, args) = command.split_first().context("no command")?;
    let nitty = chat_of(&store);
    let mut lock = acquire(&store, name, nitty)?;
    // Only tells the others who holds it: the lock does not depend on it.
    let _ = lock
        .set_len(0)
        .and_then(|()| lock.write_all(holder(nitty, command).as_bytes()));
    let code = supervise(Command::new(program).args(args));
    let _ = lock.set_len(0);
    match code {
        Ok(code) => Ok(code),
        Err(e) => {
            eprintln!("n8s: {}: {e}", program.display());
            Ok(if e.kind() == ErrorKind::NotFound { 127 } else { 126 })
        }
    }
}

/// The chat this process runs in, if it is one of this project's.
fn chat_of(store: &Store) -> Option<NittyId> {
    let id = std::env::var("N8S_NITTY").ok()?.parse().ok()?;
    if let Some(ret) = std::env::var_os("N8S_RETURN") {
        let theirs = Path::new(&ret).parent()?.canonicalize().ok()?;
        if !theirs.starts_with(store.dir().canonicalize().ok()?) {
            return None;
        }
    }
    Some(id)
}

fn holder(nitty: Option<NittyId>, command: &[OsString]) -> String {
    let line = command
        .iter()
        .map(|a| a.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ");
    let mut short: String = line
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(COMMAND_MAX)
        .collect();
    if line.chars().count() > COMMAND_MAX {
        short.push('…');
    }
    let who = nitty.map(|id| format!("chat {id}, ")).unwrap_or_default();
    format!("{who}pid {}: {short}", std::process::id())
}

fn acquire(store: &Store, name: &str, nitty: Option<NittyId>) -> Result<File> {
    fs::create_dir_all(dir(store))?;
    let path = dir(store).join(format!("{name}.lock"));
    // Never deleted: a second file of the same name would be a second lock.
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path);
    let file = file.with_context(|| format!("opening {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => return Ok(file),
        Err(TryLockError::WouldBlock) => {}
        Err(TryLockError::Error(e)) => return Err(e).with_context(|| format!("locking {}", path.display())),
    }
    let _mark = nitty.map(|id| Mark::new(store, id, name)).transpose()?;
    let mut by = fs::read_to_string(&path).unwrap_or_default();
    if by.is_empty() {
        // The holder has just taken it and not said who it is yet.
        std::thread::sleep(Duration::from_millis(50));
        by = fs::read_to_string(&path).unwrap_or_default();
    }
    let by = if by.is_empty() { "another process" } else { by.as_str() };
    eprintln!("n8s: waiting for lock {name}, held by {by}");
    file.lock().with_context(|| format!("locking {}", path.display()))?;
    Ok(file)
}

/// Says that a chat waits, until dropped; void once its process is gone.
struct Mark {
    path: PathBuf,
    _file: File,
}

impl Mark {
    fn new(store: &Store, nitty: NittyId, name: &str) -> Result<Mark> {
        let dir = dir(store).join("waiting");
        fs::create_dir_all(&dir)?;
        let id = uuid::Uuid::new_v4().to_string();
        // Renamed into view once locked, so it is never seen as left over.
        let (new, path) = (dir.join(format!(".{id}")), dir.join(&id));
        let mut file = File::create(&new)?;
        file.lock()?;
        write!(file, "{nitty} {name}")?;
        fs::rename(&new, &path)?;
        Ok(Mark { path, _file: file })
    }
}

impl Drop for Mark {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// The chats that wait now, each with the lock's name. Removes the files
/// killed processes left.
pub fn waiting(store: &Store) -> Vec<(NittyId, String)> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir(store).join("waiting")).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(mut file) = File::open(entry.path()) else {
            continue;
        };
        if file.try_lock_shared().is_ok() {
            let _ = fs::remove_file(entry.path());
            continue;
        }
        let mut text = String::new();
        if file.read_to_string(&mut text).is_ok()
            && let Some((id, name)) = text.split_once(' ')
            && let Ok(id) = id.parse()
        {
            out.push((id, name.to_string()));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The command's pid while it runs, for the signal handler; and a signal
/// that came before the pid was known.
static CHILD: AtomicI32 = AtomicI32::new(0);
static EARLY: AtomicI32 = AtomicI32::new(0);

extern "C" fn forward(sig: libc::c_int, info: *mut libc::siginfo_t, _: *mut libc::c_void) {
    // Sent by the kernel (ctrl+c): the terminal gave it to the command too.
    // SAFETY: the kernel passes a valid siginfo with SA_SIGINFO.
    if cfg!(target_os = "linux") && unsafe { (*info).si_code } > 0 {
        return;
    }
    match CHILD.load(Ordering::SeqCst) {
        0 => EARLY.store(sig, Ordering::SeqCst),
        // SAFETY: kill is async-signal-safe.
        pid => drop(unsafe { libc::kill(pid, sig) }),
    }
}

/// Runs the command to its end with this process's terminal and files, and
/// hands it the signals this process gets.
fn supervise(command: &mut Command) -> std::io::Result<i32> {
    for sig in [
        libc::SIGHUP,
        libc::SIGINT,
        libc::SIGQUIT,
        libc::SIGTERM,
        libc::SIGUSR1,
        libc::SIGUSR2,
    ] {
        // SAFETY: plain sigaction calls on zeroed structs; `forward` only
        // uses atomics and kill.
        unsafe {
            let mut old: libc::sigaction = std::mem::zeroed();
            libc::sigaction(sig, std::ptr::null(), &mut old);
            // Ignored on purpose (nohup): the command must inherit that.
            if old.sa_sigaction == libc::SIG_IGN {
                continue;
            }
            let mut new: libc::sigaction = std::mem::zeroed();
            new.sa_sigaction = forward as extern "C" fn(_, _, _) as libc::sighandler_t;
            new.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
            libc::sigaction(sig, &new, std::ptr::null_mut());
        }
    }
    // If n8s is killed outright the lock is free, so the command must stop.
    #[cfg(target_os = "linux")]
    {
        let me = std::process::id() as libc::pid_t;
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::getppid() != me {
                    libc::_exit(1);
                }
                Ok(())
            });
        }
    }
    let mut child = command.spawn()?;
    let pid = child.id() as libc::pid_t;
    CHILD.store(pid, Ordering::SeqCst);
    let early = EARLY.load(Ordering::SeqCst);
    // SAFETY: the child is not reaped yet, so the pid is its own.
    unsafe {
        if early != 0 {
            libc::kill(pid, early);
        }
        // Wait without reaping, so no signal goes to a pid used again.
        let mut info: libc::siginfo_t = std::mem::zeroed();
        while libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT) != 0
            && std::io::Error::last_os_error().kind() == ErrorKind::Interrupted
        {}
    }
    // Nothing to hand a signal to any more: it waits in EARLY, unused.
    CHILD.store(0, Ordering::SeqCst);
    let status = child.wait()?;
    Ok(status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_plain_file_names() {
        for good in ["pipeline", "db-1", "a.b_c", "_x"] {
            assert!(check(good).is_ok(), "{good}");
        }
        let long = "a".repeat(NAME_MAX + 1);
        for bad in [
            "", ".", "..", "../x", "a/b", "/etc", ".x", "-x", "a b", "a\n", "é", &long,
        ] {
            assert!(check(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_mark_counts_only_while_its_file_is_locked() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::init(tmp.path()).unwrap();
        assert!(waiting(&store).is_empty());
        let mark = Mark::new(&store, NittyId(7), "db").unwrap();
        let left = dir(&store).join("waiting/left-over");
        fs::write(&left, "8 db").unwrap();
        assert_eq!(waiting(&store), [(NittyId(7), "db".to_string())]);
        assert!(!left.exists());
        drop(mark);
        assert!(waiting(&store).is_empty());
    }

    #[test]
    fn the_holder_is_one_short_line() {
        let line = holder(
            Some(NittyId(3)),
            &["sh".into(), "-c".into(), format!("a\nb{}", "x".repeat(200)).into()],
        );
        assert!(
            line.starts_with("chat 3, pid ") && line.contains(": sh -c a bxx") && line.ends_with('…'),
            "{line}"
        );
        assert!(!line.contains('\n'));
    }
}
