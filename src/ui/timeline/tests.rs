use super::input::Action;
use super::layout::{Kind, Prompt, Steps, body, folded, steps};
use super::*;
use crate::domain::activity::Doing;
use crate::domain::clock::Timestamp;
use crate::domain::entry::Entry;
use crate::domain::harness::Harness;
use crate::domain::nitty::NittyId;
use crate::domain::nitty::Session;
use crate::domain::text::truncate;
use crate::domain::turn::Turn;
use crate::store::Store;
use crate::store::flow::Flows;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::style::Color;
use ratatui::text::Line;
use std::collections::BTreeSet;
use std::rc::Rc;

/// `at` is in minutes and before any real time, so that opening a chat now
/// is later.
fn turn(at: u64, prompt: &str, reply: &str) -> Turn {
    Turn {
        at: Some(Timestamp::minute(at)),
        prompt: prompt.into(),
        entries: vec![Entry::Assistant(reply.into())],
    }
}

fn chat(title: &str, running: bool) -> Chat {
    Chat {
        title: title.into(),
        parent: None,
        topic: Some("n8s".into()),
        doing: if running { Doing::Running } else { Doing::Waiting },
        asks: Vec::new(),
        auto: false,
        task: false,
    }
}

fn app(turns: Vec<(NittyId, Vec<Turn>)>, running: &[NittyId]) -> App {
    let chats = turns
        .iter()
        .map(|(id, _)| (*id, chat(&format!("chat {id}"), running.contains(id))))
        .collect();
    App {
        turns: turns.into_iter().map(|(id, t)| (id, Rc::new(t))).collect(),
        chats,
        follow: true,
        ..App::default()
    }
}

fn text(app: &App) -> Vec<String> {
    app.rows.iter().filter_map(|r| said(&r.line())).collect()
}

/// A row's words, without the box around a prompt.
fn said(line: &Line) -> Option<String> {
    let line = line.to_string();
    let inside = line.strip_prefix("│ ").and_then(|l| l.strip_suffix(" │"));
    let words = inside.map_or(line.as_str(), str::trim);
    (!words.is_empty() && !words.starts_with(['╭', '╰'])).then(|| words.to_string())
}

#[test]
fn a_prompt_stands_in_a_grey_box() {
    let prompt = |s: &str, width| body(&turn(1, s, ""), width, Steps::Live, Prompt::Own).0;
    let lines = prompt("ab 漢字 cd\ne", 16);
    let rows: Vec<String> = lines.iter().take(4).map(|l| l.to_string()).collect();
    assert_eq!(
        rows,
        [
            "╭──────────────╮",
            "│ › ab 漢字 cd │",
            "│   e          │",
            "╰──────────────╯"
        ]
    );
    assert!(lines[..4].iter().all(|l| l.width() == 16));
    let color = |s: &ratatui::text::Span| s.style.fg;
    assert_eq!(color(&lines[1].spans[0]), Some(Color::DarkGray));
    assert_eq!(color(&lines[1].spans[1]), Some(Color::Gray));
    // No room for a box.
    assert_eq!(prompt("a", 8)[0].to_string(), "› a");
}

#[test]
fn each_chat_is_one_block_placed_by_its_last_line() {
    let mut a = app(
        vec![
            (NittyId(1), vec![turn(10, "a", "A"), turn(20, "b", "B")]),
            (NittyId(2), vec![turn(30, "c", "C")]),
        ],
        &[],
    );
    a.layout(44);
    let t = text(&a);
    assert!(t[0].starts_with("── 1 · new chat · # n8s · chat 1 ──"), "{t:?}");
    assert_eq!(t[1..5], ["› a", "A", "› b", "B"]);
    assert!(t[5].starts_with("── 2 · new chat"), "{t:?}");
    assert_eq!(t[6..], ["› c", "C"]);
    assert!(
        a.rows
            .iter()
            .filter(|r| r.kind == Kind::Divider)
            .all(|r| r.line().width() == 44)
    );
    // Writing in chat 1 moves it, whole, to the bottom.
    a.turns.insert(
        NittyId(1),
        Rc::new(vec![turn(10, "a", "A"), turn(20, "b", "B"), turn(40, "d", "D")]),
    );
    a.layout(44);
    let t = text(&a);
    assert!(t[0].starts_with("── 2 ·") && t[3].starts_with("── 1 ·"), "{t:?}");
    assert_eq!(t[4..], ["› a", "A", "› b", "B", "› d", "D"]);
    assert_eq!(
        (
            a.neighbour(Some(NittyId(1)), -1),
            a.neighbour(Some(NittyId(1)), 1),
            a.neighbour(Some(NittyId(2)), -1)
        ),
        (Some(NittyId(2)), None, None)
    );
    assert_eq!(
        (a.neighbour(None, -1), a.neighbour(None, 1)),
        (Some(NittyId(1)), None),
        "from a new prompt"
    );
}

#[test]
fn hidden_conversations_are_reached_from_above_the_latest_first() {
    let block = |id: NittyId| (id, vec![turn(u64::from(id.0) * 10, &format!("p{id}"), "r")]);
    let mut a = accordion((1..=4).map(NittyId).map(block).collect(), &[]);
    a.visible = Some(BTreeSet::new());
    a.layout(40);
    assert!(a.rows.is_empty() && a.all_hidden() && a.last_chat().is_none());
    assert_eq!((a.neighbour(None, -1), a.neighbour(None, 1)), (Some(NittyId(4)), None));
    // An older one was chosen: the hidden ones are above it.
    a.bring(NittyId(2));
    a.layout(40);
    assert!(
        text(&a).len() == 1 && text(&a)[0].contains("2 · p2") && !a.all_hidden(),
        "{:?}",
        text(&a)
    );
    assert_eq!(
        (
            a.neighbour(None, -1),
            a.neighbour(Some(NittyId(2)), -1),
            a.neighbour(Some(NittyId(2)), 1)
        ),
        (Some(NittyId(2)), Some(NittyId(4)), None)
    );
    a.bring(NittyId(4));
    assert_eq!(
        (a.neighbour(Some(NittyId(4)), -1), a.neighbour(Some(NittyId(2)), -1)),
        (Some(NittyId(2)), Some(NittyId(3)))
    );
}

#[test]
fn a_conversation_is_hidden_or_shown_whole() {
    let mut a = one_flow(true, &[NittyId(1)], &[]);
    a.visible = Some([NittyId(2)].into());
    a.layout(44);
    let t = text(&a);
    assert!(
        t[0].starts_with("── 1 ·")
            && t[1..]
                == [
                    "› one",
                    "ONE",
                    "› one again",
                    "AGAIN",
                    "› two",
                    "TWO",
                    "› three",
                    "THREE"
                ],
        "{t:?}"
    );
    assert!(a.hidden(NittyId(9)) && !a.hidden(NittyId(3)));
}

fn accordion(turns: Vec<(NittyId, Vec<Turn>)>, open: &[NittyId]) -> App {
    App {
        accordion: true,
        open: open.iter().copied().collect(),
        ..app(turns, &[NittyId(1)])
    }
}

#[test]
fn a_folded_chat_is_one_line_that_a_click_opens_at_the_bottom() {
    let long = "many words\nof a prompt that goes on and on";
    let mut a = accordion(
        vec![
            (NittyId(1), vec![turn(10, long, "A"), turn(20, "b", "B")]),
            (NittyId(2), vec![turn(30, "c", "C")]),
            (NittyId(3), vec![turn(40, "d", "D")]),
        ],
        &[NittyId(3)],
    );
    a.chats.get_mut(&NittyId(2)).unwrap().doing = Doing::Asks;
    a.layout(40);
    a.height = 20;
    let t = text(&a);
    assert_eq!(t[0], "● 1 · many words of a prompt t…  running");
    assert_eq!(t[1], "! 2 · c            waits for your answer");
    assert!(t[2].starts_with("── 3 ·"), "{t:?}");
    assert_eq!(a.rows[2].line().to_string(), "", "an open chat keeps its distance");
    // Opened, it is under 3, which folds.
    assert_eq!(
        (a.folded_at(1), a.folded_at(4), a.click(1)),
        (true, false, Some(NittyId(2)))
    );
    assert!(text(&a)[1].starts_with("◆ 3 · d"), "{:?}", text(&a));
    assert_eq!(
        (a.rows[3].kind, a.rows[3].key.0, a.follow),
        (Kind::Divider, NittyId(2), true)
    );
    assert!(text(&a).contains(&"C".to_string()) && !text(&a).contains(&"D".to_string()));
    // The heading ends with its ✕, in columns 37 to 39.
    assert!(
        a.rows[3].line().to_string().ends_with("─ ✕ ") && a.rows[3].line().width() == 40,
        "{}",
        a.rows[3].line()
    );
    assert_eq!(
        [(36, 3), (37, 3), (39, 3), (40, 3), (38, 0), (38, 4)].map(|(x, y)| a.close_button_at(x, y)),
        [None, Some(NittyId(2)), Some(NittyId(2)), None, None, None]
    );
    a.fold(NittyId(2));
    assert_eq!(
        (a.rows[2].kind, a.rows[2].key.0, a.close_button_at(38, 2)),
        (Kind::Folded, NittyId(2), None)
    );
    a.unfold(NittyId(2));
    // The user writes in 2: the others fold.
    a.fold_all_but(Some(NittyId(2)));
    let t = text(&a);
    assert!(t.contains(&"C".to_string()) && !t.contains(&"D".to_string()), "{t:?}");
    assert!(t[1].starts_with("◆ 3 · d"), "{t:?}");
    a.go_to(NittyId(1));
    assert!(
        text(&a).contains(&"of a prompt that goes on and on".to_string())
            || text(&a).iter().any(|l| l.contains("goes on")),
        "open, the whole prompt"
    );
}

#[test]
fn a_clicked_heading_stays_under_the_mouse_when_one_above_folds() {
    let long = "x\n".repeat(50);
    let mut a = accordion(
        vec![
            (NittyId(1), vec![turn(10, "a", &long)]),
            (NittyId(2), vec![turn(20, "b", &long)]),
            (NittyId(3), vec![turn(30, "c", &long)]),
        ],
        &[NittyId(1), NittyId(2)],
    );
    a.layout(40);
    a.height = 10;
    let at = |a: &App, id, kind| a.rows.iter().position(|r| r.key.0 == id && r.kind == kind).unwrap();
    a.top = at(&a, NittyId(2), Kind::Divider) - 1;
    assert_eq!(a.click(1), Some(NittyId(2)));
    assert_eq!(
        (a.open.clone(), at(&a, NittyId(2), Kind::Divider) - a.top),
        ([NittyId(2)].into(), 1)
    );
    assert!(
        a.opened.is_empty() && text(&a).last().unwrap().starts_with("◆ 3"),
        "it was open: it does not move"
    );
}

#[test]
fn conversations_stand_by_when_they_were_last_opened() {
    let mut a = accordion(
        (1..=4)
            .map(|id| (NittyId(id), vec![turn(u64::from(id) * 10, "p", "r")]))
            .collect(),
        &[],
    );
    let order = |a: &App| a.blocks().iter().map(|b| b.0).collect::<Vec<_>>();
    assert_eq!(
        order(&a),
        [NittyId(1), NittyId(2), NittyId(3), NittyId(4)],
        "no saved time: by the last line"
    );
    // As read from the store: opened, or written in before it was opened.
    a.opened = [(NittyId(1), Timestamp::minute(50)), (NittyId(3), Timestamp::minute(30))].into();
    a.layout(40);
    assert_eq!(
        (order(&a), a.last_chat()),
        (vec![NittyId(2), NittyId(3), NittyId(4), NittyId(1)], Some(NittyId(1)))
    );
    // What runs or replies does not move, nor does a line that waited its
    // turn in the background.
    a.chats.get_mut(&NittyId(3)).unwrap().doing = Doing::Asks;
    a.turns
        .insert(NittyId(3), Rc::new(vec![turn(30, "p", "r"), turn(90, "waited", "r")]));
    a.follow = false;
    a.layout(40);
    assert_eq!(
        (order(&a), a.follow),
        (vec![NittyId(2), NittyId(3), NittyId(4), NittyId(1)], false)
    );
    a.touch(NittyId(2));
    a.layout(40);
    assert_eq!(order(&a), [NittyId(3), NittyId(4), NittyId(1), NittyId(2)]);
    assert!(!a.follow, "it is folded: nobody looks there");
    // Any chat of a conversation moves all of it.
    let mut a = one_flow(true, &[], &[]);
    assert_eq!(order(&a), [NittyId(9), NittyId(3)]);
    a.touch(NittyId(9));
    assert_eq!(order(&a), [NittyId(3), NittyId(9)]);
    a.opened.insert(NittyId(2), Timestamp::at("2100-01-01T00:00:00Z"));
    assert_eq!(order(&a), [NittyId(9), NittyId(3)]);
}

#[test]
fn going_to_a_chat_shows_its_end_with_all_it_asks() {
    let mut a = accordion(
        vec![
            (NittyId(1), vec![turn(10, "a", &"x\n".repeat(50))]),
            (NittyId(2), vec![turn(20, "b", &"y\n".repeat(50))]),
        ],
        &[NittyId(2)],
    );
    let chat = a.chats.get_mut(&NittyId(1)).unwrap();
    (chat.doing, chat.auto) = (Doing::Asks, true);
    chat.asks = vec!["! waits for your answer: Tea?\n  1  Tea".into()];
    a.follow = true;
    let mut term = Terminal::new(TestBackend::new(60, 10)).unwrap();
    let mut draw = |a: &mut App| {
        term.draw(|f| a.draw_with_bar(f, f.area())).unwrap();
        let b = term.backend().buffer();
        (0..10)
            .map(|y| {
                (0..59)
                    .map(|x| b[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
    };
    draw(&mut a);
    assert!(
        text(&a)[0].starts_with("! 1 · a") && text(&a)[0].ends_with("waits for your answer · auto-yes"),
        "{:?}",
        text(&a)[0]
    );
    a.go_to(NittyId(1));
    let s = draw(&mut a);
    assert_eq!(s[7..], ["", "! waits for your answer: Tea?", "  1  Tea"], "{s:?}");
    assert_eq!(
        (a.click(9), a.click(3)),
        (Some(NittyId(1)), None),
        "a click on it aims the input"
    );
    assert!(text(&a)[0].contains(" · auto-yes · chat 1 ─"));
    // It stays where the user scrolls to.
    a.scroll(-3);
    let top = a.top;
    draw(&mut a);
    assert_eq!(a.top, top);
}

/// Chats 1, 2, 3 of one conversation, with 9 beside it. 1 was written in
/// before and after 2: its turns stay together.
fn one_flow(accordion: bool, open: &[NittyId], running: &[NittyId]) -> App {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::init(dir.path()).unwrap();
    for parent in [None, Some(1), Some(2)] {
        let n = store.create(parent.map(NittyId), "t", "t").unwrap();
        store
            .start(n.id, Session::on(Harness::Claude, "S".parse().unwrap()))
            .unwrap();
    }
    let turns = vec![
        (NittyId(1), vec![turn(10, "one", "ONE"), turn(30, "one again", "AGAIN")]),
        (NittyId(2), vec![turn(20, "two", "TWO")]),
        (NittyId(3), vec![turn(40, "three", "THREE")]),
        (NittyId(9), vec![turn(25, "other", "OTHER")]),
    ];
    let flows = Flows::new(&store.all().unwrap());
    App {
        accordion,
        open: open.iter().map(|id| flows.of(*id)).collect(),
        flows,
        ..app(turns, running)
    }
}

#[test]
fn a_conversation_is_one_flow_without_a_divider_inside() {
    let mut a = one_flow(true, &[NittyId(1), NittyId(9)], &[]);
    a.layout(44);
    a.height = 40;
    let t = text(&a);
    assert!(
        t[0].starts_with("── 9 · new chat") && t[3].starts_with("── 1 · new chat"),
        "{t:?}"
    );
    assert_eq!(
        t[4..],
        [
            "› one",
            "ONE",
            "› one again",
            "AGAIN",
            "› two",
            "TWO",
            "› three",
            "THREE"
        ]
    );
    // Any of its chats stands for it.
    assert_eq!(
        (
            a.neighbour(Some(NittyId(2)), -1),
            a.neighbour(Some(NittyId(9)), 1),
            a.neighbour(None, -1)
        ),
        (Some(NittyId(9)), Some(NittyId(3)), Some(NittyId(3)))
    );
    let heading = a.rows.iter().rposition(|r| r.kind == Kind::Divider).unwrap() as u16;
    assert_eq!(
        (a.close_button_at(42, heading), a.click(heading)),
        (Some(NittyId(3)), Some(NittyId(3)))
    );
    assert_eq!(a.open, [NittyId(3)].into(), "the other conversation folds");
    a.fold(NittyId(2));
    assert_eq!(
        text(&a).last().unwrap().trim_end(),
        "◆ 3 · three                  waiting for you"
    );
    a.fold_all_but(Some(NittyId(1)));
    assert_eq!(a.open, [NittyId(3)].into());
    a.go_to(NittyId(2));
    assert!(!a.follow && a.to_end == Some(NittyId(2)), "to its part of the flow");
    // The read-only pane has the same flow.
    let mut a = one_flow(false, &[], &[]);
    a.layout(44);
    assert_eq!(a.rows.iter().filter(|r| r.kind == Kind::Divider).count(), 2);
}

#[test]
fn the_parents_text_is_above_each_of_two_siblings() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::init(dir.path()).unwrap();
    for parent in [None, Some(1), Some(1)] {
        let n = store.create(parent.map(NittyId), "t", "t").unwrap();
        store
            .start(n.id, Session::on(Harness::Claude, "S".parse().unwrap()))
            .unwrap();
    }
    let turns = vec![
        (NittyId(1), vec![turn(10, "top", "TOP")]),
        (NittyId(2), vec![turn(20, "left", "LEFT")]),
        (NittyId(3), vec![turn(30, "right", "RIGHT")]),
    ];
    let mut a = App {
        flows: Flows::new(&store.all().unwrap()),
        ..app(turns, &[])
    };
    a.layout(44);
    let block = |end: u32| {
        a.rows
            .iter()
            .filter(|r| r.conv == NittyId(end) && r.kind != Kind::Divider)
            .filter_map(|r| said(&r.line()))
            .collect::<Vec<_>>()
    };
    assert_eq!(block(2), ["› top", "TOP", "› left", "LEFT"]);
    assert_eq!(block(3), ["› top", "TOP", "› right", "RIGHT"]);
    assert!(block(1).is_empty());
}

#[test]
fn a_clicked_conversation_of_several_chats_opens_at_the_bottom() {
    let mut a = one_flow(true, &[NittyId(9)], &[]);
    a.turns
        .insert(NittyId(9), Rc::new(vec![turn(0, "other", &"x\n".repeat(50))]));
    a.layout(44);
    a.height = 6;
    // The folded line has the latest chat's id, as the heading has.
    let at = a.rows.iter().position(|r| r.kind == Kind::Folded).unwrap();
    assert_eq!(a.rows[at].key.0, NittyId(3));
    a.top = at - 1;
    assert_eq!(
        (a.click(1), a.open.clone(), a.follow),
        (Some(NittyId(3)), [NittyId(3)].into(), true)
    );
    assert_eq!(
        (a.rows[0].kind, a.rows[0].key.0, a.last_chat()),
        (Kind::Folded, NittyId(9), Some(NittyId(3)))
    );
}

#[test]
fn an_older_chat_goes_on_in_its_own_place() {
    let mut a = one_flow(true, &[NittyId(1)], &[NittyId(2)]);
    a.layout(44);
    let t = text(&a);
    let at = |t: &[String], s: &str| t.iter().position(|l| l == s).unwrap_or_else(|| panic!("{s}: {t:?}"));
    assert_eq!(at(&t, "● still running"), at(&t, "TWO") + 1);
    a.chats.get_mut(&NittyId(2)).unwrap().asks = vec!["! waits".into()];
    a.chats.get_mut(&NittyId(2)).unwrap().doing = Doing::Asks;
    a.layout(44);
    assert_eq!(at(&text(&a), "! waits"), at(&text(&a), "TWO") + 1);
    a.fold_all_but(None);
    assert!(text(&a).last().unwrap().starts_with("! 3 · three"), "{:?}", text(&a));
}

#[test]
fn a_prompt_is_cut_by_columns() {
    assert_eq!(
        (truncate("a  b\nc", 5), truncate("abcdef", 5), truncate("abc", 0)),
        ("a b c".into(), "abcd…".into(), String::new())
    );
    assert_eq!(truncate("日本語", 5), "日本…");
    assert_eq!(truncate("日本語", 4), "日…");
    let f = folded(NittyId(7), &chat("t", true), &"日本語".repeat(20), 30);
    assert!(f.width() <= 30, "{f}");
}

#[test]
fn the_scroll_bar_is_there_when_needed_and_moves_the_text() {
    let mut a = accordion(vec![(NittyId(1), vec![turn(10, "a", "x")])], &[NittyId(1)]);
    a.follow = true;
    let mut term = Terminal::new(TestBackend::new(20, 10)).unwrap();
    let mut draw = |a: &mut App| {
        term.draw(|f| a.draw_with_bar(f, f.area())).unwrap();
        let b = term.backend().buffer();
        (0..10).map(|y| b[(19, y)].symbol().to_string()).collect::<String>()
    };
    assert_eq!(draw(&mut a), " ".repeat(10));
    assert!(!a.press(19, 3), "no bar, no hold");
    a.turns
        .insert(NittyId(1), Rc::new(vec![turn(10, "a", &"x\n".repeat(195))]));
    a.relayout();
    let rows = a.rows.len();
    assert!(rows > 190);
    assert_eq!(draw(&mut a), "│││││││││█", "follows the end");
    assert!(a.rows.iter().all(|r| r.line().width() <= 19));
    // Elsewhere is not the bar.
    assert!(!a.press(18, 3) && !a.drag(5));
    // A press beside the thumb brings it there; the ends are the ends.
    assert!(a.press(19, 5));
    assert_eq!(draw(&mut a), "│││││█││││");
    assert!(!a.follow);
    assert!(a.drag(0));
    assert_eq!((a.top, draw(&mut a)), (0, "█│││││││││".into()));
    assert!(a.drag(9));
    assert_eq!((a.top, a.follow), (rows - 10, true));
    a.release();
    assert!(!a.drag(2));
    // A press on the thumb does not move the text.
    a.scroll(-50);
    let (top, at) = (a.top, draw(&mut a).chars().position(|c| c == '█').unwrap() as u16);
    assert!(a.press(19, at));
    assert_eq!(a.top, top);
    assert!(a.drag(at - 1) && a.top < top);
}

#[test]
fn a_running_chat_above_the_last_folds_to_a_live_line() {
    let mut a = app(
        vec![
            (NittyId(1), vec![turn(10, "a", "long\nstory")]),
            (NittyId(2), vec![turn(20, "b", "B")]),
        ],
        &[NittyId(1), NittyId(2)],
    );
    a.layout(40);
    assert!(
        text(&a).contains(&"● running: story  click to unfold".to_string()),
        "{:?}",
        text(&a)
    );
    assert!(!text(&a).contains(&"long".to_string()));
    assert!(text(&a).contains(&"B".to_string()), "the last one is shown in full");
    a.height = 20;
    let y = a.rows.iter().position(|r| r.kind == Kind::Live).unwrap();
    assert_eq!(a.click(y as u16), None);
    assert!(text(&a).contains(&"long".to_string()));
    let y = a.rows.iter().position(|r| r.kind == Kind::Divider).unwrap();
    assert_eq!(a.click(y as u16), Some(NittyId(1)));
}

#[test]
fn the_screen_stays_while_reading_and_follows_a_new_turn() {
    let long = |n: usize| "x\n".repeat(n);
    let mut a = app(
        vec![
            (NittyId(1), vec![turn(10, "a", &long(20))]),
            (NittyId(2), vec![turn(20, "b", &long(20))]),
        ],
        &[],
    );
    let mut term = Terminal::new(TestBackend::new(40, 11)).unwrap();
    term.draw(|f| a.draw(f)).unwrap();
    assert_eq!(a.top, a.rows.len() - 10);
    a.go_to(NittyId(1));
    assert_eq!((a.top, a.follow), (0, false));
    a.go_to(NittyId(2));
    term.draw(|f| a.draw(f)).unwrap();
    assert_eq!(a.top, a.rows.len() - 10);
    // Chat 1 grows above: the same line stays at the top.
    a.scroll(-2);
    let (key, line) = (a.rows[a.top].key, a.rows.len() - a.top);
    a.turns.insert(
        NittyId(1),
        Rc::new(vec![Turn {
            entries: vec![Entry::Assistant(long(20)), Entry::Assistant(long(9))],
            ..turn(10, "a", "")
        }]),
    );
    a.layout(40);
    assert_eq!((a.rows[a.top].key, a.rows.len() - a.top, a.follow), (key, line, false));
    // The user writes: to the end.
    a.turns
        .insert(NittyId(1), Rc::new(vec![turn(10, "a", "A"), turn(30, "c", "C")]));
    a.layout(40);
    assert!(a.follow);
}

#[test]
fn many_tool_calls_fold_to_a_count() {
    let tools = |n: usize| Turn {
        at: None,
        prompt: "p".into(),
        entries: (1..=n).map(|i| Entry::Tool(format!("t{i}"))).collect(),
    };
    assert_eq!(body(&tools(3), 40, Steps::Live, Prompt::Own).0.len(), 7);
    let many: Vec<String> = body(&tools(9), 40, Steps::Live, Prompt::Own)
        .0
        .iter()
        .filter_map(said)
        .collect();
    assert_eq!(many, ["› p", "⚙ 9 tool calls, the last one:", "⚙ t9"]);
}

/// A turn that says and does some things before its answer.
fn worked(at: u64, prompt: &str) -> Turn {
    let entries = vec![
        Entry::Assistant("I look first.".into()),
        Entry::Tool("Bash: ls".into()),
        Entry::Tool("Read: a".into()),
        Entry::Assistant("The\nanswer.".into()),
    ];
    Turn {
        at: Some(Timestamp::minute(at)),
        prompt: prompt.into(),
        entries,
    }
}

#[test]
fn the_steps_hide_once_the_answer_is_there() {
    let mut a = accordion(
        vec![(NittyId(1), vec![worked(10, "a"), worked(20, "b")])],
        &[NittyId(1)],
    );
    a.height = 30;
    a.layout(40);
    let whole = ["I look first.", "⚙ Bash: ls", "⚙ Read: a", "The", "answer."];
    assert_eq!(text(&a)[1..5], ["› a", "▸ 3 steps", "The", "answer."]);
    assert_eq!(text(&a)[5..], [&["› b"], &whole[..]].concat(), "still running");
    a.chats.get_mut(&NittyId(1)).unwrap().doing = Doing::Asks;
    a.layout(40);
    assert!(text(&a).contains(&"⚙ Read: a".to_string()));
    a.chats.get_mut(&NittyId(1)).unwrap().doing = Doing::Finished;
    a.layout(40);
    assert_eq!(text(&a)[5..], ["› b", "▸ 3 steps", "The", "answer."]);
    // A click shows them, another hides them again.
    let at = a.rows.iter().position(|r| r.kind == Kind::Steps).unwrap() as u16;
    assert_eq!(a.click(at), None);
    assert_eq!(text(&a)[1..8], [&["› a", "▾ 3 steps"], &whole[..]].concat());
    a.click(at);
    assert_eq!(text(&a)[1..5], ["› a", "▸ 3 steps", "The", "answer."]);
}

#[test]
fn a_task_of_n8s_hides_once_the_chat_works_on_it() {
    let task = "1. one\n2. two\n3. three";
    let whole = ["› 1. one", "› 2. two", "› 3. three"];
    let own = ["› 1. one", "2. two", "3. three"];
    let started = Turn {
        entries: Vec::new(),
        ..turn(10, task, "")
    };
    let mut a = accordion(vec![(NittyId(1), vec![started])], &[NittyId(1)]);
    a.chats.get_mut(&NittyId(1)).unwrap().task = true;
    a.height = 30;
    a.layout(40);
    assert_eq!(text(&a)[1..4], whole, "nothing followed yet");
    // The next line is the user's: it stays whole.
    a.turns
        .insert(NittyId(1), Rc::new(vec![worked(10, task), turn(20, task, "ok")]));
    a.layout(40);
    let folded = "▸ 3 task lines · click to expand";
    assert_eq!(text(&a)[1..5], [folded, "▸ 3 steps", "The", "answer."]);
    assert_eq!(text(&a)[5..8], own);
    let at = a.rows.iter().position(|r| r.kind == Kind::Task).unwrap() as u16;
    a.click(at);
    assert_eq!(
        text(&a)[1..6],
        [&["▾ 3 task lines"], &whole[..], &["▸ 3 steps"]].concat()
    );
    a.click(at);
    assert_eq!(text(&a)[1..3], [folded, "▸ 3 steps"]);
    // A short task, and a prompt of the user's, stay.
    a.turns.insert(NittyId(1), Rc::new(vec![worked(10, "1. one\n2. two")]));
    a.layout(40);
    assert_eq!(text(&a)[1..3], whole[..2]);
    a.turns.insert(NittyId(1), Rc::new(vec![worked(10, task)]));
    a.chats.get_mut(&NittyId(1)).unwrap().task = false;
    a.layout(40);
    assert_eq!(text(&a)[1..4], own);
}

#[test]
fn only_steps_to_an_answer_hide() {
    let (say, tool) = (|s: &str| Entry::Assistant(s.into()), |s: &str| Entry::Tool(s.into()));
    assert_eq!(steps(&[say("a"), tool("t"), tool("interrupted")]), [false; 3]);
    assert_eq!(
        steps(&[say("1. one\n2. two"), tool("t"), say("Recorded.")]),
        [false, true, false]
    );
    assert_eq!(
        steps(&[
            tool("t"),
            say("Yes."),
            tool("n8s asked for the return"),
            tool("t"),
            say("ret")
        ]),
        [true, false, true, true, false]
    );
    assert_eq!(steps(&[]), [false; 0]);
}

#[test]
fn the_answer_being_read_stays_in_place_when_the_steps_hide() {
    let mut t = worked(10, "a");
    t.entries[3] = Entry::Assistant((0..30).map(|i| format!("l{i}\n")).collect());
    let mut a = accordion(vec![(NittyId(1), vec![t])], &[NittyId(1)]);
    a.height = 5;
    a.layout(40);
    a.top = a.rows.iter().position(|r| r.line().to_string() == "l9").unwrap();
    a.chats.get_mut(&NittyId(1)).unwrap().doing = Doing::Finished;
    a.layout(40);
    assert_eq!(a.rows[a.top].line().to_string(), "l9");
}

#[test]
fn a_key_scrolls_or_asks_for_the_main_area() {
    let mut a = app(vec![(NittyId(1), vec![turn(1, "p", &"line\n".repeat(50))])], &[]);
    a.follow = true;
    Terminal::new(TestBackend::new(40, 10))
        .unwrap()
        .draw(|f| a.draw(f))
        .unwrap();
    let end = a.top;
    let mut key = |code, m| (a.key(KeyEvent::new(code, m)), a.top, a.follow);
    let none = KeyModifiers::NONE;
    assert_eq!(key(KeyCode::Up, none), (Action::None, end - 1, false));
    assert_eq!(key(KeyCode::Home, none), (Action::None, 0, false));
    assert_eq!(key(KeyCode::Down, none), (Action::None, 1, false));
    // What is typed is for the main area, but no shortcut is.
    assert_eq!(key(KeyCode::Char('é'), none).0, Action::Type('é'));
    assert_eq!(key(KeyCode::Char('c'), KeyModifiers::CONTROL).0, Action::None);
    assert_eq!(key(KeyCode::Char('m'), KeyModifiers::ALT).0, Action::None);
    assert_eq!(key(KeyCode::Enter, none).0, Action::Main);
    assert_eq!(key(KeyCode::Esc, none), (Action::Main, 1, false));
    assert!(key(KeyCode::End, none).2);
    let mut release = KeyEvent::new(KeyCode::Enter, none);
    release.kind = KeyEventKind::Release;
    assert_eq!(a.key(release), Action::None);
}
