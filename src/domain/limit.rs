//! claude's usage limits: the 5-hour one and the weekly ones. A short error,
//! such as an overload, is not one: it has no time when it ends.

use crate::domain::clock::{Timestamp, local};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitKind {
    FiveHour,
    Weekly,
}

/// A limit that refused a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageLimit {
    pub kind: LimitKind,
    /// When it ends, in seconds since the epoch.
    pub resets: u64,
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
            resets: info["resetsAt"].as_u64()?,
        })
    }

    pub fn name(&self) -> &'static str {
        match self.kind {
            LimitKind::FiveHour => "5-hour limit",
            LimitKind::Weekly => "weekly limit",
        }
    }

    /// `5-hour limit, resets 19:20`.
    pub fn text(&self, now: u64) -> String {
        format!("{}, resets {}", self.name(), local(self.resets, now))
    }
}

/// A turn that ended on a limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hit {
    pub limit: UsageLimit,
    /// When the user's line was sent, not when it failed.
    pub at: Timestamp,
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
            resets: 1798137600,
        };
        let at = crate::domain::clock::time(l.resets);
        assert_eq!(l.text(l.resets - 60), format!("5-hour limit, resets {at}"));
    }
}
