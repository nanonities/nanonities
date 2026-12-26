//! Search over titles, seeds, returns and what was said. Pure: the texts come
//! in, the hits come out, in order. No index: every search reads everything
//! given.

use crate::domain::nitty::NittyId;

/// How long an excerpt is on the command line, in characters. A starting
/// value.
pub const EXCERPT: usize = 72;

/// Where a chat matched, in the order hits are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Field {
    Title,
    Seed,
    Return,
    /// The user's prompts and the replies.
    Said,
}

impl Field {
    pub fn name(self) -> &'static str {
        match self {
            Field::Title => "title",
            Field::Seed => "seed",
            Field::Return => "return",
            Field::Said => "said",
        }
    }
}

/// A text on one line, and the same in lower case, character by character,
/// so a place in one is the same place in the other.
#[derive(Debug, Clone)]
pub(crate) struct Text {
    chars: Vec<char>,
    lower: Vec<char>,
}

pub(crate) fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

impl Text {
    pub(crate) fn new(text: &str) -> Text {
        let chars: Vec<char> = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
        let lower = chars.iter().copied().map(lower).collect();
        Text { chars, lower }
    }

    pub(crate) fn find(&self, word: &[char]) -> Option<usize> {
        self.lower.windows(word.len()).position(|w| w == word)
    }

    /// `width` characters at most, with the place `at` near the start.
    pub(crate) fn excerpt(&self, at: usize, width: usize) -> String {
        let n = self.chars.len();
        let start = at.saturating_sub(width / 4).min(n.saturating_sub(width));
        let end = (start + width).min(n);
        let mut out = self.chars[start..end].to_vec();
        if start > 0
            && let Some(c) = out.first_mut()
        {
            *c = '…';
        }
        if end < n
            && let Some(c) = out.last_mut()
        {
            *c = '…';
        }
        out.into_iter().collect()
    }
}

/// What is searched of one chat.
#[derive(Debug, Clone)]
pub struct Doc {
    pub id: NittyId,
    title: Text,
    seed: Text,
    ret: Text,
    said: Text,
}

impl Doc {
    pub fn new(id: NittyId, title: &str, seed: &str, ret: &str) -> Doc {
        Doc {
            id,
            title: Text::new(title),
            seed: Text::new(seed),
            ret: Text::new(ret),
            said: Text::new(""),
        }
    }

    /// The same chat, with its prompts and replies to search in too.
    pub fn with_said(self, said: &str) -> Doc {
        Doc {
            said: Text::new(said),
            ..self
        }
    }

    /// Each word counts where it is found first; the chat matched in the
    /// last of these places, which is what the excerpt shows.
    fn matches(&self, words: &[Vec<char>], width: usize) -> Option<Hit> {
        let fields = [
            (Field::Title, &self.title),
            (Field::Seed, &self.seed),
            (Field::Return, &self.ret),
            (Field::Said, &self.said),
        ];
        let mut last: Option<(Field, &Text, usize)> = None;
        for word in words {
            let found = fields.iter().find_map(|(f, t)| Some((*f, *t, t.find(word)?)))?;
            if last.is_none_or(|l| found.0 > l.0) {
                last = Some(found);
            }
        }
        let (field, text, at) = last?;
        Some(Hit {
            id: self.id,
            title: self.title.chars.iter().collect(),
            field,
            excerpt: text.excerpt(at, width),
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub id: NittyId,
    pub title: String,
    pub field: Field,
    pub excerpt: String,
}

/// The chats that hold every word of `query`, ignoring case: matched in the
/// title first, then in the seed, in the return, in what was said; the newest
/// first in each. Nothing for an empty query.
pub fn search(docs: &[Doc], query: &str, width: usize) -> Vec<Hit> {
    let words: Vec<Vec<char>> = query
        .split_whitespace()
        .map(|w| w.chars().map(lower).collect())
        .collect();
    let mut hits: Vec<Hit> = docs.iter().filter_map(|d| d.matches(&words, width)).collect();
    hits.sort_by_key(|h| (h.field, std::cmp::Reverse(h.id)));
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(docs: &[Doc], query: &str) -> Vec<(NittyId, Field)> {
        search(docs, query, 40).into_iter().map(|h| (h.id, h.field)).collect()
    }

    #[test]
    fn titles_then_seeds_then_returns_the_newest_first() {
        let docs = [
            Doc::new(NittyId(1), "The tmux socket", "", ""),
            Doc::new(NittyId(2), "a", "about TMUX", ""),
            Doc::new(NittyId(3), "b", "", "Decided: tmux"),
            Doc::new(NittyId(4), "c", "tmux", "tmux"),
            Doc::new(NittyId(5), "Tmux again", "tmux", ""),
            Doc::new(NittyId(6), "other", "other", "other"),
        ];
        use Field::*;
        assert_eq!(
            found(&docs, "tmux"),
            [
                (NittyId(5), Title),
                (NittyId(1), Title),
                (NittyId(4), Seed),
                (NittyId(2), Seed),
                (NittyId(3), Return)
            ]
        );
        assert_eq!(found(&docs, "  "), []);
        assert_eq!(found(&docs, "nowhere"), []);
    }

    #[test]
    fn what_was_said_ranks_last_even_when_newer() {
        let docs = [
            Doc::new(NittyId(1), "a", "", "tmux"),
            Doc::new(NittyId(2), "tmux", "", "").with_said("tmux"),
            Doc::new(NittyId(3), "b", "about panes", "").with_said("then tmux"),
            Doc::new(NittyId(4), "c", "", "").with_said("no match"),
        ];
        use Field::*;
        assert_eq!(
            found(&docs, "tmux"),
            [(NittyId(2), Title), (NittyId(1), Return), (NittyId(3), Said)]
        );
        assert_eq!(found(&docs, "tmux panes"), [(NittyId(3), Said)]);
    }

    #[test]
    fn every_word_must_match_in_any_order_and_place() {
        let docs = [
            Doc::new(NittyId(1), "Rust build", "fix the linker", "done È"),
            Doc::new(NittyId(2), "Rust", "", ""),
        ];
        assert_eq!(found(&docs, "BUILD rust"), [(NittyId(1), Field::Title)]);
        assert_eq!(found(&docs, "linker rust"), [(NittyId(1), Field::Seed)]);
        assert_eq!(found(&docs, "è rust link"), [(NittyId(1), Field::Return)]);
        assert_eq!(found(&docs, "rust cargo"), []);
    }

    #[test]
    fn the_excerpt_is_one_short_line_around_the_match() {
        let long = format!("{}\n\n  the Needle\n{}", "before ".repeat(30), "after ".repeat(30));
        let docs = [
            Doc::new(NittyId(1), "t", &long, ""),
            Doc::new(NittyId(2), "t", "a\nneedle", ""),
            Doc::new(NittyId(3), "t", &format!("{long} İend"), ""),
        ];
        let hits = search(&docs, "needle", 30);
        assert_eq!(hits[1].excerpt, "a needle");
        let e = &hits[2].excerpt;
        assert!(
            e.contains("the Needle after") && e.starts_with('…') && e.ends_with('…'),
            "{e}"
        );
        assert_eq!(e.chars().count(), 30);
        let end = &search(&docs, "end", 30)[0].excerpt;
        assert!(end.starts_with('…') && end.ends_with("İend"), "{end}");
    }
}
