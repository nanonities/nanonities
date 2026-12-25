use super::draw::{MOVING, TURN, draw};
use super::input::Action;
use super::*;
use crate::app::monitor::Reading;
use crate::app::rows::tests::item;
use crate::app::rows::{Item, speaks};
use crate::domain::activity::Run;
use crate::domain::clock::Timestamp;
use crate::domain::nitty::{NittyId, State};
use crate::domain::search::Doc;
use crate::domain::text::wide;
use crate::harness::driver::{Call, Job};
use crate::store::topics::Id;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::style::Modifier;
use std::collections::BTreeSet;
use std::time::Instant;

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn enter() -> KeyEvent {
    KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
}

fn alt(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn code(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

/// Asked for on the right side.
fn sign(v: Verb) -> KeyEvent {
    key(v.sign())
}

/// The list's ids.
<<<<<<< merged
fn ids(rows: &[Item]) -> Vec<u32> {
    listed(rows).into_iter().map(|k| rows[k].id.0).collect()
||||||| base
fn ids(rows: &[Item]) -> Vec<u32> {
    listed(rows).into_iter().map(|k| rows[k].id).collect()
=======
fn ids(rows: &[Item]) -> Vec<NittyId> {
    listed(rows).into_iter().map(|k| rows[k].id).collect()
>>>>>>> ours
}

fn screen(app: &mut App, rows: &[Item], height: u16) -> Vec<String> {
    let mut term = Terminal::new(TestBackend::new(30, height)).unwrap();
    term.draw(|f| draw(f, app, rows, "proj")).unwrap();
    (0..height)
        .map(|y| {
            (0..30)
                .map(|x| term.backend().buffer()[(x, y)].symbol().to_string())
                .collect()
        })
        .collect()
}

#[test]
fn after_an_empty_start_no_row_is_selected_until_one_is_chosen() {
    let mut rows = vec![
        item(NittyId(1), None, 1, State::Open, 10),
        item(NittyId(2), None, 1, State::Open, 20),
    ];
    rows[0].shown = true;
    let mut app = App::default();
    app.settle(&rows);
    assert_eq!(app.cursor, Some(NittyId(1)));
    app.start_empty();
    // The last reread before the timeline changed, then the ones after.
    app.settle(&rows);
    rows[0].shown = false;
    app.settle(&rows);
    app.settle(&rows);
    assert_eq!(app.cursor, None);
    assert!(!screen(&mut app, &rows, 24).iter().any(|l| l.starts_with('›')));
<<<<<<< merged
    assert_eq!(app.key(key('x'), &rows, Instant::now()), Action::None);
    assert_eq!(app.step(&rows, 1), Action::Preview(NittyId(2)), "the first row");
    app.start_empty();
||||||| base
    assert_eq!(app.key(key('x'), &rows, Instant::now()), Action::None);
    assert_eq!(app.step(&rows, 1), Action::Preview(2), "the first row");
    app.begin();
=======
    assert_eq!(app.key(alt('x'), &rows, Instant::now()), Action::None);
    assert_eq!(app.step(&rows, 1), Action::Preview(2), "the first row");
    app.begin();
>>>>>>> ours
    app.settle(&rows);
    // Chosen on the right side.
    rows[0].shown = true;
    app.settle(&rows);
    assert_eq!(app.cursor, Some(NittyId(1)));
}

#[test]
fn answers_go_to_the_timeline_from_here_too() {
    let rows = vec![item(NittyId(1), None, 1, State::Open, 10)];
    let mut app = App {
        cursor: Some(NittyId(1)),
        ..App::default()
    };
    let t = Instant::now();
    for (c, verb, i) in [
        ('y', Verb::Yes, 0),
        ('a', Verb::YesChat, 0),
        ('A', Verb::YesAll, 0),
        ('n', Verb::No, 0),
        ('g', Verb::YesKind, 0),
        ('o', Verb::AutoOff, 0),
        ('l', Verb::List, 0),
        ('v', Verb::View, 0),
        ('m', Verb::Mode, 0),
        ('1', Verb::Option, 0),
        ('9', Verb::Option, 8),
    ] {
        assert_eq!(app.key(alt(c), &rows, t), Action::Sign(verb, i));
    }
    assert_eq!(app.key(alt('M'), &rows, t), Action::Map);
    app.key(alt('t'), &rows, t);
    assert_eq!(app.key(alt('y'), &rows, t), Action::None, "while a topic is typed here");
    assert_eq!(app.key(code(KeyCode::Tab), &rows, t), Action::Pane);
}

#[test]
fn the_list_follows_the_users_writing_and_has_no_limit() {
    let rows: Vec<Item> = [(1, 10), (2, 99), (3, 20), (4, 50)]
        .map(|(id, wrote)| item(NittyId(id), None, 1, State::Open, wrote))
        .into();
    assert_eq!(ids(&rows), [2, 4, 3, 1]);
    let many: Vec<Item> = (1..=20)
        .map(|i| item(NittyId(i), None, 1, State::Open, u64::from(i)))
        .collect();
    assert_eq!(ids(&many).len(), 20);
    assert!(ids(&[]).is_empty());
}

#[test]
fn closed_conversations_have_their_own_section_below() {
    let mut rows: Vec<Item> = [(1, 90), (2, 10), (3, 20), (4, 30), (5, 80)]
        .map(|(id, wrote)| item(NittyId(id), None, 1, State::Open, wrote))
        .into();
    // 5 is a later chat of 2's.
    rows[4].flow = NittyId(2);
    (rows[4].state, rows[2].state) = (State::Closed, State::Closed);
    assert_eq!(ids(&rows), [1, 5, 4, 3], "2 is open, so its conversation is");
    let s = screen(&mut App::default(), &rows, 24);
    assert!(
        s[12].starts_with(" CLOSED CHATS") && s[14].starts_with("   t3"),
        "{s:?}"
    );

    // Nothing open, or nothing closed: one heading.
    rows.iter_mut().for_each(|r| r.state = State::Closed);
    let s = screen(&mut App::default(), &rows, 24);
    assert!(
        s[1].starts_with(" CLOSED CHATS") && !s.iter().any(|l| l.contains("RECENT")),
        "{s:?}"
    );
    rows.iter_mut().for_each(|r| r.state = State::Open);
    assert!(
        !screen(&mut App::default(), &rows, 24)
            .iter()
            .any(|l| l.contains("CLOSED"))
    );

    // The section's first one brings its heading into view, coming up.
    let mut rows: Vec<Item> = (1..=20)
        .map(|i| {
            item(
                NittyId(i),
                None,
                1,
                if i <= 10 { State::Closed } else { State::Open },
                u64::from(i),
            )
        })
        .collect();
    rows[0].wrote = 0;
    let mut app = App {
        cursor: Some(NittyId(1)),
        ..App::default()
    };
    screen(&mut app, &rows, 11);
    app.cursor = Some(NittyId(10));
    let s = screen(&mut app, &rows, 11);
    assert!(s[1].starts_with(" CLOSED CHATS") && s[3].starts_with("›  t10"), "{s:?}");
    assert_eq!(
        (app.click(1, &rows), app.click(3, &rows)),
        (Action::None, Action::Show(NittyId(10)))
    );
}

#[test]
fn only_what_works_asks_or_did_not_start_is_recent() {
    // Apart, so that each is a row; the newest first.
    let mut rows: Vec<Item> = (1..=8)
        .map(|i| item(NittyId(i), None, 1, State::Open, 100 - u64::from(i)))
        .collect();
    let done = |r: &mut Item| (r.waiting, r.since) = (true, 1_000);
    done(&mut rows[0]);
    rows[1].run = Run::Ended;
    (rows[2].state, rows[2].run) = (State::Closed, Run::None);
    done(&mut rows[3]);
    // It asks, and still does when its process ended.
    (rows[3].question, rows[3].run) = (Some("red?".into()), Run::Ended);
    // "waiting for you": no turn ended.
    rows[4].waiting = true;
    (rows[5].state, rows[5].run) = (State::Proposed, Run::None);
    done(&mut rows[7]);
    rows[7].asks = true;
    let split = |rows: &[Item]| sections(rows).map(|s| s.into_iter().map(|k| rows[k].id).collect::<Vec<_>>());
    assert_eq!(
        split(&rows),
        [
            vec![NittyId(4), NittyId(5), NittyId(6), NittyId(7), NittyId(8)],
            vec![NittyId(1), NittyId(2), NittyId(3)]
        ]
    );
    // The state the row shows decides: 1 works on in an older chat of 3's.
    rows[2].flow = NittyId(1);
    assert_eq!(split(&rows)[1], [NittyId(1), NittyId(2)]);
    rows[0].waiting = false;
    assert_eq!(
        split(&rows),
        [
            vec![NittyId(1), NittyId(4), NittyId(5), NittyId(6), NittyId(7), NittyId(8)],
            vec![NittyId(2)]
        ]
    );
    // What finished and stays ends the list, the last to finish at the
    // bottom, whether its process still runs or not.
    (rows[0].waiting, rows[0].kept) = (true, Some(1_002));
    done(&mut rows[1]);
    rows[1].kept = Some(1_001);
    assert_eq!(
        split(&rows),
        [
            vec![
                NittyId(4),
                NittyId(5),
                NittyId(6),
                NittyId(7),
                NittyId(8),
                NittyId(2),
                NittyId(1)
            ],
            vec![]
        ]
    );
    rows[1].kept = Some(1_003);
    assert_eq!(
        split(&rows)[0],
        [
            NittyId(4),
            NittyId(5),
            NittyId(6),
            NittyId(7),
            NittyId(8),
            NittyId(1),
            NittyId(2)
        ]
    );
    // Stopped in the middle of a turn, it goes down at once.
    rows[1].waiting = false;
    assert_eq!(
        split(&rows),
        [
            vec![NittyId(4), NittyId(5), NittyId(6), NittyId(7), NittyId(8), NittyId(1)],
            vec![NittyId(2)]
        ]
    );
    // A new line brings it to the top.
    (rows[0].waiting, rows[0].wrote) = (false, 200);
    assert_eq!(
        split(&rows),
        [
            vec![NittyId(1), NittyId(4), NittyId(5), NittyId(6), NittyId(7), NittyId(8)],
            vec![NittyId(2)]
        ]
    );
    // Resumed, then its process ended: it waits for nothing.
    rows[4].run = Run::Ended;
    assert_eq!(
        split(&rows),
        [
            vec![NittyId(1), NittyId(4), NittyId(6), NittyId(7), NittyId(8)],
            vec![NittyId(2), NittyId(5)]
        ]
    );
}

#[test]
fn a_stopped_older_chat_does_not_speak_for_its_conversation() {
    // 1 still asks and 2 was resumed; both stopped. 3, the latest, closed.
    let mut rows = vec![
        item(NittyId(1), None, 1, State::Open, 10),
        item(NittyId(2), None, 1, State::Open, 20),
        item(NittyId(3), None, 1, State::Closed, 30),
    ];
    for r in &mut rows {
        r.flow = NittyId(1);
    }
    for r in &mut rows[..2] {
        (r.waiting, r.run) = (true, Run::Ended);
    }
    rows[0].question = Some("red?".into());
    assert!(sections(&rows)[0].is_empty());
    assert_eq!(screen(&mut App::default(), &rows, 12)[4].trim_end(), "   closed");
}

#[test]
fn a_click_on_either_line_selects_and_a_long_list_scrolls() {
    let rows: Vec<Item> = (1..=20)
        .map(|i| item(NittyId(i), None, 1, State::Open, u64::from(i)))
        .collect();
    // The title bar, then 10 lines of the list.
    let mut app = App {
        cursor: Some(NittyId(20)),
        ..App::default()
    };
    let s = screen(&mut app, &rows, 11);
    assert!(
        s[1].starts_with(" RECENT CHATS") && s[2].trim().is_empty() && s[3].starts_with("›● t20"),
        "{s:?}"
    );
    for (y, want) in [
        (0, None),
        (1, None),
        (2, None),
        (3, Some(20)),
        (4, Some(20)),
        (5, None),
        (6, Some(19)),
        (7, Some(19)),
        (8, None),
    ] {
        assert_eq!(
            app.click(y, &rows),
            want.map_or(Action::None, |id| Action::Show(NittyId(id))),
            "line {y}"
        );
    }
    assert_eq!(app.cursor, Some(NittyId(19)));
    // Down to the last one, both its lines in view all the way, and back.
    for (by, ends) in [(1, 1), (-1, 20)] {
        for _ in 0..25 {
            app.step(&rows, by);
            let s = screen(&mut app, &rows, 11);
            let y = s.iter().position(|l| l.starts_with('›')).expect("the cursor");
            assert!(
                s[y].contains(&format!("t{} ", app.cursor.unwrap()))
                    && s.get(y + 1).is_some_and(|l| l.starts_with("   running")),
                "{s:?}"
            );
            // Scrolled, the lines still select what they show.
            let id = app.cursor.unwrap();
            assert_eq!(
                (app.click(y as u16 + 1, &rows), app.cursor),
                (Action::Show(id), Some(id))
            );
        }
        assert_eq!(app.cursor, Some(NittyId(ends)));
    }
    assert!(screen(&mut app, &rows, 11)[1].starts_with(" RECENT CHATS"));
}

#[test]
fn the_button_beside_the_first_heading_turns_the_map_on_and_off() {
    let rows: Vec<Item> = (1..=20)
        .map(|i| item(NittyId(i), None, 1, State::Open, u64::from(i)))
        .collect();
    let mut app = App {
        cursor: Some(NittyId(20)),
        ..App::default()
    };
    assert!(screen(&mut app, &rows, 11)[1].ends_with(" map ○─ "));
    assert_eq!(
        (
            app.click_at(22, 1, &rows),
            app.click_at(23, 1, &rows),
            app.click_at(29, 1, &rows)
        ),
        (Action::None, Action::Map, Action::Map)
    );
    assert_eq!(app.click_at(25, 3, &rows), Action::Show(NittyId(20)));
    app.map = true;
    assert!(screen(&mut app, &rows, 11)[1].ends_with(" map ─● "));
    // Scrolled away with its heading, it takes no click.
    app.cursor = Some(NittyId(1));
    assert!(!screen(&mut app, &rows, 11).join("").contains("map"));
    assert_ne!(app.click_at(25, 1, &rows), Action::Map);
    // Without chats there is no heading to stand beside.
    assert!(!screen(&mut App::default(), &[], 11).join("").contains("map"));
}

#[test]
fn the_foot_has_one_decimal_keeps_empty_days_and_opens_the_statistics() {
    use crate::harness::usage::{Sent, Usage};
    let now = Timestamp::at("2026-12-22T12:00:00Z").seconds();
    let mut rows: Vec<Item> = (1..=3)
        .map(|i| item(NittyId(i), None, 1, State::Open, u64::from(i)))
        .collect();
    assert_eq!(foot(&rows, 30, now), None);
    for (r, (turns, back)) in rows.iter_mut().zip([(1, 0), (2, 0), (1, 3)]) {
        let sent = Sent {
            cache_read: 10,
            ..Sent::default()
        };
        r.stats.usage = Some(Usage {
            window: 200_000,
            turns,
            peak: 80_000,
            hours: [(now - back * 86_400, sent)].into(),
            ..Usage::default()
        });
    }
    let ft = foot(&rows, 5, now).unwrap();
    assert_eq!(ft.per_day, [0, 10, 0, 0, 20]);
    let mut app = App {
        foot: Some(ft),
        ..App::default()
    };
    let s = screen(&mut app, &rows, 14);
    assert_eq!(s[12].trim_end(), "per chat: 1.3 turns · peak 80k");
    assert_eq!(s[13].trim_end(), " ▄  █");
    assert_eq!(
        (app.click_at(0, 12, &rows), app.click_at(29, 13, &rows)),
        (Action::Stats, Action::Stats)
    );
    assert_ne!(app.click_at(0, 10, &rows), Action::Stats);
    // While something is typed there is no foot.
    app.input = Some(Input {
        kind: Kind::Search,
        label: String::new(),
        text: String::new(),
    });
    screen(&mut app, &rows, 14);
    assert_ne!(app.click_at(0, 13, &rows), Action::Stats);
}

#[test]
fn jobs_in_the_background_show_with_their_time_and_stay_on_top() {
    let now = 1_798_000_000;
    let job = |name: &str| Job {
        name: name.into(),
        since: now - 250,
        shell: true,
    };
    let mut rows = vec![
        item(NittyId(1), None, 1, State::Open, 5),
        item(NittyId(2), None, 1, State::Open, 9),
    ];
    rows[0].jobs = vec![job("Run the tests")];
    rows[0].has_return = true;
    assert_eq!(
        (rows[0].mark(), rows[0].says(now).as_str()),
        ("◐", "in background: Run the tests · 4m 10s")
    );
    assert_eq!(
        crate::app::monitor::plain(&rows[0].live_says(None, now, 26)),
        "bg: Run the tests · 4m 10s"
    );
    rows[0].jobs.push(job("b"));
    assert_eq!(
        crate::app::monitor::plain(&rows[0].live_says(None, now, 26)),
        "bg: Run the t… +1 · 4m 10s"
    );
    assert_eq!(sections(&rows), [vec![1, 0], vec![]]);
    // An ask comes first.
    rows[0].asks = true;
    assert_eq!(rows[0].mark(), "!");
    rows[0].asks = false;
    // The mark turns.
    let mut app = App::default();
    let first = screen(&mut app, &rows, 20).join("\n");
    app.frame += TURN;
    let then = screen(&mut app, &rows, 20).join("\n");
    assert!(
        first.contains("◐ t1") && then.contains("◓ t1") && first.contains("bg: "),
        "{first}\n{then}"
    );
    // Of an earlier chat of a conversation: over a finished one, not
    // over its question.
    rows[1].flow = NittyId(1);
    rows[1].waiting = true;
    assert_eq!(speaks(&rows, &rows[1]).id, NittyId(1));
    rows[1].question = Some("which?".into());
    assert_eq!(speaks(&rows, &rows[1]).id, NittyId(2));
}

#[test]
fn the_second_line_says_the_state() {
    let now = 1_798_000_000;
    let mut i = item(NittyId(1), None, 1, State::Open, 0);
    i.since = now - 30;
    assert_eq!(i.says(now), "running");
    i.since = now - 200;
    assert_eq!(i.says(now), "running · 3 min");
    i.since = now - 7300;
    assert_eq!(i.says(now), "running · 2 h");
    i.waiting = true;
    assert_eq!(
        i.says(now),
        format!("finished · {}", crate::domain::clock::local(now - 7300, now))
    );
    i.since = 0;
    assert_eq!(i.says(now), "waiting for you", "no turn ended");
    i.run = Run::Ended;
    assert_eq!(i.says(now), "stopped");
    i.run = Run::Running;
    i.question = Some("which view first?".into());
    assert_eq!(i.says(now), "asks: which view first?");
    // Its process ended: the question is still there.
    i.run = Run::Ended;
    assert_eq!((i.mark(), i.says(now).as_str()), ("◌", "asks: which view first?"));
    i.state = State::Closed;
    assert_eq!(i.says(now), "closed");
    // Cut to the width.
    i = item(NittyId(1), None, 1, State::Open, 0);
    (i.waiting, i.question) = (true, Some("which of the three views do you want first?".into()));
    let s = screen(&mut App::default(), &[i], 8);
    assert_eq!(
        (s[3].trim_end(), s[4].as_str()),
        (" ◆ t1", "   asks: which of the three v…")
    );
}

#[test]
fn a_conversation_is_one_recent_row_with_its_most_urgent_mark() {
    // 1, 2, 3 in a row, under different parents; 4 from a new prompt.
    let mut rows = vec![
        item(NittyId(1), None, 1, State::Open, 10),
        item(NittyId(2), Some(NittyId(4)), 2, State::Open, 20),
        item(NittyId(3), None, 1, State::Open, 30),
        item(NittyId(4), None, 1, State::Open, 25),
    ];
    for r in &mut rows[..3] {
        (r.flow, r.waiting) = (NittyId(1), true);
    }
    rows[3].waiting = true;
    assert_eq!(ids(&rows), [3, 4]);
    let line = |rows: &[Item], y: usize| screen(&mut App::default(), rows, 24)[y].trim_end().to_string();
    assert_eq!((line(&rows, 3).as_str(), line(&rows, 6).as_str()), (" ✓ t3", " ✓ t4"));
    assert!((8..24).all(|y| line(&rows, y).is_empty()), "nothing below them");
    // The second line is of the chat that has the mark.
    // A question that an older one ended with was left behind.
    rows[0].question = Some("blue?".into());
    assert_eq!(
        (line(&rows, 3).as_str(), line(&rows, 4).as_str()),
        (" ✓ t3", "   waiting for you")
    );
    rows[2].question = Some("red?".into());
    assert_eq!(
        (line(&rows, 3).as_str(), line(&rows, 4).as_str()),
        (" ◆ t3", "   asks: red?")
    );
    rows[1].waiting = false;
    assert!(line(&rows, 3).starts_with(" ● t3") && line(&rows, 4).starts_with("   running"));
    rows[0].asks = true;
    assert_eq!(
        (line(&rows, 3).as_str(), line(&rows, 4).as_str()),
        (" ! t3", "   asks: blue?")
    );
    assert_eq!(line(&rows, 6), " ✓ t4", "4 is another conversation");
    // The cursor on an older chat of it is on its row.
    let s = screen(
        &mut App {
            cursor: Some(NittyId(1)),
            ..App::default()
        },
        &rows,
        24,
    );
    assert!(s[3].starts_with("›! t3"), "{s:?}");
}

#[test]
fn chats_waiting_for_a_lock_have_a_line_each() {
    let rows = vec![item(NittyId(1), None, 1, State::Open, 0)];
    let mut app = App {
        locks: vec![(NittyId(1), "db".into())],
        ..App::default()
    };
    let has = |s: &[String], t: &str| s.iter().any(|l| l.trim_end() == t);
    assert!(has(&screen(&mut app, &rows, 20), "1: waiting for lock db"));
    app.locks = (1..=5).map(|i| (NittyId(i), "db".into())).collect();
    let s = screen(&mut app, &rows, 20);
    assert!(
        has(&s, "2: waiting for lock db") && has(&s, "3 more wait for a lock"),
        "{s:?}"
    );
    app.locks.clear();
    assert!(!screen(&mut app, &rows, 20).iter().any(|l| l.contains("lock")));
}

#[test]
fn traffic_turns_the_running_mark_and_only_colors_the_others() {
    let mut rows = vec![
        item(NittyId(1), None, 1, State::Open, 0),
        item(NittyId(2), None, 1, State::Open, 0),
        item(NittyId(3), None, 1, State::Open, 0),
    ];
    (rows[1].waiting, rows[1].question) = (true, Some("which?".into()));
    let mut app = App {
        moving: BTreeSet::from([NittyId(1), NittyId(2)]),
        ..App::default()
    };
    let marks = |app: &mut App| -> Vec<String> {
        let lines = screen(app, &rows, 20);
        (1..=3)
            .map(|i| {
                lines
                    .iter()
                    .rfind(|l| l.contains(&format!("t{i}")))
                    .unwrap()
                    .chars()
                    .nth(1)
                    .unwrap()
                    .to_string()
            })
            .collect()
    };
    assert_eq!(marks(&mut app), [MOVING[0], "◆", "●"]);
    app.frame = 11;
    assert_eq!(marks(&mut app), [MOVING[1], "◆", "●"]);
}

#[test]
fn a_chat_at_work_says_what_moves_and_its_mark_rests_with_it() {
    let mut rows = vec![item(NittyId(1), None, 1, State::Open, 5)];
    let mut app = App::default();
    // The two lines of the row, the first from its mark on.
    let row = |app: &mut App, rows: &[Item]| {
        let s = screen(app, rows, 8);
        assert!(s.iter().all(|l| wide(l) <= 30), "{s:?}");
        let at = s.iter().position(|l| l.contains("t1")).unwrap();
        let mark = s[at].chars().nth(1).unwrap().to_string();
        (mark, s[at + 1].trim().to_string())
    };
    let streams = Reading {
        sent: 41_000,
        received: 840,
        receiving: true,
        ..Reading::default()
    };
    app.readings.insert(NittyId(1), streams.clone());
    assert_eq!(
        row(&mut app, &rows),
        (MOVING[0].into(), "model  ↑ 41 KB  ↓ 840 B/s".into())
    );
    let quiet = Reading {
        still: 14_000,
        ..Reading::default()
    };
    app.readings.insert(NittyId(1), quiet.clone());
    assert_eq!(row(&mut app, &rows), ("●".into(), "model  quiet 14 s".into()));
    // A command: the time stays whole, and the mark follows its use.
    rows[0].calls = vec![Call {
        id: "a".into(),
        name: "Bash: cargo test --all-features".into(),
        since: crate::domain::clock::seconds() - 80,
    }];
    let (mark, says) = row(&mut app, &rows);
    assert_eq!(mark, "●");
    assert!(says.contains("… · 1m 2") && says.ends_with(" · idle"), "{says}");
    app.readings.insert(
        NittyId(1),
        Reading {
            cpu: 340,
            ..quiet.clone()
        },
    );
    let (mark, says) = row(&mut app, &rows);
    assert_eq!(mark, MOVING[0]);
    assert!(says.contains("… · 1m 2") && says.ends_with(" · cpu 340%"), "{says}");
    // A background job rests too.
    rows[0].calls.clear();
    rows[0].jobs = vec![Job {
        name: "Serve".into(),
        since: crate::domain::clock::seconds(),
        shell: true,
    }];
    app.readings.insert(NittyId(1), quiet);
    app.frame = TURN;
    assert_eq!(row(&mut app, &rows).0, "◐");
    app.readings.get_mut(&NittyId(1)).unwrap().cpu = 3;
    assert_eq!(row(&mut app, &rows).0, "◓");
    // A question or an end keeps its words.
    rows[0].jobs.clear();
    (rows[0].waiting, rows[0].question) = (true, Some("which?".into()));
    assert_eq!(row(&mut app, &rows), ("◆".into(), "asks: which?".into()));
}

#[test]
fn a_blocked_chat_is_red_and_counted_on_top() {
    let mut rows: Vec<Item> = (1..=3).map(|i| item(NittyId(i), None, 1, State::Open, 0)).collect();
    let mut app = App::default();
    assert_eq!(screen(&mut app, &rows, 20)[0].trim_end(), "  proj");
    (rows[0].waiting, rows[0].asks) = (true, true);
    (rows[2].waiting, rows[2].asks) = (true, true);
    (rows[1].waiting, rows[1].question) = (true, Some("which?".into()));
    let mut term = Terminal::new(TestBackend::new(30, 20)).unwrap();
    term.draw(|f| draw(f, &mut app, &rows, "proj")).unwrap();
    let b = term.backend().buffer();
    let line = |y: u16| (0..30).map(|x| b[(x, y)].symbol()).collect::<String>();
    assert!(line(0).ends_with(" ! 2 "), "{:?}", line(0));
    let marks: Vec<_> = [3, 6, 9].map(|y| (b[(1, y)].symbol().to_string(), b[(1, y)].fg)).into();
    let red = ratatui::style::Color::Red;
    assert_eq!(
        marks.iter().filter(|m| **m == ("!".to_string(), red)).count(),
        2,
        "{marks:?}"
    );
    assert!(marks.iter().any(|m| m.0 == "◆" && m.1 != red));
}

#[test]
fn the_new_prompt_is_on_the_right_and_its_topic_is_told_once() {
    let t = Instant::now();
    let mut app = App::default();
    app.settle(&[]);
    assert!(app.input.is_none(), "the first prompt is written in the main area");
<<<<<<< merged
    assert_eq!(app.key(key('n'), &[], t), Action::Compose { other: false });
    let mut rows = vec![item(NittyId(1), None, 1, State::Open, 0)];
||||||| base
    assert_eq!(app.key(key('n'), &[], t), Action::Compose { other: false });
    let mut rows = vec![item(1, None, 1, State::Open, 0)];
=======
    assert_eq!(app.key(ctrl('n'), &[], t), Action::Compose { other: false });
    let mut rows = vec![item(1, None, 1, State::Open, 0)];
>>>>>>> ours
    rows[0].shown = true;
    rows[0].topic = Some((Id::Local(1), "rust".into()));
    app.settle(&rows);
<<<<<<< merged
    assert_eq!((app.cursor, app.status.as_str()), (Some(NittyId(1)), "1 → # rust"));
    assert_eq!(
        app.key(key('N'), &rows, t),
        Action::None,
        "there is no new topic by hand"
    );
||||||| base
    assert_eq!((app.cursor, app.status.as_str()), (Some(1), "1 → # rust"));
    assert_eq!(
        app.key(key('N'), &rows, t),
        Action::None,
        "there is no new topic by hand"
    );
=======
    assert_eq!((app.cursor, app.status.as_str()), (Some(1), "1 → # rust"));
    assert_eq!(app.key(alt('h'), &rows, t), Action::Compose { other: true });
>>>>>>> ours
    app.settle(&rows);
    assert_eq!(app.status, "");
}

#[test]
<<<<<<< merged
fn m_moves_a_chat_and_t_renames_its_topic() {
    let mut rows = vec![
        item(NittyId(1), None, 1, State::Open, 0),
        item(NittyId(2), Some(NittyId(1)), 2, State::Open, 0),
    ];
||||||| base
fn m_moves_a_chat_and_t_renames_its_topic() {
    let mut rows = vec![item(1, None, 1, State::Open, 0), item(2, Some(1), 2, State::Open, 0)];
=======
fn a_chat_moves_and_its_topic_is_renamed() {
    let mut rows = vec![item(1, None, 1, State::Open, 0), item(2, Some(1), 2, State::Open, 0)];
>>>>>>> ours
    rows[0].topic = Some((Id::Local(3), "rust".into()));
    let t = Instant::now();
    let mut app = App {
        cursor: Some(NittyId(1)),
        ..App::default()
    };
    app.key(alt('t'), &rows, t);
    assert_eq!(
        app.key(enter(), &rows, t),
        Action::Move {
            id: NittyId(1),
            to: String::new()
        }
    );
    app.key(alt('e'), &rows, t);
    assert_eq!(app.input.as_ref().unwrap().text, "rust");
    app.key(key('y'), &rows, t);
    assert_eq!(
        app.key(enter(), &rows, t),
        Action::Rename {
            topic: Id::Local(3),
            title: "rusty".into()
        }
    );
<<<<<<< merged
    app.cursor = Some(NittyId(2));
    app.key(key('m'), &rows, t);
    assert_eq!(
        app.key(enter(), &rows, t),
        Action::MoveUnder {
            id: NittyId(2),
            parent: None
        }
    );
||||||| base
    app.cursor = Some(2);
    app.key(key('m'), &rows, t);
    assert_eq!(app.key(enter(), &rows, t), Action::MoveUnder { id: 2, parent: None });
=======
    app.cursor = Some(2);
    app.key(alt('t'), &rows, t);
    assert_eq!(app.key(enter(), &rows, t), Action::MoveUnder { id: 2, parent: None });
>>>>>>> ours
    for (id, typed, want) in [
        (
            2,
            ">1",
            Action::MoveUnder {
                id: NittyId(2),
                parent: Some(NittyId(1)),
            },
        ),
        (
            1,
            "> 42",
            Action::MoveUnder {
                id: NittyId(1),
                parent: Some(NittyId(42)),
            },
        ),
        (
            1,
            "rust",
            Action::Move {
                id: NittyId(1),
                to: "rust".into(),
            },
        ),
        (2, "rust", Action::None),
        (1, ">x", Action::None),
    ] {
<<<<<<< merged
        app.cursor = Some(NittyId(id));
        app.key(key('m'), &rows, t);
        app.paste(typed);
||||||| base
        app.cursor = Some(id);
        app.key(key('m'), &rows, t);
        app.paste(typed);
=======
        app.cursor = Some(id);
        app.key(alt('t'), &rows, t);
        app.paste(typed, &rows);
>>>>>>> ours
        assert_eq!(app.key(enter(), &rows, t), want, "{typed}");
        assert_eq!(app.status.is_empty(), want != Action::None, "{typed}");
    }
}

#[test]
fn the_cursor_walks_the_list_and_follows_a_new_shown_nitty() {
    let mut rows = vec![
        item(NittyId(1), None, 1, State::Open, 1),
        item(NittyId(2), Some(NittyId(1)), 2, State::Closed, 2),
    ];
    let t = Instant::now();
    let mut app = App::default();
    app.settle(&rows);
    // 1, then 2 among the closed ones.
<<<<<<< merged
    assert_eq!(app.cursor, Some(NittyId(1)));
    assert_eq!(app.key(key('k'), &rows, t), Action::None, "at the top");
    assert_eq!(app.key(key('j'), &rows, t), Action::Preview(NittyId(2)));
    assert_eq!(app.key(key('j'), &rows, t), Action::None, "at the end");
    assert_eq!(app.key(key('c'), &rows, t), Action::None);
||||||| base
    assert_eq!(app.cursor, Some(1));
    assert_eq!(app.key(key('k'), &rows, t), Action::None, "at the top");
    assert_eq!(app.key(key('j'), &rows, t), Action::Preview(2));
    assert_eq!(app.key(key('j'), &rows, t), Action::None, "at the end");
    assert_eq!(app.key(key('c'), &rows, t), Action::None);
=======
    assert_eq!(app.cursor, Some(1));
    assert_eq!(app.key(code(KeyCode::Up), &rows, t), Action::None, "at the top");
    assert_eq!(app.key(code(KeyCode::Down), &rows, t), Action::Preview(2));
    assert_eq!(app.key(code(KeyCode::Down), &rows, t), Action::None, "at the end");
    assert_eq!(app.key(alt('c'), &rows, t), Action::None);
>>>>>>> ours
    rows[1].has_return = true;
<<<<<<< merged
    assert_eq!(app.key(key('c'), &rows, t), Action::Continue(NittyId(2)));
    assert_eq!(app.key(enter(), &rows, t), Action::Show(NittyId(2)));
||||||| base
    assert_eq!(app.key(key('c'), &rows, t), Action::Continue(2));
    assert_eq!(app.key(enter(), &rows, t), Action::Show(2));
=======
    assert_eq!(app.key(alt('c'), &rows, t), Action::Continue(2));
    assert_eq!(app.key(enter(), &rows, t), Action::Show(2));
>>>>>>> ours

    rows.push(item(NittyId(3), Some(NittyId(1)), 2, State::Open, 3));
    rows[2].shown = true;
    app.settle(&rows);
<<<<<<< merged
    assert_eq!(app.cursor, Some(NittyId(3)), "a cut's reply takes the cursor");
    app.key(key('j'), &rows, t);
||||||| base
    assert_eq!(app.cursor, Some(3), "a cut's reply takes the cursor");
    app.key(key('j'), &rows, t);
=======
    assert_eq!(app.cursor, Some(3), "a cut's reply takes the cursor");
    app.key(code(KeyCode::Down), &rows, t);
>>>>>>> ours
    app.settle(&rows);
    assert_eq!(app.cursor, Some(NittyId(1)), "and it stays where the user moves it");
}

#[test]
<<<<<<< merged
fn alt_shift_keys_act_on_the_shown_nitty() {
    let mut rows = vec![
        item(NittyId(1), None, 1, State::Open, 0),
        item(NittyId(2), Some(NittyId(1)), 2, State::Open, 0),
    ];
||||||| base
fn alt_shift_keys_act_on_the_shown_nitty() {
    let mut rows = vec![item(1, None, 1, State::Open, 0), item(2, Some(1), 2, State::Open, 0)];
=======
fn a_sign_acts_on_the_shown_chat_and_a_key_on_the_one_under_the_cursor() {
    let mut rows = vec![item(1, None, 1, State::Open, 0), item(2, Some(1), 2, State::Open, 0)];
>>>>>>> ours
    rows[1].shown = true;
    let t = Instant::now();
    let mut app = App {
        cursor: Some(NittyId(1)),
        ..App::default()
    };
<<<<<<< merged

    assert_eq!(app.key(alt('N'), &rows, t), Action::Compose { other: false });
    assert_eq!(app.key(alt('H'), &rows, t), Action::Compose { other: true });
    // Alt never types, nor leaves an input being typed.
    app.cursor = Some(NittyId(1));
    app.key(key('m'), &rows, t);
||||||| base

    assert_eq!(app.key(alt('N'), &rows, t), Action::Compose { other: false });
    assert_eq!(app.key(alt('H'), &rows, t), Action::Compose { other: true });
    // Alt never types, nor leaves an input being typed.
    app.cursor = Some(1);
    app.key(key('m'), &rows, t);
=======
    assert_eq!(app.key(alt('x'), &rows, t), Action::Close(1));
    assert_eq!(app.key(sign(Verb::Close), &rows, t), Action::Close(2));
    assert_eq!(app.cursor, Some(2));
    assert_eq!(app.key(sign(Verb::New), &rows, t), Action::Compose { other: false });
    // A key never types a letter of its own, nor leaves what is typed.
    app.cursor = Some(1);
    app.key(alt('t'), &rows, t);
>>>>>>> ours
    app.key(key('h'), &rows, t);
    for c in [alt('x'), ctrl('n'), ctrl('k'), alt('h')] {
        assert_eq!(app.key(c, &rows, t), Action::None);
    }
<<<<<<< merged
    assert_eq!(app.input.take().unwrap().text, "h");

    app.cursor = Some(NittyId(1));
    assert_eq!(app.key(alt('X'), &rows, t), Action::Close(NittyId(2)));
    app.cursor = Some(NittyId(1));
    assert_eq!(app.key(key('x'), &rows, t), Action::Close(NittyId(1)));
||||||| base
    assert_eq!(app.input.take().unwrap().text, "h");

    app.cursor = Some(1);
    assert_eq!(app.key(alt('X'), &rows, t), Action::Close(2));
    app.cursor = Some(1);
    assert_eq!(app.key(key('x'), &rows, t), Action::Close(1));
=======
    app.key(key('?'), &rows, t);
    assert_eq!(app.input.take().unwrap().text, "h?");
>>>>>>> ours

    rows[1].state = State::Closed;
    rows[1].has_return = true;
<<<<<<< merged
    app.cursor = Some(NittyId(1));
    assert_eq!(app.key(alt('C'), &rows, t), Action::Continue(NittyId(2)));
    assert_eq!(app.key(alt('Q'), &rows, t), Action::None);
||||||| base
    app.cursor = Some(1);
    assert_eq!(app.key(alt('C'), &rows, t), Action::Continue(2));
    assert_eq!(app.key(alt('Q'), &rows, t), Action::None);
=======
    app.cursor = Some(1);
    assert_eq!(app.key(sign(Verb::Continue), &rows, t), Action::Continue(2));
    // In a new prompt no chat is meant.
    rows[1].shown = false;
    assert_eq!(app.key(sign(Verb::Continue), &rows, t), Action::None);
    assert_eq!(app.status, "no chat here");

    // Twice cuts the turn, whichever pane asked.
    rows[0].shown = true;
    app.cursor = Some(1);
    app.pending_r = Some(t);
    for now in [true, false] {
        assert_eq!(app.key(alt('r'), &rows, t), Action::Screen { id: Some(1), now });
    }
}

#[test]
fn what_the_right_side_has_typed_here_gives_the_keyboard_back() {
    let mut rows = vec![item(1, None, 1, State::Open, 0)];
    rows[0].shown = true;
    rows[0].topic = Some((Id::Local(3), "rust".into()));
    let t = Instant::now();
    let mut app = App {
        cursor: Some(1),
        ..App::default()
    };
    let esc = code(KeyCode::Esc);
    app.key(sign(Verb::Rename), &rows, t);
    assert_eq!(app.key(esc, &rows, t), Action::Leave);
    app.key(alt('e'), &rows, t);
    assert_eq!(app.key(esc, &rows, t), Action::None, "it only cancels");
    assert_eq!(app.key(esc, &rows, t), Action::Leave);
    app.key(sign(Verb::Move), &rows, t);
    app.key(enter(), &rows, t);
    assert!(std::mem::take(&mut app.give_back));
    app.key(alt('t'), &rows, t);
    app.key(enter(), &rows, t);
    assert!(!app.give_back);
}

#[test]
fn the_menu_acts_and_goes_back_to_who_opened_it() {
    let mut rows = vec![item(1, None, 1, State::Open, 0), item(2, None, 1, State::Open, 1)];
    rows[0].shown = true;
    let t = Instant::now();
    let mut app = App {
        cursor: Some(1),
        ..App::default()
    };
    let (esc, mark, down) = (code(KeyCode::Esc), key('?'), code(KeyCode::Down));
    assert_eq!(app.key(mark, &rows, t), Action::Menu);
    assert!(screen(&mut app, &rows, 24)[1].contains("new chat"));
    assert_eq!(app.key(esc, &rows, t), Action::None);
    app.key(mark, &rows, t);
    app.key(mark, &rows, t);
    assert!(app.menu.is_none(), "the same key closes it");
    app.key(sign(Verb::Menu), &rows, t);
    assert_eq!(app.key(esc, &rows, t), Action::Leave);

    app.key(mark, &rows, t);
    app.key(down, &rows, t);
    assert_eq!(app.key(enter(), &rows, t), Action::Close(1));
    assert!(!app.give_back);
    app.key(sign(Verb::Menu), &rows, t);
    app.key(down, &rows, t);
    assert_eq!(app.key(enter(), &rows, t), Action::Close(1));
    assert!(app.give_back);
    // A shortcut acts at once.
    app.key(mark, &rows, t);
    assert_eq!(app.key(alt('m'), &rows, t), Action::Sign(Verb::Mode, 0));
    assert!(app.menu.is_none());

    app.waits = true;
    app.key(mark, &rows, t);
    assert_eq!(app.key(enter(), &rows, t), Action::KeepHere(Some(1)), "first what waits");
}

#[test]
fn back_forward_and_the_next_that_waits() {
    let mut rows: Vec<Item> = (1..=4).map(|i| item(i, None, 1, State::Open, u64::from(i))).collect();
    let t = Instant::now();
    let mut app = App::default();
    let show = |rows: &mut Vec<Item>, id| rows.iter_mut().for_each(|r| r.shown = r.id == id);
    let long = t + STOP;
    for id in [1, 2, 3] {
        show(&mut rows, id);
        app.stops(&rows, t);
        app.stops(&rows, long);
    }
    // One only passed by does not count, nor one seen from here.
    show(&mut rows, 4);
    app.stops(&rows, t);
    app.focused = true;
    app.stops(&rows, long);
    app.stops(&rows, long + STOP);
    let arrow = |c| KeyEvent::new(c, KeyModifiers::ALT);
    assert_eq!(app.key(arrow(KeyCode::Left), &rows, t), Action::Preview(3));
    show(&mut rows, 3);
    assert_eq!(app.key(sign(Verb::Back), &rows, t), Action::Preview(2));
    show(&mut rows, 2);
    assert_eq!(app.key(arrow(KeyCode::Right), &rows, t), Action::Preview(3));
    show(&mut rows, 3);
    assert_eq!(app.key(arrow(KeyCode::Right), &rows, t), Action::None);
    assert_eq!(app.status, "no chat after this one");

    // Listed 4, 3, 2, 1; shown is 3.
    assert_eq!(app.key(alt('w'), &rows, t), Action::None);
    assert_eq!(app.status, "no other chat waits for you");
    for id in [1, 4] {
        let r = &mut rows[id - 1];
        (r.run, r.waiting, r.asks) = (Run::Running, true, id == 1);
        r.question = Some("which?".into());
    }
    assert_eq!(app.key(alt('w'), &rows, t), Action::Preview(1));
    show(&mut rows, 1);
    assert_eq!(app.key(sign(Verb::Waiting), &rows, t), Action::Preview(4), "around");
}

#[test]
fn esc_goes_back_to_where_the_user_came_from() {
    let mut app = App {
        cursor: Some(1),
        ..App::default()
    };
    app.focus(true, || Some(Place::Chat(1)));
    app.focus(true, || panic!("it has the keyboard already"));
    assert_eq!(app.origin, Some((Place::Chat(1), Some(1))));
    // A menu in the timeline, opened from here and left, changes nothing.
    app.cursor = Some(2);
    app.focus(false, || None);
    app.focus(true, || Some(Place::Chat(2)));
    app.key(sign(Verb::Pane), &[], Instant::now());
    assert_eq!(app.origin, Some((Place::Chat(1), Some(1))));
    app.focus(false, || None);
    app.focus(true, || Some(Place::New { other: false }));
    assert_eq!(app.origin, Some((Place::New { other: false }, Some(2))));
}

#[test]
fn a_changed_shortcut_acts_and_the_old_one_does_not() {
    let own = [("close".to_string(), "M-q".to_string())].into();
    let rows = vec![item(1, None, 1, State::Open, 0)];
    let mut app = App {
        cursor: Some(1),
        keys: Keys::new(&own, &BTreeMap::new(), "F2").unwrap(),
        ..App::default()
    };
    let t = Instant::now();
    assert_eq!(app.key(alt('x'), &rows, t), Action::None);
    assert_eq!(app.key(alt('q'), &rows, t), Action::Close(1));
    assert!(app.tips().contains(&"alt+q close".to_string()));
    assert_eq!(app.tips().last().unwrap(), "? all keys");
>>>>>>> ours
}

#[test]
fn the_meter_warns_then_marks_the_cut() {
    let mut rows = vec![
        item(NittyId(1), None, 1, State::Open, 3),
        item(NittyId(2), None, 1, State::Open, 2),
        item(NittyId(3), None, 1, State::Open, 1),
    ];
    // By tokens, not by the percent: the last one has a 1M window.
    (rows[0].usage, rows[0].held) = (Some(30), 60_000);
    (rows[1].usage, rows[1].held) = (Some(40), 80_000);
    (rows[2].usage, rows[2].held) = (Some(21), 210_000);
    let mut app = App {
        budget: (70_000, 100_000),
        ..App::default()
    };
    let mut term = Terminal::new(TestBackend::new(30, 16)).unwrap();
    term.draw(|f| draw(f, &mut app, &rows, "proj")).unwrap();
    let color = |y: u16| term.backend().buffer()[(26, y)].style().fg;
    use ratatui::style::Color::{Red, Reset, Yellow};
    assert_eq!((color(3), color(6), color(9)), (Some(Reset), Some(Yellow), Some(Red)));
}

#[test]
fn search_filters_while_typing_and_esc_leaves_the_lists_as_they_were() {
    let t = Instant::now();
    let rows: Vec<Item> = (1..=20)
        .map(|i| {
            item(
                NittyId(i),
                None,
                1,
                if i == 3 { State::Closed } else { State::Open },
                u64::from(i),
            )
        })
        .collect();
    let docs = || -> Vec<Doc> {
        let seed = |i| {
            if i % 2 == 1 {
                "about jokes, long enough to be cut"
            } else {
                ""
            }
        };
        (1..=20)
            .map(|i| Doc::new(NittyId(i), &format!("t{i}"), seed(i), ""))
            .collect()
    };
    let mut app = App {
        cursor: Some(NittyId(12)),
        focused: true,
        ..App::default()
    };
    let before = screen(&mut app, &rows, 16);
    // Scrolled up by hand, so the cursor is not on the last line.
    app.key(code(KeyCode::Up), &rows, t);
    app.key(code(KeyCode::Up), &rows, t);
    let lists = screen(&mut app, &rows, 16);
    assert_ne!(before, lists);

    assert_eq!(app.key(key('/'), &rows, t), Action::Search(String::new()));
    assert_eq!(app.key(key('j'), &rows, t), Action::Search("j".into()));
    app.start_search(docs(), "j", &rows);
    screen(&mut app, &rows, 16);
    for c in ['o', 'k', 'e'] {
        assert_eq!(app.key(key(c), &rows, t), Action::None);
    }
    let s = screen(&mut app, &rows, 16);
    assert_eq!(s[1].trim_end(), "10 FOUND");
    assert!(
        s[2].starts_with("›t19") && s[3].starts_with("  seed …out jokes, long eno…"),
        "{s:?}"
    );
    for _ in 0..30 {
        app.key(code(KeyCode::Down), &rows, t);
    }
    assert_eq!(app.key(code(KeyCode::Up), &rows, t), Action::Preview(3));
    app.key(code(KeyCode::Down), &rows, t);
    let s = screen(&mut app, &rows, 16);
    assert!(
        s.iter().any(|l| l.starts_with("›t1 ")),
        "the chosen one stays in view: {s:?}"
    );
    app.settle(&rows);
    assert_eq!(app.key(code(KeyCode::Esc), &rows, t), Action::Leave);
    assert_eq!(screen(&mut app, &rows, 16), lists);
    assert_eq!(app.cursor, Some(NittyId(14)));

    // Enter shows the chosen chat, a closed one too;
    // with nothing found it does nothing.
    app.start_search(docs(), "", &rows);
    app.paste("jokes\n", &rows);
    for _ in 0..8 {
        app.key(code(KeyCode::Down), &rows, t);
    }
    app.key(key('x'), &rows, t);
    assert_eq!(app.key(enter(), &rows, t), Action::None);
    assert!(screen(&mut app, &rows, 16)[1].starts_with("NOTHING FOUND"));
    app.key(code(KeyCode::Backspace), &rows, t);
    for _ in 0..8 {
        app.key(code(KeyCode::Down), &rows, t);
    }
    assert_eq!(app.key(enter(), &rows, t), Action::Show(NittyId(3)));
    assert_eq!((app.cursor, app.input.is_none()), (Some(NittyId(3)), true));

    // A click on a hit, on either of its lines, shows it.
    app.start_search(docs(), "", &rows);
    app.paste("jokes", &rows);
    screen(&mut app, &rows, 16);
    assert_eq!(app.click(1, &rows), Action::None);
    assert_eq!(app.click(5, &rows), Action::Show(NittyId(17)));
    assert!(app.input.is_none());

    // Empty: the recent ones, without the one shown; a blank is not typed.
    let mut rows = rows;
    rows[19].shown = true;
    app.start_search(docs(), "", &rows);
    app.key(key(' '), &rows, t);
    let s = screen(&mut app, &rows, 16);
    assert!(s[1].starts_with(" RECENT") && s[2].starts_with("›t19"), "{s:?}");
    // What acts on a chat takes the one chosen, and ends the filter.
    assert_eq!(app.key(alt('x'), &rows, t), Action::Close(19));
    assert_eq!((app.cursor, app.input.is_none()), (Some(19), true));
}

#[test]
fn renders_the_open_chats_then_the_closed_ones() {
    let mut rows = vec![
        item(NittyId(1), None, 1, State::Closed, 1),
        item(NittyId(2), Some(NittyId(1)), 2, State::Open, 3),
        item(NittyId(3), None, 1, State::Proposed, 2),
    ];
    rows[0].topic = Some((Id::Local(1), "rust".into()));
    (rows[1].shown, rows[1].usage) = (true, Some(12));
    let mut app = App {
        cursor: Some(NittyId(2)),
        focused: true,
        ..App::default()
    };
    let mut term = Terminal::new(TestBackend::new(30, 18)).unwrap();
    term.draw(|f| draw(f, &mut app, &rows, "proj")).unwrap();
    let line = |y: u16| {
        (0..30)
            .map(|x| term.backend().buffer()[(x, y)].symbol().to_string())
            .collect::<String>()
    };
    let style = |y: u16| term.backend().buffer()[(3, y)].style();
    let has = |y: u16, m: Modifier| style(y).add_modifier.contains(m);
    assert!(
        line(0).starts_with('\u{258c}') && line(0).contains("proj"),
        "{:?}",
        line(0)
    );
    assert_eq!(line(1), " RECENT CHATS          map ○─ ");
    assert!(
        line(3).starts_with("›● t2") && line(3).ends_with(" 12%"),
        "{:?}",
        line(3)
    );
    assert!(line(4).starts_with("   running"), "{:?}", line(4));
    assert_eq!((line(6).trim_end(), line(7).trim_end()), (" ○ t3", "   not started"));
    assert_eq!(
        (line(9).trim_end(), line(11).trim_end(), line(12).trim_end()),
        (" CLOSED CHATS", "   t1", "   closed")
    );
    assert!(
        (13..18).chain([2, 5, 8, 10]).all(|y| line(y).trim().is_empty()),
        "no topics; the keys are on the key bar"
    );
    assert!(
        has(3, Modifier::BOLD) && !has(6, Modifier::BOLD),
        "the open chat is bold"
    );
    assert!(has(3, Modifier::REVERSED) && has(4, Modifier::REVERSED) && !has(6, Modifier::REVERSED));
    assert_eq!(style(11).fg, Some(ratatui::style::Color::DarkGray), "closed");
}

#[test]
fn an_event_changes_the_state_or_asks_for_something() {
    let rows = [
        item(NittyId(1), None, 1, State::Open, 10),
        item(NittyId(2), None, 1, State::Open, 20),
    ];
    let mut app = App::default();
    app.settle(&rows);
    screen(&mut app, &rows, 24);
    let now = Instant::now();
    let mouse = |kind, row| {
        Event::Mouse(MouseEvent {
            kind,
            column: 3,
            row,
            modifiers: KeyModifiers::NONE,
        })
    };
    assert_eq!(app.event(Event::FocusGained, &rows, now), Action::None);
    assert!(app.focused);
    assert_eq!(app.event(Event::FocusLost, &rows, now), Action::None);
    assert!(!app.focused);
    app.cursor = Some(NittyId(2));
    let down = mouse(MouseEventKind::ScrollDown, 0);
    assert_eq!(app.event(down.clone(), &rows, now), Action::Preview(NittyId(1)));
    let up = mouse(MouseEventKind::ScrollUp, 0);
    assert_eq!(app.event(up, &rows, now), Action::Preview(NittyId(2)));
    let line = app.lines.iter().position(|l| *l == Some(NittyId(1))).unwrap() as u16;
    let click = mouse(MouseEventKind::Down(MouseButton::Left), app.list_top + line);
    assert_eq!(app.event(click, &rows, now), Action::Show(NittyId(1)));
    // While a text is typed, the wheel leaves the cursor and a paste is text.
    assert_eq!(app.event(Event::Key(key('m')), &rows, now), Action::None);
    app.cursor = Some(NittyId(2));
    assert_eq!(app.event(down, &rows, now), Action::None);
    assert_eq!(app.event(Event::Paste("pars".into()), &rows, now), Action::None);
    assert_eq!(app.input.as_ref().unwrap().text, "pars");
}

#[test]
fn an_alt_key_may_come_from_the_right_side_and_clears_the_status() {
    let rows = [item(NittyId(1), None, 1, State::Open, 10)];
    let mut app = App::default();
    app.settle(&rows);
    let stay = Event::Key(alt('S'));
    assert!(app.maybe_from_right(&stay));
    assert!(!app.maybe_from_right(&Event::Key(key('s'))));
    assert!(!app.maybe_from_right(&Event::FocusGained));
    app.status = "old".into();
    assert_eq!(
        app.event(stay.clone(), &rows, Instant::now()),
        Action::KeepHere(Some(NittyId(1)))
    );
    assert_eq!(app.status, "");
    app.key(key('m'), &rows, Instant::now());
    assert!(!app.maybe_from_right(&stay), "a text is being typed here");
}
