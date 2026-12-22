//! Whether a line is still this nitty's subject.
//!
//! The score is the cosine of `minishlab/blink-8M` embeddings: the new
//! line against the title plus a window of recent user lines. A short
//! line is not classified. A score under `same_above` offers the cut,
//! including an unsure one. The numbers are starting values, not a
//! measurement (config `[shift]`).

use crate::config::ShiftCfg;
use anyhow::{Context, Result};
use model2vec_rs::model::StaticModel;
use std::sync::OnceLock;

pub const MODEL: &str = "minishlab/blink-8M";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The line stays in this session.
    Same,
    /// The line opens a child. One key can still refuse.
    Shift,
    /// Same subject, but the context is over budget: the session writes a
    /// handoff, then the line opens a child seeded with it.
    Budget,
}

/// `score` is the cosine, or none when there is nothing to compare with.
pub fn verdict(message: &str, context: &str, score: Option<f32>, cfg: &ShiftCfg) -> Verdict {
    if words(message) < cfg.min_words() || context.trim().is_empty() {
        return Verdict::Same;
    }
    match score {
        Some(s) if s >= cfg.same_above() => Verdict::Same,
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

/// Whether `message` asks to close the nitty: the closing prompt n8s types
/// (`harness::closing_prompt`), a line of any length that holds both
/// "write" and "return", or a short line with a closing word.
pub fn is_closing(message: &str) -> bool {
    let text = message.trim();
    if text.starts_with(crate::harness::CLOSING_PREFIX) || text.starts_with(crate::harness::HANDOFF_PREFIX) {
        return true;
    }
    let has = |k: &str| text.split(|c: char| !c.is_alphanumeric()).any(|w| w.eq_ignore_ascii_case(k));
    if has("write") && has("return") {
        return true;
    }
    words(text) <= CLOSING_MAX_WORDS && CLOSING_WORDS.iter().any(|k| has(k))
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
    let loaded = StaticModel::from_pretrained(MODEL, None, Some(true), None)
        .with_context(|| format!("loading {MODEL}"))?;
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

/// Where a new subject goes: under the most similar nitty of `path`
/// (channel first, current last), the deeper one on a tie, or at the top
/// (`None`) when none reaches `above`.
pub fn place(path: &[(u32, f32)], above: f32) -> Option<u32> {
    let mut best: Option<(u32, f32)> = None;
    for &(id, s) in path {
        if s >= above && best.is_none_or(|(_, b)| s >= b) {
            best = Some((id, s));
        }
    }
    best.map(|(id, _)| id)
}

/// What a nitty is about, for placement: its title, then its seed without
/// the lines n8s wrote into it.
pub fn about(title: &str, seed: &str) -> String {
    let own: Vec<&str> = seed
        .lines()
        .filter(|l| !(l.starts_with("New subject, from nitty") || l.starts_with("Parent: ") || l.starts_with("Continues nitty")))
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
        assert_eq!(verdict("ok go on", "a long subject", Some(0.0), &cfg()), Verdict::Same);
        assert_eq!(verdict("please rewrite the whole parser now", "  ", Some(0.0), &cfg()), Verdict::Same);
    }

    #[test]
    fn under_the_score_shifts_and_over_it_stays() {
        let msg = "please rewrite the whole parser now";
        assert_eq!(verdict(msg, "the parser", Some(0.2), &cfg()), Verdict::Shift);
        assert_eq!(verdict(msg, "the parser", Some(0.9), &cfg()), Verdict::Same);
        assert_eq!(verdict(msg, "the parser", None, &cfg()), Verdict::Same);
    }

    #[test]
    fn a_closing_request_is_recognised() {
        assert!(is_closing("done, write the return"));
        assert!(is_closing("OK we're done here, close it."));
        let prompt = crate::harness::closing_prompt(std::path::Path::new("/a/return.md"));
        assert!(is_closing(&prompt));
        assert!(is_closing("explain me what is the return, then yes, write the return to the file"));
        assert!(!is_closing("please rewrite the parser so it returns early and add the tests for it"));
        assert!(!is_closing("please rewrite the whole parser now"));
        assert!(!is_closing("returning early from the parser loop breaks the tests"));
        assert!(!is_closing(
            "explain how the parser should return its errors to the caller and why"
        ));
    }

    #[test]
    fn a_new_subject_goes_under_the_most_similar_on_the_path_or_on_top() {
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
