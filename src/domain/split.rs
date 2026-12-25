//! A line holding several subjects, split at the boundaries the user
//! marked: numbered points or paragraphs, never inside a sentence.
//!
//! The split is conservative: a missed one costs little, a wrong one opens
//! a chat nobody asked for. A paste is never split. Parts about one subject
//! stay together, and so does a part close to one that stays.

use crate::domain::config::ShiftCfg;
use std::fmt;
use std::ops::Range;
use std::str::FromStr;

/// Around a chat's own part, inside the whole line.
const OPEN: &str = ">>>";
const CLOSE: &str = "<<<";
/// The seed's line that explains the marks, and tells that they are there.
pub const NOTE: &str =
    "The line held several subjects: this chat is only about the text between >>> and <<<; other chats have the rest.";

/// Where a line's parts go, as indexes into [`parts`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The parts the current session gets.
    pub here: Vec<usize>,
    /// Each opens a chat.
    pub new: Vec<Vec<usize>>,
}

/// `0,2|1|3`: the current session's parts, then each new chat's.
impl fmt::Display for Plan {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let list = |g: &[usize]| g.iter().map(usize::to_string).collect::<Vec<_>>().join(",");
        write!(f, "{}", list(&self.here))?;
        self.new.iter().try_for_each(|g| write!(f, "|{}", list(g)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BadPlan {
    #[error(transparent)]
    NotAPart(#[from] std::num::ParseIntError),
    #[error("a split without a new part: {0}")]
    NoNewPart(String),
}

impl FromStr for Plan {
    type Err = BadPlan;

    fn from_str(s: &str) -> Result<Plan, BadPlan> {
        let list = |g: &str| {
            g.split(',')
                .filter(|i| !i.is_empty())
                .map(str::parse)
                .collect::<Result<Vec<usize>, _>>()
        };
        let mut groups = s.trim().split('|').map(list);
        let here = groups.next().transpose()?.unwrap_or_default();
        let new = groups.collect::<Result<Vec<_>, _>>()?;
        if new.is_empty() || new.iter().any(Vec::is_empty) {
            return Err(BadPlan::NoNewPart(s.to_string()));
        }
        Ok(Plan { here, new })
    }
}

/// The parts of `message`, as byte ranges in order; none when it is not to
/// be split. The text before the first numbered point, or in a paragraph
/// after the last one, is in no part. A part under `min_words`, or a
/// paragraph that refers back ("it", "then"), joins its neighbour.
pub fn parts(message: &str, min_words: usize) -> Vec<Range<usize>> {
    if is_paste(message) {
        return Vec::new();
    }
    let marks = numbered(message);
    let raw = if marks.len() >= 2 {
        if marks.iter().enumerate().any(|(i, m)| m.1 as usize != i + 1) {
            return Vec::new();
        }
        let last = marks[marks.len() - 1].0;
        let end = paragraphs(&message[last..])
            .first()
            .map_or(message.len(), |p| last + p.end);
        let ends = marks[1..].iter().map(|m| m.0).chain([end]);
        marks.iter().zip(ends).map(|(m, end)| trim(message, m.0..end)).collect()
    } else {
        paragraphs(message)
    };
    let numbered = marks.len() >= 2;
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut short_first = false;
    for r in raw {
        let text = &message[r.clone()];
        let short = crate::domain::text::words(text) < min_words;
        match out.last_mut() {
            Some(prev) if short || short_first || (!numbered && refers_back(text)) => {
                prev.end = r.end;
                short_first = short_first && short;
            }
            _ => {
                short_first = short;
                out.push(r);
            }
        }
    }
    if out.len() < 2 || out.len() > ShiftCfg::SPLIT_MAX_PARTS {
        Vec::new()
    } else {
        out
    }
}

/// Text the user did not type: code, a terminal's output, Markdown from a
/// reply, wrapped or long prose.
fn is_paste(message: &str) -> bool {
    if crate::domain::text::words(message) > ShiftCfg::SPLIT_MAX_WORDS
        || ["```", "**", OPEN, CLOSE, "[Pasted", "[nanonities]"]
            .iter()
            .any(|s| message.contains(s))
        || message
            .chars()
            .any(|c| ('\u{2500}'..='\u{25ff}').contains(&c) || c == '⏺' || c == '❯')
    {
        return true;
    }
    let mut lines = message.lines().peekable();
    while let Some(l) = lines.next() {
        let wrapped = l.chars().count() >= ShiftCfg::SPLIT_WRAP
            && lines
                .peek()
                .is_some_and(|n| !n.trim().is_empty() && mark_at(n.trim_start()).is_none());
        if wrapped || l.starts_with("    ") || l.starts_with(['\t', '>', '|', '#', '<', '/', '!', '$', '{', '}']) {
            return true;
        }
    }
    let (mut plain, mut all) = (0, 0);
    for c in message.chars().filter(|c| !c.is_whitespace()) {
        all += 1;
        plain += usize::from(c.is_alphabetic());
    }
    plain * 10 < all * 8
}

/// The number that opens `text` as a point: `1. x`, `2) x`.
fn mark_at(text: &str) -> Option<u32> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let mut rest = text[digits..].chars();
    if digits == 0
        || digits > 2
        || !matches!(rest.next(), Some('.' | ')'))
        || !rest.next().is_some_and(char::is_whitespace)
    {
        return None;
    }
    text[..digits].parse().ok()
}

/// The points' offsets and numbers: those that open a line, or, when fewer
/// than two do, also those after the end of a sentence.
fn numbered(message: &str) -> Vec<(usize, u32)> {
    let mut opening = Vec::new();
    let mut any = Vec::new();
    for (i, _) in message.char_indices().filter(|(_, c)| c.is_ascii_digit()) {
        let before = &message[..i];
        let Some(n) = mark_at(&message[i..]) else { continue };
        let gap = before.trim_end_matches([' ', '\t']);
        let opens = gap.is_empty() || gap.ends_with('\n');
        if opens {
            opening.push((i, n));
        }
        if opens || (gap.len() < before.len() && gap.ends_with(['.', '?', '!', ':', ';'])) {
            any.push((i, n));
        }
    }
    if opening.len() >= 2 { opening } else { any }
}

fn trim(message: &str, r: Range<usize>) -> Range<usize> {
    let t = &message[r.clone()];
    let start = r.start + (t.len() - t.trim_start().len());
    start..start + t.trim().len()
}

/// The texts between blank lines.
fn paragraphs(message: &str) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    let (mut at, mut inside) = (0, false);
    for line in message.split_inclusive('\n') {
        let r = trim(message, at..at + line.len());
        at += line.len();
        if r.is_empty() {
            inside = false;
            continue;
        }
        match out.last_mut() {
            Some(p) if inside => p.end = r.end,
            _ => out.push(r),
        }
        inside = true;
    }
    out
}

/// A paragraph that opens with one of these goes on with the one before.
const BACK: &[&str] = &[
    "it",
    "its",
    "this",
    "that",
    "these",
    "those",
    "they",
    "them",
    "he",
    "she",
    "but",
    "so",
    "then",
    "because",
    "and",
    "or",
    "if",
    "which",
    "otherwise",
    "instead",
];

fn refers_back(text: &str) -> bool {
    let first = text
        .split(|c: char| !c.is_alphanumeric())
        .find(|w| !w.is_empty())
        .unwrap_or_default();
    BACK.contains(&first.to_lowercase().as_str())
}

/// Groups `stays.len()` parts: `stays[i]` when part i belongs to the current
/// session, `alike(i, j)` when two parts are about one subject. Only a part
/// alike no part that stays, directly or through others, is new.
pub fn plan(stays: &[bool], alike: impl Fn(usize, usize) -> bool) -> Plan {
    let mut group: Vec<usize> = (0..stays.len()).collect();
    for i in 0..stays.len() {
        for j in 0..i {
            if group[i] != group[j] && ((stays[i] && stays[j]) || alike(j, i)) {
                let (from, to) = (group[i], group[j]);
                group.iter_mut().filter(|g| **g == from).for_each(|g| *g = to);
            }
        }
    }
    let mut out = Plan {
        here: Vec::new(),
        new: Vec::new(),
    };
    for g in 0..stays.len() {
        let of: Vec<usize> = (0..stays.len()).filter(|&i| group[i] == g).collect();
        if of.iter().any(|&i| stays[i]) {
            out.here = of;
        } else if !of.is_empty() {
            out.new.push(of);
        }
    }
    out.new.sort();
    out
}

/// The text of some parts alone.
pub fn text(message: &str, parts: &[Range<usize>], group: &[usize]) -> String {
    group
        .iter()
        .filter_map(|&i| parts.get(i))
        .map(|r| &message[r.clone()])
        .collect::<Vec<_>>()
        .join("\n")
}

/// What the current session gets: what is in no part, then its own parts,
/// on one line, since it is typed into the harness.
pub fn kept(message: &str, parts: &[Range<usize>], here: &[usize]) -> String {
    let mut out = String::new();
    let mut at = 0;
    for (i, r) in parts.iter().enumerate() {
        out.push_str(&message[at..r.start]);
        if here.contains(&i) {
            out.push_str(&message[r.clone()]);
        }
        out.push(' ');
        at = r.end;
    }
    out.push_str(&message[at..]);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The whole line with a group's parts marked.
pub fn marked(message: &str, parts: &[Range<usize>], group: &[usize]) -> String {
    let mut out = String::new();
    let mut at = 0;
    for r in group.iter().filter_map(|&i| parts.get(i)) {
        out.push_str(&message[at..r.start]);
        out.push_str(&format!("{OPEN} {} {CLOSE}", &message[r.clone()]));
        at = r.end;
    }
    out.push_str(&message[at..]);
    out.trim().to_string()
}

/// The marked parts of a seed; none when it does not come from a split.
pub fn own(seed: &str) -> Option<String> {
    let (_, line) = seed.split_once(NOTE)?;
    let own: Vec<&str> = line
        .split(OPEN)
        .skip(1)
        .filter_map(|t| t.split(CLOSE).next())
        .map(str::trim)
        .collect();
    (!own.is_empty()).then(|| own.join("\n"))
}

/// A part's text without its number, for a title.
pub fn unnumbered(text: &str) -> &str {
    match mark_at(text) {
        Some(_) => text
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .get(1..)
            .unwrap_or_default()
            .trim_start(),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(m: &str) -> Vec<&str> {
        parts(m, 4).into_iter().map(|r| &m[r]).collect()
    }

    #[test]
    fn a_line_splits_at_its_points_or_its_paragraphs() {
        assert_eq!(
            texts("For today:\n1. fix the parser error messages\n2) plan the trip to Rome\n\nAll of it in a worktree."),
            ["1. fix the parser error messages", "2) plan the trip to Rome"]
        );
        assert_eq!(
            texts("1. fix the parser error messages. 2. plan the trip to Rome"),
            ["1. fix the parser error messages.", "2. plan the trip to Rome"]
        );
        assert_eq!(
            texts("fix the parser error messages\nin the lexer too\n \nplan the trip to Rome, è bella\n"),
            [
                "fix the parser error messages\nin the lexer too",
                "plan the trip to Rome, è bella"
            ]
        );
    }

    #[test]
    fn never_inside_a_sentence() {
        for m in [
            "fix the parser error messages. Then plan the trip to Rome for the summer",
            "do step 1. of the plan and then step 2. of the parser work",
            "bump the crate from 1.2 to 2.0 and then plan the trip to Rome",
            "fix the parser error messages\nplan the trip to Rome",
            "4. keep the parser as it is. 8. plan the trip to Rome",
            "",
        ] {
            assert!(texts(m).is_empty(), "{m}");
        }
    }

    #[test]
    fn short_parts_and_paragraphs_that_refer_back_join() {
        assert!(texts("fix the parser error messages\n\nthanks a lot").is_empty());
        assert!(texts("hi there\n\nfix the parser error messages").is_empty());
        assert!(texts("fix the parser error messages\n\nIt should name the file and line").is_empty());
        assert_eq!(
            texts("1. ok go\n2. fix the parser error messages\n3. plan the trip to Rome").len(),
            2
        );
    }

    #[test]
    fn a_paste_is_not_split() {
        let two = "why does the build fail here\n\nplan the trip to Rome";
        assert_eq!(texts(two).len(), 2);
        for extra in [
            "```\nlet x = 1;\n```",
            "    at main (index.js)",
            "> a quoted line of text",
            "**Bold** from a reply",
            "# A heading of a document",
            "⏺ Ran the tests just now",
            "a[0] = f(x) + g(y) * 2; b[1] = {}; c += 1; d->e(); (*p)++; q = r && s || !t;",
            "a line of prose that was wrapped by some other program at a width\nand goes on here",
        ] {
            assert!(texts(&format!("{two}\n\n{extra}")).is_empty(), "{extra}");
        }
        assert!(texts(&format!("{two} {}", "word ".repeat(ShiftCfg::SPLIT_MAX_WORDS))).is_empty());
    }

    #[test]
    fn parts_about_one_subject_stay_together() {
        let pairs = |p: &'static [(usize, usize)]| move |a: usize, b: usize| p.contains(&(a, b));
        let p = plan(&[true, false, false, true], pairs(&[]));
        assert_eq!(
            p,
            Plan {
                here: vec![0, 3],
                new: vec![vec![1], vec![2]]
            }
        );
        let p = plan(&[false, false, false], pairs(&[(0, 1)]));
        assert_eq!(
            p,
            Plan {
                here: vec![],
                new: vec![vec![0, 1], vec![2]]
            }
        );
        // Close to a part that stays, through another one.
        let p = plan(&[true, false, false], pairs(&[(0, 2), (1, 2)]));
        assert_eq!(
            p,
            Plan {
                here: vec![0, 1, 2],
                new: vec![]
            }
        );
    }

    #[test]
    fn a_plan_reads_back() {
        for (s, here, new) in [
            ("0,2|1|3", vec![0, 2], vec![vec![1], vec![3]]),
            ("|0|1", vec![], vec![vec![0], vec![1]]),
        ] {
            let p: Plan = s.parse().unwrap();
            assert_eq!(p, Plan { here, new });
            assert_eq!(p.to_string(), s);
        }
        assert!("0,1".parse::<Plan>().is_err());
        assert!("x|1".parse::<Plan>().is_err());
    }

    #[test]
    fn each_chat_gets_its_own_part() {
        let m = "For today:\n1. fix the parser errors\n2. plan the trip to Rome\n\nBe quick.";
        let p = parts(m, 4);
        assert_eq!(kept(m, &p, &[0]), "For today: 1. fix the parser errors Be quick.");
        let line = marked(m, &p, &[1]);
        assert_eq!(
            line,
            "For today:\n1. fix the parser errors\n>>> 2. plan the trip to Rome <<<\n\nBe quick."
        );
        assert_eq!(
            own(&format!("head\n{NOTE}\n\n{line}")).as_deref(),
            Some("2. plan the trip to Rome")
        );
        assert_eq!(own("a seed with >>> marks <<<"), None);
        assert_eq!(unnumbered("2. plan the trip"), "plan the trip");
        assert_eq!(unnumbered("plan 2. x"), "plan 2. x");
    }
}
