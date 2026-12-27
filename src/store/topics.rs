//! Topics: groups of top-level nitties that the embedding makes by
//! similarity. A topic is not a nitty: no session, no seed.
//!
//! A topic with decisions of its own is shared: it is a folder in git,
//! `nanonities/topics/<name>/AGENTS.md` from the project's root, its name
//! is its id for everyone, and the file's first line is its title. The
//! folders are the list of shared topics. Any other topic is local, with a
//! number. Which chats a topic holds is local too, as the chats are:
//! `.nanonities/topics.toml`, which git ignores.
//!
//! The groups stay still: a new top-level nitty joins the nearest topic when
//! it is close enough, or opens a new one, and keeps it until it goes under
//! another nitty (`app/regroup.rs`) or moves by hand (`n8s topic move`). A local topic takes the title of
//! its first nitty until renamed.

use crate::domain::classify;
use crate::domain::nitty::NittyId;
use crate::domain::nitty::{AGENTS, Nitty};
use crate::store::Store;
use crate::store::embedding::{self, Alike};
use crate::store::error::{Error, OnFile, Result};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

pub const FILE: &str = "topics.toml";
/// What topics were called, in file and folder names, until 2026-12-23.
const OLD_FILE: &str = "channels.toml";
const OLD_DIR: &str = "nanonities/channels";
/// The shared topics' folder, from the project's root: outside
/// `.nanonities/`, which git ignores.
pub const DIR: &str = "nanonities/topics";

/// Where the chats of each topic are kept.
pub fn path(store: &Store) -> PathBuf {
    store.dir().join(FILE)
}

/// What a topic is called in files and commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawId", into = "RawId")]
pub enum Id {
    /// Unique in this clone only.
    Local(u32),
    /// The name of its folder, the same in every clone.
    Shared(String),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "\"{0}\" cannot name a topic: use letters, digits, `-`, `_` and `.`, starting with a letter or digit, not digits only"
)]
pub struct BadTopicName(String);

/// An id as the file has it: `id = 3` or `id = "n8s"`.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum RawId {
    Number(u32),
    Name(String),
}

impl TryFrom<RawId> for Id {
    type Error = BadTopicName;
    fn try_from(raw: RawId) -> Result<Id, BadTopicName> {
        match raw {
            RawId::Number(n) => Ok(Id::Local(n)),
            RawId::Name(name) => Id::shared(&name),
        }
    }
}

impl From<Id> for RawId {
    fn from(id: Id) -> RawId {
        match id {
            Id::Local(n) => RawId::Number(n),
            Id::Shared(name) => RawId::Name(name),
        }
    }
}

impl Id {
    /// A shared topic's id. The name becomes a folder, and one of digits
    /// only would be read as a local number.
    pub fn shared(name: &str) -> Result<Id, BadTopicName> {
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
        let starts = name.starts_with(|c: char| c.is_ascii_alphanumeric());
        if !starts || !name.chars().all(plain) || name.chars().all(|c| c.is_ascii_digit()) {
            return Err(BadTopicName(name.to_string()));
        }
        Ok(Id::Shared(name.to_string()))
    }

    pub fn is_shared(&self) -> bool {
        matches!(self, Id::Shared(_))
    }
}

impl FromStr for Id {
    type Err = BadTopicName;
    fn from_str(text: &str) -> Result<Id, BadTopicName> {
        text.parse().map(Id::Local).or_else(|_| Id::shared(text))
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Id::Local(n) => write!(f, "{n}"),
            Id::Shared(name) => f.write_str(name),
        }
    }
}

/// Topic `id`'s own file, relative to the project's root. A local topic
/// may have one from before names, in a folder with its number.
pub fn agents_rel(id: &Id) -> PathBuf {
    Path::new(DIR).join(id.to_string()).join(AGENTS)
}

/// The shared file of the topic nitty `n` is in (through its top-level
/// ancestor), relative to the project's root, whether or not it exists.
pub fn agents_of(store: &Store, n: &Nitty) -> Option<PathBuf> {
    let top = n.ancestors.first().copied().unwrap_or(n.id);
    let ch = Topics::load(store).ok()?;
    ch.of(top).map(|c| agents_rel(&c.id))
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Topics {
    #[serde(default, rename = "topic", alias = "channel")]
    pub list: Vec<Topic>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Topic {
    pub id: Id,
    /// A local topic's: set by a rename, else the first nitty's title. A
    /// shared one's is read from its file and not kept here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Top-level nitty ids, in the order they joined.
    pub nitties: Vec<NittyId>,
}

/// Moves once the file from where it was kept before: beside the shared
/// topics, or under the old names.
fn move_old(store: &Store) -> Result<()> {
    let new_dir = store.root.join(DIR);
    let old_dir = store.root.join(OLD_DIR);
    if old_dir.is_dir() && !new_dir.exists() {
        rename_once(&old_dir, &new_dir)?;
    }
    let olds = [
        new_dir.join(FILE),
        new_dir.join(OLD_FILE),
        old_dir.join(OLD_FILE),
        store.dir().join(OLD_FILE),
    ];
    match olds.iter().find(|p| p.is_file()) {
        Some(old) => rename_once(old, &path(store)),
        None => Ok(()),
    }
}

fn moving(from: &Path, to: &Path, why: std::io::Error) -> Error {
    Error::Move {
        from: from.to_path_buf(),
        to: to.to_path_buf(),
        why,
    }
}

/// A rename that another process may have done meanwhile.
fn rename_once(from: &Path, to: &Path) -> Result<()> {
    match fs::rename(from, to) {
        Err(e) if e.kind() == ErrorKind::NotFound && to.exists() => Ok(()),
        done => done.map_err(|why| moving(from, to, why)),
    }
}

/// The shared topics, by name: the folders with a file of decisions. A link
/// is not one, nor a folder with a number.
fn shared(store: &Store) -> Vec<Id> {
    let Ok(dir) = fs::read_dir(store.root.join(DIR)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = dir
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && e.path().join(AGENTS).is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    names.iter().filter_map(|n| Id::shared(n).ok()).collect()
}

/// The title a shared topic's file gives: its first line with text.
fn first_line(text: &str) -> Option<&str> {
    text.lines()
        .map(|l| l.trim_start_matches('#').trim())
        .find(|l| !l.is_empty())
}

/// The file with `title` as its first line, in place of the heading there.
fn with_title(text: &str, title: &str) -> String {
    let body = text.trim_start();
    let rest = match body.split_once('\n') {
        Some((first, rest)) if first.starts_with('#') => rest.to_string(),
        None if body.starts_with('#') => String::new(),
        _ if body.is_empty() => String::new(),
        _ => format!("\n{body}"),
    };
    format!("# {title}\n{rest}")
}

/// A scorer: how alike a text is to each of some texts.
pub type Score<'a> = &'a dyn Fn(&str, &[String]) -> Alike;

impl Topics {
    pub fn load(store: &Store) -> Result<Topics> {
        let path = path(store);
        if !path.exists() {
            move_old(store)?;
        }
        let mut topics = if path.exists() {
            let text = fs::read_to_string(&path).on("reading", &path)?;
            toml::from_str(&text).map_err(|why| Error::Toml {
                doing: "reading",
                path: path.clone(),
                why: why.into(),
            })?
        } else {
            Topics::default()
        };
        topics.add_shared(store);
        Ok(topics)
    }

    /// The shared topics of the folders, those without chats here too, each
    /// with its file's title.
    fn add_shared(&mut self, store: &Store) {
        for id in shared(store) {
            if self.get(&id).is_none() {
                self.list.push(Topic {
                    id,
                    title: None,
                    nitties: Vec::new(),
                });
            }
        }
        for t in self.list.iter_mut().filter(|t| t.id.is_shared()) {
            let text = fs::read_to_string(store.root.join(agents_rel(&t.id))).unwrap_or_default();
            t.title = first_line(&text).map(String::from);
        }
    }

    pub fn save(&self, store: &Store) -> Result<()> {
        // What the folders say is not kept a second time.
        let mut kept = self.clone();
        kept.list.retain(|t| !t.nitties.is_empty());
        for t in kept.list.iter_mut().filter(|t| t.id.is_shared()) {
            t.title = None;
        }
        crate::store::replace(&path(store), &toml::to_string(&kept)?)
    }

    /// The topic a top-level nitty belongs to.
    pub fn of(&self, nitty: NittyId) -> Option<&Topic> {
        self.list.iter().find(|c| c.nitties.contains(&nitty))
    }

    pub fn get(&self, id: &Id) -> Option<&Topic> {
        self.list.iter().find(|c| c.id == *id)
    }

    /// Drops the local topics without nitties: a shared one stays, as its
    /// folder does.
    pub fn prune(&mut self) {
        self.list.retain(|t| t.id.is_shared() || !t.nitties.is_empty());
    }

    /// A topic's title: a shared one's file's first line, else its name; a
    /// local one's rename, else its first nitty's title.
    pub fn title(c: &Topic, all: &[Nitty]) -> String {
        c.title.clone().unwrap_or_else(|| {
            if let Id::Shared(name) = &c.id {
                return name.clone();
            }
            c.nitties
                .first()
                .and_then(|id| all.iter().find(|n| n.id == *id))
                .map_or_else(|| format!("topic {}", c.id), |n| n.title.clone())
        })
    }

    fn next_id(&self) -> Id {
        let numbers = self
            .list
            .iter()
            .filter_map(|c| if let Id::Local(n) = c.id { Some(n) } else { None });
        Id::Local(numbers.max().unwrap_or(0) + 1)
    }

    /// Puts every top-level nitty in a topic. `tops` are their ids and
    /// what each is about (`classify::about`). A nitty already in a topic
    /// stays there; a new one joins the topic holding its most similar
    /// nitty when that reaches `above`, else opens a topic. Without all its
    /// scores yet it is left for the next time, and so are those after it, or
    /// the groups would depend on what was slow. Gone nitties leave; an empty
    /// local topic goes. Whether anything changed.
    pub fn assign(&mut self, tops: &[(NittyId, String)], above: f32, score: Score) -> bool {
        let before = self.clone();
        for c in &mut self.list {
            c.nitties.retain(|id| tops.iter().any(|(t, _)| t == id));
        }
        self.prune();
        for (id, about) in tops {
            if self.of(*id).is_some() {
                continue;
            }
            // An empty text is like no other, and never gets a score.
            let members: Vec<(usize, String)> = self
                .list
                .iter()
                .enumerate()
                .flat_map(|(k, c)| {
                    c.nitties
                        .iter()
                        .filter_map(move |m| tops.iter().find(|(t, _)| t == m).map(|(_, a)| (k, a.clone())))
                })
                .filter(|(_, a)| !a.trim().is_empty())
                .collect();
            let texts: Vec<String> = members.iter().map(|(_, a)| a.clone()).collect();
            let alike = if texts.is_empty() || about.trim().is_empty() {
                Alike::Never
            } else {
                score(about, &texts)
            };
            let mut best: Option<(usize, f32)> = None;
            match alike {
                Alike::Later => break,
                Alike::Scores(scores) if scores.iter().any(Option::is_none) => break,
                Alike::Never => {}
                Alike::Scores(scores) => {
                    for ((k, _), s) in members.iter().zip(scores.into_iter().flatten()) {
                        if s >= above && best.is_none_or(|(_, b)| s > b) {
                            best = Some((*k, s));
                        }
                    }
                }
            }
            let best = best.map(|(k, _)| k);
            match best {
                Some(k) => self.list[k].nitties.push(*id),
                None => {
                    let c = Topic {
                        id: self.next_id(),
                        title: None,
                        nitties: vec![*id],
                    };
                    self.list.push(c);
                }
            }
        }
        *self != before
    }

    /// Moves a top-level nitty into topic `to`, or into a new topic.
    /// Returns the topic it is in now.
    pub fn move_to(&mut self, nitty: NittyId, to: Option<Id>) -> Result<Id> {
        if let Some(to) = &to
            && self.get(to).is_none()
        {
            return Err(Error::NoTopic(to.clone()));
        }
        if self.of(nitty).is_none() {
            return Err(Error::NotInATopic(nitty));
        }
        for c in &mut self.list {
            c.nitties.retain(|id| *id != nitty);
        }
        let to = match to {
            Some(to) => to,
            None => {
                let id = self.next_id();
                self.list.push(Topic {
                    id: id.clone(),
                    title: None,
                    nitties: Vec::new(),
                });
                id
            }
        };
        self.list
            .iter_mut()
            .find(|c| c.id == to)
            .expect("checked")
            .nitties
            .push(nitty);
        self.prune();
        Ok(to)
    }

    /// Lists `nitty` in topic `id` again, at its old place there. A local
    /// topic that went away with it comes back.
    pub fn put_back(&mut self, nitty: NittyId, id: &Id, title: Option<String>, at: usize, alone: bool) {
        for c in &mut self.list {
            c.nitties.retain(|n| *n != nitty);
        }
        self.prune();
        // Its number may have gone to another topic meanwhile.
        let gone = self.get(id).is_none();
        let id = &if alone && !gone && !id.is_shared() {
            self.next_id()
        } else {
            id.clone()
        };
        if self.get(id).is_none() {
            self.list.push(Topic {
                id: id.clone(),
                title,
                nitties: Vec::new(),
            });
        }
        if let Some(c) = self.list.iter_mut().find(|c| c.id == *id) {
            c.nitties.insert(at.min(c.nitties.len()), nitty);
        }
        self.prune();
    }

    /// Renames a topic and saves it; the id stays. A shared topic's title is
    /// its file's first line. An empty title goes back to the default.
    pub fn rename(&mut self, store: &Store, topic: &Id, title: &str) -> Result<()> {
        let title = title.trim();
        let c = self
            .list
            .iter_mut()
            .find(|c| c.id == *topic)
            .ok_or_else(|| Error::NoTopic(topic.clone()))?;
        c.title = (!title.is_empty()).then(|| title.to_string());
        let Id::Shared(name) = topic else {
            return self.save(store);
        };
        let path = store.root.join(agents_rel(topic));
        let text = fs::read_to_string(&path).on("reading", &path)?;
        crate::store::replace(&path, &with_title(&text, if title.is_empty() { name } else { title }))
    }
}

/// Turns local topic `number` into the shared topic `name`: its folder takes
/// the name, or a new one gets a file with the topic's title.
pub fn share(store: &Store, number: u32, name: &str) -> Result<Id> {
    let id = Id::shared(name)?;
    let _lock = store.lock()?;
    let all = store.all()?;
    let mut topics = Topics::load(store)?;
    let topic = topics
        .list
        .iter_mut()
        .find(|t| t.id == Id::Local(number))
        .ok_or(Error::NoTopic(Id::Local(number)))?;
    let title = Topics::title(topic, &all);
    let (from, to) = (
        store.root.join(DIR).join(number.to_string()),
        store.root.join(DIR).join(name),
    );
    if fs::symlink_metadata(&to).is_ok() {
        return Err(Error::TopicExists(to));
    }
    let had = from.is_dir();
    if had {
        fs::rename(&from, &to).map_err(|why| moving(&from, &to, why))?;
    } else {
        fs::create_dir_all(&to).on("creating", &to)?;
    }
    if !to.join(AGENTS).exists() {
        crate::store::replace(&to.join(AGENTS), &with_title("", &title))?;
    }
    topic.id = id.clone();
    topics.save(store)?;
    Ok(id)
}

/// The topics with every top-level nitty in one, saved when that
/// changed. The model is asked only when a new nitty has to be placed, and
/// waited for at most `within` for each; one it has no scores for yet is in
/// no topic until a later sync.
pub fn sync(store: &Store, all: &[Nitty], above: f32, within: Duration) -> Result<Topics> {
    let tops_of = |all: &[Nitty]| -> Vec<(NittyId, String)> {
        let tops = all.iter().filter(|n| n.ancestors.is_empty());
        tops.map(|n| (n.id, classify::about(&n.title, &n.seed))).collect()
    };
    let tops = tops_of(all);
    let mut ch = Topics::load(store)?;
    let settled = tops.iter().all(|(id, _)| ch.of(*id).is_some())
        && ch
            .list
            .iter()
            .all(|c| c.nitties.iter().all(|m| tops.iter().any(|(t, _)| t == m)));
    if settled {
        return Ok(ch);
    }
    // Two sidebars may sync at once: the second sees the first's groups.
    let _lock = store.lock()?;
    // Read again: a chat may have moved to or from the top meanwhile.
    let tops = tops_of(&store.all()?);
    ch = Topics::load(store)?;
    let score = |text: &str, texts: &[String]| embedding::scores(text, texts, texts.len(), within);
    if ch.assign(&tops, above, &score) {
        ch.save(store)?;
    }
    Ok(ch)
}

/// Every nitty, and the topics synced with them, for a screen.
pub fn load_synced(store: &Store, above: f32) -> Result<(Vec<Nitty>, Topics)> {
    let all = store.all()?;
    let ch = sync(store, &all, above, embedding::FOR_A_SCREEN)?;
    Ok((all, ch))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Texts score 1 against texts sharing their first word, 0 otherwise.
    fn first_word(text: &str, texts: &[String]) -> Alike {
        let w = |t: &str| t.split_whitespace().next().unwrap_or("").to_string();
        let score = |t: &String| Some(if w(t) == w(text) { 1.0 } else { 0.0 });
        Alike::Scores(texts.iter().map(score).collect())
    }

    fn tops(list: &[(NittyId, &str)]) -> Vec<(NittyId, String)> {
        list.iter().map(|(id, t)| (*id, t.to_string())).collect()
    }

    #[test]
    fn a_new_nitty_joins_the_nearest_topic_or_opens_one() {
        let mut ch = Topics::default();
        let t = tops(&[
            (NittyId(1), "rust parser"),
            (NittyId(2), "cooking pasta"),
            (NittyId(3), "rust lexer"),
            (NittyId(4), "garden roses"),
        ]);
        assert!(ch.assign(&t, 0.5, &first_word));
        let groups: Vec<Vec<NittyId>> = ch.list.iter().map(|c| c.nitties.clone()).collect();
        assert_eq!(
            groups,
            [vec![NittyId(1), NittyId(3)], vec![NittyId(2)], vec![NittyId(4)]]
        );
        assert_eq!(
            ch.list.iter().map(|c| c.id.clone()).collect::<Vec<_>>(),
            [1, 2, 3].map(Id::Local)
        );
        assert!(!ch.assign(&t, 0.5, &first_word), "nothing new, nothing changes");
    }

    #[test]
    fn groups_stay_still() {
        let mut ch = Topics::default();
        ch.assign(
            &tops(&[(NittyId(1), "rust parser"), (NittyId(2), "cooking pasta")]),
            0.5,
            &first_word,
        );
        ch.move_to(NittyId(2), Some(Id::Local(1))).unwrap();
        assert_eq!(ch.list.len(), 1, "the emptied topic goes");
        // A scorer that would now split them changes nothing already placed.
        let never = |_: &str, texts: &[String]| Alike::Scores(vec![Some(0.0); texts.len()]);
        assert!(!ch.assign(
            &tops(&[(NittyId(1), "rust parser"), (NittyId(2), "cooking pasta")]),
            0.5,
            &never
        ));
        assert_eq!(ch.of(NittyId(2)).unwrap().id, Id::Local(1));
    }

    #[test]
    fn without_a_model_each_nitty_is_its_own_topic() {
        let mut ch = Topics::default();
        let none = |_: &str, _: &[String]| Alike::Never;
        ch.assign(
            &tops(&[(NittyId(1), "rust parser"), (NittyId(2), "rust lexer")]),
            0.5,
            &none,
        );
        assert_eq!(ch.list.len(), 2);
    }

    #[test]
    fn a_nitty_without_scores_waits_for_the_next_time() {
        let mut ch = Topics::default();
        let t = tops(&[
            (NittyId(1), "rust parser"),
            (NittyId(2), "rust lexer"),
            (NittyId(3), ""),
        ]);
        ch.assign(&t, 0.5, &|_, _| Alike::Later);
        assert_eq!(ch.list.len(), 1, "the first is compared to nothing");
        assert!(!ch.assign(&t, 0.5, &|_, texts| Alike::Scores(vec![None; texts.len()])));
        ch.assign(&t, 0.5, &first_word);
        assert_eq!(ch.of(NittyId(2)), ch.of(NittyId(1)));
        assert_eq!(ch.of(NittyId(3)).unwrap().nitties, [NittyId(3)], "without a text");
    }

    #[test]
    fn a_gone_nitty_leaves_and_moves_and_renames_are_checked() {
        let mut ch = Topics::default();
        ch.assign(
            &tops(&[(NittyId(1), "rust a"), (NittyId(2), "rust b"), (NittyId(3), "pasta")]),
            0.5,
            &first_word,
        );
        assert!(ch.assign(
            &tops(&[(NittyId(1), "rust a"), (NittyId(3), "pasta")]),
            0.5,
            &first_word
        ));
        assert_eq!(ch.list[0].nitties, [NittyId(1)]);
        assert!(ch.move_to(NittyId(9), None).is_err());
        assert!(ch.move_to(NittyId(1), Some(Id::Local(9))).is_err());
        let new = ch.move_to(NittyId(1), None).unwrap();
        assert_eq!(ch.of(NittyId(1)).unwrap().id, new);
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        ch.rename(&store, &new, "Parsers").unwrap();
        assert_eq!(ch.get(&new).unwrap().title.as_deref(), Some("Parsers"));
        ch.rename(&store, &new, " ").unwrap();
        assert_eq!(
            ch.get(&new).unwrap().title,
            None,
            "an empty rename goes back to the first title"
        );
    }

    #[test]
    fn sync_saves_and_the_title_is_the_first_nittys() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let a = store.create(None, "first", "").unwrap();
        store.create(Some(a.id), "child", "").unwrap();
        let all = store.all().unwrap();
        let mut ch = Topics::default();
        let none = |_: &str, _: &[String]| Alike::Never;
        let t: Vec<(NittyId, String)> = all
            .iter()
            .filter(|n| n.ancestors.is_empty())
            .map(|n| (n.id, n.title.clone()))
            .collect();
        ch.assign(&t, 0.5, &none);
        ch.save(&store).unwrap();
        let back = Topics::load(&store).unwrap();
        assert_eq!(back, ch);
        assert_eq!(back.list.len(), 1, "a child is never a topic's member");
        assert_eq!(Topics::title(&back.list[0], &all), "first");
        // Already settled: sync needs no model.
        assert_eq!(sync(&store, &all, 0.5, Duration::ZERO).unwrap(), ch);
        assert!(dir.path().join(".nanonities/topics.toml").is_file());
        assert!(!dir.path().join("nanonities").exists(), "nothing for git");
        let child = all.iter().find(|n| n.title == "child").unwrap();
        assert_eq!(
            agents_of(&store, child),
            Some(PathBuf::from("nanonities/topics/1/AGENTS.md"))
        );
    }

    #[test]
    fn the_old_names_move_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        fs::write(store.dir().join(OLD_FILE), "[[channel]]\nid = 3\nnitties = [1]\n").unwrap();
        let ch = Topics::load(&store).unwrap();
        assert_eq!(ch.of(NittyId(1)).map(|c| c.id.clone()), Some(Id::Local(3)));
        assert!(!store.dir().join(OLD_FILE).exists());
        assert_eq!(Topics::load(&store).unwrap(), ch);

        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let old = dir.path().join(OLD_DIR);
        fs::create_dir_all(old.join("3")).unwrap();
        fs::write(old.join(OLD_FILE), "[[channel]]\nid = 3\nnitties = [1]\n").unwrap();
        fs::write(old.join("3/AGENTS.md"), "kept").unwrap();
        assert_eq!(
            Topics::load(&store).unwrap().of(NittyId(1)).map(|c| c.id.clone()),
            Some(Id::Local(3))
        );
        assert!(!old.exists());
        assert_eq!(
            fs::read_to_string(dir.path().join(agents_rel(&Id::Local(3)))).unwrap(),
            "kept"
        );
    }

    const GROUPS: &str = "[[topic]]\nid = 1\ntitle = \"n8s\"\nnitties = [1, 4]\n\n[[topic]]\nid = 2\nnitties = [2]\n\n[[topic]]\nid = 5\ntitle = \"Food\"\nnitties = [3]\n";

    /// Four chats at the top, and a file in the shared topics' folder.
    fn project(file: &str, text: &str) -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        for t in ["a", "b", "c", "d"] {
            store.create(None, t, "").unwrap();
        }
        let path = dir.path().join(DIR).join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        (dir, store)
    }

    fn file(store: &Store, id: &Id) -> String {
        fs::read_to_string(store.root.join(agents_rel(id))).unwrap()
    }

    #[test]
    fn the_file_leaves_git_with_every_group() {
        let (_d, store) = project(FILE, GROUPS);
        let ch = Topics::load(&store).unwrap();
        assert_eq!(ch, toml::from_str(GROUPS).unwrap());
        assert!(!store.root.join(DIR).join(FILE).exists());
        assert_eq!(fs::read_to_string(path(&store)).unwrap(), GROUPS);
        // One that comes back, from an older clone, changes nothing.
        fs::write(store.root.join(DIR).join(FILE), "").unwrap();
        assert_eq!(Topics::load(&store).unwrap(), ch);
    }

    #[test]
    fn ids_are_numbers_or_safe_names() {
        assert_eq!("12".parse::<Id>().unwrap(), Id::Local(12));
        assert_eq!("n8s".parse::<Id>().unwrap(), Id::Shared("n8s".into()));
        assert_eq!("2026-plan".parse::<Id>().unwrap().to_string(), "2026-plan");
        for bad in ["", "..", ".x", "a/b", "../x", "-x", "a b", "99999999999"] {
            assert!(bad.parse::<Id>().is_err(), "{bad}");
        }
        assert!(Id::shared("12").is_err());
        assert!(toml::from_str::<Topics>("[[topic]]\nid = \"../x\"\nnitties = []\n").is_err());
    }

    #[test]
    fn a_fresh_clone_lists_the_shared_topics_and_stays_clean() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(dir.path())
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap()
        };
        fs::create_dir_all(dir.path().join("origin").join(DIR).join("n8s")).unwrap();
        fs::write(
            dir.path().join("origin").join(agents_rel(&Id::Shared("n8s".into()))),
            "# How it is built\n",
        )
        .unwrap();
        git(&["init", "-q", "origin"]);
        git(&["-C", "origin", "add", "."]);
        git(&[
            "-C",
            "origin",
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "x",
        ]);
        git(&["clone", "-q", "origin", "clone"]);

        let store = Store::init(&dir.path().join("clone")).unwrap();
        let (all, mut ch) = load_synced(&store, 0.5).unwrap();
        assert_eq!(
            ch.list,
            [Topic {
                id: Id::Shared("n8s".into()),
                title: Some("How it is built".into()),
                nitties: vec![]
            }]
        );
        assert_eq!(Topics::title(&ch.list[0], &all), "How it is built");
        // A chat moved there: only the local file says so.
        let n = store.create(None, "a chat", "").unwrap();
        ch.assign(&[(n.id, "a chat".into())], 0.5, &|_, _| Alike::Never);
        ch.move_to(n.id, Some(Id::Shared("n8s".into()))).unwrap();
        ch.save(&store).unwrap();
        assert_eq!(Topics::load(&store).unwrap(), ch);
        assert_eq!(
            fs::read_to_string(path(&store)).unwrap(),
            "[[topic]]\nid = \"n8s\"\nnitties = [1]\n"
        );
        assert_eq!(git(&["-C", "clone", "status", "--porcelain"]), "");
    }

    #[test]
    fn sharing_moves_the_folder_or_makes_one() {
        let (_d, store) = project("1/AGENTS.md", "# How it is built\n\nkept\n");
        fs::write(path(&store), GROUPS).unwrap();
        fs::write(store.root.join(DIR).join("1/HISTORY.md"), "too").unwrap();
        let n8s = share(&store, 1, "n8s").unwrap();
        assert_eq!(file(&store, &n8s), "# How it is built\n\nkept\n");
        assert!(store.root.join(DIR).join("n8s/HISTORY.md").is_file() && !store.root.join(DIR).join("1").exists());
        let food = share(&store, 5, "food").unwrap();
        assert_eq!(file(&store, &food), "# Food\n");
        let groups: Vec<(Id, Vec<NittyId>)> = Topics::load(&store)
            .unwrap()
            .list
            .into_iter()
            .map(|t| (t.id, t.nitties))
            .collect();
        assert_eq!(
            groups,
            [
                (n8s, vec![NittyId(1), NittyId(4)]),
                (Id::Local(2), vec![NittyId(2)]),
                (food, vec![NittyId(3)])
            ]
        );
        for (number, name) in [(2, "n8s"), (2, "7"), (2, "a/b"), (9, "new")] {
            assert!(share(&store, number, name).is_err(), "{number} {name}");
        }
        assert_eq!(Topics::load(&store).unwrap().list.len(), 3);
    }

    #[test]
    fn a_shared_topic_keeps_its_id_when_renamed_and_when_empty() {
        let (_d, store) = project("n8s/AGENTS.md", "# Old\n\ntext\n");
        fs::write(
            path(&store),
            "[[topic]]\nid = \"n8s\"\nnitties = [1]\n\n[[topic]]\nid = 2\nnitties = [2, 3, 4]\n",
        )
        .unwrap();
        let id = Id::Shared("n8s".into());
        let mut ch = Topics::load(&store).unwrap();
        ch.rename(&store, &id, "New title").unwrap();
        assert_eq!(file(&store, &id), "# New title\n\ntext\n");
        let mut ch = Topics::load(&store).unwrap();
        assert_eq!(
            (
                ch.of(NittyId(1)).unwrap().id.clone(),
                ch.of(NittyId(1)).unwrap().title.as_deref()
            ),
            (id.clone(), Some("New title"))
        );
        ch.rename(&store, &id, "").unwrap();
        assert_eq!(file(&store, &id), "# n8s\n\ntext\n");
        ch.move_to(NittyId(1), Some(Id::Local(2))).unwrap();
        ch.save(&store).unwrap();
        assert!(
            Topics::load(&store).unwrap().get(&id).unwrap().nitties.is_empty(),
            "its folder is still there"
        );
        assert_eq!(with_title("no heading\n", "T"), "# T\n\nno heading\n");
    }
}
