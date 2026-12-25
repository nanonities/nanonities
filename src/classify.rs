//! Whether a line is still this nitty's subject.
//!
//! The score is the cosine of `minishlab/blink-8M` embeddings: the new
//! line against the title plus a window of recent user lines. A short
//! line is not classified. A score under `same_above` (over budget, under
//! `same_above_over_budget`) offers the cut,
//! including an unsure one, unless the line answers the session's last
//! reply: by a point's number, by a yes or no to its question, or by a
//! score of `answer_above` against one of its lines. The numbers are
//! starting values (config `[shift]`).

use crate::config::ShiftCfg;
use anyhow::{Context, Result};
use model2vec_rs::model::StaticModel;
use std::sync::OnceLock;

pub const MODEL: &str = "minishlab/blink-8M";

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
    Split(crate::split::Plan),
}

/// `score` is the cosine, or none when there is nothing to compare with.
/// `over`: the context is over budget, where the same subject takes more.
pub fn verdict(message: &str, context: &str, score: Option<f32>, over: bool, cfg: &ShiftCfg) -> Verdict {
    if words(message) < cfg.min_words() || context.trim().is_empty() {
        return Verdict::Same;
    }
    let above = if over {
        cfg.same_above_over_budget()
    } else {
        cfg.same_above()
    };
    match score {
        Some(s) if s >= above => Verdict::Same,
        Some(_) => Verdict::Shift,
        None => Verdict::Same,
    }
}

/// Words that mark a short line as a closing request ("done, write the
/// return"). Such a line carries no subject: it belongs to the session it
/// was typed in, whatever its score.
const CLOSING_WORDS: &[&str] = &["return", "close", "closing", "done"];
/// The longest line still taken as a closing request by its words.
const CLOSING_MAX_WORDS: usize = 8;

/// Whether `message` asks to wrap the nitty up: the handoff prompt n8s
/// types, a line of any length that holds both "write" and "return", or a
/// short line with a closing word.
pub fn is_closing(message: &str) -> bool {
    let text = message.trim();
    if text.starts_with(crate::harness::HANDOFF_PREFIX) {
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

/// The best cosine of `message` against the lines of `reply`, one by one:
/// a long reply as a whole blurs the line that was answered. Lines under
/// `min_words` are left out; 0 when none is left.
pub fn reply_score(message: &str, reply: &str, min_words: usize) -> Result<f32> {
    let lines: Vec<String> = reply
        .lines()
        .map(str::trim)
        .filter(|l| words(l) >= min_words)
        .map(str::to_string)
        .collect();
    if lines.is_empty() {
        return Ok(0.0);
    }
    Ok(scores(message, &lines)?.into_iter().fold(0.0, f32::max))
}

pub fn words(text: &str) -> usize {
    text.split_whitespace().filter(|w| !w.is_empty()).count()
}

/// The text the new line is compared to: the title, then the recent lines.
pub fn context<'a>(title: &str, lines: impl IntoIterator<Item = &'a str>, window: usize) -> String {
    let mut recent: Vec<&str> = lines.into_iter().map(str::trim).filter(|l| !l.is_empty()).collect();
    if recent.len() > window {
        recent = recent.split_off(recent.len() - window);
    }
    let mut out = title.trim().to_string();
    for line in recent {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
    }
    out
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

fn model() -> Result<&'static StaticModel> {
    static MODEL_LOCK: OnceLock<StaticModel> = OnceLock::new();
    if let Some(m) = MODEL_LOCK.get() {
        return Ok(m);
    }
    let loaded =
        StaticModel::from_pretrained(MODEL, None, Some(true), None).with_context(|| format!("loading {MODEL}"))?;
    Ok(MODEL_LOCK.get_or_init(|| loaded))
}

/// The cosine of `message` against each of `texts`, in one batch.
pub fn scores(message: &str, texts: &[String]) -> Result<Vec<f32>> {
    let m = model()?;
    let mut all = texts.to_vec();
    all.push(message.to_string());
    let v = m.encode(&all);
    let (line, rest) = v.split_last().context("no embedding")?;
    Ok(rest.iter().map(|t| cosine(t, line)).collect())
}

/// Where a new subject goes: under the most similar of `candidates`, the
/// later one on a tie (callers list them shallow first), or at the top
/// (`None`) when none reaches `above`.
pub fn place(candidates: &[(u32, f32)], above: f32) -> Option<u32> {
    let mut best: Option<(u32, f32)> = None;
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
    let split = crate::split::own(seed);
    let seed = split.as_deref().unwrap_or(seed);
    let own: Vec<&str> = seed
        .lines()
        .filter(|l| {
            !(l.starts_with("New subject, from nitty")
                || l.starts_with("Parent: ")
                || l.starts_with("Continues nitty")
                || *l == crate::prompt::LINE)
        })
        .collect();
    let seed: String = own.join("\n").trim().chars().take(1500).collect();
    format!("{}\n{seed}", title.trim()).trim().to_string()
}

/// The cosine of `message` against `context`, loading the model if needed.
pub fn score(message: &str, context: &str) -> Result<f32> {
    let m = model()?;
    let v = m.encode(&[context.to_string(), message.to_string()]);
    Ok(cosine(&v[0], &v[1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> ShiftCfg {
        ShiftCfg::default()
    }

    #[test]
    fn a_short_line_or_an_empty_context_stays() {
        assert_eq!(
            verdict("ok go on", "a long subject", Some(0.0), false, &cfg()),
            Verdict::Same
        );
        assert_eq!(
            verdict("please rewrite the whole parser now", "  ", Some(0.0), false, &cfg()),
            Verdict::Same
        );
    }

    #[test]
    fn under_the_score_shifts_and_over_it_stays() {
        let msg = "please rewrite the whole parser now";
        assert_eq!(verdict(msg, "the parser", Some(0.2), false, &cfg()), Verdict::Shift);
        assert_eq!(verdict(msg, "the parser", Some(0.9), false, &cfg()), Verdict::Same);
        assert_eq!(verdict(msg, "the parser", None, false, &cfg()), Verdict::Same);
    }

    #[test]
    fn over_budget_the_same_subject_takes_a_higher_score() {
        let of = |score, over| {
            verdict(
                "please rewrite the whole parser now",
                "the parser",
                Some(score),
                over,
                &cfg(),
            )
        };
        for (score, under, over) in [
            (0.34, Verdict::Shift, Verdict::Shift),
            (0.37, Verdict::Same, Verdict::Shift),
            (0.54, Verdict::Same, Verdict::Shift),
            (0.55, Verdict::Same, Verdict::Same),
        ] {
            assert_eq!((of(score, false), of(score, true)), (under, over), "{score}");
        }
        assert_eq!(
            verdict("ok go on", "the parser", Some(0.0), true, &cfg()),
            Verdict::Same
        );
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
        let prompt = crate::harness::handoff_prompt(std::path::Path::new("/a/handoff.md"));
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
        assert_eq!(place(&[(1, 0.5), (4, 0.7), (9, 0.3)], 0.4), Some(4));
        assert_eq!(place(&[(1, 0.6), (4, 0.6)], 0.4), Some(4), "a tie goes deeper");
        assert_eq!(place(&[(1, 0.2), (4, 0.39)], 0.4), None);
        assert_eq!(place(&[], 0.4), None);
        let a = about("Title", "New subject, from nitty 3 \"x\".\nParent: /p\n\nthe line");
        assert_eq!(a, "Title\nthe line");
    }

    #[test]
    fn the_window_keeps_the_latest_lines_and_the_title() {
        let lines = ["one", "two", "three"];
        assert_eq!(context("Title", lines, 2), "Title\ntwo\nthree");
        assert_eq!(cosine(&[1.0, 0.0], &[1.0, 0.0]), 1.0);
        assert!(cosine(&[1.0, 0.0], &[0.0, 1.0]).abs() < 1e-6);
    }
}
