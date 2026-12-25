//! The map: which chat came out of which, in a band above the conversation
//! (UI point 21). A lane runs left to right in time: a chat, then the first
//! one that came out of it, and so on; what else came out of a chat drops to
//! a lane of its own below. No ids: a click opens a chat.
//!
//! A lane too long for the window keeps its newest end, after `‹ 12 earlier`.
//! One that would start too far to the right starts anew on the left, after
//! the title of the chat it came out of.

use crate::nitty::Store;
use crate::stats_box;
use crate::timeline::{Doing, cut};
use anyhow::Result;
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::collections::{BTreeMap, VecDeque};
use std::fs;

/// The band with its heading and its lower edge: about what four recent chats
/// take on the left. With fewer lanes it is lower.
pub const HEIGHT: u16 = 12;
/// What the conversation, the asks and the input keep: in a lower window the
/// band is not drawn.
const REST: u16 = 18;
/// The most columns of a title: the first of these with which the whole lane
/// has room, else the last.
const TITLES: [usize; 3] = [48, 36, 24];
/// From the end of a title to the next mark: ` ─┬─ `.
const JOINT: usize = 5;
/// A lane with fewer columns than this starts anew on the left.
const LANE: usize = 30;

/// In `.nanonities/` while the map is on: both panes turn it on and off.
const ON: &str = "map";

/// Not while the statistics have its band.
pub fn is_on(store: &Store) -> bool {
    store.dir().join(ON).exists() && !stats_box::is_open(store)
}

/// Shows or hides the map; the next start finds it as it is left. It takes the
/// band back from the statistics. Gives back whether it is on now.
pub fn toggle(store: &Store) -> Result<bool> {
    let (file, on) = (store.dir().join(ON), !is_on(store));
    if on {
        fs::write(file, "")?;
        stats_box::close(store)?;
    } else {
        fs::remove_file(file)?;
    }
    Ok(on)
}

/// A chat, as the map needs it.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub id: u32,
    pub title: String,
    /// The chat it came out of: always an older one.
    pub up: Option<u32>,
    /// When the user last wrote in it.
    pub wrote: u64,
}

/// What stands on a lane: a chat, or what stands for the ones cut off.
struct Slot {
    x: usize,
    row: usize,
    mark: String,
    text: String,
    /// What a click opens.
    id: u32,
    /// The chats it stands for.
    holds: Vec<u32>,
    /// Not a chat of this lane.
    aside: bool,
}

impl Slot {
    fn end(&self) -> usize {
        self.x + 2 + wide(&self.text)
    }
}

pub(crate) fn wide(s: &str) -> usize {
    Span::raw(s).width()
}

/// The lanes laid out for a width: the slots, and the lines between them.
#[derive(Default)]
struct Lanes {
    width: usize,
    rows: usize,
    slots: Vec<Slot>,
    lines: Vec<(usize, usize, &'static str)>,
}

/// A chat, and those that came out of it, oldest first.
type Kids = BTreeMap<u32, Vec<u32>>;

impl Lanes {
    /// The trees, the one written in last on top.
    fn new(nodes: &[Node], mark: &dyn Fn(u32) -> &'static str, width: usize) -> Lanes {
        let mut out = Lanes {
            width,
            ..Lanes::default()
        };
        let by_id: BTreeMap<u32, &Node> = nodes.iter().map(|n| (n.id, n)).collect();
        let (mut kids, mut roots) = (Kids::new(), Vec::new());
        let mut newest: BTreeMap<u32, u64> = BTreeMap::new();
        // What came out of a chat has the higher id: it is counted first.
        for n in by_id.values().rev() {
            let at = newest.get(&n.id).copied().unwrap_or(0).max(n.wrote);
            newest.insert(n.id, at);
            match n.up.filter(|u| *u < n.id && by_id.contains_key(u)) {
                Some(up) => {
                    kids.entry(up).or_default().insert(0, n.id);
                    let above = newest.entry(up).or_default();
                    *above = at.max(*above);
                }
                None => roots.push(n.id),
            }
        }
        roots.sort_by_key(|id| std::cmp::Reverse((newest[id], *id)));
        for root in roots {
            // Lanes that had no room beside the chat they came out of.
            let mut later = VecDeque::from([(root, None)]);
            while let Some((id, from)) = later.pop_front() {
                out.lane(&by_id, &kids, mark, id, 0, from, &mut later);
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn lane(
        &mut self,
        by_id: &BTreeMap<u32, &Node>,
        kids: &Kids,
        mark: &dyn Fn(u32) -> &'static str,
        start: u32,
        x: usize,
        from: Option<u32>,
        later: &mut VecDeque<(u32, Option<u32>)>,
    ) {
        let row = self.rows;
        self.rows += 1;
        let of = |id: u32| kids.get(&id).map_or(&[][..], Vec::as_slice);
        let chain: Vec<u32> = std::iter::successors(Some(start), |id| of(*id).first().copied()).collect();
        let back = |id: u32, text: String, holds: Vec<u32>| Slot {
            x: 0,
            row,
            mark: "‹".into(),
            text,
            id,
            holds,
            aside: true,
        };
        let slots = |gone: usize, most: usize| {
            let title = |id: u32| cut(&by_id[&id].title, most);
            let mut out: Vec<Slot> = from.iter().map(|f| back(*f, title(*f), Vec::new())).collect();
            if gone > 0 {
                out.push(back(chain[gone - 1], format!("{gone} earlier"), chain[..gone].to_vec()));
            }
            out.extend(chain[gone..].iter().map(|id| Slot {
                x: 0,
                row,
                mark: mark(*id).trim().into(),
                text: title(*id),
                id: *id,
                holds: vec![*id],
                aside: false,
            }));
            let mut at = x;
            for s in &mut out {
                s.x = at;
                at = s.end() + JOINT;
            }
            out
        };
        // All of it, and beside each chat what else came out of it.
        let roomy = |most: &usize| {
            slots(0, *most)
                .iter()
                .all(|s| s.end() <= self.width && (of(s.id).len() < 2 || s.end() + JOINT + LANE <= self.width))
        };
        let most = TITLES.into_iter().find(roomy).unwrap_or(TITLES[TITLES.len() - 1]);
        // The last one stays, whatever the room.
        let gone = (0..chain.len())
            .find(|gone| slots(*gone, most).last().is_some_and(|s| s.end() <= self.width))
            .unwrap_or(chain.len() - 1);
        let mut slots = slots(gone, most);
        if let Some(last) = slots.last_mut() {
            last.text = cut(&last.text, self.width.saturating_sub(last.x + 2));
        }
        for pair in slots.windows(2) {
            self.lines.push((pair[0].end() + 1, row, "───"));
            self.lead(&pair[1]);
        }
        let hanging: Vec<(usize, Vec<(u32, u32)>)> = slots
            .iter()
            .rev()
            .map(|s| {
                (
                    s.end() + 2,
                    s.holds
                        .iter()
                        .flat_map(|id| of(*id).iter().skip(1).map(|k| (*id, *k)))
                        .collect(),
                )
            })
            .collect();
        self.slots.extend(slots);
        // From the right: a line down never crosses a lane.
        for (at, all) in hanging.into_iter().filter(|(_, all)| !all.is_empty()) {
            if at + 3 + LANE > self.width {
                later.extend(all.into_iter().map(|(up, id)| (id, Some(up))));
                continue;
            }
            self.lines.push((at, row, "┬"));
            let (mut above, count) = (row, all.len());
            for (i, (_, id)) in all.into_iter().enumerate() {
                let here = self.rows;
                self.lines.extend((above + 1..here).map(|r| (at, r, "│")));
                self.lines.push((at, here, if i + 1 == count { "└─" } else { "├─" }));
                above = here;
                let first = self.slots.len();
                self.lane(by_id, kids, mark, id, at + 3, None, later);
                let first = (
                    self.slots[first].x,
                    self.slots[first].row,
                    self.slots[first].mark.is_empty(),
                );
                self.reach(first);
            }
        }
    }

    fn lead(&mut self, s: &Slot) {
        self.reach((s.x, s.row, s.mark.is_empty()));
    }

    /// The line goes on up to the title where there is no mark.
    fn reach(&mut self, (x, row, bare): (usize, usize, bool)) {
        if bare {
            self.lines.push((x - 1, row, "──"));
        }
    }
}

#[derive(Default)]
pub struct Map {
    pub on: bool,
    pub nodes: Vec<Node>,
    /// The first lane on screen.
    top: usize,
    /// The chat last scrolled to.
    at: Option<u32>,
    area: Rect,
    hits: Vec<(Rect, u32)>,
}

impl Map {
    /// Whether the window has the rows for it.
    pub fn fits(area: Rect) -> bool {
        area.height >= HEIGHT + REST
    }

    /// Whether the last draw had it there.
    pub fn holds(&self, x: u16, y: u16) -> bool {
        self.area.contains((x, y).into())
    }

    /// The rows it takes from the top of the window.
    pub fn height(&self) -> u16 {
        self.area.height
    }

    /// The chat a click there opens.
    pub fn click(&self, x: u16, y: u16) -> Option<u32> {
        self.hits.iter().find(|(r, _)| r.contains((x, y).into())).map(|h| h.1)
    }

    /// The next draw ends it at the last lane.
    pub fn scroll(&mut self, by: isize) {
        self.top = self.top.saturating_add_signed(by);
    }

    /// Draws the band at the top of `area` and gives back the rest. `open` is
    /// the chat shown below.
    pub fn draw(&mut self, f: &mut Frame, area: Rect, doing: &dyn Fn(u32) -> Doing, open: Option<u32>) -> Rect {
        self.hits.clear();
        self.area = Rect::default();
        if !self.on || !Self::fits(area) {
            return area;
        }
        let lanes = Lanes::new(&self.nodes, &|id| doing(id).says().0, usize::from(area.width));
        let height = HEIGHT.min(u16::try_from(lanes.rows).unwrap_or(HEIGHT).max(1).saturating_add(2));
        self.area = Rect { height, ..area };
        let shown = usize::from(height - 2);
        if open != self.at {
            self.at = open;
            if let Some(s) = lanes
                .slots
                .iter()
                .find(|s| open.is_some_and(|id| s.holds.contains(&id)))
            {
                self.top = self.top.max((s.row + 1).saturating_sub(shown)).min(s.row);
            }
        }
        self.top = self.top.min(lanes.rows.saturating_sub(shown));

        let below = lanes.rows - (self.top + shown).min(lanes.rows);
        let more = if below > 0 {
            format!("↓ {below} more · ")
        } else {
            String::new()
        };
        let head = Rect { height: 1, ..area };
        f.render_widget(Paragraph::new(" MAP".bold()), head);
        f.render_widget(
            Paragraph::new(
                Line::from(format!("{more}alt+shift+m hides "))
                    .dark_gray()
                    .right_aligned(),
            ),
            Rect {
                x: head.x + 4,
                width: head.width.saturating_sub(4),
                ..head
            },
        );
        let edge = "─".repeat(usize::from(area.width));
        f.render_widget(
            Paragraph::new(edge.dark_gray()),
            Rect {
                y: area.y + height - 1,
                height: 1,
                ..area
            },
        );

        let buf = f.buffer_mut();
        let row = |r: usize| {
            (self.top..self.top + shown)
                .contains(&r)
                .then(|| area.y + 1 + (r - self.top) as u16)
        };
        for (x, r, text) in &lanes.lines {
            put(buf, area, *x, row(*r), text, Style::default().dark_gray());
        }
        for s in &lanes.slots {
            let Some(y) = row(s.row) else { continue };
            let state = doing(s.id);
            let (mark, mut text) = match state {
                _ if s.aside => (Style::default().dark_gray(), Style::default().dark_gray()),
                Doing::Asks => (Style::default().red().bold(), Style::default()),
                Doing::Running | Doing::Background => (Style::default().yellow(), Style::default()),
                Doing::Waiting => (Style::default().cyan(), Style::default()),
                Doing::Finished | Doing::Ended => (Style::default().dim(), Style::default()),
                Doing::Closed => (Style::default(), Style::default().dark_gray()),
            };
            if open.is_some_and(|id| s.holds.contains(&id)) {
                text = Style::default().bold();
            }
            put(buf, area, s.x, Some(y), &s.mark, mark);
            put(buf, area, s.x + 2, Some(y), &s.text, text);
            let hit = Rect::new(area.x + s.x as u16, y, (s.end() - s.x) as u16, 1);
            self.hits.push((hit.intersection(area), s.id));
        }
        Rect {
            y: area.y + height,
            height: area.height - height,
            ..area
        }
    }
}

fn put(buf: &mut Buffer, area: Rect, x: usize, y: Option<u16>, text: &str, style: Style) {
    if let Some(y) = y
        && x < usize::from(area.width)
    {
        buf.set_stringn(area.x + x as u16, y, text, usize::from(area.width) - x, style);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn node(id: u32, up: u32, title: &str) -> Node {
        Node {
            id,
            title: title.into(),
            up: (up > 0).then_some(up),
            wrote: u64::from(id),
        }
    }

    fn doing(id: u32) -> Doing {
        match id {
            1 | 2 => Doing::Closed,
            4 => Doing::Running,
            _ => Doing::Finished,
        }
    }

    fn draw(m: &mut Map, width: u16, height: u16, open: Option<u32>) -> (Vec<String>, Rect) {
        let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut rest = Rect::default();
        term.draw(|f| rest = m.draw(f, f.area(), &doing, open)).unwrap();
        let b = term.backend().buffer();
        (
            (0..height)
                .map(|y| {
                    (0..width)
                        .map(|x| b[(x, y)].symbol())
                        .collect::<String>()
                        .trim_end()
                        .to_string()
                })
                .collect(),
            rest,
        )
    }

    #[test]
    fn a_lane_runs_right_and_a_branch_drops() {
        let nodes = vec![
            node(1, 0, "one"),
            node(2, 1, "two"),
            node(3, 1, "three"),
            node(4, 2, "four"),
            node(5, 2, "five"),
            node(6, 1, "six"),
            node(7, 0, "seven"),
        ];
        let mut m = Map {
            on: true,
            nodes,
            ..Map::default()
        };
        let (s, rest) = draw(&mut m, 70, 40, None);
        assert_eq!(
            s[1..6],
            [
                "✓ seven",
                "  one ─┬─── two ─┬─ ● four",
                "       │         └─ ✓ five",
                "       ├─ ✓ three",
                "       └─ ✓ six",
            ],
            "{}",
            s.join("\n")
        );
        assert!(
            s[0].starts_with(" MAP") && s[0].ends_with("alt+shift+m hides") && s[6].starts_with("───"),
            "{s:?}"
        );
        assert_eq!((rest.y, rest.height), (7, 33));
        assert_eq!(
            (m.click(14, 2), m.click(24, 3), m.click(8, 3), m.click(60, 2)),
            (Some(2), Some(5), None, None)
        );
        // Too low, or off: the conversation has it all.
        assert_eq!(draw(&mut m, 70, HEIGHT + REST - 1, None).1.y, 0);
        m.on = false;
        assert_eq!(draw(&mut m, 70, 40, None).1.y, 0);
        assert!(!m.holds(2, 2) && m.click(14, 2).is_none());
    }

    #[test]
    fn a_long_lane_keeps_its_newest_end() {
        let mut nodes: Vec<Node> = (1..=12)
            .map(|id| node(id, id - 1, &format!("chat number {id}")))
            .collect();
        nodes.push(node(13, 2, "a branch"));
        nodes.push(node(14, 11, "a late one"));
        let mut m = Map {
            on: true,
            nodes,
            ..Map::default()
        };
        let (s, _) = draw(&mut m, 62, 40, Some(3));
        let all = s.join("\n");
        assert!(
            s[1].starts_with("‹ 10 earlier ─┬─ ✓ chat number 11 ─") && s[1].ends_with("✓ chat number 12"),
            "{all}"
        );
        assert!(
            s[2].trim_start().starts_with("└─ ✓ a branch"),
            "hangs where its chat was: {all}"
        );
        assert!(
            s[3].starts_with("‹ chat number 11 ─── ✓ a late one"),
            "no room on the right: {all}"
        );
        assert_eq!(m.click(3, 1), Some(10), "one step back");
        // Never past the edge, whatever the width.
        for width in 1..60 {
            draw(&mut m, width, 40, Some(12));
        }
    }

    #[test]
    fn a_title_is_as_long_as_the_lane_has_room_for() {
        let long = "a title of more than forty-eight columns, which is a lot";
        let mut m = Map {
            on: true,
            nodes: vec![node(3, 0, long), node(4, 3, long)],
            ..Map::default()
        };
        let mut cuts = |width| {
            draw(&mut m, width, 40, None).0[1]
                .split(" ─── ")
                .map(|t| t.chars().count() - 2)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            (cuts(110), cuts(85), cuts(62)),
            (vec![48, 48], vec![36, 36], vec![24, 24])
        );
    }

    #[test]
    fn it_scrolls_and_goes_to_the_open_chat() {
        let nodes = (1..=30).map(|id| node(id, 0, &format!("chat {id}"))).collect();
        let mut m = Map {
            on: true,
            nodes,
            ..Map::default()
        };
        let (s, rest) = draw(&mut m, 60, 40, None);
        assert!(
            s[1].contains("chat 30") && s[10].contains("chat 21") && s[0].contains("↓ 20 more"),
            "{s:?}"
        );
        assert_eq!(rest.y, HEIGHT);
        m.scroll(100);
        assert!(draw(&mut m, 60, 40, None).0[10].contains("chat 1"));
        assert!(draw(&mut m, 60, 40, Some(25)).0[1].contains("chat 25"));
        m.scroll(3);
        assert!(
            draw(&mut m, 60, 40, Some(25)).0[1].contains("chat 22"),
            "it does not jump back"
        );
    }
}
