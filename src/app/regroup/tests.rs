use super::*;
use crate::domain::nitty::NITTY;

const CFG: ShiftCfg = ShiftCfg {
    min_words: Some(2),
    same_above: None,
    other_margin: None,
    unlike_below: None,
    regroup_margin: Some(0.1),
    regroup_top_below: Some(0.35),
    join_above: None,
    split_below: None,
    same_above_over_budget: None,
    place_above: Some(0.7),
};

fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::init(dir.path()).unwrap();
    (dir, store)
}

fn id(n: u32) -> NittyId {
    NittyId(n)
}

/// A chat about its first word; under a parent, one that a new subject began.
fn chat(store: &Store, parent: Option<u32>, about: &str) -> NittyId {
    let seed = match parent {
        Some(p) => format!("New subject, from nitty {p} \"x\".\nParent: /p\n\n{about} line here"),
        None => String::new(),
    };
    store
        .create(parent.map(NittyId), &format!("{about} chat"), &seed)
        .unwrap()
        .id
}

/// Texts are as alike as their first words are said to be, else 0.4.
fn scores(pairs: &'static [(&str, &str, f32)]) -> impl Fn(&str, &[String]) -> Alike {
    let first = |t: &str| t.split(' ').next().unwrap_or_default().to_string();
    move |line, texts| {
        let a = first(line);
        let one = |t: &String| {
            let b = first(t);
            let said = pairs.iter().find(|p| (p.0, p.1) == (&a, &b) || (p.1, p.0) == (&a, &b));
            Some(said.map_or(0.4, |p| p.2))
        };
        Alike::Scores(texts.iter().map(one).collect())
    }
}

fn free() -> Option<BTreeSet<NittyId>> {
    Some(BTreeSet::new())
}

fn run(store: &Store, pairs: &'static [(&str, &str, f32)]) -> Came {
    check_by(store, &CFG, &scores(pairs), &free).unwrap()
}

fn parent(store: &Store, n: u32) -> Option<NittyId> {
    store.get(id(n)).unwrap().parent()
}

fn moved(ids: &[u32]) -> Came {
    Came::Moved(ids.iter().copied().map(NittyId).collect())
}

/// 1 and 2 at the top, 3 under 1, though it is like 2.
fn misplaced() -> (tempfile::TempDir, Store) {
    let (d, s) = store();
    chat(&s, None, "rust");
    chat(&s, None, "pasta");
    chat(&s, Some(1), "sauce");
    (d, s)
}

const SAUCE: &[(&str, &str, f32)] = &[("sauce", "pasta", 0.8)];

#[test]
fn a_clearly_better_place_is_taken_once() {
    let (_d, s) = misplaced();
    assert_eq!(run(&s, SAUCE), moved(&[3]));
    assert_eq!(parent(&s, 3), Some(id(2)));
    assert_eq!(run(&s, SAUCE), Came::Settled);
    let never = |_: &str, _: &[String]| -> Alike { panic!("nothing changed, nothing is asked") };
    assert_eq!(check_by(&s, &CFG, &never, &free).unwrap(), Came::Settled);
    // It is not taken for a choice of the user, neither here nor in its cases.
    assert!(!by_hand(&s.get(id(3)).unwrap()));
}

#[test]
fn a_near_tie_does_not_move() {
    let (_d, s) = misplaced();
    let near = &[("sauce", "pasta", 0.8), ("sauce", "rust", 0.71)];
    assert_eq!(run(&s, near), Came::Settled);
    assert_eq!(parent(&s, 3), Some(id(1)));
    // Better by far, but not alike enough.
    let (_d, s) = misplaced();
    assert_eq!(run(&s, &[("sauce", "pasta", 0.69)]), Came::Settled);
}

#[test]
fn a_change_of_any_kind_has_the_places_checked_again() {
    let (_d, s) = misplaced();
    assert_eq!(run(&s, &[]), Came::Settled);
    assert_eq!(run(&s, SAUCE), Came::Settled, "nothing changed");
    // The bars.
    let lower = ShiftCfg {
        place_above: Some(0.6),
        ..CFG
    };
    assert_eq!(check_by(&s, &lower, &scores(SAUCE), &free).unwrap(), moved(&[3]));

    // A new chat is a better home for one that was there.
    let (_d, s) = misplaced();
    assert_eq!(run(&s, &[]), Came::Settled);
    chat(&s, None, "tomato");
    // Else it goes under the other one.
    pin(&s, id(4)).unwrap();
    assert_eq!(run(&s, &[("sauce", "tomato", 0.85)]), moved(&[3]));
    assert_eq!(parent(&s, 3), Some(id(4)));
}

#[test]
fn a_new_line_or_another_place_makes_another_print() {
    let (_d, s) = misplaced();
    let chats = Chats::read(&s).unwrap();
    let before = print(&chats, &CFG);
    assert_eq!(before, print(&Chats::read(&s).unwrap(), &CFG));
    let said = Chats::new(
        chats
            .iter()
            .map(|c| Chat {
                id: c.id,
                before: c.before.clone(),
                level: c.level,
                title: c.title.clone(),
                prompts: vec!["a new line".into()],
                subjects: Vec::new(),
            })
            .collect(),
    );
    assert_ne!(before, print(&said, &CFG));
    moves::move_to(&s, id(3), None).unwrap();
    assert_ne!(before, print(&Chats::read(&s).unwrap(), &CFG));
}

#[test]
fn a_chat_placed_by_hand_stays() {
    let (_d, s) = misplaced();
    moves::move_to(&s, id(3), None).unwrap();
    moves::move_to(&s, id(3), Some(id(1))).unwrap();
    assert_eq!(run(&s, SAUCE), Came::Settled);
    assert_eq!(parent(&s, 3), Some(id(1)));

    // In a topic: only the pin tells.
    let (_d, s) = store();
    chat(&s, None, "pasta");
    chat(&s, None, "sauce");
    pin(&s, id(2)).unwrap();
    assert_eq!(run(&s, SAUCE), Came::Settled);
    // Nor does the older one go under it instead.
    assert_eq!((parent(&s, 1), parent(&s, 2)), (None, None));
}

#[test]
fn a_build_and_a_continuation_stay() {
    let (_d, s) = store();
    chat(&s, None, "rust");
    chat(&s, None, "pasta");
    let seed = "New subject, from nitty 1 \"x\".\nParent: /p\n\nsauce line here";
    s.create_kind(Some(id(1)), "sauce chat", seed, None, Kind::Task)
        .unwrap();
    s.create(Some(id(1)), "sauce more", "Continues nitty 1 \"rust chat\".")
        .unwrap();
    assert_eq!(run(&s, SAUCE), Came::Settled);
    assert_eq!((parent(&s, 3), parent(&s, 4)), (Some(id(1)), Some(id(1))));
}

#[test]
fn the_chat_in_use_waits_until_it_is_free() {
    let (_d, s) = misplaced();
    let shown = || Some(BTreeSet::from([id(3)]));
    assert_eq!(check_by(&s, &CFG, &scores(SAUCE), &shown).unwrap(), Came::Settled);
    assert_eq!(parent(&s, 3), Some(id(1)));
    // Not recorded as checked: it moves once the user has left it.
    assert_eq!(run(&s, SAUCE), moved(&[3]));
}

#[test]
fn nothing_moves_while_the_user_is_at_work_or_without_scores() {
    let (_d, s) = misplaced();
    assert_eq!(check_by(&s, &CFG, &scores(SAUCE), &|| None).unwrap(), Came::Later);
    let ask = |score: Score| check_by(&s, &CFG, score, &free).unwrap();
    assert_eq!(ask(&|_, _| Alike::Later), Came::Later);
    assert_eq!(ask(&|_, t| Alike::Scores(vec![None; t.len()])), Came::Later);
    // What `N8S_SIMILARITY=off` answers.
    assert_eq!(ask(&|_, _| Alike::Never), Came::NoModel);
    assert_eq!(parent(&s, 3), Some(id(1)));
    // With a model after all, it is asked again.
    assert_eq!(run(&s, SAUCE), moved(&[3]));
}

#[test]
fn two_windows_do_not_move_at_once() {
    let (_d, s) = misplaced();
    let lock = open_lock(&s).unwrap();
    lock.lock().unwrap();
    assert_eq!(run(&s, SAUCE), Came::Later);
    assert_eq!(parent(&s, 3), Some(id(1)));
    drop(lock);
    assert_eq!(run(&s, SAUCE), moved(&[3]));
}

#[test]
fn an_undone_move_is_not_made_again() {
    let (_d, s) = misplaced();
    run(&s, SAUCE);
    assert_eq!(undo(&s).unwrap(), [id(3)]);
    assert_eq!(parent(&s, 3), Some(id(1)));
    // Read again from the disk each time: a restart changes nothing.
    chat(&s, None, "other");
    assert_eq!(run(&s, SAUCE), Came::Settled);
    assert_eq!(parent(&s, 3), Some(id(1)));
    assert_eq!(undo(&s).unwrap(), [], "once");
}

#[test]
fn after_an_undo_the_other_chat_does_not_go_under_it_instead() {
    let (_d, s) = store();
    chat(&s, None, "rust");
    chat(&s, None, "pasta");
    chat(&s, Some(1), "sauce");
    chat(&s, Some(2), "basil");
    let pairs = &[("sauce", "basil", 0.9)];
    assert_eq!(run(&s, pairs), moved(&[4]));
    assert_eq!(undo(&s).unwrap(), [id(4)]);
    assert_eq!(run(&s, pairs), Came::Settled);
    assert_eq!((parent(&s, 3), parent(&s, 4)), (Some(id(1)), Some(id(2))));
}

#[test]
fn undo_leaves_what_the_user_moved_since() {
    let (_d, s) = misplaced();
    run(&s, SAUCE);
    moves::move_to(&s, id(3), None).unwrap();
    assert_eq!(undo(&s).unwrap(), []);
    assert_eq!(parent(&s, 3), None);
}

/// Each topic's number and chats.
fn topics(s: &Store) -> Vec<(String, Vec<u32>)> {
    let t = Topics::load(s).unwrap();
    t.list
        .iter()
        .map(|t| (t.id.to_string(), t.nitties.iter().map(|n| n.0).collect()))
        .collect()
}

fn list(s: &Store, lists: &[(u32, &[u32])]) {
    let mut t = Topics::default();
    for (n, chats) in lists {
        for (at, c) in chats.iter().enumerate() {
            t.put_back(id(*c), &Id::Local(*n), Some(format!("topic {n}")), at, false);
        }
    }
    t.save(s).unwrap();
}

#[test]
fn undo_puts_a_top_level_chat_back_in_its_topic() {
    let (_d, s) = store();
    for about in ["pasta", "rust", "sauce", "wine"] {
        chat(&s, None, about);
    }
    // Between two others.
    list(&s, &[(1, &[1]), (2, &[2, 3, 4])]);
    let before = topics(&s);
    assert_eq!(run(&s, &[("sauce", "pasta", 0.85)]), moved(&[3]));
    assert_eq!(topics(&s)[1].1, [2, 4]);
    undo(&s).unwrap();
    assert_eq!(topics(&s), before);

    // Its topic went away with it, and comes back with its title.
    let (_d, s) = store();
    chat(&s, None, "pasta");
    chat(&s, None, "sauce");
    list(&s, &[(1, &[1]), (2, &[2])]);
    let before = topics(&s);
    assert_eq!(run(&s, &[("sauce", "pasta", 0.85)]), moved(&[2]));
    assert_eq!(topics(&s).len(), 1);
    undo(&s).unwrap();
    assert_eq!(topics(&s), before);
    let t = Topics::load(&s).unwrap();
    assert_eq!(t.of(id(2)).unwrap().title.as_deref(), Some("topic 2"));

    // Another topic has its number by now.
    let (_d, s) = store();
    chat(&s, None, "pasta");
    chat(&s, None, "sauce");
    list(&s, &[(1, &[1]), (2, &[2])]);
    run(&s, &[("sauce", "pasta", 0.85)]);
    chat(&s, None, "garden");
    list(&s, &[(1, &[1]), (2, &[3])]);
    undo(&s).unwrap();
    let after: Vec<Vec<u32>> = topics(&s).into_iter().map(|t| t.1).collect();
    assert_eq!(after, [vec![1], vec![3], vec![2]]);
}

#[test]
fn a_chat_never_goes_under_its_own_replies_and_takes_them_along() {
    let (_d, s) = store();
    chat(&s, None, "rust");
    chat(&s, None, "pasta");
    chat(&s, Some(1), "sauce");
    chat(&s, Some(3), "basil");
    // Its own reply is the most alike, and does not count.
    let pairs = &[
        ("sauce", "basil", 0.99),
        ("sauce", "pasta", 0.85),
        ("basil", "sauce", 0.99),
    ];
    assert_eq!(run(&s, pairs), moved(&[3]));
    assert_eq!(s.get(id(4)).unwrap().ancestors, [id(2), id(3)]);
}

#[test]
fn of_two_alike_chats_the_newer_goes_under_the_older() {
    let (_d, s) = store();
    chat(&s, None, "pasta");
    chat(&s, None, "sauce");
    let pairs = &[("sauce", "pasta", 0.9)];
    assert_eq!(run(&s, pairs), moved(&[2]));
    assert_eq!(run(&s, pairs), Came::Settled);
    assert_eq!((parent(&s, 1), parent(&s, 2)), (None, Some(id(1))));
}

#[test]
fn one_like_nothing_comes_to_the_top_and_moves_come_to_an_end() {
    let (_d, s) = misplaced();
    assert_eq!(run(&s, &[("sauce", "rust", 0.1)]), moved(&[3]));
    assert_eq!(parent(&s, 3), None);
    // The parent it left does not get it back, whatever the scores say now.
    assert_eq!(
        run(&s, &[("sauce", "rust", 0.95), ("rust", "pasta", 0.1)]),
        Came::Settled
    );
    assert_eq!(parent(&s, 3), None);
}

#[test]
fn a_moved_chat_is_told_only_what_changes_from_then_on() {
    let (_d, s) = misplaced();
    let at = |name: &str| {
        let dir = s.root.join(name);
        fs::create_dir_all(dir.parent().unwrap()).unwrap();
        dir
    };
    fs::write(at("AGENTS.md"), "one\n").unwrap();
    fs::write(at("nanonities/topics/food/AGENTS.md"), "# Food\nsalt\n").unwrap();
    list(&s, &[(1, &[1]), (2, &[2])]);
    let mut t = Topics::load(&s).unwrap();
    t.move_to(id(2), Some(Id::shared("food").unwrap())).unwrap();
    t.save(&s).unwrap();
    notice::snapshot(&s, &s.get(id(3)).unwrap()).unwrap();
    // Changed before the move, and not told yet: the move does not hide it.
    fs::write(at("AGENTS.md"), "one\ntwo\n").unwrap();
    assert_eq!(run(&s, SAUCE), moved(&[3]));
    let n = s.get(id(3)).unwrap();
    let note = notice::take(&s, &n).unwrap().unwrap();
    assert!(note.contains("+two") && !note.contains("salt"), "{note}");
    fs::write(at("nanonities/topics/food/AGENTS.md"), "# Food\nsalt\npepper\n").unwrap();
    assert!(notice::take(&s, &n).unwrap().unwrap().contains("+pepper"));
    assert!(n.file(NITTY).exists());
}

/// 4 was placed under 1, where it was typed, before its scores were there.
fn late() -> (tempfile::TempDir, Store) {
    let (d, s) = misplaced();
    let n = s.get(chat(&s, Some(1), "tomato")).unwrap();
    let home = vec!["rust chat".into(), "a reply".into()];
    Late::new("tomato line here", id(1), home, Some(id(1)))
        .keep(&n)
        .unwrap();
    (d, s)
}

#[test]
fn a_late_score_has_the_place_checked_again() {
    // Unlike the chat it was typed in, and not enough like another: a new line
    // goes to the top. Regrouping alone would leave it.
    let (_d, s) = late();
    assert_eq!(check_by(&s, &CFG, &|_, _| Alike::Later, &free).unwrap(), Came::Later);
    assert_eq!(parent(&s, 4), Some(id(1)));
    let like = &[("tomato", "pasta", 0.68), ("tomato", "rust", 0.5)];
    let shown = || Some(BTreeSet::from([id(4)]));
    assert_eq!(check_by(&s, &CFG, &scores(like), &shown).unwrap(), Came::Settled);
    assert_eq!(run(&s, like), moved(&[4]), "once the user has left it");
    assert_eq!(parent(&s, 4), None);
    assert_eq!(Late::of(&s.get(id(4)).unwrap()), None);
    assert_eq!(undo(&s).unwrap(), [id(4)]);
    assert_eq!(run(&s, like), Came::Settled, "put back, it stays");

    // Like the reply it was typed after.
    let (_d, s) = late();
    let like = &[
        ("tomato", "pasta", 0.68),
        ("tomato", "rust", 0.5),
        ("tomato", "a", 0.67),
    ];
    assert_eq!(run(&s, like), Came::Settled);
    assert_eq!(parent(&s, 4), Some(id(1)));
    assert_eq!(Late::of(&s.get(id(4)).unwrap()), None);
}

#[test]
fn a_late_score_does_not_move_what_the_user_placed() {
    let (_d, s) = late();
    moves::move_to(&s, id(4), Some(id(3))).unwrap();
    let like = &[("tomato", "pasta", 0.9), ("tomato", "rust", 0.3)];
    assert_eq!(run(&s, like), Came::Settled);
    assert_eq!(parent(&s, 4), Some(id(3)));
}
