//! `n8s sidebar`: the list on the left of the workspace.
//!
//! Channels, their messages, their threads; within a parent, open nitties
//! first and closed ones below, greyed; latest activity first. It rereads
//! the store and tmux every second and holds no state of its own beyond the
//! cursor, whether it has the keyboard, an input being typed and a pending
//! x. The title bar and the selected row light up only while this pane has
//! the keyboard: otherwise moving here changes nothing visible.

use crate::config::Layer;
use crate::nitty::{LOG, RETURN, State};
use crate::run::{self, Closed, Ctx};
use anyhow::Result;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::{Frame, crossterm::execute};
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::time::{Duration, Instant, UNIX_EPOCH};

/// x pressed twice within this closes without a return.
pub const DOUBLE_PRESS: Duration = Duration::from_secs(1);
const REFRESH: Duration = Duration::from_secs(1);
/// The rows keep their order this long after the cursor moved: showing a
/// nitty makes it print, which would move it up under the cursor.
pub const BROWSING: Duration = Duration::from_secs(5);
const INDENT_STEPS: usize = 3;

/// Whether a nitty's harness runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Run {
    Running,
    /// Open, and its harness is not running.
    Ended,
    /// Proposed or closed: no session expected.
    None,
}

/// One nitty as the sidebar sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: u32,
    pub parent: Option<u32>,
    pub level: usize,
    pub title: String,
    pub state: State,
    pub run: Run,
    pub has_return: bool,
    /// Seconds since the epoch.
    pub activity: u64,
    /// In the main area.
    pub shown: bool,
    /// Context fraction, 0–100: a claude transcript's, or a pi turn's.
    pub usage: Option<u8>,
    /// The numbers for the status bar and the sidebar's foot.
    pub stats: crate::stats::Row,
    /// The channel its top-level nitty is in: its id and title.
    pub channel: Option<(u32, String)>,
}

impl Item {
    pub fn mark(&self) -> &'static str {
        match (self.state, self.run) {
            (State::Proposed, _) => "○",
            _ if self.has_return => "↩",
            (State::Open, Run::Running) => "●",
            (State::Open, _) => "◌",
            (State::Closed, _) => " ",
        }
    }
}

/// Tree order: each nitty under its parent; among siblings, open before
/// closed, then the latest activity first. Top-level nitties are grouped
/// by channel; a channel comes where its first nitty would.
pub fn order(mut items: Vec<Item>) -> Vec<Item> {
    items.sort_by_key(|i| (i.state == State::Closed, Reverse(i.activity), Reverse(i.id)));
    let mut out = Vec::with_capacity(items.len());
    fn place(parent: Option<u32>, items: &[Item], out: &mut Vec<Item>) {
        for i in items.iter().filter(|i| i.parent == parent) {
            out.push(i.clone());
            place(Some(i.id), items, out);
        }
    }
    let group = |i: &Item| i.channel.as_ref().map_or((1, i.id), |(c, _)| (0, *c));
    let mut groups: Vec<(u32, u32)> = Vec::new();
    for i in items.iter().filter(|i| i.parent.is_none()) {
        if !groups.contains(&group(i)) {
            groups.push(group(i));
        }
    }
    for g in groups {
        for top in items.iter().filter(|i| i.parent.is_none() && group(i) == g) {
            out.push(top.clone());
            place(Some(top.id), &items, &mut out);
        }
    }
    out
}

/// `fresh` in `old`'s order, for the rows `old` holds; the others below
/// their siblings. Activity still sorts nothing while the user browses.
pub fn keep_order(old: &[Item], mut fresh: Vec<Item>) -> Vec<Item> {
    let at: BTreeMap<u32, usize> = old.iter().enumerate().map(|(i, r)| (r.id, i)).collect();
    for i in &mut fresh {
        if let Some(&k) = at.get(&i.id) {
            i.activity = u64::MAX - k as u64;
        }
    }
    order(fresh)
}

/// Reads the store and tmux.
pub fn gather(ctx: &Ctx) -> Result<Vec<Item>> {
    let panes = ctx.tmux.panes()?;
    let main = ctx.tmux.workspace()?.map(|w| w.main);
    let by_id: BTreeMap<u32, _> = panes.iter().filter(|p| p.role == "nitty").filter_map(|p| Some((p.nitty?, p))).collect();
    let above = ctx.launch_settings().map_or(crate::config::ShiftCfg::JOIN_ABOVE, |s| s.join_above);
    let (all, channels) = crate::channels::load_synced(&ctx.store, above)?;
    let channel_of = |n: &crate::nitty::Nitty| {
        let top = n.ancestors.first().copied().unwrap_or(n.id);
        channels.of(top).map(|c| (c.id, crate::channels::Channels::title(c, &all)))
    };
    let items = all
        .iter()
        .map(|n| {
            let pane = by_id.get(&n.id);
            let running = pane.is_some_and(|p| p.state == "running" && !p.dead);
            let run = match n.meta.state {
                State::Open if running => Run::Running,
                State::Open => Run::Ended,
                _ => Run::None,
            };
            let logged = std::fs::metadata(n.file(LOG))
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            let usage = crate::usage::of(&ctx.store.root, &n);
            Item {
                id: n.id,
                parent: n.parent(),
                level: n.level(),
                title: n.meta.title.clone(),
                state: n.meta.state,
                run,
                has_return: std::fs::metadata(n.file(RETURN)).is_ok_and(|m| m.len() > 0),
                activity: pane.map_or(logged, |p| p.activity.max(logged)),
                shown: pane.is_some_and(|p| Some(&p.id) == main.as_ref()),
                usage: usage.as_ref().and_then(|u| u.percent()),
                stats: crate::stats::Row {
                    live: run == Run::Running,
                    open: n.meta.state == State::Open,
                    harness: n.meta.harness.clone(),
                    llm: n.meta.llm.clone(),
                    usage,
                },
                channel: channel_of(n),
            }
        })
        .collect();
    Ok(order(items))
}

/// Writes the status bar's two lines into tmux: the shown nitty's on the
/// main pane, the global one on the session. Only what changed is sent.
pub fn publish(ctx: &Ctx, rows: &[Item], sent: &mut (String, String, String)) -> Result<()> {
    let Some(ws) = ctx.tmux.workspace()? else { return Ok(()) };
    let now = crate::clock::seconds();
    // tmux reads `#` in a border line as a format.
    let line = rows.iter().find(|r| r.shown).map(|r| crate::stats::nitty_line(&r.stats, now).replace('#', "")).unwrap_or_default();
    if (ws.main.as_str(), line.as_str()) != (sent.0.as_str(), sent.1.as_str()) {
        ctx.tmux.set(&ws.main, crate::tmux::STATS, &line)?;
        sent.0 = ws.main.clone();
        sent.1 = line;
    }
    let all: Vec<crate::stats::Row> = rows.iter().map(|r| r.stats.clone()).collect();
    let global = crate::stats::global_line(&all, &crate::clock::today());
    if global != sent.2 {
        ctx.tmux.set_session(crate::tmux::GLOBAL, &global)?;
        sent.2 = global;
    }
    Ok(())
}

/// The sidebar's foot: averages over every nitty, and cache reads per day.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Foot {
    pub turns: u32,
    pub peak: u64,
    pub per_day: Vec<u64>,
}

pub fn foot(rows: &[Item], days: usize) -> Option<Foot> {
    let all: Vec<crate::stats::Row> = rows.iter().map(|r| r.stats.clone()).collect();
    let (turns, peak) = crate::stats::averages(&all)?;
    let per_day = crate::stats::per_day(&all, days).into_iter().map(|(_, n)| n).collect();
    Some(Foot { turns, peak, per_day })
}

/// What a key asks for; `perform` does it.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    None,
    /// Shows the nitty in the main area and gives it the keyboard.
    Show(u32),
    /// Shows the nitty in the main area; the keyboard stays where it is.
    Preview(u32),
    /// A new nitty from a typed message: a channel without a parent.
    /// `harness` is set when the user toggled it; otherwise the configured
    /// default is used.
    New { parent: Option<u32>, text: String, harness: Option<String> },
    /// The closing prompt, or closes at once if the return is written.
    Close(u32),
    /// Closes without a return.
    CloseNow(u32),
    Continue(u32),
    Detach,
    /// The waiting subject cut stays in this session.
    Stay(u32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    /// None: a new channel.
    pub parent: Option<u32>,
    pub label: String,
    pub text: String,
    /// None: the configured default. Set when Alt+Shift+h toggled it.
    pub harness: Option<String>,
}

#[derive(Debug)]
pub struct App {
    pub cursor: Option<u32>,
    pub input: Option<Input>,
    pending_x: Option<(u32, Instant)>,
    /// When the cursor last moved.
    moved: Option<Instant>,
    pub status: String,
    /// This pane has the keyboard. The title bar and the selected row
    /// light up only then.
    pub focused: bool,
    /// The first row shown, and where the rows start on screen.
    offset: usize,
    list_top: u16,
    /// The nitty on each line of the list as last drawn; none on a
    /// channel's heading.
    lines: Vec<Option<u32>>,
    /// The harness a new nitty starts on, until Alt+Shift+h toggles it.
    pub default_harness: String,
    /// Averages and cache reads per day, when any nitty has numbers.
    pub foot: Option<Foot>,
    /// The context percents where a row warns and where the budget cut
    /// falls (open point 13).
    pub budget: (u8, u8),
}

impl Default for App {
    fn default() -> Self {
        App {
            cursor: None,
            input: None,
            pending_x: None,
            moved: None,
            status: String::new(),
            focused: false,
            offset: 0,
            list_top: 0,
            lines: Vec::new(),
            default_harness: "pi".into(),
            foot: None,
            budget: (crate::config::BudgetCfg::WARN, crate::config::BudgetCfg::CUT),
        }
    }
}

impl App {
    fn index(&self, rows: &[Item]) -> Option<usize> {
        let id = self.cursor?;
        rows.iter().position(|r| r.id == id)
    }

    fn selected<'a>(&self, rows: &'a [Item]) -> Option<&'a Item> {
        self.index(rows).map(|i| &rows[i])
    }

    /// Keeps the cursor on a row: the shown nitty, else the first.
    pub fn settle(&mut self, rows: &[Item]) {
        if self.index(rows).is_none() {
            self.cursor = rows.iter().find(|r| r.shown).or(rows.first()).map(|r| r.id);
        }
        if rows.is_empty() && self.input.is_none() {
            self.input = Some(self.fresh(None, "Start a channel: write its first message"));
        }
    }

    pub fn key(&mut self, key: KeyEvent, rows: &[Item], now: Instant) -> Action {
        if key.kind == KeyEventKind::Release {
            return Action::None;
        }
        if key.modifiers.contains(KeyModifiers::ALT)
            && let KeyCode::Char(c) = key.code
        {
            return self.global(c.to_ascii_lowercase(), rows, now);
        }
        if let Some(input) = &mut self.input {
            match key.code {
                KeyCode::Esc => self.input = None,
                KeyCode::Enter if input.text.trim().is_empty() => {}
                KeyCode::Enter => {
                    let input = self.input.take().expect("input");
                    return Action::New { parent: input.parent, text: input.text, harness: input.harness };
                }
                KeyCode::Backspace => drop(input.text.pop()),
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => input.text.clear(),
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => input.text.push(c),
                _ => {}
            }
            return Action::None;
        }
        self.status.clear();
        let sel = self.selected(rows).cloned();
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => return self.step(rows, 1),
            KeyCode::Up | KeyCode::Char('k') => return self.step(rows, -1),
            KeyCode::Enter | KeyCode::Right => return sel.map_or(Action::None, |s| Action::Show(s.id)),
            KeyCode::Char('N') => self.input = Some(self.fresh(None, "New channel")),
            KeyCode::Char('n') => match sel {
                None => self.input = Some(self.fresh(None, "New channel")),
                Some(s) => {
                    let what = if s.level == 1 { "New message in" } else { "New reply under" };
                    self.input = Some(self.fresh(Some(s.id), &format!("{what} {}", s.title)));
                }
            },
            KeyCode::Char('x') => return self.press_x(sel.as_ref(), now),
            KeyCode::Char('c') => match sel {
                Some(s) if s.state == State::Closed && s.has_return => return Action::Continue(s.id),
                Some(s) if s.state == State::Closed => self.status = format!("{} closed without a return", s.id),
                Some(s) => self.status = format!("{} is not closed", s.id),
                None => {}
            },
            KeyCode::Char('q') => return Action::Detach,
            _ => {}
        }
        Action::None
    }

    fn fresh(&self, parent: Option<u32>, label: &str) -> Input {
        Input { parent, label: label.to_string(), text: String::new(), harness: None }
    }

    /// The harness Enter will start, and the other one Alt+Shift+h switches to.
    fn shown_harness<'a>(default: &'a str, chosen: Option<&'a str>) -> (&'a str, &'static str) {
        let current = chosen.unwrap_or(default);
        let other = if current == "claude" { "pi" } else { "claude" };
        (current, other)
    }

    fn toggle_harness(&mut self) {
        let Some(input) = &mut self.input else { return };
        let (_, other) = Self::shown_harness(&self.default_harness, input.harness.as_deref());
        input.harness = (other != self.default_harness).then(|| other.to_string());
    }

    /// Alt+Shift+n, x, c, h, which tmux sends here from either pane.
    /// Alt+Shift+n again, before anything is typed, turns a new message
    /// into a new channel. Alt+Shift+h toggles the new nitty's harness
    /// between pi and claude; with no input open it starts that input on
    /// the other harness.
    fn global(&mut self, c: char, rows: &[Item], now: Instant) -> Action {
        if c == 's' {
            let id = rows.iter().find(|r| r.shown).map(|r| r.id).or(self.cursor);
            return id.map_or(Action::None, Action::Stay);
        }
        if c == 'h' {
            if self.input.is_none() {
                self.key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE), rows, now);
            }
            self.toggle_harness();
            return Action::None;
        }
        if let Some(input) = &mut self.input {
            if c == 'n' && input.parent.is_some() && input.text.is_empty() {
                input.parent = None;
                input.label = "New channel".into();
            }
            return Action::None;
        }
        if !matches!(c, 'n' | 'x' | 'c') {
            return Action::None;
        }
        if let Some(shown) = rows.iter().find(|r| r.shown) {
            self.cursor = Some(shown.id);
        }
        self.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE), rows, now)
    }

    fn press_x(&mut self, sel: Option<&Item>, now: Instant) -> Action {
        let Some(s) = sel else { return Action::None };
        if s.level == 1 {
            self.status = "A channel is not closed with x.".into();
            return Action::None;
        }
        if s.state != State::Open {
            self.status = format!("{} is not open.", s.id);
            return Action::None;
        }
        if s.has_return {
            self.pending_x = None;
            return Action::Close(s.id);
        }
        if let Some((id, at)) = self.pending_x.take()
            && id == s.id
            && now.duration_since(at) < DOUBLE_PRESS
        {
            return Action::CloseNow(s.id);
        }
        self.pending_x = Some((s.id, now));
        self.status = "x again closes without a return.".into();
        Action::None
    }

    /// A single x, once the double press can no longer come, sends the
    /// closing prompt.
    pub fn tick(&mut self, now: Instant) -> Action {
        match self.pending_x {
            Some((id, at)) if now.duration_since(at) >= DOUBLE_PRESS => {
                self.pending_x = None;
                Action::Close(id)
            }
            _ => Action::None,
        }
    }

    /// Moves the cursor and shows the nitty it lands on.
    fn step(&mut self, rows: &[Item], by: isize) -> Action {
        let Some(i) = self.index(rows) else { return Action::None };
        let j = (i as isize + by).clamp(0, rows.len() as isize - 1) as usize;
        self.cursor = Some(rows[j].id);
        self.moved = Some(Instant::now());
        if j == i || rows[j].shown { Action::None } else { Action::Preview(rows[j].id) }
    }

    /// Whether the cursor moved recently: the rows then keep their order.
    pub fn browsing(&self, now: Instant) -> bool {
        self.moved.is_some_and(|t| now.duration_since(t) < BROWSING)
    }

    /// A click on a row: select it and show it.
    pub fn click(&mut self, row: u16, rows: &[Item]) -> Action {
        let Some(i) = row.checked_sub(self.list_top).map(|r| r as usize) else { return Action::None };
        let id = self.lines.get(i).copied().flatten();
        match id.and_then(|id| rows.iter().find(|r| r.id == id)) {
            Some(r) if self.input.is_none() => {
                self.cursor = Some(r.id);
                Action::Show(r.id)
            }
            _ => Action::None,
        }
    }
}

/// The title of a nitty made from a typed message: its first line, cut.
pub fn title_of(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("untitled");
    if line.chars().count() <= 60 {
        return line.to_string();
    }
    let cut: String = line.chars().take(59).collect();
    format!("{}…", cut.trim_end())
}

pub fn draw(f: &mut Frame, app: &mut App, rows: &[Item], project: &str) {
    let area = f.area();
    let input_height = app.input.as_ref().map_or(0, |i| {
        let width = area.width.max(1) as usize;
        2 + (i.text.chars().count() + 1).div_ceil(width) as u16
    });
    let foot_height = if app.foot.is_some() && app.input.is_none() { 3 } else { 0 };
    let [head, list, input, status, foot, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(input_height),
        Constraint::Length(if app.status.is_empty() { 0 } else { 2 }),
        Constraint::Length(foot_height),
        Constraint::Length(3),
    ])
    .areas(area);
    if let Some(ft) = app.foot.as_ref().filter(|_| foot_height > 0) {
        let [gap, text, spark] = Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Length(1)]).areas(foot);
        let _ = gap;
        let avg = format!("avg {} turns · peak {}", ft.turns, crate::usage::tokens(ft.peak));
        f.render_widget(Paragraph::new(avg).dark_gray(), text);
        let days = ft.per_day.iter().rev().take(spark.width as usize).rev().copied().collect::<Vec<u64>>();
        f.render_widget(ratatui::widgets::Sparkline::default().data(&days).dark_gray(), spark);
    }
    let bar = if app.focused { Style::default().bold().reversed() } else { Style::default().dim() };
    let mark = if app.focused { "\u{258c} " } else { "  " };
    f.render_widget(Paragraph::new(Line::from(Span::styled(format!("{mark}{project}"), bar))).style(bar), head);
    draw_rows(f, app, rows, list);
    if let Some(i) = &app.input {
        let text = vec![
            Line::from(""),
            Line::from(format!("{} · {}", i.label, App::shown_harness(&app.default_harness, i.harness.as_deref()).0).bold()),
            Line::from(vec![Span::raw(i.text.clone()), Span::raw("▏")]),
        ];
        f.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }), input);
    }
    if !app.status.is_empty() {
        f.render_widget(Paragraph::new(app.status.clone()).wrap(Wrap { trim: true }).yellow(), status);
    }
    let help = if let Some(i) = &app.input {
        let (current, other) = App::shown_harness(&app.default_harness, i.harness.as_deref());
        let mut help = vec![Line::from(format!("↵ start {current}   esc cancel"))];
        help.push(Line::from(format!("alt+shift+h: {other} instead")));
        if i.parent.is_some() {
            help.push(Line::from("alt+shift+n: a channel instead"));
        }
        help
    } else {
        vec![
            Line::from("↵/→ show  N channel  n new"),
            Line::from("x close  c continue  q quit"),
            Line::from("anywhere: alt+shift ←→↑↓ n x c h s"),
        ]
    };
    let hint = if app.focused { Style::default().dim() } else { Style::default().dark_gray() };
    f.render_widget(Paragraph::new(help).style(hint), keys);
}

/// A row's indent: at most `INDENT_STEPS` steps under a channel's `#`;
/// deeper rows also carry `↳N`, N the depth. A nitty in a channel sits
/// one step under the channel's heading.
pub fn row_indent(r: &Item) -> String {
    if r.channel.is_some() {
        let l = r.level + 1;
        if l <= INDENT_STEPS + 1 { "  ".repeat(l - 1) } else { format!("{}↳{} ", "  ".repeat(INDENT_STEPS), r.level) }
    } else {
        indent(r.level)
    }
}

pub fn indent(level: usize) -> String {
    match level {
        1 => "# ".to_string(),
        l if l <= INDENT_STEPS + 1 => "  ".repeat(l - 1),
        l => format!("{}↳{l} ", "  ".repeat(INDENT_STEPS)),
    }
}

fn draw_rows(f: &mut Frame, app: &mut App, rows: &[Item], area: Rect) {
    // Each row, with its channel's heading before the first row of a channel.
    let mut all: Vec<(Option<usize>, Option<&str>)> = Vec::new();
    let mut last: Option<u32> = None;
    for (k, r) in rows.iter().enumerate() {
        if r.parent.is_none()
            && let Some((c, title)) = &r.channel
            && last != Some(*c)
        {
            all.push((None, Some(title)));
            last = Some(*c);
        }
        all.push((Some(k), None));
    }
    let height = area.height as usize;
    let at = app.index(rows).and_then(|i| all.iter().position(|(k, _)| *k == Some(i))).unwrap_or(0);
    // Keep the heading above the cursor's first row in view.
    let at_top = if at > 0 && all[at - 1].0.is_none() { at - 1 } else { at };
    if at_top < app.offset {
        app.offset = at_top;
    } else if height > 0 && at >= app.offset + height {
        app.offset = at + 1 - height;
    }
    app.list_top = area.y;
    let width = area.width as usize;
    let shown: Vec<_> = all.iter().skip(app.offset).take(height).collect();
    app.lines = shown.iter().map(|(k, _)| k.map(|k| rows[k].id)).collect();
    let lines: Vec<Line> = shown
        .into_iter()
        .map(|(k, heading)| {
            let Some(k) = k else {
                let title: String = format!(" # {}", heading.unwrap_or("")).chars().take(width).collect();
                return Line::from(Span::styled(title, Style::default().bold()));
            };
            let r = &rows[*k];
            let selected = Some(r.id) == app.cursor;
            let lead = if selected { "›" } else { " " };
            let indent = row_indent(r);
            let usage = r.usage.map(|p| format!(" {p}%")).unwrap_or_default();
            let room = width.saturating_sub(lead.chars().count() + indent.chars().count() + usage.chars().count() + 2);
            let mut title: String = r.title.chars().take(room).collect();
            let pad = room.saturating_sub(title.chars().count());
            title.push_str(&" ".repeat(pad));
            let mut style = Style::default();
            if r.state == State::Closed {
                style = style.dark_gray();
            }
            if r.shown {
                style = style.add_modifier(Modifier::BOLD);
            }
            // Reversed only while the keyboard is here. Always reversing
            // looks the same after alt+shift+left as before it.
            if selected && app.focused {
                style = style.add_modifier(Modifier::REVERSED);
            }
            let (warn, cut) = app.budget;
            let meter = match r.usage {
                Some(p) if cut > 0 && p >= cut => style.red(),
                Some(p) if p >= warn => style.yellow(),
                _ => style,
            };
            Line::from(vec![
                Span::styled(format!("{lead}{indent}{title}"), style),
                Span::styled(usage, meter),
                Span::styled(format!(" {}", r.mark()), style),
            ])
        })
        .collect();
    f.render_widget(Paragraph::new(lines), area);
}

/// Does what a key asked for.
fn perform(ctx: &Ctx, app: &mut App, action: Action) -> Result<()> {
    match action {
        Action::None => {}
        Action::Show(id) => drop(run::show(ctx, id, true)?),
        Action::Preview(id) => drop(run::show(ctx, id, false)?),
        Action::New { parent, text, harness } => {
            let n = ctx.store.create(parent, &title_of(&text), &text)?;
            app.cursor = Some(n.id);
            run::open(ctx, n.id, Layer { harness, ..Layer::default() })?;
            run::show(ctx, n.id, true)?;
        }
        Action::Close(id) => {
            app.status = match run::close(ctx, id, false)? {
                Closed::PromptSent => format!("{id}: closing prompt sent; x again once its return is written."),
                Closed::WithReturn => format!("{id} closed with its return."),
                Closed::WithoutReturn => format!("{id} closed without a return."),
            }
        }
        Action::CloseNow(id) => {
            run::close(ctx, id, true)?;
            app.status = format!("{id} closed without a return.");
        }
        Action::Continue(id) => {
            let n = ctx.store.continue_from(id, None)?;
            app.cursor = Some(n.id);
            run::show(ctx, n.id, true)?;
        }
        Action::Detach => ctx.tmux.detach()?,
        Action::Stay(id) => {
            if crate::shift::stay(ctx, id)? {
                app.status = format!("{id}: staying in this session.");
            }
        }
    }
    Ok(())
}

pub fn run(ctx: &Ctx) -> Result<()> {
    let mut terminal = ratatui::init();
    let _ = execute!(std::io::stdout(), event::EnableMouseCapture, event::EnableFocusChange);
    let result = event_loop(ctx, &mut terminal);
    let _ = execute!(std::io::stdout(), event::DisableMouseCapture, event::DisableFocusChange);
    ratatui::restore();
    result
}

fn event_loop(ctx: &Ctx, terminal: &mut ratatui::DefaultTerminal) -> Result<()> {
    let project = ctx.store.root.file_name().map_or("nanonities".into(), |n| n.to_string_lossy().into_owned());
    let mut app = App::default();
    if let Ok(s) = ctx.launch_settings() {
        app.default_harness = s.harness;
        app.budget = (s.budget_warn, s.budget_cut);
    }
    let mut rows = Vec::new();
    let mut loaded: Option<Instant> = None;
    let mut sent = (String::new(), String::new(), String::new());
    loop {
        if loaded.is_none_or(|t| t.elapsed() >= REFRESH) {
            match gather(ctx) {
                Ok(r) if app.browsing(Instant::now()) => rows = keep_order(&rows, r),
                Ok(r) => rows = r,
                Err(e) => app.status = format!("{e:#}"),
            }
            app.foot = foot(&rows, 30);
            if let Err(e) = publish(ctx, &rows, &mut sent) {
                app.status = format!("{e:#}");
            }
            if let Ok(on) = ctx.tmux.this_pane_active() {
                app.focused = on;
            }
            loaded = Some(Instant::now());
            app.settle(&rows);
            if app.status.is_empty()
                && let Ok(ids) = crate::shift::waiting_ids(&ctx.store)
                && let Some((id, budget)) = ids.first()
            {
                app.status = if *budget {
                    format!("{id}: over budget, handoff first; alt+shift+s stays here.")
                } else {
                    format!("{id}: new subject; alt+shift+s stays here.")
                };
            }
        }
        terminal.draw(|f| draw(f, &mut app, &rows, &project))?;
        let mut action = Action::None;
        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(k) => action = app.key(k, &rows, Instant::now()),
                Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => action = app.click(m.row, &rows),
                Event::FocusGained => app.focused = true,
                Event::FocusLost => app.focused = false,
                _ => {}
            }
        }
        if action == Action::None {
            action = app.tick(Instant::now());
        }
        if action == Action::None {
            if let Ok(due) = crate::shift::due(&ctx.store) {
                for (id, _, budget) in due {
                    let done = if budget {
                        crate::shift::ask_handoff(ctx, id).map(|()| format!("{id}: over budget; writing its handoff."))
                    } else {
                        crate::shift::commit(ctx, id).map(|child| format!("{id}: new subject opened {child}."))
                    };
                    app.status = done.unwrap_or_else(|e| format!("{e:#}"));
                    loaded = None;
                }
            }
            if let Ok(ready) = crate::shift::handoffs_ready(&ctx.store) {
                for id in ready {
                    app.status = match crate::shift::commit_handoff(ctx, id) {
                        Ok(child) => format!("{id}: handed off to {child}."),
                        Err(e) => format!("{e:#}"),
                    };
                    loaded = None;
                }
            }
        }
        if action != Action::None {
            if let Err(e) = perform(ctx, &mut app, action) {
                app.status = format!("{e:#}");
            }
            loaded = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Modifier;

    fn item(id: u32, parent: Option<u32>, level: usize, state: State, activity: u64) -> Item {
        Item {
            id,
            parent,
            level,
            title: format!("t{id}"),
            state,
            run: if state == State::Open { Run::Running } else { Run::None },
            has_return: false,
            activity,
            shown: false,
            usage: None,
            stats: crate::stats::Row::default(),
            channel: None,
        }
    }

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn ids(rows: &[Item]) -> Vec<u32> {
        rows.iter().map(|r| r.id).collect()
    }

    #[test]
    fn open_before_closed_then_latest_activity_under_each_parent() {
        let rows = order(vec![
            item(1, None, 1, State::Open, 10),
            item(2, None, 1, State::Open, 20),
            item(3, Some(1), 2, State::Closed, 99),
            item(4, Some(1), 2, State::Open, 5),
            item(5, Some(4), 3, State::Proposed, 1),
            item(6, Some(1), 2, State::Open, 7),
        ]);
        assert_eq!(ids(&rows), [2, 1, 6, 4, 5, 3]);
    }

    #[test]
    fn browsing_keeps_the_order_new_rows_go_below_their_siblings() {
        let old = order(vec![item(1, None, 1, State::Open, 20), item(2, None, 1, State::Open, 10)]);
        let fresh = vec![
            item(1, None, 1, State::Open, 20),
            item(2, None, 1, State::Open, 99),
            item(3, Some(2), 2, State::Open, 99),
            item(4, None, 1, State::Open, 99),
        ];
        assert_eq!(ids(&order(fresh.clone())), [4, 2, 3, 1]);
        assert_eq!(ids(&keep_order(&old, fresh)), [1, 2, 3, 4]);
        let mut app = App { cursor: Some(1), ..App::default() };
        let t = Instant::now();
        assert!(!app.browsing(t));
        app.key(key('j'), &old, t);
        assert!(app.browsing(Instant::now()));
        assert!(!app.browsing(Instant::now() + BROWSING));
    }

    #[test]
    fn marks() {
        let mut i = item(1, None, 1, State::Open, 0);
        assert_eq!(i.mark(), "●");
        i.run = Run::Ended;
        assert_eq!(i.mark(), "◌");
        i.has_return = true;
        assert_eq!(i.mark(), "↩");
        i.state = State::Proposed;
        assert_eq!(i.mark(), "○");
    }

    #[test]
    fn an_empty_project_asks_for_the_first_channel() {
        let mut app = App::default();
        app.settle(&[]);
        assert_eq!(app.input.as_ref().map(|i| i.parent), Some(None));
        for c in "hello".chars() {
            assert_eq!(app.key(key(c), &[], Instant::now()), Action::None);
        }
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(app.key(enter, &[], Instant::now()), Action::New { parent: None, text: "hello".into(), harness: None });
    }

    #[test]
    fn n_makes_a_child_at_any_depth() {
        let rows = order(vec![item(1, None, 1, State::Open, 0), item(2, Some(1), 2, State::Open, 0), item(3, Some(2), 3, State::Open, 0)]);
        let mut app = App { cursor: Some(1), ..App::default() };
        app.key(key('n'), &rows, Instant::now());
        assert_eq!(app.input.take().unwrap().parent, Some(1));
        app.cursor = Some(3);
        app.key(key('n'), &rows, Instant::now());
        assert_eq!(app.input.take().unwrap().parent, Some(3));
        app.key(key('N'), &rows, Instant::now());
        assert_eq!(app.input.take().unwrap().parent, None);
    }

    #[test]
    fn x_once_prompts_after_the_double_press_window_x_twice_closes_now() {
        let rows = vec![item(1, None, 1, State::Open, 0), item(2, Some(1), 2, State::Open, 0)];
        let t = Instant::now();
        let mut app = App { cursor: Some(1), ..App::default() };
        assert_eq!(app.key(key('x'), &rows, t), Action::None);
        assert!(app.status.contains("channel"));

        app.cursor = Some(2);
        assert_eq!(app.key(key('x'), &rows, t), Action::None);
        assert_eq!(app.tick(t + Duration::from_millis(500)), Action::None);
        assert_eq!(app.tick(t + DOUBLE_PRESS), Action::Close(2));

        assert_eq!(app.key(key('x'), &rows, t), Action::None);
        assert_eq!(app.key(key('x'), &rows, t + Duration::from_millis(300)), Action::CloseNow(2));
        assert_eq!(app.tick(t + DOUBLE_PRESS * 2), Action::None);

        let mut written = rows.clone();
        written[1].has_return = true;
        assert_eq!(app.key(key('x'), &written, t), Action::Close(2));
    }

    #[test]
    fn moving_and_continuing() {
        let mut rows = vec![item(1, None, 1, State::Open, 0), item(2, Some(1), 2, State::Closed, 0)];
        let mut app = App::default();
        app.settle(&rows);
        assert_eq!(app.cursor, Some(1));
        assert_eq!(app.key(key('k'), &rows, Instant::now()), Action::None);
        assert_eq!(app.cursor, Some(1));
        assert_eq!(app.key(key('j'), &rows, Instant::now()), Action::Preview(2), "moving shows, the focus stays");
        assert_eq!(app.key(key('j'), &rows, Instant::now()), Action::None, "at the end");
        assert_eq!(app.cursor, Some(2));
        rows[1].shown = true;
        assert_eq!(app.key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &rows, Instant::now()), Action::Preview(1));
        assert_eq!(app.key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &rows, Instant::now()), Action::None);
        assert_eq!(app.key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE), &rows, Instant::now()), Action::Show(2));
        assert_eq!(app.key(key('c'), &rows, Instant::now()), Action::None);
        rows[1].has_return = true;
        assert_eq!(app.key(key('c'), &rows, Instant::now()), Action::Continue(2));
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(app.key(enter, &rows, Instant::now()), Action::Show(2));
    }

    fn alt(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT | KeyModifiers::SHIFT)
    }

    #[test]
    fn alt_shift_keys_act_on_the_shown_nitty() {
        let mut rows = vec![item(1, None, 1, State::Open, 0), item(2, Some(1), 2, State::Open, 0), item(3, None, 1, State::Open, 0)];
        rows[1].shown = true;
        let t = Instant::now();
        let mut app = App { cursor: Some(3), ..App::default() };

        // n: a message under the shown nitty; again, before typing, a channel.
        assert_eq!(app.key(alt('N'), &rows, t), Action::None);
        assert_eq!(app.cursor, Some(2));
        assert_eq!(app.input.as_ref().unwrap().parent, Some(2));
        app.key(alt('N'), &rows, t);
        assert_eq!(app.input.as_ref().unwrap().parent, None);
        assert_eq!(app.input.as_ref().unwrap().label, "New channel");
        // Once typing started, it does nothing; alt never types.
        app.key(key('h'), &rows, t);
        app.key(alt('N'), &rows, t);
        app.key(alt('X'), &rows, t);
        assert_eq!(app.input.take().unwrap().text, "h");

        // h: the other harness, toggled back to the default before typing.
        assert_eq!(app.key(alt('H'), &rows, t), Action::None);
        assert_eq!(app.input.as_ref().unwrap().harness.as_deref(), Some("claude"));
        assert_eq!(app.input.as_ref().unwrap().parent, Some(2));
        app.key(alt('H'), &rows, t);
        assert_eq!(app.input.as_ref().unwrap().harness, None);
        app.input = None;
        app.default_harness = "claude".into();
        app.key(alt('H'), &rows, t);
        assert_eq!(app.input.as_ref().unwrap().harness.as_deref(), Some("pi"));
        app.input.as_mut().unwrap().text.push('x');
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(
            app.key(enter, &rows, t),
            Action::New { parent: Some(2), text: "x".into(), harness: Some("pi".into()) }
        );

        // x twice, from anywhere, on the shown nitty.
        app.cursor = Some(3);
        assert_eq!(app.key(alt('X'), &rows, t), Action::None);
        assert_eq!(app.key(alt('X'), &rows, t), Action::CloseNow(2));

        // c on the shown nitty.
        rows[1].state = State::Closed;
        rows[1].has_return = true;
        app.cursor = Some(1);
        assert_eq!(app.key(alt('C'), &rows, t), Action::Continue(2));
        // Other alt keys do nothing.
        assert_eq!(app.key(alt('Q'), &rows, t), Action::None);
    }

    #[test]
    fn the_indent_stops_at_three_steps_then_shows_the_depth() {
        assert_eq!(indent(1), "# ");
        assert_eq!(indent(2), "  ");
        assert_eq!(indent(3), "    ");
        assert_eq!(indent(4), "      ");
        assert_eq!(indent(5), "      ↳5 ");
        assert_eq!(indent(17), "      ↳17 ");
        let rows: Vec<Item> = (1..=5).map(|i| item(i, (i > 1).then(|| i - 1), i as usize, State::Open, 0)).collect();
        let mut app = App::default();
        let mut term = Terminal::new(TestBackend::new(30, 10)).unwrap();
        term.draw(|f| draw(f, &mut app, &rows, "proj")).unwrap();
        let line: String = (0..30).map(|x| term.backend().buffer()[(x, 5)].symbol().to_string()).collect();
        assert!(line.starts_with("       ↳5 t5") && line.ends_with('\u{25cf}'), "{line:?}");
    }

    #[test]
    fn the_meter_warns_then_marks_the_cut() {
        let mut rows = vec![item(1, None, 1, State::Open, 0), item(2, None, 1, State::Open, 0), item(3, None, 1, State::Open, 0)];
        rows[0].usage = Some(10);
        rows[1].usage = Some(55);
        rows[2].usage = Some(80);
        let mut app = App { budget: (50, 70), ..App::default() };
        let mut term = Terminal::new(TestBackend::new(30, 10)).unwrap();
        term.draw(|f| draw(f, &mut app, &rows, "proj")).unwrap();
        let color = |y: u16| term.backend().buffer()[(26, y)].style().fg;
        assert_eq!((color(1), color(2), color(3)), (Some(ratatui::style::Color::Reset), Some(ratatui::style::Color::Yellow), Some(ratatui::style::Color::Red)));
    }

    #[test]
    fn titles_are_the_first_line_cut() {
        assert_eq!(title_of("\n  Fix the build  \nmore"), "Fix the build");
        let long = "a".repeat(80);
        assert_eq!(title_of(&long).chars().count(), 60);
    }

    #[test]
    fn renders_channels_messages_threads_and_marks() {
        let mut rows = order(vec![
            item(1, None, 1, State::Open, 0),
            item(2, Some(1), 2, State::Open, 0),
            item(3, Some(2), 3, State::Proposed, 0),
        ]);
        rows[1].shown = true;
        let mut app = App { cursor: Some(2), focused: true, ..App::default() };
        let mut term = Terminal::new(TestBackend::new(30, 8)).unwrap();
        term.draw(|f| draw(f, &mut app, &rows, "proj")).unwrap();
        let line = |y: u16| (0..30).map(|x| term.backend().buffer()[(x, y)].symbol().to_string()).collect::<String>();
        assert!(line(0).starts_with('\u{258c}') && line(0).contains("proj"), "{:?}", line(0));
        assert!(term.backend().buffer()[(29, 0)].style().add_modifier.contains(Modifier::REVERSED), "the title bar is a full-width mark");
        assert!(line(1).starts_with(" # t1") && line(1).trim_end().ends_with('\u{25cf}'), "{:?}", line(1));
        assert!(line(2).starts_with("\u{203a}  t2"), "{:?}", line(2));
        assert!(term.backend().buffer()[(0, 2)].style().add_modifier.contains(Modifier::REVERSED));
        assert!(line(3).starts_with("     t3") && line(3).trim_end().ends_with('\u{25cb}'), "{:?}", line(3));
        assert!(line(5).contains("N channel"));
        assert!(line(7).contains("alt+shift"));

        app.focused = false;
        term.draw(|f| draw(f, &mut app, &rows, "proj")).unwrap();
        let line = |y: u16| (0..30).map(|x| term.backend().buffer()[(x, y)].symbol().to_string()).collect::<String>();
        assert!(!line(0).contains('\u{258c}'), "no bar without the keyboard: {:?}", line(0));
        assert!(!term.backend().buffer()[(0, 2)].style().add_modifier.contains(Modifier::REVERSED));
        assert!(line(2).starts_with('\u{203a}'), "the cursor stays, only the highlight goes");
    }

    #[test]
    fn channels_group_their_nitties_under_one_heading() {
        let mut items = vec![
            item(1, None, 1, State::Open, 30),
            item(2, None, 1, State::Open, 20),
            item(3, None, 1, State::Open, 10),
            item(4, Some(1), 2, State::Open, 0),
        ];
        items[0].channel = Some((1, "rust".into()));
        items[1].channel = Some((2, "cooking".into()));
        items[2].channel = Some((1, "rust".into()));
        items[3].channel = Some((1, "rust".into()));
        let rows = order(items);
        assert_eq!(ids(&rows), [1, 4, 3, 2], "a channel's nitties stay together");

        let mut app = App { cursor: Some(3), ..App::default() };
        let mut term = Terminal::new(TestBackend::new(30, 12)).unwrap();
        term.draw(|f| draw(f, &mut app, &rows, "proj")).unwrap();
        let line = |y: u16| (0..30).map(|x| term.backend().buffer()[(x, y)].symbol().to_string()).collect::<String>();
        assert_eq!(line(1).trim_end(), " # rust");
        assert!(line(2).starts_with("   t1"), "{:?}", line(2));
        assert!(line(3).starts_with("     t4"), "{:?}", line(3));
        assert!(line(4).starts_with("›  t3"), "{:?}", line(4));
        assert_eq!(line(5).trim_end(), " # cooking");
        assert!(line(6).starts_with("   t2"), "{:?}", line(6));

        // A click on a heading does nothing; on a row it shows that nitty.
        assert_eq!(app.click(1, &rows), Action::None);
        assert_eq!(app.click(6, &rows), Action::Show(2));
    }
}
