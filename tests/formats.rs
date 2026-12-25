//! `nitty.md` as it is on disk: files written by earlier versions still load,
//! and what is written back is byte for byte the same format.

use nanonities::domain::nitty::Nitty;
use nanonities::domain::nitty::NittyId;
use nanonities::store::Store;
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
