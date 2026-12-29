//! Draws the state: the two sections or what a search found, and the input.

use super::tree::{Entry, Stop};
use super::{App, Kind, Spot, What};
use crate::app::rows::Item;
use crate::app::tmux::STRIP_WIDTH;
use crate::domain::nitty::{NittyId, State};
use crate::domain::search::Field;
use crate::domain::text::{self, truncate};
use crate::store::oversize::Oversize;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Sparkline, Wrap};

/// How many lines the chats waiting for a lock may take. A starting value.
const LOCK_LINES: usize = 3;
/// The same for the files that are too large. A starting value.
const OVERSIZE_LINES: usize = 2;
/// The mark of a running session with network traffic, one per `FRAME`.
pub(super) const MOVING: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
/// The mark of a chat with jobs in the background, one per `TURN` frames.
const TURNING: [&str; 4] = ["◐", "◓", "◑", "◒"];
pub(super) const TURN: usize = 4;

pub fn draw(f: &mut Frame, app: &mut App, rows: &[Item], project: &str) {
    let area = f.area();
    // How many chats cannot go on: first of all, whatever is scrolled.
    let blocked = rows.iter().filter(|r| r.mark() == "!").count();
    app.hide = Rect::default();
    if app.hidden {
        return draw_strip(f, blocked, area);
    }
    let input_height = app.input.as_ref().map_or(0, |i| {
        let width = area.width.max(1) as usize;
        2 + text::wrap(&format!("{}▏", i.text), width)
            .len()
            .min(area.height as usize / 2) as u16
    });
    // Only what is typed here has its keys here; the rest is on the key bar
    // (`tmux.conf`).
    let help = if app.searching() {
        let enter = if app.search.on_said { "↵ search" } else { "↵ open" };
        vec![Line::from(format!("{enter}  ↑↓ choose  esc back"))]
    } else if let Some(i) = &app.input {
        let mut help = vec![Line::from("↵ ok   esc cancel")];
        if matches!(i.kind, Kind::Move(_)) {
            help.push(Line::from(">42 under chat 42"));
        }
        help
    } else {
        Vec::new()
    };
    let [head, list, input, locks, status, oversize, keys, build] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(input_height),
        Constraint::Length(app.locks.len().min(LOCK_LINES) as u16),
        Constraint::Length(if app.status.is_empty() { 0 } else { 2 }),
        Constraint::Length(if app.input.is_none() {
            app.oversize.len().min(OVERSIZE_LINES) as u16
        } else {
            0
        }),
        Constraint::Length(help.len() as u16),
        Constraint::Length(u16::from(!app.build.is_empty())),
    ])
    .areas(area);
    let bar = if app.focused {
        Style::default().bold().reversed()
    } else {
        Style::default().dim()
    };
    let mark = if app.focused { "\u{258c}« " } else { " « " };
    app.hide = Rect {
        width: head.width.min(STRIP_WIDTH),
        ..head
    };
    let blocked = match blocked {
        0 => String::new(),
        n => format!(" ! {n} "),
    };
    let [name, count] = Layout::horizontal([Constraint::Min(0), Constraint::Length(blocked.len() as u16)]).areas(head);
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(format!("{mark}{project}"), bar))).style(bar),
        name,
    );
    f.render_widget(
        Paragraph::new(blocked).style(Style::default().red().bold().reversed()),
        count,
    );
    app.button = Rect::default();
    app.graph = Rect::default();
    if let Some(m) = &mut app.menu {
        m.draw(f, list);
    } else if app.searching() {
        draw_hits(f, app, rows, list);
    } else {
        draw_rows(f, app, rows, list);
    }
    if let Some(i) = &app.input {
        let mut text = vec![Line::from(""), Line::from(i.label.clone().bold())];
        let typed = text::wrap(&format!("{}▏", i.text), input.width.max(1) as usize);
        // The end of a long input stays in view.
        let skip = typed.len().saturating_sub(input.height.saturating_sub(2) as usize);
        text.extend(typed.into_iter().skip(skip).map(Line::from));
        f.render_widget(Paragraph::new(text), input);
    }
    f.render_widget(
        Paragraph::new(lock_lines(&app.locks, locks.width as usize)).yellow(),
        locks,
    );
    if !app.status.is_empty() {
        f.render_widget(
            Paragraph::new(app.status.clone()).wrap(Wrap { trim: true }).yellow(),
            status,
        );
    }
    f.render_widget(
        Paragraph::new(oversize_lines(&app.oversize, oversize.width as usize)).dark_gray(),
        oversize,
    );
    f.render_widget(Paragraph::new(app.build.as_str()).dark_gray(), build);
    let hint = if app.focused {
        Style::default().dim()
    } else {
        Style::default().dark_gray()
    };
    f.render_widget(Paragraph::new(help).style(hint), keys);
}

/// The pane while it is hidden: the button that shows it, and under it how
/// many chats cannot go on.
fn draw_strip(f: &mut Frame, blocked: usize, area: Rect) {
    let mut lines = vec![Line::from(" » ".bold())];
    if blocked > 0 {
        lines.push(Line::from(format!("!{:<2}", blocked.min(99)).red().bold().reversed()));
    }
    f.render_widget(Paragraph::new(lines), area);
}

/// One line per chat waiting for a lock; the last one counts the rest.
fn lock_lines(locks: &[(NittyId, String)], width: usize) -> Vec<Line<'static>> {
    let line = |(k, (id, name)): (usize, &(NittyId, String))| {
        let text = if k + 1 == LOCK_LINES && locks.len() > LOCK_LINES {
            format!("{} more wait for a lock", locks.len() - k)
        } else {
            format!("{id}: waiting for lock {name}")
        };
        if text.chars().count() <= width {
            return Line::from(text);
        }
        Line::from(
            text.chars()
                .take(width.saturating_sub(1))
                .chain(['…'])
                .collect::<String>(),
        )
    };
    locks.iter().enumerate().take(LOCK_LINES).map(line).collect()
}

/// One line per file that is too large, its size always in view; the last one
/// counts the rest.
fn oversize_lines(files: &[Oversize], width: usize) -> Vec<Line<'static>> {
    let line = |(k, o): (usize, &Oversize)| {
        if k + 1 == OVERSIZE_LINES && files.len() > OVERSIZE_LINES {
            return Line::from(format!("{} more files too large", files.len() - k));
        }
        let size = format!(": {} of {} KB", o.size, o.limit);
        Line::from(truncate(&o.name, width.saturating_sub(size.len())) + &size)
    };
    files.iter().enumerate().take(OVERSIZE_LINES).map(line).collect()
}

/// The headings of the two sections; a section without chats has none.
const HEADINGS: [&str; 2] = [" RECENT CHATS", " CLOSED CHATS"];
/// The button at the right end of the first heading: a switch for the map.
const SWITCH: [&str; 2] = ["map ○─ ", "map ─● "];
/// The fewest days the graph beside it is drawn for.
const MIN_DAYS: usize = 3;

/// One line of the list.
#[derive(Clone, Copy)]
enum Slot {
    Heading(&'static str),
    Blank,
    /// A stop's place in the list, and which of its lines.
    Stop(usize, usize),
}

fn draw_rows(f: &mut Frame, app: &mut App, rows: &[Item], area: Rect) {
    let parts = app.sections(rows);
    let mut slots: Vec<Slot> = Vec::new();
    let mut list: Vec<Stop> = Vec::new();
    for (trees, heading) in parts.into_iter().zip(HEADINGS).filter(|(p, _)| !p.is_empty()) {
        if !slots.is_empty() {
            slots.push(Slot::Blank);
        }
        slots.push(Slot::Heading(heading));
        for stop in trees.into_iter().flatten() {
            if stop.rails.is_empty() {
                slots.push(Slot::Blank);
            }
            slots.push(Slot::Stop(list.len(), 0));
            if two_lines(&stop, rows) {
                slots.push(Slot::Stop(list.len(), 1));
            }
            list.push(stop);
        }
    }
    let height = area.height as usize;
    let cursor = app.position(rows, &list);
    if let Some(top) = slots
        .iter()
        .position(|s| matches!(s, Slot::Stop(i, 0) if Some(*i) == cursor))
    {
        // All its lines in view; with the first of a section, the heading too.
        let from = if matches!(slots[top - 2], Slot::Heading(_)) {
            top - 2
        } else {
            top
        };
        let tall = usize::from(matches!(slots.get(top + 1), Some(Slot::Stop(_, 1))));
        app.offset = app.offset.max((top + 1 + tall).saturating_sub(height)).min(from);
    }
    app.offset = app.offset.min(slots.len().saturating_sub(height));
    app.list_top = area.y;
    let width = area.width as usize;
    let now = crate::domain::clock::seconds();
    app.lines.clear();
    let mut lines: Vec<Line> = Vec::new();
    for slot in slots.into_iter().skip(app.offset).take(height) {
        let (spot, line) = match slot {
            Slot::Heading(text) => (None, Line::from(text.bold())),
            Slot::Blank => (None, Line::default()),
            Slot::Stop(i, part) => {
                let selected = cursor == Some(i);
                match &list[i].what {
                    What::Chat(e) => {
                        let [title, state] = draw_entry(app, rows, e, &list[i].rails, selected, width, now);
                        (Some(Spot::Chat(rows[e.k].id)), if part == 0 { title } else { state })
                    }
                    What::Fold { of, count, open } => {
                        let text = format!("{} {count} closed", if *open { "⌄" } else { "‹" });
                        (
                            Some(Spot::Fold(*of)),
                            draw_fold(app, &list[i].rails, &text, selected, width),
                        )
                    }
                }
            }
        };
        app.lines.push(spot);
        lines.push(line);
    }
    f.render_widget(Paragraph::new(lines), area);
    // The first line of the list is a heading, unless there are no chats.
    if app.offset == 0 && !rows.is_empty() {
        let text = Span::raw(SWITCH[usize::from(app.map)]);
        let wide = (text.width() as u16).min(area.width);
        app.button = Rect {
            x: area.right() - wide,
            width: wide,
            height: 1,
            ..area
        }
        .intersection(area);
        let style = if app.map {
            Style::default().cyan().bold()
        } else {
            Style::default().dark_gray()
        };
        f.render_widget(Paragraph::new(text.style(style)), app.button);
        draw_graph(f, app, area);
    }
}

/// The cache reads per day, between the first heading and the map's button: as
/// many of the last days as fit, or nothing where too few do.
fn draw_graph(f: &mut Frame, app: &mut App, area: Rect) {
    let from = area.x + HEADINGS[0].len() as u16 + 1;
    let room = app.button.x.saturating_sub(from + 1);
    let days = app.per_day.len().min(room.into());
    if days < MIN_DAYS {
        return;
    }
    app.graph = Rect {
        x: app.button.x - 1 - days as u16,
        width: days as u16,
        ..app.button
    };
    let last = &app.per_day[app.per_day.len() - days..];
    let style = if app.stats {
        Style::default().cyan()
    } else {
        Style::default().dark_gray()
    };
    f.render_widget(Sparkline::default().data(last).style(style), app.graph);
}

/// Whether a stop has a second line. Among branches only what asks, or has
/// jobs in the background, says more than its mark.
fn two_lines(stop: &Stop, rows: &[Item]) -> bool {
    let Some(e) = stop.entry() else { return false };
    let says = |v: &Item| v.state == State::Open && (matches!(v.mark(), "!" | "◆" | "◐") || v.question.is_some());
    stop.rails.is_empty() || e.under.is_some() || e.voice(rows).is_some_and(says)
}

/// The lines of the tree before a title, and before the line under it.
fn rails(rails: &[bool]) -> [String; 2] {
    let line = |more: &bool| if *more { "│  " } else { "   " };
    let below: String = rails.iter().map(line).collect();
    let Some((last, above)) = rails.split_last() else {
        return [String::new(), below];
    };
    let above: String = above.iter().map(line).collect();
    [above + if *last { "├─ " } else { "└─ " }, below]
}

fn fit(text: &str, room: usize) -> String {
    let text = truncate(text, room);
    let pad = " ".repeat(room.saturating_sub(text::wide(&text)));
    text + &pad
}

fn draw_fold(app: &App, at: &[bool], text: &str, selected: bool, width: usize) -> Line<'static> {
    let mut style = Style::default().dark_gray();
    if selected && app.focused {
        style = style.add_modifier(Modifier::REVERSED);
    }
    let lead = if selected { "›" } else { " " };
    let before = format!("{lead}{}", rails(at)[0]);
    // Apart: `fit` drops leading blanks.
    let text = fit(text, width.saturating_sub(text::wide(&before)));
    Line::styled(before + &text, style)
}

/// How long it works on its turn, beside a branch's title.
fn age(since: u64, now: u64) -> String {
    match now.saturating_sub(since) {
        0..60 => " <1m".into(),
        s @ 60..3600 => format!(" {}m", s / 60),
        s @ 3600..86_400 => format!(" {}h", s / 3600),
        s => format!(" {}d", s / 86_400),
    }
}

/// On a row whose prompt cache has probably expired: dim and before the
/// percent, whose colors are the budget's.
const COLD: &str = " ❄";

/// The two lines of an entry.
fn draw_entry(
    app: &App,
    rows: &[Item],
    e: &Entry,
    at: &[bool],
    selected: bool,
    width: usize,
    now: u64,
) -> [Line<'static>; 2] {
    let r = &rows[e.k];
    let wide = |s: &str| Span::raw(s.to_string()).width();
    let voice = e.voice(rows);
    // A heading whose chat goes on in its branches has no state of its own.
    let speaks = voice.unwrap_or(r);
    let mut style = Style::default();
    if e.closed {
        style = style.dark_gray();
    }
    if e.shown(rows) {
        style = style.add_modifier(Modifier::BOLD);
    }
    let mut under = Style::default().dark_gray();
    // Reversed only while the keyboard is here. Always reversing
    // looks the same after alt+shift+left as before it.
    if selected && app.focused {
        style = style.add_modifier(Modifier::REVERSED);
        under = under.add_modifier(Modifier::REVERSED);
    }
    let (warn, cut_at) = app.budget;
    let meter = match r.usage {
        Some(_) if cut_at > 0 && r.held >= cut_at => style.red(),
        Some(_) if r.held >= warn => style.yellow(),
        _ => style,
    };
    // Traffic turns the running mark; the others say something of
    // their own, so they keep their shape and only take the color.
    let moves = |r: &Item| match app.readings.get(&r.id) {
        Some(now) if r.works() => now.moves(&r.calls, &r.jobs),
        _ => app.moving.contains(&r.id),
    };
    let moving = e.of.iter().any(|k| moves(&rows[*k]));
    let (mark, tint) = match voice.map_or("", Item::mark) {
        "" => ("", style),
        "!" => ("!", style.red().bold()),
        "●" if moves(speaks) => (MOVING[app.frame % MOVING.len()], style.cyan()),
        // It rests when its jobs do; without a reading it always turns.
        "◐" if moves(speaks) || !app.readings.contains_key(&speaks.id) => (
            TURNING[app.frame / TURN % TURNING.len()],
            if moving { style.cyan() } else { style },
        ),
        m if moving => (m, style.cyan()),
        "✓" => ("✓", style.dim()),
        m => (m, style),
    };
    let lead = if selected { "›" } else { " " };
    let [before, below] = rails(at);
    let branch = !at.is_empty();
    // A branch has room for a time or a warning, not for every number.
    let works = branch && speaks.works() && speaks.jobs.is_empty();
    let time = if works { age(speaks.since, now) } else { String::new() };
    let tells = !branch || r.held >= warn;
    let usage = r.usage.filter(|_| tells).map(|p| format!(" {p}%")).unwrap_or_default();
    let mark_room = if mark.is_empty() { 0 } else { 2 };
    let cold = if r.cools() { COLD } else { "" };
    let used = wide(lead) + wide(&before) + mark_room + usage.len() + time.len() + wide(cold);
    let title = fit(&rows[e.first].title, width.saturating_sub(used));
    let blank = match e.under {
        Some(_) => format!("{}{below}│ ", " ".repeat(wide(lead))),
        None => format!("{}{below}{}", " ".repeat(wide(lead)), " ".repeat(mark_room)),
    };
    let room = width.saturating_sub(wide(&blank));
    let mut state = match e.under {
        Some(c) if c.asks > 0 => vec![(format!("{} of {} done · {} asks", c.done, c.all, c.asks), false)],
        Some(c) => vec![(format!("{} of {} done", c.done, c.all), false)],
        None => speaks.live_says(app.readings.get(&speaks.id), now, room),
    };
    // Only a line of one piece may be too long, or cut words of the user.
    if let [(text, _)] = &mut state[..]
        && wide(text) > room
    {
        *text = fit(text, room);
    } else {
        let used: usize = state.iter().map(|p| wide(&p.0)).sum();
        state.push((" ".repeat(room.saturating_sub(used)), false));
    }
    let state = state.into_iter().map(|(text, lit)| {
        let lit = if lit { under.not_dim().cyan() } else { under };
        Span::styled(text, lit)
    });
    [
        Line::from(vec![
            Span::styled(lead, style),
            Span::styled(before, under),
            Span::styled(mark, tint),
            Span::styled(if mark.is_empty() { "" } else { " " }, style),
            Span::styled(title, style),
            Span::styled(time, under),
            Span::styled(cold, under),
            Span::styled(usage, meter),
        ]),
        Line::from_iter(std::iter::once(Span::styled(blank, under)).chain(state)),
    ]
}

/// What a search found, in place of the lists: a row per chat, and under it
/// where it matched when that is not the title.
fn draw_hits(f: &mut Frame, app: &mut App, rows: &[Item], area: Rect) {
    let width = area.width as usize;
    let height = area.height as usize;
    let shorten = |s: &str, room: usize| -> String {
        if s.chars().count() <= room {
            s.to_string()
        } else {
            s.chars().take(room.saturating_sub(1)).chain(['…']).collect()
        }
    };
    let all = app.input.as_ref().is_some_and(|i| i.text.trim().is_empty());
    let count = match app.search.hits.len() {
        0 => "NOTHING FOUND".to_string(),
        _ if all => " RECENT CHATS".to_string(),
        n => format!("{n} FOUND"),
    };
    let mut all: Vec<(Option<Spot>, Line)> = vec![(None, Line::from(count.bold()))];
    if app.search.said_row {
        let on = app.search.on_said;
        let mut style = Style::default();
        if on && app.focused {
            style = style.add_modifier(Modifier::REVERSED);
        }
        let lead = if on { "›" } else { " " };
        let line = format!("{:<width$}", format!("{lead}search the conversations"));
        all.push((Some(Spot::Said), Line::from(Span::styled(line, style))));
    }
    // The chosen hit's lines; the first hit keeps the heading in view.
    let (mut top, mut end) = (0, all.len());
    for (i, h) in app.search.hits.iter().enumerate() {
        let chosen = i == app.search.at && !app.search.on_said;
        if chosen && i > 0 {
            top = all.len();
        }
        let row = rows.iter().find(|r| r.id == h.id);
        let mut style = Style::default();
        if row.is_some_and(|r| r.state == State::Closed) {
            style = style.dark_gray();
        }
        if row.is_some_and(|r| r.shown) {
            style = style.add_modifier(Modifier::BOLD);
        }
        if chosen && app.focused {
            style = style.add_modifier(Modifier::REVERSED);
        }
        let lead = if chosen { "›" } else { " " };
        let room = width.saturating_sub(3);
        let line = format!(
            "{lead}{:<room$} {}",
            shorten(&h.title, room),
            row.map_or(" ", Item::mark)
        );
        let to = Some(Spot::Chat(h.id));
        all.push((to, Line::from(Span::styled(line, style))));
        if h.field != Field::Title {
            let under = shorten(&format!("  {} {}", h.field.name(), h.excerpt), width);
            all.push((to, Line::from(under.dark_gray())));
        }
        if chosen {
            end = all.len();
        }
    }
    let s = &mut app.search;
    if end > s.offset + height {
        s.offset = end - height;
    }
    s.offset = s.offset.min(top);
    app.list_top = area.y;
    let (lines, drawn): (Vec<_>, Vec<_>) = all.into_iter().skip(s.offset).take(height).unzip();
    app.lines = lines;
    f.render_widget(Paragraph::new(drawn), area);
}
