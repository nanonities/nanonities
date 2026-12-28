use super::asks::SEEN;
use super::draw::{HELD, LAST, one_line};
use super::input::Action;
use super::known::{ChatSnapshot, Host, overlay};
use super::*;
use crate::app::ctx::Ctx;
use crate::app::fallback::{self, Choice, Offer};
use crate::app::headless::CONFIRM;
use crate::app::home_pane::Report;
use crate::app::monitor;
use crate::app::target::{self, Target};
use crate::app::tmux::Tmux;
use crate::domain::activity::Doing;
use crate::domain::clock::{Timestamp, seconds};
use crate::domain::entry::Entry;
use crate::domain::harness::Harness;
use crate::domain::keys::Verb;
use crate::domain::limit::{Hit, LimitKind, UsageLimit};
use crate::domain::nitty::{NittyId, Session};
use crate::domain::shift::WAIT;
use crate::domain::slash::Slash;
use crate::domain::text::whole;
use crate::domain::turn;
use crate::domain::turn::Turn;
use crate::harness::drive::{self, Live, Request};
use crate::harness::driver::{self, Answer, Ask};
use crate::store::Store;
use crate::store::flow::Flows;
use crate::store::topics::Topics;
use crate::ui::band;
use crate::ui::compose::Editor;
use crate::ui::stats_box;
use crate::ui::timeline::Chat;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use std::collections::BTreeSet;
use std::fs;
use std::rc::Rc;
use std::time::{Duration, Instant};

fn home(live: Live) -> (Home, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::init(dir.path()).unwrap();
    store.create(None, "Parsers", "about parsers").unwrap();
    let n = store
        .start(NittyId(1), Session::on(Harness::Claude, "S".parse().unwrap()))
        .unwrap();
    let base = Rc::new(turn::turns(&n, Vec::new()));
    let doing = if live.busy { Doing::Running } else { Doing::Waiting };
    let mut h = Home {
        editor: Editor::new("", Harness::Claude, None),
        ..Home::default()
    };
    h.app.follow = true;
    h.app.accordion = true;
    h.app
        .chats
        .insert(NittyId(1), Chat::of(&n, &[], &Topics::default(), doing));
    h.app.turns.insert(NittyId(1), overlay(&n, &base, &live));
    h.known.insert(
        NittyId(1),
        ChatSnapshot {
            nitty: n,
            base,
            host: Host::Driver { question: false },
            live: Some(live),
            stamp: None,
        },
    );
    // Lays out.
    screen(&mut h);
    h.poll(true);
    (h, dir)
}

fn screen(h: &mut Home) -> String {
    let mut term = Terminal::new(TestBackend::new(70, 24)).unwrap();
    term.draw(|f| h.draw(f, Harness::Claude)).unwrap();
    let b = term.backend().buffer();
    (0..24)
        .map(|y| {
            (0..70)
                .map(|x| b[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_string()
                + "\n"
        })
        .collect()
}

fn tell(id: NittyId, r: Request) -> Action {
    Action::Tell(vec![(id, r)])
}

fn press(h: &mut Home, c: char, m: KeyModifiers) -> Action {
    h.key(KeyEvent::new(KeyCode::Char(c), m), Instant::now() + SEEN)
}

fn turn(entries: Vec<Entry>) -> Option<drive::LiveTurn> {
    Some(drive::LiveTurn {
        at: Some(Timestamp::now()),
        prompt: "about parsers".into(),
        entries,
    })
}

#[test]
fn a_running_turn_is_shown_as_it_is_written() {
    let (mut h, _d) = home(Live {
        busy: true,
        turn: turn(vec![Entry::Assistant("They par".into())]),
        ..Live::default()
    });
    let s = screen(&mut h);
    assert!(
        s.contains("1 · new chat") && s.contains("› about parsers") && s.contains("They par"),
        "{s}"
    );
    assert_eq!(s.matches("› about parsers").count(), 1, "{s}");
    assert!(s.contains("→ Parsers · claude · running, esc interrupts"), "{s}");
    assert_eq!(
        h.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), Instant::now()),
        tell(NittyId(1), Request::Interrupt)
    );
}

#[test]
fn background_jobs_have_a_moving_line_and_come_after_asks_and_turns() {
    let job = |name: &str, since| driver::Job {
        name: name.into(),
        since,
        shell: true,
    };
    let (mut h, _d) = home(Live {
        jobs: vec![job("Run the tests", 1_000)],
        ..Live::default()
    });
    let at = |h: &Home, ms: u128| h.working(1_000_000 + ms, 100).unwrap();
    assert_eq!(
        at(&h, 250_000).to_string().chars().skip(2).collect::<String>(),
        "In background: Run the tests · 4m 10s"
    );
    assert_ne!(at(&h, 250_000), at(&h, 250_100));
    assert!(at(&h, 251_000).to_string().ends_with("4m 11s"));
    assert!(screen(&mut h).contains("In background: Run the tests · "));
    let k = h.known.get_mut(&NittyId(1)).unwrap();
    // The last reply ended with a question: the jobs still come first.
    k.host = Host::Driver { question: true };
    assert_eq!(k.doing(), Doing::Background);
    k.live.as_mut().unwrap().busy = true;
    assert_eq!(k.doing(), Doing::Running);
    k.live.as_mut().unwrap().asks.push(Ask::default());
    assert_eq!(k.doing(), Doing::Asks);
    let live = k.live.as_mut().unwrap();
    (live.busy, live.asks) = (false, Vec::new());
    live.jobs = vec![job(&"long ".repeat(20), 1_000), job("b", 2_000)];
    assert!(at(&h, 5_000).to_string().ends_with("… +1 · 5s"), "{}", at(&h, 5_000));
    let k = h.known.get_mut(&NittyId(1)).unwrap();
    k.live.as_mut().unwrap().jobs.clear();
    assert_eq!(k.doing(), Doing::Waiting);
    // What a process that was killed left behind.
    k.live.as_mut().unwrap().jobs = vec![job("a", 1)];
    k.host = Host::None;
    assert_eq!(k.doing(), Doing::Ended);
}

#[test]
fn a_running_turn_has_a_moving_line_above_the_input() {
    let since = Timestamp::at("2026-12-23T10:00:00Z");
    let live = Live {
        busy: true,
        since: Some(since),
        turn: turn(vec![Entry::Tool("a".into()), Entry::Tool("b".into())]),
        ..Live::default()
    };
    let (mut h, _d) = home(live);
    let start = u128::from(since.millis());
    let at = |h: &Home, ms: u128| h.working(start + ms, 100).unwrap();
    let line = at(&h, 65_000).to_string();
    assert!(line.ends_with("… 1m 05s · 2 tool calls"), "{line}");
    // The star moves, the light too, the word stays.
    let (a, b) = (at(&h, 65_000), at(&h, 65_100));
    assert_ne!(a.spans[0], b.spans[0]);
    assert_ne!(a.spans, at(&h, 66_000).spans, "same star, the light elsewhere");
    assert_eq!(
        a.to_string().chars().skip(1).collect::<String>(),
        b.to_string().chars().skip(1).collect::<String>()
    );
    let s = screen(&mut h);
    let rows: Vec<&str> = s.lines().collect();
    let row = rows
        .iter()
        .position(|l| l.contains("tool calls") && l.contains('…'))
        .expect("the line");
    assert!(rows[row + 1].starts_with('╭'), "{s}");

    // What moves now is at its end, and with nothing moving it rests.
    let mut now = monitor::Reading {
        sent: 41_000,
        received: 840,
        ..Default::default()
    };
    h.readings.insert(NittyId(1), now.clone());
    let line = at(&h, 65_000).to_string();
    assert!(line.ends_with("· model  ↑ 41 KB  ↓ 840 B/s"), "{line}");
    assert_ne!(at(&h, 65_000), at(&h, 65_100));
    now.still = 14_000;
    h.readings.insert(NittyId(1), now);
    assert!(at(&h, 65_000).to_string().ends_with(" · model  quiet 14 s"));
    assert_eq!(at(&h, 65_000), at(&h, 65_100));
    let live = h.known.get_mut(&NittyId(1)).unwrap().live.as_mut().unwrap();
    live.calls = vec![driver::Call {
        id: "a".into(),
        name: format!("Bash: {}", "long ".repeat(20)),
        since: (start / 1000) as u64,
    }];
    let line = at(&h, 65_000);
    assert!(line.to_string().ends_with("… · 1m 05s · idle"), "{line}");
    assert!(line.width() <= 100);

    let k = h.known.get_mut(&NittyId(1)).unwrap().live.as_mut().unwrap();
    k.busy = false;
    assert_eq!(h.working(start, 100), None);
    h.sending = true;
    assert!(h.working(start, 100).unwrap().to_string().contains("Sending…"));
    assert_eq!(
        [
            crate::domain::clock::lasted(9),
            crate::domain::clock::lasted(60),
            crate::domain::clock::lasted(7_380)
        ],
        ["9s", "1m 00s", "2h 03m"]
    );
}

#[test]
fn the_transcript_wins_once_it_has_more() {
    let (h, _d) = home(Live::default());
    let n = &h.known[&NittyId(1)].nitty;
    let t = |at: u64, k: usize| Turn {
        at: Some(Timestamp::minute(at)),
        prompt: "p".into(),
        entries: vec![Entry::Tool("t".into()); k],
    };
    let live = |k: usize| Live {
        turn: Some(drive::LiveTurn {
            at: Some(Timestamp::minute(5)),
            prompt: "p".into(),
            entries: vec![Entry::Tool("l".into()); k],
        }),
        ..Live::default()
    };
    let shape = |base: Vec<Turn>, k| {
        overlay(n, &Rc::new(base), &live(k))
            .iter()
            .map(|t| t.entries.len())
            .collect::<Vec<_>>()
    };
    assert_eq!(shape(vec![t(1, 2)], 1), [2, 1], "not in the transcript yet");
    assert_eq!(shape(vec![t(1, 2), t(6, 1)], 3), [2, 3]);
    assert_eq!(shape(vec![t(1, 2), t(6, 4)], 3), [2, 4]);
    let mut asked = live(3);
    asked.turn.as_mut().unwrap().prompt = crate::domain::prompt::handoff_prompt(std::path::Path::new("/h"));
    assert_eq!(
        overlay(n, &Rc::new(vec![t(1, 2)]), &asked).len(),
        1,
        "n8s's own prompt is no turn of the user"
    );
}

#[test]
fn a_permission_needs_an_alt_key_and_shows_all_it_would_do() {
    let ask = Ask {
        kinds: vec!["rm".into()],
        ..bash("rm -r build")
    };
    let (mut h, _d) = home(Live {
        busy: true,
        turn: turn(Vec::new()),
        asks: vec![ask],
        ..Live::default()
    });
    let s = screen(&mut h);
    assert!(s.contains("! 1 wants to run a command. Allow it?\n  Clean\n  $ rm -r build\n  alt+y") && s.contains("alt+a  yes to all in 1, until its turn ends\n  alt+g  yes to `rm …` in every chat, from now on\n  alt+n  no"), "{s}");
    assert_eq!(press(&mut h, 'y', KeyModifiers::NONE), Action::None);
    assert_eq!(h.editor.text(), "y", "a typed letter is text");
    let soon = h.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::ALT), Instant::now());
    assert_eq!(soon, Action::None, "not read yet");
    assert_eq!(
        press(&mut h, 'y', KeyModifiers::ALT),
        tell(
            NittyId(1),
            Request::Answer {
                id: "R".into(),
                answer: Answer::Allow
            }
        )
    );
    assert_eq!(press(&mut h, 'y', KeyModifiers::ALT), Action::None, "answered once");
}

#[test]
fn the_menu_answers_only_what_was_asked_when_it_opened() {
    let live = |id: &str| Live {
        busy: true,
        turn: turn(Vec::new()),
        asks: vec![Ask {
            id: id.into(),
            ..bash("rm -r build")
        }],
        ..Live::default()
    };
    let enter = |h: &mut Home| {
        let k = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        h.key(k, Instant::now() + SEEN)
    };
    let (mut h, _d) = home(live("R"));
    screen(&mut h);
    press(&mut h, '?', KeyModifiers::NONE);
    assert!(h.menu.is_some() && h.editor.is_empty());
    let yes = Request::Answer {
        id: "R".into(),
        answer: Answer::Allow,
    };
    let mut other = h.known.get(&NittyId(1)).unwrap().live.clone();
    assert_eq!(enter(&mut h), tell(NittyId(1), yes));

    // Another ask came while the menu was open.
    let (mut h, _d) = home(live("R"));
    screen(&mut h);
    press(&mut h, '?', KeyModifiers::NONE);
    other.as_mut().unwrap().asks[0].id = "S".into();
    h.known.get_mut(&NittyId(1)).unwrap().live = other;
    assert_eq!(enter(&mut h), Action::None);
    assert!(
        h.menu.is_none() && h.status.contains("nothing was answered"),
        "{}",
        h.status
    );

    // After a space or other text it is a letter.
    press(&mut h, 'a', KeyModifiers::NONE);
    press(&mut h, '?', KeyModifiers::NONE);
    assert!(h.menu.is_none());
    assert_eq!(h.editor.text(), "a?");
}

#[test]
fn alt_m_switches_the_mode_which_is_always_shown() {
    let (mut h, _d) = home(Live::default());
    let foot = |h: &mut Home| screen(h).lines().last().unwrap().to_string();
    assert!(foot(&mut h).ends_with(" asks (alt+m)"), "{}", foot(&mut h));
    h.mode = Some("auto".into());
    assert!(foot(&mut h).ends_with(" auto (alt+m)"));
    h.status = "something long to tell the user, which is more than what fits on it".into();
    assert!(foot(&mut h).ends_with(" auto (alt+m)"), "beside what is told");
    assert_eq!(press(&mut h, 'm', KeyModifiers::ALT), Action::Mode);
    assert_eq!(press(&mut h, 'm', KeyModifiers::NONE), Action::None);
    assert_eq!(h.editor.text(), "m", "a typed letter is text");
}

fn bash(command: &str) -> Ask {
    Ask {
        id: "R".into(),
        title: "Bash: Clean".into(),
        wants: "run a command".into(),
        about: "Clean".into(),
        short: format!("$ {command}"),
        detail: command.into(),
        ..Ask::default()
    }
}

fn asking(ask: Ask) -> (Home, tempfile::TempDir) {
    home(Live {
        busy: true,
        turn: turn(Vec::new()),
        asks: vec![ask],
        ..Live::default()
    })
}

fn mouse(h: &mut Home, kind: MouseEventKind, row: usize) -> Action {
    h.mouse(
        MouseEvent {
            kind,
            column: 5,
            row: row as u16,
            modifiers: KeyModifiers::NONE,
        },
        Instant::now() + SEEN,
    )
}

#[test]
fn a_long_command_is_cut_says_so_and_opens_with_alt_v() {
    let command: String = (1..=60).map(|i| format!("echo step-{i}\n")).collect();
    let (mut h, _d) = asking(bash(&command));
    let s = screen(&mut h);
    assert!(
        s.contains("  $ echo step-1 ⏎ echo step-2") && s.contains("… (alt+v shows all)\n  alt+y"),
        "{s}"
    );
    assert!(s.contains("! waits for your answer: run a command · Clean"), "{s}");
    assert_eq!(s.matches("step-1 ").count(), 1, "not in the timeline: {s}");

    assert_eq!(press(&mut h, 'v', KeyModifiers::ALT), Action::None);
    let s = screen(&mut h);
    assert!(
        s.contains("all that 1 asks for") && s.contains("\necho step-2\n") && s.contains("(alt+v closes)"),
        "{s}"
    );
    assert!(
        s.contains("alt+y  yes, this time") && s.contains("alt+n  no") && s.contains("more lines"),
        "{s}"
    );
    for _ in 0..60 {
        h.key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE), Instant::now());
    }
    let s = screen(&mut h);
    assert!(s.contains("\necho step-60\n") && !s.contains("more lines"), "{s}");
    assert_eq!(
        h.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::ALT), Instant::now()),
        Action::None,
        "the guard holds while it is open"
    );
    press(&mut h, 'v', KeyModifiers::ALT);
    assert!(screen(&mut h).contains("› about parsers"));

    // The same with the mouse, and esc closes it before it cuts the turn.
    let row = |s: &str, what: &str| s.lines().position(|l| l.contains(what)).unwrap();
    let s = screen(&mut h);
    mouse(
        &mut h,
        MouseEventKind::Down(MouseButton::Left),
        row(&s, "alt+v shows all"),
    );
    screen(&mut h);
    mouse(&mut h, MouseEventKind::ScrollDown, 0);
    let s = screen(&mut h);
    assert!(s.contains("\necho step-4\n") && !s.contains("\necho step-3\n"), "{s}");
    assert_eq!(
        h.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), Instant::now()),
        Action::None
    );
    assert!(screen(&mut h).contains("(alt+v shows all)"));
    press(&mut h, 'v', KeyModifiers::ALT);
    let s = screen(&mut h);
    let action = mouse(&mut h, MouseEventKind::Down(MouseButton::Left), row(&s, "alt+n  no"));
    assert_eq!(
        action,
        tell(
            NittyId(1),
            Request::Answer {
                id: "R".into(),
                answer: Answer::Deny
            }
        )
    );
    assert!(!h.reading(), "closed with its ask");
}

#[test]
fn a_short_command_is_whole_and_an_edit_names_its_file() {
    let (mut h, _d) = asking(bash("ls\nrm b"));
    let s = screen(&mut h);
    assert!(s.contains("  $ ls ⏎ rm b\n") && !s.contains("alt+v"), "{s}");
    let edit = Ask {
        wants: "edit /a/b.rs".into(),
        about: String::new(),
        short: "- x\n+ z\n".into(),
        detail: "/a/b.rs\n- x\n+ z\n".into(),
        ..bash("")
    };
    let (mut h, _d) = asking(edit);
    let s = screen(&mut h);
    assert!(
        s.contains("! 1 wants to edit /a/b.rs. Allow it?\n  - x ⏎ + z\n  alt+y"),
        "{s}"
    );
    assert!(s.contains("waits for your answer: edit /a/b.rs\n"), "{s}");
}

#[test]
fn an_ask_of_an_older_build_shows_its_title() {
    let old: Ask = serde_json::from_str(r#"{"id":"R","title":"Bash: Clean","detail":"rm -r build"}"#).unwrap();
    let (mut h, _d) = asking(old);
    let s = screen(&mut h);
    assert!(s.contains("! 1 asks: Bash: Clean\n  rm -r build\n  alt+y"), "{s}");
}

#[test]
fn what_would_be_done_hides_nothing() {
    assert_eq!(one_line("12345", 5, "!"), "12345");
    assert_eq!(one_line("123456", 5, "!"), "123…!");
    assert_eq!(one_line("日本語", 5, "!"), "日…!", "by columns");
    assert_eq!(one_line("a\r\u{202e}b", 9, ""), "a␍�b");
    assert_eq!(whole("ab  cd\nabcdefgh", 5), ["ab  ", "cd", "abcde", "fgh"]);
    assert_eq!(whole("日本語", 4), ["日本", "語"]);
    let long = Ask {
        about: "word ".repeat(60),
        ..bash("ls")
    };
    let (mut h, _d) = asking(long);
    let s = screen(&mut h);
    assert!(s.contains("word…\n  $ ls\n"), "{s}");
}

#[test]
fn questions_are_answered_one_after_the_other() {
    let q = |t: &str| driver::Question {
        text: t.into(),
        options: vec![("Tea".into(), "hot".into()), ("Coffee".into(), "strong".into())],
    };
    let ask = Ask {
        id: "Q".into(),
        title: "a question".into(),
        questions: vec![q("Drink?"), q("Again?")],
        ..Ask::default()
    };
    let (mut h, _d) = home(Live {
        busy: true,
        turn: turn(Vec::new()),
        asks: vec![ask],
        ..Live::default()
    });
    assert!(screen(&mut h).contains("alt+2  Coffee: strong"));
    assert_eq!(press(&mut h, '2', KeyModifiers::ALT), Action::None);
    assert!(screen(&mut h).contains("(2/2): Again?"));
    h.editor.insert("water");
    let action = h.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), Instant::now() + SEEN);
    assert_eq!(
        action,
        tell(
            NittyId(1),
            Request::Answer {
                id: "Q".into(),
                answer: Answer::Replies(vec!["Coffee".into(), "water".into()])
            }
        )
    );
}

#[test]
fn a_new_chat_names_its_harness_and_a_chat_its_state() {
    let (mut h, _d) = home(Live {
        queue: ["and then".to_string()].into(),
        note: "gone".into(),
        ..Live::default()
    });
    let s = screen(&mut h);
    assert!(s.contains("gone (not sent yet: and then)"), "{s}");
    h.set_target(Target::New { on: None });
    assert!(screen(&mut h).contains("→ new chat · claude"));
    for name in ["codex", "pi"] {
        press(&mut h, 'h', KeyModifiers::ALT);
        assert!(screen(&mut h).contains(&format!("→ new chat · {name}")));
    }
    h.editor.insert("hello");
    let action = h.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), Instant::now());
    assert_eq!((action, h.editor.text()), (Action::Send("hello".into()), String::new()));
}

fn close(h: &mut Home, id: NittyId) {
    let nitty = &mut h.known.get_mut(&id).unwrap().nitty;
    *nitty = nitty.clone().close().unwrap();
}

/// Chats 2 and 3 beside [`home`]'s 1, in the order 1, 2, 3.
fn three(live: Live) -> (Home, tempfile::TempDir) {
    let (mut h, d) = home(live);
    let store = Store {
        root: d.path().to_path_buf(),
    };
    for id in [2, 3] {
        store
            .create(None, &format!("Chat {id}"), &format!("prompt {id}"))
            .unwrap();
        let n = store
            .start(NittyId(id), Session::on(Harness::Claude, "S".parse().unwrap()))
            .unwrap();
        let base = Rc::new(vec![Turn {
            at: Some(Timestamp::at(&format!("210{id}-01-01T00:00:00Z"))),
            prompt: format!("prompt {id}"),
            entries: vec![Entry::Assistant(format!("reply {id}"))],
        }]);
        h.app
            .chats
            .insert(NittyId(id), Chat::of(&n, &[], &Topics::default(), Doing::Waiting));
        h.known.insert(
            NittyId(id),
            ChatSnapshot {
                nitty: n,
                base,
                host: Host::Driver { question: id == 2 },
                live: Some(Live::default()),
                stamp: None,
            },
        );
    }
    // Before any real time: 1, 2, 3.
    h.app.opened = (1..=3).map(|id| (NittyId(id), Timestamp::minute(id.into()))).collect();
    h.app.open.clear();
    h.poll(true);
    (h, d)
}

fn arrow(h: &mut Home, code: KeyCode, m: KeyModifiers) -> Action {
    h.key(KeyEvent::new(code, m), Instant::now())
}

#[test]
fn a_sent_line_or_a_chosen_chat_folds_the_others() {
    let (mut h, _d) = three(Live {
        busy: true,
        turn: turn(vec![Entry::Assistant("They parse".into())]),
        ..Live::default()
    });
    let s = screen(&mut h);
    assert!(
        s.contains("● 1 · about parsers") && s.contains("running") && s.contains("◆ 2 · prompt 2"),
        "{s}"
    );
    assert!(
        s.contains("3 · new chat") && s.contains("reply 3"),
        "the last one is where the input writes: {s}"
    );
    h.set_target(Target::Chat(NittyId(2)));
    assert_eq!(h.app.open, [NittyId(2)].into(), "one at a time");
    h.sent();
    assert_eq!(h.app.open, [NittyId(2)].into());
    h.set_target(Target::Chat(NittyId(3)));
    assert_eq!(
        h.app.open,
        [NittyId(3)].into(),
        "another conversation, chosen after a line"
    );
    // A new prompt has no block yet.
    h.set_target(Target::New { on: None });
    h.sent();
    h.poll(true);
    assert!(h.app.open.is_empty() && screen(&mut h).contains("✓ 3 · prompt 3"));
}

#[test]
fn a_cross_on_the_box_and_on_open_headings_closes() {
    let (mut h, _d) = three(Live::default());
    h.set_target(Target::Chat(NittyId(2)));
    h.app.unfold(NittyId(3));
    let s = screen(&mut h);
    let at = |s: &str| -> Vec<(u16, u16)> {
        s.lines()
            .enumerate()
            .filter_map(|(y, l)| Some((l.chars().position(|c| c == '✕')? as u16, y as u16)))
            .collect()
    };
    // The headings of 2 and 3, and the box; 1 is folded.
    let all = at(&s);
    assert_eq!(
        all.iter().map(|&(x, y)| h.close_button_at(x, y)).collect::<Vec<_>>(),
        [Some(NittyId(2)), Some(NittyId(3)), Some(NittyId(2))],
        "{s}"
    );
    let (_, y) = all[1];
    assert_eq!(
        (h.close_button_at(5, y), h.click(y)),
        (None, Action::Focus(NittyId(3))),
        "elsewhere, a heading still aims the input"
    );

    // 3 closed: its line, and a new prompt, whose box has no ✕.
    close(&mut h, NittyId(3));
    h.set_target(Target::New { on: None });
    h.poll(true);
    h.reported(Report::Closed(NittyId(3)), Instant::now());
    h.poll(true);
    let s = screen(&mut h);
    assert_eq!(h.destination(), Target::New { on: None });
    assert!(
        s.contains("  3 · prompt 3") && !s.contains("reply 3") && s.contains("3 closed"),
        "{s}"
    );
    assert_eq!(at(&s).len(), 0, "none is open: 2 folded at the click on 3: {s}");
    // The next key takes the report off.
    press(&mut h, 'a', KeyModifiers::NONE);
    assert!(screen(&mut h).contains("↵ send  alt+↵ new line"));
    // Aimed at again, it opens and can be written in.
    h.set_target(Target::Chat(NittyId(3)));
    assert!(screen(&mut h).contains("closed, writing reopens it"));
    // "Again" goes away when it would no longer cut the turn.
    h.reported(Report::Running(NittyId(1)), Instant::now());
    assert!(screen(&mut h).contains("1: a turn is running: again to cut it and close"));
    h.report = Instant::now()
        .checked_sub(CONFIRM)
        .map(|t| (Report::Running(NittyId(1)), t));
    assert!(!screen(&mut h).contains("again to cut"));
}

/// [`three`], where 2 is under 1 and 3 under 2.
fn talk(live: Live) -> (Home, tempfile::TempDir) {
    let (mut h, d) = three(live);
    for id in [2, 3] {
        h.known.get_mut(&NittyId(id)).unwrap().nitty.ancestors = (1..id).map(NittyId).collect();
    }
    h.app.flows = Flows::new(h.known.values().map(|k| &k.nitty));
    h.poll(true);
    (h, d)
}

#[test]
fn a_line_goes_to_the_latest_chat_whichever_was_chosen() {
    let (mut h, _d) = talk(Live::default());
    let s = screen(&mut h);
    assert_eq!(s.matches("new chat").count(), 1, "one heading: {s}");
    assert!(
        ["› prompt 2", "reply 2", "› prompt 3", "reply 3"]
            .iter()
            .all(|t| s.contains(t)),
        "{s}"
    );
    h.set_target(Target::Chat(NittyId(1)));
    assert!(screen(&mut h).contains("→ Chat 3"));
    h.editor.insert("go on");
    assert_eq!(
        h.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), Instant::now()),
        Action::Send("go on".into())
    );
    h.sent();
    assert_eq!(
        (h.target, h.app.open.clone()),
        (Some(Target::Chat(NittyId(3))), [NittyId(3)].into())
    );
    // The hint of a cut, for as long as the line waits.
    h.sending = false;
    h.held_since = Some(Instant::now());
    assert!(screen(&mut h).contains(HELD));
    h.held_since = Instant::now().checked_sub(WAIT);
    let s = screen(&mut h);
    assert!(!s.contains("new context") && s.contains("↵ send"), "{s}");
    // One of it closed: the rest goes on.
    close(&mut h, NittyId(1));
    h.reported(Report::Closed(NittyId(1)), Instant::now());
    assert_eq!(h.app.open, [NittyId(3)].into());
}

#[test]
fn a_sibling_made_elsewhere_does_not_take_the_next_line() {
    let (mut h, _d) = talk(Live::default());
    // 2 and 3 are both under 1; the last line was in 2.
    let wrote = |h: &mut Home, id, at| {
        let file = h.known[&NittyId(id)].nitty.file(crate::domain::nitty::WROTE);
        fs::write(file, u64::to_string(&at)).unwrap();
        h.app.set_flows(Flows::new(h.known.values().map(|k| &k.nitty)));
    };
    h.known.get_mut(&NittyId(3)).unwrap().nitty.ancestors = vec![NittyId(1)];
    wrote(&mut h, 2, u64::MAX - 2);
    h.set_target(Target::Chat(NittyId(1)));
    assert_eq!(h.destination(), Target::Chat(NittyId(2)));
    wrote(&mut h, 3, u64::MAX - 1);
    h.pin();
    assert_eq!(h.app.flows.of(NittyId(1)), NittyId(3));
    assert_eq!(h.destination(), Target::Chat(NittyId(2)));
    // Chosen again, it is the latest.
    h.set_target(Target::Chat(NittyId(1)));
    assert_eq!(h.destination(), Target::Chat(NittyId(3)));
    // Written in itself, it goes on by itself.
    wrote(&mut h, 1, u64::MAX);
    assert_eq!(h.destination(), Target::Chat(NittyId(1)));
}

#[test]
fn an_older_chats_question_can_be_answered_by_typing() {
    let q = driver::Question {
        text: "Drink?".into(),
        options: Vec::new(),
    };
    let ask = Ask {
        id: "Q".into(),
        title: "a question".into(),
        questions: vec![q],
        ..Ask::default()
    };
    let (mut h, _d) = talk(Live {
        busy: true,
        turn: turn(Vec::new()),
        asks: vec![ask],
        ..Live::default()
    });
    let s = screen(&mut h);
    assert!(s.contains("! 1 asks (1/1): Drink?") && s.contains("→ Chat 3"), "{s}");
    let y = s.lines().position(|l| l.contains("click here to type")).unwrap();
    assert_eq!(
        mouse(&mut h, MouseEventKind::Down(MouseButton::Left), y),
        Action::Open(NittyId(1))
    );
    assert!(screen(&mut h).contains("→ your answer to 1's question · Parsers"));
    h.editor.insert("water");
    let action = h.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), Instant::now() + SEEN);
    assert_eq!(
        action,
        tell(
            NittyId(1),
            Request::Answer {
                id: "Q".into(),
                answer: Answer::Replies(vec!["water".into()])
            }
        )
    );
    assert!(screen(&mut h).contains("→ Chat 3"), "then the end again");
    // Folded, a click goes to what waits.
    h.answered.clear();
    h.app.fold_all_but(None);
    let s = screen(&mut h);
    let y = s.lines().position(|l| l.starts_with("! 3 · prompt 3")).expect(&s);
    assert_eq!(h.click(y as u16), Action::Open(NittyId(1)));
}

#[test]
fn a_folded_chat_says_that_it_waits_for_an_answer() {
    let ask = bash("rm -r build");
    let (mut h, _d) = three(Live {
        busy: true,
        turn: turn(Vec::new()),
        asks: vec![ask],
        ..Live::default()
    });
    let s = screen(&mut h);
    let y = s
        .lines()
        .position(|l| l.starts_with("! 1 · about parsers") && l.trim_end().ends_with("waits for your answer"))
        .expect(&s);
    assert_eq!(h.click(y as u16), Action::Open(NittyId(1)));
    let s = screen(&mut h);
    assert!(
        s.contains("! 1 wants to run a command") && !s.contains("reply 3"),
        "open alone, with its answers under the timeline: {s}"
    );
}

/// [`three`], where 1 to 3 run and ask, in the order 2, 3, 1.
fn asking_three(asks: [Ask; 3]) -> (Home, tempfile::TempDir) {
    let (mut h, d) = three(Live::default());
    for ((id, at), ask) in [(1, 3), (2, 1), (3, 2)].into_iter().zip(asks) {
        let live = Live {
            busy: true,
            turn: turn(Vec::new()),
            asks: vec![Ask {
                at: Some(Timestamp::minute(at)),
                ..ask
            }],
            ..Live::default()
        };
        h.known.get_mut(&NittyId(id)).unwrap().live = Some(live);
    }
    h.poll(true);
    (h, d)
}

fn allow(id: NittyId) -> (NittyId, Request) {
    (
        id,
        Request::Answer {
            id: "R".into(),
            answer: Answer::Allow,
        },
    )
}

#[test]
fn one_queue_for_all_chats_the_oldest_first() {
    let (mut h, _d) = asking_three([bash("one"), bash("two"), bash("three")]);
    h.set_target(Target::New { on: None });
    h.editor.insert("a draft");
    let s = screen(&mut h);
    assert!(
        s.contains("! 2 wants to run a command")
            && s.contains("3 wait for an answer; alt+l lists them")
            && s.contains("$ two"),
        "{s}"
    );
    // The same id in every chat: the answer goes to the one that asked.
    let t = Instant::now() + SEEN;
    let key = |h: &mut Home, c, at| h.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT), at);
    assert_eq!(key(&mut h, 'y', t), Action::Tell(vec![allow(NittyId(2))]));
    let s = screen(&mut h);
    assert!(
        s.contains("! 3 wants to run a command") && s.contains("$ three") && s.contains("2 wait"),
        "{s}"
    );
    assert_eq!(
        key(&mut h, 'y', t),
        Action::None,
        "a second press was for the one before"
    );
    assert_eq!(
        key(&mut h, 'n', t + SEEN),
        tell(
            NittyId(3),
            Request::Answer {
                id: "R".into(),
                answer: Answer::Deny
            }
        )
    );
    assert!(screen(&mut h).contains("! 1 wants") && !screen(&mut h).contains("alt+l"));
    assert_eq!(
        (h.destination(), h.editor.text()),
        (Target::New { on: None }, "a draft".into()),
        "neither moves"
    );
    assert_eq!(key(&mut h, 'y', t + SEEN * 2), Action::Tell(vec![allow(NittyId(1))]));
    assert!(h.ask().is_none() && !screen(&mut h).contains("Allow it?"));
    // Taken off by the driver, the same id may be asked again.
    for on in [false, true] {
        h.known.get_mut(&NittyId(2)).unwrap().live.as_mut().unwrap().asks =
            if on { vec![bash("again")] } else { Vec::new() };
        h.poll(true);
    }
    assert!(screen(&mut h).contains("$ again"));
}

#[test]
fn the_list_shows_all_that_waits_and_a_click_picks_one() {
    let (mut h, _d) = asking_three([bash("one"), bash("two"), bash("three")]);
    assert_eq!(press(&mut h, 'l', KeyModifiers::ALT), Action::None);
    let s = screen(&mut h);
    assert!(
        s.contains("── 3 wait for an answer") && s.contains("$ one") && s.contains("$ three"),
        "{s}"
    );
    let y = s.lines().position(|l| l.contains("$ one")).unwrap();
    assert_eq!(mouse(&mut h, MouseEventKind::Down(MouseButton::Left), y), Action::None);
    let s = screen(&mut h);
    assert!(
        s.contains("! 1 wants") && !s.contains("── 3 wait") && s.contains("$ one"),
        "{s}"
    );
    press(&mut h, 'l', KeyModifiers::ALT);
    h.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), Instant::now());
    assert!(h.list.is_none());
}

#[test]
fn auto_yes_for_one_chat_or_for_all_that_run() {
    let push = Ask {
        always_asked: Some("git push".into()),
        ..bash("git push")
    };
    let (mut h, _d) = asking_three([bash("one"), push, bash("three")]);
    // What is always asked is on screen: it is answered too.
    let s = screen(&mut h);
    assert!(
        s.contains("always asked: git push")
            && s.contains("yes to this and all else in 2")
            && s.contains("alt+shift+a")
            && !s.contains("alt+g"),
        "{s}"
    );
    assert_eq!(press(&mut h, 'g', KeyModifiers::ALT), Action::None);
    assert_eq!(
        press(&mut h, 'a', KeyModifiers::ALT),
        Action::Tell(vec![(NittyId(2), Request::Auto(true)), allow(NittyId(2))])
    );
    assert!(!screen(&mut h).contains("$ git push"), "the next one comes up");
    let later = Instant::now() + SEEN * 3;
    h.known.get_mut(&NittyId(1)).unwrap().live.as_mut().unwrap().busy = false;
    let action = h.key(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::ALT), later);
    assert_eq!(
        action,
        Action::Tell(vec![
            (NittyId(2), Request::Auto(true)),
            (NittyId(3), Request::Auto(true)),
            allow(NittyId(3))
        ]),
        "1 does not run"
    );
    // Shown on the chat, and turned off by a key.
    h.known.get_mut(&NittyId(2)).unwrap().live.as_mut().unwrap().auto = true;
    h.set_target(Target::Chat(NittyId(2)));
    h.poll(true);
    let s = screen(&mut h);
    assert!(
        s.contains("2 · new chat · auto-yes") && s.contains("auto-yes (alt+o)"),
        "{s}"
    );
    assert_eq!(
        press(&mut h, 'o', KeyModifiers::ALT),
        tell(NittyId(2), Request::Auto(false))
    );
}

#[test]
fn alt_g_offers_only_new_kinds_or_says_why_not() {
    let (mut h, _d) = asking(Ask {
        kinds: vec!["cd".into(), "cargo test".into()],
        new_kinds: vec!["cargo test".into()],
        ..bash("cd a && cargo test x")
    });
    let s = screen(&mut h);
    assert!(s.contains("alt+g  yes to `cargo test …` in every chat"), "{s}");
    assert!(
        matches!(press(&mut h, 'g', KeyModifiers::ALT), Action::Approve(kinds, NittyId(1), Request::Answer { answer: Answer::Allow, .. }) if kinds == ["cargo test"])
    );
    let (mut h, _d) = asking(Ask {
        no_kind: Some("`$X` is a variable or a substitution".into()),
        ..bash("ls $X")
    });
    let s = screen(&mut h);
    assert!(
        s.contains("not offered for good: `$X` is a variable") && !s.contains("alt+g"),
        "{s}"
    );
}

#[test]
fn alt_g_approves_the_kinds_it_shows() {
    let (mut h, _d) = asking(Ask {
        kinds: vec!["cd".into(), "cargo test".into()],
        ..bash("cd a && cargo test x")
    });
    let s = screen(&mut h);
    assert!(s.contains("alt+g  yes to `cd …`, `cargo test …` in every chat"), "{s}");
    assert_eq!(
        h.key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::ALT), Instant::now()),
        Action::None,
        "not read yet"
    );
    let yes = Request::Answer {
        id: "R".into(),
        answer: Answer::Allow,
    };
    assert_eq!(
        press(&mut h, 'g', KeyModifiers::ALT),
        Action::Approve(vec!["cd".into(), "cargo test".into()], NittyId(1), yes)
    );
    let (mut h, _d) = asking(bash("ls $X"));
    assert!(!screen(&mut h).contains("alt+g"));
    assert_eq!(press(&mut h, 'g', KeyModifiers::ALT), Action::None);
    assert!(h.ask().is_some() && h.status_text().contains("cannot be approved for good"));
}

#[test]
fn a_typed_line_answers_a_question_only_when_the_title_says_so() {
    let q = |t: &str| Ask {
        id: "R".into(),
        title: "a question".into(),
        questions: vec![driver::Question {
            text: t.into(),
            options: vec![("Tea".into(), "hot".into())],
        }],
        ..Ask::default()
    };
    let (mut h, _d) = asking_three([q("Drink?"), q("Eat?"), q("Sleep?")]);
    // 2 asks first, and the input names 3, which asks too.
    assert_eq!(h.destination(), Target::Chat(NittyId(3)));
    let s = screen(&mut h);
    assert!(
        s.contains("! 2 asks (1/1): Eat?")
            && s.contains("click here to type an answer")
            && !s.contains("your answer to"),
        "{s}"
    );
    let enter = |h: &mut Home, at| h.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), at);
    h.editor.insert("a line");
    assert_eq!(enter(&mut h, Instant::now() + SEEN), Action::Send("a line".into()));
    // Going to a chat brings up what it asks.
    let y = s.lines().position(|l| l.contains("click here to type")).unwrap();
    assert_eq!(
        mouse(&mut h, MouseEventKind::Down(MouseButton::Left), y),
        Action::Open(NittyId(2))
    );
    h.set_target(Target::Chat(NittyId(1)));
    let s = screen(&mut h);
    assert!(
        s.contains("! 1 asks (1/1): Drink?") && s.contains("→ your answer to 1's question"),
        "{s}"
    );
    assert!(
        s.contains("! waits for your answer: Drink?") && s.contains("\n  1  Tea: hot"),
        "whole, at the chat's end: {s}"
    );
    h.editor.insert("water");
    assert_eq!(enter(&mut h, Instant::now()), Action::None);
    assert_eq!(h.editor.text(), "water", "too soon: kept");
    assert_eq!(
        enter(&mut h, Instant::now() + SEEN),
        tell(
            NittyId(1),
            Request::Answer {
                id: "R".into(),
                answer: Answer::Replies(vec!["water".into()])
            }
        )
    );
    assert!(screen(&mut h).contains("! 2 asks"), "then the oldest again");
}

#[test]
fn alt_arrows_walk_the_chats_and_plain_ones_scroll() {
    let (mut h, _d) = three(Live::default());
    let both = KeyModifiers::ALT;
    assert_eq!(arrow(&mut h, KeyCode::Down, both), Action::None, "3 is the last");
    // Two at once: each one counts.
    assert_eq!(arrow(&mut h, KeyCode::Up, both), Action::Step(NittyId(2)));
    assert_eq!(arrow(&mut h, KeyCode::Up, both), Action::Step(NittyId(1)));
    assert_eq!(
        (h.destination(), h.app.open.clone()),
        (Target::Chat(NittyId(1)), [NittyId(1)].into())
    );
    assert_eq!(arrow(&mut h, KeyCode::Up, both), Action::None);
    assert_eq!(arrow(&mut h, KeyCode::Down, both), Action::Step(NittyId(2)));
    assert_eq!(arrow(&mut h, KeyCode::Down, KeyModifiers::NONE), Action::None);
    assert_eq!(h.destination(), Target::Chat(NittyId(2)));
    h.set_target(Target::New { on: None });
    assert_eq!(
        arrow(&mut h, KeyCode::Up, both),
        Action::Step(NittyId(3)),
        "from a new prompt, the last chat"
    );
}

fn order(h: &Home) -> Vec<NittyId> {
    let mut out = vec![h.app.neighbour(None, -1).unwrap()];
    while let Some(id) = h.app.neighbour(out.last().copied(), -1) {
        out.push(id);
    }
    out.reverse();
    out
}

#[test]
fn opening_moves_a_chat_to_the_bottom_and_stepping_does_not() {
    let (mut h, _d) = three(Live::default());
    let both = KeyModifiers::ALT;
    assert_eq!(
        (arrow(&mut h, KeyCode::Up, both), arrow(&mut h, KeyCode::Up, both)),
        (Action::Step(NittyId(2)), Action::Step(NittyId(1)))
    );
    assert_eq!(order(&h), [NittyId(1), NittyId(2), NittyId(3)]);
    // A click on the heading of the chat stepped to only aims.
    let at = |h: &mut Home, s: &str| screen(h).lines().position(|l| l.contains(s)).unwrap() as u16;
    let y = at(&mut h, "1 · new chat");
    assert_eq!(
        (h.click(y), order(&h)),
        (Action::Focus(NittyId(1)), vec![NittyId(1), NittyId(2), NittyId(3)])
    );
    // A line written there moves it, at once.
    h.sent();
    assert_eq!(
        (order(&h), h.app.last_chat(), h.app.follow),
        (vec![NittyId(2), NittyId(3), NittyId(1)], Some(NittyId(1)), true)
    );
    h.sending = false;
    std::thread::sleep(Duration::from_millis(2));
    let y = at(&mut h, "2 · prompt 2");
    assert_eq!(
        (h.click(y), order(&h)),
        (Action::Open(NittyId(2)), vec![NittyId(3), NittyId(1), NittyId(2)])
    );
    // A choice in the left pane that only steps, as its arrows do.
    h.set_target(Target::Chat(NittyId(3)));
    assert_eq!(
        (order(&h), h.destination()),
        (vec![NittyId(3), NittyId(1), NittyId(2)], Target::Chat(NittyId(3)))
    );
    // Writing a new prompt moves nothing.
    h.set_target(Target::New { on: None });
    h.sent();
    assert_eq!(order(&h), [NittyId(3), NittyId(1), NittyId(2)]);
}

#[test]
fn a_start_empties_the_right_side_but_for_what_is_asked_and_typed() {
    let (mut h, _d) = three(Live {
        busy: true,
        turn: turn(Vec::new()),
        asks: vec![bash("rm x")],
        ..Live::default()
    });
    h.editor.insert("half a line");
    h.set_target(Target::Chat(NittyId(2)));
    h.start_empty();
    h.poll(true);
    let s = screen(&mut h);
    assert!(
        !s.contains("prompt 2") && !s.contains("3 ·") && !s.contains("about parsers"),
        "{s}"
    );
    assert!(
        s.contains("! 1 wants to run a command") && s.contains("> half a line") && s.contains("→ new chat"),
        "{s}"
    );
    assert!(s.contains(LAST), "{s}");
    assert_eq!(
        press(&mut h, 'y', KeyModifiers::ALT),
        Action::Tell(vec![allow(NittyId(1))])
    );
    assert_eq!(
        (h.destination(), h.editor.text().as_str()),
        (Target::New { on: None }, "half a line")
    );
    // Esc has no chat to go back to.
    assert_eq!(
        h.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), Instant::now()),
        Action::None
    );
    // The last conversation comes in, alone, and the offer goes.
    let both = KeyModifiers::ALT;
    assert_eq!(arrow(&mut h, KeyCode::Up, both), Action::Step(NittyId(3)));
    let s = screen(&mut h);
    assert!(
        s.contains("reply 3") && !s.contains("prompt 2") && !s.contains(LAST),
        "{s}"
    );
    assert_eq!(arrow(&mut h, KeyCode::Up, both), Action::Step(NittyId(2)));
    assert!(screen(&mut h).contains("✓ 3 · prompt 3"), "it folds as any other");
    // A line that is on its way takes the offer off too.
    h.start_empty();
    h.sent();
    assert!(!screen(&mut h).contains(LAST));
}

#[test]
fn the_map_is_a_band_above_the_timeline() {
    let (mut h, d) = talk(Live::default());
    h.remap();
    let both = KeyModifiers::ALT | KeyModifiers::SHIFT;
    assert_eq!(
        (
            press(&mut h, 'M', both),
            press(&mut h, 'm', both),
            press(&mut h, 'm', KeyModifiers::ALT)
        ),
        (Action::Map, Action::Map, Action::Mode)
    );
    let tall = |h: &mut Home| -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(70, 40)).unwrap();
        term.draw(|f| h.draw(f, Harness::Claude)).unwrap();
        let b = term.backend().buffer();
        (0..40)
            .map(|y| {
                (0..70)
                    .map(|x| b[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    };
    assert!(!tall(&mut h)[0].contains("MAP"));
    let store = Store {
        root: d.path().to_path_buf(),
    };
    assert!(band::toggle_map(&store).unwrap() && band::has_map(&store));
    h.follow_band(&store);
    // Hidden by a start, a chat is still on the map; a click brings it in.
    h.start_empty();
    h.poll(true);
    let s = tall(&mut h);
    assert_eq!(s[1], "✓ Parsers ─── ◆ Chat 2 ─── ✓ Chat 3", "{s:?}");
    assert!(!s.join("\n").contains("reply 2"), "{s:?}");
    let x = s[1].chars().position(|c| c == '◆').unwrap() as u16;
    let click = |h: &mut Home, column, row| {
        h.mouse(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row,
                modifiers: KeyModifiers::NONE,
            },
            Instant::now(),
        )
    };
    assert_eq!(click(&mut h, x, 1), Action::Open(NittyId(2)));
    let s = tall(&mut h);
    assert!(
        s.join("\n").contains("reply 2") && s.join("\n").contains("→ Chat 3"),
        "{s:?}"
    );
    // What is below the band is clicked where it is seen.
    let y = s.iter().position(|l| l.ends_with('✕')).unwrap() as u16;
    assert!(
        y > 2 && h.close_button_at(68, y).is_some() && h.close_button_at(68, y - 3).is_none(),
        "{s:?}"
    );
    assert_eq!(
        click(&mut h, 5, y),
        Action::Focus(NittyId(3)),
        "the heading aims at the latest"
    );
    assert!(!screen(&mut h).contains("MAP"), "too low");
    assert!(!band::toggle_map(&store).unwrap() && !band::has_map(&store));
    h.follow_band(&store);
    assert!(!tall(&mut h)[0].contains("MAP"));
}

#[test]
fn the_statistics_take_the_maps_band() {
    let (mut h, d) = talk(Live::default());
    h.remap();
    let store = Store {
        root: d.path().to_path_buf(),
    };
    h.stats.chats = vec![stats_box::Counted {
        id: NittyId(2),
        title: "Chat 2".into(),
        usage: crate::harness::usage::Usage {
            window: 200_000,
            cache_read: 5_000_000,
            ..Default::default()
        },
    }];
    let lines = |h: &mut Home, height: u16| -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(70, height)).unwrap();
        term.draw(|f| h.draw(f, Harness::Claude)).unwrap();
        let b = term.backend().buffer();
        (0..height)
            .map(|y| (0..70).map(|x| b[(x, y)].symbol()).collect())
            .collect()
    };
    let mouse = |h: &mut Home, kind, row| {
        let event = MouseEvent {
            kind,
            column: 12,
            row,
            modifiers: KeyModifiers::NONE,
        };
        h.mouse(event, Instant::now())
    };
    band::toggle_map(&store).unwrap();
    band::toggle_stats(&store).unwrap();
    lines(&mut h, 29);
    h.follow_band(&store);
    assert!(h.status.contains("when the window is higher"), "{}", h.status);
    assert!(!lines(&mut h, 29)[0].contains("STATISTICS"));
    let s = lines(&mut h, 40);
    assert!(s[0].contains("STATISTICS") && !s.concat().contains("MAP"), "{s:#?}");
    for _ in 0..20 {
        assert_eq!(mouse(&mut h, MouseEventKind::ScrollDown, 5), Action::None);
    }
    let s = lines(&mut h, 40);
    assert!(s[10].contains("5.0M  Chat 2"), "{s:#?}");
    assert_eq!(
        mouse(&mut h, MouseEventKind::Down(MouseButton::Left), 10),
        Action::Open(NittyId(2))
    );
    // What is below the band is clicked where it is seen.
    let s = lines(&mut h, 40);
    let y = s.iter().position(|l| l.trim_end().ends_with('✕')).unwrap() as u16;
    assert!(y >= 12 && h.close_button_at(68, y).is_some(), "{s:#?}");
    band::toggle_stats(&store).unwrap();
    h.follow_band(&store);
    let s = lines(&mut h, 40);
    assert!(s[0].contains("MAP") && !s.concat().contains("STATISTICS"), "{s:#?}");
}

#[test]
fn a_first_start_offers_no_last_conversation() {
    let mut h = Home {
        editor: Editor::new("", Harness::Claude, None),
        ..Home::default()
    };
    h.app.accordion = true;
    h.start_empty();
    assert!(!screen(&mut h).contains(LAST));
}

#[test]
fn what_was_written_in_or_chosen_since_a_start_is_shown() {
    let (h, d) = three(Live::default());
    let store = Store {
        root: d.path().to_path_buf(),
    };
    store.wrote(&store.get(NittyId(2)).unwrap()).unwrap();
    let at = store.get(NittyId(2)).unwrap().last_write();
    fs::write(
        store.get(NittyId(3)).unwrap().file(crate::domain::nitty::WROTE),
        (at - 1).to_string(),
    )
    .unwrap();
    fs::write(
        store.get(NittyId(1)).unwrap().file(crate::domain::nitty::WROTE),
        (at - 1).to_string(),
    )
    .unwrap();
    assert_eq!(
        h.since(&target::Start {
            at,
            chosen: BTreeSet::new()
        }),
        [NittyId(2)].into()
    );
    assert_eq!(
        h.since(&target::Start {
            at,
            chosen: [NittyId(1)].into()
        }),
        [NittyId(1), NittyId(2)].into()
    );
}

#[test]
fn a_sent_line_says_what_became_of_it_and_is_not_lost() {
    let (mut h, _d) = home(Live::default());
    let now = Instant::now();
    for (sent, cut, status) in [
        (Sent::Here, None, ""),
        (Sent::New(NittyId(2)), None, ""),
        (Sent::Popup, None, ""),
        (Sent::NewSubject, Some(now), ""),
        (
            Sent::Split,
            None,
            "several subjects: each opens a chat; esc keeps one chat",
        ),
        (
            Sent::Budget,
            None,
            "over budget: a handoff first, then a new chat; esc keeps it here",
        ),
        (
            Sent::Screen(NittyId(1)),
            None,
            "1 has its own screen; the line is typed there",
        ),
    ] {
        h.sent();
        assert!(h.sending);
        h.arrived("a line", Ok(sent), now);
        assert_eq!((h.sending, h.held_since, h.status.as_str()), (false, cut, status));
        assert_eq!(h.editor.text(), "", "it went out");
    }
    h.sent();
    h.editor.insert("typed since");
    h.arrived("a line", Err(anyhow::anyhow!("no model")), now);
    assert_eq!((h.sending, h.held_since, h.status.as_str()), (false, None, "no model"));
    assert_eq!(h.editor.text(), "a line\ntyped since");
}

#[test]
fn a_line_entered_while_another_is_on_its_way_goes_after_it() {
    let press = |h: &mut Home, code| h.event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)), Instant::now());
    let entered = || {
        let (mut h, d) = home(Live::default());
        h.sent();
        h.editor.insert("the next");
        assert_eq!(press(&mut h, KeyCode::Enter), Action::None);
        assert!(h.status.contains("still on its way"));
        assert_eq!(h.entered_due(), None, "not before the other arrived");
        (h, d)
    };
    let arrive = |h: &mut Home, sent| h.arrived("a line", sent, Instant::now());

    let (mut h, _d) = entered();
    arrive(&mut h, Ok(Sent::Here));
    assert_eq!(h.entered_due().as_deref(), Some("the next"));
    assert_eq!((h.editor.text().as_str(), h.entered_due()), ("", None), "once");

    // The line before it opened a chat: it goes there, or nowhere.
    let (mut h, _d) = entered();
    arrive(&mut h, Ok(Sent::New(NittyId(2))));
    h.target = Some(Target::Chat(NittyId(2)));
    assert_eq!(h.entered_due().as_deref(), Some("the next"));
    let (mut h, _d) = entered();
    arrive(&mut h, Ok(Sent::New(NittyId(2))));
    assert_eq!((h.entered_due(), h.status.as_str()), (None, NOT_SENT));
    assert_eq!(h.editor.text(), "the next");

    // Changed, or taken back with an esc.
    for code in [KeyCode::Char('x'), KeyCode::Esc] {
        let (mut h, _d) = entered();
        press(&mut h, code);
        arrive(&mut h, Ok(Sent::Here));
        assert_eq!((h.entered_due(), h.status.as_str()), (None, ""));
        assert!(h.editor.text().starts_with("the next"));
    }

    // The line before it waits for a cut, or came back.
    let (mut h, _d) = entered();
    arrive(&mut h, Ok(Sent::NewSubject));
    assert_eq!((h.entered_due(), h.status.as_str()), (None, NOT_SENT));
    let (mut h, _d) = entered();
    arrive(&mut h, Err(anyhow::anyhow!("no model")));
    assert_eq!((h.entered_due(), h.status.as_str()), (None, "no model"));
    assert_eq!(h.editor.text(), "a line\nthe next");
}

#[test]
fn a_line_for_a_cold_chat_comes_back_and_goes_on_or_is_sent_anyway() {
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let now = Instant::now();
    let held = || {
        let (mut h, d) = home(Live::default());
        h.sent();
        h.arrived("a line", Ok(Sent::Cold(NittyId(1), 82_000)), now);
        assert_eq!(h.editor.text(), "a line", "not lost");
        assert_eq!(
            h.status_text(),
            "cold cache, 82k tokens: alt+c continue in a new chat · ↵ send here"
        );
        (h, d)
    };
    let (mut h, _d) = held();
    assert_eq!(h.key(enter, now), Action::Anyway("a line".into()));
    h.sent();
    assert_eq!((h.editor.text().as_str(), h.cold), ("", None));

    let (mut h, _d) = held();
    let go = Action::Continue(NittyId(1), "a line".into());
    assert_eq!(press(&mut h, 'c', KeyModifiers::ALT), go);

    // Another target, or no line any more: the hint is gone.
    let (mut h, _d) = held();
    h.editor.take();
    assert_eq!(h.status_text(), "");
    assert_eq!(press(&mut h, 'c', KeyModifiers::ALT), Action::Pass(Verb::Continue, 0));
    let (mut h, _d) = held();
    h.set_target(Target::New { on: None });
    assert_eq!(h.status_text(), "");
    assert_eq!(h.key(enter, now), Action::Send("a line".into()));
}

#[test]
fn an_event_changes_the_state_or_asks_for_something() {
    let (mut h, _d) = home(Live::default());
    let now = Instant::now();
    assert_eq!(h.event(Event::FocusGained, now), Action::None);
    assert!(h.editor.focused);
    assert_eq!(h.event(Event::FocusLost, now), Action::None);
    assert!(!h.editor.focused);
    // Pasted lines are text: none is sent.
    assert_eq!(h.event(Event::Paste("one\ntwo".into()), now), Action::None);
    assert_eq!(h.editor.text(), "one\ntwo");
    assert_eq!(h.event(Event::Resize(80, 24), now), Action::None);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(h.event(Event::Key(enter), now), Action::Send("one\ntwo".into()));
    h.close_button = Some((Rect::new(5, 5, 1, 1), NittyId(1)));
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 5,
        row: 5,
        modifiers: KeyModifiers::NONE,
    };
    assert_eq!(h.event(Event::Mouse(click), now), Action::Close(NittyId(1)));
}

#[test]
fn only_a_shown_chat_becomes_the_target() {
    let id = NittyId(1);
    for action in [Action::Focus(id), Action::Open(id), Action::Step(id)] {
        assert_eq!(action.chosen(), Some(id));
    }
    for action in [Action::None, Action::Close(id), Action::Send(String::new())] {
        assert_eq!(action.chosen(), None);
    }
}

/// A home where claude is at its limit, read as the pane does; `pi` is the
/// program of the harness to switch to.
fn limited(live: Live, pi: &str) -> (Home, Option<Offer>, tempfile::TempDir) {
    let (mut h, d) = home(live);
    let limit = UsageLimit {
        kind: LimitKind::FiveHour,
        resets: Some(seconds() + 3600),
    };
    let n = h.known[&NittyId(1)].nitty.clone();
    let at = Timestamp::now();
    let live = Live {
        limit: Some(Hit { limit, at }),
        ..Live::default()
    };
    live.save(&n.dir).unwrap();
    let config = d.path().join("config.toml");
    let fallback = "[fallback]\nharness = \"pi\"\nllm = \"xai/grok-4.7\"\n";
    fs::write(&config, format!("{fallback}[commands]\npi = \"{pi}\"\n")).unwrap();
    let store = Store::init(d.path()).unwrap();
    let ctx = Ctx::with(store, Tmux::for_project(d.path()), Some(config), "n8s".into()).unwrap();
    let offer = fallback::offer(&ctx, &[n]).unwrap();
    h.offer = offer.clone().map(|o| (o, Instant::now()));
    (h, offer, d)
}

#[test]
fn the_switch_at_a_limit_is_asked_and_only_its_keys_answer() {
    let (mut h, offer, _d) = limited(Live::default(), "true");
    let offer = offer.unwrap();
    let s = screen(&mut h);
    let words = s.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(words.contains("! claude: 5-hour limit, resets "), "{s}");
    assert!(words.contains("Should I switch to pi (xai/grok-4.7)?"), "{s}");
    assert!(h.tips()[0].contains("switch to pi"), "{:?}", h.tips());

    // Typed, it is a line like any other.
    press(&mut h, 'y', KeyModifiers::NONE);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(h.key(enter, Instant::now() + SEEN), Action::Send("y".into()));

    let alt = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT);
    assert_eq!(h.key(alt('y'), Instant::now()), Action::None, "too soon");
    assert!(h.switch().is_some());
    let all = [('y', Choice::Yes), ('n', Choice::No), ('q', Choice::Never)];
    for (c, choice) in all {
        h.offer = Some((offer.clone(), Instant::now()));
        assert_eq!(
            press(&mut h, c, KeyModifiers::ALT),
            Action::Fallback(offer.clone(), choice)
        );
        assert_eq!(press(&mut h, c, KeyModifiers::ALT), Action::None, "answered once");
    }
    assert!(!screen(&mut h).contains("Should I switch"));

    // From the menu and with a click.
    h.offer = Some((offer.clone(), Instant::now()));
    press(&mut h, '?', KeyModifiers::NONE);
    assert_eq!(
        h.key(enter, Instant::now() + SEEN),
        Action::Fallback(offer.clone(), Choice::Yes)
    );
    h.offer = Some((offer.clone(), Instant::now()));
    press(&mut h, '?', KeyModifiers::NONE);
    h.offer = None;
    assert_eq!(h.key(enter, Instant::now() + SEEN), Action::None);
    assert!(h.status.contains("nothing was answered"), "{}", h.status);
    h.offer = Some((offer.clone(), Instant::now()));
    let s = screen(&mut h);
    let row = s.lines().position(|l| l.contains("alt+n  no")).expect(&s);
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 5,
        row: row as u16,
        modifiers: KeyModifiers::NONE,
    };
    assert_eq!(
        h.mouse(click, Instant::now() + SEEN),
        Action::Fallback(offer, Choice::No)
    );
}

#[test]
fn a_harness_that_is_not_installed_is_only_named() {
    let (mut h, offer, _d) = limited(Live::default(), "/nowhere/pi");
    let offer = offer.unwrap();
    let s = screen(&mut h);
    let words = s.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(words.contains("pi could go on, but it is not installed."), "{s}");
    assert!(!words.contains("alt+y"), "{s}");
    assert_eq!(press(&mut h, 'y', KeyModifiers::ALT), Action::None);
    assert_eq!(h.status, "pi is not installed");
    assert_eq!(
        press(&mut h, 'n', KeyModifiers::ALT),
        Action::Fallback(offer, Choice::No)
    );
}

#[test]
fn a_yes_on_its_way_is_not_asked_again() {
    let (mut h, _, _d) = limited(Live::default(), "true");
    h.switching = true;
    assert!(!screen(&mut h).contains("Should I switch"));
    assert_eq!(press(&mut h, 'y', KeyModifiers::ALT), Action::None);
}

#[test]
fn what_a_chat_asks_comes_before_the_switch() {
    let live = Live {
        busy: true,
        turn: turn(Vec::new()),
        asks: vec![Ask {
            id: "R".into(),
            ..bash("ls")
        }],
        ..Live::default()
    };
    let (mut h, _, _d) = limited(live, "true");
    assert!(h.offer.is_some());
    assert!(!screen(&mut h).contains("Should I switch"));
    let now = Instant::now() + SEEN;
    let yes = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::ALT);
    assert!(matches!(h.key(yes, now), Action::Tell(_)));
    // The same key again was meant for the permission.
    assert!(screen(&mut h).contains("Should I switch"));
    assert_eq!(h.key(yes, now), Action::None);
    assert!(matches!(h.key(yes, now + SEEN), Action::Fallback(_, Choice::Yes)));
}

#[test]
fn a_new_chat_says_that_it_starts_on_the_fallback() {
    let (mut h, _d) = home(Live::default());
    h.switched = Some(seconds() + 3600);
    h.set_target(Target::New { on: None });
    let title = h.title(Harness::Pi);
    assert!(
        title.starts_with(" → new chat · pi · on the fallback until "),
        "{title}"
    );
    h.set_target(Target::New {
        on: Some(Harness::Claude),
    });
    assert_eq!(h.title(Harness::Pi), " → new chat · claude ");
}

#[test]
fn the_cursor_is_the_terminals_and_adds_no_column() {
    let (mut h, _dir) = home(Live::default());
    h.editor.insert("a 日本 word");
    for _ in 0..2 {
        h.key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE), Instant::now());
    }
    let mut term = Terminal::new(TestBackend::new(70, 24)).unwrap();
    term.draw(|f| h.draw(f, Harness::Claude)).unwrap();
    let at = term.get_cursor_position().unwrap();
    let b = term.backend().buffer();
    let row: String = (0..70).map(|x| b[(x, at.y)].symbol()).collect();
    assert!(row.contains("> a 日 本  word "), "{row}");
    assert_eq!(b[(at.x, at.y)].symbol(), "r");
}

fn commands(live: Live) -> (Home, tempfile::TempDir) {
    let (h, d) = home(live);
    let store = Store {
        root: d.path().to_path_buf(),
    };
    let theirs = [
        Slash::new("compress", "", "of claude"),
        Slash::new("review", "", "a skill"),
    ];
    crate::harness::commands::save(&store, Harness::Claude, &theirs).unwrap();
    crate::harness::commands::save(&store, Harness::Pi, &[Slash::new("comport", "", "of pi")]).unwrap();
    (h, d)
}

/// As the pane does it: a key, and then what the harnesses have.
fn strike(h: &mut Home, d: &tempfile::TempDir, code: KeyCode) -> Action {
    let k = KeyEvent::new(code, KeyModifiers::NONE);
    let action = h.event(Event::Key(k), Instant::now() + SEEN);
    let store = Store {
        root: d.path().to_path_buf(),
    };
    h.suggestions.load(&store, &h.editor.text());
    action
}

fn types(h: &mut Home, d: &tempfile::TempDir, text: &str) {
    for c in text.chars() {
        assert_eq!(strike(h, d, KeyCode::Char(c)), Action::None);
    }
}

fn names(h: &Home) -> Vec<String> {
    h.listed().into_iter().map(|s| s.name).collect()
}

#[test]
fn a_slash_lists_the_commands_and_typing_filters_them() {
    let (mut h, d) = commands(Live::default());
    assert!(!screen(&mut h).contains("── commands"));
    types(&mut h, &d, "/");
    let s = screen(&mut h);
    assert!(s.contains("── commands · 1 of 11 ") && s.contains(" /login "), "{s}");
    types(&mut h, &d, "comp");
    assert_eq!(names(&h), ["compact", "compress"], "those of the chat's harness");
    let s = screen(&mut h);
    assert!(s.contains("/compress  of claude") && !s.contains("/login"), "{s}");
    types(&mut h, &d, " x");
    assert!(names(&h).is_empty(), "its name is complete");
    assert!(!screen(&mut h).contains("── commands"));
}

#[test]
fn keys_go_to_the_list_only_while_it_is_open() {
    let busy = || Live {
        busy: true,
        turn: turn(Vec::new()),
        ..Live::default()
    };
    let interrupt = tell(NittyId(1), Request::Interrupt);
    let (mut h, d) = commands(busy());
    types(&mut h, &d, "/comp");
    assert_eq!(strike(&mut h, &d, KeyCode::Esc), Action::None, "the turn goes on");
    assert!(names(&h).is_empty());
    types(&mut h, &d, "r");
    assert!(names(&h).is_empty(), "closed for this command");
    assert_eq!(strike(&mut h, &d, KeyCode::Esc), interrupt);

    // Enter sends what was typed, or the one chosen with the arrows.
    let (mut h, d) = commands(Live::default());
    types(&mut h, &d, "/comp");
    assert_eq!(strike(&mut h, &d, KeyCode::Enter), Action::Send("/comp".into()));
    types(&mut h, &d, "/comp");
    strike(&mut h, &d, KeyCode::Down);
    assert_eq!(strike(&mut h, &d, KeyCode::Enter), Action::Send("/compress".into()));
    types(&mut h, &d, "/comp");
    strike(&mut h, &d, KeyCode::Up);
    strike(&mut h, &d, KeyCode::Up);
    strike(&mut h, &d, KeyCode::Up);
    assert_eq!(
        strike(&mut h, &d, KeyCode::Tab),
        Action::None,
        "round, and only completed"
    );
    assert_eq!(h.editor.text(), "/compress ");
}

#[test]
fn a_click_on_a_command_completes_it() {
    let (mut h, d) = commands(Live::default());
    types(&mut h, &d, "/comp");
    let row = |s: &str| s.lines().position(|l| l.contains("/compress")).unwrap();
    let y = row(&screen(&mut h));
    mouse(&mut h, MouseEventKind::Down(MouseButton::Left), y);
    assert_eq!(h.editor.text(), "/compress ");
}

#[test]
fn the_commands_of_n8s_act_and_are_not_sent() {
    let (mut h, d) = commands(Live::default());
    let run = |h: &mut Home, line: &str| {
        types(h, &d, line);
        let action = strike(h, &d, KeyCode::Enter);
        assert_eq!(h.editor.text(), "", "{line}");
        action
    };
    assert_eq!(run(&mut h, "/help"), Action::None);
    assert!(h.menu.is_some());
    h.menu = None;
    assert_eq!(
        run(&mut h, "/clear look at lexers"),
        Action::Start("look at lexers".into())
    );
    assert_eq!(h.destination(), Target::New { on: None });
    h.set_target(Target::Chat(NittyId(1)));
    assert_eq!(run(&mut h, "/close"), Action::Close(NittyId(1)));
}
