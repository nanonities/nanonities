//! Whether a line is still this nitty's subject.
//!
//! Rules first: a line that is short, closes the chat, names one of the last
//! reply's points, says yes or no to its question, or points back to it stays,
//! whatever its scores. Any other line is scored (`embedding.rs`) against each
//! text of its own conversation and against the other chats; the best of each
//! decide ([`leaves`]). The numbers are in config `[shift]`.

use crate::domain::config::ShiftCfg;
use crate::domain::nitty::NittyId;
use crate::domain::text::words;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The line stays in this session.
    Same,
    /// The line opens a child. One key can still refuse.
    Shift,
    /// Same subject, but the context is over budget: the session writes a
    /// handoff, then the line opens a child seeded with it.
    Budget,
    /// Several subjects: the line's parts go to different chats.
    Split(crate::domain::split::Plan),
}

/// Whether a line leaves its conversation. `home` is its best score there,
/// `other` its best in any other chat. `over`: the context is over budget, so
/// the session is left anyway, and only `home` counts.
pub fn leaves(home: f32, other: Option<f32>, over: bool, cfg: &ShiftCfg) -> bool {
    if over {
        return home < cfg.same_above_over_budget();
    }
    let elsewhere = other.is_some_and(|o| o > home + cfg.other_margin());
    home < cfg.unlike_below() || (home < cfg.same_above() && elsewhere)
}

/// Words that mark a short line as a closing request ("done, write the
/// return"). Such a line carries no subject: it belongs to the session it
/// was typed in, whatever its score.
const CLOSING_WORDS: &[&str] = &["return", "close", "closing", "done"];
/// The longest line still taken as a closing request by its words.
const CLOSING_MAX_WORDS: usize = 8;

/// Whether `message` asks to wrap the nitty up: a prompt n8s types
/// itself, a line of any length that holds both "write" and "return", or a
/// short line with a closing word.
pub fn is_closing(message: &str) -> bool {
    let text = message.trim();
    if crate::domain::prompt::is_own(text) {
        return true;
    }
    let has = |k: &str| {
        text.split(|c: char| !c.is_alphanumeric())
            .any(|w| w.eq_ignore_ascii_case(k))
    };
    if has("write") && has("return") {
        return true;
    }
    words(text) <= CLOSING_MAX_WORDS && CLOSING_WORDS.iter().any(|k| has(k))
}

/// The numbers of `reply`'s numbered points: the lines that start a
/// Markdown ordered item (`1.`, `2)`), also inside bold or a heading.
pub fn points(reply: &str) -> Vec<u32> {
    let mut out = Vec::new();
    for line in reply.lines() {
        let t = line.trim_start().trim_start_matches(['#', '>', '*', '_', '-', ' ']);
        let digits: String = t.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() || digits.len() > 3 {
            continue;
        }
        if !matches!(t[digits.len()..].chars().next(), Some('.' | ')')) {
            continue;
        }
        if let Ok(n) = digits.parse()
            && !out.contains(&n)
        {
            out.push(n);
        }
    }
    out
}

/// The standalone whole numbers of a line: "4.", "(8)", "10," count; a
/// decimal ("0.55"), a version ("1.2.3") or a number inside a word
/// ("v2", "8080ms") does not.
pub fn numbers(text: &str) -> Vec<u32> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && chars[i].is_ascii_digit() {
            i += 1;
        }
        let before = start.checked_sub(1).map(|j| chars[j]);
        let after = chars.get(i).copied();
        let joined = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        let decimal_before = matches!(before, Some('.' | ',')) && start >= 2 && chars[start - 2].is_ascii_digit();
        let decimal_after = matches!(after, Some('.' | ',')) && chars.get(i + 1).is_some_and(char::is_ascii_digit);
        if joined(before) || joined(after) || decimal_before || decimal_after {
            continue;
        }
        let n: String = chars[start..i].iter().collect();
        if let Ok(n) = n.parse() {
            out.push(n);
        }
    }
    out
}

/// Whether `message` answers `reply`: one of its numbers names one of the
/// reply's numbered points. Such a line is never cut.
pub fn is_answer(message: &str, reply: &str) -> bool {
    let points = points(reply);
    !points.is_empty() && numbers(message).iter().any(|n| points.contains(n))
}

/// The openings that say yes or no. "ok" is not one: it often only
/// acknowledges, before a new subject.
const YES_NO: &[&str] = &[
    "y",
    "yes",
    "yeah",
    "yep",
    "n",
    "no",
    "nope",
    "agree",
    "agreed",
    "confirm",
    "confirmed",
];

/// Whether `message` opens with a yes or a no ("y, build it", "I agree
/// with 2") and `reply` asked a question. Such a line is never cut.
pub fn is_yes_no(message: &str, reply: &str) -> bool {
    let mut words = message
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase);
    let mut first = words.next().unwrap_or_default();
    if first == "i" {
        first = words.next().unwrap_or_default();
    }
    YES_NO.contains(&first.as_str()) && asks(reply)
}

/// The openings of a line that goes on with what was said.
const BACK: &[&str] = &[
    "ok",
    "and",
    "but",
    "so",
    "also",
    "then",
    "instead",
    "why not",
    "what about",
    "continue",
    "go on",
    "proceed",
    "commit",
    "merge",
    "build it",
    "do it",
];

/// After "you", "you're" or "your": it is about what the reply says.
const SAID: &[&str] = &[
    "say",
    "said",
    "mean",
    "meant",
    "mention",
    "mentioned",
    "propose",
    "proposed",
    "suggest",
    "suggested",
    "recommend",
    "asked",
    "right",
    "answer",
    "suggestion",
    "proposal",
];

/// So far a line says "you said" of the reply; later it may be a paste.
const SAID_WITHIN: usize = 160;

/// The lines of `reply` a line is compared to, one by one: a long reply as a
/// whole blurs the line that was answered.
pub fn reply_lines(reply: &str, min_words: usize) -> Vec<String> {
    reply
        .lines()
        .map(str::trim)
        .filter(|l| words(l) >= min_words)
        .map(str::to_string)
        .collect()
}

/// Whether `message` goes on with `reply` by its words: it quotes it, says
/// "you said" or the like, or opens with a word that needs what was before.
pub fn points_back(message: &str, reply: &str) -> bool {
    let plain = |t: &str| {
        let low = t.to_lowercase().replace('’', "'");
        low.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let line = plain(message);
    let reply = plain(&reply.replace(['*', '`', '_'], ""));
    quotes(&line).any(|q| reply.contains(q))
        || says_you(&line.chars().take(SAID_WITHIN).collect::<String>())
        || BACK.iter().any(|b| {
            line.strip_prefix(b)
                .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
        })
}

/// What is between double quotes in `line`, when it is long enough to be a
/// quote of something.
fn quotes(line: &str) -> impl Iterator<Item = &str> {
    // Every second piece is inside.
    line.split(['"', '“', '”'])
        .skip(1)
        .step_by(2)
        .filter(|q| q.chars().count() >= 4)
        .map(|q| q.trim_matches([' ', '.', '?', '!']))
        .filter(|q| !q.is_empty())
}

fn says_you(start: &str) -> bool {
    let words: Vec<&str> = start
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty())
        .collect();
    words
        .windows(2)
        .any(|w| ["you", "you're", "your"].contains(&w[0]) && SAID.contains(&w[1]))
}

/// Whether `reply` holds a question: a `?` that ends a word, so not one
/// inside a URL.
fn asks(reply: &str) -> bool {
    reply.split_whitespace().any(|w| ends(w, &['?']))
}

fn ends(word: &str, with: &[char]) -> bool {
    word.trim_end_matches(['*', '_', ')', '"', '\'', '`']).ends_with(with)
}

/// Whether `reply` ends with a question: one in its last paragraph.
pub fn ends_asking(reply: &str) -> bool {
    question(reply).is_some()
}

/// The question `reply` ends with: the last one in its last paragraph, on
/// one line, without Markdown's marks.
pub fn question(reply: &str) -> Option<String> {
    let lines: Vec<&str> = reply.trim().lines().collect();
    let start = lines.iter().rposition(|l| l.trim().is_empty()).map_or(0, |i| i + 1);
    let words: Vec<&str> = lines[start..].iter().flat_map(|l| l.split_whitespace()).collect();
    let end = words.iter().rposition(|w| ends(w, &['?']))?;
    let from = words[..end]
        .iter()
        .rposition(|w| ends(w, &['.', '!', '?']))
        .map_or(0, |i| i + 1);
    let text = words[from..=end].join(" ").replace(['*', '`'], "");
    Some(text.trim_start_matches(['-', '#', '>', '_', ' ']).to_string())
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    if n == 0 {
        return 0.0;
    }
    let dot: f32 = a.iter().zip(b).take(n).map(|(x, y)| x * y).sum();
    let na = a.iter().take(n).map(|x| x * x).sum::<f32>().sqrt();
    let nb = b.iter().take(n).map(|x| x * x).sum::<f32>().sqrt();
    if na == 0.0 || nb == 0.0 { 0.0 } else { dot / (na * nb) }
}

/// Where a new subject goes: under the most similar of `candidates`, the
/// later one on a tie (callers list them shallow first), or at the top
/// (`None`) when none reaches `above`.
pub fn place(candidates: &[(NittyId, f32)], above: f32) -> Option<NittyId> {
    let mut best: Option<(NittyId, f32)> = None;
    for &(id, s) in candidates {
        if s >= above && best.is_none_or(|(_, b)| s >= b) {
            best = Some((id, s));
        }
    }
    best.map(|(id, _)| id)
}

/// What a nitty is about, for placement: its title, then its seed without
/// the lines n8s wrote into it; of a split line, only its own part.
pub fn about(title: &str, seed: &str) -> String {
    let split = crate::domain::split::own(seed);
    let seed = split.as_deref().unwrap_or(seed);
    let own: Vec<&str> = seed
        .lines()
        .filter(|l| {
            !(l.starts_with("New subject, from nitty")
                || l.starts_with("Parent: ")
                || l.starts_with("Continues nitty")
                || *l == crate::domain::prompt::LINE)
        })
        .collect();
    let seed: String = own.join("\n").trim().chars().take(1500).collect();
    format!("{}\n{seed}", title.trim()).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_leaves_for_a_better_chat_or_when_it_is_like_nothing_here() {
        let cfg = ShiftCfg::default();
        let leaves = |home, other| leaves(home, other, false, &cfg);
        assert!(!leaves(0.60, Some(0.95)), "alike enough here");
        assert!(leaves(0.56, Some(0.65)));
        assert!(!leaves(0.56, Some(0.60)), "not better enough there");
        assert!(!leaves(0.56, None));
        assert!(!leaves(0.50, None), "a short follow-up; `n8s shift` finds the rest");
        assert!(leaves(0.30, None));
    }

    #[test]
    fn over_budget_only_the_own_conversation_counts() {
        let cfg = ShiftCfg::default();
        assert!(super::leaves(0.55, None, true, &cfg));
        assert!(!super::leaves(0.60, Some(0.95), true, &cfg));
    }

    #[test]
    fn a_line_points_back_by_a_quote_by_you_or_by_its_opening() {
        let reply = "It runs **once** a day, `at` night.\nNothing else does.";
        for line in [
            "\"runs once a day.\" is too often, I think",
            "who decided “At night”?",
            "is this what you mean by the second list",
            "I think you’re right about the colours here",
            "and recover from a broken index too",
            "Why not? the other way is slower",
        ] {
            assert!(points_back(line, reply), "{line}");
        }
        for line in [
            "the word \"weekly\" is wrong in the manual",
            "\"day\" is shorter than what counts as quote",
            "android builds fail since the last update",
            "write a poem about the sea",
        ] {
            assert!(!points_back(line, reply), "{line}");
        }
        let late = format!("{} you said", "word ".repeat(40));
        assert!(!points_back(&late, reply));
    }

    #[test]
    fn the_question_a_reply_ends_with() {
        for (reply, want) in [
            (
                "Is it red?\n\nDone. **Which view\nfirst?** Say it.",
                Some("Which view first?"),
            ),
            (
                "1. Kept.\n2. Shall I build it: the `list`?",
                Some("Shall I build it: the list?"),
            ),
            ("- red or blue?", Some("red or blue?")),
            ("Is it red?\n\nDone.", None),
        ] {
            assert_eq!(question(reply).as_deref(), want, "{reply}");
        }
    }

    #[test]
    fn a_reply_ends_asking_only_in_its_last_paragraph() {
        for r in [
            "Done.\n\nShall I commit it?",
            "**Shall I build it: x?**\n",
            "Built.\n \nCommit and merge? It is on `w-x`.",
            "Which?\n1. a\n2. b",
        ] {
            assert!(ends_asking(r), "{r}");
        }
        for r in [
            "",
            "Why did it fail? The lock.\n\nIt is fixed now.",
            "See https://a.b/c?d=1 for more.",
        ] {
            assert!(!ends_asking(r), "{r}");
        }
    }

    #[test]
    fn a_closing_request_is_recognised() {
        assert!(is_closing("done, write the return"));
        assert!(is_closing("OK we're done here, close it."));
        let prompt = crate::domain::prompt::handoff_prompt(std::path::Path::new("/a/handoff.md"));
        assert!(is_closing(&prompt));
        assert!(is_closing(
            "explain me what is the return, then yes, write the return to the file"
        ));
        assert!(!is_closing(
            "please rewrite the parser so it returns early and add the tests for it"
        ));
        assert!(!is_closing("please rewrite the whole parser now"));
        assert!(!is_closing("returning early from the parser loop breaks the tests"));
        assert!(!is_closing(
            "explain how the parser should return its errors to the caller and why"
        ));
    }

    #[test]
    fn a_line_naming_the_last_replys_points_is_an_answer() {
        let reply = "Two ways.\n\n1. Keep it.\n2) Drop it.\n**3. Bold** point\n### 4. A heading\n- 5. in a bullet\nText with 6. inside.\n  10. indented";
        assert_eq!(points(reply), [1, 2, 3, 4, 5, 10]);
        assert!(is_answer(
            "4. without a proposal there are two. 8. your thoughts?",
            "x\n4. a\n8. b"
        ));
        assert!(is_answer("commit the split, then start building 10", reply));
        assert!(is_answer("(2) yes, and drop the rest", reply));
        assert!(!is_answer("set the cosine to 0.55 and bump to 1.2.3", reply));
        assert!(!is_answer("move the server to port 8080 and use v2", reply));
        assert!(!is_answer("start building 10", "no numbered points, only 10 words"));
        assert!(!is_answer("let us talk about 7 things", reply));
        assert_eq!(numbers("4. a, (8), 10, 0.55 1,000 v2 x_3 12ms 7"), [4, 8, 10, 7]);
    }

    #[test]
    fn a_yes_or_no_to_a_question_is_an_answer() {
        let reply = "It is not built.\n\n**Shall I build it here?**";
        for m in [
            "y. also in parallel on a new nitty",
            "Yes, merge it into main",
            "I agree with all your thoughts",
            "no, drop the rest of it",
        ] {
            assert!(is_yes_no(m, reply), "{m}");
        }
        assert!(is_yes_no(
            "I confirm all, write them",
            "Do you confirm? If so, I'll write."
        ));
        assert!(!is_yes_no("ok now plan the holiday trip", reply));
        assert!(!is_yes_no("I want a status bar", reply));
        assert!(!is_yes_no("yesterday the build broke again", reply));
        assert!(!is_yes_no(
            "yes, now plan the holiday trip",
            "Done. See https://a.b/c?d=1 for more."
        ));
        assert!(!is_yes_no("", reply));
    }

    #[test]
    fn a_new_subject_goes_under_the_most_similar_or_on_top() {
        assert_eq!(
            place(&[(NittyId(1), 0.5), (NittyId(4), 0.7), (NittyId(9), 0.3)], 0.4),
            Some(NittyId(4))
        );
        assert_eq!(
            place(&[(NittyId(1), 0.6), (NittyId(4), 0.6)], 0.4),
            Some(NittyId(4)),
            "a tie goes deeper"
        );
        assert_eq!(place(&[(NittyId(1), 0.2), (NittyId(4), 0.39)], 0.4), None);
        assert_eq!(place(&[], 0.4), None);
        let a = about("Title", "New subject, from nitty 3 \"x\".\nParent: /p\n\nthe line");
        assert_eq!(a, "Title\nthe line");
    }
}
