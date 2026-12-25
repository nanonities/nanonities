//! The numbers on the status bar and at the foot of the sidebar: the shown
//! nitty's, and the global ones over every nitty (UI points 15–19).
//!
//! The bar is tmux's pane border (`pane-border-status bottom`). The shown
//! nitty's line is the pane option `@n8s_stats`, so it moves with the pane
//! on `swap-pane`; the global line is the session option `@n8s_global`. The
//! sidebar writes both on its one-second reread.

use crate::clock;
use crate::usage::{Sent, Usage, tokens};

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
/// wait for the user (left out when none does), the memory they take, the context
/// the live sessions hold, the cache reads of the local day of `now`.
pub fn global_line(rows: &[Row], now: u64) -> String {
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
    let read: u64 = read_since(rows.iter().filter_map(|r| r.usage.as_ref()), now, 0);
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

/// The nitties whose turns and peak are known: not those with only a percent.
pub fn counted<'a>(all: impl IntoIterator<Item = &'a Usage>) -> Vec<&'a Usage> {
    all.into_iter().filter(|u| u.window > 100).collect()
}

pub fn average(of: &[u64]) -> f64 {
    of.iter().sum::<u64>() as f64 / of.len().max(1) as f64
}

/// The middle one, or between the two in the middle.
pub fn median(of: &[u64]) -> f64 {
    let mut of = of.to_vec();
    of.sort_unstable();
    match of.len() {
        0 => 0.0,
        n if n % 2 == 1 => of[n / 2] as f64,
        n => average(&of[n / 2 - 1..=n / 2]),
    }
}

/// When each of the last `n` local days began, today's last.
pub fn days(now: u64, n: u32) -> Vec<u64> {
    (0..n).rev().map(|back| clock::day(now, back)).collect()
}

/// When each of the last `n` hours began, the one running last.
pub fn hours(now: u64, n: u32) -> Vec<u64> {
    let last = clock::hour(now);
    (0..n)
        .rev()
        .map(|back| last.saturating_sub(u64::from(back) * 3600))
        .collect()
}

/// What was sent from each of `starts` to the next, the last without an end.
/// Nothing sent is an empty one, not left out.
pub fn sent<'a>(all: impl IntoIterator<Item = &'a Usage>, starts: &[u64]) -> Vec<Sent> {
    let mut out = vec![Sent::default(); starts.len()];
    let Some(first) = starts.first() else { return out };
    for (hour, n) in all.into_iter().flat_map(|u| u.hours.range(first..)) {
        out[starts.partition_point(|s| s <= hour) - 1] += *n;
    }
    out
}

/// Cache reads since the local day `back` days before today's.
pub fn read_since<'a>(all: impl IntoIterator<Item = &'a Usage>, now: u64, back: u32) -> u64 {
    sent(all, &[clock::day(now, back)])[0].cache_read
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(context: u64, turns: u32, peak: u64, (at, read): (&str, u64)) -> Usage {
        Usage {
            context,
            window: 200_000,
            turns,
            cache_read: read,
            model: Some("claude-opus-5-5".into()),
            first: Some("2026-12-22T10:00:00Z".into()),
            last: Some("2026-12-22T10:14:30Z".into()),
            peak,
            hours: [(
                clock::parse(at).unwrap(),
                Sent {
                    cache_read: read,
                    ..Sent::default()
                },
            )]
            .into(),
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
            usage: Some(usage(53_003, 12, 60_000, ("2026-12-22T10:00:00Z", 1_200_000))),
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
    fn the_global_line() {
        // Local midnight is between the two hours of cache reads.
        let now = clock::parse("2026-12-22T09:00:00Z").unwrap();
        let mut rows = [
            Row {
                live: true,
                open: true,
                usage: Some(usage(50_000, 10, 80_000, ("2026-12-21T23:00:00Z", 1_000_000))),
                ..Row::default()
            },
            Row {
                live: false,
                open: true,
                usage: Some(usage(30_000, 4, 40_000, ("2026-12-21T22:00:00Z", 500_000))),
                ..Row::default()
            },
            Row {
                live: false,
                open: false,
                ..Row::default()
            },
        ];
        assert_eq!(
            global_line(&rows, now),
            "● 1 live / 2 open · 50k held · 1.0M cache today"
        );
        rows[0].memory = 75 * 1024;
        rows[1].memory = 9 * 1024;
        assert!(
            global_line(&rows, now).starts_with("● 1 live / 2 open · 75 MB · 50k held"),
            "only the live ones"
        );
        rows[0].waiting = true;
        assert!(global_line(&rows, now).starts_with("● 1 live / 2 open · ◆ 1 waiting · 75 MB"));
        rows[0].memory = 1536 * 1024;
        assert!(global_line(&rows, now).contains(" · 1.5 GB · "));
    }

    #[test]
    fn hours_and_days_keep_the_empty_ones() {
        let at = |t: &str| clock::parse(t).unwrap();
        let now = at("2026-12-22T09:30:00Z");
        let all = [
            usage(1, 1, 1, ("2026-12-21T23:00:00Z", 100)),
            usage(1, 1, 1, ("2026-12-21T22:00:00Z", 20)),
            usage(1, 1, 1, ("2026-12-19T12:00:00Z", 3)),
            usage(1, 1, 1, ("2026-11-01T12:00:00Z", 7)),
        ];
        let read = |starts: &[u64]| -> Vec<u64> { sent(&all, starts).iter().map(|s| s.cache_read).collect() };
        assert_eq!(read(&days(now, 5)), [0, 3, 0, 20, 100], "by the local midnight");
        let h = hours(now, 24);
        assert_eq!((h[0], h[23]), (at("2026-12-21T10:00:00Z"), at("2026-12-22T09:00:00Z")));
        let mut want = [0; 24];
        (want[12], want[13]) = (20, 100);
        assert_eq!(read(&h), want);
        assert_eq!((read_since(&all, now, 0), read_since(&all, now, 6)), (100, 123));
        assert_eq!(sent(&all, &[]), []);
    }

    #[test]
    fn averages_and_medians() {
        assert_eq!((average(&[1, 2, 1, 1]), median(&[9, 1, 2])), (1.25, 2.0));
        assert_eq!((median(&[1, 2, 30, 1]), median(&[]), average(&[])), (1.5, 0.0, 0.0));
        let percent = Usage {
            window: 100,
            ..Usage::default()
        };
        assert_eq!(
            counted([&percent, &usage(1, 1, 1, ("2026-12-21T23:00:00Z", 0))]).len(),
            1
        );
    }
}
