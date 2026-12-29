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
use nanonities::store::embedding::{self, Alike};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const FAKE: &str = r#"#!/bin/sh
printf '%s\0' "$@" > "$N8S_RETURN.args"
trap 'int=1; echo INT >> "$N8S_RETURN.lines"' INT
echo "fake harness of nitty $N8S_NITTY"
while :; do
  int=
  IFS= read -r line
  st=$?
  # What `read` returns after ctrl+c differs: over 128 in bash, 1 in dash.
  [ -n "$int" ] && continue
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

/// For a test that needs the similarity model: waits until it answers. The
/// first time it is downloaded, 640 MB.
#[must_use = "the model is this test's until the guard is dropped"]
pub fn model() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    // A test that failed gives its turn on.
    let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    embedding::enable(PathBuf::from(env!("CARGO_BIN_EXE_n8s")));
    let end = Instant::now() + Duration::from_mins(15);
    loop {
        match embedding::scores("a line", &["a text".into()], 1, embedding::FOR_A_LINE) {
            Alike::Scores(s) if s[0].is_some() => return turn,
            Alike::Never => panic!("no similarity model: run with `-- --ignored`; see ~/.cache/nanonities"),
            _ => assert!(Instant::now() < end, "the model did not come"),
        }
        std::thread::sleep(Duration::from_millis(300));
    }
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
/// transcript as claude does. It has a login unless there is a file
/// `<itself>.logout`.
const CLAUDE: &str = r#"#!/bin/sh
case "$1 $2" in
  "auth status") [ -e "$0.logout" ] && echo '{"loggedIn":false}' || echo '{"loggedIn":true}'; exit 0 ;;
  "auth logout") : > "$0.logout"; exit 0 ;;
  "auth login") printf 'fake login of claude: '; read -r _; rm -f "$0.logout"; exit 0 ;;
esac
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
    *"Continues nitty"*"reach the limit") reply "going on" ;;
    *"meet an overload")
      say '{"type":"assistant","error":"server_error","parent_tool_use_id":null,"message":{"model":"<synthetic>","content":[{"type":"text","text":"API Error: 529 overloaded"}]}}'
      say '{"type":"result","subtype":"success","is_error":true,"result":"API Error: 529 overloaded"}'
      continue ;;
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
    *"move this") "$N8S_EXE" shift > "$N8S_RETURN.shift" 2>&1; reply "not for this chat" ;;
    "yes, build") printf -- '- Decided: x\n\n## Next\n\nBuild the thing\n' > "$N8S_RETURN"; reply "it builds" ;;
    *) reply "you said $text" ;;
  esac
  end
done
"#;

/// A pi that speaks `--mode rpc` as far as a first line needs it, stops at a
/// usage limit or an overload when told to, and has a login once there is a
/// file `<itself>.login`.
const PI: &str = r#"#!/bin/sh
ready() { [ -e "$0.login" ]; }
case "$1 $2" in
  "auth check") ready && echo '{"status":"ready"}' || echo '{"status":"missing"}'; exit 0 ;;
  "auth login")
    [ "$3" = nope ] && { echo "Unknown provider: nope"; echo "Providers: openai, xai"; exit 1; } >&2
    printf 'fake key of %s: ' "$3"; read -r key; echo "$3 $key${4:+ $4}" > "$0.login"; exit 0 ;;
  "auth logout") rm -f "$0.login"; exit 0 ;;
  "--list-models ") ready && echo "provider  model" || echo "No models available."; exit 0 ;;
esac
printf '%s\0' "$@" > "$N8S_RETURN.args"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$N8S_RETURN.lines"
  id=$(printf '%s\n' "$line" | sed 's/.*"id":"\(n8s-[0-9]*\)".*/\1/')
  answer() { printf '%s\n' "{\"id\":\"$id\",\"type\":\"response\",\"command\":\"$1\",\"success\":true,\"data\":$2}"; }
  fails() { printf '%s\n' "{\"type\":\"message_end\",\"message\":{\"role\":\"assistant\",\"stopReason\":\"error\",\"errorMessage\":\"$1\"}}"; }
  case "$line" in
    *'"get_commands"'*) answer get_commands '{"commands":[]}' ;;
    *'"type":"prompt"'*)
      answer prompt '{"disposition":"started"}'
      printf '%s\n' '{"type":"agent_start"}'
      case "$line" in
        *"Continues nitty"*) ;;
        *'reach the limit"'*) fails "403 You have run out of credits" ;;
        *'meet an overload"'*) fails "529 overloaded_error" ;;
      esac
      printf '%s\n' '{"type":"agent_end","messages":[],"willRetry":false}' '{"type":"agent_settled","aborted":false}' ;;
  esac
done
"#;

/// The fake pi, with a login or without one.
pub fn fake_pi(env: &Env, login: bool) -> PathBuf {
    let pi = env.dir.path().join("switch-pi");
    program(&pi, PI);
    if login {
        fs::write(pi.with_extension("login"), "").unwrap();
    }
    pi
}

pub fn program(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Waits until a pane shows `text`, wherever its lines break.
#[track_caller]
pub fn sees(env: &Env, pane: &str, text: &str) {
    let screen = || env.ctx.tmux.capture(pane).unwrap();
    let words = |s: String| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let start = Instant::now();
    while !words(screen()).contains(text) {
        assert!(start.elapsed().as_secs() < 10, "no {text:?} in\n{}", screen());
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Nothing is asked about a switch, for a while.
#[track_caller]
pub fn not_asked(env: &Env, pane: &str) {
    for _ in 0..20 {
        let screen = env.ctx.tmux.capture(pane).unwrap();
        assert!(!screen.contains("Should I switch"), "{screen}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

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

/// In a driven chat with a turn behind it: its agent runs `n8s shift` on a
/// line, which the user keeps, and on another one, which moves to `child`.
pub fn agent_moves_a_line(env: &Env, id: NittyId, child: NittyId) {
    use nanonities::app::{headless, shift};
    use nanonities::domain::nitty::{State, WAITING};
    let (ctx, store) = (&env.ctx, &env.ctx.store);
    let file = |name: &str| store.get(id).unwrap().file(name);
    let said = || fs::read_to_string(file("return.md.shift")).unwrap_or_default();
    let answered = || {
        let asked = |l: &String| l.contains("The user keeps this line in this chat:");
        lines(store, id).iter().filter(|l| asked(l)).count()
    };

    let kept = "one more thing, move this";
    headless::send(ctx, id, kept).unwrap();
    wait_for("the offer", || file("shift").exists());
    wait_for("its answer", || said().contains("End your turn now"));
    assert!(!shift::waiting(store, id), "the session has the line");
    assert!(shift::keep_here(ctx, id).unwrap());
    wait_for("the answer to be asked for", || {
        answered() == 1 && file(WAITING).exists()
    });
    let again = shift::by_agent(store, id).unwrap_err().to_string();
    assert!(again.contains("the user kept this line"), "{again}");
    assert!(!file("shift").exists());

    let moved = "something else, move this";
    headless::send(ctx, id, moved).unwrap();
    wait_for("the new chat", || {
        store.get(child).is_ok_and(|c| c.state() == State::Open)
    });
    let n = store.get(child).unwrap();
    assert_eq!(n.from, Some(id));
    assert!(n.seed.ends_with(&format!("\n\n{moved}")), "{}", n.seed);
    assert!(
        n.seed.contains("left it unanswered") && !n.seed.contains(kept),
        "{}",
        n.seed
    );
    assert!(!n.seed.contains("not for this chat"), "{}", n.seed);
    assert_eq!(answered(), 1);
    assert_eq!(store.get(id).unwrap().state(), State::Open, "the old chat stays");
    // Its own seed never leaves it.
    wait_for("its first turn", || n.file(WAITING).exists());
    let seed = shift::by_agent(store, child).unwrap_err().to_string();
    assert!(seed.contains("only the line it started from"), "{seed}");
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

    /// Clicks there, from 0, as a terminal reports the mouse.
    pub fn click(&self, x: u16, y: u16) {
        for end in ["M", "m"] {
            self.press(&["-l", &format!("\x1b[<0;{};{}{end}", x + 1, y + 1)]);
        }
    }

    /// Gives the terminal opened last another size.
    pub fn resize(&self, width: u16, height: u16) {
        let (w, h) = (width.to_string(), height.to_string());
        let args = ["-S", &self.server.0, "resize-window", "-x", &w, "-y", &h];
        assert!(Command::new("tmux").args(args).status().unwrap().success());
    }

    /// What it shows, with a popup.
    pub fn screen(&self) -> String {
        let args = ["-S", &self.server.0, "capture-pane", "-p"];
        let out = Command::new("tmux").args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    pub fn sees(&self, text: &str) {
        let start = Instant::now();
        while !self.screen().contains(text) {
            assert!(start.elapsed().as_secs() < 10, "no {text:?} in\n{}", self.screen());
            std::thread::sleep(Duration::from_millis(50));
        }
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
