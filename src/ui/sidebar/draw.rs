//! Draws the state: the two sections or what a search found, the input and the foot.

use super::{App, Kind, sections};
use crate::app::rows::{Item, speaks};
use crate::domain::nitty::{NittyId, State};
use crate::domain::search::Field;
use crate::domain::text::{self, truncate};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

/// How many lines the chats waiting for a lock may take. A starting value.
const LOCK_LINES: usize = 3;
/// The mark of a running session with network traffic, one per `FRAME`.
pub(super) const MOVING: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
/// The mark of a chat with jobs in the background, one per `TURN` frames.
const TURNING: [&str; 4] = ["◐", "◓", "◑", "◒"];
pub(super) const TURN: usize = 4;

pub fn draw(f: &mut Frame, app: &mut App, rows: &[Item], project: &str) {
    let area = f.area();
    let input_height = app.input.as_ref().map_or(0, |i| {
        let width = area.width.max(1) as usize;
        2 + text::wrap(&format!("{}▏", i.text), width)
            .len()
            .min(area.height as usize / 2) as u16
    });
    let foot_height = if app.foot.is_some() && app.input.is_none() {
        3
    } else {
        0
    };
    // Only what is typed here has its keys here; the rest is on the key bar
    // (`tmux.conf`).
    let help = if app.searching() {
        vec![Line::from("↵ open  ↑↓ choose  esc back")]
    } else if let Some(i) = &app.input {
        let mut help = vec![Line::from("↵ ok   esc cancel")];
        if matches!(i.kind, Kind::Move(_)) {
            help.push(Line::from(">42 under chat 42"));
        }
        help
    } else {
        Vec::new()
    };
    let [head, list, input, locks, status, foot, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(input_height),
        Constraint::Length(app.locks.len().min(LOCK_LINES) as u16),
        Constraint::Length(if app.status.is_empty() { 0 } else { 2 }),
        Constraint::Length(foot_height),
        Constraint::Length(help.len() as u16),
    ])
    .areas(area);
    app.foot_at = foot;
    if let Some(ft) = app.foot.as_ref().filter(|_| foot_height > 0) {
        let [gap, text, spark] =
            Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Length(1)]).areas(foot);
        let _ = gap;
        let avg = format!(
            "per chat: {:.1} turns · peak {}",
            ft.turns,
            crate::harness::usage::tokens(ft.peak)
        );
        f.render_widget(Paragraph::new(avg).dark_gray(), text);
        let days = ft
            .per_day
            .iter()
            .rev()
            .take(spark.width as usize)
            .rev()
            .copied()
            .collect::<Vec<u64>>();
        f.render_widget(ratatui::widgets::Sparkline::default().data(&days).dark_gray(), spark);
    }
    let bar = if app.focused {
        Style::default().bold().reversed()
    } else {
        Style::default().dim()
    };
    let mark = if app.focused { "\u{258c} " } else { "  " };
    // How many chats cannot go on: first of all, whatever is scrolled.
    let blocked = match rows.iter().filter(|r| r.mark() == "!").count() {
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
    let hint = if app.focused {
        Style::default().dim()
    } else {
        Style::default().dark_gray()
    };
    f.render_widget(Paragraph::new(help).style(hint), keys);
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

/// The headings of the two sections; a section without chats has none.
const HEADINGS: [&str; 2] = [" RECENT CHATS", " CLOSED CHATS"];
/// The button at the right end of the first heading: a switch for the map.
const SWITCH: [&str; 2] = ["map ○─ ", "map ─● "];

/// One line of the list.
#[derive(Clone, Copy)]
enum Slot {
    Heading(&'static str),
    Blank,
    /// A conversation's place in the list, and which of its two lines.
    Entry(usize, usize),
}

fn draw_rows(f: &mut Frame, app: &mut App, rows: &[Item], area: Rect) {
    let parts = sections(rows);
    let mut slots: Vec<Slot> = Vec::new();
    let mut before = 0;
    for (part, heading) in parts.iter().zip(HEADINGS).filter(|(p, _)| !p.is_empty()) {
        if !slots.is_empty() {
            slots.push(Slot::Blank);
        }
        slots.push(Slot::Heading(heading));
        for i in before..before + part.len() {
            slots.extend([Slot::Blank, Slot::Entry(i, 0), Slot::Entry(i, 1)]);
        }
        before += part.len();
    }
    let list = parts.concat();
    let height = area.height as usize;
    let cursor = app.position(rows, &list);
    if let Some(top) = slots
        .iter()
        .position(|s| matches!(s, Slot::Entry(i, 0) if Some(*i) == cursor))
    {
        // Both its lines in view; with the first of a section, the heading too.
        let from = if matches!(slots[top - 2], Slot::Heading(_)) {
            top - 2
        } else {
            top
        };
        app.offset = app.offset.max((top + 2).saturating_sub(height)).min(from);
    }
    app.offset = app.offset.min(slots.len().saturating_sub(height));
    app.list_top = area.y;
    let width = area.width as usize;
    let now = crate::domain::clock::seconds();
    app.lines.clear();
    let mut lines: Vec<Line> = Vec::new();
    for slot in slots.into_iter().skip(app.offset).take(height) {
        let (id, line) = match slot {
            Slot::Heading(text) => (None, Line::from(text.bold())),
            Slot::Blank => (None, Line::default()),
            Slot::Entry(i, part) => {
                let k = list[i];
                let [title, state] = draw_entry(app, rows, k, cursor == Some(i), width, now);
                (Some(rows[k].id), if part == 0 { title } else { state })
            }
        };
        app.lines.push(id);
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
    }
}

/// The two lines of the conversation whose latest chat is `rows[k]`.
fn draw_entry(app: &App, rows: &[Item], k: usize, selected: bool, width: usize, now: u64) -> [Line<'static>; 2] {
    let r = &rows[k];
    let wide = |s: &str| Span::raw(s.to_string()).width();
    let whole: Vec<&Item> = rows.iter().filter(|o| o.flow == r.flow).collect();
    let speaks = speaks(rows, r);
    let mut style = Style::default();
    if whole.iter().all(|r| r.state == State::Closed) {
        style = style.dark_gray();
    }
    if whole.iter().any(|r| r.shown) {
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
    let moving = whole.iter().any(|r| moves(r));
    let (mark, tint) = match speaks.mark() {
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
    let usage = r.usage.map(|p| format!(" {p}%")).unwrap_or_default();
    let fit = |text: &str, room: usize| {
        let text = truncate(text, room);
        let pad = " ".repeat(room.saturating_sub(wide(&text)));
        text + &pad
    };
    let title = fit(&r.title, width.saturating_sub(wide(lead) + 2 + usage.len()));
    let blank = " ".repeat(wide(lead) + 2);
    let room = width.saturating_sub(blank.len());
    let mut state = speaks.live_says(app.readings.get(&speaks.id), now, room);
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
            Span::styled(mark, tint),
            Span::styled(format!(" {title}"), style),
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
    let mut all: Vec<(Option<NittyId>, Line)> = vec![(None, Line::from(count.bold()))];
    // The chosen hit's lines; the first hit keeps the heading in view.
    let (mut top, mut end) = (0, 1);
    for (i, h) in app.search.hits.iter().enumerate() {
        let chosen = i == app.search.at;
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
        let to = Some(h.id);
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
