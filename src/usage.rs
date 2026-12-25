//! A session's numbers, read from its harness's own files: the context it
//! holds now, its turns, and its cache reads (the cost, see "Why").
//!
//! claude writes `usage` on each assistant message of its transcript, one
//! entry per content block, all with the same message id and usage: a
//! message is counted once. The context is `input + cache_creation +
//! cache_read` of the last message.

use crate::clock;
use crate::nitty::Nitty;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

pub const WINDOW: u64 = 200_000;
pub const WINDOW_1M: u64 = 1_000_000;

/// What was sent in an hour, or in a longer time.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sent {
    pub cache_read: u64,
    /// The contexts of the requests, summed.
    pub context: u64,
    pub requests: u64,
    /// The user's own lines.
    pub messages: u64,
}

impl std::ops::AddAssign for Sent {
    fn add_assign(&mut self, o: Sent) {
        self.cache_read += o.cache_read;
        self.context += o.context;
        self.requests += o.requests;
        self.messages += o.messages;
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Usage {
    /// Tokens the last request sent.
    pub context: u64,
    pub window: u64,
    /// The user's own lines.
    pub turns: u32,
    /// Summed over every request of the session.
    pub cache_read: u64,
    pub model: Option<String>,
    /// RFC 3339 times of the first and the last entry.
    pub first: Option<String>,
    pub last: Option<String>,
    /// The largest context of any request.
    pub peak: u64,
    /// The context of each request, in order: the session's curve.
    pub curve: Vec<u64>,
    /// By the start of the local hour, in seconds since the epoch; an hour
    /// without anything is not there. Only claude's transcripts have it.
    pub hours: BTreeMap<u64, Sent>,
}

impl Usage {
    pub fn percent(&self) -> Option<u8> {
        (self.window > 0 && self.context > 0).then(|| (self.context * 100 / self.window).min(100) as u8)
    }

    /// The tokens held, for the budget. When only a percent is known (a
    /// window of 100), it is taken as a percent of a 200k window.
    pub fn held(&self) -> u64 {
        if self.window == 100 {
            self.context * WINDOW / 100
        } else {
            self.context
        }
    }
}

/// Where claude keeps a session's transcript: `<config>/projects/<cwd with
/// every other character than a letter or digit as '-'>/<session>.jsonl`.
pub fn claude_transcript(cwd: &Path, session: &str) -> Option<PathBuf> {
    let config = match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".claude"),
    };
    let folder: String = cwd
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    Some(config.join("projects").join(folder).join(format!("{session}.jsonl")))
}

/// Reads a claude transcript. `llm` is the nitty's model: `[1m]` there
/// means a 1M window; so does a context already past 200k.
pub fn claude(transcript: &str, llm: Option<&str>) -> Usage {
    let mut u = Usage::default();
    let mut seen = std::collections::HashSet::new();
    for line in transcript.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if v["isSidechain"] == true {
            continue;
        }
        if let Some(t) = v["timestamp"].as_str() {
            if u.first.is_none() {
                u.first = Some(t.to_string());
            }
            u.last = Some(t.to_string());
        }
        let hour = v["timestamp"].as_str().and_then(clock::parse).map(clock::hour);
        if crate::shift::claude_user_line(&v).is_some() {
            u.turns += 1;
            if let Some(h) = hour {
                u.hours.entry(h).or_default().messages += 1;
            }
        }
        if v["type"] != "assistant" {
            continue;
        }
        let m = &v["message"];
        let usage = &m["usage"];
        // `<synthetic>`: an error or interrupt claude wrote itself, no request.
        if !usage.is_object() || m["model"].as_str().is_some_and(|s| s.starts_with('<')) {
            continue;
        }
        let id = m["id"].as_str().unwrap_or_default().to_string();
        if !id.is_empty() && !seen.insert(id) {
            continue;
        }
        let n = |k: &str| usage[k].as_u64().unwrap_or(0);
        u.context = n("input_tokens") + n("cache_creation_input_tokens") + n("cache_read_input_tokens");
        u.cache_read += n("cache_read_input_tokens");
        u.peak = u.peak.max(u.context);
        u.curve.push(u.context);
        if let Some(h) = hour {
            *u.hours.entry(h).or_default() += Sent {
                cache_read: n("cache_read_input_tokens"),
                context: u.context,
                requests: 1,
                messages: 0,
            };
        }
        if let Some(model) = m["model"].as_str() {
            u.model = Some(model.to_string());
        }
    }
    let big = llm.is_some_and(|l| l.contains("[1m]")) || u.context > WINDOW;
    u.window = if big { WINDOW_1M } else { WINDOW };
    u
}

type Seen = (u64, Option<SystemTime>, Usage);
static CACHE: Mutex<Option<HashMap<PathBuf, Seen>>> = Mutex::new(None);

/// What pi's hook writes at each turn's end, in the nitty's `usage` file:
/// JSON, or the bare percent an older hook wrote.
pub fn pi(text: &str) -> Option<Usage> {
    let text = text.trim();
    if let Ok(p) = text.parse::<u64>() {
        return (p <= 100).then(|| Usage {
            context: p,
            window: 100,
            ..Usage::default()
        });
    }
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let window = v["window"].as_u64().unwrap_or(0);
    let context = match v["tokens"].as_u64() {
        Some(t) => t,
        // Only a percent: keep it as a fraction of 100.
        None => {
            return v["percent"].as_f64().map(|p| Usage {
                context: p.round() as u64,
                window: 100,
                ..Usage::default()
            });
        }
    };
    let window = if window == 0 {
        v["percent"]
            .as_f64()
            .filter(|p| *p > 0.0)
            .map_or(0, |p| (context as f64 * 100.0 / p) as u64)
    } else {
        window
    };
    Some(Usage {
        context,
        window,
        turns: v["turns"].as_u64().unwrap_or(0) as u32,
        model: v["model"].as_str().map(str::to_string),
        peak: v["peak"].as_u64().unwrap_or(context).max(context),
        curve: v["curve"]
            .as_array()
            .map(|a| a.iter().filter_map(|x| x.as_u64()).collect())
            .unwrap_or_default(),
        ..Usage::default()
    })
}

/// A nitty's numbers, if its harness writes them where n8s can read.
/// A transcript is read again only when its size or time changed.
pub fn of(root: &Path, n: &Nitty) -> Option<Usage> {
    if n.meta.harness.as_deref() == Some("pi") {
        return pi(&std::fs::read_to_string(n.file(crate::shift::USAGE)).ok()?);
    }
    if n.meta.harness.as_deref() != Some("claude") {
        return None;
    }
    let root = root.canonicalize().ok()?;
    let path = claude_transcript(&root, n.meta.session.as_deref()?)?;
    let meta = std::fs::metadata(&path).ok()?;
    let key = (meta.len(), meta.modified().ok());
    let mut cache = CACHE.lock().ok()?;
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some((len, time, u)) = cache.get(&path)
        && (*len, *time) == key
    {
        return Some(u.clone());
    }
    let text = std::fs::read_to_string(&path).ok()?;
    let u = claude(&text, n.meta.llm.as_deref());
    cache.insert(path, (key.0, key.1, u.clone()));
    Some(u)
}

/// `53k`, `1.2M`.
pub fn tokens(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{}k", n / 1_000),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assistant(id: &str, input: u64, created: u64, read: u64) -> String {
        serde_json::json!({
            "type": "assistant", "timestamp": "2026-12-22T17:34:17Z",
            "message": { "id": id, "model": "claude-opus-5-5", "usage": {
                "input_tokens": input, "cache_creation_input_tokens": created, "cache_read_input_tokens": read } }
        })
        .to_string()
    }

    #[test]
    fn a_message_is_counted_once_and_the_context_is_the_last() {
        let t = [
            r#"{"type":"user","timestamp":"2026-12-22T17:30:00Z","message":{"role":"user","content":"hello there"}}"#
                .to_string(),
            assistant("a", 2, 1000, 50_000),
            assistant("a", 2, 1000, 50_000),
            r#"{"type":"user","message":{"role":"user","content":"and then"}}"#.to_string(),
            assistant("b", 3, 2000, 51_000),
            r#"{"type":"assistant","isSidechain":true,"message":{"id":"c","usage":{"input_tokens":900000}}}"#
                .to_string(),
            r#"{"type":"assistant","message":{"id":"d","model":"<synthetic>","usage":{"input_tokens":0}}}"#.to_string(),
        ]
        .join("\n");
        let u = claude(&t, Some("anthropic/claude-opus-5-5"));
        assert_eq!(u.context, 53_003);
        assert_eq!(u.cache_read, 101_000);
        assert_eq!(u.turns, 2);
        assert_eq!(u.window, WINDOW);
        assert_eq!(u.percent(), Some(26));
        assert_eq!(u.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(u.first.as_deref(), Some("2026-12-22T17:30:00Z"));
        assert_eq!((u.peak, u.curve.len()), (53_003, 2));
        // The second message has no time: a turn, but in no hour.
        let hour = clock::parse("2026-12-22T17:00:00Z").unwrap();
        let sent = Sent {
            cache_read: 101_000,
            context: 104_005,
            requests: 2,
            messages: 1,
        };
        assert_eq!(u.hours, [(hour, sent)].into());
        assert_eq!(claude(&t, Some("opus[1m]")).window, WINDOW_1M);
    }

    #[test]
    fn pi_writes_json_or_a_bare_percent() {
        let u = pi(r#"{"percent":27,"tokens":54000,"window":200000,"turns":3,"model":"gpt-5"}"#).unwrap();
        assert_eq!(
            (u.context, u.window, u.turns, u.percent()),
            (54_000, 200_000, 3, Some(27))
        );
        assert_eq!(pi(r#"{"percent":25,"tokens":50000}"#).unwrap().window, 200_000);
        assert_eq!(pi("42").unwrap().percent(), Some(42));
        assert_eq!(pi("nonsense"), None);
        assert_eq!((u.held(), pi("42").unwrap().held()), (54_000, 84_000));
    }

    #[test]
    fn the_transcript_folder_is_the_cwd_with_dashes() {
        let p = claude_transcript(Path::new("/home/v/my.proj_x"), "S").unwrap();
        assert!(p.ends_with("projects/-home-v-my-proj-x/S.jsonl"), "{}", p.display());
    }

    #[test]
    fn tokens_are_short() {
        assert_eq!(
            (tokens(999), tokens(53_003), tokens(1_234_567)),
            ("999".into(), "53k".into(), "1.2M".into())
        );
    }
}
