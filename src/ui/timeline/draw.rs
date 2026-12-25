//! Draws the scroll and its bar.

use super::App;
use super::layout::Row;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState};

impl App {
    pub fn draw(&mut self, f: &mut Frame) {
        let [text, foot] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(f.area());
        self.draw_text(f, text);
        let below = self.below();
        let more = if below > 0 {
            format!(" ↓ {below} more lines ")
        } else {
            String::new()
        };
        let to = match self.target {
            Some(id) => format!("→ {id} · {}", self.chats.get(&id).map_or("", |c| c.title.as_str())),
            None => "→ new prompt".to_string(),
        };
        let room = usize::from(foot.width).saturating_sub(more.chars().count());
        let to: String = to.chars().take(room).collect();
        let [left, right] =
            Layout::horizontal([Constraint::Min(0), Constraint::Length(more.chars().count() as u16)]).areas(foot);
        f.render_widget(Paragraph::new(to).style(Style::default().cyan().bold()), left);
        f.render_widget(Paragraph::new(more).yellow(), right);
    }

    /// The scroll alone, in `text`.
    pub(crate) fn draw_text(&mut self, f: &mut Frame, text: Rect) {
        self.height = usize::from(text.height);
        if self.width != usize::from(text.width) {
            self.layout(usize::from(text.width));
        }
        if let Some(id) = self.to_end.take()
            && let Some(at) = self
                .rows
                .iter()
                .rposition(|r| r.key.0 == id && r.conv == self.flows.of(id))
        {
            // A turn that fits is shown from its start.
            let (conv, key) = (self.rows[at].conv, self.rows[at].key);
            let start = self
                .rows
                .iter()
                .position(|r| (r.conv, r.key) == (conv, key))
                .unwrap_or(at);
            self.top = start.max((at + 1).saturating_sub(self.height));
        }
        self.top = if self.follow {
            self.end()
        } else {
            self.top.min(self.end())
        };
        let shown: Vec<Line> = self
            .rows
            .iter()
            .skip(self.top)
            .take(self.height)
            .map(Row::line)
            .collect();
        f.render_widget(Paragraph::new(shown), text);
    }

    /// The same, with a scroll bar in the last column whenever there is
    /// more than fits. The column is kept free either way, so the text does
    /// not wrap anew when the bar comes.
    pub(crate) fn draw_with_bar(&mut self, f: &mut Frame, area: Rect) {
        let [text, bar] = Layout::horizontal([Constraint::Min(0), Constraint::Length(1)]).areas(area);
        self.draw_text(f, text);
        self.bar = bar;
        if self.end() > 0 {
            // ratatui counts the places the top can have, not the rows.
            let mut state = ScrollbarState::new(self.end() + 1)
                .position(self.top)
                .viewport_content_length(self.height);
            let look = Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(None)
                .end_symbol(None)
                .track_symbol(Some("│"))
                .track_style(Style::default().dark_gray())
                .thumb_symbol("█")
                .thumb_style(Style::default().cyan());
            f.render_stateful_widget(look, bar, &mut state);
        }
    }
}
