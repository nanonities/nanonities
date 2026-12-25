//! The network traffic of each session: what its sockets sent and received
//! since the last look, for `monitor.rs`.
//!
//! `ss` (iproute2, Linux) gives the bytes each TCP socket has sent and
//! received, and the process that holds it; no root is needed for one's
//! own processes. A socket belongs to a nitty when its process descends
//! from the nitty's pane: the harness, and what the harness runs. One call
//! takes about 8 ms.
//!
//! A harness's telemetry is not activity. claude sends its log to a host of
//! its own, not to the model's; that host is known by name, and looked up,
//! since its address may change.

use crate::domain::nitty::NittyId;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Where harnesses send telemetry only: claude 2.1.358 (Datadog's intake).
const TELEMETRY: [&str; 1] = ["http-intake.logs.us5.datadoghq.com"];
const LOOKUP_EVERY: Duration = Duration::from_secs(600);

/// A chat whose harness runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Watched {
    pub id: NittyId,
    /// The process of its pane.
    pub pane: u32,
    /// The harness's own process; 0 when not known.
    pub harness: u32,
    /// In a turn, or with jobs in the background.
    pub works: bool,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Socket {
    /// Local and peer address.
    name: String,
    peer: Option<IpAddr>,
    pids: Vec<u32>,
    /// Since it opened.
    sent: u64,
    received: u64,
}

/// Bytes since the last look.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Traffic {
    pub sent: u64,
    pub received: u64,
    /// The part of both that is not the harness's own: a command it runs.
    pub below: u64,
}

#[derive(Default)]
pub struct Net {
    /// Each socket's bytes at the last look; none before the first.
    seen: Option<HashMap<String, (u64, u64)>>,
    telemetry: Arc<Mutex<BTreeSet<IpAddr>>>,
}

impl Net {
    /// Looks the telemetry hosts up, now and then. Until it is known, or
    /// without a name server, their bytes count.
    pub fn watch_telemetry(&self) {
        let to = Arc::downgrade(&self.telemetry);
        std::thread::spawn(move || {
            while let Some(known) = to.upgrade() {
                for host in TELEMETRY {
                    let found = (host, 443).to_socket_addrs().into_iter().flatten();
                    let found: Vec<IpAddr> = found.map(|a| a.ip().to_canonical()).collect();
                    // Older addresses stay: a socket may still be open to one.
                    known.lock().unwrap().extend(found);
                }
                drop(known);
                std::thread::sleep(LOOKUP_EVERY);
            }
        });
    }

    /// The traffic of the chats since the last call; none without `ss`.
    pub fn look(&mut self, chats: &[Watched]) -> Option<BTreeMap<NittyId, Traffic>> {
        Some(self.update(&sockets()?, chats, parent))
    }

    fn update(
        &mut self,
        sockets: &[Socket],
        chats: &[Watched],
        parent: impl Fn(u32) -> Option<u32>,
    ) -> BTreeMap<NittyId, Traffic> {
        let panes: BTreeMap<u32, &Watched> = chats.iter().map(|w| (w.pane, w)).collect();
        let telemetry = self.telemetry.lock().unwrap();
        let mut delta: BTreeMap<NittyId, Traffic> = BTreeMap::new();
        let mut seen = HashMap::new();
        for s in sockets {
            seen.insert(s.name.clone(), (s.sent, s.received));
            // At the first look, how old the bytes are is not known.
            let Some(before) = &self.seen else { continue };
            let old = before.get(&s.name).copied().unwrap_or_default();
            // Fewer than before: the same addresses, a new socket.
            let old = if s.sent < old.0 || s.received < old.1 {
                (0, 0)
            } else {
                old
            };
            let (sent, received) = (s.sent - old.0, s.received - old.1);
            if sent + received == 0 || s.peer.is_some_and(|p| telemetry.contains(&p)) {
                continue;
            }
            if let Some((pid, w)) = s.pids.iter().find_map(|p| Some((*p, owner(*p, &panes, &parent)?))) {
                let t = delta.entry(w.id).or_default();
                t.sent += sent;
                t.received += received;
                if w.harness != 0 && pid != w.harness {
                    t.below += sent + received;
                }
            }
        }
        drop(telemetry);
        self.seen = Some(seen);
        delta
    }
}

fn sockets() -> Option<Vec<Socket>> {
    let out = Command::new("ss")
        .args(["-HOtinp"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).lines().filter_map(parse).collect())
}

/// One line of `ss -HOtinp`; none for a socket without a known process.
fn parse(line: &str) -> Option<Socket> {
    let mut f = line.split_whitespace().skip(3);
    let (local, peer) = (f.next()?, f.next()?);
    let pids: Vec<u32> = line
        .split("pid=")
        .skip(1)
        .filter_map(|s| s.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
        .collect();
    let count = |key: &str| -> u64 { f.clone().find_map(|w| w.strip_prefix(key)?.parse().ok()).unwrap_or(0) };
    (!pids.is_empty()).then(|| Socket {
        name: format!("{local} {peer}"),
        peer: peer.parse::<SocketAddr>().ok().map(|a| a.ip().to_canonical()),
        sent: count("bytes_sent:"),
        received: count("bytes_received:"),
        pids,
    })
}

/// The chat whose pane's process is `pid` or an ancestor of it.
fn owner<'a>(
    mut pid: u32,
    panes: &BTreeMap<u32, &'a Watched>,
    parent: impl Fn(u32) -> Option<u32>,
) -> Option<&'a Watched> {
    // Processes change while they are read: never climb forever.
    for _ in 0..64 {
        if let Some(w) = panes.get(&pid) {
            return Some(w);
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

    fn socket(name: &str, pid: u32, sent: u64, received: u64) -> Socket {
        Socket {
            name: name.into(),
            peer: name.parse().ok(),
            pids: vec![pid],
            sent,
            received,
        }
    }

    fn chat(id: NittyId, pane: u32, harness: u32) -> Watched {
        Watched {
            id,
            pane,
            harness,
            works: true,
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
                peer: "35.190.46.17".parse().ok(),
                pids: vec![70, 71],
                sent: 1802,
                received: 6902,
            }
        );
        let six = parse(r#"ESTAB 0 0 [::ffff:1.1.1.1]:1 [::ffff:2.2.2.2]:2 users:(("a",pid=7,fd=3))"#).unwrap();
        assert_eq!(six.peer, "2.2.2.2".parse().ok());
        assert_eq!(parse("ESTAB 0 0 1.1.1.1:1 2.2.2.2:2 cubic bytes_sent:9"), None);
    }

    #[test]
    fn a_socket_belongs_to_the_pane_above_its_process() {
        let (a, b) = (chat(NittyId(1), 10, 0), chat(NittyId(2), 20, 0));
        let panes = BTreeMap::from([(10, &a), (20, &b)]);
        let parent = |p| {
            BTreeMap::from([(12, 11), (11, 10), (10, 5), (20, 5), (30, 5), (5, 1)])
                .get(&p)
                .copied()
        };
        let of = |p| owner(p, &panes, parent).map(|w| w.id);
        assert_eq!((of(12), of(20), of(30)), (Some(NittyId(1)), Some(NittyId(2)), None));
    }

    #[test]
    fn new_bytes_count_by_direction_and_telemetry_does_not() {
        let mut net = Net::default();
        net.telemetry.lock().unwrap().insert("9.9.9.9".parse().unwrap());
        // 11 is the harness of chat 1, 12 a command below it.
        let chats = [chat(NittyId(1), 10, 11), chat(NittyId(2), 20, 21)];
        let parent = |p: u32| match p {
            12 => Some(11),
            11 => Some(10),
            21 => Some(20),
            _ => None,
        };
        let first = [socket("a", 11, 90_000, 7), socket("9.9.9.9", 21, 5, 5)];
        assert!(
            net.update(&first, &chats, parent).is_empty(),
            "old bytes are not movement"
        );
        let mut telemetry = socket("t", 21, 100_000, 300);
        telemetry.peer = "9.9.9.9".parse().ok();
        let then = [
            socket("a", 11, 90_000, 17),
            socket("c", 12, 100, 5000),
            telemetry,
            socket("d", 99, 1, 5000),
        ];
        let t = net.update(&then, &chats, parent);
        assert_eq!(
            t,
            BTreeMap::from([(
                NittyId(1),
                Traffic {
                    sent: 100,
                    received: 5010,
                    below: 5100
                }
            )])
        );
    }
}
