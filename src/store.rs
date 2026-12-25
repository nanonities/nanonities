//! The files of a project's nitties, under `<root>/.nanonities/`: reading,
//! writing and creating them. What each file is: `nitty.rs`.

pub mod config_file;
pub mod embedding;
pub mod flow;
pub mod held;
pub mod note;
pub mod notice;
pub mod selected;
pub mod topics;

use crate::domain::clock;
use crate::domain::kind::{TALK, TASK, file, is_plain};
use crate::domain::nitty::{DIR, LOG, Meta, NITTY, Nitty, OPENED, RETURN, State, WROTE};
use anyhow::{Context, Result, bail};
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
        bail!("no {DIR}/ here or above; run `n8s init` at the project's root")
    }

    /// Creates `.nanonities/` at `root`; it ignores itself in git.
    pub fn init(root: &Path) -> Result<Store> {
        let store = Store {
            root: root.to_path_buf(),
        };
        fs::create_dir_all(store.nitties_dir())?;
        write_if_missing(&store.dir().join(".gitignore"), "*\n")?;
        write_if_missing(&store.config_path(), PROJECT_CONFIG)?;
        Ok(store)
    }

    pub fn dir(&self) -> PathBuf {
        self.root.join(DIR)
    }

    /// Held while ids are given or the groups are read and changed.
    pub(crate) fn lock(&self) -> Result<fs::File> {
        let lock = fs::File::create(self.dir().join("lock"))?;
        lock.lock()?;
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

    /// What search reads: every nitty's title, seed and return.
    pub fn docs(&self) -> Result<Vec<crate::domain::search::Doc>> {
        let doc = |n: Nitty| {
            // A return that cannot be read hides only itself.
            let ret = n.read_return().ok().flatten().unwrap_or_default();
            crate::domain::search::Doc::new(n.id, &n.meta.title, &n.seed, &ret)
        };
        Ok(self.all()?.into_iter().map(doc).collect())
    }

    pub fn get(&self, id: u32) -> Result<Nitty> {
        self.all()?
            .into_iter()
            .find(|n| n.id == id)
            .with_context(|| format!("no nitty {id}"))
    }

    /// The user wrote in the nitty: now.
    pub fn wrote(&self, n: &Nitty) -> Result<()> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        fs::write(n.file(WROTE), now.to_string()).with_context(|| format!("writing in {}", n.dir.display()))
    }

    /// The user opened the chat, or writes in it: now.
    pub fn opened(&self, id: u32) -> Result<()> {
        let n = self.get(id)?;
        fs::write(n.file(OPENED), clock::millis().to_string())
            .with_context(|| format!("writing in {}", n.dir.display()))
    }

    pub fn save(&self, n: &Nitty) -> Result<()> {
        let path = n.file(NITTY);
        replace(&path, &n.render()?)
    }

    /// A new nitty in state `proposed`: a top chat without a parent, else a
    /// child of `parent`, at any depth.
    pub fn create(&self, parent: Option<u32>, title: &str, seed: &str) -> Result<Nitty> {
        self.create_kind(parent, title, seed, None, TALK)
    }

    /// The same, of any kind, and of a chat that came out of chat `from`.
    /// `create.rs` writes down what was said in that one.
    pub fn create_kind(
        &self,
        parent: Option<u32>,
        title: &str,
        seed: &str,
        from: Option<u32>,
        kind: &str,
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
        let id = self.all()?.iter().map(|n| n.id).max().unwrap_or(0) + 1;
        let dir = base.join(id.to_string());
        fs::create_dir(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let seed = if seed.trim().is_empty() { title } else { seed };
        let n = Nitty {
            id,
            ancestors,
            meta: Meta {
                title: title.trim().to_string(),
                state: State::Proposed,
                created: clock::now(),
                kind: kind.to_string(),
                harness: None,
                llm: None,
                session: None,
                from,
                apart: false,
            },
            seed: seed.trim().to_string(),
            dir,
        };
        self.save(&n)?;
        log(&n, "created", Some(&n.seed))?;
        drop(lock);
        // `created` is in whole seconds: too coarse to order the chats by.
        self.wrote(&n)?;
        Ok(n)
    }

    /// A proposal gets its session: `proposed` becomes `open`.
    pub fn start(&self, id: u32, session: &str, harness: &str, llm: Option<&str>) -> Result<Nitty> {
        let mut n = self.get(id)?;
        if n.meta.state != State::Proposed {
            bail!("nitty {id} already has a session");
        }
        n.meta.state = State::Open;
        n.meta.session = Some(session.to_string());
        n.meta.harness = Some(harness.to_string());
        n.meta.llm = llm.map(str::to_string);
        self.save(&n)?;
        log(&n, &format!("opened: {harness}, session {session}"), None)?;
        Ok(n)
    }

    /// Closes a nitty, with its return if there is one.
    /// The return is copied into the log; `return.md` stays while closed.
    pub fn close(&self, id: u32) -> Result<Nitty> {
        let mut n = self.get(id)?;
        if n.meta.state != State::Open {
            bail!("nitty {id} is not open");
        }
        n.meta.state = State::Closed;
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
    pub fn reopen(&self, id: u32) -> Result<Nitty> {
        let mut n = self.get(id)?;
        if n.meta.state != State::Closed || n.meta.session.is_none() {
            bail!("nitty {id} is not a closed nitty with a session");
        }
        n.meta.state = State::Open;
        self.save(&n)?;
        let ret = n.file(RETURN);
        if ret.exists() {
            fs::remove_file(&ret)?;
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
        .with_context(|| format!("writing {}", path.display()))
}

/// Collects the nitties in `dir` and below; `ancestors` are the ids above it.
fn walk(dir: &Path, ancestors: &[u32], out: &mut Vec<Nitty>) -> Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let Some(id) = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        // A link is where a moved chat was (`moves.rs`).
        if entry.file_type()?.is_symlink() {
            continue;
        }
        let sub = entry.path();
        let file = sub.join(NITTY);
        if !file.is_file() {
            continue;
        }
        let text = fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
        out.push(Nitty::parse(&text, id, ancestors.to_vec(), sub.clone())?);
        let mut below = ancestors.to_vec();
        below.push(id);
        walk(&sub, &below, out)?;
    }
    Ok(())
}

/// Appends one event to the nitty's `log.md`.
pub(crate) fn log(n: &Nitty, event: &str, body: Option<&str>) -> Result<()> {
    let path = n.file(LOG);
    let mut f = fs::OpenOptions::new().create(true).append(true).open(&path)?;
    let mut entry = format!("## {} {event}\n\n", clock::now());
    if let Some(body) = body {
        entry.push_str(body.trim());
        entry.push_str("\n\n");
    }
    f.write_all(entry.as_bytes())
        .with_context(|| format!("writing {}", path.display()))
}

const PROJECT_CONFIG: &str = "\
# Project layer: overrides the global layer, key by key; a nitty overrides it.
# harness = \"pi\"                 # pi | claude
# llm = \"anthropic/claude-sonnet-5-6\"
# focus_key = \"M-s\"            # moves between the sidebar and the session
# [keys]                        # n8s's own keys, as tmux names them; empty: none
# find = \"C-k\"                 # pane up down back forward waiting find new close continue
#                              # harness screen move rename stay yes no yes_chat yes_all
#                              # yes_kind auto_off option view list mode map menu quit
# [screen_keys]                 # those that work on a harness's own screen too
# new = \"M-N\"                  # left right up down new close continue harness stay screen scroll
# [commands]
# pi = \"pi\"
# [claude]                      # what a claude chat starts without
# connectors = true            # load the claude.ai connectors; off when unset
# without = []                 # tools left out; unset: Skill, Cron*, ScheduleWakeup, RemoteTrigger
";

fn write_if_missing(path: &Path, text: &str) -> Result<()> {
    if !path.exists() {
        fs::write(path, text)?;
    }
    Ok(())
}

/// Held while the seen text or the queued notes are read and changed: hooks
/// of the same session may run at the same time.
pub(crate) fn lock(n: &Nitty) -> Result<fs::File> {
    let path = n.file("seen.lock");
    let f = fs::File::create(&path).with_context(|| format!("writing {}", path.display()))?;
    f.lock()?;
    Ok(f)
}

impl Nitty {
    /// When the user last wrote here, in milliseconds since the epoch;
    /// else when it was created.
    pub fn last_write(&self) -> u64 {
        fs::read_to_string(self.file(WROTE))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or_else(|| clock::parse(&self.meta.created).unwrap_or(0) * 1000)
    }

    /// When the user was last here, opening it or writing in it, as harnesses
    /// write times. `line` is the time of its last line, for a chat from
    /// before [`WROTE`]: a line that waited its turn has a later one than when
    /// it was written.
    pub fn last_open(&self, line: &str) -> String {
        let read = |f| {
            fs::read_to_string(self.file(f))
                .ok()?
                .trim()
                .parse()
                .ok()
                .map(clock::stamp_ms)
        };
        let wrote = read(WROTE).unwrap_or_else(|| line.to_string());
        read(OPENED).map_or(wrote.clone(), |o| o.max(wrote))
    }

    /// The return, if any.
    pub fn read_return(&self) -> Result<Option<String>> {
        let path = self.file(RETURN);
        if !path.exists() {
            return Ok(None);
        }
        let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        Ok(Some(text.trim().to_string()).filter(|t| !t.is_empty()))
    }

    fn render(&self) -> Result<String> {
        let front = toml::to_string(&self.meta)?;
        Ok(format!("+++\n{front}+++\n\n{}\n", self.seed.trim()))
    }

    fn parse(text: &str, id: u32, ancestors: Vec<u32>, dir: PathBuf) -> Result<Nitty> {
        let ctx = || dir.join(NITTY).display().to_string();
        let rest = text
            .strip_prefix("+++\n")
            .with_context(|| format!("{}: no front matter", ctx()))?;
        let (front, seed) = rest
            .split_once("\n+++\n")
            .with_context(|| format!("{}: front matter not closed", ctx()))?;
        let meta: Meta = toml::from_str(front).with_context(ctx)?;
        Ok(Nitty {
            id,
            ancestors,
            meta,
            seed: seed.trim().to_string(),
            dir,
        })
    }
}

/// The kind a line `Kind: <name>` of a task asks for, and the task without
/// that line. Without one, or when the project has no such kind, `task`.
pub fn of_task(root: &Path, task: &str) -> (String, String) {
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
    let known = |k: &&str| *k == TALK || root.join(file(k)).is_file();
    (
        asked.filter(known).unwrap_or(TASK).to_string(),
        rest.join("\n").trim().to_string(),
    )
}

/// The name in a line `Kind: <name>`, which may be marked up.
fn named(line: &str) -> Option<&str> {
    let line = line.trim_start_matches(['-', '*', '`', ' ']);
    let name = line.strip_prefix("Kind:")?.trim_matches(['*', '`', ' ', '.']);
    is_plain(name).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        (dir, store)
    }

    #[test]
    fn the_last_opening_is_kept_and_an_older_chat_counts_from_its_last_line() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let n = store.create(None, "t", "t").unwrap();
        let ms = |t: u64| clock::stamp_ms(t);
        assert_eq!(ms(1_766_534_400_007), "2025-12-24T00:00:00.007Z");
        assert_eq!(
            n.last_open("9"),
            ms(n.last_write()),
            "not when a line that waited was sent"
        );
        fs::remove_file(n.file(WROTE)).unwrap();
        assert_eq!(n.last_open("2026-01-01T00:00:00Z"), "2026-01-01T00:00:00Z");
        fs::write(n.file(WROTE), "2000").unwrap();
        fs::write(n.file(OPENED), "1000").unwrap();
        assert_eq!(n.last_open(""), ms(2000), "written in after it was opened");
        // A new process finds it.
        store.opened(1).unwrap();
        let n = Store {
            root: dir.path().to_path_buf(),
        }
        .get(1)
        .unwrap();
        assert!(n.last_open("") > ms(2000) && n.last_write() == 2000);
    }

    #[test]
    fn a_nitty_round_trips() {
        let (_d, store) = store();
        let n = store.create(None, "Root topic", "Start here.\n\nTwo lines.").unwrap();
        assert_eq!((n.id, n.level(), n.meta.state), (1, 1, State::Proposed));
        assert!(n.dir.ends_with("nitties/1"));
        assert_eq!(store.get(1).unwrap(), n);
        let log = fs::read_to_string(n.file(LOG)).unwrap();
        assert!(log.contains("created\n\nStart here."));
    }

    #[test]
    fn folders_nest_as_the_tree_and_ids_are_global() {
        let (_d, store) = store();
        store.create(None, "topic", "").unwrap();
        store.create(None, "other topic", "").unwrap();
        let msg = store.create(Some(1), "message", "").unwrap();
        let reply = store.create(Some(3), "reply", "").unwrap();
        assert_eq!((msg.id, msg.level()), (3, 2));
        assert_eq!((reply.id, reply.ancestors.clone()), (4, vec![1, 3]));
        assert!(reply.dir.ends_with("nitties/1/3/4"));
        assert_eq!(reply.seed, "reply");
        assert!(store.create(Some(9), "no parent", "").is_err());
        let ids: Vec<u32> = store.all().unwrap().iter().map(|n| n.id).collect();
        assert_eq!(ids, [1, 2, 3, 4]);
    }

    #[test]
    fn start_close_reopen() {
        let (_d, store) = store();
        store.create(None, "t", "").unwrap();
        assert!(store.close(1).is_err());
        let n = store.start(1, "S", "pi", None).unwrap();
        assert_eq!((n.meta.state, n.meta.session.as_deref()), (State::Open, Some("S")));
        assert!(store.start(1, "T", "pi", None).is_err());

        fs::write(n.file(RETURN), "- Decided: x\n").unwrap();
        let n = store.close(1).unwrap();
        assert_eq!(n.meta.state, State::Closed);
        assert_eq!(n.read_return().unwrap().as_deref(), Some("- Decided: x"));

        let n = store.reopen(1).unwrap();
        assert_eq!(n.meta.state, State::Open);
        assert_eq!(n.read_return().unwrap(), None);
        store.close(1).unwrap();
        let log = fs::read_to_string(n.file(LOG)).unwrap();
        assert!(log.contains("closed\n\n- Decided: x"));
        assert!(log.contains("reopened"));
        assert!(log.contains("closed without a return"));
    }

    #[test]
    fn a_chat_is_a_talk_unless_it_says_otherwise() {
        let (_d, store) = store();
        let n = store.create(None, "t", "").unwrap();
        assert_eq!(n.meta.kind, "talk");
        assert!(
            !fs::read_to_string(n.file(NITTY)).unwrap().contains("kind"),
            "as before kinds"
        );
        assert_eq!(store.get(n.id).unwrap().meta.kind, "talk");
        let n = store.create_kind(None, "t", "", None, "docs").unwrap();
        store.start(n.id, "S", "pi", None).unwrap();
        assert_eq!(store.get(n.id).unwrap().meta.kind, "docs");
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
        let is = |k: &str, t: &str| (k.to_string(), t.to_string());
        assert_eq!(of("Build x\n\nAll."), is(TASK, "Build x\n\nAll."));
        assert_eq!(of("Build x\nKind: docs\n\nAll."), is("docs", "Build x\n\nAll."));
        assert_eq!(of("- **Kind:** `docs`\nBuild x"), is("docs", "Build x"));
        assert_eq!(of("Build x\nKind: talk"), is(TALK, "Build x"));
        assert_eq!(of("Build x\nKind: other"), is(TASK, "Build x"), "no such file");
        // Not a plain name: no kind, and the line is part of the task.
        assert_eq!(of("Build x\nKind: ../out"), is(TASK, "Build x\nKind: ../out"));
        assert_eq!(of("Build x\nKind: docs or so"), is(TASK, "Build x\nKind: docs or so"));
        assert_eq!(
            of("Build x\n```\nKind: docs\n```"),
            is(TASK, "Build x\n```\nKind: docs\n```")
        );
    }
}
