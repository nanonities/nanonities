//! What each chat at work does now: the model's traffic, or the CPU, disk
//! and network of the command it runs. For the sidebar's second line and
//! mark, and for the line above the prompt.
//!
//! The sidebar takes the samples and writes the readings to a file; the
//! right side reads that file, so both say the same and `ss` runs once.
//! Linux only (`ss`, `/proc`): elsewhere there are no readings, and the
//! lines and marks say what they said without them.

use crate::drive::{Call, Job};
use crate::map::wide;
use crate::net::{Net, Traffic};
use crate::nitty::Store;
use crate::timeline::cut;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::time::{Duration, Instant, SystemTime};

/// Between two samples while a chat works, and while none does.
const EVERY: Duration = Duration::from_millis(250);
const RESTING: Duration = Duration::from_secs(1);
/// What a rate is measured over: long enough for a slow stream, whose
/// pieces come about every half second.
const SPAN: Duration = Duration::from_secs(2);
/// An arrow stays lit this long after the last bytes: a steady stream has a
/// piece about every half second.
const LIT: Duration = Duration::from_millis(750);
/// The model is `quiet` after this long without a byte. At work it was seen
/// to pause for 4 s.
const QUIET: Duration = Duration::from_secs(5);
/// Fewer bytes than this in a second are keep-alives, outside a turn.
const SMALL: u64 = 200;
/// How long the mark of a chat outside a turn stays colored after them.
const HOLD: Duration = Duration::from_millis(2500);
/// A file older than this was left by a sidebar that ended.
const STALE: Duration = Duration::from_secs(3);
/// A total that stays lower for this many samples has lost a process.
const LOST: u32 = 3;
const FILE: &str = "activity.json";

/// A chat whose harness runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Watched {
    pub id: u32,
    /// The process of its pane.
    pub pane: u32,
    /// The harness's own process; 0 when not known.
    pub harness: u32,
    /// In a turn, or with jobs in the background.
    pub works: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reading {
    /// The bytes of the last request, or of the one being sent.
    pub sent: u64,
    pub sending: bool,
    /// Bytes a second.
    pub received: u64,
    pub receiving: bool,
    /// Milliseconds without a byte.
    pub still: u64,
    /// The traffic cannot be read: no `ss`.
    pub blind: bool,
    /// Of the processes below the harness: percent of one core, then bytes
    /// a second.
    pub cpu: u64,
    pub disk: u64,
    pub net: u64,
}

impl Reading {
    fn quiet(&self) -> bool {
        self.blind || self.still >= QUIET.as_millis() as u64
    }

    fn command_moves(&self) -> bool {
        self.cpu + self.disk + self.net > 0
    }

    /// Whether what the chat waits for moves. A shell command is not the
    /// harness's own traffic; a subagent or a web search is.
    pub fn moves(&self, calls: &[Call], jobs: &[Job]) -> bool {
        let shell = if calls.is_empty() {
            !jobs.is_empty() && jobs.iter().all(|j| j.shell)
        } else {
            calls.iter().all(|c| shell(&c.name))
        };
        self.command_moves() || (!shell && !self.quiet())
    }

    /// What the command uses: `cpu 340%`, or `idle`.
    fn uses(&self, shell: bool) -> String {
        match self {
            r if r.cpu > 0 => format!("cpu {}%", r.cpu),
            r if r.net > 0 => format!("net {}/s", bytes(r.net)),
            r if r.disk > 0 => format!("disk {}/s", bytes(r.disk)),
            r if !shell && !r.quiet() => format!("↓ {}/s", bytes(r.received)),
            _ => "idle".into(),
        }
    }
}

/// A call as `fold` names it that runs a command: `Bash: cargo test`.
fn shell(name: &str) -> bool {
    name.split(':').next().is_some_and(|n| n.eq_ignore_ascii_case("bash"))
}

fn bytes(n: u64) -> String {
    match n {
        0..1000 => format!("{n} B"),
        1000..1_000_000 => format!("{} KB", n / 1000),
        1_000_000..10_000_000 => format!("{}.{} MB", n / 1_000_000, n / 100_000 % 10),
        _ => format!("{} MB", n / 1_000_000),
    }
}

/// A line in pieces, each with whether it is lit.
pub type Parts = Vec<(String, bool)>;

pub fn plain(parts: &Parts) -> String {
    parts.iter().map(|p| p.0.as_str()).collect()
}

/// What a chat in a turn does, in at most `room` columns; None when nothing
/// is known about it.
pub fn turn_says(calls: &[Call], r: Option<&Reading>, now: u64, room: usize) -> Option<Parts> {
    if let Some(first) = calls.iter().min_by_key(|c| c.since) {
        let what = Named {
            name: &first.name,
            more: calls.len() - 1,
            since: first.since,
            uses: r.map(|r| r.uses(shell(&first.name))),
        };
        // Short of room, the tool's name goes before the command's.
        let bare = first.name.split_once(": ").map_or(first.name.as_str(), |n| n.1);
        return Some(vec![(what.fit(&["", ""], bare, now, room), false)]);
    }
    let r = r?;
    if r.quiet() {
        // The harness was told of no call: it runs in its own screen.
        if r.command_moves() {
            return Some(vec![(format!("a command · {}", r.uses(true)), false)]);
        }
        let quiet = match r.still / 1000 {
            s @ 0..60 => format!("{s} s"),
            s => crate::clock::lasted(s),
        };
        return (!r.blind).then(|| vec![(format!("model  quiet {quiet}"), false)]);
    }
    let up = format!("↑ {}", bytes(r.sent));
    let down = format!("↓ {}/s", bytes(r.received));
    let gap = if 9 + wide(&up) + wide(&down) <= room { "  " } else { " " };
    Some(vec![
        (format!("model{gap}"), false),
        (up, r.sending),
        (gap.into(), false),
        (down, r.receiving),
    ])
}

/// `in background: Run the tests +1 · 4m 10s · cpu 98%` in `room` columns.
pub fn jobs_say(jobs: &[Job], r: Option<&Reading>, now: u64, room: usize) -> String {
    jobs_line(jobs, r, now, room, &["in background: ", "bg: "])
}

/// The same without the first words.
pub fn jobs_name(jobs: &[Job], r: Option<&Reading>, now: u64, room: usize) -> String {
    jobs_line(jobs, r, now, room, &["", ""])
}

fn jobs_line(jobs: &[Job], r: Option<&Reading>, now: u64, room: usize, leads: &[&str; 2]) -> String {
    let Some(first) = jobs.iter().min_by_key(|j| j.since) else {
        return String::new();
    };
    let what = Named {
        name: &first.name,
        more: jobs.len() - 1,
        since: first.since,
        uses: r.map(|r| r.uses(first.shell)),
    };
    what.fit(leads, &first.name, now, room)
}

struct Named<'a> {
    name: &'a str,
    /// How many others run beside it.
    more: usize,
    since: u64,
    uses: Option<String>,
}

impl Named<'_> {
    /// Whole after the first lead if it fits; then the second lead and the
    /// name cut; then `bare` alone, cut. Never the time.
    fn fit(&self, leads: &[&str; 2], bare: &str, now: u64, room: usize) -> String {
        /// Fewer columns of a name than this say nothing: the lead goes.
        const LEAST: usize = 8;
        let more = if self.more > 0 {
            format!(" +{}", self.more)
        } else {
            String::new()
        };
        let time = crate::clock::lasted(now.saturating_sub(self.since));
        let uses = self.uses.as_ref().map(|u| format!(" · {u}")).unwrap_or_default();
        let tail = format!("{more} · {time}{uses}");
        let whole = format!("{}{}{tail}", leads[0], self.name);
        if wide(&whole) <= room {
            return whole;
        }
        let left = room.saturating_sub(wide(&tail));
        let after = left.saturating_sub(wide(leads[1]));
        // `Bash: c…` says less than `cargo te…`.
        let prefix = wide(self.name) - wide(bare);
        if after >= LEAST + prefix {
            return format!("{}{}{tail}", leads[1], cut(self.name, after));
        }
        let name = cut(bare, left);
        if name.is_empty() {
            return format!("{time}{uses}");
        }
        format!("{name}{tail}")
    }
}

/// Amounts of the last `SPAN`.
#[derive(Default)]
struct Recent(VecDeque<(Instant, u64)>);

impl Recent {
    fn add(&mut self, n: u64, now: Instant) {
        if n > 0 {
            self.0.push_back((now, n));
        }
        while self.0.front().is_some_and(|(t, _)| now - *t >= SPAN) {
            self.0.pop_front();
        }
    }

    fn within(&self, span: Duration, now: Instant) -> u64 {
        self.0.iter().filter(|(t, _)| now - *t < span).map(|(_, n)| n).sum()
    }

    /// A second, for a chat watched since `from`.
    fn rate(&self, from: Instant, now: Instant) -> u64 {
        let over = (now - from).clamp(EVERY, SPAN).as_millis() as u64;
        self.within(SPAN, now) * 1000 / over
    }
}

/// A total that only grows, read from processes that come and go. One that
/// ended in the middle of a look is missing from it once, and is in its
/// parent's count at the next: what counts is growth over the highest.
#[derive(Default)]
struct Total {
    high: Option<u64>,
    lower: u32,
}

impl Total {
    fn grown(&mut self, n: u64) -> u64 {
        let high = self.high.unwrap_or(n);
        self.lower = if n < high { self.lower + 1 } else { 0 };
        // One left the tree, and will not come back.
        let lost = self.lower >= LOST;
        self.high = Some(if lost { n } else { high.max(n) });
        if lost {
            self.lower = 0;
        }
        n.saturating_sub(high)
    }
}

/// What the processes below a harness have used since they started.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Used {
    /// In clock ticks.
    cpu: u64,
    /// In bytes read and written.
    disk: u64,
}

struct Chat {
    harness: u32,
    works: bool,
    from: Instant,
    /// The last byte, or the start of the work.
    byte: Instant,
    /// The last request's bytes, and when the last of them went.
    request: u64,
    sent_at: Option<Instant>,
    sent: Recent,
    received: Recent,
    net: Recent,
    cpu: Recent,
    disk: Recent,
    cpu_total: Total,
    disk_total: Total,
    /// The last bytes that count outside a turn.
    moved: Option<Instant>,
}

impl Chat {
    fn new(w: &Watched, now: Instant) -> Chat {
        Chat {
            harness: w.harness,
            works: w.works,
            from: now,
            byte: now,
            request: 0,
            sent_at: None,
            sent: Recent::default(),
            received: Recent::default(),
            net: Recent::default(),
            cpu: Recent::default(),
            disk: Recent::default(),
            cpu_total: Total::default(),
            disk_total: Total::default(),
            moved: None,
        }
    }

    fn update(&mut self, w: &Watched, t: Traffic, used: Option<Used>, now: Instant) {
        if w.works && !self.works {
            self.byte = now;
            // Not read while it rested.
            (self.cpu_total, self.disk_total) = Default::default();
        }
        self.works = w.works;
        if t.sent + t.received > 0 {
            self.byte = now;
        }
        // A new request; an acknowledgement in the middle of a reply is not.
        if t.sent >= SMALL && self.sent_at.is_none_or(|at| now - at >= SPAN) {
            self.request = 0;
        }
        if t.sent > 0 {
            self.request += t.sent;
            self.sent_at = Some(now);
        }
        self.sent.add(t.sent, now);
        self.received.add(t.received, now);
        self.net.add(t.below, now);
        let used = used.map(|u| (self.cpu_total.grown(u.cpu), self.disk_total.grown(u.disk)));
        let (cpu, disk) = used.unwrap_or_default();
        self.cpu.add(cpu, now);
        self.disk.add(disk, now);
        let second = Duration::from_secs(1);
        if self.sent.within(second, now) + self.received.within(second, now) >= SMALL {
            self.moved = Some(now);
        }
    }

    fn reading(&self, now: Instant, blind: bool, ticks: u64) -> Reading {
        Reading {
            sent: self.request,
            sending: self.sent.within(LIT, now) > 0,
            received: self.received.rate(self.from, now),
            receiving: self.received.within(LIT, now) > 0,
            still: (now - self.byte).as_millis() as u64,
            blind,
            cpu: self.cpu.rate(self.from, now) * 100 / ticks,
            disk: self.disk.rate(self.from, now),
            net: self.net.rate(self.from, now),
        }
    }
}

/// Takes the samples. In the sidebar only.
pub struct Sampler {
    net: Net,
    chats: BTreeMap<u32, Chat>,
    sampled: Option<Instant>,
    /// Clock ticks in a second.
    ticks: u64,
    /// The file has readings of chats at work.
    wrote: bool,
    pub readings: BTreeMap<u32, Reading>,
    /// The chats outside a turn with traffic now.
    pub traffic: BTreeSet<u32>,
}

impl Default for Sampler {
    fn default() -> Self {
        // SAFETY: asks for a constant of the system.
        let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        Sampler {
            net: Net::default(),
            chats: BTreeMap::new(),
            sampled: None,
            ticks: u64::try_from(ticks).unwrap_or(100).max(1),
            wrote: false,
            readings: BTreeMap::new(),
            traffic: BTreeSet::new(),
        }
    }
}

impl Sampler {
    /// One that leaves out the telemetry of the harnesses.
    pub fn start() -> Sampler {
        let s = Sampler::default();
        s.net.watch_telemetry();
        s
    }

    /// How long until the next sample is due.
    pub fn due(&self, chats: &[Watched]) -> Duration {
        let every = if chats.iter().any(|w| w.works) { EVERY } else { RESTING };
        self.sampled
            .map_or(Duration::ZERO, |t| every.saturating_sub(t.elapsed()))
    }

    /// Takes a sample if one is due, and writes it for the right side.
    pub fn tick(&mut self, chats: &[Watched], store: &Store) {
        if cfg!(not(target_os = "linux")) || !self.due(chats).is_zero() {
            return;
        }
        self.sampled = Some(Instant::now());
        let traffic = if chats.is_empty() {
            Some(BTreeMap::new())
        } else {
            self.net.look(chats)
        };
        let used = chats
            .iter()
            .filter(|w| w.works)
            .filter_map(|w| Some((w.id, below(w.harness)?)))
            .collect();
        self.update(chats, traffic, &used, Instant::now());
        // Once more when the last one ended, then not again.
        let any = !self.readings.is_empty();
        if any || self.wrote {
            // A reading that is not written is one that is not shown.
            let _ = save(store, &self.readings);
            self.wrote = any;
        }
    }

    fn update(
        &mut self,
        chats: &[Watched],
        traffic: Option<BTreeMap<u32, Traffic>>,
        used: &BTreeMap<u32, Used>,
        now: Instant,
    ) {
        let blind = traffic.is_none();
        let traffic = traffic.unwrap_or_default();
        self.chats
            .retain(|id, c| chats.iter().any(|w| w.id == *id && w.harness == c.harness));
        self.readings.clear();
        self.traffic.clear();
        for w in chats {
            let c = self.chats.entry(w.id).or_insert_with(|| Chat::new(w, now));
            let t = traffic.get(&w.id).copied().unwrap_or_default();
            c.update(w, t, used.get(&w.id).copied(), now);
            if w.works {
                self.readings.insert(w.id, c.reading(now, blind, self.ticks));
            } else if c.moved.is_some_and(|t| now - t < HOLD) {
                self.traffic.insert(w.id);
            }
        }
    }
}

fn save(store: &Store, readings: &BTreeMap<u32, Reading>) -> Result<()> {
    let (tmp, to) = (store.dir().join("activity.json.new"), store.dir().join(FILE));
    fs::write(&tmp, serde_json::to_string(readings)?)?;
    Ok(fs::rename(tmp, to)?)
}

/// The sidebar's last readings; none when it does not run.
pub fn load(store: &Store) -> BTreeMap<u32, Reading> {
    let path = store.dir().join(FILE);
    let fresh = fs::metadata(&path)
        .and_then(|m| m.modified())
        .is_ok_and(|t| SystemTime::now().duration_since(t).unwrap_or_default() < STALE);
    fresh
        .then(|| serde_json::from_str(&fs::read_to_string(path).ok()?).ok())
        .flatten()
        .unwrap_or_default()
}

/// The harness of a pane whose driver did not say it: the child of n8s's own
/// process there, or the pane's process itself.
pub fn harness_of(pane: u32) -> u32 {
    let n8s = fs::read_to_string(format!("/proc/{pane}/comm")).is_ok_and(|c| c.trim() == "n8s");
    if n8s {
        children(pane).first().copied().unwrap_or(0)
    } else {
        pane
    }
}

/// By parent, not by session or group: a command may have its own.
fn children(pid: u32) -> Vec<u32> {
    let mut all = Vec::new();
    // Each thread lists the processes that it started.
    for t in fs::read_dir(format!("/proc/{pid}/task"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let list = fs::read_to_string(t.path().join("children")).unwrap_or_default();
        all.extend(list.split_whitespace().filter_map(|p| p.parse::<u32>().ok()));
    }
    all
}

/// What the processes below the harness have used, with those that ended:
/// the system adds their use to the parent that waited for them. For the
/// harness itself only that part counts, and none of its disk use, which
/// cannot be told apart. A parent is read before its children, so that one
/// that ends meanwhile is missed, never counted twice.
fn below(harness: u32) -> Option<Used> {
    let mut used = Used {
        cpu: ticks(harness)?.1,
        disk: 0,
    };
    let mut next = children(harness);
    let mut seen = BTreeSet::from([harness]);
    while let Some(pid) = next.pop() {
        if !seen.insert(pid) {
            continue;
        }
        let Some((own, ended)) = ticks(pid) else { continue };
        used.cpu += own + ended;
        used.disk += disk(pid);
        next.extend(children(pid));
    }
    Some(used)
}

/// The CPU time of a process, and that of its children that ended.
fn ticks(pid: u32) -> Option<(u64, u64)> {
    parse_ticks(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

fn parse_ticks(stat: &str) -> Option<(u64, u64)> {
    // The name, in parentheses, may hold spaces and parentheses.
    let f: Vec<u64> = stat
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .skip(11)
        .take(4)
        .filter_map(|n| n.parse().ok())
        .collect();
    (f.len() == 4).then(|| (f[0] + f[1], f[2] + f[3]))
}

fn disk(pid: u32) -> u64 {
    let io = fs::read_to_string(format!("/proc/{pid}/io")).unwrap_or_default();
    io.lines()
        .filter_map(|l| l.strip_prefix("read_bytes: ").or(l.strip_prefix("write_bytes: ")))
        .filter_map(|n| n.trim().parse::<u64>().ok())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: Watched = Watched {
        id: 1,
        pane: 10,
        harness: 11,
        works: true,
    };

    fn call(name: &str, since: u64) -> Call {
        Call {
            id: name.into(),
            name: name.into(),
            since,
        }
    }

    /// Samples every 250 ms, from `from` to `to` in milliseconds.
    fn feed(s: &mut Sampler, w: Watched, t0: Instant, span: (u64, u64), each: impl Fn(u64) -> (Traffic, Used)) {
        for ms in (span.0..span.1).step_by(250) {
            let (t, u) = each(ms);
            s.update(
                &[w],
                Some(BTreeMap::from([(1, t)])),
                &BTreeMap::from([(1, u)]),
                t0 + Duration::from_millis(ms),
            );
        }
    }

    fn got(received: u64) -> (Traffic, Used) {
        let t = Traffic {
            received,
            ..Traffic::default()
        };
        (t, Used::default())
    }

    #[test]
    fn a_thinking_model_moves_at_40_bytes_a_second_then_is_quiet() {
        let (mut s, t0) = (Sampler::default(), Instant::now());
        feed(&mut s, W, t0, (0, 6000), |ms| got(if ms % 1000 == 0 { 40 } else { 0 }));
        let r = &s.readings[&1];
        assert!(r.moves(&[], &[]), "{r:?}");
        assert_eq!(
            plain(&turn_says(&[], Some(r), 0, 27).unwrap()),
            "model  ↑ 0 B  ↓ 40 B/s"
        );
        // The last byte came at 5 s.
        feed(&mut s, W, t0, (6000, 19_250), |_| got(0));
        let r = &s.readings[&1];
        assert!(!r.moves(&[], &[]));
        assert_eq!(plain(&turn_says(&[], Some(r), 0, 27).unwrap()), "model  quiet 14 s");
        // Outside a turn that is a keep-alive.
        let rests = Watched { works: false, ..W };
        let mut s = Sampler::default();
        feed(&mut s, rests, t0, (0, 6000), |ms| {
            got(if ms % 1000 == 0 { 40 } else { 0 })
        });
        assert!(s.traffic.is_empty() && s.readings.is_empty());
        feed(&mut s, rests, t0, (6000, 6250), |_| got(200));
        assert_eq!(s.traffic, BTreeSet::from([1]));
    }

    #[test]
    fn quiet_counts_from_the_start_of_the_turn_at_the_most() {
        let (mut s, t0) = (Sampler::default(), Instant::now());
        feed(&mut s, Watched { works: false, ..W }, t0, (0, 60_000), |_| got(0));
        feed(&mut s, W, t0, (60_000, 62_000), |_| got(0));
        assert!(s.readings[&1].still < 2000);
    }

    #[test]
    fn the_arrows_are_lit_by_direction_and_a_request_is_summed() {
        let (mut s, t0) = (Sampler::default(), Instant::now());
        let up = |sent| {
            let t = Traffic {
                sent,
                ..Traffic::default()
            };
            (t, Used::default())
        };
        feed(&mut s, W, t0, (0, 1000), |_| up(10_250));
        let parts = turn_says(&[], Some(&s.readings[&1]), 0, 27).unwrap();
        assert_eq!(plain(&parts), "model  ↑ 41 KB  ↓ 0 B/s");
        assert_eq!(
            parts.iter().map(|p| p.1).collect::<Vec<_>>(),
            [false, true, false, false]
        );
        feed(&mut s, W, t0, (1000, 4000), |_| got(210));
        let parts = turn_says(&[], Some(&s.readings[&1]), 0, 27).unwrap();
        assert_eq!(plain(&parts), "model  ↑ 41 KB  ↓ 840 B/s");
        assert_eq!(
            parts.iter().map(|p| p.1).collect::<Vec<_>>(),
            [false, false, false, true]
        );
        // The next request starts from nothing.
        feed(&mut s, W, t0, (4000, 4250), |_| up(5000));
        assert_eq!(s.readings[&1].sent, 5000);
        // Never wider than the room.
        let r = Reading {
            sent: 999_999,
            received: 999_999,
            ..Reading::default()
        };
        let parts = turn_says(&[], Some(&r), 0, 26).unwrap();
        assert_eq!(plain(&parts), "model ↑ 999 KB ↓ 999 KB/s");
    }

    #[test]
    fn a_command_is_read_by_its_processes_not_by_the_harness() {
        let (mut s, t0) = (Sampler::default(), Instant::now());
        s.ticks = 100;
        let bash = [call("Bash: cargo test", 20)];
        let cpu = |cpu, received| {
            let t = Traffic {
                received,
                ..Traffic::default()
            };
            (t, Used { cpu, disk: 0 })
        };
        // 3.4 cores; what was used before the first sample does not count.
        feed(&mut s, W, t0, (0, 4000), |ms| cpu(70_000 + ms * 34 / 100, 0));
        let r = &s.readings[&1];
        let says = |r: &Reading, room| plain(&turn_says(&bash, Some(r), 100, room).unwrap());
        assert_eq!(says(r, 60), "Bash: cargo test · 1m 20s · cpu 340%");
        assert!(r.moves(&bash, &[]));
        // It sleeps, and the harness's own traffic goes on.
        feed(&mut s, W, t0, (4000, 8000), |_| cpu(80_000, 500));
        feed(&mut s, W, t0, (8000, 11_000), |_| cpu(80_000, 500));
        let r = &s.readings[&1];
        assert_eq!(says(r, 60), "Bash: cargo test · 1m 20s · idle");
        assert!(!r.moves(&bash, &[]));
        // For a subagent that traffic is the work.
        let agent = [call("Agent: Look", 20)];
        assert!(r.moves(&agent, &[]));
        assert_eq!(
            plain(&turn_says(&agent, Some(r), 100, 60).unwrap()),
            "Agent: Look · 1m 20s · ↓ 2 KB/s"
        );
    }

    #[test]
    fn thirty_columns_cut_the_name_never_the_time() {
        let r = |cpu| Reading {
            cpu,
            ..Reading::default()
        };
        let says = |calls: &[Call], r: Option<&Reading>, now| plain(&turn_says(calls, r, now, 27).unwrap());
        let long = call("Bash: cargo test --all-features", 20);
        assert_eq!(
            says(std::slice::from_ref(&long), Some(&r(0)), 29),
            "Bash: cargo te… · 9s · idle"
        );
        assert_eq!(
            says(std::slice::from_ref(&long), Some(&r(340)), 100),
            "cargo… · 1m 20s · cpu 340%"
        );
        let two = [long.clone(), call("Bash: b", 30)];
        assert_eq!(says(&two, Some(&r(1600)), 760), "c… +1 · 12m 20s · cpu 1600%");
        for now in [21, 100, 800, 9000, 90_000] {
            for cpu in [0, 5, 100, 1600] {
                let line = says(&two, Some(&r(cpu)), now);
                assert!(
                    wide(&line) <= 27 && line.contains(&crate::clock::lasted(now - 20)),
                    "{line}"
                );
            }
        }
        assert_eq!(says(&two[1..], None, 40), "Bash: b · 10s");
        let job = Job {
            name: "Run the tests".into(),
            since: 0,
            shell: true,
        };
        assert_eq!(
            jobs_say(&[job.clone(), job], Some(&r(98)), 250, 27),
            "Run… +1 · 4m 10s · cpu 98%"
        );
    }

    #[test]
    fn a_total_ignores_a_process_missed_once_but_not_one_that_left() {
        let mut t = Total::default();
        assert_eq!([500, 510, 10, 520].map(|n| t.grown(n)), [0, 10, 0, 10]);
        assert_eq!([20, 30, 40, 50, 60].map(|n| t.grown(n)), [0, 0, 0, 10, 10]);
    }

    #[test]
    fn without_ss_a_turn_says_nothing_new_and_a_command_still_does() {
        let (mut s, t0) = (Sampler::default(), Instant::now());
        s.update(&[W], None, &BTreeMap::new(), t0);
        let r = &s.readings[&1];
        assert_eq!(turn_says(&[], Some(r), 0, 27), None);
        assert_eq!(
            plain(&turn_says(&[call("Bash: a", 1)], Some(r), 2, 27).unwrap()),
            "Bash: a · 1s · idle"
        );
    }

    #[test]
    fn a_stat_line_with_a_strange_name() {
        let stat = "7 (a) b (c) S 1 7 7 0 -1 4194304 1 2 3 4 50 6 700 80 20 0 1 0 99";
        assert_eq!(parse_ticks(stat), Some((56, 780)));
        assert_eq!(parse_ticks("7 (a) S 1"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_busy_child_counts_while_it_runs_and_after_it() {
        // This process is not the parent: other tests have children too.
        let mut sh = std::process::Command::new("sh")
            .args([
                "-c",
                "setsid sh -c 'i=0; while [ $i -lt 300000 ]; do i=$((i+1)); done' & wait; read x",
            ])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let start = Instant::now();
        let used = || below(sh.id()).map_or(0, |u| u.cpu);
        while used() < 5 || !children(sh.id()).is_empty() {
            assert!(start.elapsed().as_secs() < 30, "{}", used());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(used() >= 5, "what ended still counts");
        drop(sh.stdin.take());
        sh.wait().unwrap();
        assert_eq!(below(u32::MAX), None);
    }
}
