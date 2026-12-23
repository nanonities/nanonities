//! What the end-to-end tests share: a private tmux server, a project, and a
//! fake harness in place of pi and claude. The fake writes its arguments
//! next to the return file, and every line it reads (`INT` for ctrl+c), writes a
//! return when it is asked to, ends its turn with a `Next` when told to build, and exits when it reads `exit`.
#![allow(dead_code)]

use nanonities::nitty::{RETURN, Store};
use nanonities::run::Ctx;
use nanonities::tmux::{Socket, Tmux, session_name};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

const FAKE: &str = r#"#!/bin/sh
printf '%s\0' "$@" > "$N8S_RETURN.args"
trap 'echo INT >> "$N8S_RETURN.lines"' INT
echo "fake harness of nitty $N8S_NITTY"
while :; do
  IFS= read -r line
  st=$?
  [ $st -gt 128 ] && continue
  [ $st -ne 0 ] && exit 0
  printf '%s\n' "$line" >> "$N8S_RETURN.lines"
  case "$line" in
    "write the return"*) printf -- '- Decided: fake %s\n' "$N8S_NITTY" > "$N8S_RETURN" ;;
    "y, build it"*) printf -- '- Decided: fake %s\n\n## Next\n\nBuild the thing\n' "$N8S_NITTY" > "$N8S_RETURN"; : > "${N8S_RETURN%return.md}waiting" ;;
    exit) exit 0 ;;
  esac
done
"#;

/// Kills the private tmux server when the test ends, even on failure.
pub struct Server(pub String);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = Command::new("tmux").args(["-S", &self.0, "kill-server"]).output();
    }
}

/// Fields drop in order: the server before the folder that holds its socket.
pub struct Env {
    pub server: Server,
    pub ctx: Ctx,
    pub dir: tempfile::TempDir,
}

/// None when tmux is not installed.
pub fn setup() -> Option<Env> {
    if Command::new("tmux").arg("-V").output().is_err() {
        eprintln!("tmux not installed: skipped");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let fake = dir.path().join("fake-pi");
    fs::write(&fake, FAKE).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let config = dir.path().join("config.toml");
    fs::write(&config, format!("[commands]\npi = \"{}\"\nclaude = \"{}\"\n", fake.display(), fake.display())).unwrap();
    let root = dir.path().join("project");
    fs::create_dir(&root).unwrap();
    // The socket lives in the temporary folder, so nothing is left behind.
    let socket = dir.path().join("tmux.sock").display().to_string();
    let store = Store::init(&root).unwrap();
    let tmux = Tmux { socket: Socket::Path(socket.clone()), session: session_name(&root) };
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_n8s"));
    let ctx = Ctx::with(store, tmux, Some(config), exe).unwrap();
    Some(Env { server: Server(socket), ctx, dir })
}

pub fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(start.elapsed() < Duration::from_secs(10), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The arguments the fake harness of a nitty was last started with.
pub fn args(store: &Store, id: u32) -> Vec<String> {
    fs::read_to_string(args_file(store, id)).map(|s| s.split_terminator('\0').map(String::from).collect()).unwrap_or_default()
}

pub fn args_file(store: &Store, id: u32) -> PathBuf {
    store.get(id).unwrap().file(RETURN).with_extension("md.args")
}

/// The lines the fake harness of a nitty has read, `INT` for ctrl+c.
pub fn lines(store: &Store, id: u32) -> Vec<String> {
    let path = store.get(id).unwrap().file(RETURN).with_extension("md.lines");
    fs::read_to_string(path).map(|s| s.lines().map(String::from).collect()).unwrap_or_default()
}
