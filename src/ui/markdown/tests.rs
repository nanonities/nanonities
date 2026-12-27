use super::lines;
use ratatui::style::{Color, Modifier};
use ratatui::text::Line;

fn plain(text: &str, width: usize) -> Vec<String> {
    lines(text, width).iter().map(Line::to_string).collect()
}

/// The colour and the modifiers of the span that holds `part`.
fn look(text: &str, part: &str) -> (Option<Color>, Modifier) {
    let all = lines(text, 80);
    let span = all
        .iter()
        .flat_map(|l| &l.spans)
        .find(|s| s.content.contains(part))
        .unwrap_or_else(|| panic!("no {part:?} in {all:?}"));
    (span.style.fg, span.style.add_modifier)
}

const ALL: &str = "# Títle 日本語\n\nSome **bold**, *it*, ~~gone~~ and `code` 👩‍👩‍👧 ❤️ words.\nNext [link](https://a.b/c) <name>\n\n\
    1. one\n2. two 日本語日本語\n   - in\n     - [x] deeper\n       > quote\n\n```rust\nfn main() { let long = 日本語; }\n\n\tx\n```\n\n\
    | a | b | c |\n|---|:-:|--:|\n| 1 | 日本語 text | `x` |\n| [l](http://x.y) | two words | 3 |\n\n---\n\n<div>\n  raw\n</div>\n\n    old code\n";

#[test]
fn styles_words_and_hides_the_marks() {
    let t = "a **bold** *it* ~~gone~~ `co*d*e`";
    assert_eq!(plain(t, 80), ["a bold it gone co*d*e"]);
    assert_eq!(look(t, "bold").1, Modifier::BOLD);
    assert_eq!(look(t, "it").1, Modifier::ITALIC);
    assert_eq!(look(t, "gone").1, Modifier::CROSSED_OUT);
    assert_eq!(look(t, "co*d*e").0, Some(Color::Green));
    assert_eq!(look("***both***", "both").1, Modifier::BOLD | Modifier::ITALIC);
    assert_eq!(plain("copy ~/a:~/b", 80), ["copy ~/a:~/b"]);
}

#[test]
fn headings_have_no_marks() {
    assert_eq!(plain("## Two\ntext", 80), ["Two", "text"]);
    assert_eq!(look("## Two", "Two"), (Some(Color::Cyan), Modifier::BOLD));
}

#[test]
fn lists_indent_what_wraps() {
    assert_eq!(
        plain("- one two three\n- b\n  - c d e f g h\n    more", 9),
        ["• one two", "  three", "• b", "  • c d e", "    f g h", "    more"]
    );
    assert_eq!(plain("9. a\n10. bb cc", 6), ["9. a", "10.bb", "   cc"]);
    assert_eq!(
        plain("- [x] done\n- [ ] to do\n1. [x] n", 80),
        ["[x] done", "[ ] to do", "1. [x] n"]
    );
    assert_eq!(plain("- a\n\n- b\n\n  c", 80), ["• a", "", "• b", "", "  c"]);
    assert_eq!(plain("- a\n-\n- c", 80), ["• a", "•", "• c"]);
}

#[test]
fn numbers_stay_as_typed() {
    assert_eq!(plain("3. a\n5. b", 80), ["3. a", "5. b"]);
    assert_eq!(plain("1. a\n1. b", 80), ["1. a", "2. b"]);
    assert_eq!(plain("1) a\n2) b", 80), ["1) a", "2) b"]);
}

#[test]
fn code_blocks_are_indented_and_lose_nothing() {
    let t = "x:\n```sh\nif a\n\n    b **c**\n```\ny";
    assert_eq!(plain(t, 80), ["x:", "  if a", "", "      b **c**", "y"]);
    assert_eq!(look(t, "if a").0, Some(Color::Green));
    let code = "let  a = 日本語日本語 + abcdefghijklmnopqrstuvwxyz;";
    let cut = plain(&format!("```\n{code}\n```"), 12);
    assert!(cut.len() > 3);
    assert_eq!(cut.iter().map(|l| &l[2..]).collect::<String>(), code);
}

#[test]
fn tables_line_up() {
    assert_eq!(
        plain("| a | b |\n|---|--:|\n| 日本 | 1 |\n| x | 200 |", 80),
        ["a    │   b", "─────┼────", "日本 │   1", "x    │ 200"]
    );
    assert_eq!(look("| head | b |\n|---|---|\n| x | y |", "head").1, Modifier::BOLD);
}

#[test]
fn wide_tables_wrap_their_cells() {
    let t = "| id | what |\n|---|---|\n| 1 | some long words here |\n| 2 | b |";
    assert_eq!(
        plain(t, 16),
        [
            "id │ what",
            "───┼────────────",
            "1  │ some long",
            "   │ words here",
            "2  │ b"
        ]
    );
    assert_eq!(
        plain(t, 7),
        [
            "id",
            "what",
            "───────",
            "1",
            "some",
            "long",
            "words",
            "here",
            "───────",
            "2",
            "b"
        ]
    );
}

#[test]
fn cells_past_the_head_stay() {
    let t = "| a | b |\n|---|---|\n| 1 | x | y |";
    assert_eq!(plain(t, 80)[2], "1 │ x | y");
}

#[test]
fn quotes_and_rules() {
    assert_eq!(
        plain("> one two\n>\n> three\n\nout", 6),
        ["│ one", "│ two", "│", "│ thre", "│ e", "", "out"]
    );
    assert_eq!(look("> a", "│").0, Some(Color::DarkGray));
    assert_eq!(plain("a\n\n---\n\nb", 5), ["a", "", "─────", "", "b"]);
}

#[test]
fn links_show_their_address_once() {
    let t = "see [docs](https://a.b)";
    assert_eq!(plain(t, 80), ["see docs https://a.b"]);
    assert_eq!(look(t, "docs").1, Modifier::UNDERLINED);
    assert_eq!(look(t, "https").0, Some(Color::DarkGray));
    assert_eq!(
        plain("<https://a.b> [https://a.b](https://a.b)", 80),
        ["https://a.b https://a.b"]
    );
    assert_eq!(plain("![](pic.png) <me@a.b>", 80), ["pic.png me@a.b"]);
}

#[test]
fn what_was_typed_does_not_vanish() {
    assert_eq!(plain("one\ntwo  \nthree", 80), ["one", "two", "three"]);
    assert_eq!(
        plain("run `n8s` <name> now\n\n<id>\n\n<!-- c -->", 80),
        ["run n8s <name> now", "", "<id>", "", "<!-- c -->"]
    );
    assert_eq!(plain("[273]: done\n[b]: c", 80), ["[273]: done", "[b]: c"]);
    assert_eq!(plain("a [b]\n\n[b]: http://c", 80), ["a b http://c"]);
}

#[test]
fn a_reply_still_being_written() {
    assert_eq!(plain("a **bo", 80), ["a **bo"]);
    assert_eq!(plain("```rust\nlet a", 80), ["  let a"]);
    assert_eq!(look("```rust\nlet a", "let a").0, Some(Color::Green));
    // Not a heading: a list is about to come.
    assert_eq!(plain("Items:\n-", 80), ["Items:", "-"]);
    assert_eq!(look("Items:\n-", "Items").0, None);
}

#[test]
fn no_line_is_wider_than_the_pane() {
    for width in 0..60 {
        for (end, _) in ALL.char_indices().chain([(ALL.len(), ' ')]) {
            for l in lines(&ALL[..end], width) {
                assert!(l.width() <= width, "{width}: {l:?}");
            }
        }
    }
}
