//! Reading claude's own screen: whether something is typed in its input.

use crate::domain::harness::Harness;

/// One character of a captured screen, with the styles that matter here.
#[derive(Clone, Copy)]
struct Cell {
    c: char,
    dim: bool,
    inverse: bool,
}

/// Whether the harness shows its input box with nothing typed in it. Both
/// draw it between two rules, the last ones on the screen; a menu, a
/// permission prompt or a longer text does not look so.
///
/// Checked with claude 2.1.357 and pi 1.11.0.
pub(crate) fn input_empty(harness: Harness, screen: &str) -> bool {
    let lines = cells(screen);
    let rules: Vec<usize> = (0..lines.len()).filter(|i| is_rule(&lines[*i])).collect();
    let [.., top, bottom] = rules[..] else { return false };
    if bottom - top != 2 {
        return false;
    }
    let mut text = lines[top + 1].iter().filter(|c| !c.c.is_whitespace());
    match harness {
        // Not known how its box looks when it is empty.
        Harness::Codex => false,
        Harness::Pi => text.next().is_none(),
        Harness::Claude => {
            if text.next().is_none_or(|c| c.c != '❯') {
                return false;
            }
            // A suggestion is dim, but for its first letter under the cursor.
            let mut rest = text.clone();
            let under_cursor = rest.next().is_some_and(|c| c.inverse) && rest.clone().next().is_some();
            text.all(|c| c.dim) || (under_cursor && rest.all(|c| c.dim))
        }
    }
}

/// Whether claude's screen has its input box, with or without a draft: it is
/// there at every moment but while a menu, a permission prompt or a question
/// takes its place.
///
/// Checked with claude 2.1.357.
pub fn claude_has_input(screen: &str) -> bool {
    let lines = cells(screen);
    let rules: Vec<usize> = (0..lines.len()).filter(|i| is_rule(&lines[*i])).collect();
    let [.., top, bottom] = rules[..] else { return false };
    // `❯`, or `!` in shell mode.
    lines[top + 1..bottom]
        .first()
        .and_then(|l| l.iter().find(|c| !c.c.is_whitespace()))
        .is_some_and(|c| matches!(c.c, '❯' | '!'))
}

/// `────`, or claude's with the session's name: `──── name ─`.
fn is_rule(line: &[Cell]) -> bool {
    let text: String = line.iter().map(|c| c.c).collect();
    let text = text.trim();
    text.starts_with("────") && text.ends_with('─')
}

/// The text of `capture-pane -e`, whose styles carry over from one line to
/// the next.
fn cells(screen: &str) -> Vec<Vec<Cell>> {
    let mut lines = vec![Vec::new()];
    let (mut dim, mut inverse) = (false, false);
    let mut it = screen.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\n' => lines.push(Vec::new()),
            '\x1b' if it.peek() == Some(&'[') => {
                it.next();
                let mut args = String::new();
                let end = loop {
                    match it.next() {
                        Some(c) if ('@'..='~').contains(&c) => break c,
                        Some(c) => args.push(c),
                        None => break ' ',
                    }
                };
                if end == 'm' {
                    style(&args, &mut dim, &mut inverse);
                }
            }
            // A link: up to its terminator, BEL or ESC \.
            '\x1b' if it.peek() == Some(&']') => {
                while let Some(c) = it.next() {
                    if c == '\x07' || (c == '\x1b' && it.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            '\x1b' => drop(it.next()),
            c => lines.last_mut().expect("a line").push(Cell { c, dim, inverse }),
        }
    }
    lines
}

fn style(args: &str, dim: &mut bool, inverse: &mut bool) {
    let mut a = args.split(';');
    while let Some(n) = a.next() {
        match n {
            "" | "0" => (*dim, *inverse) = (false, false),
            "2" => *dim = true,
            "22" => *dim = false,
            "7" => *inverse = true,
            "27" => *inverse = false,
            // A color's own numbers are not styles.
            "38" | "48" | "58" => {
                let skip = if a.next() == Some("2") { 3 } else { 1 };
                a.by_ref().take(skip).for_each(drop);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claudes_input_is_empty_or_holds_a_draft() {
        // As captured from claude 2.1.357.
        let boxed = |top: &str, input: &str| {
            format!(
                "● hi\n\x1b[38;5;244m──────{top}\n\x1b[39m{input}\n\x1b[38;5;244m────────\n\x1b[39m  \x1b[38;5;248m⏸ manual mode on\x1b[39m\n\n"
            )
        };
        let empty = |input: &str| input_empty(Harness::Claude, &boxed("──", input));
        assert!(empty("❯\u{a0}\x1b[7m \x1b[0m"));
        assert!(empty("❯\u{a0}"), "without the keyboard, no cursor");
        assert!(input_empty(
            Harness::Claude,
            &boxed(" n8s 4: A title ─", "❯\u{a0}\x1b[7m \x1b[0m")
        ));
        assert!(!empty("❯\u{a0}fix it\x1b[7m \x1b[0m"));
        assert!(
            !empty("❯\u{a0}\x1b[7mf\x1b[0mix it"),
            "the cursor on the draft's first letter"
        );
        assert!(!empty("❯\u{a0}\x1b[7mf\x1b[0m"));
        assert!(!empty("❯\u{a0}\x1b[38;5;2mfix\x1b[39m"), "a color is not dim");
        assert!(!empty("❯\u{a0}\x1b[38;2;2;2;2mfix\x1b[39m"));
        assert!(!empty("❯\u{a0}one\n  two\x1b[7m \x1b[0m"));
        assert!(!empty("!\u{a0}\x1b[7m \x1b[0m"), "shell mode");
        // Not captured: a suggestion as dim text.
        assert!(empty("❯\u{a0}\x1b[7mT\x1b[0;2mry it\x1b[0m"));
        assert!(empty("❯\u{a0}\x1b[2mTry it\x1b[0m"));
        assert!(!input_empty(
            Harness::Claude,
            "Do you want to proceed?\n❯ 1. Yes\n  2. No\n"
        ));
    }

    #[test]
    fn claudes_input_gives_way_to_a_question() {
        // As captured from claude 2.1.357.
        let running = "❯ Run it\n  Running · 2s\n✶ Hashing… (4s)\n────────\n❯\u{a0}\n────────\n  ⏸ manual mode on · esc to interrupt\n";
        assert!(claude_has_input(running));
        assert!(claude_has_input(
            &running.replace("❯\u{a0}", "❯\u{a0}a draft\n  of two lines")
        ));
        let permission = "❯ Run it\n────────\n Bash command\n Touch a file\n\n╌╌╌╌╌╌\n touch a\n╌╌╌╌╌╌\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. No\n\n esc to cancel\n";
        assert!(!claude_has_input(permission));
        let question = "● Done.\n────────\n  Ask · Drink\n  Tea or coffee?\n  ❯ 1. Tea\n    2. Coffee\n────────\n  ↑/↓ to navigate · esc to cancel\n";
        assert!(!claude_has_input(question));
        assert!(!claude_has_input(""));
    }

    #[test]
    fn pis_input_is_empty_or_holds_a_draft() {
        // As captured from pi 1.11.0.
        let empty = |input: &str| {
            input_empty(
                Harness::Pi,
                &format!("────\n\nold\n\x1b[38;5;6m──────\n{input}\n\x1b[38;5;6m──────\n\x1b[2m\x1b[39m/proj\x1b[0m\n"),
            )
        };
        assert!(empty("\x1b[7m\x1b[39m \x1b[0m"));
        assert!(!empty("\x1b[39munsent words\x1b[7m \x1b[0m"));
        assert!(!empty("\x1b[39munsent words\n\x1b[7m \x1b[0m"));
        assert!(!input_empty(Harness::Pi, "fake harness\n"));
    }

    #[test]
    fn links_are_not_text() {
        let line = &cells("a\x1b]8;;http://x\x1b\\b\x1b]8;;\x1b\\c")[0];
        assert_eq!(line.iter().map(|c| c.c).collect::<String>(), "abc");
    }
}
