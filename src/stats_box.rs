//! The statistics: how much was sent and read again, in the map's band (UI
//! points 22 to 24). A bar graph on top, the figures below it by scrolling. A
//! click on the left pane's foot opens and closes it (`sidebar.rs`).

use crate::clock;
use crate::map::{HEIGHT, Map, wide};
use crate::nitty::Store;
use crate::prompt::wrap;
use crate::stats;
use crate::timeline::cut;
use crate::usage::{Sent, Usage, tokens};
use anyhow::Result;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::fs;
use std::io::ErrorKind;

/// In `.nanonities/` while the box is open: the left pane opens it, the
/// timeline draws it.
const OPEN: &str = "stats";
/// The rows of the bars.
const BARS: usize = 5;
/// The columns left of the bars: the scale and the line.
const SCALE: usize = 7;
/// The most columns of a bar and the space after it.
const BAR: usize = 4;
/// How many chats the list of the most cache reads has.
const MOST: usize = 5;

pub fn is_open(store: &Store) -> bool {
    store.dir().join(OPEN).exists()
}

/// Opens or closes it. The map's own file stays, so closing brings the map
/// back. Gives back whether it is open now.
pub fn toggle(store: &Store) -> Result<bool> {
    let open = !is_open(store);
    if open {
        fs::write(store.dir().join(OPEN), "")?;
    } else {
        close(store)?;
    }
    Ok(open)
}

pub fn close(store: &Store) -> Result<()> {
    match fs::remove_file(store.dir().join(OPEN)) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// A chat that has numbers.
#[derive(Debug, Clone)]
pub struct Counted {
    pub id: u32,
    pub title: String,
    pub usage: Usage,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Per {
    Hour,
    #[default]
    Day,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Show {
    #[default]
    CacheReads,
    Context,
    Messages,
}

#[derive(Debug, Clone, Copy)]
enum Switch {
    Per(Per),
    Show(Show),
}

const PER: [(&str, Per); 2] = [("hours", Per::Hour), ("days", Per::Day)];
const SHOW: [(&str, Show); 3] = [
    ("cache reads", Show::CacheReads),
    ("context", Show::Context),
    ("messages", Show::Messages),
];

impl Show {
    fn of(self, s: &Sent) -> u64 {
        match self {
            Show::CacheReads => s.cache_read,
            Show::Context => s.context / s.requests.max(1),
            Show::Messages => s.messages,
        }
    }
}

/// A line of the box, and the chat a click on it opens.
type Row = (Line<'static>, Option<u32>);

#[derive(Default)]
pub struct StatsBox {
    open: bool,
    /// Every chat that has numbers.
    pub chats: Vec<Counted>,
    per: Per,
    show: Show,
    /// The first line on screen.
    top: usize,
    area: Rect,
    switches: Vec<(Rect, Switch)>,
    hits: Vec<(Rect, u32)>,
}

impl StatsBox {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// It opens at its graph.
    pub fn set_open(&mut self, open: bool) {
        (self.open, self.top) = (open, 0);
    }

    /// Whether the last draw had it there.
    pub fn holds(&self, x: u16, y: u16) -> bool {
        self.area.contains((x, y).into())
    }

    /// The rows it takes from the top of the window.
    pub fn height(&self) -> u16 {
        self.area.height
    }

    /// The next draw ends it at the last line.
    pub fn scroll(&mut self, by: isize) {
        self.top = self.top.saturating_add_signed(by);
    }

    /// Turns a switch, and brings its graph in view; else the chat to open.
    pub fn click(&mut self, x: u16, y: u16) -> Option<u32> {
        let at = (x, y).into();
        if let Some((_, switch)) = self.switches.iter().find(|(r, _)| r.contains(at)) {
            match *switch {
                Switch::Per(p) => self.per = p,
                Switch::Show(s) => self.show = s,
            }
            self.top = 0;
            return None;
        }
        self.hits.iter().find(|(r, _)| r.contains(at)).map(|h| h.1)
    }

    /// Draws the box at the top of `area` and gives back the rest. `now` in
    /// seconds since the epoch.
    pub fn draw(&mut self, f: &mut Frame, area: Rect, now: u64) -> Rect {
        self.hits.clear();
        self.switches.clear();
        self.area = Rect::default();
        if !self.open || !Map::fits(area) {
            return area;
        }
        self.area = Rect { height: HEIGHT, ..area };
        let width = usize::from(area.width);
        let mut rows = self.graph(width, now);
        rows.extend(self.figures(width, now));
        let shown = usize::from(HEIGHT - 2);
        self.top = self.top.min(rows.len().saturating_sub(shown));
        let below = rows.len() - (self.top + shown).min(rows.len());

        self.heading(f, Rect { height: 1, ..area }, below);
        for (i, (line, id)) in rows.into_iter().skip(self.top).take(shown).enumerate() {
            let at = Rect {
                y: area.y + 1 + i as u16,
                height: 1,
                ..area
            };
            f.render_widget(Paragraph::new(line), at);
            self.hits.extend(id.map(|id| (at, id)));
        }
        let edge = Rect {
            y: area.y + HEIGHT - 1,
            height: 1,
            ..area
        };
        f.render_widget(Paragraph::new("─".repeat(width).dark_gray()), edge);
        Rect {
            y: area.y + HEIGHT,
            height: area.height - HEIGHT,
            ..area
        }
    }

    /// The name, the two switches, and what is below as far as it has room.
    fn heading(&mut self, f: &mut Frame, area: Rect, below: usize) {
        let mut spans = vec![" STATISTICS ".bold()];
        let mut x = 12;
        let mut put = |name: &str, on: bool, switch: Switch, gap: &str| {
            spans.push(Span::raw(gap.to_string()));
            x += gap.len();
            let text = if on {
                format!("[{name}]").cyan().bold()
            } else {
                format!(" {name} ").dark_gray()
            };
            let at = Rect {
                x: area.x.saturating_add(x as u16),
                width: text.width() as u16,
                ..area
            };
            x += text.width();
            spans.push(text);
            self.switches.push((at.intersection(area), switch));
        };
        for (i, (name, per)) in PER.into_iter().enumerate() {
            put(name, per == self.per, Switch::Per(per), if i == 0 { " " } else { "" });
        }
        for (i, (name, show)) in SHOW.into_iter().enumerate() {
            put(
                name,
                show == self.show,
                Switch::Show(show),
                if i == 0 { "  " } else { "" },
            );
        }
        f.render_widget(Paragraph::new(Line::from(spans)), area);
        let more = if below > 0 {
            format!("↓ {below} more ")
        } else {
            String::new()
        };
        let long = format!("{}a click on the foot closes ", more.replace("more ", "more · "));
        let room = usize::from(area.width).saturating_sub(x + 1);
        if let Some(text) = [long, more].into_iter().find(|t| wide(t) <= room) {
            f.render_widget(Paragraph::new(Line::from(text).dark_gray().right_aligned()), area);
        }
    }

    fn usages(&self) -> impl Iterator<Item = &Usage> {
        self.chats.iter().map(|c| &c.usage)
    }

    fn graph(&self, width: usize, now: u64) -> Vec<Row> {
        let mut starts = match self.per {
            Per::Hour => stats::hours(now, 24),
            Per::Day => stats::days(now, 30),
        };
        // In a very narrow window the newest ones stay.
        let room = width.saturating_sub(SCALE + 1).max(1);
        starts.drain(..starts.len().saturating_sub(room));
        let bar = (room / starts.len()).clamp(1, BAR);
        let sent = stats::sent(self.usages(), &starts);
        let values: Vec<u64> = sent.iter().map(|s| self.show.of(s)).collect();
        let most = values.iter().copied().max().unwrap_or(0);
        let top = ceiling(most);

        let mut out: Vec<Row> = Vec::new();
        for row in (0..BARS).rev() {
            let scale = if row + 1 == BARS && most > 0 {
                short(top)
            } else {
                String::new()
            };
            let bars: String = values
                .iter()
                .map(|v| {
                    let part = part(*v, top, row).to_string();
                    let solid = part.repeat((bar - 1).max(1));
                    if bar > 1 { solid + " " } else { solid }
                })
                .collect();
            let line = vec![format!("{scale:>w$} │", w = SCALE - 2).dark_gray(), bars.cyan()];
            out.push((line.into(), None));
        }
        let wide = bar * starts.len();
        let axis = format!("{:>w$} └{}", 0, "─".repeat(wide), w = SCALE - 2);
        out.push((axis.dark_gray().into(), None));
        out.push((self.times(&starts, bar, now).dark_gray().into(), None));

        let (per, name) = match self.per {
            Per::Hour => ("hour", "now"),
            Per::Day => ("day", "today"),
        };
        let what = match self.show {
            Show::CacheReads => "tokens read again from the cache",
            Show::Context => "average tokens a request sends",
            Show::Messages => "messages you wrote",
        };
        let mut whole = Sent::default();
        sent.iter().for_each(|s| whole += *s);
        let sum = match self.show {
            Show::Context => format!("average {}", tokens(self.show.of(&whole))),
            _ => format!("total {}", tokens(self.show.of(&whole))),
        };
        let peak = match values.iter().rposition(|v| *v == most) {
            Some(i) if most > 0 => {
                let when = match self.per {
                    _ if i + 1 == starts.len() => name.to_string(),
                    Per::Hour => format!("at {}", clock::time(starts[i])),
                    Per::Day => format!("on {}", clock::date(starts[i])),
                };
                format!("{sum} · most {} {when}", tokens(most))
            }
            _ => "none in this time".into(),
        };
        let text = format!("{what}, per {per} · {peak} · only claude chats have this");
        out.extend(explained(&text, 1, width));
        out.push((Line::default(), None));
        out
    }

    /// The times under the bars, each at its own; the last one is now.
    fn times(&self, starts: &[u64], bar: usize, now: u64) -> String {
        let last = match self.per {
            Per::Hour => "now",
            Per::Day => "today",
        };
        // Its end is under the last bar's.
        let end = SCALE + bar * starts.len() - usize::from(bar > 1);
        let last_at = end.saturating_sub(last.len());
        let mut out = String::new();
        for (i, start) in starts.iter().enumerate() {
            let back = starts.len() - 1 - i;
            let label = match self.per {
                Per::Hour if clock::hour_of_day(*start).is_multiple_of(6) => clock::time(*start),
                Per::Day if back.is_multiple_of(7) => clock::date(*start),
                _ => continue,
            };
            let at = SCALE + i * bar;
            // `now` is in the last one's place.
            if *start <= now && back > 0 && (out.is_empty() || at > out.len()) && at + label.len() < last_at {
                out = format!("{out:<at$}{label}");
            }
        }
        format!("{out:<last_at$}{last}")
    }

    fn figures(&self, width: usize, now: u64) -> Vec<Row> {
        let mut out = Vec::new();
        let mut say = |name: &str, value: String, why: &str| {
            let lines = wrap(&value, width.saturating_sub(20));
            for (i, part) in lines.into_iter().enumerate() {
                let head = if i == 0 { name } else { "" };
                out.push((Line::from(vec![format!(" {head:<18}").bold(), part.into()]), None));
            }
            out.extend(explained(why, 3, width));
        };
        let counted: Vec<&Counted> = self.chats.iter().filter(|c| c.usage.window > 100).collect();
        let mut spread = |name: &str, of: &dyn Fn(&Usage) -> u64, says: &dyn Fn(f64) -> String, why: &str| {
            let all: Vec<u64> = counted.iter().map(|c| of(&c.usage)).collect();
            let value = match counted.iter().max_by_key(|c| of(&c.usage)) {
                None => "none yet".into(),
                Some(c) => format!(
                    "average {} · median {} · highest {}, {}",
                    says(stats::average(&all)),
                    says(stats::median(&all)),
                    tokens(of(&c.usage)),
                    cut(&c.title, 40)
                ),
            };
            say(name, value, why);
        };
        spread(
            "turns per chat",
            &|u| u64::from(u.turns),
            &|n| format!("{n:.1}"),
            "How many messages a chat got. Each one sends the whole chat again, so short chats cost less.",
        );
        spread(
            "peak context",
            &|u| u.peak,
            &|n| tokens(n as u64),
            "The most tokens a chat ever sent in one request.",
        );
        let since = |back| tokens(stats::read_since(self.usages(), now, back));
        say(
            "cache reads",
            format!(
                "today {} · 7 days {} · all {}",
                since(0),
                since(6),
                tokens(self.usages().map(|u| u.cache_read).sum())
            ),
            "What was sent before and is read again with each request: most of what a long chat costs.",
        );

        let mut most: Vec<&Counted> = self.chats.iter().filter(|c| c.usage.cache_read > 0).collect();
        most.sort_by_key(|c| std::cmp::Reverse((c.usage.cache_read, c.id)));
        if !most.is_empty() {
            out.push((" most cache reads".bold().into(), None));
            out.extend(explained(
                "The chats that read the most again. A click opens one.",
                3,
                width,
            ));
        }
        for c in most.into_iter().take(MOST) {
            let line = vec![
                format!("   {:>6}  ", tokens(c.usage.cache_read)).cyan(),
                cut(&c.title, width.saturating_sub(12)).into(),
            ];
            out.push((line.into(), Some(c.id)));
        }
        out
    }
}

/// Dim, `by` columns from the left.
fn explained(text: &str, by: usize, width: usize) -> Vec<Row> {
    wrap(text, width.saturating_sub(by + 1))
        .into_iter()
        .map(|l| (format!("{}{l}", " ".repeat(by)).dark_gray().into(), None))
        .collect()
}

/// The next round number up, for the top of the scale.
fn ceiling(n: u64) -> u64 {
    let mut ten = 1;
    while ten * 10 <= n {
        ten *= 10;
    }
    n.div_ceil(ten).max(1) * ten
}

/// As [`tokens`], without `.0`: `4M`.
fn short(n: u64) -> String {
    tokens(n).replace(".0", "")
}

/// What a bar of `v` has in a row, 0 the lowest: whatever is not nothing is
/// seen.
fn part(v: u64, top: u64, row: usize) -> char {
    const PARTS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let all = (BARS * 8) as f64;
    let eighths = (v as f64 / top.max(1) as f64 * all).round() as usize;
    let eighths = if v > 0 { eighths.max(1) } else { 0 };
    PARTS[eighths.saturating_sub(row * 8).min(8)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    const NOW: &str = "2026-12-22T09:30:00Z";

    fn chat(id: u32, turns: u32, at: &str, read: u64) -> Counted {
        let sent = Sent {
            cache_read: read,
            context: 60_000,
            requests: 2,
            messages: u64::from(turns),
        };
        Counted {
            id,
            title: format!("Chat {id}"),
            usage: Usage {
                window: 200_000,
                turns,
                peak: 40_000 * u64::from(id),
                cache_read: read,
                hours: [(clock::hour(clock::parse(at).unwrap()), sent)].into(),
                ..Usage::default()
            },
        }
    }

    fn some() -> StatsBox {
        StatsBox {
            open: true,
            chats: vec![
                chat(1, 1, "2026-12-22T08:10:00Z", 4_000_000),
                chat(2, 2, "2026-12-21T20:00:00Z", 2_000_000),
                chat(3, 1, "2026-12-08T20:00:00Z", 900_000),
            ],
            ..StatsBox::default()
        }
    }

    fn screen(b: &mut StatsBox, width: u16, height: u16) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
        term.draw(|f| {
            let area = f.area();
            b.draw(f, area, clock::parse(NOW).unwrap());
        })
        .unwrap();
        let buf = term.backend().buffer();
        (0..height)
            .map(|y| {
                let line: String = (0..width).map(|x| buf[(x, y)].symbol()).collect();
                line.trim_end().to_string()
            })
            .collect()
    }

    fn column(line: &str, text: &str) -> u16 {
        wide(&line[..line.find(text).unwrap()]) as u16
    }

    #[test]
    fn the_graph_by_days_keeps_the_empty_ones() {
        let mut b = some();
        let s = screen(&mut b, 110, 40);
        assert!(
            s[0].starts_with(" STATISTICS   hours [days]  [cache reads] context  messages "),
            "{s:#?}"
        );
        assert!(s[0].ends_with(" more · a click on the foot closes"), "{s:#?}");
        let bars = |from: usize, text: &str| format!("{}{text}", " ".repeat(from * 3));
        assert_eq!(s[1], format!("   4M │{}", bars(29, "██")), "{s:#?}");
        assert_eq!(s[3], format!("      │{}", bars(28, "▄▄ ██")));
        assert_eq!(s[5], format!("      │{}██{}", bars(15, ""), bars(12, " ██ ██")));
        assert_eq!(s[6], format!("    0 └{}", "─".repeat(90)));
        assert_eq!(column(&s[7], "8 Dec"), 7 + 15 * 3);
        assert_eq!(column(&s[7], "15 Dec"), 7 + 22 * 3);
        assert!(s[7].ends_with(" today"), "{s:#?}");
        assert_eq!(wide(&s[7]), wide(&s[1]), "under the last bar");
        assert_eq!(
            s[8],
            " tokens read again from the cache, per day · total 6.9M · most 4.0M today · only claude chats have this"
        );
        assert!(s[11].starts_with("────") && s[12].is_empty());
        assert_eq!(b.height(), 12);
    }

    #[test]
    fn the_switches_change_the_graph() {
        let mut b = some();
        let s = screen(&mut b, 110, 40);
        b.scroll(5);
        assert_eq!(b.click(column(&s[0], "hours"), 0), None);
        let s = screen(&mut b, 110, 40);
        assert!(s[0].contains("[hours] days   [cache reads]"), "{s:#?}");
        assert!(
            s[8].contains("per hour · total 6.0M · most 4.0M at 09:00"),
            "back at the top: {s:#?}"
        );
        let at = |t: &str| column(&s[7], t);
        assert_eq!((at("12:00"), at("18:00"), at("00:00")), (11, 35, 59), "{s:#?}");
        assert!(s[7].ends_with(" now"));
        b.click(column(&s[0], "context"), 0);
        let s = screen(&mut b, 110, 40);
        assert!(
            s[8].contains("a request sends, per hour · average 30k · most 30k at 09:00"),
            "{s:#?}"
        );
        b.click(column(&s[0], "messages"), 0);
        b.click(column(&s[0], "days"), 0);
        let s = screen(&mut b, 110, 40);
        assert!(
            s[8].contains("messages you wrote, per day · total 4 · most 2 on 21 Dec"),
            "{s:#?}"
        );
        assert!(s[1].starts_with("    2 │"));
    }

    #[test]
    fn the_figures_are_below_and_a_chat_opens_by_click() {
        let mut b = some();
        b.scroll(1000);
        let s = screen(&mut b, 110, 40);
        assert_eq!(s[8], "     4.0M  Chat 1", "{s:#?}");
        assert_eq!(
            (b.click(20, 8), b.click(20, 9), b.click(20, 7)),
            (Some(1), Some(2), None)
        );
        assert_eq!(b.click(20, 11), None);
        assert!(!s[0].contains("more"));
        b.scroll(-4);
        let s = screen(&mut b, 110, 40).join("\n");
        assert!(
            s.contains(" turns per chat    average 1.3 · median 1.0 · highest 2, Chat 2\n"),
            "{s}"
        );
        assert!(
            s.contains(" peak context      average 80k · median 80k · highest 120k, Chat 3\n"),
            "{s}"
        );
        assert!(
            s.contains(" cache reads       today 4.0M · 7 days 6.0M · all 6.9M\n"),
            "{s}"
        );
    }

    #[test]
    fn a_low_a_narrow_and_an_empty_one() {
        let mut b = some();
        assert_eq!(screen(&mut b, 110, 29).concat(), "");
        assert_eq!((b.height(), b.holds(3, 3)), (0, false));
        // The newest days stay, and every switch that is seen can be clicked.
        for width in 1..60 {
            b.top = 0;
            let s = screen(&mut b, width, 30);
            assert!(width < 20 || s[1].ends_with('█'), "{width} {s:#?}");
        }
        b.chats.clear();
        b.top = 0;
        let s = screen(&mut b, 110, 40);
        assert_eq!((s[1].trim(), s[5].trim()), ("│", "│"));
        assert!(s[8].contains("none in this time"), "{s:#?}");
    }

    #[test]
    fn the_scale_ends_at_a_round_number() {
        assert_eq!([0, 3, 10, 11, 21_400_000].map(ceiling), [1, 3, 10, 20, 30_000_000]);
        assert_eq!((short(4_000_000), short(30_000)), ("4M".into(), "30k".into()));
        assert_eq!(
            (part(1, 1000, 0), part(0, 1000, 0), part(1000, 1000, 4)),
            ('▁', ' ', '█')
        );
    }

    #[test]
    fn the_band_has_one_of_the_two() {
        let d = tempfile::tempdir().unwrap();
        let store = Store::init(d.path()).unwrap();
        let on = || (crate::map::is_on(&store), is_open(&store));
        assert!(toggle(&store).unwrap());
        assert_eq!(on(), (false, true));
        assert!(!toggle(&store).unwrap());
        assert_eq!(on(), (false, false));
        // Closing brings the map back.
        crate::map::toggle(&store).unwrap();
        toggle(&store).unwrap();
        assert_eq!(on(), (false, true));
        toggle(&store).unwrap();
        assert_eq!(on(), (true, false));
        // The map's own switch takes the band back.
        toggle(&store).unwrap();
        assert!(crate::map::toggle(&store).unwrap());
        assert_eq!(on(), (true, false));
    }
}
