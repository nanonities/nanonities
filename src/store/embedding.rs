//! How alike two texts are: the cosine of their `minishlab/blink-8M`
//! embeddings, made on this machine. What a score means: `classify.rs`.

use crate::domain::classify::cosine;
use crate::domain::text::words;
use crate::store::error::{Error, Result};
use model2vec_rs::model::StaticModel;
use std::sync::OnceLock;

pub const MODEL: &str = "minishlab/blink-8M";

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

fn model() -> Result<&'static StaticModel> {
    static MODEL_LOCK: OnceLock<StaticModel> = OnceLock::new();
    if let Some(m) = MODEL_LOCK.get() {
        return Ok(m);
    }
    let loaded = StaticModel::from_pretrained(MODEL, None, Some(true), None).map_err(|e| Error::Model {
        name: MODEL,
        why: format!("{e:#}"),
    })?;
    Ok(MODEL_LOCK.get_or_init(|| loaded))
}

/// The cosine of `message` against each of `texts`, in one batch.
pub fn scores(message: &str, texts: &[String]) -> Result<Vec<f32>> {
    let m = model()?;
    let mut all = texts.to_vec();
    all.push(message.to_string());
    let v = m.encode(&all);
    let (line, rest) = v.split_last().ok_or(Error::NoEmbedding)?;
    Ok(rest.iter().map(|t| cosine(t, line)).collect())
}

/// The cosine of `message` against `context`, loading the model if needed.
pub fn score(message: &str, context: &str) -> Result<f32> {
    let m = model()?;
    let v = m.encode(&[context.to_string(), message.to_string()]);
    Ok(cosine(&v[0], &v[1]))
}

#[cfg(test)]
mod tests {

    use crate::domain::classify::{Verdict, verdict};
    use crate::domain::config::ShiftCfg;

    fn cfg() -> ShiftCfg {
        ShiftCfg::default()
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
}
