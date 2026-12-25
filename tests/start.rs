//! `n8s` alone, run in real terminals (windows of a second tmux server): it
//! starts on an empty right side (The composer, point 20).

mod common;

use common::{Env, Server, wait_for};
use nanonities::app::run;
use nanonities::app::submit;
use nanonities::app::target;
use nanonities::app::tmux;
use nanonities::domain::nitty::NittyId;
use nanonities::domain::nitty::WAITING;
use nanonities::harness::drive;
use nanonities::store::Store;
use nanonities::store::selected;
use std::fs;
use std::process::Command;

/// The terminals the user opens `n8s` in.
struct Terminals<'a> {
    env: &'a Env,
    server: Server,
}

impl Terminals<'_> {
    /// Runs `n8s` in a new one, and waits until it shows the workspace.
    fn n8s(&self) {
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
    fn press(&self, keys: &[&str]) {
        let args = ["-S", &self.server.0, "send-keys"];
        let status = Command::new("tmux").args(args).args(keys).status().unwrap();
        assert!(status.success());
    }

    fn clients(&self) -> usize {
        let out = Command::new("tmux")
            .args(["-S", &self.env.server.0, "list-clients"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).lines().count()
    }

    /// Closes them all, as `q` does.
    fn leave(&self) {
        self.env.ctx.tmux.detach().unwrap();
        wait_for("no terminal", || !self.env.ctx.tmux.attached());
    }
}

fn screen(env: &Env) -> String {
    env.ctx
        .tmux
        .capture(&env.ctx.tmux.workspace().unwrap().unwrap().main)
        .unwrap()
}

/// The right side has all of `there` and none of `gone`.
fn shows(env: &Env, there: &[&str], gone: &[&str]) {
    let start = std::time::Instant::now();
    loop {
        let s = screen(env);
        if there.iter().all(|t| s.contains(t)) && !gone.iter().any(|t| s.contains(t)) {
            return;
        }
        assert!(start.elapsed().as_secs() < 10, "not {there:?} without {gone:?} in\n{s}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[test]
fn every_run_of_n8s_starts_on_an_empty_right_side() {
    let Some(env) = common::setup() else { return };
    let (env, _) = common::headless(env);
    let (store, t) = (&env.ctx.store, &env.ctx.tmux);
    let terms = Terminals {
        env: &env,
        server: Server(env.dir.path().join("terminals.sock").display().to_string()),
    };
    let waiting = |id: NittyId| store.get(id).is_ok_and(|n| n.file(WAITING).exists());
    let selected = || fs::read_to_string(selected::selected_path(store)).unwrap_or_default();
    const LAST: &str = "alt+shift+↑ last conversation";

    // The first run has no conversation to offer.
    terms.n8s();
    let ws = t.workspace().unwrap().unwrap();
    let home = ws.main.clone();
    shows(&env, &["→ new chat · claude"], &[LAST]);
    t.type_line(&home, "First talk").unwrap();
    shows(&env, &["you said"], &[]);
    wait_for("the turn's end", || waiting(NittyId(1)));
    t.type_line(&home, "make a file").unwrap();
    shows(&env, &["! 1 wants to run a command"], &[]);
    run::compose(&env.ctx, false).unwrap();
    shows(&env, &["→ new chat"], &[]);
    t.type_line(&home, "Second talk").unwrap();
    shows(&env, &["→ Second talk", "1 · First talk"], &[]);
    wait_for("the turn's end", || waiting(NittyId(2)));
    wait_for("the left pane on 2", || selected() == "2");
    t.literal(&home, "half a line").unwrap();
    shows(&env, &["> half a line"], &[]);

    // Finished and read, 2 stays at the end of "Recent chats", below 1.
    let rows = || t.capture(&ws.sidebar).unwrap();
    let below = |high: &str, low: &str| {
        let rows = rows();
        matches!((rows.find(high), rows.find(low)), (Some(a), Some(b)) if a < b)
    };
    wait_for("2 at the end of Recent chats", || {
        below("First talk", "Second talk") && !rows().contains("CLOSED CHATS")
    });
    // The user's keys are known, to the second.
    let key = t.last_key().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    terms.press(&["x", "BSpace"]);
    wait_for("the key's time", || t.last_key().unwrap() > key);
    shows(&env, &["> half a line"], &["> half a linex"]);

    // The next one: empty, but for what 1 asks and the text in the input. The
    // same panes, no row selected, the keyboard in the input.
    terms.leave();
    t.select(&ws.sidebar).unwrap();
    terms.n8s();
    assert_eq!(t.workspace().unwrap().unwrap(), ws);
    shows(
        &env,
        &[
            "→ new chat · claude",
            "> half a line",
            "! 1 wants to run a command",
            LAST,
        ],
        &["2 · ", "1 · "],
    );
    wait_for("2 in Closed chats", || below("CLOSED CHATS", "Second talk"));
    assert!(below("First talk", "CLOSED CHATS"), "1 asks, so it stays");
    wait_for("no row selected", || {
        selected().is_empty() && !rows().lines().any(|l| l.starts_with('›'))
    });
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert!(selected().is_empty(), "nor after the next reread");
    assert!(
        rows().contains("First talk") && rows().contains("Second talk"),
        "the left pane lists them all"
    );
    assert!(t.panes().unwrap().iter().any(|p| p.id == home && p.active));
    assert!(
        drive::driven(&store.get(NittyId(1)).unwrap()) && drive::driven(&store.get(NittyId(2)).unwrap()),
        "nothing was stopped"
    );

    // The last conversation comes in; a second terminal changes nothing.
    t.keys(&home, &["M-S-Up"]).unwrap();
    shows(&env, &["→ Second talk", "2 · new chat"], &[LAST, "1 · "]);
    terms.n8s();
    assert_eq!(terms.clients(), 2);
    std::thread::sleep(std::time::Duration::from_millis(1500));
    shows(&env, &["→ Second talk", "2 · new chat"], &["1 · "]);

    // The timeline of another build is started again: the same is shown.
    let pid = || {
        t.panes()
            .unwrap()
            .into_iter()
            .find(|p| p.id == home)
            .and_then(|p| p.pid)
    };
    let old = pid();
    t.set(&home, tmux::BUILD, "another").unwrap();
    run::workspace(&env.ctx).unwrap();
    assert_ne!(pid(), old);
    shows(
        &env,
        &["→ Second talk", "2 · new chat", "> half a line"],
        &["1 · ", LAST],
    );

    // Chosen in the left pane, the other one comes in too. It asks, so it
    // is above 2, which is finished.
    wait_for("the left pane on 2", || selected() == "2");
    t.keys(&ws.sidebar, &["Up"]).unwrap();
    shows(&env, &["→ First talk", "1 · new chat", "2 · Second talk"], &[]);

    // Left in a harness's own screen: a start shows the timeline again, and
    // the first line is a new chat without a parent.
    run::show(&env.ctx, NittyId(2), true).unwrap();
    shows(&env, &["→ Second talk"], &[]);
    submit::toggle(&env.ctx, Some(NittyId(2)), false).unwrap();
    shows(&env, &["fake screen"], &[]);
    terms.leave();
    terms.n8s();
    assert_eq!(t.workspace().unwrap().unwrap().main, home);
    shows(&env, &["→ new chat", LAST], &["2 · ", "1 · "]);
    t.keys(&home, &["C-u"]).unwrap();
    t.type_line(&home, "Third talk").unwrap();
    shows(&env, &["→ Third talk", "3 · new chat"], &[LAST, "2 · ", "1 · "]);
    let third = store.get(NittyId(3)).unwrap();
    assert_eq!((third.parent(), nanonities::store::flow::from(&third)), (None, None));

    // `start = "last"`: as it was left.
    let config = env.ctx.global_path.as_ref().unwrap();
    let text = fs::read_to_string(config).unwrap();
    terms.leave();
    fs::write(config, format!("start = \"last\"\n{text}")).unwrap();
    terms.n8s();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    shows(&env, &["→ Third talk", "3 · new chat"], &["2 · "]);
    assert_eq!(
        target::target(&Store {
            root: store.root.clone()
        }),
        Some(target::Target::Chat(NittyId(3)))
    );
}
