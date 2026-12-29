//! The files of a project's nitties, under `<root>/.nanonities/`: reading,
//! writing and creating them. What each file is: `nitty.rs`.

pub mod cases;
pub mod config_file;
pub mod embedding;
mod error;
pub mod flow;
pub mod held;
pub mod left_hidden;
pub mod note;
pub mod notice;
pub mod oversize;
pub mod record;
pub mod selected;
pub mod topics;

use crate::domain::clock;
use crate::domain::clock::Timestamp;
use crate::domain::kind::{Kind, file};
use crate::domain::nitty::NittyId;
use crate::domain::nitty::{
    BORN, DIR, LOG, Lifecycle, NITTY, Nitty, OPENED, Proposal, RETURN, Session, SessionId, WROTE,
};
use crate::store::error::OnFile;
pub use crate::store::error::{Error, Result};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The nitties of one project, under `<root>/.nanonities/`.
pub struct Store {
    pub root: PathBuf,
}

impl Store {
    /// The nearest folder at or above `start` that holds `.nanonities/`.
    pub fn find(start: &Path) -> Result<Store> {
        for dir in start.ancestors() {
            if dir.join(DIR).is_dir() {
                return Ok(Store {
                    root: dir.to_path_buf(),
                });
            }
        }
        Err(Error::NoProject)
    }

    /// Creates `.nanonities/` at `root`; it ignores itself in git.
    pub fn init(root: &Path) -> Result<Store> {
        let store = Store {
            root: root.to_path_buf(),
        };
        let dir = store.nitties_dir();
        fs::create_dir_all(&dir).on("creating", &dir)?;
        write_if_missing(&store.dir().join(".gitignore"), "*\n")?;
        write_if_missing(&store.config_path(), PROJECT_CONFIG)?;
        Ok(store)
    }

    pub fn dir(&self) -> PathBuf {
        self.root.join(DIR)
    }

    /// Held while ids are given or the groups are read and changed.
    pub(crate) fn lock(&self) -> Result<fs::File> {
        let path = self.dir().join("lock");
        let lock = fs::File::create(&path).on("writing", &path)?;
        lock.lock().on("locking", &path)?;
        Ok(lock)
    }

    pub fn nitties_dir(&self) -> PathBuf {
        self.dir().join("nitties")
    }

    pub fn config_path(&self) -> PathBuf {
        self.dir().join("config.toml")
    }

    /// Every nitty, by id.
    pub fn all(&self) -> Result<Vec<Nitty>> {
        let mut out = Vec::new();
        walk(&self.nitties_dir(), &[], &mut out)?;
        out.sort_by_key(|n| n.id);
        Ok(out)
    }

    /// What search reads: every nitty's title, seed and return. What was said
    /// is added by `app::conversation::docs_with_said`.
    pub fn docs(&self) -> Result<Vec<crate::domain::search::Doc>> {
        let doc = |n: Nitty| {
            // A return that cannot be read hides only itself.
            let ret = n.read_return().ok().flatten().unwrap_or_default();
            crate::domain::search::Doc::new(n.id, &n.title, &n.seed, &ret)
        };
        Ok(self.all()?.into_iter().map(doc).collect())
    }

    pub fn get(&self, id: NittyId) -> Result<Nitty> {
        self.all()?.into_iter().find(|n| n.id == id).ok_or(Error::NoNitty(id))
    }

    /// The user wrote in the nitty: now.
    pub fn wrote(&self, n: &Nitty) -> Result<()> {
        fs::write(n.file(WROTE), clock::millis().to_string()).on("writing in", &n.dir)
    }

    /// The user opened the chat, or writes in it: now.
    pub fn opened(&self, id: NittyId) -> Result<()> {
        let n = self.get(id)?;
        fs::write(n.file(OPENED), clock::millis().to_string()).on("writing in", &n.dir)
    }

    pub fn save(&self, n: &Nitty) -> Result<()> {
        let path = n.file(NITTY);
        replace(&path, &record::render(n)?)
    }

    /// A new nitty in state `proposed`: a top chat without a parent, else a
    /// child of `parent`, at any depth.
    pub fn create(&self, parent: Option<NittyId>, title: &str, seed: &str) -> Result<Nitty> {
        self.create_kind(parent, title, seed, None, Kind::Talk)
    }

    /// The same, of any kind, and of a chat that came out of chat `from`.
    /// `create.rs` writes down what was said in that one.
    pub fn create_kind(
        &self,
        parent: Option<NittyId>,
        title: &str,
        seed: &str,
        from: Option<NittyId>,
        kind: Kind,
    ) -> Result<Nitty> {
        // Ids are unique across the whole tree, so creation is serialised.
        let lock = self.lock()?;
        let (ancestors, base) = match parent {
            None => (Vec::new(), self.nitties_dir()),
            Some(p) => {
                let p = self.get(p)?;
                let mut a = p.ancestors.clone();
                a.push(p.id);
                (a, p.dir)
            }
        };
        let id = NittyId(self.all()?.iter().map(|n| n.id.0).max().unwrap_or(0) + 1);
        let dir = base.join(id.to_string());
        fs::create_dir(&dir).on("creating", &dir)?;
        let seed = if seed.trim().is_empty() { title } else { seed };
        let n = Nitty {
            id,
            ancestors,
            title: title.trim().to_string(),
            created: Timestamp::now().whole_second(),
            kind,
            from,
            lifecycle: Lifecycle::Proposed(Proposal::default()),
            seed: seed.trim().to_string(),
            dir,
        };
        let born = n.file(BORN);
        fs::write(&born, clock::millis().to_string()).on("writing", &born)?;
        self.save(&n)?;
        log(&n, "created", Some(&n.seed))?;
        drop(lock);
        // `created` is in whole seconds: too coarse to order the chats by.
        self.wrote(&n)?;
        Ok(n)
    }

    /// A proposal gets its session: `proposed` becomes `open`.
    pub fn start(&self, id: NittyId, session: Session) -> Result<Nitty> {
        let event = format!("opened: {}, session {}", session.harness, session.id);
        let n = self.get(id)?.start(session)?;
        self.save(&n)?;
        log(&n, &event, None)?;
        Ok(n)
    }

    /// The id its harness gave the session, in place of the one it had.
    pub fn renamed_session(&self, id: NittyId, session: SessionId) -> Result<Nitty> {
        let mut n = self.get(id)?;
        let event = format!("session {session}");
        if let Lifecycle::Open(s) | Lifecycle::Closed(s) = &mut n.lifecycle {
            s.id = session;
        }
        self.save(&n)?;
        log(&n, &event, None)?;
        Ok(n)
    }

    /// Closes a nitty, with its return if there is one.
    /// The return is copied into the log; `return.md` stays while closed.
    pub fn close(&self, id: NittyId) -> Result<Nitty> {
        let n = self.get(id)?.close()?;
        self.save(&n)?;
        match n.read_return()? {
            Some(ret) => log(&n, "closed", Some(&ret))?,
            None => log(&n, "closed without a return", None)?,
        }
        Ok(n)
    }

    /// Writing in a closed nitty reopens it: the same session resumes. The
    /// last return is already in the log, so `return.md` is removed: while
    /// open, its presence means the session has written a new one.
    pub fn reopen(&self, id: NittyId) -> Result<Nitty> {
        let n = self.get(id)?.reopen()?;
        self.save(&n)?;
        let ret = n.file(RETURN);
        if ret.exists() {
            fs::remove_file(&ret).on("removing", &ret)?;
        }
        log(&n, "reopened", None)?;
        Ok(n)
    }
}

/// Writes a file whole, through a rename: the sidebar and the hooks read it
/// at any time, and must never see half of it.
pub(crate) fn replace(path: &Path, text: &str) -> Result<()> {
    let new = path.with_extension(format!("new-{}", std::process::id()));
    fs::write(&new, text)
        .and_then(|()| fs::rename(&new, path))
        .on("writing", path)
}

/// Collects the nitties in `dir` and below; `ancestors` are the ids above it.
fn walk(dir: &Path, ancestors: &[NittyId], out: &mut Vec<Nitty>) -> Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(dir).on("reading", dir)? {
        let entry = entry.on("reading", dir)?;
        let Some(id) = entry.file_name().to_str().and_then(|s| s.parse::<NittyId>().ok()) else {
            continue;
        };
        // A link is where a moved chat was (`moves.rs`).
        if entry.file_type().on("reading", &entry.path())?.is_symlink() {
            continue;
        }
        let sub = entry.path();
        let file = sub.join(NITTY);
        if !file.is_file() {
            continue;
        }
        let text = fs::read_to_string(&file).on("reading", &file)?;
        let nitty = record::parse(&text, id, ancestors.to_vec(), sub.clone()).map_err(|why| Error::Record {
            path: file,
            why: why.into(),
        })?;
        out.push(nitty);
        let mut below = ancestors.to_vec();
        below.push(id);
        walk(&sub, &below, out)?;
    }
    Ok(())
}

/// Appends one event to the nitty's `log.md`.
pub(crate) fn log(n: &Nitty, event: &str, body: Option<&str>) -> Result<()> {
    let path = n.file(LOG);
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .on("writing", &path)?;
    let mut entry = format!("## {} {event}\n\n", Timestamp::now().whole_second());
    if let Some(body) = body {
        entry.push_str(body.trim());
        entry.push_str("\n\n");
    }
    f.write_all(entry.as_bytes()).on("writing", &path)
}

const PROJECT_CONFIG: &str = "\
# Project layer: overrides the global layer, key by key; a nitty overrides it.
# harness = \"pi\"                 # pi | claude | codex
# llm = \"anthropic/claude-sonnet-5-6\"
# focus_key = \"M-s\"            # moves between the sidebar and the session
# [keys]                        # n8s's own keys, as tmux names them; empty: none
# find = \"C-k\"                 # pane up down back forward waiting find new close continue
#                              # harness screen move rename undo stay yes no never yes_chat yes_all
#                              # yes_kind auto_off option view list mode map stats bar menu quit
# [screen_keys]                 # those that work on a harness's own screen too
# new = \"M-N\"                  # left right up down new close continue harness stay screen scroll bar
# [commands]
# pi = \"pi\"
# switch_at_limit = true        # ask to go on elsewhere at a usage limit
# [claude]                      # what a claude chat starts without
# connectors = true            # load the claude.ai connectors; off when unset
# without = []                 # tools left out; unset: Skill, Cron*, ScheduleWakeup, RemoteTrigger
";

fn write_if_missing(path: &Path, text: &str) -> Result<()> {
    if !path.exists() {
        fs::write(path, text).on("writing", path)?;
    }
    Ok(())
}

/// Held while the seen text or the queued notes are read and changed: hooks
/// of the same session may run at the same time.
pub(crate) fn lock(n: &Nitty) -> Result<fs::File> {
    let path = n.file("seen.lock");
    let f = fs::File::create(&path).on("writing", &path)?;
    f.lock().on("locking", &path)?;
    Ok(f)
}

impl Nitty {
    /// When it was created, in milliseconds. For one of before [`BORN`] was
    /// written, the end of that second.
    pub fn born(&self) -> u64 {
        fs::read_to_string(self.file(BORN))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or_else(|| self.created.millis() + 999)
    }

    /// When the user last wrote here, in milliseconds since the epoch;
    /// else when it was created.
    pub fn last_write(&self) -> u64 {
        fs::read_to_string(self.file(WROTE))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or_else(|| self.created.millis())
    }

    /// When the user was last here, opening it or writing in it. `line` is the
    /// time of its last line, for a chat from before [`WROTE`]: a line that
    /// waited its turn has a later one than when it was written.
    pub fn last_open(&self, line: Option<Timestamp>) -> Option<Timestamp> {
        let read = |f| {
            let ms = fs::read_to_string(self.file(f)).ok()?.trim().parse().ok()?;
            Some(Timestamp::from_millis(ms))
        };
        read(OPENED).max(read(WROTE).or(line))
    }

    /// The return, if any.
    pub fn read_return(&self) -> Result<Option<String>> {
        let path = self.file(RETURN);
        if !path.exists() {
            return Ok(None);
        }
        let text = fs::read_to_string(&path).on("reading", &path)?;
        Ok(Some(text.trim().to_string()).filter(|t| !t.is_empty()))
    }
}

/// The kind a line `Kind: <name>` of a task asks for, and the task without
/// that line. Without one, or when the project has no such kind, `task`.
pub fn of_task(root: &Path, task: &str) -> (Kind, String) {
    let mut asked = None;
    let mut fenced = false;
    let mut rest = Vec::new();
    for line in task.lines() {
        fenced ^= line.trim_start().starts_with("```");
        if asked.is_none() && !fenced {
            asked = named(line);
            if asked.is_some() {
                continue;
            }
        }
        rest.push(line);
    }
    let known = |k: &Kind| k.is_talk() || root.join(file(k)).is_file();
    (
        asked.filter(known).unwrap_or(Kind::Task),
        rest.join("\n").trim().to_string(),
    )
}

/// The name in a line `Kind: <name>`, which may be marked up.
fn named(line: &str) -> Option<Kind> {
    let line = line.trim_start_matches(['-', '*', '`', ' ']);
    line.strip_prefix("Kind:")?
        .trim_matches(['*', '`', ' ', '.'])
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::harness::Harness;
    use crate::domain::nitty::State;
    use std::fs;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        (dir, store)
    }

    #[test]
    fn the_id_a_harness_gives_takes_the_place_of_the_first_one() {
        let (_d, store) = store();
        let n = store.create(None, "t", "t").unwrap();
        let own: SessionId = "5cbb1dc4-7a21-4a5e-9d8f-1b1df9d2a5c4".parse().unwrap();
        let n = store.start(n.id, Session::on(Harness::Codex, own)).unwrap();
        let first = n.session().unwrap().clone();
        let new: SessionId = "01a2b981-98b8-7253-af1e-ad9406aad7a9".parse().unwrap();
        store.renamed_session(n.id, new.clone()).unwrap();
        let n = store.get(n.id).unwrap();
        assert_eq!(n.session().unwrap().id, new);
        assert_ne!(first.id, new);
        assert_eq!((n.state(), n.harness()), (State::Open, Some(Harness::Codex)));
        store.close(n.id).unwrap();
        store.renamed_session(n.id, first.id.clone()).unwrap();
        let n = store.get(n.id).unwrap();
        assert_eq!((n.state(), &n.session().unwrap().id), (State::Closed, &first.id));
    }

    #[test]
    fn the_last_opening_is_kept_and_an_older_chat_counts_from_its_last_line() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let n = store.create(None, "t", "t").unwrap();
        let ms = |t: u64| Some(Timestamp::from_millis(t));
        let line = Some(Timestamp::at("2026-01-01T00:00:00Z"));
        assert_eq!(
            n.last_open(Some(Timestamp::at("2100-01-01T00:00:00Z"))),
            ms(n.last_write()),
            "not when a line that waited was sent"
        );
        fs::remove_file(n.file(WROTE)).unwrap();
        assert_eq!(n.last_open(line), line);
        fs::write(n.file(WROTE), "2000").unwrap();
        fs::write(n.file(OPENED), "1000").unwrap();
        assert_eq!(n.last_open(None), ms(2000), "written in after it was opened");
        // A new process finds it.
        store.opened(NittyId(1)).unwrap();
        let n = Store {
            root: dir.path().to_path_buf(),
        }
        .get(NittyId(1))
        .unwrap();
        assert!(n.last_open(None) > ms(2000) && n.last_write() == 2000);
    }

    #[test]
    fn a_nitty_round_trips() {
        let (_d, store) = store();
        let n = store.create(None, "Root topic", "Start here.\n\nTwo lines.").unwrap();
        assert_eq!((n.id, n.level(), n.state()), (NittyId(1), 1, State::Proposed));
        assert!(n.dir.ends_with("nitties/1"));
        assert_eq!(store.get(NittyId(1)).unwrap(), n);
        let log = fs::read_to_string(n.file(LOG)).unwrap();
        assert!(log.contains("created\n\nStart here."));
    }

    #[test]
    fn folders_nest_as_the_tree_and_ids_are_global() {
        let (_d, store) = store();
        store.create(None, "topic", "").unwrap();
        store.create(None, "other topic", "").unwrap();
        let msg = store.create(Some(NittyId(1)), "message", "").unwrap();
        let reply = store.create(Some(NittyId(3)), "reply", "").unwrap();
        assert_eq!((msg.id, msg.level()), (NittyId(3), 2));
        assert_eq!(
            (reply.id, reply.ancestors.clone()),
            (NittyId(4), vec![NittyId(1), NittyId(3)])
        );
        assert!(reply.dir.ends_with("nitties/1/3/4"));
        assert_eq!(reply.seed, "reply");
        assert!(store.create(Some(NittyId(9)), "no parent", "").is_err());
        let ids: Vec<NittyId> = store.all().unwrap().iter().map(|n| n.id).collect();
        assert_eq!(ids, [NittyId(1), NittyId(2), NittyId(3), NittyId(4)]);
    }

    #[test]
    fn start_close_reopen() {
        let (_d, store) = store();
        store.create(None, "t", "").unwrap();
        assert!(store.close(NittyId(1)).is_err());
        let n = store
            .start(NittyId(1), Session::on(Harness::Pi, "S".parse().unwrap()))
            .unwrap();
        assert_eq!((n.state(), n.session().unwrap().id.as_str()), (State::Open, "S"));
        assert!(
            store
                .start(NittyId(1), Session::on(Harness::Pi, "T".parse().unwrap()))
                .is_err()
        );

        fs::write(n.file(RETURN), "- Decided: x\n").unwrap();
        let n = store.close(NittyId(1)).unwrap();
        assert_eq!(n.state(), State::Closed);
        assert_eq!(n.read_return().unwrap().as_deref(), Some("- Decided: x"));

        let n = store.reopen(NittyId(1)).unwrap();
        assert_eq!(n.state(), State::Open);
        assert_eq!(n.read_return().unwrap(), None);
        store.close(NittyId(1)).unwrap();
        let log = fs::read_to_string(n.file(LOG)).unwrap();
        assert!(log.contains("closed\n\n- Decided: x"));
        assert!(log.contains("reopened"));
        assert!(log.contains("closed without a return"));
    }

    #[test]
    fn a_chat_is_a_talk_unless_it_says_otherwise() {
        let (_d, store) = store();
        let n = store.create(None, "t", "").unwrap();
        assert_eq!(n.kind, Kind::Talk);
        assert!(
            !fs::read_to_string(n.file(NITTY)).unwrap().contains("kind"),
            "as before kinds"
        );
        assert_eq!(store.get(n.id).unwrap().kind, Kind::Talk);
        let n = store.create_kind(None, "t", "", None, "docs".parse().unwrap()).unwrap();
        store
            .start(n.id, Session::on(Harness::Pi, "S".parse().unwrap()))
            .unwrap();
        assert_eq!(store.get(n.id).unwrap().kind.name(), "docs");
    }

    #[test]
    fn find_walks_up() {
        let (dir, _store) = store();
        let sub = dir.path().join("a/b");
        fs::create_dir_all(&sub).unwrap();
        assert_eq!(Store::find(&sub).unwrap().root, dir.path());
    }

    #[test]
    fn a_task_names_its_kind_or_is_a_task() {
        let dir = tempfile::tempdir().unwrap();
        let kinds = dir.path().join(crate::domain::kind::DIR);
        fs::create_dir_all(&kinds).unwrap();
        fs::write(kinds.join("docs.md"), "x").unwrap();
        fs::write(dir.path().join("nanonities/out.md"), "x").unwrap();
        let of = |t: &str| of_task(dir.path(), t);
        let is = |k: &str, t: &str| (k.parse::<Kind>().unwrap(), t.to_string());
        assert_eq!(of("Build x\n\nAll."), is("task", "Build x\n\nAll."));
        assert_eq!(of("Build x\nKind: docs\n\nAll."), is("docs", "Build x\n\nAll."));
        assert_eq!(of("- **Kind:** `docs`\nBuild x"), is("docs", "Build x"));
        assert_eq!(of("Build x\nKind: talk"), is("talk", "Build x"));
        assert_eq!(of("Build x\nKind: other"), is("task", "Build x"), "no such file");
        // Not a plain name: no kind, and the line is part of the task.
        assert_eq!(of("Build x\nKind: ../out"), is("task", "Build x\nKind: ../out"));
        assert_eq!(of("Build x\nKind: docs or so"), is("task", "Build x\nKind: docs or so"));
        assert_eq!(
            of("Build x\n```\nKind: docs\n```"),
            is("task", "Build x\n```\nKind: docs\n```")
        );
    }
}
