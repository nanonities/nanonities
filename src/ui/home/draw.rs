//! Draws the state: the timeline's place, what is asked, the input and the line under it.

use super::Home;
use super::asks::{Key, key_of, offered};
use super::input::{AskButton, told_kinds};
use super::known::Host;
use super::run::TICK;
use crate::app::headless::CONFIRM;
use crate::app::home_pane::Report;
use crate::app::mode;
use crate::app::monitor;
use crate::app::target::Target;
use crate::domain::activity::Doing;
use crate::domain::clock::Timestamp;
use crate::domain::config;
use crate::domain::entry::Entry;
use crate::domain::harness::Harness;
use crate::domain::nitty::{NittyId, State};
use crate::domain::shift::WAIT;
use crate::domain::text::{columns, visible, whole, wide, wrap};
use crate::harness::driver::{self, Answer, Ask};
use crate::ui::band;
use crate::ui::timeline::{CLOSE, CLOSE_WIDTH};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};
use std::time::SystemTime;

/// Under the input while a cut waits.
pub(super) const HELD: &str = "new context · alt+shift+s stay";
/// In the empty right side of a start.
pub(super) const LAST: &str = "alt+shift+↑ last conversation";
/// The most lines the model's description of a call gets.
const ABOUT: usize = 2;
/// The most lines of one of the model's questions.
const QUESTION: usize = 8;
/// The star of the progress line: it opens and closes, one shape per `TICK`.
const STAR: [&str; 10] = ["·", "✢", "✳", "✶", "✻", "✽", "✻", "✶", "✳", "✢"];

/// What a running turn is called, one word for the whole turn. They claim
/// nothing about what the harness does at the moment.
const WORDS: [&str; 10] = [
    "Weaving",
    "Brewing",
    "Pondering",
    "Tinkering",
    "Untangling",
    "Sketching",
    "Simmering",
    "Whittling",
    "Puzzling",
    "Kneading",
];
/// The columns between two passes of the light over the word.
const DARK: usize = 8;

/// `text` on one line of at most `width` columns: whole if it fits, else cut
/// and followed by `note`.
pub(super) fn one_line(text: &str, width: usize, note: &str) -> String {
    let room = width.saturating_sub(note.chars().count() + 1);
    // `kept`: the bytes that stay if it has to be cut.
    let (mut out, mut used, mut kept) = (String::new(), 0, 0);
    let marks = visible(text).flat_map(|c| if c == '\n' { " ⏎ ".chars().collect() } else { vec![c] });
    for c in marks {
        used += columns(c);
        if used > width {
            out.truncate(kept);
            return format!("{}…{note}", out.trim_end());
        }
        out.push(c);
        if used <= room {
            kept = out.len();
        }
    }
    out
}

/// `✻ Weaving… 1m 05s · 4 tool calls`, `word` being `Weaving…`: the star pulses and a light runs over
/// the word. `frame` counts `TICK`s.
fn progress(word: &str, note: &str, frame: usize) -> Line<'static> {
    let mut out = vec![Span::raw(format!("{} ", STAR[frame % STAR.len()])).yellow().bold()];
    // The light's middle: it comes in and goes out at the edges.
    let at = frame % (word.chars().count() + DARK);
    out.extend(word.chars().enumerate().map(|(i, c)| {
        let c = Span::raw(c.to_string());
        if (i + 1).abs_diff(at) <= 1 {
            c.light_yellow().bold()
        } else {
            c.yellow()
        }
    }));
    out.push(Span::raw(format!(" {note}")).dark_gray());
    Line::from(out)
}
impl Home {
    /// `→ title · claude 12% · running, esc interrupts`. No id: a conversation
    /// is shown under its first chat's, and the line goes to its latest.
    pub(super) fn title(&self, harnesses: (Harness, Harness)) -> String {
        let (default, second) = harnesses;
        let k = match self.destination() {
            Target::New { other } => return format!(" → new chat · {} ", if other { second } else { default }),
            Target::Chat(id) => match self.known.get(&id) {
                Some(k) => k,
                None => return " → this chat ".into(),
            },
        };
        if let Some(asker) = self.typing().and_then(|id| self.known.get(&id)) {
            return format!(
                " → your answer to {}'s question · {} ",
                asker.nitty.id, asker.nitty.title
            );
        }
        let n = &k.nitty;
        let title: String = n.title.chars().take(40).collect();
        let harness = n.harness().unwrap_or(default);
        let used = self.usage.get(&n.id).map(|p| format!(" {p}%")).unwrap_or_default();
        let state = match n.state() {
            State::Proposed => " · ↵ starts it",
            State::Closed => " · closed, writing reopens it",
            State::Open if matches!(k.host, Host::Screen(_)) => " · in its own screen",
            State::Open if k.doing() == Doing::Asks => " · waits for your answer",
            State::Open if self.busy() => " · running, esc interrupts",
            State::Open => "",
        };
        let auto = if k.auto() { " · auto-yes (alt+o)" } else { "" };
        format!(" → {} · {harness}{used}{auto}{state} ", title.trim_end())
    }

    /// The lines above the input: what is asked, and the answers there are.
    fn ask_lines(&self, width: usize) -> Vec<(Line<'static>, Option<AskButton>)> {
        let Some((id, a)) = self.ask() else { return Vec::new() };
        let mut out: Vec<(Line<'static>, Option<AskButton>)> = Vec::new();
        let head = |l: String| {
            Line::from(vec![
                Span::raw(l.chars().take(1).collect::<String>()).red().bold(),
                Span::raw(l.chars().skip(1).collect::<String>()).yellow().bold(),
            ])
        };
        let waiting = self.queue().len();
        let count = (waiting > 1).then(|| {
            let keys = if self.list.is_some() {
                "alt+l closes the list"
            } else {
                "alt+l lists them"
            };
            (
                Line::from(format!("  {waiting} wait for an answer; {keys}")).dark_gray(),
                Some(AskButton::List),
            )
        });
        if let Some(q) = self.question() {
            let at = self.asked.as_ref().map_or(0, |a| a.2.len()) + 1;
            let all = wrap(
                format!("! {id} asks ({at}/{}): {}", a.questions.len(), q.text).trim_end(),
                width,
            );
            let more = all.len().saturating_sub(QUESTION);
            out.extend(
                all.into_iter()
                    .take(QUESTION)
                    .enumerate()
                    .map(|(i, l)| (if i == 0 { head(l) } else { Line::from(l) }, None)),
            );
            if more > 0 {
                out.push((Line::from(format!("… {more} more lines")).yellow(), None));
            }
            out.extend(count);
            for (i, (label, what)) in q.options.iter().take(9).enumerate() {
                let line: String = format!("  alt+{}  {label}: {what}", i + 1)
                    .chars()
                    .take(width)
                    .collect();
                out.push((Line::from(line).cyan(), None));
            }
            if self.typing().is_some() {
                out.push((
                    Line::from("  or type an answer and ↵; alt+n no answer").dark_gray(),
                    None,
                ));
            } else {
                out.push((
                    Line::from("  click here to type an answer; alt+n no answer").dark_gray(),
                    Some(AskButton::Write(id)),
                ));
            }
            return out;
        }
        let (says, short) = says(id, a);
        out.extend(
            whole(&says, width)
                .into_iter()
                .enumerate()
                .map(|(i, l)| (if i == 0 { head(l) } else { Line::from(l).yellow().bold() }, None)),
        );
        out.extend(count);
        let inner = width.saturating_sub(2);
        if !a.about.trim().is_empty() {
            let mut about = whole(&a.about, inner);
            if about.len() > ABOUT {
                about.truncate(ABOUT);
                about[ABOUT - 1] = one_line(&format!("{}{}", about[ABOUT - 1], "…".repeat(inner)), inner, "")
                    .trim_end_matches('…')
                    .trim_end()
                    .to_string()
                    + "…";
            }
            out.extend(about.into_iter().map(|l| (Line::from(format!("  {l}")), None)));
        }
        if !short.trim().is_empty() {
            let note = if self.reading() {
                " (alt+v closes)"
            } else {
                " (alt+v shows all)"
            };
            out.push((
                Line::from(format!("  {}", one_line(short, inner, note))).dark_gray(),
                Some(AskButton::Full),
            ));
        }
        if let Some(why) = &a.always_asked {
            out.push((
                Line::from(one_line(&format!("  always asked: {why}"), width, "")).red(),
                None,
            ));
        }
        let mut offer = |text: String, button: AskButton| {
            out.extend(
                whole(&text, width)
                    .into_iter()
                    .map(|l| (Line::from(l).cyan(), Some(button.clone()))),
            )
        };
        offer("  alt+y  yes, this time".into(), AskButton::Answer(Answer::Allow));
        let (what, others) = (
            if a.always_asked.is_some() {
                "this and all else"
            } else {
                "all"
            },
            self.known.iter().any(|(i, k)| *i != id && k.driven_busy()),
        );
        offer(
            format!("  alt+a  yes to {what} in {id}, until its turn ends"),
            AskButton::Auto(false),
        );
        if others {
            offer(
                "  alt+shift+a  the same in every chat running now".into(),
                AskButton::Auto(true),
            );
        }
        if !a.kinds.is_empty() {
            offer(
                format!("  alt+g  yes to {} in every chat, from now on", told_kinds(offered(a))),
                AskButton::Lasting,
            );
        }
        offer("  alt+n  no".into(), AskButton::Answer(Answer::Deny));
        if let Some(why) = &a.no_kind {
            out.extend(
                whole(&format!("  not offered for good: {why}"), width)
                    .into_iter()
                    .map(|l| (Line::from(l).dark_gray(), None)),
            );
        }
        out
    }

    /// The first line of what is open in the timeline's place; the rest of
    /// `area` is for its lines, of which there are `lines`.
    fn draw_head(&mut self, f: &mut Frame, area: Rect, title: String, lines: usize) -> Rect {
        let [head, body] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
        self.size = (lines, usize::from(body.height));
        // The window may have grown since the last scroll.
        self.scroll(0);
        let fill = "─".repeat(usize::from(head.width).saturating_sub(title.chars().count()));
        f.render_widget(Paragraph::new(Line::from(title + &fill).cyan().bold()), head);
        body
    }

    /// All that the permission on screen would do, in the timeline's place.
    fn draw_full(&mut self, f: &mut Frame, area: Rect) {
        let Some((id, a)) = self.permission() else { return };
        let lines = whole(&a.detail, usize::from(area.width));
        let body = self.draw_head(
            f,
            area,
            format!("── all that {id} asks for · ↑↓ scroll · alt+v closes "),
            lines.len(),
        );
        let top = self.full.as_ref().map_or(0, |f| f.1);
        let shown: Vec<Line> = lines
            .into_iter()
            .skip(top)
            .take(usize::from(body.height))
            .map(Line::from)
            .collect();
        f.render_widget(Paragraph::new(shown), body);
    }

    /// All that waits for an answer, in the timeline's place: two lines each.
    fn draw_list(&mut self, f: &mut Frame, area: Rect) {
        let width = usize::from(area.width);
        let mut lines: Vec<(Key, Line)> = Vec::new();
        for (id, a) in self.queue() {
            let (says, short) = match a.questions.first() {
                Some(q) => (format!("! {id} asks: {}", q.text), &a.about),
                None => says(id, a),
            };
            lines.push((key_of(id, a), Line::from(one_line(&says, width, "")).yellow()));
            let under = one_line(short, width.saturating_sub(2), "");
            lines.push((key_of(id, a), Line::from(format!("  {under}")).dark_gray()));
        }
        let title = format!(
            "── {} wait for an answer · click one to answer it now · alt+l closes ",
            lines.len() / 2
        );
        let body = self.draw_head(f, area, title, lines.len());
        let (keys, shown): (Vec<_>, Vec<_>) = lines
            .into_iter()
            .skip(self.list.unwrap_or(0))
            .take(usize::from(body.height))
            .unzip();
        self.list_rows = keys
            .into_iter()
            .enumerate()
            .map(|(i, k)| (body.y + i as u16, k))
            .collect();
        f.render_widget(Paragraph::new(shown), body);
    }

    /// The line under the input: what just happened, else what waits.
    pub(super) fn status_text(&self) -> String {
        // "Again" holds only as long as it would be taken.
        if let Some((report, at)) = &self.report
            && !(matches!(report, Report::Running(_)) && at.elapsed() >= CONFIRM)
        {
            return report.says();
        }
        if self.held_since.is_some_and(|at| at.elapsed() < WAIT) {
            return HELD.into();
        }
        if !self.status.is_empty() {
            return self.status.clone();
        }
        if let Some(l) = self.live() {
            let queued = l
                .queue
                .iter()
                .map(|q| q.lines().next().unwrap_or_default())
                .collect::<Vec<_>>()
                .join(" ⏎ ");
            match (l.note.is_empty(), queued.is_empty()) {
                (true, false) => return format!("next, when this turn ends: {queued}"),
                (false, false) => return format!("{} (not sent yet: {queued})", l.note),
                (false, true) => return l.note.clone(),
                _ => {}
            }
        }
        // Not in the queue: only its own screen takes the answer.
        let hidden = self
            .known
            .values()
            .any(|k| k.asks_in_its_screen() && self.app.hidden(k.nitty.id));
        let own: Vec<String> = self
            .known
            .values()
            .filter(|k| k.asks_in_its_screen())
            .map(|k| k.nitty.id.to_string())
            .collect();
        if !own.is_empty() {
            format!(
                "! waits for your answer in its own screen: {} ({})",
                own.join(", "),
                if hidden {
                    "choose it on the left"
                } else {
                    "click its line"
                }
            )
        } else {
            String::new()
        }
    }

    /// The line above the input while the chat it names works, in a turn or
    /// in the background, or while a line is on its way. None when it stopped to ask.
    /// Its end is what moves now, as in the sidebar; while nothing does, the
    /// star and the light rest. The names are cut to `width`, never a time.
    pub(super) fn working(&self, millis: u128, width: usize) -> Option<Line<'static>> {
        let frame = (millis / TICK.as_millis()) as usize;
        if self.sending {
            return Some(progress("Sending…", "", frame));
        }
        let k = self.chat()?;
        let now = (millis / 1000) as u64;
        let reading = self.readings.get(&k.nitty.id);
        // Of a turn's calls, or of the jobs.
        let frame = |calls: &[driver::Call], jobs: &[driver::Job]| {
            if reading.is_none_or(|r| r.moves(calls, jobs)) {
                frame
            } else {
                0
            }
        };
        if k.doing() == Doing::Background {
            const LEAD: &str = "In background:";
            let jobs = &k.live.as_ref()?.jobs;
            let room = width.saturating_sub(LEAD.len() + 3);
            let says = monitor::jobs_name(jobs, reading, now, room);
            return Some(progress(LEAD, &says, frame(&[], jobs)));
        }
        let live = Some(k)
            .filter(|k| k.doing() == Doing::Running)?
            .live
            .as_ref()
            .filter(|l| l.busy)?;
        let turn = live.turn.as_ref();
        // A driver of an older build does not say since when.
        let since = live.since.or(turn.and_then(|t| t.at)).map(Timestamp::seconds);
        let word = WORDS[since.unwrap_or(0) as usize % WORDS.len()];
        let mut note: Vec<String> = since
            .map(|s| crate::domain::clock::lasted(now.saturating_sub(s)))
            .into_iter()
            .collect();
        match turn.map_or(0, |t| t.entries.iter().filter(|e| matches!(e, Entry::Tool(_))).count()) {
            0 => {}
            1 => note.push("1 tool call".into()),
            n => note.push(format!("{n} tool calls")),
        }
        let word = format!("{word}…");
        let used = wide(&word) + note.iter().map(|n| wide(n) + 3).sum::<usize>() + 3;
        note.extend(
            monitor::turn_says(&live.calls, reading, now, width.saturating_sub(used)).map(|p| monitor::plain(&p)),
        );
        Some(progress(&word, &note.join(" · "), frame(&live.calls, &[])))
    }

    pub(super) fn draw(&mut self, f: &mut Frame, harnesses: (Harness, Harness)) {
        self.tall = band::fits(f.area());
        // The chat that was chosen, which may be further up than the one the
        // next line goes to.
        let open = self
            .target
            .or(Some(self.destination()))
            .and_then(|t| if let Target::Chat(id) = t { Some(id) } else { None });
        let chats = &self.app.chats;
        let area = self.map.draw(
            f,
            f.area(),
            &|id| chats.get(&id).map_or(Doing::Closed, |c| c.doing),
            open,
        );
        let area = self.stats.draw(f, area, crate::domain::clock::seconds());
        let width = usize::from(area.width);
        let asked = self.ask_lines(width);
        let (typed, row) = self.editor.lines(width.saturating_sub(6));
        let most = (area.height / 3).max(3);
        let height = u16::try_from(typed.len() + 2).unwrap_or(most).min(most);
        let millis = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        // In a very low window the text goes first.
        let working = self.working(millis, width).filter(|_| area.height > height + 5);
        let busy = u16::from(working.is_some());
        let ask_height = (asked.len() as u16).min(area.height.saturating_sub(height + 4 + busy));
        let [text, ask, work, input, foot] = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(ask_height),
            Constraint::Length(busy),
            Constraint::Length(height),
            Constraint::Length(1),
        ])
        .areas(area);
        if let Some(line) = working {
            f.render_widget(Paragraph::new(line), work);
        }
        if self.list.is_some() {
            self.draw_list(f, text);
        } else if self.reading() {
            self.draw_full(f, text);
        } else {
            self.app.draw_with_bar(f, text);
            if self.app.all_hidden() && !self.wrote {
                let last = Rect {
                    y: text.bottom().saturating_sub(1),
                    height: text.height.min(1),
                    ..text
                };
                f.render_widget(Paragraph::new(LAST).dark_gray(), last);
            }
        }
        // The answers are never the part that is cut off.
        let skip = asked.len().saturating_sub(usize::from(ask_height));
        self.ask_rows.clear();
        let mut lines = Vec::new();
        for (i, (line, button)) in asked.into_iter().skip(skip).enumerate() {
            self.ask_rows.extend(button.map(|h| (ask.y + i as u16, h)));
            lines.push(line);
        }
        f.render_widget(Paragraph::new(lines), ask);

        let room = usize::from(height.saturating_sub(2));
        let body: Vec<Line> = typed
            .into_iter()
            .enumerate()
            .skip((row + 1).saturating_sub(room))
            .take(room)
            .map(|(i, l)| Line::from(format!(" {} {l}", if i == 0 { ">" } else { " " })))
            .collect();
        let edge = if self.editor.focused {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default().dark_gray()
        };
        // A proposal has nothing to close.
        let closes = self
            .chat()
            .filter(|k| k.nitty.state() != State::Proposed)
            .map(|k| k.nitty.id);
        self.close_button = closes.map(|id| {
            (
                Rect::new(input.right().saturating_sub(CLOSE_WIDTH + 1), input.y, CLOSE_WIDTH, 1),
                id,
            )
        });
        // On the lower edge; the `✕` stays on the upper one.
        let title: String = self.title(harnesses).chars().take(width.saturating_sub(4)).collect();
        let mut block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(edge)
            .title_bottom(title);
        if closes.is_some() {
            block = block.title_top(Line::from(CLOSE).right_aligned());
        }
        f.render_widget(Paragraph::new(body).block(block), input);

        let below = match (self.list, &self.full) {
            (Some(top), _) => self.size.0.saturating_sub(top + self.size.1),
            (None, Some((_, top))) if self.reading() => self.size.0.saturating_sub(top + self.size.1),
            _ => self.app.below(),
        };
        let more = if below > 0 {
            format!(" ↓ {below} more lines ")
        } else {
            String::new()
        };
        let wide = more.chars().count() as u16;
        let mode = mode::name(self.mode.as_deref());
        let mode = Line::from(vec![
            Span::raw(" "),
            if mode == config::AUTO {
                mode.to_string().yellow()
            } else {
                mode.to_string().cyan()
            },
            " (alt+m)".dark_gray(),
        ]);
        let [left, middle, right] = Layout::horizontal([
            Constraint::Min(0),
            Constraint::Length(mode.width() as u16),
            Constraint::Length(wide),
        ])
        .areas(foot);
        f.render_widget(Paragraph::new(mode), middle);
        let status = self.status_text();
        let line = if status.is_empty() {
            Line::from("↵ send  alt+↵ new line").dark_gray()
        } else {
            Line::from(status.replace('\n', " ")).yellow()
        };
        f.render_widget(Paragraph::new(line), left);
        f.render_widget(Paragraph::new(more).yellow(), right);
    }
}

/// A permission in plain words, and what it is about on one line.
pub(super) fn says(id: NittyId, a: &Ask) -> (String, &String) {
    match a.wants.as_str() {
        // An ask of an older build, or of an extension, has only a title.
        "" => (format!("! {id} asks: {}", a.title), &a.detail),
        wants => (format!("! {id} wants to {wants}. Allow it?"), &a.short),
    }
}
