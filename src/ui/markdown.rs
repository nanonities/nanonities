//! A harness's reply, written in Markdown, as styled lines of a width.

use crate::domain::text::{columns, wide};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::borrow::Cow;
use std::ops::Range;

/// Between two columns of a table, and under its head.
const BAR: &str = " │ ";
const CROSS: &str = "─┼─";
/// A table that leaves its columns less than this is shown cell by cell.
const NARROW: usize = 3;

const GREY: Style = Style::new().fg(Color::DarkGray);

/// A character, the columns it takes and its style. Characters shown as one
/// have their columns on the first; the others take none.
#[derive(Clone, Copy)]
struct Cell {
    c: char,
    w: usize,
    style: Style,
}
type Cells = Vec<Cell>;

fn cells(text: &str, style: Style) -> Cells {
    let mut out = Vec::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push(Cell { c: '\n', w: 0, style });
        }
        let line = line.replace('\t', "    ");
        for g in Span::raw(line.as_str()).styled_graphemes(Style::new()) {
            let mut chars = g.symbol.chars();
            let Some(c) = chars.next() else { continue };
            let w = if g.symbol.len() == c.len_utf8() {
                columns(c)
            } else {
                wide(g.symbol)
            };
            out.push(Cell { c, w, style });
            out.extend(chars.map(|c| Cell { c, w: 0, style }));
        }
    }
    out
}

fn width_of(cells: &[Cell]) -> usize {
    cells.iter().map(|c| c.w).sum()
}

fn line(cells: Cells) -> Line<'static> {
    let spans = cells
        .chunk_by(|a, b| a.style == b.style)
        .map(|run| Span::styled(run.iter().map(|c| c.c).collect::<String>(), run[0].style));
    Line::from(spans.collect::<Vec<_>>())
}

/// `text` in lines of at most `width` columns, broken at spaces where there
/// is one. The space at a break is left out, unless `keep`.
fn fold(text: &[Cell], width: usize, keep: bool) -> Vec<Cells> {
    let mut out = Vec::new();
    for line in text.split(|c| c.c == '\n') {
        let mut rest = line.to_vec();
        if rest.iter().any(|c| c.w > width) {
            // Not even one character fits: a sign stands for it.
            let mut gone = false;
            rest.retain_mut(|c| {
                gone = c.w > width || gone && c.w == 0;
                if c.w > width {
                    (c.c, c.w) = ('…', 1);
                    return true;
                }
                !gone
            });
        }
        while !keep && rest.last().is_some_and(|c| c.c == ' ') {
            rest.pop();
        }
        let mut rest = rest.as_slice();
        loop {
            let mut used = 0;
            let Some(end) = rest.iter().position(|c| {
                used += c.w;
                used > width
            }) else {
                break;
            };
            // A break inside the indent would leave an empty line.
            let indent = rest.iter().take_while(|c| c.c == ' ').count();
            let last = if keep { end } else { end + 1 };
            let space = rest[..last].iter().rposition(|c| c.c == ' ').filter(|i| *i > indent);
            let (cut, next) = match space {
                Some(i) if keep => (i + 1, i + 1),
                Some(i) => (i, i + 1),
                None => (end, end),
            };
            out.push(rest[..cut].to_vec());
            rest = &rest[next..];
        }
        out.push(rest.to_vec());
    }
    out
}

/// What stands left of the lines of an item, a quote or a code block.
struct Indent {
    first: Cells,
    rest: Cells,
    /// It has a line already.
    used: bool,
}

struct Table {
    aligns: Vec<Alignment>,
    /// The first is the head.
    rows: Vec<Vec<Cells>>,
    /// Where the last cell ends in the source.
    end: usize,
}

struct Writer<'a> {
    src: &'a str,
    width: usize,
    out: Vec<Line<'static>>,
    indents: Vec<Indent>,
    styles: Vec<Style>,
    /// The text of the block being read, and whether there is one.
    text: Cells,
    open: bool,
    /// For each list around: the next number, if it has numbers.
    lists: Vec<Option<u64>>,
    /// For each link around: where its text starts, and its address.
    links: Vec<(usize, String)>,
    table: Option<Table>,
}

/// `text` as lines of at most `width` columns. It may still be growing.
pub(crate) fn lines(text: &str, width: usize) -> Vec<Line<'static>> {
    if width == 0 {
        return Vec::new();
    }
    let src = show_unused(text);
    let mut w = Writer {
        src: &src,
        width,
        out: Vec::new(),
        indents: Vec::new(),
        styles: Vec::new(),
        text: Vec::new(),
        open: false,
        lists: Vec::new(),
        links: Vec::new(),
        table: None,
    };
    for (event, at) in Parser::new_ext(&src, options()).into_offset_iter() {
        w.event(event, at);
    }
    w.flush(false);
    w.out
}

fn options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS
}

/// A line like `[12]: done` defines a link and is not shown. When no link
/// uses it, it was meant as text: it is escaped.
fn show_unused(text: &str) -> Cow<'_, str> {
    let parser = Parser::new_ext(text, options());
    let mut unused: Vec<(String, usize)> = parser
        .reference_definitions()
        .iter()
        .map(|(name, def)| (name.to_lowercase(), def.span.start))
        .collect();
    if unused.is_empty() {
        return Cow::Borrowed(text);
    }
    for event in parser {
        if let Event::Start(Tag::Link { id, .. } | Tag::Image { id, .. }) = event {
            let id = id.to_lowercase();
            unused.retain(|(name, _)| *name != id);
        }
    }
    unused.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
    let mut out = text.to_string();
    for (_, at) in unused {
        out.insert(at, '\\');
    }
    Cow::Owned(out)
}

/// The line under a heading that has one instead of `#`, when it is so short
/// that it is more likely a list about to be written.
fn short_underline(heading: &str) -> Option<&str> {
    let (_, under) = heading.trim_end().rsplit_once('\n')?;
    let under = under.trim_start_matches(['>', ' ', '\t']);
    (under.len() < 3).then_some(under)
}

impl Writer<'_> {
    fn style(&self) -> Style {
        self.styles.last().copied().unwrap_or_default()
    }

    fn add(&mut self, text: &str, style: Style) {
        self.text.extend(cells(text, style));
    }

    /// Text at `at`, which starts a block where none is open: an item of a
    /// tight list has no paragraph.
    fn say(&mut self, text: &str, style: Style, at: usize) {
        if !self.open {
            self.begin(at);
        }
        self.add(text, style);
    }

    fn event(&mut self, event: Event, at: Range<usize>) {
        let style = self.style();
        match event {
            Event::Start(tag) => self.start(tag, at),
            Event::End(tag) => self.end(tag, at),
            Event::Text(s) | Event::InlineHtml(s) | Event::Html(s) => self.say(&s, style, at.start),
            Event::Code(s) => self.say(&s, style.fg(Color::Green), at.start),
            Event::SoftBreak | Event::HardBreak => self.say("\n", style, at.start),
            Event::Rule => {
                self.begin(at.start);
                let rule = "─".repeat(self.room());
                self.add(&rule, GREY);
                self.flush(false);
            }
            Event::TaskListMarker(done) => {
                let mark = if done { "[x] " } else { "[ ] " };
                let numbered = matches!(self.lists.last(), Some(Some(_)));
                if let Some(item) = self.indents.last_mut().filter(|i| !i.used) {
                    if !numbered {
                        item.first.clear();
                    }
                    item.first.extend(cells(mark, Style::new().fg(Color::Cyan)));
                    item.rest = cells(&" ".repeat(width_of(&item.first)), Style::new());
                }
            }
            // Not asked for in `options`.
            Event::InlineMath(s) | Event::DisplayMath(s) | Event::FootnoteReference(s) => self.say(&s, style, at.start),
        }
    }

    fn start(&mut self, tag: Tag, at: Range<usize>) {
        let style = self.style();
        match tag {
            Tag::Paragraph | Tag::HtmlBlock => self.begin(at.start),
            Tag::Heading { .. } => {
                self.begin(at.start);
                let plain = short_underline(&self.src[at]).is_some();
                self.styles.push(if plain {
                    style
                } else {
                    style.fg(Color::Cyan).add_modifier(Modifier::BOLD)
                });
            }
            Tag::BlockQuote(_) => {
                self.flush(false);
                self.indent("│ ", "│ ", GREY);
            }
            Tag::CodeBlock(kind) => {
                self.begin(at.start);
                debug_assert!(matches!(kind, CodeBlockKind::Fenced(_) | CodeBlockKind::Indented));
                self.indent("  ", "  ", Style::new());
                self.styles.push(Style::new().fg(Color::Green));
            }
            Tag::List(first) => {
                self.flush(false);
                self.lists.push(first);
            }
            Tag::Item => {
                self.flush(false);
                let mark = match self.lists.last_mut() {
                    Some(Some(next)) => {
                        // As typed, since the user may answer with it; counted
                        // on where every item says `1.`.
                        let typed = self.src[at].trim_start();
                        let digits = typed.bytes().take_while(u8::is_ascii_digit).count();
                        let n = typed[..digits].parse().unwrap_or(0).max(*next);
                        *next = n.saturating_add(1);
                        let end = if typed[digits..].starts_with(')') { ')' } else { '.' };
                        format!("{n}{end} ")
                    }
                    _ => "• ".to_string(),
                };
                let rest = " ".repeat(wide(&mark));
                self.indent(&mark, &rest, Style::new().fg(Color::Cyan));
            }
            Tag::Table(aligns) => {
                self.begin(at.start);
                self.table = Some(Table {
                    aligns,
                    rows: Vec::new(),
                    end: 0,
                });
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(t) = &mut self.table {
                    t.rows.push(Vec::new());
                }
                self.styles.push(if matches!(tag, Tag::TableHead) {
                    style.add_modifier(Modifier::BOLD)
                } else {
                    style
                });
            }
            Tag::TableCell => self.text.clear(),
            Tag::Emphasis => self.styles.push(style.add_modifier(Modifier::ITALIC)),
            Tag::Strong => self.styles.push(style.add_modifier(Modifier::BOLD)),
            Tag::Strikethrough => {
                // `~/a:~/b` is two paths.
                if self.src[at.clone()].starts_with("~~") {
                    self.styles.push(style.add_modifier(Modifier::CROSSED_OUT));
                } else {
                    self.say("~", style, at.start);
                    self.styles.push(style);
                }
            }
            Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                self.say("", style, at.start);
                self.links.push((self.text.len(), dest_url.to_string()));
                self.styles.push(style.add_modifier(Modifier::UNDERLINED));
            }
            // Not asked for in `options`.
            Tag::FootnoteDefinition(_)
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition
            | Tag::Superscript
            | Tag::Subscript
            | Tag::MetadataBlock(_) => {}
        }
    }

    fn end(&mut self, tag: TagEnd, at: Range<usize>) {
        match tag {
            TagEnd::Paragraph => self.flush(false),
            TagEnd::HtmlBlock => {
                self.drop_last_break();
                self.flush(false);
            }
            TagEnd::Heading(_) => {
                self.styles.pop();
                if let Some(under) = short_underline(&self.src[at]) {
                    self.add(&format!("\n{under}"), self.style());
                }
                self.flush(false);
            }
            TagEnd::CodeBlock => {
                self.styles.pop();
                self.drop_last_break();
                self.flush(true);
                self.indents.pop();
            }
            TagEnd::BlockQuote(_) | TagEnd::Item => {
                self.flush(false);
                if self.indents.last().is_some_and(|i| !i.used) {
                    self.begin(at.start);
                    self.open = false;
                    self.write(Vec::new());
                }
                self.indents.pop();
            }
            TagEnd::List(_) => {
                self.lists.pop();
            }
            TagEnd::Table => {
                self.text.clear();
                self.open = false;
                if let Some(t) = self.table.take() {
                    self.write_table(t);
                }
            }
            TagEnd::TableCell => {
                let cell = std::mem::take(&mut self.text);
                if let Some(row) = self.table.as_mut().and_then(|t| {
                    t.end = at.end;
                    t.rows.last_mut()
                }) {
                    row.push(cell);
                }
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                self.styles.pop();
                // More cells than the head has: the parser leaves them out.
                if let Some(t) = &mut self.table
                    && let Some(more) = self.src.get(t.end..at.end)
                    && let more = more.trim().trim_matches('|').trim()
                    && !more.is_empty()
                    && let Some(cell) = t.rows.last_mut().and_then(|r| r.last_mut())
                {
                    cell.extend(cells(&format!(" | {more}"), Style::new()));
                }
            }
            TagEnd::Emphasis | TagEnd::Strong => {
                self.styles.pop();
            }
            TagEnd::Strikethrough => {
                self.styles.pop();
                if !self.src[at].starts_with("~~") {
                    self.add("~", self.style());
                }
            }
            TagEnd::Link | TagEnd::Image => {
                self.styles.pop();
                let Some((start, to)) = self.links.pop() else { return };
                let shown: String = self.text[start..].iter().map(|c| c.c).collect();
                if !to.is_empty() && shown != to && to.strip_prefix("mailto:") != Some(&shown) {
                    let gap = if shown.is_empty() { "" } else { " " };
                    self.add(&format!("{gap}{to}"), GREY);
                }
            }
            TagEnd::FootnoteDefinition
            | TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition
            | TagEnd::Superscript
            | TagEnd::Subscript
            | TagEnd::MetadataBlock(_) => {}
        }
    }

    fn indent(&mut self, first: &str, rest: &str, style: Style) {
        self.indents.push(Indent {
            first: cells(first, style),
            rest: cells(rest, style),
            used: false,
        });
    }

    /// Starts a block, after an empty line where the source has one.
    fn begin(&mut self, at: usize) {
        self.flush(false);
        self.open = true;
        let mut above = self.src[..at].rsplit('\n').skip(1);
        let apart = above
            .next()
            .is_some_and(|l| l.trim_matches(['>', ' ', '\t', '\r']).is_empty());
        if apart && !self.out.is_empty() {
            let left = self.indents.iter().filter(|i| i.used).flat_map(|i| i.rest.clone());
            let left = self.cut(left.collect());
            self.out.push(line(trimmed(left)));
        }
    }

    /// Writes the block being read, if any.
    fn flush(&mut self, keep: bool) {
        self.open = false;
        let text = std::mem::take(&mut self.text);
        if !text.is_empty() {
            for l in fold(&text, self.room(), keep) {
                self.write(l);
            }
        }
    }

    fn drop_last_break(&mut self) {
        if self.text.last().is_some_and(|c| c.c == '\n') {
            self.text.pop();
        }
    }

    /// What is left of a line, made to leave the text half the width: spaces
    /// go first, then its end.
    fn cut(&self, mut left: Cells) -> Cells {
        while left.len() > self.width / 2 {
            match left.iter().position(|c| c.c == ' ') {
                Some(i) => {
                    left.remove(i);
                }
                None => left.truncate(self.width / 2),
            }
        }
        left
    }

    /// The columns the text of a line has.
    fn room(&self) -> usize {
        let left: usize = self.indents.iter().map(|i| i.first.len()).sum();
        self.width - left.min(self.width / 2)
    }

    fn write(&mut self, text: Cells) {
        let mut left = Vec::new();
        for i in &mut self.indents {
            left.extend_from_slice(if i.used { &i.rest } else { &i.first });
            i.used = true;
        }
        let mut all = self.cut(left);
        if text.is_empty() {
            all = trimmed(all);
        }
        all.extend(text);
        self.out.push(line(all));
    }

    fn write_table(&mut self, t: Table) {
        let n = t.aligns.len();
        let head = t.rows.first().is_some_and(|r| r.iter().any(|c| !c.is_empty()));
        let rows = &t.rows[usize::from(!head).min(t.rows.len())..];
        let mut sizes = vec![0; n];
        for row in rows {
            for (size, cell) in sizes.iter_mut().zip(row) {
                *size = width_of(cell).max(*size);
            }
        }
        let bars = wide(BAR) * n.saturating_sub(1);
        let room = self.room();
        if sizes.iter().sum::<usize>() + bars > room {
            if room < bars + NARROW * n {
                return self.write_cells(rows);
            }
            shrink(&mut sizes, room - bars);
        }
        for (i, row) in rows.iter().enumerate() {
            let parts: Vec<Vec<Cells>> = row.iter().zip(&sizes).map(|(c, w)| fold(c, *w, false)).collect();
            for l in 0..parts.iter().map(Vec::len).max().unwrap_or(0) {
                let mut text = Vec::new();
                for (k, size) in sizes.iter().enumerate() {
                    if k > 0 {
                        text.extend(cells(BAR, GREY));
                    }
                    let part = parts.get(k).and_then(|p| p.get(l)).cloned().unwrap_or_default();
                    let free = size - width_of(&part);
                    let before = match t.aligns[k] {
                        Alignment::Right => free,
                        Alignment::Center => free / 2,
                        Alignment::Left | Alignment::None => 0,
                    };
                    text.extend(cells(&" ".repeat(before), Style::new()));
                    text.extend(part);
                    if k + 1 < n {
                        text.extend(cells(&" ".repeat(free - before), Style::new()));
                    }
                }
                self.write(text);
            }
            if head && i == 0 {
                let rule: Vec<String> = sizes.iter().map(|w| "─".repeat(*w)).collect();
                self.write(cells(&rule.join(CROSS), GREY));
            }
        }
    }

    /// A table without room for its columns: a cell under the other, and a
    /// thin line between rows.
    fn write_cells(&mut self, rows: &[Vec<Cells>]) {
        for (i, row) in rows.iter().enumerate() {
            if i > 0 {
                self.write(cells(&"─".repeat(self.room()), GREY));
            }
            for cell in row.iter().filter(|c| !c.is_empty()) {
                for l in fold(cell, self.room(), false) {
                    self.write(l);
                }
            }
        }
    }
}

fn trimmed(mut cells: Cells) -> Cells {
    while cells.last().is_some_and(|c| c.c == ' ') {
        cells.pop();
    }
    cells
}

/// Makes `sizes` sum to `room`, taking from the widest first.
fn shrink(sizes: &mut [usize], room: usize) {
    let sum = |cap: usize| sizes.iter().map(|s| (*s).min(cap)).sum::<usize>();
    let cap = (0..=room).rev().find(|cap| sum(*cap) <= room).unwrap_or(0);
    let mut free = room - sum(cap);
    for s in sizes.iter_mut().filter(|s| **s > cap) {
        let more = free.min(1);
        *s = cap + more;
        free -= more;
    }
}

#[cfg(test)]
mod tests;
