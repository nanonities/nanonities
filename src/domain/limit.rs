//! The usage limits: claude's 5-hour one and its weekly ones, and those of
//! pi's providers, which only an error text tells. A short error, such as an
//! overload, is not one: trying again soon is enough.

use crate::domain::clock::{Timestamp, local};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitKind {
    FiveHour,
    Weekly,
    /// One of a provider of pi, which does not say which.
    Usage,
}

/// How long a limit counts when nothing says when it ends. A starting value.
const UNKNOWN: u64 = 5 * 3600;

/// What the providers of pi write at a usage limit, in lower case. Most are
/// those that pi 1.11.0 does not retry (`pi-ai`, `utils/retry.js`); xai's was
/// seen in a session. Not here: a 429 for too many requests or for a model at
/// capacity.
const SAID: [&str; 16] = [
    "usage limit",
    "usage_limit",
    "usagelimiterror",
    "insufficient_quota",
    "quota exceeded",
    "exceeded your current quota",
    "out of budget",
    "out of credits",
    "available balance",
    "credit balance is too low",
    "reached your monthly",
    "allowance reached",
    "\"code\":1308",
    "\"code\":\"1308\"",
    "\"code\": 1308",
    "\"code\": \"1308\"",
];

/// A limit that refused a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageLimit {
    pub kind: LimitKind,
    /// When it ends, in seconds since the epoch, if it was said.
    pub resets: Option<u64>,
}

impl UsageLimit {
    /// From claude's `rate_limit_info`, as its stream and its transcript have
    /// it. None when it refused nothing, or for a kind n8s does not know.
    pub fn from_info(info: &Value) -> Option<UsageLimit> {
        let kind = match info["rateLimitType"].as_str()? {
            "five_hour" => LimitKind::FiveHour,
            // Also one for a single model: `seven_day_opus`.
            t if t == "seven_day" || t.starts_with("seven_day_") => LimitKind::Weekly,
            _ => return None,
        };
        (info["status"] == "rejected").then_some(())?;
        Some(UsageLimit {
            kind,
            resets: Some(info["resetsAt"].as_u64()?),
        })
    }

    /// From the error a turn of pi's ended on, at `now`.
    pub fn from_text(error: &str, now: u64) -> Option<UsageLimit> {
        let error = error.to_lowercase();
        SAID.iter().any(|s| error.contains(s)).then_some(())?;
        // ChatGPT's: `Try again in ~37 min.`
        let minutes = || {
            let (_, rest) = error.split_once("try again in ~")?;
            rest.split_once(" min")?.0.parse::<u64>().ok()
        };
        Some(UsageLimit {
            kind: LimitKind::Usage,
            resets: minutes().and_then(|m| now.checked_add(m.checked_mul(60)?)),
        })
    }

    pub fn name(&self) -> &'static str {
        match self.kind {
            LimitKind::FiveHour => "5-hour limit",
            LimitKind::Weekly => "weekly limit",
            LimitKind::Usage => "usage limit",
        }
    }

    /// `5-hour limit, resets 19:20`.
    pub fn text(&self, now: u64) -> String {
        match self.resets {
            Some(at) => format!("{}, resets {}", self.name(), local(at, now)),
            None => self.name().into(),
        }
    }
}

/// A turn that ended on a limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hit {
    pub limit: UsageLimit,
    /// When the user's line was sent, not when it failed.
    pub at: Timestamp,
}

impl Hit {
    /// Whether the limit still holds, as far as known.
    pub fn holds(&self, now: u64) -> bool {
        self.limit.resets.unwrap_or(self.at.seconds() + UNKNOWN) > now
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_two_limits_are_read_from_what_claude_says() {
        let info = |status: &str, kind: &str| json!({"status": status, "resetsAt": 1798137600, "rateLimitType": kind});
        let kind = |k: &str| UsageLimit::from_info(&info("rejected", k)).map(|l| l.kind);
        assert_eq!(kind("five_hour"), Some(LimitKind::FiveHour));
        assert_eq!(kind("seven_day"), Some(LimitKind::Weekly));
        assert_eq!(kind("seven_day_opus"), Some(LimitKind::Weekly));
        assert_eq!(kind("overage"), None);
        assert_eq!(UsageLimit::from_info(&info("allowed_warning", "five_hour")), None);
        assert_eq!(UsageLimit::from_info(&Value::Null), None);
    }

    #[test]
    fn it_is_named_with_its_end() {
        let l = UsageLimit {
            kind: LimitKind::FiveHour,
            resets: Some(1798137600),
        };
        let at = crate::domain::clock::time(1798137600);
        assert_eq!(l.text(1798137600 - 60), format!("5-hour limit, resets {at}"));
        let l = UsageLimit {
            kind: LimitKind::Usage,
            resets: None,
        };
        assert_eq!(l.text(0), "usage limit");
    }

    #[test]
    fn pis_limits_are_read_from_its_error() {
        let of = |e: &str| UsageLimit::from_text(e, 1000);
        let known = |resets| {
            Some(UsageLimit {
                kind: LimitKind::Usage,
                resets,
            })
        };
        assert_eq!(
            of("You have hit your ChatGPT usage limit (plus plan). Try again in ~37 min."),
            known(Some(1000 + 37 * 60))
        );
        // xai's two, as pi 1.11.0 wrote them.
        assert_eq!(
            of(
                "xai API error (403): 403 \"You have run out of credits or need a Grok subscription. Add credits at …\""
            ),
            known(None)
        );
        assert_eq!(
            of(
                "xai API error (429): 429 \"The model is currently at capacity due to high demand. Please try again in a few minutes\""
            ),
            None
        );
        for short in [
            "529 overloaded_error",
            "429 Too Many Requests: rate limit",
            "Connection error.",
        ] {
            assert_eq!(of(short), None, "{short}");
        }
    }

    #[test]
    fn a_limit_without_an_end_holds_for_a_while() {
        let hit = |resets| Hit {
            limit: UsageLimit {
                kind: LimitKind::Usage,
                resets,
            },
            at: Timestamp::from_millis(1_000_000),
        };
        assert!(hit(Some(2000)).holds(1999) && !hit(Some(2000)).holds(2000));
        assert!(hit(None).holds(1000 + UNKNOWN - 1) && !hit(None).holds(1000 + UNKNOWN));
    }
}
