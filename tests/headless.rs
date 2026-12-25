//! Headless end to end: the timeline with n8s's own input, driven with tmux
//! keys on a private server, over a fake claude that speaks stream-json when
//! started with `-p` and writes a transcript as claude does.

mod common;

use common::{Env, args, lines, wait_for};
use nanonities::app::headless;
use nanonities::app::home_pane;
use nanonities::app::run;
use nanonities::app::shift;
use nanonities::app::submit;
use nanonities::app::target;
use nanonities::domain::entry;
<<<<<<< HEAD
use nanonities::domain::keys::Verb;
=======
use nanonities::domain::nitty::NittyId;
>>>>>>> main
use nanonities::domain::nitty::{State, WAITING};
use nanonities::harness::approve;
use nanonities::harness::drive;
use nanonities::harness::thread;
use nanonities::store::held;
use std::fs;

fn main_pane(env: &Env) -> String {
    env.ctx.tmux.workspace().unwrap().unwrap().main
}

fn screen(env: &Env) -> String {
    env.ctx.tmux.capture(&main_pane(env)).unwrap()
}

fn sees(env: &Env, text: &str) {
    let start = std::time::Instant::now();
    while !screen(env).contains(text) {
        assert!(start.elapsed().as_secs() < 10, "no {text:?} in\n{}", screen(env));
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Every run of a chat's harness ended before the next one started.
fn one_at_a_time(env: &Env, id: NittyId) -> Vec<String> {
    let path = env.ctx.store.get(id).unwrap().file("return.md.runs");
    let runs = fs::read_to_string(path).unwrap_or_default();
    let events: Vec<&str> = runs.lines().collect();
    for pair in events.chunks(2) {
        assert!(pair[0].starts_with("start"), "two at once: {runs}");
        assert!(pair.get(1).is_none_or(|e| e.starts_with("end")), "two at once: {runs}");
    }
    events
        .iter()
        .filter_map(|e| e.strip_prefix("start ")?.split_once(' ').map(|x| x.1.to_string()))
        .collect()
}

#[test]
fn chats_run_headless_under_one_input() {
    let Some(env) = common::setup() else { return };
    let (env, fake) = common::headless(env);
    let config = env.ctx.global_path.clone().unwrap();
    let text = fs::read_to_string(&config).unwrap();
    let ctx = &env.ctx;
    let (store, t) = (&ctx.store, &ctx.tmux);
    let waiting = |id: NittyId| store.get(id).unwrap().file(WAITING).exists();

    // One pane on the right: the timeline with its input, no second one.
    let ws = run::workspace(ctx).unwrap();
    assert_eq!(ws.timeline, None);
    let home = ws.main.clone();
    assert_eq!(run::workspace(ctx).unwrap(), ws, "a second call changes nothing");
    sees(&env, "→ new chat · claude");
    // One of an older build is started again, in its place.
    let pid = || {
        t.panes()
            .unwrap()
            .into_iter()
            .find(|p| p.id == home)
            .and_then(|p| p.pid)
    };
    let old = pid();
    t.set(&home, nanonities::app::tmux::BUILD, "another").unwrap();
    assert_eq!(run::workspace(ctx).unwrap(), ws);
    assert_ne!(pid(), old);
    sees(&env, "→ new chat · claude");

    // The first line starts a chat, headless and without any prompt argument.
    t.type_line(&home, "First subject").unwrap();
    sees(&env, "→ First subject · claude");
    sees(&env, "1 · new chat");
    sees(&env, "First subject");
    wait_for("the turn's end", || waiting(NittyId(1)));
    assert_eq!(main_pane(&env), home, "the screen stands still");
    let a = args(store, NittyId(1));
    assert!(
        a.contains(&"-p".into()) && a.contains(&"--session-id".into()) && !a.contains(&"--".into()),
        "{a:?}"
    );
    assert!(
        lines(store, NittyId(1))[1].contains("[nanonities] nitty 1"),
        "{:?}",
        lines(store, NittyId(1))
    );
    assert!(drive::driven(&store.get(NittyId(1)).unwrap()));

    // The next one goes to the same process, and its answer is shown.
    t.type_line(&home, "go on").unwrap();
    sees(&env, "you said go on");

    // The button beside the first heading turns the map on and off.
    let side = |text: &str| {
        t.capture(&ws.sidebar)
            .unwrap()
            .lines()
            .any(|l| l.contains(" CHATS") && l.contains(text))
    };
    wait_for("the map's button", || side("map ○─"));
    t.literal(&ws.sidebar, "\x1b[<0;26;2M").unwrap();
    sees(&env, "alt+shift+m hides");
    wait_for("the button on", || side("map ─●"));
    t.literal(&ws.sidebar, "\x1b[<0;26;2M").unwrap();
    wait_for("the map gone", || !screen(&env).contains("alt+shift+m hides"));
    wait_for("the button off", || side("map ○─"));

    // A slash command it knows goes through, another does not.
    t.type_line(&home, "/context").unwrap();
    sees(&env, "you said /context");
    t.type_line(&home, "/vim").unwrap();
    sees(&env, "/vim needs claude's own screen");

    // Text while it is written; a line written meanwhile waits; esc cuts.
    t.type_line(&home, "count slowly").unwrap();
    sees(&env, "one two");
    sees(&env, "running, esc interrupts");
    assert!(!waiting(NittyId(1)));
    t.type_line(&home, "then this").unwrap();
    sees(&env, "next, when this turn ends: then this");
    t.keys(&home, &["Escape"]).unwrap();
    sees(&env, "you said then this");

    // A permission: shown whole, marked as waiting, and a typed y is text.
    t.type_line(&home, "make a file").unwrap();
    sees(&env, "! 1 wants to run a command. Allow it?");
    sees(&env, "  $ touch a.txt");
    wait_for("the ! mark", || {
        t.capture(&ws.sidebar)
            .unwrap()
            .lines()
            .any(|l| l.contains("First subject") && l.contains('!'))
    });
    t.keys(&home, &["y"]).unwrap();
    sees(&env, "> y▏");
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(
        screen(&env).contains("! 1 wants to run a command. Allow it?"),
        "not answered by typing"
    );
    t.keys(&home, &["C-u", "M-y"]).unwrap();
    sees(&env, "made it");

    // Its own screen and back: one process at a time, the same session.
<<<<<<< HEAD
    let session = store.get(1).unwrap().meta.session.unwrap();
    wait_for("the turn's end", || waiting(1));
    t.sign(&ws.sidebar, Verb::Screen, 0).unwrap();
    sees(&env, &format!("fake screen of {session}"));
    assert!(!drive::driven(&store.get(1).unwrap()));
    assert!(args(store, 1).contains(&"--resume".into()) && !args(store, 1).contains(&"-p".into()));
    t.sign(&ws.sidebar, Verb::Screen, 0).unwrap();
=======
    let session = store.get(NittyId(1)).unwrap().session().unwrap().id.to_string();
    wait_for("the turn's end", || waiting(NittyId(1)));
    t.keys(&ws.sidebar, &["M-R"]).unwrap();
    sees(&env, &format!("fake screen of {session}"));
    assert!(!drive::driven(&store.get(NittyId(1)).unwrap()));
    assert!(args(store, NittyId(1)).contains(&"--resume".into()) && !args(store, NittyId(1)).contains(&"-p".into()));
    t.keys(&ws.sidebar, &["M-R"]).unwrap();
>>>>>>> main
    wait_for("the timeline back", || main_pane(&env) == home);
    t.type_line(&home, "back again").unwrap();
    sees(&env, "you said back again");
    let a = args(store, NittyId(1));
    assert!(
        a.contains(&"-p".into()) && a.contains(&"--resume".into()) && a.contains(&session),
        "{a:?}"
    );
    assert_eq!(one_at_a_time(&env, NittyId(1)), ["1", "screen", "1"]);

    // A cut goes on in the same flow, in a new session; staying sends the line.
    wait_for("the turn's end", || waiting(NittyId(1)));
    shift::offer(store, NittyId(1), "plan the trip").unwrap();
    wait_for("the child", || {
        store.get(NittyId(2)).is_ok_and(|c| c.state() == State::Open)
    });
    sees(&env, "→ plan the trip");
    sees(&env, "› plan the trip");
    assert!(screen(&env).contains("back again"), "the conversation before it stays");
    assert!(
        !screen(&env).contains("2 · new chat"),
        "no divider inside: {}",
        screen(&env)
    );
    assert_eq!(main_pane(&env), home);
    assert!(
        drive::driven(&store.get(NittyId(1)).unwrap()),
        "the old one keeps running"
    );
    wait_for("the turn's end", || waiting(NittyId(2)));
    shift::offer(store, NittyId(2), "stay with it").unwrap();
    assert!(shift::keep_here(ctx, NittyId(2)).unwrap());
    sees(&env, "you said stay with it");
    assert!(!store.get(NittyId(2)).unwrap().file(held::PASS).exists());
    let recent = || {
        let s = t.capture(&ws.sidebar).unwrap();
        s.lines()
            .skip_while(|l| !l.contains(" CHATS"))
            .skip(1)
            .filter(|l| l.contains(['●', '◆', '✓', '⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏']))
            .map(String::from)
            .collect::<Vec<_>>()
    };
    wait_for("one recent row", || {
        recent().len() == 1 && recent()[0].contains("plan the trip")
    });

    // The older chat, chosen in the left pane: the line still goes to the
    // latest one.
    let line = |text: &str| screen(&env).lines().position(|l| l.contains(text));
    let selected = || fs::read_to_string(nanonities::store::selected::selected_path(store)).unwrap_or_default();
    run::show(ctx, NittyId(1), true).unwrap();
    wait_for("the left pane on 1", || selected() == "1");
    t.type_line(&home, "one more").unwrap();
    sees(&env, "you said one more");
    sees(&env, "→ plan the trip");
    assert!(
        lines(store, NittyId(2)).iter().any(|l| l.contains("one more"))
            && !lines(store, NittyId(1)).iter().any(|l| l.contains("one more"))
    );
    assert_eq!(target::target(store), Some(target::Target::Chat(NittyId(2))));

    // A new prompt is another conversation; the first one folds.
    run::compose(ctx, false).unwrap();
    sees(&env, "→ new chat · claude");
    t.type_line(&home, "Second talk").unwrap();
    sees(&env, "→ Second talk");
    sees(&env, "✓ 2 · plan the trip");
    assert!(line("you said stay with it").is_none(), "folded");
    wait_for("two recent rows", || recent().len() == 2);
    wait_for("the turn's end", || waiting(NittyId(3)));

    // Alt+Shift+up, as tmux forwards it: the conversation above opens, the
    // input writes there, and the left pane follows. The other one folds.
    let keys = std::process::Command::new("tmux")
        .args(["-S", &env.server.0, "list-keys", "-T", "root", "M-S-Up"])
        .output()
        .unwrap();
    let keys = String::from_utf8(keys.stdout).unwrap();
    assert!(keys.contains("home") && keys.contains("{bottom-left}"), "{keys}");
    t.sign(&home, Verb::Up, 0).unwrap();
    sees(&env, "→ plan the trip");
    sees(&env, "you said one more");
    assert!(line("› Second talk").is_none(), "one open at a time: {}", screen(&env));
    wait_for("the left pane on 2", || selected() == "2");
    t.sign(&home, Verb::Down, 0).unwrap();
    sees(&env, "→ Second talk");
    sees(&env, "› Second talk");
    wait_for("the left pane on 3", || selected() == "3");
    t.sign(&home, Verb::Up, 0).unwrap();
    sees(&env, "→ plan the trip");

    // Over budget: the handoff is asked for, and the line opens a chat.
    t.type_line(&home, "fill the context").unwrap();
    sees(&env, "claude 95%");
    wait_for("the turn's end", || waiting(NittyId(2)));
    t.type_line(&home, "next step").unwrap();
    wait_for("the handoff's child", || {
        store.get(NittyId(4)).is_ok_and(|c| c.state() == State::Open)
    });
    let c = store.get(NittyId(4)).unwrap();
    assert!(
        c.seed.contains("handoff of 2") && c.seed.ends_with("next step"),
        "{}",
        c.seed
    );
    sees(&env, &format!("→ {}", c.title));
    sees(&env, "› next step");
    assert!(
        line("› Continues nitty").is_none() && line("› Hand this nitty off").is_none(),
        "{}",
        screen(&env)
    );

    // A harness that ends says why, and the line it never took is not lost.
    wait_for("the turn's end", || waiting(NittyId(4)));
    t.type_line(&home, "die early").unwrap();
    sees(&env, "out of credit");
    sees(&env, "not sent yet: die early");
    wait_for("no pane", || t.pane_of(NittyId(4)).unwrap().is_none());
    // One that cannot even start says so too, and keeps both lines.
    fs::rename(&fake, fake.with_extension("gone")).unwrap();
    t.type_line(&home, "hello").unwrap();
    sees(&env, "could not run");
    sees(&env, "not sent yet: die early ⏎ hello");
    fs::rename(fake.with_extension("gone"), &fake).unwrap();
    // Not sent again: the test's harness would end again.
    fs::remove_file(store.get(NittyId(4)).unwrap().file(drive::LIVE)).unwrap();
    fs::remove_file(store.get(NittyId(4)).unwrap().file(drive::INBOX)).unwrap();
    t.type_line(&home, "are you there").unwrap();
    sees(&env, "you said are you there");
    one_at_a_time(&env, NittyId(4));

    // A yes to a build: the chat closes, its process ends, the build starts.
    wait_for("the turn's end", || waiting(NittyId(4)));
    t.type_line(&home, "yes, build").unwrap();
    wait_for("the build", || {
        store.get(NittyId(5)).is_ok_and(|n| n.state() == State::Open)
    });
    let closed = store.get(NittyId(4)).unwrap();
    assert_eq!((closed.state(), drive::driven(&closed)), (State::Closed, false));
    sees(&env, "→ Build the thing");
    // It knows the whole conversation, the nearest chat first.
    wait_for("its first line", || lines(store, NittyId(5)).len() > 1);
    let first = lines(store, NittyId(5))[1].clone();
    let at = [4, 2, 1].map(|id| {
        first
            .find(
                &store
                    .get(NittyId(id))
                    .unwrap()
                    .file(nanonities::app::conversation::CONVERSATION)
                    .display()
                    .to_string(),
            )
            .expect(&first)
    });
    assert!(at.is_sorted() && !first.contains("Second talk"), "{first}");
    let said = fs::read_to_string(
        store
            .get(NittyId(1))
            .unwrap()
            .file(nanonities::app::conversation::CONVERSATION),
    )
    .unwrap();
    assert!(
        said.contains("then this") && said.contains("you said back again"),
        "{said}"
    );

    // x closes the conversation, from either side: it folds, the input is a
    // new prompt, and the line under it says so. Writing in it again reopens
    // its latest session.
    wait_for("the turn's end", || waiting(NittyId(5)));
    t.type_line(&home, "count slowly").unwrap();
    sees(&env, "one two");
    wait_for("the left pane on 5", || selected() == "5");
    let click = |on: &str| {
        let s = screen(&env);
        let (y, l) = s
            .lines()
            .enumerate()
            .find(|(_, l)| l.contains(on) && l.contains('✕'))
            .unwrap_or_else(|| panic!("no ✕ on {on:?} in\n{s}"));
        let x = l.chars().position(|c| c == '✕').unwrap();
        t.keys(&home, &["-l", &format!("\x1b[<0;{};{}M", x + 1, y + 1)])
            .unwrap();
    };
    // While a turn runs, a second time, even on the other side.
    t.sign(&ws.sidebar, Verb::Close, 0).unwrap();
    sees(&env, "5: a turn is running: again to cut it and close");
    assert_eq!(store.get(NittyId(5)).unwrap().state(), State::Open);
    // The box's own ✕, on its upper edge.
    click("✕ ╮");
    sees(&env, "5 closed");
    sees(&env, "→ new chat · claude");
    assert!(line("one two").is_none(), "folded: {}", screen(&env));
    for id in [1, 2, 4, 5] {
        assert_eq!(store.get(NittyId(id)).unwrap().state(), State::Closed, "{id}");
        assert!(t.pane_of(NittyId(id)).unwrap().is_none());
    }
    assert_eq!(
        store.get(NittyId(3)).unwrap().state(),
        State::Open,
        "another conversation"
    );
    // On a closed one, the ✕ of its heading folds it again.
    run::show(ctx, NittyId(5), true).unwrap();
    sees(&env, "closed, writing reopens it");
    t.keys(&home, &["PageUp", "PageUp", "PageUp", "PageUp", "PageUp"])
        .unwrap();
    sees(&env, "1 · new chat");
    click("1 · new chat");
    sees(&env, "→ new chat · claude");
    // What another Alt+Shift key came to is told here too.
    run::show(ctx, NittyId(3), true).unwrap();
    wait_for("the left pane on 3", || selected() == "3");
    t.sign(&ws.sidebar, Verb::Continue, 0).unwrap();
    sees(&env, "3 is not closed");
    run::show(ctx, NittyId(5), true).unwrap();
    sees(&env, "closed, writing reopens it");
    t.type_line(&home, "open again").unwrap();
    sees(&env, "you said open again");
    assert_eq!(store.get(NittyId(5)).unwrap().state(), State::Open);
    assert_eq!(one_at_a_time(&env, NittyId(5)).len(), 2);

    // A chat whose harness has its own screen keeps it, as one without a
    // driver would: a line for it is typed there, and nothing is driven.
    let own = store.create(None, "On its own", "on its own").unwrap();
    run::open_screen(ctx, own.id, Default::default()).unwrap();
    home_pane::show(ctx, target::Target::Chat(own.id), true).unwrap();
    assert_eq!(main_pane(&env), home);
    assert_eq!(
        submit::submit(ctx, target::Target::Chat(own.id), "typed there").unwrap(),
        submit::Sent::Screen(own.id)
    );
    assert_ne!(main_pane(&env), home);
    sees(&env, "typed there");
    assert!(!drive::driven(&store.get(own.id).unwrap()));

    // A line of several subjects: the kept part goes to the driven session.
    let split = store.create(None, "Parsers", "about parsers").unwrap();
    run::open(ctx, split.id, Default::default()).unwrap();
    wait_for("the turn's end", || waiting(split.id));
    shift::offer_split(
        store,
        split.id,
        "1. make the parser faster\n2. plan the holiday trip",
        &"0|1".parse().unwrap(),
    )
    .unwrap();
    wait_for("the new part's chat", || {
        store
            .get(NittyId(split.id.0 + 1))
            .is_ok_and(|c| c.state() == State::Open)
    });
    wait_for("the kept part", || {
        lines(store, split.id)
            .iter()
            .any(|l| l.contains("make the parser faster") && !l.contains("holiday"))
    });
    assert!(!store.get(split.id).unwrap().file(held::PASS).exists());

    // Left idle, a driven chat's process ends, but not one that asks.
    let asking = NittyId(split.id.0 + 1);
    wait_for("both turns' end", || waiting(split.id) && waiting(asking));
    headless::send(ctx, asking, "make a file").unwrap();
    wait_for("the question", || headless::asks(&store.get(asking).unwrap()));
    run::show(ctx, NittyId(3), true).unwrap();
    let limits = nanonities::domain::config::IdleLimits {
        after: 60.0,
        cap: 0,
        quiet: 0.0,
    };
    let now = nanonities::domain::clock::seconds();
    let mut idle = nanonities::app::idle::Idle::default();
    let mut tick = |now| {
        idle.tick(
            ctx,
            &nanonities::app::rows::gather(ctx).unwrap(),
            &Default::default(),
            limits,
            now,
        )
        .unwrap()
    };
    assert_eq!(tick(now), [NittyId(0); 0]);
    std::thread::sleep(std::time::Duration::from_millis(2100));
    let ended = tick(now + 100);
    assert!(
        ended.contains(&split.id) && !ended.contains(&asking) && !ended.contains(&NittyId(3)),
        "{ended:?}"
    );
    wait_for("the end", || {
        !drive::driven(&store.get(split.id).unwrap()) && t.pane_of(split.id).unwrap().is_none()
    });
    assert_eq!(store.get(split.id).unwrap().state(), State::Open);
    headless::send(ctx, split.id, "still here").unwrap();
    wait_for("the resume", || {
        lines(store, split.id).iter().any(|l| l.contains("still here"))
    });
    one_at_a_time(&env, split.id);

    // A kind approved for good, in chat 5: the drivers answer the next ones
    // themselves, and the one another chat was waiting with.
    run::show(ctx, NittyId(5), true).unwrap();
    sees(&env, "→ Build the thing");
    let allowed = |id: NittyId| {
        lines(store, id)
            .iter()
            .filter(|l| l.contains(r#""behavior":"allow""#))
            .count()
    };
    let make = || {
        wait_for("the turn's end", || waiting(NittyId(5)));
        t.type_line(&home, "make a file").unwrap();
    };
    let press = |key: &str| {
        sees(&env, "! 5 wants to run a command. Allow it?");
        std::thread::sleep(std::time::Duration::from_millis(500));
        t.keys(&home, &[key]).unwrap();
    };
    run::show(ctx, NittyId(5), true).unwrap();
    make();
    sees(&env, "2 wait for an answer");
    // Its own is not the oldest: picked from the list by going there.
    run::show(ctx, NittyId(3), true).unwrap();
    sees(&env, "→ Second talk");
    run::show(ctx, NittyId(5), true).unwrap();
    sees(&env, "alt+g  yes to `touch …` in every chat, from now on");
    press("M-g");
    wait_for("both answers", || allowed(NittyId(5)) == 1 && allowed(asking) == 1);
    assert_eq!(approve::list(store).unwrap().into_iter().collect::<Vec<_>>(), ["touch"]);
    make();
    wait_for("an answer without asking", || allowed(NittyId(5)) == 2);
    // Taken out of the list, it is asked again; auto-yes ends with the turn.
    approve::remove(store, "touch …").unwrap();
    // The second time with the keyboard in the left pane, after a switch there.
    let sidebar = t.workspace().unwrap().unwrap().sidebar;
    for (n, pane) in [(3, &home), (4, &sidebar)] {
        make();
        sees(&env, "! 5 wants to run a command. Allow it?");
        run::show(ctx, NittyId(3), false).unwrap();
        sees(&env, "→ Second talk");
        std::thread::sleep(std::time::Duration::from_millis(500));
        t.keys(pane, &["M-a"]).unwrap();
        wait_for("the answer", || allowed(NittyId(5)) == n);
        run::show(ctx, NittyId(5), true).unwrap();
        sees(&env, "→ Build the thing");
    }
    assert!(
        !lines(store, NittyId(5))
            .iter()
            .any(|l| l.contains("updatedPermissions")),
        "no rule in claude's settings"
    );

    // A new subject while a question is open stays in the same conversation:
    // its row speaks for the new chat, and the question is above in the flow.
    let last = || store.all().unwrap().iter().map(|n| n.id).max().unwrap();
    let flows = || nanonities::store::flow::Flows::new(&store.all().unwrap());
    let opens = |id: NittyId| {
        wait_for("the new chat", || store.get(id).is_ok_and(|c| c.state() == State::Open));
        wait_for("it is shown", || {
            target::target(store) == Some(target::Target::Chat(id))
        });
        wait_for("the turn's end", || waiting(id));
    };
    let asker = NittyId(last().0 + 1);
    run::compose(ctx, false).unwrap();
    sees(&env, "→ new chat · claude");
    t.type_line(&home, "Paint the wall").unwrap();
    opens(asker);
    t.type_line(&home, "Is it blue?").unwrap();
    sees(&env, "you said Is it blue?");
    wait_for("the turn's end", || waiting(asker));
    let party = NittyId(asker.0 + 1);
    shift::offer(store, asker, "plan the party").unwrap();
    opens(party);
    assert!(flows().together(asker, party));
    assert_eq!(store.get(party).unwrap().from, Some(asker));
    sees(&env, "→ plan the party");
    sees(&env, "you said Is it blue?");
    // The left pane has one row for both, and it asks nothing.
    let left = |a: &str, b: &str| {
        let s = t.capture(&t.workspace().unwrap().unwrap().sidebar).unwrap();
        let lines: Vec<&str> = s.lines().collect();
        lines.windows(2).any(|w| w[0].contains(a) && w[1].contains(b))
    };
    wait_for("the end on the left", || left("✓ plan the party", "finished · "));
    let side = t.capture(&t.workspace().unwrap().unwrap().sidebar).unwrap();
    assert!(
        !side.contains("Paint the wall") && !side.contains("asks: you said Is it"),
        "{side}"
    );
    assert!(
        lines(store, party)[1].contains("Is it blue?"),
        "the summary: {:?}",
        lines(store, party)
    );
    // Choosing the old chat aims at the end of the conversation too.
    run::show(ctx, asker, true).unwrap();
    sees(&env, "→ plan the party");
    sees(&env, "you said Is it blue?");
    t.type_line(&home, "yes it is").unwrap();
    sees(&env, "you said yes it is");
    assert!(lines(store, party).iter().any(|l| l.contains("yes it is")));
    // The last reply asks nothing: the same flow.
    wait_for("the turn's end", || waiting(party));
    let trip = NittyId(party.0 + 1);
    shift::offer(store, party, "plan the trip").unwrap();
    opens(trip);
    assert!(flows().together(asker, trip) && flows().together(party, trip));
    // Several subjects after a question: all in the flow, the last is shown.
    t.type_line(&home, "Is it far?").unwrap();
    sees(&env, "you said Is it far?");
    wait_for("the turn's end", || waiting(trip));
    shift::offer_split(
        store,
        trip,
        "1. plan the holiday trip\n2. buy a new bicycle",
        &"|0|1".parse().unwrap(),
    )
    .unwrap();
    wait_for("the first part's chat", || {
        store.get(NittyId(trip.0 + 1)).is_ok_and(|c| c.state() == State::Open)
    });
    opens(NittyId(trip.0 + 2));
    let f = flows();
    assert_eq!(
        [trip, NittyId(trip.0 + 1), NittyId(trip.0 + 2)].map(|id| f.of(id)),
        [asker; 3]
    );
    // A budget cut goes on with the subject, also after a question.
    t.type_line(&home, "Is it cheap?").unwrap();
    sees(&env, "you said Is it cheap?");
    wait_for("the turn's end", || waiting(NittyId(trip.0 + 2)));
    shift::offer_budget(store, NittyId(trip.0 + 2), "next step").unwrap();
    opens(NittyId(trip.0 + 3));
    assert!(flows().together(NittyId(trip.0 + 2), NittyId(trip.0 + 3)));
    // Also when its session has ended, with nobody to write the handoff.
    t.type_line(&home, "Is it soon?").unwrap();
    sees(&env, "you said Is it soon?");
    wait_for("the turn's end", || waiting(NittyId(trip.0 + 3)));
    headless::stop(ctx, &store.get(NittyId(trip.0 + 3)).unwrap()).unwrap();
    shift::offer_budget(store, NittyId(trip.0 + 3), "and the next").unwrap();
    opens(NittyId(trip.0 + 4));
    assert!(flows().together(NittyId(trip.0 + 3), NittyId(trip.0 + 4)));

    // Everything the user wrote is in the transcripts once.
    let all: Vec<String> = [1, 2, 5]
        .iter()
        .flat_map(|id| {
            let n = store.get(NittyId(*id)).unwrap();
            thread::of(&store.root, &n)
        })
        .filter_map(|e| if let entry::Entry::User(t) = e { Some(t) } else { None })
        .collect();
    for line in ["then this", "stay with it", "back again", "open again"] {
        assert_eq!(
            all.iter().filter(|l| l.as_str() == line).count(),
            1,
            "{line} in {all:?}"
        );
    }

    // The switch off again: the workspace as it was.
    fs::write(&config, text.replace("headless = true", "headless = false")).unwrap();
    let ctx = nanonities::app::ctx::Ctx::with(
        nanonities::store::Store {
            root: store.root.clone(),
        },
        nanonities::app::tmux::Tmux {
            socket: t.socket.clone(),
            session: t.session.clone(),
        },
        Some(config),
        env.ctx.exe.clone(),
    )
    .unwrap();
    wait_for("idle", || waiting(NittyId(5)) && waiting(NittyId(3)));
    let ws = run::workspace(&ctx).unwrap();
    assert!(ws.main != home && run::workspace(&ctx).unwrap().timeline.is_some());
    assert!(
        [NittyId(1), NittyId(2), NittyId(3), NittyId(5)]
            .iter()
            .all(|id| !drive::driven(&store.get(*id).unwrap()))
    );
}
