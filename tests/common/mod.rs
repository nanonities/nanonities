//! What the end-to-end tests share: a private tmux server, a project, and a
//! fake harness in place of pi and claude. The fake writes its arguments
//! next to the return file, and every line it reads (`INT` for ctrl+c), writes a
//! return when it is asked to, ends its turn with a `Next` when told to build, and exits when it reads `exit`.
#![allow(dead_code)]

mod environment;

use nanonities::app::ctx::Ctx;
use nanonities::app::tmux::{self, Socket, Tmux, session_name};
use nanonities::domain::nitty::NittyId;
use nanonities::domain::nitty::RETURN;
use nanonities::store::Store;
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
    fs::write(
        &config,
        format!(
            "[commands]\npi = \"{}\"\nclaude = \"{}\"\n",
            fake.display(),
            fake.display()
        ),
    )
    .unwrap();
    let root = dir.path().join("project");
    fs::create_dir(&root).unwrap();
    // The socket lives in the temporary folder, so nothing is left behind.
    let socket = dir.path().join("tmux.sock").display().to_string();
    let store = Store::init(&root).unwrap();
    let tmux = Tmux {
        socket: Socket::Path(socket.clone()),
        session: session_name(&root),
    };
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_n8s"));
    let ctx = Ctx::with(store, tmux, Some(config), exe).unwrap();
    Some(Env {
        server: Server(socket),
        ctx,
        dir,
    })
}

#[track_caller]
pub fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The arguments the fake harness of a nitty was last started with.
pub fn args(store: &Store, id: NittyId) -> Vec<String> {
    fs::read_to_string(args_file(store, id))
        .map(|s| s.split_terminator('\0').map(String::from).collect())
        .unwrap_or_default()
}

pub fn args_file(store: &Store, id: NittyId) -> PathBuf {
    store.get(id).unwrap().file(RETURN).with_extension("md.args")
}

/// The lines the fake harness of a nitty has read, `INT` for ctrl+c.
pub fn lines(store: &Store, id: NittyId) -> Vec<String> {
    let path = store.get(id).unwrap().file(RETURN).with_extension("md.lines");
    fs::read_to_string(path)
        .map(|s| s.lines().map(String::from).collect())
        .unwrap_or_default()
}

/// A claude that speaks stream-json when started with `-p`, and writes a
/// transcript as claude does.
const CLAUDE: &str = r#"#!/bin/sh
printf '%s\0' "$@" > "$N8S_RETURN.args"
for a in "$@"; do
  case "$last" in --session-id|--resume) sid=$a ;; esac
  [ "$a" = -p ] && headless=1
  last=$a
done
echo "start $$ ${headless:-screen}" >> "$N8S_RETURN.runs"
trap 'echo "end $$" >> "$N8S_RETURN.runs"' EXIT
trap 'exit 143' TERM HUP
folder=$(pwd -P | sed 's/[^a-zA-Z0-9]/-/g')
mkdir -p "$CLAUDE_CONFIG_DIR/projects/$folder"
t="$CLAUDE_CONFIG_DIR/projects/$folder/$sid.jsonl"
at() { date -u +%Y-%m-%dT%H:%M:%S.%3NZ; }
if [ -z "$headless" ]; then
  echo "fake screen of $sid"
  while IFS= read -r line; do
    printf '%s\n' "$line" >> "$N8S_RETURN.lines"
    [ "$line" = exit ] && exit 0
  done
  exit 0
fi
say() { printf '%s\n' "$1"; }
tokens=1000
reply() {
  m="{\"type\":\"assistant\",\"timestamp\":\"$(at)\",\"parent_tool_use_id\":null,\"message\":{\"id\":\"m$(date +%N)\",\"model\":\"claude-fake\",\"content\":[{\"type\":\"text\",\"text\":\"$1\"}],\"usage\":{\"input_tokens\":$tokens}}}"
  printf '%s\n' "$m" >> "$t"; say "$m"
}
end() { say '{"type":"result","subtype":"success","is_error":false,"result":""}'; }
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$N8S_RETURN.lines"
  case "$line" in
    *'"initialize"'*)
      say '{"type":"control_response","response":{"subtype":"success","request_id":"n8s-1","response":{"commands":[{"name":"context"}]}}}'
      continue ;;
    *'"type":"user"'*) ;;
    *) continue ;;
  esac
  text=$(printf '%s\n' "$line" | sed 's/.*"content":"\(.*\)","role":"user".*/\1/')
  [ "$text" = "die early" ] && { echo "out of credit" >&2; exit 3; }
  printf '%s\n' "{\"type\":\"user\",\"timestamp\":\"$(at)\",\"message\":{\"role\":\"user\",\"content\":\"$text\"}}" >> "$t"
  say '{"type":"system","subtype":"init","terminal_slash_commands":[]}'
  case "$text" in
    *"count slowly")
      say '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"one two"}}}'
      while IFS= read -r line; do case "$line" in *'"interrupt"'*) break ;; esac; done
      say '{"type":"result","subtype":"error_during_execution","is_error":true,"errors":["cut"]}'
      continue ;;
    *"make a file")
      say '{"type":"control_request","request_id":"R1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"touch a.txt"}}}'
      IFS= read -r line; printf '%s\n' "$line" >> "$N8S_RETURN.lines"
      case "$line" in *'"behavior":"allow"'*) reply "made it" ;; *) reply "did not" ;; esac ;;
    "Hand this nitty off:"*) echo "handoff of $N8S_NITTY" > "${N8S_RETURN%return.md}handoff.md"; reply "handed off" ;;
    "fill the context") tokens=190000; reply "full" ;;
    *"reach the limit")
      # As claude does: which limit it was is only in the transcript, a moment later.
      m='"type":"assistant","error":"rate_limit","message":{"model":"<synthetic>","content":[{"type":"text","text":"You have hit your limit"}]}'
      say "{$m,\"parent_tool_use_id\":null}"
      say '{"type":"result","subtype":"success","is_error":true,"result":"You have hit your limit"}'
      sleep 0.3
      printf '%s\n' "{$m,\"timestamp\":\"$(at)\",\"quotaLimits\":{\"status\":\"rejected\",\"rateLimitType\":\"five_hour\",\"resetsAt\":$((($(date +%s) / 3600 + 2) * 3600))}}" >> "$t"
      continue ;;
    *"run the tests")
      say '{"type":"assistant","parent_tool_use_id":null,"message":{"content":[{"type":"tool_use","id":"T1","name":"Bash","input":{"command":"cargo test","description":"cargo test"}}]}}'
      timeout 5 sh -c 'while :; do :; done'
      sleep 7
      say '{"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[{"tool_use_id":"T1","type":"tool_result","content":"ok"}]}}'
      reply "all green" ;;
    "yes, build") printf -- '- Decided: x\n\n## Next\n\nBuild the thing\n' > "$N8S_RETURN"; reply "it builds" ;;
    *) reply "you said $text" ;;
  esac
  end
done
"#;

/// The same project with `headless = true` and the fake claude, whose path
/// comes with it. Only for a binary with one test.
pub fn headless(env: Env) -> (Env, PathBuf) {
    // SAFETY: the only test of its binary, before any thread or server.
    unsafe { std::env::set_var("CLAUDE_CONFIG_DIR", env.dir.path().join("claude")) };
    let fake = env.dir.path().join("fake-claude");
    fs::write(&fake, CLAUDE).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let config = env.ctx.global_path.clone().unwrap();
    fs::write(
        &config,
        format!(
            "harness = \"claude\"\nheadless = true\n[commands]\nclaude = \"{}\"\n",
            fake.display()
        ),
    )
    .unwrap();
    let (store, tmux) = (
        Store {
            root: env.ctx.store.root.clone(),
        },
        Tmux {
            socket: env.ctx.tmux.socket.clone(),
            session: env.ctx.tmux.session.clone(),
        },
    );
    let ctx = Ctx::with(store, tmux, Some(config), env.ctx.exe.clone()).unwrap();
    (Env { ctx, ..env }, fake)
}

/// The terminals the user opens `n8s` in.
pub struct Terminals<'a> {
    env: &'a Env,
    server: Server,
}

impl<'a> Terminals<'a> {
    pub fn new(env: &'a Env) -> Self {
        let socket = env.dir.path().join("terminals.sock");
        Terminals {
            env,
            server: Server(socket.display().to_string()),
        }
    }

    /// Runs `n8s` in a new one, and waits until it shows the workspace.
    pub fn n8s(&self) {
        let (ctx, before) = (&self.env.ctx, self.clients());
        let config = format!("N8S_CONFIG={}", ctx.global_path.as_ref().unwrap().display());
        let socket = format!("{}={}", tmux::SOCKET_ENV, self.env.server.0);
        let root = ctx.store.root.display().to_string();
        let exe = ctx.exe.display().to_string();
        let name = format!("t{}", std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos());
        let args = [
            "-S",
            &self.server.0,
            "-f",
            "/dev/null",
            "new-session",
            "-d",
            "-s",
            &name,
            "-x",
            "200",
            "-y",
            "50",
            "-c",
            &root,
            "-e",
            &config,
            "-e",
            &socket,
            &exe,
        ];
        assert!(Command::new("tmux").args(args).status().unwrap().success());
        wait_for("the workspace in a terminal", || self.clients() == before + 1);
    }

    /// Presses `keys` in the terminal opened last, as the user does.
    pub fn press(&self, keys: &[&str]) {
        let args = ["-S", &self.server.0, "send-keys"];
        let status = Command::new("tmux").args(args).args(keys).status().unwrap();
        assert!(status.success());
    }

    pub fn clients(&self) -> usize {
        let out = Command::new("tmux")
            .args(["-S", &self.env.server.0, "list-clients"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).lines().count()
    }

    /// Closes them all, as `q` does.
    pub fn leave(&self) {
        self.env.ctx.tmux.detach().unwrap();
        wait_for("no terminal", || !self.env.ctx.tmux.attached());
    }
}
