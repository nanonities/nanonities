//! `n8s find`: passages of earlier conversations that a line of the user
//! refers to. Pure: the chats come in, in the order they are looked through,
//! and the passages come out. No model is called; how alike two texts are is
//! given.

use crate::domain::nitty::NittyId;
use crate::domain::search::{Text, lower};
use std::collections::BTreeMap;

/// A passage, in characters: long enough to have a subject of its own.
const PASSAGE: usize = 500;
/// What is shown of it.
const EXCERPT: usize = 240;
/// The passages given, and those of one chat among them. Starting values.
const MOST: usize = 5;
const PER_CHAT: usize = 2;
/// From here on a passage without the words is alike enough. Higher than what
/// keeps a line in its chat: here a wrong one is worse than none. About 6% of
/// the lines of other projects find a passage in this one's chats.
const ALIKE: f32 = 0.68;
/// A passage of fewer words is alike by accident ("y return").
const ALIKE_WORDS: usize = 6;

/// A chat to look in.
#[derive(Debug, Clone)]
pub struct Source {
    pub id: NittyId,
    pub title: String,
    pub passages: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub id: NittyId,
    pub title: String,
    pub excerpt: String,
    /// It does not hold all the words: it is only alike.
    pub alike: bool,
}

/// `text` in passages: whole lines, as many as fit; a longer line is cut
/// between words.
pub fn passages(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut now = String::new();
    let mut held = 0;
    for line in text.lines() {
        for (i, word) in line.split_whitespace().enumerate() {
            let len = word.chars().count() + 1;
            // A line that fits in a passage is not cut in two.
            let whole = if i == 0 { line.trim().chars().count() + 1 } else { len };
            if held > 0 && (held + len > PASSAGE || (whole <= PASSAGE && held + whole > PASSAGE)) {
                out.push(std::mem::take(&mut now));
                held = 0;
            }
            if held > 0 {
                now.push(' ');
            }
            now.push_str(word);
            held += len;
        }
    }
    if !now.is_empty() {
        out.push(now);
    }
    out
}

/// The passages for `query`: first those that hold all its words, in the
/// order of `sources`, then those that are only alike, the most alike first.
/// A word in the chat's title counts for each of its passages. `scores` says
/// how alike each text is to the query, where it is known; without a model it
/// gives nothing, and only words count.
pub fn find(sources: &[Source], query: &str, scores: impl FnOnce(&[String]) -> Option<Vec<Option<f32>>>) -> Vec<Found> {
    let words: Vec<Vec<char>> = query
        .split_whitespace()
        .map(|w| w.chars().map(lower).collect())
        .collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut picked = Picked::default();
    let mut rest: Vec<(&Source, &String)> = Vec::new();
    for s in sources {
        let title = Text::new(&s.title);
        let in_title = words.iter().filter(|w| title.find(w).is_some()).count();
        // By passage: how many of the words are in it, and where the first is.
        let mut hits: Vec<(usize, usize, usize)> = Vec::new();
        for (i, p) in s.passages.iter().enumerate() {
            let text = Text::new(p);
            let places: Vec<Option<usize>> = words.iter().map(|w| text.find(w)).collect();
            let all = words
                .iter()
                .zip(&places)
                .all(|(w, at)| at.is_some() || title.find(w).is_some());
            match places.iter().flatten().min() {
                Some(at) if all => hits.push((places.iter().flatten().count(), i, *at)),
                _ if crate::domain::text::words(p) >= ALIKE_WORDS => rest.push((s, p)),
                _ => {}
            }
        }
        // Said last counts more: it may have replaced what was said before.
        hits.sort_by_key(|(count, i, _)| std::cmp::Reverse((*count, *i)));
        if hits.is_empty() && in_title == words.len() {
            let first = s.passages.first().map_or("", String::as_str);
            picked.take(s, first, 0, false);
        }
        for (_, i, at) in hits {
            picked.take(s, &s.passages[i], at, false);
        }
    }
    if picked.out.len() < MOST && !rest.is_empty() {
        let texts: Vec<String> = rest.iter().map(|(_, p)| (*p).clone()).collect();
        let scores = scores(&texts).unwrap_or_default();
        let mut alike: Vec<(f32, (&Source, &String))> = scores
            .into_iter()
            .zip(rest)
            .filter_map(|(s, r)| Some((s.filter(|s| *s >= ALIKE)?, r)))
            .collect();
        // Stable: of two as alike, the nearer chat's is first.
        alike.sort_by(|a, b| b.0.total_cmp(&a.0));
        for (_, (s, p)) in alike {
            picked.take(s, p, 0, true);
        }
    }
    picked.out
}

#[derive(Default)]
struct Picked {
    out: Vec<Found>,
    of: BTreeMap<NittyId, usize>,
}

impl Picked {
    fn take(&mut self, s: &Source, passage: &str, at: usize, alike: bool) {
        let of = self.of.entry(s.id).or_default();
        let excerpt = Text::new(passage).excerpt(at, EXCERPT);
        // A seed or a return repeats what another chat said.
        if self.out.len() >= MOST || *of >= PER_CHAT || self.out.iter().any(|f| f.excerpt == excerpt) {
            return;
        }
        *of += 1;
        self.out.push(Found {
            id: s.id,
            title: s.title.clone(),
            excerpt,
            alike,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(id: u32, title: &str, passages: &[&str]) -> Source {
        Source {
            id: NittyId(id),
            title: title.into(),
            passages: passages.iter().map(|p| p.to_string()).collect(),
        }
    }

    fn ids(found: &[Found]) -> Vec<(u32, bool)> {
        found.iter().map(|f| (f.id.0, f.alike)).collect()
    }

    #[test]
    fn all_the_words_first_in_the_order_given_then_what_is_alike() {
        let chats = [
            source(7, "Bar", &["the bar is teal", "nothing here"]),
            source(3, "Colours", &["a bar", "we took TEAL for the bar"]),
            source(9, "Other", &["the bar has a kind of green", "green"]),
        ];
        let green = |t: &[String]| {
            Some(
                t.iter()
                    .map(|t| Some(if t.contains("green") { 0.8 } else { 0.4 }))
                    .collect(),
            )
        };
        assert_eq!(
            ids(&find(&chats, "teal bar", green)),
            [(7, false), (3, false), (9, true)]
        );
        assert_eq!(ids(&find(&chats, "teal bar", |_| None)), [(7, false), (3, false)]);
        assert_eq!(ids(&find(&chats, "took", |_| None)), [(3, false)]);
        assert_eq!(find(&chats, "purple", |_| None), []);
        assert_eq!(find(&chats, " ", green), []);
    }

    #[test]
    fn a_word_in_the_title_counts_and_a_title_alone_is_enough() {
        let chats = [source(1, "Status bar", &["first", "it is teal"])];
        let of = |q: &str| {
            find(&chats, q, |_| None)
                .into_iter()
                .map(|f| f.excerpt)
                .collect::<Vec<_>>()
        };
        assert_eq!(of("status teal"), ["it is teal"]);
        assert_eq!(of("status bar"), ["first"]);
        assert!(of("status purple").is_empty());
    }

    #[test]
    fn few_of_each_chat_the_last_said_first_and_nothing_twice() {
        let many: Vec<String> = (0..9).map(|i| format!("teal {i}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let chats: Vec<Source> = (1..=4).map(|id| source(id, "t", &many)).collect();
        let found = find(&chats[..1], "teal", |_| None);
        assert_eq!(
            found.iter().map(|f| f.excerpt.as_str()).collect::<Vec<_>>(),
            ["teal 8", "teal 7"]
        );
        // The others say what the first one said.
        assert_eq!(
            ids(&find(&chats, "teal", |_| None)),
            [(1, false), (1, false), (2, false), (2, false), (3, false)]
        );
    }

    #[test]
    fn passages_keep_lines_whole_and_cut_the_long_ones() {
        assert!(passages(" \n\n").is_empty());
        assert_eq!(passages("one\n\n  two  words\n"), ["one two words"]);
        let line = "word ".repeat(70);
        assert_eq!(passages(&format!("{line}\n{line}")).len(), 2);
        let long = passages(&"word ".repeat(400));
        assert_eq!(long.len(), 4);
        assert!(long.iter().all(|p| p.chars().count() <= PASSAGE));
        assert_eq!(long.join(" ").split(' ').count(), 400);
    }
}
