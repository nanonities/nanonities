//! Nitties and their files.
//!
//! One folder per nitty, nested as the tree: `.nanonities/nitties/1/4/9/`.
//! A folder is named by the nitty's id, a sequence number for the whole
//! project; its depth is the level, with no limit: 1 a chat, 2 and
//! deeper a reply. `n8s move` leaves a link at the old place. Each folder holds:
//! - `nitty.md`: TOML front matter between `+++` lines, then the seed;
//! - `AGENTS.md`: the summary for everything below, written by sessions;
//! - `return.md`: written by n8s when the nitty closes (`closing.rs`), or
//!   by the session when the user asks for it;
//! - `conversation.md`: what was said here, written when a chat comes out of
//!   this one (`flow.rs`);
//! - `log.md`: only appended to: the seed, the events, every return.

use crate::clock;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const DIR: &str = ".nanonities";
pub const NITTY: &str = "nitty.md";
pub const AGENTS: &str = "AGENTS.md";
pub const RETURN: &str = "return.md";
pub const LOG: &str = "log.md";
/// When the user last wrote in the nitty, in milliseconds since the epoch.
pub const WROTE: &str = "wrote";
/// When the user last opened the chat, as [`WROTE`].
pub const OPENED: &str = "opened";
/// Present once the session's turn ended, until the user writes. Empty when
/// a turn ended; [`RESUMED`] when a session was resumed with nothing to do.
pub const WAITING: &str = "waiting";
pub const RESUMED: &str = "resumed";
/// Written when claude, in its own screen, asks the user in the middle of a
/// turn: a permission, or a question. Its screen tells when that is over.
pub const ASKING: &str = "asking";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// A title and a seed, no session yet.
    Proposed,
    /// Has a session.
    Open,
    /// Closed, with or without a return. Writing in it reopens it.
    Closed,
}

impl State {
    pub fn mark(self) -> &'static str {
        match self {
            State::Proposed => "·",
            State::Open => "▶",
            State::Closed => "✓",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            State::Proposed => "proposed",
            State::Open => "open",
            State::Closed => "closed",
        }
    }
}

/// The front matter of `nitty.md`. The id and the parent are not stored:
/// they are the folder's name and its parent folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Meta {
    pub title: String,
    pub state: State,
    pub created: String,
    /// What the chat is for (`kind.rs`); not written for a talk.
    #[serde(default = "crate::kind::talk", skip_serializing_if = "crate::kind::is_talk")]
    pub kind: String,
    /// Pinned when the session starts: a session belongs to one harness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm: Option<String>,
    /// The session id, set when the nitty is first opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The chat its line was typed in, which is often not its parent; none
    /// for a new prompt. Read it with [`crate::flow::from`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<u32>,
    /// Not used any more: it started a conversation of its own. Kept so that
    /// the files that have it can be read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub apart: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Nitty {
    pub id: u32,
    /// Ids from the top chat down to the parent; empty for a top chat.
    pub ancestors: Vec<u32>,
    pub meta: Meta,
    pub seed: String,
    /// The nitty's folder.
    pub dir: PathBuf,
}

impl Nitty {
    pub fn level(&self) -> usize {
        self.ancestors.len() + 1
    }

    pub fn parent(&self) -> Option<u32> {
        self.ancestors.last().copied()
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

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
    pub fn docs(&self) -> Result<Vec<crate::search::Doc>> {
        let doc = |n: Nitty| {
            // A return that cannot be read hides only itself.
            let ret = n.read_return().ok().flatten().unwrap_or_default();
            crate::search::Doc::new(n.id, &n.meta.title, &n.seed, &ret)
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
        self.create_from(parent, title, seed, None)
    }

    /// The same, for a chat that came out of chat `from`: it goes on with
    /// that conversation, so what was said there is written down for it.
    pub fn create_from(&self, parent: Option<u32>, title: &str, seed: &str, from: Option<u32>) -> Result<Nitty> {
        self.create_kind(parent, title, seed, from, crate::kind::TALK)
    }

    /// The same, of a kind other than a talk.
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
        if from.is_some() {
            // Without the files the chat still starts, with less to read.
            crate::flow::write(self, &n).ok();
        }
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

    /// Continue: a new nitty seeded with a closed nitty's return, as its
    /// child.
    pub fn continue_from(&self, id: u32, title: Option<&str>) -> Result<Nitty> {
        let n = self.get(id)?;
        if n.meta.state != State::Closed {
            bail!("nitty {id} is not closed");
        }
        let ret = n
            .read_return()?
            .with_context(|| format!("nitty {id} closed without a return"))?;
        let title = title
            .map(str::to_string)
            .unwrap_or_else(|| format!("{} (continued)", n.meta.title));
        let seed = format!("Continues nitty {} \"{}\". Its return:\n\n{ret}", n.id, n.meta.title);
        self.create_from(Some(n.id), &title, &seed, Some(n.id))
    }

    /// The first user message of a nitty's session: a fixed header, then the
    /// seed. The header never starts with `@`, which pi reads as a file, and
    /// ends at the first blank line ([`without_header`]).
    pub fn first_message(&self, n: &Nitty) -> String {
        let mut out = format!(
            "[nanonities] nitty {}: {}\nReturn file: {}\n",
            n.id,
            n.meta.title,
            n.file(RETURN).display()
        );
        let kinds: Vec<_> = crate::kind::files(&n.meta.kind)
            .iter()
            .map(|f| self.root.join(f))
            .filter(|p| p.exists())
            .collect();
        if !kinds.is_empty() {
            out.push_str("Read first, the project's rules for this kind of nitty:\n");
            for k in kinds {
                out.push_str(&format!("- {}\n", k.display()));
            }
        }
        let mut dir = self.nitties_dir();
        let mut summaries = Vec::new();
        let mut sections = String::new();
        // The topic's file, then the ancestors' (Shared knowledge point 8).
        // Only a talk reads the topic's file whole (Closing point 16).
        if let Some(rel) = crate::topics::agents_of(self, n) {
            let path = self.root.join(rel);
            let text = if n.meta.kind == crate::kind::TALK {
                String::new()
            } else {
                fs::read_to_string(&path).unwrap_or_default()
            };
            let headings = crate::kind::headings(&text);
            if !headings.is_empty() {
                sections = format!(
                    "The topic's file, {}: read only the sections you need. They start at these lines:\n",
                    path.display()
                );
                for (line, heading) in headings {
                    sections.push_str(&format!("- {line}: {heading}\n"));
                }
            } else if path.exists() {
                summaries.push(path);
            }
        }
        for a in &n.ancestors {
            dir = dir.join(a.to_string());
            let path = dir.join(AGENTS);
            if path.exists() {
                summaries.push(path);
            }
        }
        if !summaries.is_empty() {
            out.push_str("Read first, the summaries above this nitty:\n");
            for s in summaries {
                out.push_str(&format!("- {}\n", s.display()));
            }
        }
        out.push_str(&sections);
        // Not in the seed, which placement and titles are made from.
        out.push_str(&crate::flow::summary(self, n));
        out.push('\n');
        out.push_str(&n.seed);
        out
    }
}

/// A session's first message from its seed on; any other line as it is.
pub fn without_header(text: &str) -> &str {
    match text.split_once("\n\n") {
        Some((_, rest)) if text.starts_with("[nanonities] nitty ") => rest,
        _ => text,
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn continue_is_a_child_at_any_depth() {
        let (_d, store) = store();
        for (parent, title) in [(None, "a"), (Some(1), "b"), (Some(2), "c")] {
            let n = store.create(parent, title, "").unwrap();
            store.start(n.id, "S", "pi", None).unwrap();
            fs::write(n.file(RETURN), format!("return of {title}")).unwrap();
            store.close(n.id).unwrap();
        }
        let next = store.continue_from(1, None).unwrap();
        assert_eq!((next.parent(), next.meta.title.as_str()), (Some(1), "a (continued)"));
        assert!(next.seed.ends_with("return of a"));
        let next = store.continue_from(3, Some("c2")).unwrap();
        assert_eq!((next.parent(), next.level()), (Some(3), 4));
        let deeper = store.create(Some(next.id), "d", "").unwrap();
        let read = store.get(deeper.id).unwrap();
        assert_eq!((read.level(), read.ancestors), (5, vec![1, 2, 3, next.id]));
    }

    #[test]
    fn the_first_message_points_to_the_summaries_above() {
        let (_d, store) = store();
        store.create(None, "topic", "").unwrap();
        store.create(Some(1), "message", "").unwrap();
        let reply = store.create(Some(2), "reply", "Do the thing.").unwrap();
        fs::write(store.nitties_dir().join("1").join(AGENTS), "summary").unwrap();
        let m = store.first_message(&reply);
        assert!(m.starts_with("[nanonities] nitty 3: reply\nReturn file: "));
        assert!(m.contains("nitties/1/2/3/return.md\n"));
        assert!(m.contains("nitties/1/AGENTS.md\n"));
        assert!(!m.contains("nitties/1/2/AGENTS.md"));
        assert!(m.ends_with("\n\nDo the thing."));
        assert!(!m.contains("nanonities/topics/"), "no topic file yet");
        assert!(!m.contains("goes on from"), "a parent is not where it came from");
        assert_eq!(without_header(&m), "Do the thing.");
        assert_eq!(without_header("a line\n\nand more"), "a line\n\nand more");

        let mut ch = crate::topics::Topics::default();
        ch.list.push(crate::topics::Topic {
            id: crate::topics::Id::Local(7),
            title: None,
            nitties: vec![1],
        });
        ch.save(&store).unwrap();
        let file = store.root.join("nanonities/topics/7/AGENTS.md");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "topic decisions").unwrap();
        let m = store.first_message(&reply);
        let (at_topic, at_parent) = (
            m.find("topics/7/AGENTS.md\n").unwrap(),
            m.find("nitties/1/AGENTS.md\n").unwrap(),
        );
        assert!(at_topic < at_parent, "the topic's file comes first: {m}");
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
    fn the_first_message_gives_each_kind_its_files() {
        let (_d, store) = store();
        let of = |kind| store.create_kind(None, kind, "Do it.", None, kind).unwrap();
        let (talk, task, docs) = (of("talk"), of("task"), of("docs"));
        for n in [&talk, &task, &docs] {
            assert_eq!(store.first_message(n).lines().count(), 4, "nothing to read");
        }
        let mut t = crate::topics::Topics::default();
        t.list.push(crate::topics::Topic {
            id: crate::topics::Id::Local(7),
            title: None,
            nitties: vec![1, 2, 3],
        });
        t.save(&store).unwrap();
        let topic = store.root.join("nanonities/topics/7/AGENTS.md");
        fs::create_dir_all(topic.parent().unwrap()).unwrap();
        fs::write(&topic, "# All\n\ntext\n\n## Build\n").unwrap();
        let sections = format!(
            "The topic's file, {}: read only the sections you need. They start at these lines:\n- 1: # All\n- 5: ## Build\n",
            topic.display()
        );
        let kinds = store.root.join(crate::kind::DIR);
        let whole = format!("Read first, the summaries above this nitty:\n- {}\n", topic.display());
        assert!(store.first_message(&talk).contains(&whole));
        assert!(store.first_message(&task).contains(&sections), "without kind files");
        fs::create_dir_all(&kinds).unwrap();
        for k in ["talk", "task", "docs"] {
            fs::write(kinds.join(format!("{k}.md")), k).unwrap();
        }
        let given = |n: &Nitty| {
            let m = store.first_message(n);
            assert_eq!(without_header(&m), "Do it.");
            let of = |k: &&str| m.contains(&format!("- {}\n", kinds.join(format!("{k}.md")).display()));
            (
                ["talk", "task", "docs"].into_iter().filter(of).collect::<Vec<_>>(),
                m.contains(&whole),
                m.contains(&sections),
            )
        };
        assert_eq!(given(&talk), (vec!["talk"], true, false));
        assert_eq!(given(&task), (vec!["task"], false, true));
        assert_eq!(given(&docs), (vec!["task", "docs"], false, true));
        // Without sections there is nothing to choose from.
        fs::write(&topic, "one line").unwrap();
        assert_eq!(given(&task), (vec!["task"], true, false));
    }

    #[test]
    fn find_walks_up() {
        let (dir, _store) = store();
        let sub = dir.path().join("a/b");
        fs::create_dir_all(&sub).unwrap();
        assert_eq!(Store::find(&sub).unwrap().root, dir.path());
    }
}
