//! Topics: groups of top-level nitties that the embedding makes by
//! similarity (composer point 4). A topic is not a nitty: no session,
//! no seed. The grouping is a shared decision, tracked by git (Shared
//! knowledge point 7): `nanonities/topics/topics.toml` from the
//! project's root, and each topic's decisions in
//! `nanonities/topics/<id>/AGENTS.md`.
//!
//! The groups stay still (composer proposed point 6): a new top-level
//! nitty joins the nearest topic when it is close enough, or opens a new
//! one; nothing regroups by itself; a nitty moves by hand (`n8s topic
//! move`). A topic takes the title of its first nitty until renamed.

use crate::classify;
use crate::nitty::{AGENTS, Nitty, Store};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const FILE: &str = "topics.toml";
/// What topics were called, in file and folder names, until 2026-12-23.
const OLD_FILE: &str = "channels.toml";
const OLD_DIR: &str = "nanonities/channels";
/// The topics' folder, from the project's root: outside `.nanonities/`,
/// which git ignores.
pub const DIR: &str = "nanonities/topics";

/// Where the topics are kept.
pub fn path(store: &Store) -> PathBuf {
    store.root.join(DIR).join(FILE)
}

/// Topic `id`'s shared file, relative to the project's root.
pub fn agents_rel(id: u32) -> PathBuf {
    Path::new(DIR).join(id.to_string()).join(AGENTS)
}

/// The shared file of the topic nitty `n` is in (through its top-level
/// ancestor), relative to the project's root, whether or not it exists.
pub fn agents_of(store: &Store, n: &Nitty) -> Option<PathBuf> {
    let top = n.ancestors.first().copied().unwrap_or(n.id);
    let ch = Topics::load(store).ok()?;
    ch.of(top).map(|c| agents_rel(c.id))
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Topics {
    #[serde(default, rename = "topic", alias = "channel")]
    pub list: Vec<Topic>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Topic {
    pub id: u32,
    /// Set by a rename; else the first nitty's title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Top-level nitty ids, in the order they joined.
    pub nitties: Vec<u32>,
}

/// Moves once what was kept under the old names: the tracked folder with
/// each topic's file, or before that a file under `.nanonities/`.
fn move_old(store: &Store) -> Result<()> {
    let new_dir = store.root.join(DIR);
    let old_dir = store.root.join(OLD_DIR);
    let path = path(store);
    if old_dir.join(OLD_FILE).is_file() {
        if new_dir.exists() {
            fs::rename(old_dir.join(OLD_FILE), &path)?;
        } else {
            fs::rename(&old_dir, &new_dir)?;
            fs::rename(new_dir.join(OLD_FILE), &path)?;
        }
    } else if store.dir().join(OLD_FILE).is_file() {
        fs::create_dir_all(&new_dir)?;
        fs::rename(store.dir().join(OLD_FILE), &path)?;
    }
    Ok(())
}

/// A scorer: the cosine of a text against each of some texts, or none
/// when there is no model.
pub type Score<'a> = &'a dyn Fn(&str, &[String]) -> Option<Vec<f32>>;

impl Topics {
    pub fn load(store: &Store) -> Result<Topics> {
        let path = path(store);
        if !path.exists() {
            move_old(store)?;
        }
        if !path.exists() {
            return Ok(Topics::default());
        }
        let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("reading {}", path.display()))
    }

    pub fn save(&self, store: &Store) -> Result<()> {
        let path = path(store);
        fs::create_dir_all(path.parent().expect("has a parent"))?;
        fs::write(&path, toml::to_string(self)?).with_context(|| format!("writing {}", path.display()))
    }

    /// The topic a top-level nitty belongs to.
    pub fn of(&self, nitty: u32) -> Option<&Topic> {
        self.list.iter().find(|c| c.nitties.contains(&nitty))
    }

    pub fn get(&self, id: u32) -> Option<&Topic> {
        self.list.iter().find(|c| c.id == id)
    }

    /// A topic's title: its rename, else its first nitty's title.
    pub fn title(c: &Topic, all: &[Nitty]) -> String {
        c.title.clone().unwrap_or_else(|| {
            c.nitties
                .first()
                .and_then(|id| all.iter().find(|n| n.id == *id))
                .map_or_else(|| format!("topic {}", c.id), |n| n.meta.title.clone())
        })
    }

    fn next_id(&self) -> u32 {
        self.list.iter().map(|c| c.id).max().unwrap_or(0) + 1
    }

    /// Puts every top-level nitty in a topic. `tops` are their ids and
    /// what each is about (`classify::about`). A nitty already in a topic
    /// stays there; a new one joins the topic holding its most similar
    /// nitty when that reaches `above`, else opens a topic. Gone nitties
    /// leave; an empty topic goes. Whether anything changed.
    pub fn assign(&mut self, tops: &[(u32, String)], above: f32, score: Score) -> bool {
        let before = self.clone();
        for c in &mut self.list {
            c.nitties.retain(|id| tops.iter().any(|(t, _)| t == id));
        }
        self.list.retain(|c| !c.nitties.is_empty());
        for (id, about) in tops {
            if self.of(*id).is_some() {
                continue;
            }
            let members: Vec<(usize, String)> = self
                .list
                .iter()
                .enumerate()
                .flat_map(|(k, c)| {
                    c.nitties.iter().filter_map(move |m| tops.iter().find(|(t, _)| t == m).map(|(_, a)| (k, a.clone())))
                })
                .collect();
            let texts: Vec<String> = members.iter().map(|(_, a)| a.clone()).collect();
            let best = if texts.is_empty() { None } else { score(about, &texts) }.and_then(|scores| {
                let mut best: Option<(usize, f32)> = None;
                for ((k, _), s) in members.iter().zip(scores) {
                    if s >= above && best.is_none_or(|(_, b)| s > b) {
                        best = Some((*k, s));
                    }
                }
                best.map(|(k, _)| k)
            });
            match best {
                Some(k) => self.list[k].nitties.push(*id),
                None => {
                    let c = Topic { id: self.next_id(), title: None, nitties: vec![*id] };
                    self.list.push(c);
                }
            }
        }
        *self != before
    }

    /// Moves a top-level nitty into topic `to`, or into a new topic.
    /// Returns the topic it is in now.
    pub fn move_to(&mut self, nitty: u32, to: Option<u32>) -> Result<u32> {
        if let Some(to) = to
            && self.get(to).is_none()
        {
            bail!("no topic {to}");
        }
        if self.of(nitty).is_none() {
            bail!("nitty {nitty} is not in a topic: only a top-level nitty is");
        }
        for c in &mut self.list {
            c.nitties.retain(|id| *id != nitty);
        }
        let to = match to {
            Some(to) => to,
            None => {
                let id = self.next_id();
                self.list.push(Topic { id, title: None, nitties: Vec::new() });
                id
            }
        };
        self.list.iter_mut().find(|c| c.id == to).expect("checked").nitties.push(nitty);
        self.list.retain(|c| !c.nitties.is_empty());
        Ok(to)
    }

    pub fn rename(&mut self, topic: u32, title: &str) -> Result<()> {
        let c = self.list.iter_mut().find(|c| c.id == topic).with_context(|| format!("no topic {topic}"))?;
        let title = title.trim();
        c.title = (!title.is_empty()).then(|| title.to_string());
        Ok(())
    }
}

/// The topics with every top-level nitty in one, saved when that
/// changed. The model is loaded only when a new nitty has to be placed.
pub fn sync(store: &Store, all: &[Nitty], above: f32) -> Result<Topics> {
    let tops_of = |all: &[Nitty]| -> Vec<(u32, String)> {
        let tops = all.iter().filter(|n| n.ancestors.is_empty());
        tops.map(|n| (n.id, classify::about(&n.meta.title, &n.seed))).collect()
    };
    let tops = tops_of(all);
    let mut ch = Topics::load(store)?;
    let settled = tops.iter().all(|(id, _)| ch.of(*id).is_some())
        && ch.list.iter().all(|c| c.nitties.iter().all(|m| tops.iter().any(|(t, _)| t == m)));
    if settled {
        return Ok(ch);
    }
    // Two sidebars may sync at once: the second sees the first's groups.
    let lock = fs::File::create(store.dir().join("lock"))?;
    lock.lock()?;
    // Read again: a chat may have moved to or from the top meanwhile.
    let tops = tops_of(&store.all()?);
    ch = Topics::load(store)?;
    let score = |text: &str, texts: &[String]| classify::scores(text, texts).ok();
    if ch.assign(&tops, above, &score) {
        ch.save(store)?;
    }
    Ok(ch)
}

/// Every nitty, and the topics synced with them.
pub fn load_synced(store: &Store, above: f32) -> Result<(Vec<Nitty>, Topics)> {
    let all = store.all()?;
    let ch = sync(store, &all, above)?;
    Ok((all, ch))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Texts score 1 against texts sharing their first word, 0 otherwise.
    fn first_word(text: &str, texts: &[String]) -> Option<Vec<f32>> {
        let w = |t: &str| t.split_whitespace().next().unwrap_or("").to_string();
        Some(texts.iter().map(|t| if w(t) == w(text) { 1.0 } else { 0.0 }).collect())
    }

    fn tops(list: &[(u32, &str)]) -> Vec<(u32, String)> {
        list.iter().map(|(id, t)| (*id, t.to_string())).collect()
    }

    #[test]
    fn a_new_nitty_joins_the_nearest_topic_or_opens_one() {
        let mut ch = Topics::default();
        let t = tops(&[(1, "rust parser"), (2, "cooking pasta"), (3, "rust lexer"), (4, "garden roses")]);
        assert!(ch.assign(&t, 0.5, &first_word));
        let groups: Vec<Vec<u32>> = ch.list.iter().map(|c| c.nitties.clone()).collect();
        assert_eq!(groups, [vec![1, 3], vec![2], vec![4]]);
        assert_eq!(ch.list.iter().map(|c| c.id).collect::<Vec<_>>(), [1, 2, 3]);
        assert!(!ch.assign(&t, 0.5, &first_word), "nothing new, nothing changes");
    }

    #[test]
    fn groups_stay_still() {
        let mut ch = Topics::default();
        ch.assign(&tops(&[(1, "rust parser"), (2, "cooking pasta")]), 0.5, &first_word);
        ch.move_to(2, Some(1)).unwrap();
        assert_eq!(ch.list.len(), 1, "the emptied topic goes");
        // A scorer that would now split them changes nothing already placed.
        let never = |_: &str, texts: &[String]| Some(vec![0.0; texts.len()]);
        assert!(!ch.assign(&tops(&[(1, "rust parser"), (2, "cooking pasta")]), 0.5, &never));
        assert_eq!(ch.of(2).unwrap().id, 1);
    }

    #[test]
    fn without_a_model_each_nitty_is_its_own_topic() {
        let mut ch = Topics::default();
        let none = |_: &str, _: &[String]| None;
        ch.assign(&tops(&[(1, "rust parser"), (2, "rust lexer")]), 0.5, &none);
        assert_eq!(ch.list.len(), 2);
    }

    #[test]
    fn a_gone_nitty_leaves_and_moves_and_renames_are_checked() {
        let mut ch = Topics::default();
        ch.assign(&tops(&[(1, "rust a"), (2, "rust b"), (3, "pasta")]), 0.5, &first_word);
        assert!(ch.assign(&tops(&[(1, "rust a"), (3, "pasta")]), 0.5, &first_word));
        assert_eq!(ch.list[0].nitties, [1]);
        assert!(ch.move_to(9, None).is_err());
        assert!(ch.move_to(1, Some(9)).is_err());
        let new = ch.move_to(1, None).unwrap();
        assert_eq!(ch.of(1).unwrap().id, new);
        ch.rename(new, "Parsers").unwrap();
        assert_eq!(ch.get(new).unwrap().title.as_deref(), Some("Parsers"));
        ch.rename(new, " ").unwrap();
        assert_eq!(ch.get(new).unwrap().title, None, "an empty rename goes back to the first title");
    }

    #[test]
    fn sync_saves_and_the_title_is_the_first_nittys() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let a = store.create(None, "first", "").unwrap();
        store.create(Some(a.id), "child", "").unwrap();
        let all = store.all().unwrap();
        let mut ch = Topics::default();
        let none = |_: &str, _: &[String]| None;
        let t: Vec<(u32, String)> = all.iter().filter(|n| n.ancestors.is_empty()).map(|n| (n.id, n.meta.title.clone())).collect();
        ch.assign(&t, 0.5, &none);
        ch.save(&store).unwrap();
        let back = Topics::load(&store).unwrap();
        assert_eq!(back, ch);
        assert_eq!(back.list.len(), 1, "a child is never a topic's member");
        assert_eq!(Topics::title(&back.list[0], &all), "first");
        // Already settled: sync needs no model.
        assert_eq!(sync(&store, &all, 0.5).unwrap(), ch);
        assert!(dir.path().join("nanonities/topics/topics.toml").is_file(), "tracked, outside .nanonities/");
        let child = all.iter().find(|n| n.meta.title == "child").unwrap();
        assert_eq!(agents_of(&store, child), Some(PathBuf::from("nanonities/topics/1/AGENTS.md")));
    }

    #[test]
    fn the_old_names_move_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        fs::write(store.dir().join(OLD_FILE), "[[channel]]\nid = 3\nnitties = [1]\n").unwrap();
        let ch = Topics::load(&store).unwrap();
        assert_eq!(ch.of(1).map(|c| c.id), Some(3));
        assert!(!store.dir().join(OLD_FILE).exists());
        assert_eq!(Topics::load(&store).unwrap(), ch);

        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let old = dir.path().join(OLD_DIR);
        fs::create_dir_all(old.join("3")).unwrap();
        fs::write(old.join(OLD_FILE), "[[channel]]\nid = 3\nnitties = [1]\n").unwrap();
        fs::write(old.join("3/AGENTS.md"), "kept").unwrap();
        assert_eq!(Topics::load(&store).unwrap().of(1).map(|c| c.id), Some(3));
        assert!(!old.exists());
        assert_eq!(fs::read_to_string(dir.path().join(agents_rel(3))).unwrap(), "kept");
    }
}
