//! Plain text: cut to a width, wrapped, and read by its marks. The width is
//! the one a terminal gives it.

use ratatui::text::Span;

pub fn words(text: &str) -> usize {
    text.split_whitespace().filter(|w| !w.is_empty()).count()
}

/// `text` cut at its last heading that `is` takes, given without its `#`s.
pub(crate) fn section(text: &str, is: impl Fn(&str) -> bool) -> Option<(&str, &str)> {
    let mut at = 0;
    let mut found = None;
    let mut fenced = false;
    for line in text.split_inclusive('\n') {
        let start = at;
        at += line.len();
        fenced ^= line.trim_start().starts_with("```");
        let name = line.trim_start_matches('#').trim().trim_end_matches(':');
        if !fenced && line.starts_with('#') && is(name) {
            found = Some((text[..start].trim(), text[at..].trim()));
        }
    }
    found.filter(|(_, task)| !task.is_empty())
}

/// `text` with nothing hidden: a control or an invisible character, which a
/// terminal would leave out, gets a sign. Line breaks stay.
pub(crate) fn visible(text: &str) -> impl Iterator<Item = char> + '_ {
    text.trim_end().chars().flat_map(|c| {
        let (c, times) = match c {
            '\t' => (' ', 4),
            '\n' => (c, 1),
            '\0'..='\x1f' => (char::from_u32(0x2400 + c as u32).unwrap_or('�'), 1),
            // Among them the tag characters, which can carry a whole text.
            '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{fe00}'..='\u{fe0e}' | '\u{e0000}'..='\u{e0fff}' => ('�', 1),
            '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' => ('�', 1),
            c if c.is_control() => ('�', 1),
            c => (c, 1),
        };
        std::iter::repeat_n(c, times)
    })
}

/// The columns a character takes.
pub(crate) fn columns(c: char) -> usize {
    if c.is_ascii() {
        1
    } else {
        Span::raw(c.to_string()).width()
    }
}

/// `text` in lines of at most `width` columns, broken after a space where
/// there is one. Nothing is left out.
pub(crate) fn whole(text: &str, width: usize) -> Vec<String> {
    let width = width.max(2);
    let (mut out, mut line, mut used) = (Vec::new(), String::new(), 0);
    for c in visible(text) {
        if c == '\n' {
            out.push(std::mem::take(&mut line));
            used = 0;
            continue;
        }
        if used + columns(c) > width {
            let rest = line.rfind(' ').map(|i| line.split_off(i + 1)).unwrap_or_default();
            used = rest.chars().map(columns).sum();
            out.push(std::mem::replace(&mut line, rest));
        }
        line.push(c);
        used += columns(c);
    }
    out.push(line);
    out
}

pub(crate) fn wide(s: &str) -> usize {
    Span::raw(s).width()
}

/// `text` in lines of at most `width` characters, broken at spaces where
/// there is one.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for line in text.split('\n') {
        let mut rest: Vec<char> = line.replace('\t', "    ").chars().collect();
        while rest.len() > width {
            let (end, next) = match rest[..=width].iter().rposition(|c| *c == ' ') {
                Some(i) if i > 0 => (i, i + 1),
                _ => (width, width),
            };
            out.push(rest[..end].iter().collect());
            rest.drain(..next);
        }
        out.push(rest.into_iter().collect());
    }
    out
}

/// The title of a chat made from a typed message: its first line that is not
/// blank, at most 60 characters.
pub fn title_of(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("untitled");
    if line.chars().count() <= 60 {
        return line.to_string();
    }
    let cut: String = line.chars().take(59).collect();
    format!("{}…", cut.trim_end())
}

/// `text` on one line of at most `width` columns, cut with `…`.
pub(crate) fn truncate(text: &str, width: usize) -> String {
    let (mut out, mut used) = (String::new(), 0);
    for (i, word) in text.split_whitespace().enumerate() {
        for c in (i > 0).then_some(' ').into_iter().chain(word.chars()) {
            used += Span::raw(c.to_string()).width();
            if used > width {
                while Span::raw(out.as_str()).width() + 1 > width && out.pop().is_some() {}
                return if width == 0 {
                    out
                } else {
                    format!("{}…", out.trim_end())
                };
            }
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_at_spaces() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("abcdefgh\nx", 3), ["abc", "def", "gh", "x"]);
        assert_eq!(wrap("", 3), [""]);
    }

    #[test]
    fn titles_are_the_first_line_cut() {
        assert_eq!(title_of("\n  Fix the build  \nmore"), "Fix the build");
        assert_eq!(title_of(&"a".repeat(80)).chars().count(), 60);
    }
}
