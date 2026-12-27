//! How alike a line is to its own conversation and to every other chat: the
//! two scores that decide whether it leaves (`classify::leaves`), and the
//! others where it goes.

use crate::app::conversation::turns_of;
use crate::domain::classify;
use crate::domain::config::ShiftCfg;
use crate::domain::nitty::{Nitty, NittyId};
use crate::domain::turn::Turn;
use crate::store::embedding::{self, Alike};
use crate::store::{Store, flow};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// Transcripts are read by so many threads: most of the time is their parsing.
const READERS: usize = 4;

/// The time for one line, shared by all that is asked for it.
#[derive(Debug, Clone, Copy)]
pub struct Until(Instant);

impl Until {
    pub fn for_a_line() -> Until {
        Until(Instant::now() + embedding::FOR_A_LINE)
    }

    fn left(self) -> Duration {
        self.0.saturating_duration_since(Instant::now())
    }

    /// How alike `line` is to each of `texts`, of which the first `need` are
    /// waited for and must be known.
    pub fn scores(self, line: &str, texts: &[String], need: usize) -> Option<Vec<Option<f32>>> {
        match embedding::scores(line, texts, need, self.left()) {
            Alike::Scores(s) if s.iter().take(need).all(Option::is_some) => Some(s),
            _ => None,
        }
    }
}

/// What is compared of a chat.
#[derive(Debug, Clone)]
pub struct Chat {
    pub id: NittyId,
    /// The chats it goes on with: those above it, and the one it was typed in.
    pub before: Vec<NittyId>,
    pub level: usize,
    pub title: String,
    pub prompts: Vec<String>,
    /// The prompts that say by themselves what they are about: no answer, no
    /// line that points back, no closing request.
    pub subjects: Vec<String>,
}

/// Every chat of the project.
#[derive(Debug, Default)]
pub struct Chats(Vec<Chat>);

/// The scores of a line.
#[derive(Debug)]
pub struct Scored {
    /// The best in its own conversation.
    pub home: f32,
    /// The best of each other chat, where one is known, shallow chats first.
    pub others: Vec<(NittyId, f32)>,
    /// Whether every text of the others was scored too.
    pub whole: bool,
}

/// What a line is compared to, to be scored.
#[derive(Debug)]
pub struct Question {
    /// Its own conversation first, `need` of them, then the other chats.
    pub texts: Vec<String>,
    pub need: usize,
    /// The chats of the other texts.
    of: Vec<NittyId>,
}

impl Question {
    /// None when not all of its own conversation is scored.
    pub fn answered(self, mut scores: Vec<Option<f32>>) -> Option<Scored> {
        let elsewhere = scores.split_off(self.need.min(scores.len()));
        let whole = elsewhere.iter().all(Option::is_some);
        let mut others: Vec<(NittyId, f32)> = Vec::new();
        for (id, s) in self.of.into_iter().zip(elsewhere) {
            let Some(s) = s else { continue };
            // A chat's texts are next to each other.
            match others.last_mut() {
                Some((last, best)) if *last == id => *best = best.max(s),
                _ => others.push((id, s)),
            }
        }
        let home = scores.into_iter().collect::<Option<Vec<f32>>>()?;
        let home = home.into_iter().reduce(f32::max)?;
        Some(Scored { home, others, whole })
    }
}

impl Scored {
    pub fn other(&self) -> Option<f32> {
        self.others.iter().map(|(_, s)| *s).reduce(f32::max)
    }

    pub fn leaves(&self, over: bool, cfg: &ShiftCfg) -> bool {
        crate::domain::classify::leaves(self.home, self.other(), over, cfg)
    }
}

impl Chats {
    pub fn read(store: &Store) -> crate::store::Result<Chats> {
        let all = store.all()?;
        let size = all.len().div_ceil(READERS).max(1);
        let chats = std::thread::scope(|scope| {
            let readers: Vec<_> = all
                .chunks(size)
                .map(|some| scope.spawn(move || some.iter().map(|n| chat(store, n)).collect::<Vec<_>>()))
                .collect();
            readers.into_iter().flat_map(|r| r.join().unwrap_or_default()).collect()
        });
        Ok(Chats::new(chats))
    }

    pub fn new(mut chats: Vec<Chat>) -> Chats {
        // A tie goes to the deeper, then the newer.
        chats.sort_by_key(|c| (c.level, c.id));
        Chats(chats)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Chat> {
        self.0.iter()
    }

    /// `id` and the chats it goes on with, and those they go on with.
    pub fn conversation(&self, id: NittyId) -> BTreeSet<NittyId> {
        let mut out = BTreeSet::from([id]);
        let mut todo = vec![id];
        while let Some(id) = todo.pop() {
            let before = self.0.iter().find(|c| c.id == id).map(|c| c.before.as_slice());
            todo.extend(before.unwrap_or_default().iter().filter(|b| out.insert(**b)));
        }
        out
    }

    /// The titles and prompts of the conversation of `id`, then `more`: what
    /// `line` typed in it is compared to.
    pub fn home(&self, id: NittyId, line: &str, more: impl IntoIterator<Item = String>) -> Vec<String> {
        let own = self.conversation(id);
        let said = self.0.iter().filter(|c| own.contains(&c.id)).flat_map(texts);
        let mut seen = BTreeSet::new();
        said.cloned()
            .chain(more)
            .map(|t| t.trim().to_string())
            .filter(|t| compared(t, line) && seen.insert(t.clone()))
            .collect()
    }

    /// The scores of `line`, typed in `id`; `home` is what [`Chats::home`]
    /// gave. None when not all of it could be scored: the line stays then.
    pub fn score(&self, id: NittyId, line: &str, home: Vec<String>, until: Until) -> Option<Scored> {
        if home.is_empty() {
            return None;
        }
        let asked = self.question(id, line, home, |_| true);
        let scores = until.scores(line, &asked.texts, asked.need)?;
        asked.answered(scores)
    }

    /// What [`Chats::score`] asks. Of the other chats, those that `among` takes.
    pub fn question(&self, id: NittyId, line: &str, home: Vec<String>, among: impl Fn(NittyId) -> bool) -> Question {
        let own = self.conversation(id);
        let (need, mut all) = (home.len(), home);
        let mut of = Vec::new();
        for c in self.0.iter().filter(|c| !own.contains(&c.id) && among(c.id)) {
            for t in texts(c).filter(|t| compared(t, line)) {
                of.push(c.id);
                all.push(t.clone());
            }
        }
        Question { texts: all, need, of }
    }
}

pub fn texts(c: &Chat) -> impl Iterator<Item = &String> {
    std::iter::once(&c.title).chain(&c.prompts)
}

/// The harness may have recorded the line already, and a chat may be named
/// after it: it is not compared to itself.
fn compared(text: &str, line: &str) -> bool {
    !text.trim().is_empty() && text.trim() != line.trim()
}

fn chat(store: &Store, n: &Nitty) -> Chat {
    let turns = turns_of(store, n);
    Chat {
        id: n.id,
        before: n.ancestors.iter().copied().chain(flow::from(n)).collect(),
        level: n.level(),
        title: n.title.clone(),
        subjects: subjects(&turns),
        prompts: turns.into_iter().map(|t| t.prompt).collect(),
    }
}

fn subjects(turns: &[Turn]) -> Vec<String> {
    let mut out = Vec::new();
    let mut reply: Option<String> = None;
    for t in turns {
        // The first line answers a chat that is not this one.
        let answers = match &reply {
            Some(reply) => classify::is_answer(&t.prompt, reply) || classify::is_yes_no(&t.prompt, reply),
            None => classify::is_yes_no(&t.prompt, "?"),
        };
        let reply_text = reply.as_deref().unwrap_or_default();
        if !answers && !classify::is_closing(&t.prompt) && !classify::points_back(&t.prompt, reply_text) {
            out.push(t.prompt.clone());
        }
        reply = Some(t.reply());
    }
    out
}

/// The last turn of a chat, without the one that `line` began: some harnesses
/// record a line before it is cut.
pub fn last_turn(store: &Store, n: &Nitty, line: &str) -> Option<Turn> {
    let mut turns = turns_of(store, n);
    turns.pop_if(|t| t.prompt.contains(line.trim()));
    turns.pop()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: u32, before: &[u32], prompts: &[&str]) -> Chat {
        Chat {
            id: NittyId(id),
            before: before.iter().copied().map(NittyId).collect(),
            level: before.len(),
            title: format!("title {id}"),
            prompts: prompts.iter().map(ToString::to_string).collect(),
            subjects: prompts.iter().map(ToString::to_string).collect(),
        }
    }

    #[test]
    fn a_conversation_holds_the_chats_above_and_those_it_was_typed_in() {
        // 5 is under 2, and was typed in 4, which was typed in 3.
        let chats = Chats::new(vec![
            chat(1, &[], &[]),
            chat(2, &[], &["two"]),
            chat(3, &[], &["three"]),
            chat(4, &[3], &["four"]),
            chat(5, &[2, 4], &["five", "the line"]),
        ]);
        let ids: Vec<u32> = chats.conversation(NittyId(5)).iter().map(|i| i.0).collect();
        assert_eq!(ids, [2, 3, 4, 5]);
        assert_eq!(chats.conversation(NittyId(1)).len(), 1);
        let home = chats.home(NittyId(4), "the line", ["four".into(), " ".into(), "a reply".into()]);
        assert_eq!(home, ["title 3", "three", "title 4", "four", "a reply"]);
        let home = chats.home(NittyId(5), " the line ", []);
        assert!(!home.contains(&"the line".to_string()));
    }

    #[test]
    fn the_best_other_chat_counts() {
        let s = Scored {
            home: 0.5,
            others: vec![(NittyId(1), 0.4), (NittyId(2), 0.7)],
            whole: true,
        };
        assert_eq!(s.other(), Some(0.7));
        assert!(s.leaves(false, &ShiftCfg::default()));
    }
}
