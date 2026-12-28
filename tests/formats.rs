//! `nitty.md`, and the files of a subject shift and of the relay, as they are
//! on disk: files written by earlier versions still load, and what is written
//! back is byte for byte the same format.

use nanonities::app::{relay, shift};
use nanonities::domain::nitty::Nitty;
use nanonities::domain::nitty::NittyId;
use nanonities::domain::shift::HoldReason;
use nanonities::store::{Store, held};
use std::fs;
use std::path::Path;

/// What a file says, without the types the code gives it.
#[derive(Debug, PartialEq)]
struct Seen {
    title: String,
    state: &'static str,
    created: String,
    kind: String,
    harness: Option<String>,
    llm: Option<String>,
    session: Option<String>,
    from: Option<NittyId>,
    seed: String,
}

fn seen(n: &Nitty) -> Seen {
    Seen {
        title: n.title.clone(),
        state: n.state().name(),
        created: n.created.to_string(),
        kind: n.kind.to_string(),
        harness: n.harness().map(|h| h.to_string()),
        llm: n.llm().map(String::from),
        session: n.session().map(|s| s.id.to_string()),
        from: n.from,
        seed: n.seed.clone(),
    }
}

fn load(store: &Store, id: NittyId) -> Seen {
    seen(&store.get(id).unwrap())
}

fn close(store: &Store, id: NittyId) {
    store.close(id).unwrap();
}

fn reopen(store: &Store, id: NittyId) {
    store.reopen(id).unwrap();
}

const PROPOSED: &str = "\
+++
title = 'A \"quoted\" title'
state = \"proposed\"
created = \"2026-12-21T09:08:07Z\"
+++

Start here.

+++

Two parts.
";

const PINNED: &str = "\
+++
title = \"Pinned by hand\"
state = \"proposed\"
created = \"2026-12-21T09:08:07Z\"
kind = \"docs\"
harness = \"claude\"
llm = \"anthropic/claude-opus-5-6\"
from = 1
+++

x
";

const OPEN: &str = "\
+++
title = \"open\"
state = \"open\"
created = \"2026-12-24T23:59:59Z\"
harness = \"pi\"
session = \"5a0cf7a5-3d8e-4c43-9f0c-1b6a7d2f8e11\"
+++

the seed
";

const CLOSED: &str = "\
+++
title = \"closed\"
state = \"closed\"
created = \"2026-12-24T00:00:00Z\"
kind = \"task\"
harness = \"claude\"
llm = \"anthropic/claude-opus-5-6\"
session = \"S\"
from = 2
+++

the seed
";

/// `apart` was written by earlier versions, and a talk may name its kind.
const OLD: &str = "\
+++
title = \"old\"
state = \"closed\"
created = \"2026-12-23T10:00:00Z\"
kind = \"talk\"
harness = \"claude\"
session = \"S\"
from = 3
apart = true
+++

the seed
";

fn put(root: &Path, place: &str, text: &str) {
    let dir = root.join(".nanonities/nitties").join(place);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("nitty.md"), text).unwrap();
}

fn samples() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::init(dir.path()).unwrap();
    for (place, text) in [
        ("1", PROPOSED),
        ("1/2", PINNED),
        ("3", OPEN),
        ("3/4", CLOSED),
        ("5", OLD),
    ] {
        put(dir.path(), place, text);
    }
    (dir, store)
}

fn on_disk(store: &Store, id: NittyId) -> String {
    fs::read_to_string(store.get(id).unwrap().dir.join("nitty.md")).unwrap()
}

#[test]
fn files_of_every_state_load() {
    let (_dir, store) = samples();
    let some = |s: &str| Some(s.to_string());
    let all: Vec<Seen> = store.all().unwrap().iter().map(seen).collect();
    let expected = [
        Seen {
            title: "A \"quoted\" title".into(),
            state: "proposed",
            created: "2026-12-21T09:08:07Z".into(),
            kind: "talk".into(),
            harness: None,
            llm: None,
            session: None,
            from: None,
            seed: "Start here.\n\n+++\n\nTwo parts.".into(),
        },
        Seen {
            title: "Pinned by hand".into(),
            state: "proposed",
            created: "2026-12-21T09:08:07Z".into(),
            kind: "docs".into(),
            harness: some("claude"),
            llm: some("anthropic/claude-opus-5-6"),
            session: None,
            from: Some(NittyId(1)),
            seed: "x".into(),
        },
        Seen {
            title: "open".into(),
            state: "open",
            created: "2026-12-24T23:59:59Z".into(),
            kind: "talk".into(),
            harness: some("pi"),
            llm: None,
            session: some("5a0cf7a5-3d8e-4c43-9f0c-1b6a7d2f8e11"),
            from: None,
            seed: "the seed".into(),
        },
        Seen {
            title: "closed".into(),
            state: "closed",
            created: "2026-12-24T00:00:00Z".into(),
            kind: "task".into(),
            harness: some("claude"),
            llm: some("anthropic/claude-opus-5-6"),
            session: some("S"),
            from: Some(NittyId(2)),
            seed: "the seed".into(),
        },
        Seen {
            title: "old".into(),
            state: "closed",
            created: "2026-12-23T10:00:00Z".into(),
            kind: "talk".into(),
            harness: some("claude"),
            llm: None,
            session: some("S"),
            from: Some(NittyId(3)),
            seed: "the seed".into(),
        },
    ];
    assert_eq!(all, expected);
}

#[test]
fn a_file_saved_again_is_the_same_file() {
    let (_dir, store) = samples();
    for (id, text) in [(1, PROPOSED), (2, PINNED), (3, OPEN), (4, CLOSED)] {
        store.save(&store.get(NittyId(id)).unwrap()).unwrap();
        assert_eq!(on_disk(&store, NittyId(id)), text);
    }
}

#[test]
fn closing_and_reopening_change_only_the_state() {
    let (_dir, store) = samples();
    close(&store, NittyId(3));
    assert_eq!(
        on_disk(&store, NittyId(3)),
        OPEN.replace("state = \"open\"", "state = \"closed\"")
    );
    reopen(&store, NittyId(4));
    assert_eq!(
        on_disk(&store, NittyId(4)),
        CLOSED.replace("state = \"closed\"", "state = \"open\"")
    );
}

#[test]
fn an_old_file_still_loads_after_it_was_written_again() {
    let (_dir, store) = samples();
    let before = load(&store, NittyId(5));
    reopen(&store, NittyId(5));
    close(&store, NittyId(5));
    assert_eq!(load(&store, NittyId(5)), before);
}

/// Only a hand edit makes one of these: it is refused, and the error says
/// which file and what is wrong.
#[test]
fn an_impossible_file_is_refused_by_name() {
    for (from, to, why) in [
        ("session = \"S\"\n", "", "state `closed` needs `session`"),
        ("harness = \"claude\"\n", "", "state `closed` needs `harness`"),
        (
            "\"closed\"\ncreated",
            "\"proposed\"\ncreated",
            "state `proposed` cannot have a `session`",
        ),
        ("session = \"S\"", "session = \"\"", "a session id cannot be empty"),
        ("\"claude\"", "\"vim\"", "unknown harness `vim`"),
        ("\"task\"", "\"../out\"", "`../out` cannot be a kind"),
        ("2026-12-24T", "2026-02-30T", "`2026-02-30T00:00:00Z` is not a time"),
        ("from = 2", "form = 2", "form"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        assert!(CLOSED.contains(from), "{from}");
        put(dir.path(), "7", &CLOSED.replacen(from, to, 1));
        let error = format!("{:#}", store.all().unwrap_err());
        assert!(error.contains("nitties/7/nitty.md") && error.contains(why), "{error}");
    }
}

/// An open chat, for the files next to its `nitty.md`.
fn open_chat() -> (tempfile::TempDir, Store, Nitty) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::init(dir.path()).unwrap();
    put(dir.path(), "3", OPEN);
    let n = store.get(NittyId(3)).unwrap();
    (dir, store, n)
}

fn read(n: &Nitty, name: &str) -> Option<String> {
    fs::read_to_string(n.dir.join(name)).ok()
}

/// The lines that have waited long enough: each, and whether it is over budget.
fn due(store: &Store) -> Vec<(String, bool)> {
    let due = shift::due(store).unwrap().into_iter();
    due.map(|id| {
        let offer = held::offer(&store.get(id).unwrap()).unwrap().unwrap();
        (offer.line, offer.reason == HoldReason::Budget)
    })
    .collect()
}

#[test]
fn a_held_line_is_written_under_its_time_and_its_cut() {
    let (_dir, store, n) = open_chat();
    let line = "one\n\ntwo\n";
    let head = || {
        let text = read(&n, "shift").unwrap();
        let (head, rest) = text.split_once('\n').unwrap();
        assert_eq!(rest, line);
        let at = head.split(' ').next().unwrap();
        assert!(at.len() == 13 && at.parse::<u64>().is_ok(), "{at}");
        head[at.len()..].to_string()
    };
    shift::offer(&store, n.id, line).unwrap();
    assert_eq!(head(), "");
    shift::offer_budget(&store, n.id, line).unwrap();
    assert_eq!(head(), " budget");
    fs::write(n.dir.join("shift-pass"), "").unwrap();
    shift::offer_split(&store, n.id, line, &"0,2|1|3".parse().unwrap()).unwrap();
    assert_eq!(head(), " split 0,2|1|3");
    assert_eq!(read(&n, "shift-pass"), None, "a new line is not let through");
}

#[test]
fn a_held_line_loads() {
    let (_dir, store, n) = open_chat();
    for (text, line, budget) in [
        ("1766570000000\na trip\n\nto Rome", "a trip\n\nto Rome", false),
        ("1766570000000 budget\ngo on", "go on", true),
        ("1766570000000 split 0|1\nx\n\ny\n", "x\n\ny\n", false),
        ("1766570000000 late\ngo on", "go on", false),
        ("1766570000000 split |0|1\nx\n\ny", "x\n\ny", false),
    ] {
        fs::write(n.dir.join("shift"), text).unwrap();
        assert_eq!(due(&store), [(line.to_string(), budget)], "{text}");
        assert_eq!(shift::waiting_ids(&store).unwrap(), [(n.id, budget)], "{text}");
    }
    // Read while it is being written.
    fs::write(n.dir.join("shift"), "").unwrap();
    assert_eq!(due(&store), []);
    assert!(shift::waiting(&store, n.id));
}

#[test]
fn a_line_that_waits_for_a_handoff_is_a_file_of_its_own() {
    let (_dir, store, n) = open_chat();
    fs::write(n.dir.join("handoff-wait"), "go on\n").unwrap();
    assert!(shift::waiting(&store, n.id));
    assert_eq!(shift::waiting_ids(&store).unwrap(), [(n.id, true)]);
    assert_eq!(due(&store), []);
    assert_eq!(shift::handoffs_ready(&store).unwrap(), []);
    fs::write(n.dir.join("handoff.md"), "").unwrap();
    assert_eq!(shift::handoffs_ready(&store).unwrap(), []);
    fs::write(n.dir.join("handoff.md"), "done").unwrap();
    assert_eq!(shift::handoffs_ready(&store).unwrap(), [n.id]);
}

/// Each word: the one it becomes when the user's next line goes through,
/// whether tools are refused, and whether the work may go on in a child.
#[test]
fn the_words_of_the_relay() {
    let (_dir, store, n) = open_chat();
    fs::write(n.dir.join("handoff.md"), "Half.\n\n## Next\n\nThe tests.").unwrap();
    let tool = r#"{"tool_name":"Read","tool_input":{"file_path":"/x"}}"#;
    for (word, next, refuses, goes_on) in [
        (None, None, false, false),
        (Some("asked"), None, false, true),
        (Some("stopped"), None, true, true),
        (Some("stay"), Some("stays"), false, false),
        (Some("stays"), None, false, false),
        // Read while it is being written, or not a word of ours.
        (Some(""), None, false, false),
        (Some("later"), None, false, false),
    ] {
        let file = n.dir.join("relay");
        match word {
            Some(w) => fs::write(&file, w).unwrap(),
            None => assert!(!file.exists()),
        }
        fs::write(n.dir.join("waiting"), "").unwrap();
        assert_eq!(relay::before_tool(&n.dir, tool).is_some(), refuses, "{word:?}");
        assert_eq!(relay::is_ready(&n), goes_on, "{word:?}");
        held::through(&store, n.id, "[nanonities] a prompt of n8s").unwrap();
        assert_eq!(read(&n, "relay").as_deref(), word, "not the user's line");
        held::through(&store, n.id, "go on").unwrap();
        assert_eq!(read(&n, "relay").as_deref(), next, "{word:?}");
        let _ = fs::remove_file(&file);
    }
}
