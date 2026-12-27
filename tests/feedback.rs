//! `/feedback` in a real terminal, with a fake `gh` and browser: the popup,
//! the setting, and an agent's draft (Contributions).

mod common;

use common::{Server, setup, wait_for};
use nanonities::app::ctx::{self, Ctx};
use nanonities::app::feedback;
use nanonities::app::launch;
use nanonities::app::run;
use nanonities::app::submit;
use nanonities::app::target;
use nanonities::app::tmux;
use nanonities::domain::kind;
use nanonities::domain::nitty::WAITING;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn feedback_is_shown_and_sent_only_after_a_yes() {
    let Some(env) = setup() else { return };
    let (env, _) = common::headless(env);
    // The popup finds these before any real one.
    let bin = env.dir.path().join("bin");
    let sent = env.dir.path().join("sent");
    fs::create_dir(&bin).unwrap();
    let gh = format!(
        "#!/bin/sh\ncase \"$1\" in auth) echo t ;; api) echo ada ;; issue) printf '%s\\n' \"$@\" >> {}; echo https://issue/1 ;; esac\n",
        sent.display()
    );
    for (name, text) in [
        ("gh", gh.as_str()),
        ("xdg-open", "#!/bin/sh\nexit 1\n"),
        ("open", "#!/bin/sh\nexit 1\n"),
    ] {
        fs::write(bin.join(name), text).unwrap();
        fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    // SAFETY: the only test of its binary, before any thread or server.
    unsafe { std::env::set_var("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap())) };

    let (store, t) = (&env.ctx.store, &env.ctx.tmux);
    let config = env.ctx.global_path.clone().unwrap();
    // A project cannot turn it on.
    fs::write(store.config_path(), "contributions = true\n").unwrap();
    assert!(!ctx::enabled(&env.ctx));
    assert!(feedback::taken(&env.ctx, None, "/feedback x").is_err(), "no terminal");
    assert!(!store.dir().join(feedback::DRAFT).exists());

    let server = Server(env.dir.path().join("terminals.sock").display().to_string());
    let outer = |args: &[&str]| {
        let out = Command::new("tmux")
            .args(["-S", &server.0, "-f", "/dev/null"])
            .args(args)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let (n8s_config, socket) = (
        format!("N8S_CONFIG={}", config.display()),
        format!("{}={}", tmux::SOCKET_ENV, env.server.0),
    );
    let root = store.root.display().to_string();
    outer(&[
        "new-session",
        "-d",
        "-s",
        "t",
        "-x",
        "160",
        "-y",
        "50",
        "-c",
        &root,
        "-e",
        &n8s_config,
        "-e",
        &socket,
        &env.ctx.exe.display().to_string(),
    ]);
    wait_for("the workspace in a terminal", || t.attached());
    let screen = || outer(&["capture-pane", "-p", "-t", "t"]);
    let shows = |what: &str| wait_for(what, || screen().contains(what));
    let closed = || wait_for("the popup's end", || !screen().contains("feedback about n8s"));
    // The popup takes keys only after a moment without any.
    let key = |k: &str| {
        std::thread::sleep(std::time::Duration::from_millis(900));
        outer(&["send-keys", "-t", "t", k]);
    };

    // From the new prompt, while it is off: the notice. Cancelled, nothing
    // is on or sent, and no chat started.
    let home = t.workspace().unwrap().unwrap().main;
    wait_for("the input", || t.capture(&home).unwrap().contains("new chat"));
    t.type_line(&home, "/feedback Bigger letters").unwrap();
    shows("Feedback about n8s is off");
    key("Escape");
    closed();
    assert!(!ctx::enabled(&env.ctx) && !sent.exists());
    assert!(store.all().unwrap().is_empty());
    let draft = fs::read_to_string(store.dir().join(feedback::DRAFT)).unwrap();
    assert!(
        draft.starts_with("# Bigger letters\n\nBigger letters\n\nWritten in n8s "),
        "{draft}"
    );
    assert!(draft.ends_with(", claude\n") && !draft.contains(&root), "{draft}");

    // The same draft again: turned on, shown, sent.
    t.type_line(&home, "/feedback").unwrap();
    shows("Feedback about n8s is off");
    key("M-o");
    shows("Account: ada, with gh");
    assert!(ctx::enabled(&env.ctx) && !sent.exists());
    key("M-y");
    shows("Sent: https://issue/1");
    assert!(
        fs::read_to_string(&sent)
            .unwrap()
            .contains("--title\nBigger letters\n--body\nBigger letters\n")
    );
    key("Enter");
    closed();
    assert!(!store.dir().join(feedback::DRAFT).exists());

    // A chat started now gets the instructions; an agent's draft comes up
    // when its turn ended, once, and again only if it changed.
    let submit::Sent::New(id) =
        submit::submit(&env.ctx, target::Target::New { other: false }, "First talk", false).unwrap()
    else {
        panic!("no chat")
    };
    let (dir, file) = (store.get(id).unwrap().dir, store.get(id).unwrap().file(feedback::DRAFT));
    wait_for("the turn's end", || dir.join(WAITING).exists());
    assert!(
        common::args(store, id)
            .iter()
            .any(|a| a == kind::instructions(&kind::Kind::Talk, true))
    );
    fs::write(&file, "# From an agent\n\nMore colours.\n").unwrap();
    shows("More colours.");
    key("M-n");
    closed();
    std::thread::sleep(std::time::Duration::from_millis(2500));
    assert!(!screen().contains("feedback about n8s"), "it came up again");
    fs::write(&file, "# From an agent\n\nFewer colours.\n").unwrap();
    shows("Fewer colours.");
    key("Escape");
    closed();
    assert_eq!(
        fs::read_to_string(&sent).unwrap().matches("--title").count(),
        1,
        "cancelled, nothing is sent"
    );

    // Turned off, chats do not hear of it any more, and nothing comes up.
    let text = fs::read_to_string(&config).unwrap();
    fs::write(&config, text.replace("contributions = true", "contributions = false")).unwrap();
    fs::write(&file, "# From an agent\n\nNo colours.\n").unwrap();
    assert_eq!(feedback::offered(&env.ctx).unwrap(), None);
    run::close(&env.ctx, id, true).unwrap();
    let ctx = Ctx::with(
        nanonities::store::Store {
            root: store.root.clone(),
        },
        tmux::Tmux {
            socket: t.socket.clone(),
            session: t.session.clone(),
        },
        Some(config),
        env.ctx.exe.clone(),
    )
    .unwrap();
    let (_, spec) = launch::prepare(&ctx, id, Default::default(), None).unwrap();
    assert!(
        spec.argv
            .iter()
            .any(|a| a == kind::instructions(&kind::Kind::Talk, false))
    );
}
