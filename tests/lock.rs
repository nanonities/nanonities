//! `n8s lock`: real processes contending for one lock.

mod common;

use common::wait_for;
use nanonities::app::lock::waiting;
use nanonities::app::run;
use nanonities::domain::nitty::NittyId;
use nanonities::store::Store;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};

/// `n8s lock db -- sh -c <script>`, in `cwd`, as chat `id` if given.
fn lock(cwd: &Path, id: Option<NittyId>, script: &str) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_n8s"));
    c.args(["lock", "db", "--", "sh", "-c", script]).current_dir(cwd);
    if let Some(id) = id {
        c.env("N8S_NITTY", id.to_string());
    }
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    c
}

fn project() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::init(dir.path()).unwrap();
    (dir, store)
}

fn signal(child: &Child, sig: &str) {
    assert!(
        Command::new("kill")
            .args([sig, &child.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
}

/// Holds the lock until the file `go` exists.
fn hold(cwd: &Path, dir: &Path) -> Child {
    let child = lock(
        cwd,
        Some(NittyId(1)),
        &format!(
            "cd '{}'; : > held; while [ ! -e go ]; do sleep 0.02; done; echo 1 >> order",
            dir.display()
        ),
    )
    .spawn()
    .unwrap();
    wait_for("the holder", || dir.join("held").exists());
    child
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn the_second_waits_and_says_so_once() {
    let (dir, store) = project();
    let mut first = hold(dir.path(), dir.path());
    let second = lock(dir.path(), Some(NittyId(2)), "echo 2 >> order; echo out")
        .spawn()
        .unwrap();
    wait_for("the mark", || waiting(&store) == [(NittyId(2), "db".to_string())]);
    assert!(!dir.path().join("order").exists());
    fs::write(dir.path().join("go"), "").unwrap();
    assert!(first.wait().unwrap().success());
    let out = second.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(text(&out.stdout), "out\n");
    let err = text(&out.stderr);
    assert!(
        err.starts_with("n8s: waiting for lock db, held by chat 1, pid ") && err.lines().count() == 1,
        "{err}"
    );
    assert_eq!(fs::read_to_string(dir.path().join("order")).unwrap(), "1\n2\n");
    assert!(waiting(&store).is_empty());
}

#[test]
fn the_exit_code_and_the_input_pass_through() {
    let (dir, _store) = project();
    let code = |script: &str| lock(dir.path(), None, script).status().unwrap().code();
    assert_eq!(code("exit 0"), Some(0));
    assert_eq!(code("exit 7"), Some(7));
    assert_eq!(code("kill -9 $$"), Some(137));
    let run = |args: &[&str]| -> Output {
        Command::new(env!("CARGO_BIN_EXE_n8s"))
            .arg("lock")
            .args(args)
            .current_dir(dir.path())
            .output()
            .unwrap()
    };
    assert_eq!(run(&["db", "--", "no-such-command"]).status.code(), Some(127));
    assert!(!run(&["../db", "--", "true"]).status.success());
    assert!(!dir.path().join(".nanonities/db.lock").exists());
    let input = dir.path().join("input");
    fs::write(&input, "typed").unwrap();
    let out = lock(dir.path(), None, "cat")
        .stdin(fs::File::open(&input).unwrap())
        .output()
        .unwrap();
    assert_eq!((text(&out.stdout).as_str(), text(&out.stderr).as_str()), ("typed", ""));
}

#[test]
fn a_signal_reaches_the_command() {
    let (dir, _store) = project();
    let child = lock(
        dir.path(),
        None,
        "trap 'exit 9' TERM; : > held; while :; do sleep 0.02; done",
    )
    .spawn()
    .unwrap();
    wait_for("the trap", || dir.path().join("held").exists());
    signal(&child, "-TERM");
    assert_eq!(child.wait_with_output().unwrap().status.code(), Some(9));
}

#[test]
fn a_killed_holder_frees_the_lock_and_its_command_stops() {
    let (dir, _store) = project();
    let mut first = lock(dir.path(), None, "echo $$ > pid; exec sleep 60")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = || {
        fs::read_to_string(dir.path().join("pid"))
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    wait_for("the holder", || !pid().is_empty());
    let mut second = lock(dir.path(), None, "exit 5").spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(second.try_wait().unwrap().is_none());
    signal(&first, "-KILL");
    first.wait().unwrap();
    wait_for("the second", || {
        second.try_wait().unwrap().is_some_and(|s| s.code() == Some(5))
    });
    if cfg!(target_os = "linux") {
        let gone = || fs::read_to_string(format!("/proc/{}/stat", pid())).map_or(true, |s| s.contains(") Z "));
        wait_for("the first command's end", gone);
    }
}

#[test]
fn what_runs_on_in_the_background_does_not_hold_it() {
    let (dir, _store) = project();
    assert!(
        lock(dir.path(), None, "sleep 60 >/dev/null 2>&1 & echo $! > pid")
            .status()
            .unwrap()
            .success()
    );
    let pid = fs::read_to_string(dir.path().join("pid")).unwrap();
    let alive = Command::new("kill")
        .args(["-0", pid.trim()])
        .status()
        .unwrap()
        .success();
    let out = lock(dir.path(), None, "exit 0").output().unwrap();
    let _ = Command::new("kill").arg(pid.trim()).status();
    assert!(alive);
    assert_eq!(text(&out.stderr), "", "it did not wait");
}

#[test]
fn a_worktree_elsewhere_shares_the_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let main = tmp.path().join("main");
    let git = |args: &[&str]| {
        let id = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
            "-C",
        ];
        assert!(
            Command::new("git")
                .args(id)
                .arg(&main)
                .args(args)
                .output()
                .unwrap()
                .status
                .success(),
            "{args:?}"
        );
    };
    fs::create_dir(&main).unwrap();
    git(&["init", "-q"]);
    git(&["commit", "-q", "--allow-empty", "-m", "first"]);
    git(&["worktree", "add", "-q", "../other"]);
    let store = Store::init(&main).unwrap();
    // One of its own must not split the lock.
    let other = tmp.path().join("other");
    Store::init(&other).unwrap();
    let below = other.join("src");
    fs::create_dir(&below).unwrap();
    let mut first = hold(&main, tmp.path());
    let mut second = lock(&below, Some(NittyId(2)), "exit 0").spawn().unwrap();
    wait_for("the mark in the main tree", || {
        waiting(&store) == [(NittyId(2), "db".to_string())]
    });
    fs::write(tmp.path().join("go"), "").unwrap();
    assert!(first.wait().unwrap().success() && second.wait().unwrap().success());
}

#[test]
fn the_sidebar_shows_who_waits_until_it_is_killed() {
    let Some(env) = common::setup() else { return };
    let ctx = &env.ctx;
    let ws = run::workspace(ctx).unwrap();
    let n = ctx.store.create(None, "Tests", "Go.").unwrap();
    let mut first = hold(&ctx.store.root, env.dir.path());
    let mut second = lock(&ctx.store.root, Some(n.id), "exit 0")
        .process_group(0)
        .spawn()
        .unwrap();
    let line = format!("{}: waiting for lock db", n.id);
    let shown = || ctx.tmux.capture(&ws.sidebar).unwrap().contains(&line);
    wait_for("the line", shown);
    signal(&second, "-KILL");
    second.wait().unwrap();
    wait_for("no line", || !shown());
    fs::write(env.dir.path().join("go"), "").unwrap();
    first.wait().unwrap();
}
