//! Which sessions have network traffic now, for the marks in the sidebar.
//!
//! `ss` (iproute2, Linux) gives the bytes each TCP socket has sent and
//! received, and the process that holds it; no root is needed for one's
//! own processes. A socket belongs to a nitty when its process descends
//! from the nitty's pane: the harness, and what the harness runs. Without
//! `ss` nothing ever moves and the marks stay as they were.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Fewer bytes than this between two samples are keep-alives, not movement.
/// A starting value.
const QUIET: u64 = 200;
/// How long a mark keeps moving after the last bytes: longer than the time
/// between two samples, so that a steady reply does not flicker.
const HOLD: Duration = Duration::from_millis(2500);
const EVERY: Duration = Duration::from_millis(900);

#[derive(Debug, PartialEq)]
struct Socket {
    /// Local and peer address.
    name: String,
    pids: Vec<u32>,
    /// Sent and received since it opened.
    bytes: u64,
}

#[derive(Default)]
pub struct Net {
    /// Each socket's bytes at the last sample; none before the first.
    seen: Option<HashMap<String, u64>>,
    sampled: Option<Instant>,
    moved: BTreeMap<u32, Instant>,
}

impl Net {
    /// The nitties with traffic now. `panes` maps a pane's process to its
    /// nitty.
    pub fn moving(&mut self, panes: &BTreeMap<u32, u32>) -> BTreeSet<u32> {
        let now = Instant::now();
        if self.sampled.is_none_or(|t| now - t >= EVERY) {
            self.sampled = Some(now);
            let sockets = if panes.is_empty() { Vec::new() } else { sockets() };
            self.update(&sockets, |pid| owner(pid, panes, parent), now);
        }
        self.moved
            .iter()
            .filter(|(_, t)| now - **t < HOLD)
            .map(|(id, _)| *id)
            .collect()
    }

    fn update(&mut self, sockets: &[Socket], nitty_of: impl Fn(u32) -> Option<u32>, now: Instant) {
        let mut delta: BTreeMap<u32, u64> = BTreeMap::new();
        let mut seen = HashMap::new();
        for s in sockets {
            seen.insert(s.name.clone(), s.bytes);
            // At the first sample, how old the bytes are is not known.
            let Some(before) = &self.seen else { continue };
            let old = before.get(&s.name).copied().unwrap_or(0);
            // Fewer than before: the same addresses, a new socket.
            let new = s.bytes.checked_sub(old).unwrap_or(s.bytes);
            if new > 0
                && let Some(id) = s.pids.iter().find_map(|p| nitty_of(*p))
            {
                *delta.entry(id).or_default() += new;
            }
        }
        self.seen = Some(seen);
        for (id, n) in delta {
            if n >= QUIET {
                self.moved.insert(id, now);
            }
        }
    }
}

fn sockets() -> Vec<Socket> {
    let out = Command::new("ss")
        .args(["-HOtinp"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).lines().filter_map(parse).collect())
        .unwrap_or_default()
}

/// One line of `ss -HOtinp`; none for a socket without a known process.
fn parse(line: &str) -> Option<Socket> {
    let mut f = line.split_whitespace().skip(3);
    let name = format!("{} {}", f.next()?, f.next()?);
    let pids: Vec<u32> = line
        .split("pid=")
        .skip(1)
        .filter_map(|s| s.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
        .collect();
    let count = |key: &str| -> u64 { f.clone().find_map(|w| w.strip_prefix(key)?.parse().ok()).unwrap_or(0) };
    let bytes = count("bytes_sent:") + count("bytes_received:");
    (!pids.is_empty()).then_some(Socket { name, pids, bytes })
}

/// The nitty whose pane's process is `pid` or an ancestor of it.
fn owner(mut pid: u32, panes: &BTreeMap<u32, u32>, parent: impl Fn(u32) -> Option<u32>) -> Option<u32> {
    // Processes change while they are read: never climb forever.
    for _ in 0..64 {
        if let Some(id) = panes.get(&pid) {
            return Some(*id);
        }
        pid = parent(pid).filter(|p| *p > 1)?;
    }
    None
}

fn parent(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name, in parentheses, may hold spaces and parentheses.
    stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn socket(name: &str, pid: u32, bytes: u64) -> Socket {
        Socket {
            name: name.into(),
            pids: vec![pid],
            bytes,
        }
    }

    #[test]
    fn a_line_of_ss() {
        let line = r#"ESTAB 0      0      192.168.1.2:36104   35.190.46.17:443 users:(("claude",pid=70,fd=30),("a b",pid=71,fd=3)) cubic rto:228 bytes_sent:1802 bytes_acked:1803 bytes_received:6902 segs_out:415"#;
        let s = parse(line).unwrap();
        assert_eq!(
            s,
            Socket {
                name: "192.168.1.2:36104 35.190.46.17:443".into(),
                pids: vec![70, 71],
                bytes: 8704
            }
        );
        assert_eq!(parse("ESTAB 0 0 1.1.1.1:1 2.2.2.2:2 cubic bytes_sent:9"), None);
    }

    #[test]
    fn a_socket_belongs_to_the_pane_above_its_process() {
        let panes = BTreeMap::from([(10, 1), (20, 2)]);
        let parent = |p| {
            BTreeMap::from([(12, 11), (11, 10), (10, 5), (20, 5), (30, 5), (5, 1)])
                .get(&p)
                .copied()
        };
        assert_eq!(owner(12, &panes, parent), Some(1));
        assert_eq!(owner(20, &panes, parent), Some(2));
        assert_eq!(owner(30, &panes, parent), None);
    }

    #[test]
    fn only_new_bytes_past_the_keep_alives_move() {
        let t = Instant::now();
        let mut net = Net::default();
        let of = |p: u32| (p < 10).then_some(p);
        net.update(&[socket("a", 1, 90_000), socket("b", 2, 500)], of, t);
        assert!(net.moved.is_empty(), "old bytes are not movement");
        net.update(
            &[
                socket("a", 1, 90_040),
                socket("b", 2, 500 + QUIET),
                socket("c", 3, 5000),
                socket("d", 99, 5000),
            ],
            of,
            t,
        );
        assert_eq!(net.moved.keys().copied().collect::<Vec<_>>(), [2, 3]);
    }
}
