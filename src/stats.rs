//! The numbers on the status bar and at the foot of the sidebar: the shown
//! nitty's, and the global ones over every nitty (UI points 15–19).
//!
//! The bar is tmux's pane border (`pane-border-status bottom`). The shown
//! nitty's line is the pane option `@n8s_stats`, so it moves with the pane
//! on `swap-pane`; the global line is the session option `@n8s_global`. The
//! sidebar writes both on its one-second reread.

use crate::clock;
use crate::usage::{Usage, tokens};
use std::collections::BTreeMap;

/// One nitty's numbers, as the sidebar gathered them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    pub live: bool,
    pub open: bool,
    /// Live, and its last reply asks the user something: its row has the
    /// mark `◆`.
    pub waiting: bool,
    pub harness: Option<String>,
    pub llm: Option<String>,
    pub usage: Option<Usage>,
    /// Its processes' memory in kB, while live; 0 when not known.
    pub memory: u64,
}

/// The shown nitty's line: harness and model, context, turns, cache reads,
/// and how long it has run or been idle. `now` in seconds since the epoch.
pub fn nitty_line(r: &Row, now: u64) -> String {
    let mut parts = Vec::new();
    let model = r.usage.as_ref().and_then(|u| u.model.clone()).or_else(|| r.llm.clone());
    match (&r.harness, model) {
        (Some(h), Some(m)) => parts.push(format!("{h} {m}")),
        (Some(h), None) => parts.push(h.clone()),
        _ => {}
    }
    if let Some(u) = &r.usage {
        if u.window == 100 {
            parts.push(format!("{}%", u.context));
        } else if u.window > 0 {
            parts.push(format!(
                "{} / {} ({}%)",
                tokens(u.context),
                tokens(u.window),
                u.percent().unwrap_or(0)
            ));
        }
        if u.turns > 0 {
            parts.push(format!("{} turns", u.turns));
        }
        if u.cache_read > 0 {
            parts.push(format!("{} cache", tokens(u.cache_read)));
        }
        let first = u.first.as_deref().and_then(clock::parse);
        let last = u.last.as_deref().and_then(clock::parse);
        if let (Some(f), Some(l)) = (first, last) {
            let idle = now.saturating_sub(l);
            if idle >= 60 {
                parts.push(format!("idle {}", clock::span(idle)));
            } else {
                parts.push(format!("up {}", clock::span(now.saturating_sub(f))));
            }
        }
    }
    parts.join(" · ")
}

/// The global line: live processes against open nitties, how many of them
/// wait for the user (left out when none does), the memory they take, the context the live sessions hold, the cache reads of `today`.
pub fn global_line(rows: &[Row], today: &str) -> String {
    let live = rows.iter().filter(|r| r.live).count();
    let open = rows.iter().filter(|r| r.open).count();
    let waiting = match rows.iter().filter(|r| r.waiting).count() {
        0 => String::new(),
        n => format!(" · ◆ {n} waiting"),
    };
    let held: u64 = rows
        .iter()
        .filter(|r| r.live)
        .filter_map(|r| r.usage.as_ref())
        .filter(|u| u.window > 100)
        .map(|u| u.context)
        .sum();
    let read: u64 = rows.iter().filter_map(|r| r.usage.as_ref()?.per_day.get(today)).sum();
    let mb = rows.iter().filter(|r| r.live).map(|r| r.memory).sum::<u64>() / 1024;
    let memory = match mb {
        0 => String::new(),
        1..1000 => format!(" · {mb} MB"),
        _ => format!(" · {:.1} GB", mb as f64 / 1024.0),
    };
    format!(
        "● {live} live / {open} open{waiting}{memory} · {} held · {} cache today",
        tokens(held),
        tokens(read)
    )
}

/// Averages over every nitty with numbers: turns, and peak context.
pub fn averages(rows: &[Row]) -> Option<(u32, u64)> {
    let us: Vec<&Usage> = rows
        .iter()
        .filter_map(|r| r.usage.as_ref())
        .filter(|u| u.window > 100)
        .collect();
    if us.is_empty() {
        return None;
    }
    let n = us.len() as u64;
    let turns = us.iter().map(|u| u64::from(u.turns)).sum::<u64>() / n;
    let peak = us.iter().map(|u| u.peak).sum::<u64>() / n;
    Some((turns as u32, peak))
}

/// Cache reads per day over every nitty, the last `days` days that have any.
pub fn per_day(rows: &[Row], days: usize) -> Vec<(String, u64)> {
    let mut all: BTreeMap<String, u64> = BTreeMap::new();
    for u in rows.iter().filter_map(|r| r.usage.as_ref()) {
        for (d, n) in &u.per_day {
            *all.entry(d.clone()).or_default() += n;
        }
    }
    let skip = all.len().saturating_sub(days);
    all.into_iter().skip(skip).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(context: u64, turns: u32, peak: u64, day: (&str, u64)) -> Usage {
        Usage {
            context,
            window: 200_000,
            turns,
            cache_read: day.1,
            model: Some("claude-opus-5-5".into()),
            first: Some("2026-12-22T10:00:00Z".into()),
            last: Some("2026-12-22T10:14:30Z".into()),
            peak,
            per_day: [(day.0.to_string(), day.1)].into(),
            ..Usage::default()
        }
    }

    #[test]
    fn the_shown_nittys_line() {
        let r = Row {
            live: true,
            open: true,
            harness: Some("claude".into()),
            llm: None,
            usage: Some(usage(53_003, 12, 60_000, ("2026-12-22", 1_200_000))),
            memory: 0,
            ..Row::default()
        };
        let t = clock::parse("2026-12-22T10:15:00Z").unwrap();
        assert_eq!(
            nitty_line(&r, t),
            "claude claude-opus-5-5 · 53k / 200k (26%) · 12 turns · 1.2M cache · up 15m"
        );
        let t = clock::parse("2026-12-22T10:20:00Z").unwrap();
        assert!(nitty_line(&r, t).ends_with("idle 5m"));
        let pi = Row {
            harness: Some("pi".into()),
            usage: Some(Usage {
                context: 40,
                window: 100,
                ..Usage::default()
            }),
            ..Row::default()
        };
        assert_eq!(nitty_line(&pi, t), "pi · 40%");
        assert_eq!(nitty_line(&Row::default(), t), "");
    }

    #[test]
    fn the_global_line_and_the_averages() {
        let mut rows = [
            Row {
                live: true,
                open: true,
                usage: Some(usage(50_000, 10, 80_000, ("2026-12-22", 1_000_000))),
                ..Row::default()
            },
            Row {
                live: false,
                open: true,
                usage: Some(usage(30_000, 4, 40_000, ("2026-12-21", 500_000))),
                ..Row::default()
            },
            Row {
                live: false,
                open: false,
                ..Row::default()
            },
        ];
        assert_eq!(
            global_line(&rows, "2026-12-22"),
            "● 1 live / 2 open · 50k held · 1.0M cache today"
        );
        rows[0].memory = 75 * 1024;
        rows[1].memory = 9 * 1024;
        assert!(
            global_line(&rows, "2026-12-22").starts_with("● 1 live / 2 open · 75 MB · 50k held"),
            "only the live ones"
        );
        rows[0].waiting = true;
        assert!(global_line(&rows, "2026-12-22").starts_with("● 1 live / 2 open · ◆ 1 waiting · 75 MB"));
        rows[0].memory = 1536 * 1024;
        assert!(global_line(&rows, "2026-12-22").contains(" · 1.5 GB · "));
        assert_eq!(averages(&rows), Some((7, 60_000)));
        assert_eq!(per_day(&rows, 1), [("2026-12-22".to_string(), 1_000_000)]);
        assert_eq!(per_day(&rows, 5).len(), 2);
    }
}
