//! The one rule that ends the process of every harness: SIGTERM, some seconds
//! of waiting, then SIGKILL. It waits, so a pane that draws calls it on a
//! thread of its own.

use anyhow::{Context, Result};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

/// How long a harness told to end may take before it is killed.
pub const GRACE: Duration = Duration::from_secs(5);
/// How long a killed process may take to be gone.
const REAPED: Duration = Duration::from_secs(1);
const LOOK: Duration = Duration::from_millis(20);

/// Ends a harness that is another process's child; false when it is still
/// there.
pub fn end(pid: u32) -> bool {
    apply(pid, GRACE, || !signal(pid, 0))
}

/// Ends our own child, which is then waited for.
pub fn end_child(child: &mut Child) -> bool {
    apply(child.id(), GRACE, || !matches!(child.try_wait(), Ok(None)))
}

fn apply(pid: u32, grace: Duration, mut gone: impl FnMut() -> bool) -> bool {
    for (sig, patience) in [(libc::SIGTERM, grace), (libc::SIGKILL, REAPED)] {
        // Looked at first: a pid that is free again may become another's.
        if gone() {
            return true;
        }
        signal(pid, sig);
        let told = Instant::now();
        while told.elapsed() < patience {
            if gone() {
                return true;
            }
            std::thread::sleep(LOOK);
        }
    }
    gone()
}

/// Whether the signal could be sent; 0 only asks if the process is there.
fn signal(pid: u32, sig: libc::c_int) -> bool {
    // 0 and negative numbers name whole groups of processes.
    let Some(pid) = libc::pid_t::try_from(pid).ok().filter(|p| *p > 1) else {
        return false;
    };
    // SAFETY: a plain signal to one process.
    unsafe { libc::kill(pid, sig) == 0 }
}

/// The processes `pid` started: of a pane's process, its harness.
pub fn children(pid: u32) -> Result<Vec<u32>> {
    let out = Command::new("pgrep")
        .args(["-P", &pid.to_string()])
        .output()
        .context("running pgrep")?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::ExitStatusExt;
    use std::process::Stdio;

    /// A shell that has set its traps.
    fn sh(script: &str) -> Child {
        let mut c = Command::new("sh")
            .args(["-c", &format!("{script}; echo; while :; do sleep 0.05; done")])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        BufReader::new(c.stdout.as_mut().unwrap())
            .read_line(&mut String::new())
            .unwrap();
        c
    }

    #[test]
    fn one_that_listens_ends_by_itself() {
        let mut c = sh("trap 'exit 7' TERM");
        let started = Instant::now();
        assert!(end_child(&mut c));
        assert!(started.elapsed() < GRACE);
        assert_eq!(c.wait().unwrap().code(), Some(7));
    }

    #[test]
    fn one_that_ignores_it_is_killed_after_the_wait() {
        let mut c = sh("trap '' TERM");
        let started = Instant::now();
        let grace = Duration::from_millis(300);
        assert!(apply(c.id(), grace, || !matches!(c.try_wait(), Ok(None))));
        assert!(started.elapsed() >= grace);
        assert_eq!(c.wait().unwrap().signal(), Some(libc::SIGKILL));
    }

    #[test]
    fn a_process_that_is_gone_or_is_a_group_gets_nothing() {
        let mut c = Command::new("true").spawn().unwrap();
        c.wait().unwrap();
        assert!(end(c.id()));
        assert!(!signal(0, 0) && !signal(u32::MAX, 0));
    }
}
