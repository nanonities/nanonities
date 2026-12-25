//! The read guard. Before a tool runs, a large file read or a command that
//! would dump a lot of text is refused, and the model is told to read a small
//! part. The sizes are a starting value, not a measurement.
//!
//! One rule, both harnesses. Claude calls it from [`crate::app::relay::before_tool`];
//! pi calls `n8s read-guard` on `tool_call`, before the text exists.
//!
//! A command whose output size is not known before it runs (`rg`, `git log`,
//! `cargo test`) is not refused. An image has no line range that helps, so a
//! read of one is not a text read.

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

/// Lines a read or a `head`/`tail` may ask for. A starting value, not a measurement.
pub const LINE_CAP: u64 = 200;
/// Bytes a file may hold and still be read whole. A starting value, not a measurement.
pub const BYTE_CAP: u64 = 16_000;

const PRINTS_FILE: &[&str] = &[
    "cat", "bat", "less", "more", "nl", "tac", "hexdump", "xxd", "od", "strings", "base64",
];

/// None when the call may run. Some when it would store too much, telling the
/// model to read a small part. `cwd` is used when the call names none.
pub fn refuse(call: &Value, cwd: &Path) -> Option<String> {
    let name = call["tool_name"].as_str()?.to_ascii_lowercase();
    let cwd = call["cwd"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| cwd.to_path_buf());
    let input = &call["tool_input"];
    let large = match name.as_str() {
        "read" => read_is_large(input, &cwd),
        "bash" => input["command"].as_str().is_some_and(|c| command_dumps(c, &cwd)),
        _ => false,
    };
    large.then(reason)
}

fn reason() -> String {
    format!(
        "[n8s] This would store too much text: read a small part instead, at most {LINE_CAP} lines \
         (offset and limit on a read, or `head`/`tail -n {LINE_CAP}`). A file under {BYTE_CAP} bytes may be read whole."
    )
}

fn read_is_large(input: &Value, cwd: &Path) -> bool {
    if num(input.get("limit")).is_some_and(|n| n > 0 && n <= LINE_CAP) {
        return false;
    }
    let Some(path) = input
        .get("file_path")
        .or_else(|| input.get("path"))
        .and_then(|v| v.as_str())
    else {
        return false;
    };
    let path = resolve(cwd, path);
    if is_image(&path) {
        return false;
    }
    fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() > BYTE_CAP)
}

fn is_image(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico")
    )
}

fn num(v: Option<&Value>) -> Option<u64> {
    let v = v?;
    v.as_u64().or_else(|| v.as_i64().filter(|n| *n > 0).map(|n| n as u64))
}

fn command_dumps(text: &str, cwd: &Path) -> bool {
    if has_heredoc(text) {
        return false;
    }
    let mut cwd = cwd.to_path_buf();
    for statement in split_by(text, statement_sep) {
        if let Some(next) = cd_to(&statement, &cwd) {
            cwd = next;
            continue;
        }
        if stdout_to_file(&statement) {
            continue;
        }
        let stages: Vec<Vec<String>> = split_by(&statement, pipe_sep).into_iter().map(|s| words(&s)).collect();
        if pipeline_dumps(&stages, &cwd) {
            return true;
        }
    }
    false
}

fn pipeline_dumps(stages: &[Vec<String>], cwd: &Path) -> bool {
    let mut dumping = false;
    for stage in stages {
        if stage.is_empty() {
            continue;
        }
        if stage_dumps(stage, cwd) {
            dumping = true;
        } else if dumping && stage_limits(stage) {
            dumping = false;
        }
    }
    dumping
}

fn stage_dumps(words: &[String], cwd: &Path) -> bool {
    let words = skip_assignments(words);
    let Some(prog) = words.first().map(|w| program(w)) else {
        return false;
    };
    match prog {
        "yes" => true,
        "head" | "tail" => head_dumps(words, cwd),
        "sed" => sed_dumps(words, cwd),
        p if PRINTS_FILE.contains(&p) => file_args(words).iter().any(|f| file_is_large(f, cwd)),
        _ => false,
    }
}

fn stage_limits(words: &[String]) -> bool {
    let words = skip_assignments(words);
    let Some(prog) = words.first().map(|w| program(w)) else {
        return false;
    };
    match prog {
        "head" | "tail" => bound_is_small(&parse_head(words).0),
        "wc" => true,
        "grep" | "egrep" | "fgrep" | "rg" => words
            .iter()
            .any(|w| w == "-c" || w == "--count" || w == "--count-matches"),
        _ => false,
    }
}

fn file_is_large(path: &str, cwd: &Path) -> bool {
    let path = resolve(cwd, path);
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > BYTE_CAP)
}

fn file_args(words: &[String]) -> Vec<&str> {
    let mut out = Vec::new();
    let mut flags = true;
    for w in words.iter().skip(1) {
        if flags && w == "--" {
            flags = false;
            continue;
        }
        if flags && w.starts_with('-') && w != "-" {
            continue;
        }
        if w == "-" {
            continue;
        }
        out.push(w.as_str());
    }
    out
}

enum Bound {
    Lines(u64),
    Bytes(u64),
    From,
    Default,
}

fn bound_is_small(b: &Bound) -> bool {
    match b {
        Bound::Default => true,
        Bound::Lines(n) => *n <= LINE_CAP,
        Bound::Bytes(n) => *n <= BYTE_CAP,
        Bound::From => false,
    }
}

fn head_dumps(words: &[String], cwd: &Path) -> bool {
    let (bound, files) = parse_head(words);
    let stdin_or_large = files.is_empty() || files.iter().any(|f| file_is_large(f, cwd));
    match bound {
        Bound::Default => false,
        Bound::Lines(n) => n > LINE_CAP && stdin_or_large,
        Bound::Bytes(n) => n > BYTE_CAP && stdin_or_large,
        Bound::From => stdin_or_large,
    }
}

fn parse_head(words: &[String]) -> (Bound, Vec<String>) {
    let mut bound = Bound::Default;
    let mut files = Vec::new();
    let mut i = 1;
    let mut flags = true;
    while i < words.len() {
        let w = &words[i];
        if flags && w == "--" {
            flags = false;
            i += 1;
            continue;
        }
        if flags && w.starts_with('-') && w != "-" {
            if let Some((b, extra)) = head_bound(w, words.get(i + 1).map(String::as_str)) {
                bound = b;
                i += 1 + extra;
                continue;
            }
            i += 1;
            continue;
        }
        files.push(w.clone());
        i += 1;
    }
    (bound, files)
}

fn head_bound(flag: &str, next: Option<&str>) -> Option<(Bound, usize)> {
    if let Some(v) = flag.strip_prefix("--lines=") {
        return Some((parse_line_bound(v)?, 0));
    }
    if let Some(v) = flag.strip_prefix("--bytes=") {
        return Some((parse_byte_bound(v)?, 0));
    }
    if flag == "-n" || flag == "--lines" {
        return Some((parse_line_bound(next?)?, 1));
    }
    if flag == "-c" || flag == "--bytes" {
        return Some((parse_byte_bound(next?)?, 1));
    }
    if let Some(v) = flag.strip_prefix("-n").filter(|v| !v.is_empty()) {
        return Some((parse_line_bound(v)?, 0));
    }
    if let Some(v) = flag.strip_prefix("-c")
        && v.starts_with(|c: char| c.is_ascii_digit() || c == '+')
    {
        return Some((parse_byte_bound(v)?, 0));
    }
    if let Some(v) = flag.strip_prefix('-')
        && v.starts_with(|c: char| c.is_ascii_digit() || c == '+')
    {
        return Some((parse_line_bound(v)?, 0));
    }
    None
}

fn parse_line_bound(v: &str) -> Option<Bound> {
    match v.strip_prefix('+') {
        Some(n) => {
            n.parse::<u64>().ok()?;
            Some(Bound::From)
        }
        None => Some(Bound::Lines(v.parse().ok()?)),
    }
}

fn parse_byte_bound(v: &str) -> Option<Bound> {
    Some(Bound::Bytes(v.strip_prefix('+').unwrap_or(v).parse().ok()?))
}

fn sed_dumps(words: &[String], cwd: &Path) -> bool {
    let mut quiet = false;
    let mut in_place = false;
    let mut saw_script = false;
    let mut scripts = Vec::new();
    let mut files = Vec::new();
    let mut i = 1;
    let mut flags = true;
    while i < words.len() {
        let w = &words[i];
        if flags && w == "--" {
            flags = false;
            i += 1;
            continue;
        }
        if flags && w.starts_with('-') && w != "-" {
            if w == "-n" || w == "--quiet" || w == "--silent" {
                quiet = true;
            } else if w == "-i" || w.starts_with("-i") || w == "--in-place" || w.starts_with("--in-place") {
                in_place = true;
            } else if w == "-e" || w == "--expression" {
                saw_script = true;
                if let Some(s) = words.get(i + 1) {
                    scripts.push(s.clone());
                    i += 1;
                }
            } else if let Some(s) = w.strip_prefix("--expression=") {
                saw_script = true;
                scripts.push(s.to_string());
            } else if let Some(s) = w.strip_prefix("-e").filter(|s| !s.is_empty()) {
                saw_script = true;
                scripts.push(s.to_string());
            } else if w == "-f" || w == "--file" || w.starts_with("-f") {
                saw_script = true;
                scripts.push(String::new());
                if w == "-f" || w == "--file" {
                    i += 1;
                }
            }
            i += 1;
            continue;
        }
        if !saw_script && scripts.is_empty() {
            scripts.push(w.clone());
        } else {
            files.push(w.clone());
        }
        i += 1;
    }
    if in_place {
        return false;
    }
    let large = files.iter().any(|f| file_is_large(f, cwd));
    match script_lines(&scripts) {
        Some(n) if n > LINE_CAP => true,
        Some(_) if quiet => false,
        _ => large,
    }
}

/// Lines a quiet `sed` script would print, when every part is a fixed range.
fn script_lines(scripts: &[String]) -> Option<u64> {
    if scripts.is_empty() {
        return None;
    }
    let mut lines = 0u64;
    for script in scripts {
        if script.is_empty() {
            return None;
        }
        for part in script.split(';') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            lines = lines.saturating_add(range_lines(part)?);
        }
    }
    Some(lines)
}

fn range_lines(part: &str) -> Option<u64> {
    let part = part.strip_suffix('p')?.trim();
    let (start, end) = part
        .split_once(',')
        .map(|(a, b)| (a.trim(), Some(b.trim())))
        .unwrap_or((part, None));
    let _start: u64 = start.parse().ok()?;
    match end {
        None => Some(1),
        Some(end) => match end.strip_prefix('+') {
            Some(rel) => Some(rel.parse::<u64>().ok()?.saturating_add(1)),
            None => {
                let end: u64 = end.parse().ok()?;
                Some(end.saturating_sub(_start).saturating_add(1))
            }
        },
    }
}

fn skip_assignments(words: &[String]) -> &[String] {
    let n = words.iter().position(|w| !is_assignment(w)).unwrap_or(words.len());
    &words[n..]
}

fn is_assignment(w: &str) -> bool {
    let Some((name, _)) = w.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn program(word: &str) -> &str {
    word.rsplit(['/', '\\']).next().unwrap_or(word)
}

fn cd_to(statement: &str, cwd: &Path) -> Option<PathBuf> {
    if statement.contains('|') {
        return None;
    }
    let w = words(statement);
    if w.first().map(String::as_str) != Some("cd") {
        return None;
    }
    match w.len() {
        1 => std::env::var_os("HOME").map(PathBuf::from),
        2 => Some(resolve(cwd, &w[1])),
        _ => None,
    }
}

fn resolve(cwd: &Path, raw: &str) -> PathBuf {
    let raw = raw.strip_prefix('@').unwrap_or(raw);
    if raw == "~" {
        return std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(raw));
    }
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

fn stdout_to_file(statement: &str) -> bool {
    let c: Vec<char> = statement.chars().collect();
    let mut i = 0;
    let mut quote = None;
    while i < c.len() {
        if let Some(q) = quote {
            if c[i] == '\\' && q == '"' {
                i += 2;
                continue;
            }
            if c[i] == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match c[i] {
            '\\' => i += 2,
            '\'' | '"' => {
                quote = Some(c[i]);
                i += 1;
            }
            '>' => {
                let fd = fd_before(&c, i);
                let dup = c.get(i + 1) == Some(&'&') && c.get(i + 2).is_some_and(|d| d.is_ascii_digit());
                if !dup && fd != Some(2) {
                    return true;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    false
}

fn fd_before(c: &[char], i: usize) -> Option<u32> {
    let mut j = i;
    while j > 0 && c[j - 1].is_ascii_digit() {
        j -= 1;
    }
    if j == i || j > 0 && (c[j - 1].is_ascii_alphanumeric() || c[j - 1] == '_') {
        return None;
    }
    c[j..i].iter().collect::<String>().parse().ok()
}

fn has_heredoc(text: &str) -> bool {
    let c: Vec<char> = text.chars().collect();
    let mut i = 0;
    let mut quote = None;
    while i < c.len() {
        if let Some(q) = quote {
            if c[i] == '\\' && q == '"' {
                i += 2;
                continue;
            }
            if c[i] == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match c[i] {
            '\\' => i += 2,
            '\'' | '"' => {
                quote = Some(c[i]);
                i += 1;
            }
            '<' if c.get(i + 1) == Some(&'<') => return true,
            _ => i += 1,
        }
    }
    false
}

fn statement_sep(c: &[char], i: usize) -> usize {
    match (c.get(i), c.get(i + 1)) {
        (Some('\n' | ';'), _) => 1,
        (Some('&'), Some('&')) | (Some('|'), Some('|')) => 2,
        (Some('&'), _) => 1,
        _ => 0,
    }
}

fn pipe_sep(c: &[char], i: usize) -> usize {
    match (c.get(i), c.get(i + 1)) {
        (Some('|'), Some('|')) => 0,
        (Some('|'), _) => 1,
        _ => 0,
    }
}

fn split_by(text: &str, sep: fn(&[char], usize) -> usize) -> Vec<String> {
    let c: Vec<char> = text.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut start = 0;
    let mut i = 0;
    let mut quote = None;
    while i < c.len() {
        if let Some(q) = quote {
            if c[i] == '\\' && q == '"' {
                i += 2;
                continue;
            }
            if c[i] == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match c[i] {
            '\\' => {
                i += 2;
                continue;
            }
            '\'' | '"' => {
                quote = Some(c[i]);
                i += 1;
                continue;
            }
            _ => {}
        }
        let n = sep(&c, i);
        if n > 0 {
            out.push(c[start..i].iter().collect());
            i += n;
            start = i;
            continue;
        }
        i += 1;
    }
    out.push(c[start..].iter().collect());
    out.into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn words(text: &str) -> Vec<String> {
    let c: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut i = 0;
    let mut quote = None;
    while i < c.len() {
        if let Some(q) = quote {
            if c[i] == q {
                quote = None;
            } else if q == '"' && c[i] == '\\' && i + 1 < c.len() {
                cur.push(c[i + 1]);
                i += 1;
            } else {
                cur.push(c[i]);
            }
            i += 1;
            continue;
        }
        match c[i] {
            '\\' if i + 1 < c.len() => {
                cur.push(c[i + 1]);
                i += 2;
            }
            '\'' | '"' => {
                quote = Some(c[i]);
                i += 1;
            }
            ch if ch.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                i += 1;
            }
            ch => {
                cur.push(ch);
                i += 1;
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn file(dir: &Path, name: &str, bytes: usize) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, "x".repeat(bytes)).unwrap();
        path
    }

    fn read_call(path: &Path, limit: Option<u64>) -> Value {
        let mut input = json!({ "file_path": path });
        if let Some(n) = limit {
            input["limit"] = json!(n);
        }
        json!({ "tool_name": "Read", "tool_input": input })
    }

    fn bash(command: &str) -> Value {
        json!({ "tool_name": "Bash", "tool_input": { "command": command } })
    }

    fn says_small_part(v: &Value, cwd: &Path) -> bool {
        refuse(v, cwd).is_some_and(|s| s.contains("read a small part"))
    }

    #[test]
    fn a_large_read_is_refused_and_a_small_one_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let big = file(dir.path(), "big", BYTE_CAP as usize + 1);
        let small = file(dir.path(), "small", 20);
        let cwd = Path::new("/");
        assert!(says_small_part(&read_call(&big, None), cwd));
        assert!(says_small_part(&read_call(&big, Some(LINE_CAP + 1)), cwd));
        assert_eq!(refuse(&read_call(&big, Some(LINE_CAP)), cwd), None);
        assert_eq!(refuse(&read_call(&small, None), cwd), None);
        assert_eq!(refuse(&read_call(&dir.path().join("missing"), None), cwd), None);
        let pi = json!({ "tool_name": "read", "tool_input": { "path": big, "offset": 1, "limit": LINE_CAP } });
        assert_eq!(refuse(&pi, cwd), None, "a small part of a large file");
        let shot = file(dir.path(), "shot.png", BYTE_CAP as usize + 1);
        assert_eq!(
            refuse(&read_call(&shot, None), cwd),
            None,
            "an image is not a text read"
        );
    }

    #[test]
    fn a_dumping_command_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let big = file(dir.path(), "big", BYTE_CAP as usize + 1);
        let small = file(dir.path(), "small", 20);
        let cwd = dir.path();
        let dump = |c: &str| says_small_part(&bash(c), cwd);
        let ok = |c: &str| refuse(&bash(c), cwd).is_none();
        assert!(dump(&format!("cat {}", big.display())));
        assert!(
            dump(&format!("cat {}", big.file_name().unwrap().to_str().unwrap())),
            "relative to cwd"
        );
        assert!(dump(&format!("head -n {} {}", LINE_CAP + 1, big.display())));
        assert!(dump(&format!("sed -n '1,{}p' {}", LINE_CAP + 1, big.display())));
        assert!(dump("yes"));
        assert!(ok(&format!("cat {}", small.display())));
        assert!(ok(&format!("head -n {LINE_CAP} {}", big.display())));
        assert!(ok(&format!("head {}", big.display())), "the default is ten lines");
        assert!(ok(&format!("cat {} | head -n {LINE_CAP}", big.display())));
        assert!(ok(&format!("cat {} | wc -l", big.display())));
        assert!(ok(&format!("sed -n '1,{LINE_CAP}p' {}", big.display())));
        assert!(ok("yes | head -n 5"));
        assert!(ok(&format!(
            "cat {} > {}",
            big.display(),
            dir.path().join("out").display()
        )));
        assert!(
            dump(&format!("cat {} 2>&1", big.display())),
            "stderr joined still stores the text"
        );
        assert!(
            ok(&format!("rg pattern {}", big.display())),
            "a search is not sized before it runs"
        );
        assert!(ok("cargo test"));
        assert!(ok(&format!("cd {} && cat small", dir.path().display())));
        assert!(dump(&format!("cd {} && cat big", dir.path().display())));
    }
}
