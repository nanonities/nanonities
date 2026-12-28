//! A session's numbers, read from its harness's own files: the context it
//! holds now, its turns, and its cache reads (the cost).
//!
//! claude writes `usage` on each assistant message of its transcript, one
//! entry per content block, all with the same message id and usage: a
//! message is counted once. The context is `input + cache_creation +
//! cache_read` of the last message.

use crate::domain::clock;
use crate::domain::clock::Timestamp;
use crate::domain::harness::Harness;
use crate::domain::nitty::Nitty;
use crate::harness::thread::path_of;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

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
    /// The times of the first and the last entry.
    pub first: Option<Timestamp>,
    pub last: Option<Timestamp>,
    /// When the last request was answered: it restarted the cache's timer.
    /// None where the cache's lifetime is not known, as for pi.
    pub asked: Option<Timestamp>,
    /// How long the cache lives, as the last request that wrote to it said.
    pub lifetime: Option<Duration>,
    /// The largest context of any request.
    pub peak: u64,
    /// The context of each request, in order: the session's curve.
    pub curve: Vec<u64>,
    /// By the start of the local hour, in seconds since the epoch; an hour
    /// without anything is not there. Only claude's transcripts have it.
    pub hours: BTreeMap<u64, Sent>,
}

/// How long claude's cache lives when no request of the transcript tells.
const LIFETIME: Duration = Duration::from_secs(3600);

/// The lifetime a request wrote to the cache with; None when it wrote nothing.
fn lifetime(usage: &serde_json::Value) -> Option<Duration> {
    let wrote = |k: &str| usage["cache_creation"][k].as_u64().is_some_and(|n| n > 0);
    if wrote("ephemeral_1h_input_tokens") {
        Some(Duration::from_secs(3600))
    } else if wrote("ephemeral_5m_input_tokens") {
        Some(Duration::from_secs(300))
    } else {
        None
    }
}

impl Usage {
    /// Whether the prompt cache has probably expired at `now`, in seconds
    /// since the epoch: the next request sends the whole context again.
    pub fn cold(&self, now: u64) -> bool {
        let life = self.lifetime.unwrap_or(LIFETIME).as_secs();
        self.asked.is_some_and(|t| now >= t.seconds() + life)
    }

    /// The tokens a line would send again, when the cache is cold and they
    /// are `from` or more. A `from` of 0 is off.
    pub fn resent(&self, now: u64, from: u64) -> Option<u64> {
        (from > 0 && self.held() >= from && self.cold(now)).then(|| self.held())
    }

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
        let at = crate::harness::thread::time(&v);
        u.first = u.first.or(at);
        u.last = at.or(u.last);
        let hour = at.map(|t| clock::hour(t.seconds()));
        if crate::harness::thread::claude_user_line(&v).is_some() {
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
        u.asked = at.or(u.asked);
        u.lifetime = lifetime(usage).or(u.lifetime);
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

/// Reads a codex transcript. It writes a `token_usage_record` for each
/// request, whose input includes what the cache gave.
pub fn codex(transcript: &str) -> Usage {
    let mut u = Usage::default();
    let mut seen = std::collections::HashSet::new();
    for line in transcript.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let at = crate::harness::thread::time(&v);
        u.first = u.first.or(at);
        u.last = at.or(u.last);
        let p = &v["payload"];
        match (v["type"].as_str(), p["type"].as_str()) {
            (Some("token_usage_record"), _) => {
                let id = p["response_id"].as_str().unwrap_or_default();
                if !id.is_empty() && !seen.insert(id.to_string()) {
                    continue;
                }
                u.context = p["usage"]["input_tokens"].as_u64().unwrap_or(0);
                u.cache_read += p["usage"]["cached_input_tokens"].as_u64().unwrap_or(0);
                u.peak = u.peak.max(u.context);
                u.curve.push(u.context);
                u.model = p["model"].as_str().map(str::to_string).or(u.model);
            }
            (Some("event_msg"), Some("token_count")) => {
                let info = &p["info"];
                u.window = info["model_context_window"].as_u64().unwrap_or(u.window);
                // After a compaction: no request, only what is left.
                let last = &info["last_token_usage"];
                if last["input_tokens"] == 0
                    && let Some(left) = last["total_tokens"].as_u64().filter(|t| *t > 0)
                {
                    u.context = left;
                }
            }
            (Some("event_msg"), Some("item_completed")) if p["item"]["type"] == "UserMessage" => u.turns += 1,
            _ => {}
        }
    }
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
    if n.harness() == Some(Harness::Pi) {
        return pi(&std::fs::read_to_string(n.file(crate::harness::usage::USAGE)).ok()?);
    }
    let path = path_of(root, n)?;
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
    let u = match n.harness()? {
        Harness::Codex => codex(&text),
        _ => claude(&text, n.llm()),
    };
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

pub const USAGE: &str = "usage";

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
    fn codex_says_its_window_and_what_a_compaction_left() {
        let line = |at: u32, kind: &str, payload: serde_json::Value| {
            serde_json::json!({"timestamp":format!("2026-12-27T10:00:0{at}Z"),"type":kind,"payload":payload})
                .to_string()
        };
        let asked = |id: &str, input: u64, cached: u64| {
            serde_json::json!({"response_id":id,"model":"gpt-5.5",
                "usage":{"input_tokens":input,"cached_input_tokens":cached}})
        };
        let count = |input: u64, total: u64| {
            serde_json::json!({"type":"token_count","info":{"model_context_window":200_000,
                "last_token_usage":{"input_tokens":input,"total_tokens":total}}})
        };
        let user = serde_json::json!({"type":"item_completed","item":{"type":"UserMessage"}});
        let mut t = vec![
            line(0, "event_msg", user),
            line(1, "token_usage_record", asked("a", 1000, 800)),
            line(1, "token_usage_record", asked("a", 1000, 800)),
            line(2, "token_usage_record", asked("b", 60_000, 1000)),
            line(3, "event_msg", count(60_000, 60_100)),
        ];
        let u = codex(&t.join("\n"));
        assert_eq!((u.context, u.window, u.cache_read, u.turns), (60_000, 200_000, 1800, 1));
        assert_eq!(
            (u.peak, u.curve.len(), u.model.as_deref()),
            (60_000, 2, Some("gpt-5.5"))
        );
        assert_eq!(u.last, Some(Timestamp::at("2026-12-27T10:00:03Z")));
        t.push(line(4, "event_msg", count(0, 5000)));
        let u = codex(&t.join("\n"));
        assert_eq!((u.context, u.peak), (5000, 60_000));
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
        assert_eq!(u.first, Some(Timestamp::at("2026-12-22T17:30:00Z")));
        assert_eq!((u.peak, u.curve.len()), (53_003, 2));
        // The second message has no time: a turn, but in no hour.
        let hour = Timestamp::at("2026-12-22T17:00:00Z").seconds();
        let sent = Sent {
            cache_read: 101_000,
            context: 104_005,
            requests: 2,
            messages: 1,
        };
        assert_eq!(u.hours, [(hour, sent)].into());
        assert_eq!(claude(&t, Some("opus[1m]")).window, WINDOW_1M);
    }

    /// A request at `at` that wrote so much to each cache.
    fn wrote(id: &str, at: &str, hour: u64, five: u64) -> String {
        serde_json::json!({
            "type": "assistant", "timestamp": at,
            "message": { "id": id, "model": "claude-opus-5-5", "usage": {
                "input_tokens": 2, "cache_read_input_tokens": 60_000,
                "cache_creation": { "ephemeral_1h_input_tokens": hour, "ephemeral_5m_input_tokens": five } } }
        })
        .to_string()
    }

    #[test]
    fn the_cache_lives_as_long_as_the_last_write_says() {
        let life = |lines: &[String]| claude(&lines.join("\n"), None).lifetime.map(|d| d.as_secs());
        let (hour, five) = (
            wrote("a", "2026-12-22T10:00:00Z", 9, 0),
            wrote("b", "2026-12-22T10:01:00Z", 0, 9),
        );
        let neither = wrote("c", "2026-12-22T10:02:00Z", 0, 0);
        assert_eq!(life(std::slice::from_ref(&hour)), Some(3600));
        assert_eq!(life(&[hour.clone(), five.clone()]), Some(300));
        assert_eq!(life(&[five.clone(), neither.clone()]), Some(300), "it wrote nothing");
        assert_eq!(life(std::slice::from_ref(&neither)), None);
        // A subagent has a cache of its own.
        let side = five.replacen('{', r#"{"isSidechain":true,"#, 1);
        assert_eq!(life(&[hour, side]), Some(3600));
    }

    #[test]
    fn a_cache_is_cold_once_its_lifetime_has_passed_since_the_last_request() {
        let line = r#"{"type":"user","timestamp":"2026-12-22T10:30:00Z","message":{"role":"user","content":"more"}}"#;
        let at = |t: &str| Timestamp::at(t).seconds();
        for (hour, five, life) in [(9, 0, 3600), (0, 9, 300), (0, 0, 3600)] {
            let t = [
                wrote("a", "2026-12-22T09:00:00Z", hour, five),
                // It only read: that restarts the timer too.
                wrote("b", "2026-12-22T10:00:00Z", 0, 0),
                line.to_string(),
            ];
            let u = claude(&t.join("\n"), None);
            let end = at("2026-12-22T10:00:00Z") + life;
            assert_eq!((u.cold(end - 1), u.cold(end)), (false, true), "{life}");
        }
        assert!(!claude(line, None).cold(u64::MAX), "no request yet");
        assert!(!pi(r#"{"percent":27,"tokens":54000}"#).unwrap().cold(u64::MAX));
    }

    #[test]
    fn only_a_large_cold_context_is_worth_a_hint() {
        let u = claude(&wrote("a", "2026-12-22T10:00:00Z", 9, 0), None);
        let end = Timestamp::at("2026-12-22T11:00:00Z").seconds();
        assert_eq!(u.held(), 60_002);
        assert_eq!(u.resent(end, 60_002), Some(60_002));
        assert_eq!(u.resent(end, 60_003), None, "too small");
        assert_eq!(u.resent(end - 1, 50_000), None, "warm");
        assert_eq!(u.resent(end, 0), None, "off");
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
    fn tokens_are_short() {
        assert_eq!(
            (tokens(999), tokens(53_003), tokens(1_234_567)),
            ("999".into(), "53k".into(), "1.2M".into())
        );
    }
}
