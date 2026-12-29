//! Which permissions n8s answers itself: under a chat's auto-yes, or by a
//! kind of command approved for the whole project.
//!
//! It reads the text of a command as a shell would split it, no more. That
//! catches accidents; it is not a security barrier. Two readings, one for
//! each question:
//!
//! - [`kinds`]: may this be approved for good? Only what is understood
//!   whole. A substitution, a variable, a redirection to a file, a block or
//!   a program that runs another one: no.
//! - [`always_asked`]: must the user see it whatever was approved? Here a
//!   doubt is a yes, also for what is not understood.

use crate::harness::driver::Ask;
use crate::store::Store;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

/// The project's lasting approvals, under `.nanonities/`.
const FILE: &str = "approvals.toml";
/// Never asked: it only offers to move the user's line, and they can refuse.
pub const SHIFT: &str = "n8s shift";

const HEAD: &str = "# Kinds of command every chat may run without asking (alt+g).\n# `n8s approvals` lists them, `n8s approvals remove <kind>` takes one out.\n";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    #[serde(default)]
    commands: BTreeSet<String>,
}

/// The lasting approvals as last read.
#[derive(Debug)]
pub struct Approvals {
    root: PathBuf,
    path: PathBuf,
    /// The file as read: a new one each time, so its inode tells two changes
    /// at the same moment apart.
    stamp: Option<(u64, u64, Option<SystemTime>)>,
    commands: BTreeSet<String>,
}

fn read(path: &Path) -> Result<Stored> {
    match fs::read_to_string(path) {
        Ok(t) => toml::from_str(&t).with_context(|| format!("parsing {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Stored::default()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// The kinds approved in this project.
pub fn list(store: &Store) -> Result<BTreeSet<String>> {
    Ok(read(&store.dir().join(FILE))?.commands)
}

/// Changes the file, one process at a time.
fn change(store: &Store, with: impl FnOnce(&mut BTreeSet<String>) -> Result<()>) -> Result<()> {
    let lock = fs::File::create(store.dir().join("approvals.lock"))?;
    lock.lock()?;
    let path = store.dir().join(FILE);
    // One that cannot be read is not written over.
    let mut s = read(&path)?;
    with(&mut s.commands)?;
    let tmp = path.with_extension("toml.new");
    fs::write(&tmp, format!("{HEAD}{}", toml::to_string_pretty(&s)?))
        .with_context(|| format!("writing {}", tmp.display()))?;
    Ok(fs::rename(&tmp, &path)?)
}

pub fn add(store: &Store, kinds: &[String]) -> Result<()> {
    change(store, |all| {
        all.extend(kinds.iter().cloned());
        Ok(())
    })
}

/// Takes a kind out, as it is listed, with or without its `…`.
pub fn remove(store: &Store, kind: &str) -> Result<()> {
    let kind = kind.trim().trim_end_matches('…').trim_end();
    change(store, |all| {
        if all.remove(kind) {
            Ok(())
        } else {
            bail!("no approval `{kind}`")
        }
    })
}

impl Approvals {
    pub fn new(store: &Store) -> Approvals {
        let mut a = Approvals {
            root: store.root.clone(),
            path: store.dir().join(FILE),
            stamp: None,
            commands: BTreeSet::new(),
        };
        a.refresh();
        a
    }

    /// Reads the file again if it changed; whether it did. One that cannot
    /// be read approves nothing.
    pub fn refresh(&mut self) -> bool {
        let stamp = fs::metadata(&self.path)
            .ok()
            .map(|m| (m.ino(), m.len(), m.modified().ok()));
        if stamp == self.stamp {
            return false;
        }
        self.stamp = stamp;
        self.commands = read(&self.path).unwrap_or_default().commands;
        true
    }

    /// Says on the ask what the user can be offered for it.
    pub fn mark(&self, ask: &mut Ask) {
        if !ask.questions.is_empty() || ask.personal {
            return;
        }
        ask.always_asked = match &ask.command {
            Some(c) => always_asked(c, &self.root),
            // Not a command as far as is known; its text may tell of one.
            None if ask.wants.is_empty() => loose(&format!("{}\n{}", ask.title, ask.detail)),
            None => None,
        };
        if ask.always_asked.is_none() && ask.lasting {
            match ask.command.as_deref().map(kinds) {
                Some(Ok(kinds)) => {
                    ask.new_kinds = kinds.iter().filter(|k| !self.commands.contains(*k)).cloned().collect();
                    ask.kinds = kinds;
                }
                Some(Err(why)) => ask.no_kind = Some(why),
                None => {}
            }
        }
    }

    /// Whether a marked ask is answered with a yes, without the user.
    pub fn allows(&self, ask: &Ask, auto: bool) -> bool {
        if !ask.questions.is_empty() || ask.personal || ask.always_asked.is_some() {
            return false;
        }
        auto || ask.command.as_deref().is_some_and(|c| c.trim() == SHIFT)
            || (!ask.kinds.is_empty() && ask.kinds.iter().all(|k| self.commands.contains(k)))
    }
}

/// One word of a command, without its quotes.
#[derive(Debug, Clone, Default, PartialEq)]
struct Word {
    text: String,
    /// What it becomes is not known here: a variable, a substitution, a
    /// brace, `~`.
    dynamic: bool,
    /// It has a pattern: `*`, `?`, `[`.
    glob: bool,
    /// The variables in it. They alone make it dynamic, unless `opaque`.
    refs: Vec<Ref>,
    opaque: bool,
}

/// `$name` in a word, before the byte `at` of its text.
#[derive(Debug, Clone, PartialEq)]
struct Ref {
    at: usize,
    name: String,
    quoted: bool,
}

impl Word {
    fn unknown(&mut self) {
        self.dynamic = true;
        self.opaque = true;
    }

    fn is(&self, one_of: &[&str]) -> bool {
        !self.dynamic && one_of.contains(&self.text.as_str())
    }
}

/// What ends a part.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Op {
    #[default]
    Semi,
    And,
    Or,
    Pipe,
    Amp,
    Open,
    Close,
}

/// The text of a heredoc.
#[derive(Debug)]
struct Body {
    text: String,
    /// Its variables and substitutions are left alone.
    quoted: bool,
}

#[derive(Debug, Default)]
struct Part {
    words: Vec<Word>,
    end: Op,
    /// The substitutions in its words and heredocs.
    inner: Vec<Parsed>,
    bodies: Vec<Body>,
}

/// A command split at `;`, `&&`, `|` and the like.
#[derive(Debug, Default)]
struct Parsed {
    parts: Vec<Part>,
    /// The first piece that is more than words and what joins the parts,
    /// and what it is.
    odd: Option<(String, &'static str)>,
}

impl Parsed {
    /// Each part, and those inside its substitutions.
    fn all(&self) -> Vec<&Part> {
        self.parts
            .iter()
            .flat_map(|p| std::iter::once(p).chain(p.inner.iter().flat_map(Parsed::all)))
            .collect()
    }
}

/// How deep substitutions are followed.
const DEEP: usize = 8;

/// None for what is not understood: an open quote, `<<<`.
fn parse(text: &str) -> Option<Parsed> {
    parse_at(text, 0)
}

fn parse_at(text: &str, depth: usize) -> Option<Parsed> {
    if depth > DEEP {
        return None;
    }
    let c: Vec<char> = text.chars().collect();
    let mut p = Parsed::default();
    let mut part = Part::default();
    let mut word: Option<Word> = None;
    let mut inner: Vec<String> = Vec::new();
    // Heredocs opened on this line, and the part each one belongs to.
    let mut open: Vec<(usize, Heredoc)> = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let from = i;
        let next = c.get(i + 1).copied();
        let mut odd = None;
        let mut expands = false;
        match c[i] {
            ' ' | '\t' => part.words.extend(word.take()),
            '\n' | ';' | '&' | '|' | '(' | ')' if !(c[i] == '&' && next == Some('>')) => {
                part.words.extend(word.take());
                part.end = match (c[i], next) {
                    ('&', Some('&')) => Op::And,
                    ('|', Some('|')) => Op::Or,
                    ('&', _) => Op::Amp,
                    ('|', _) => Op::Pipe,
                    ('(', _) => Op::Open,
                    (')', _) => Op::Close,
                    _ => Op::Semi,
                };
                i += usize::from(matches!(part.end, Op::And | Op::Or) || (c[i], next) == ('|', Some('&')));
                if matches!(part.end, Op::Open | Op::Close) {
                    odd = Some("a group");
                }
                let at = p.parts.len();
                // After `a |` the line goes on below.
                let goes_on = c[from] == '\n'
                    && part.words.is_empty()
                    && !open.iter().any(|(n, _)| *n == at)
                    && p.parts
                        .last()
                        .is_some_and(|l| matches!(l.end, Op::Pipe | Op::And | Op::Or));
                if !goes_on {
                    p.parts.push(close(&mut part, &mut inner, depth)?);
                }
                if c[from] == '\n' {
                    for (n, h) in open.drain(..) {
                        let (text, past) = h.body(&c, i + 1)?;
                        i = past - 1;
                        if !h.quoted {
                            let mut runs = Vec::new();
                            expansions(&text, &mut runs)?;
                            for r in runs {
                                p.parts[n].inner.push(parse_at(&r, depth + 1)?);
                            }
                        }
                        p.parts[n].bodies.push(Body { text, quoted: h.quoted });
                    }
                }
            }
            '#' if word.is_none() => {
                while c.get(i + 1).is_some_and(|c| *c != '\n') {
                    i += 1;
                }
            }
            '\\' => match next {
                Some('\n') => i += 1,
                Some(n) => {
                    word.get_or_insert_default().text.push(n);
                    i += 1;
                }
                None => return None,
            },
            '\'' => {
                let end = i + 1 + c[i + 1..].iter().position(|c| *c == '\'')?;
                word.get_or_insert_default().text.extend(&c[i + 1..end]);
                i = end;
            }
            '"' => {
                let w = word.get_or_insert_default();
                i += 1;
                loop {
                    match *c.get(i)? {
                        '"' => break,
                        '\\' if c.get(i + 1).is_some_and(|n| matches!(n, '"' | '\\' | '$' | '`')) => {
                            i += 1;
                            w.text.push(c[i]);
                        }
                        '\\' if c.get(i + 1) == Some(&'\n') => i += 1,
                        '$' | '`' => {
                            let known = (w.refs.len(), inner.len(), w.opaque);
                            i = expansion(&c, i, true, w, &mut inner)?;
                            expands |= known != (w.refs.len(), inner.len(), w.opaque);
                        }
                        x => w.text.push(x),
                    }
                    i += 1;
                }
            }
            '$' | '`' => {
                let w = word.get_or_insert_default();
                let known = (w.refs.len(), inner.len(), w.opaque);
                i = expansion(&c, i, false, w, &mut inner)?;
                expands = known != (w.refs.len(), inner.len(), w.opaque) || w.opaque;
            }
            '<' if next == Some('<') => {
                part.words.extend(
                    word.take()
                        .filter(|w| w.dynamic || !w.text.chars().all(|c| c.is_ascii_digit())),
                );
                let (h, end) = Heredoc::open(&c, i)?;
                open.push((p.parts.len(), h));
                i = end;
                odd = Some("a heredoc");
            }
            '<' | '>' if next == Some('(') => {
                let end = closing(&c, i + 1, 0)?;
                inner.push(c[i + 2..end].iter().collect());
                word.get_or_insert_default().unknown();
                i = end;
                expands = true;
            }
            '<' | '>' | '&' => {
                // The number before it is the stream's, not a word.
                if word
                    .as_ref()
                    .is_some_and(|w| w.dynamic || !w.text.chars().all(|c| c.is_ascii_digit()))
                {
                    part.words.extend(word.take());
                }
                word = None;
                i += usize::from(c[i] == '&');
                let out = c[i] == '>';
                while matches!(c.get(i + 1), Some('>' | '|' | '<')) {
                    i += 1;
                }
                let stream = c.get(i + 1) == Some(&'&');
                i += usize::from(stream);
                while matches!(c.get(i + 1), Some(' ' | '\t')) {
                    i += 1;
                }
                let name = i + 1;
                while c
                    .get(i + 1)
                    .is_some_and(|c| !c.is_whitespace() && !matches!(c, ';' | '&' | '|' | '<' | '>' | '(' | ')'))
                {
                    i += 1;
                }
                let to: String = c[name..=i].iter().collect();
                let harmless = if stream {
                    !to.is_empty() && to.chars().all(|c| c.is_ascii_digit() || c == '-')
                } else {
                    out && to == "/dev/null"
                };
                if !harmless {
                    odd = Some("a redirection to or from a file");
                }
                // A name in quotes may go on after a space: not followed.
                if to.is_empty() || to.contains(['"', '\'', '\\', '`', '$']) {
                    return None;
                }
            }
            '\r' | '\0' => return None,
            x => {
                let first = word.is_none();
                let w = word.get_or_insert_default();
                // Alone it is the shell's own word, which opens a block.
                if x == '{' && !(first && next.is_none_or(char::is_whitespace)) {
                    w.unknown();
                    odd = Some("a brace");
                } else if first && x == '~' {
                    w.unknown();
                    odd = Some("a home folder");
                }
                w.glob |= matches!(x, '*' | '?' | '[');
                w.text.push(x);
            }
        }
        // A quote or a substitution that goes on below the line a heredoc
        // was opened in: where its text starts is not clear.
        if !open.is_empty() && c[from] != '\\' && c[from..=i.min(c.len() - 1)].contains(&'\n') {
            return None;
        }
        if expands {
            odd = Some("a variable or a substitution");
        }
        if let (Some(what), None) = (odd, &p.odd) {
            p.odd = Some((c[from..=i.min(c.len() - 1)].iter().collect(), what));
        }
        i += 1;
    }
    if !open.is_empty() {
        return None;
    }
    part.words.extend(word);
    p.parts.push(close(&mut part, &mut inner, depth)?);
    Some(p)
}

/// The part as read so far, with its substitutions; the next one starts.
fn close(part: &mut Part, inner: &mut Vec<String>, depth: usize) -> Option<Part> {
    for text in inner.drain(..) {
        part.inner.push(parse_at(&text, depth + 1)?);
    }
    Some(std::mem::take(part))
}

/// A heredoc as it is opened: `<<E`, `<<'E'`, `<<-E`.
struct Heredoc {
    end: String,
    quoted: bool,
    /// Tabs before its lines do not count.
    tabs: bool,
}

impl Heredoc {
    /// The one opened at `i`, and the place of its last character. None when
    /// it is not clear what ends it, and for `<<<`.
    fn open(c: &[char], i: usize) -> Option<(Heredoc, usize)> {
        let mut at = i + 2;
        let tabs = c.get(at) == Some(&'-');
        at += usize::from(tabs);
        while matches!(c.get(at), Some(' ' | '\t')) {
            at += 1;
        }
        let mut h = Heredoc {
            end: String::new(),
            quoted: false,
            tabs,
        };
        while let Some(&x) = c.get(at) {
            match x {
                '<' if h.end.is_empty() => return None,
                x if x.is_whitespace() || ";&|<>()".contains(x) => break,
                '\'' | '"' => {
                    let to = at + 1 + c[at + 1..].iter().position(|c| *c == x)?;
                    h.end.extend(&c[at + 1..to]);
                    h.quoted = true;
                    at = to;
                }
                '\\' => {
                    at += 1;
                    h.end.push(*c.get(at)?);
                    h.quoted = true;
                }
                x => h.end.push(x),
            }
            at += 1;
        }
        (!h.end.is_empty() && !h.end.contains(['\n', '$', '`', '\\'])).then_some((h, at - 1))
    }

    /// Its text, whose first line starts at `at`, and the place after it.
    fn body(&self, c: &[char], mut at: usize) -> Option<(String, usize)> {
        let mut text = String::new();
        // The line before ends in a backslash: this one is part of it.
        let mut joined = false;
        while at < c.len() {
            let end = c[at..].iter().position(|c| *c == '\n').map_or(c.len(), |n| at + n);
            let line: String = c[at..end].iter().collect();
            let line = if self.tabs {
                line.trim_start_matches('\t')
            } else {
                &line
            };
            if !joined && line == self.end {
                return Some((text, (end + 1).min(c.len())));
            }
            text.push_str(line);
            text.push('\n');
            joined = !self.quoted && line.chars().rev().take_while(|c| *c == '\\').count() % 2 == 1;
            at = end + 1;
        }
        None
    }
}

/// The commands that run inside a heredoc's text.
fn expansions(text: &str, inner: &mut Vec<String>) -> Option<()> {
    let c: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '\\' => i += 1,
            // Quotes are plain text here.
            '$' if matches!(c.get(i + 1), Some('\'' | '"')) => {}
            '$' | '`' => i = expansion(&c, i, true, &mut Word::default(), inner)?,
            _ => {}
        }
        i += 1;
    }
    Some(())
}

/// What starts at `$` or at a backquote: the commands in it go to `inner`.
/// Returns its last character's place.
fn expansion(c: &[char], i: usize, quoted: bool, w: &mut Word, inner: &mut Vec<String>) -> Option<usize> {
    let next = c.get(i + 1).copied();
    if c[i] == '`' {
        let end = i + 1 + c[i + 1..].iter().position(|c| *c == '`')?;
        inner.push(c[i + 1..end].iter().collect());
        w.unknown();
        return Some(end);
    }
    let mut refer = |name: &[char]| {
        w.dynamic = true;
        w.refs.push(Ref {
            at: w.text.len(),
            name: name.iter().collect(),
            quoted,
        });
    };
    match next {
        Some('(') => {
            let end = closing(c, i + 1, 0)?;
            inner.push(c[i + 2..end].iter().collect());
            w.unknown();
            Some(end)
        }
        // `${x:-$(…)}` is not followed.
        Some('{') => {
            let end = i + c[i..].iter().position(|c| *c == '}')?;
            if c[i..end].iter().any(|c| matches!(c, '(' | '`')) {
                return None;
            }
            match &c[i + 2..end] {
                name if is_name(name) => refer(name),
                _ => w.unknown(),
            }
            Some(end)
        }
        // Text with its own escapes.
        Some('\'' | '"') => None,
        Some(n) if n.is_ascii_alphabetic() || n == '_' => {
            let end = i + c[i + 1..]
                .iter()
                .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
                .count();
            refer(&c[i + 1..=end]);
            Some(end)
        }
        Some(n) if n.is_alphanumeric() || "@*#?$!-".contains(n) => {
            w.unknown();
            Some(i + 1)
        }
        _ => {
            w.text.push('$');
            Some(i)
        }
    }
}

fn is_name(c: &[char]) -> bool {
    c.first().is_some_and(|c| !c.is_ascii_digit()) && c.iter().all(|c| c.is_ascii_alphanumeric() || *c == '_')
}

/// The bracket that closes the one at `i`. Heredocs inside are skipped: a
/// bracket or an apostrophe in their text means nothing.
fn closing(c: &[char], i: usize, depth: usize) -> Option<usize> {
    if depth > DEEP {
        return None;
    }
    let (mut open, mut quote, mut at) = (0, None, i);
    let mut docs: Vec<Heredoc> = Vec::new();
    while at < c.len() {
        match (c[at], quote) {
            ('\\', q) if q != Some('\'') => at += 1,
            ('$', Some('"')) if c.get(at + 1) == Some(&'(') => at = closing(c, at + 1, depth + 1)?,
            ('\n', Some(_)) if !docs.is_empty() => return None,
            (q, Some(o)) if q == o => quote = None,
            (_, Some(_)) => {}
            (q @ ('\'' | '"'), None) => quote = Some(q),
            // `<<<` opens none.
            ('<', None) if c[at..].starts_with(&['<', '<', '<']) => at += 2,
            ('<', None) if c.get(at + 1) == Some(&'<') => {
                let (h, end) = Heredoc::open(c, at)?;
                docs.push(h);
                at = end;
            }
            ('\n', None) => {
                for h in docs.drain(..) {
                    at = h.body(c, at + 1)?.1 - 1;
                }
            }
            ('(', None) => open += 1,
            (')', None) => {
                open -= 1;
                if open == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}

fn base(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

fn is_assignment(w: &str) -> bool {
    w.split_once('=')
        .is_some_and(|(n, _)| is_name(&n.chars().collect::<Vec<_>>()))
}

/// Words of the shell's own that stand before a command.
const KEYWORDS: [&str; 11] = [
    "if", "then", "else", "elif", "do", "while", "until", "!", "{", "}", "time",
];
/// Programs that run what they are given.
const RUNNERS: [&str; 37] = [
    "sh", "bash", "zsh", "dash", "fish", "ksh", "eval", "exec", "command", "builtin", "source", ".", "env", "xargs",
    "nohup", "timeout", "nice", "ionice", "setsid", "stdbuf", "script", "watch", "parallel", "find", "fd", "ssh", "su",
    "runuser", "chroot", "unshare", "docker", "podman", "kubectl", "tmux", "trap", "busybox", "flock",
];

/// What in this command is asked whatever was approved: `git push`, `sudo`,
/// or `rm -r` outside `root`, where the command starts, and `/tmp`.
pub fn always_asked(text: &str, root: &Path) -> Option<String> {
    check(text, root, Some(root.to_path_buf()), true, 0)
}

/// The same for a text run as commands, in `cwd` if that is known. Its
/// variables are followed only if `follow`.
fn check(text: &str, root: &Path, cwd: Option<PathBuf>, follow: bool, depth: usize) -> Option<String> {
    let Some(p) = Some(depth).filter(|d| *d <= DEEP).and_then(|_| parse(text)) else {
        return loose(text);
    };
    let set_once = if follow { set_once(&p) } else { BTreeSet::new() };
    Walk {
        root,
        set_once,
        functions: functions(&p),
        whole: &p,
        depth,
    }
    .run(
        &p,
        State {
            cwd,
            vars: BTreeMap::new(),
        },
        false,
    )
}

/// Words that open and close a block.
const OPENERS: [&str; 7] = ["if", "while", "until", "for", "case", "select", "{"];
const CLOSERS: [&str; 4] = ["fi", "done", "esac", "}"];
/// Variables that change by themselves.
const OWN: [&str; 9] = [
    "PWD", "OLDPWD", "RANDOM", "SECONDS", "LINENO", "REPLY", "OPTARG", "OPTIND", "_",
];

/// The variables whose only mention, apart from `$name`, is one assignment:
/// their value does not depend on what ran.
fn set_once(p: &Parsed) -> BTreeSet<String> {
    let parts = p.all();
    let words: Vec<&Word> = parts.iter().flat_map(|p| &p.words).collect();
    let mut named: BTreeMap<&str, usize> = BTreeMap::new();
    for w in &words {
        let text = w.text.trim_start();
        *named
            .entry(
                &text[..text
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(text.len())],
            )
            .or_default() += 1;
    }
    // Another way to split words, or parts that may not run.
    if named.contains_key("IFS") || words.iter().any(|w| w.is(&["case"])) {
        return BTreeSet::new();
    }
    let set = words
        .iter()
        .filter_map(|w| assigned(w))
        .filter(|n| named[n] == 1 && !OWN.contains(n));
    set.map(str::to_string).collect()
}

/// The functions a command defines. What one does with its arguments is not
/// followed.
fn functions(p: &Parsed) -> BTreeSet<String> {
    let parts = p.all();
    let before_brackets = parts
        .windows(2)
        .filter(|w| w[0].end == Op::Open && w[1].end == Op::Close && w[1].words.is_empty())
        .filter_map(|w| w[0].words.last());
    let after_word = parts
        .iter()
        .flat_map(|p| p.words.windows(2))
        .filter(|w| w[0].is(&["function"]))
        .map(|w| &w[1]);
    before_brackets.chain(after_word).map(|w| w.text.clone()).collect()
}

/// The variable this word sets.
fn assigned(w: &Word) -> Option<&str> {
    let name = w.text.split_once('=').filter(|_| is_assignment(&w.text))?.0;
    w.refs.iter().all(|r| r.at > name.len()).then_some(name)
}

/// What is known at one place of a command.
#[derive(Debug, Clone)]
struct State {
    /// Where `cd` went.
    cwd: Option<PathBuf>,
    /// The variables set to plain text.
    vars: BTreeMap<String, String>,
}

impl State {
    /// The text a word sets its variable to.
    fn value(&self, w: &Word) -> Option<String> {
        let from = w.text.find('=')? + 1;
        if w.opaque || w.text.contains('~') {
            return None;
        }
        let mut out = String::new();
        let mut at = from;
        for r in &w.refs {
            out.push_str(&w.text[at..r.at]);
            out.push_str(self.vars.get(&r.name)?);
            at = r.at;
        }
        out.push_str(&w.text[at..]);
        (!out.trim().is_empty()).then_some(out)
    }

    /// The words this one becomes; itself when that is not known.
    fn expand(&self, w: &Word) -> Vec<Word> {
        if w.opaque || w.refs.is_empty() || !w.refs.iter().all(|r| self.vars.contains_key(&r.name)) {
            return vec![w.clone()];
        }
        let plain = |text: &str| Word {
            text: text.into(),
            glob: w.glob,
            ..Word::default()
        };
        let mut out: Vec<Word> = Vec::new();
        let mut last: Option<Word> = None;
        let mut at = 0;
        for r in &w.refs {
            if r.at > at {
                last.get_or_insert_with(|| plain("")).text.push_str(&w.text[at..r.at]);
            }
            at = r.at;
            for c in self.vars[&r.name].chars() {
                if !r.quoted && matches!(c, ' ' | '\t' | '\n') {
                    out.extend(last.take());
                } else {
                    let l = last.get_or_insert_with(|| plain(""));
                    l.text.push(c);
                    l.glob |= !r.quoted && matches!(c, '*' | '?' | '[');
                }
            }
        }
        if at < w.text.len() {
            last.get_or_insert_with(|| plain("")).text.push_str(&w.text[at..]);
        }
        out.extend(last);
        out
    }

    /// The program of a part and what it is given, after the shell's own
    /// words and the variables set for it.
    fn command(&self, part: &Part) -> Vec<Word> {
        let own = |w: &&Word| w.is(&KEYWORDS) || assigned(w).is_some();
        part.words
            .iter()
            .skip_while(own)
            .flat_map(|w| self.expand(w))
            .skip_while(|w| own(&w))
            .collect()
    }
}

/// Whether a program runs the text it is given to read.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Runs {
    No,
    /// A shell, here.
    Here,
    /// It may, or somewhere else.
    Elsewhere,
}

fn runs(words: &[Word]) -> Runs {
    const SHELLS: [&str; 8] = ["sh", "bash", "zsh", "dash", "ash", "fish", "ksh", "mksh"];
    const ALWAYS: [&str; 17] = [
        "eval", "ssh", "su", "sudo", "doas", "runuser", "xargs", "parallel", "chroot", "unshare", "script", "at",
        "batch", "docker", "podman", "kubectl", "trap",
    ];
    let Some((program, args)) = words.split_first() else {
        return Runs::No;
    };
    let b = base(&program.text);
    let device = |w: &Word| w.dynamic || w.text.starts_with("/dev/") || w.text.starts_with("/proc/");
    if program.dynamic || ALWAYS.contains(&b) {
        return Runs::Elsewhere;
    }
    if SHELLS.contains(&b) {
        // Given a file, it runs that one.
        let file = args.iter().find(|w| w.dynamic || !is_flag(&w.text));
        return if file.is_some_and(|w| !w.text.starts_with(['-', '+']) && !device(w)) {
            Runs::No
        } else {
            Runs::Here
        };
    }
    let some = match b {
        "source" | "." => args.first().is_none_or(device),
        "tmux" if args.iter().any(|w| w.text == "-") => true,
        _ if RUNNERS.contains(&b) => {
            let given = args.iter().find(|w| {
                w.dynamic || w.text.starts_with(|c: char| c.is_alphabetic() || c == '/') && !is_assignment(&w.text)
            });
            let unknown = !matches!(b, "find" | "fd") && given.is_some_and(|w| w.dynamic);
            unknown
                || args
                    .iter()
                    .any(|w| SHELLS.contains(&base(&w.text)) || ALWAYS.contains(&base(&w.text)))
        }
        _ => false,
    };
    if some { Runs::Elsewhere } else { Runs::No }
}

/// Short options of a shell that do not change where its commands come from.
fn is_flag(w: &str) -> bool {
    w.strip_prefix('-')
        .is_some_and(|f| !f.is_empty() && f.chars().all(|c| matches!(c, 'e' | 'u' | 'x' | 'v' | 'n' | 'l' | 'i')))
}

/// Goes through a command as the shell would, part by part.
struct Walk<'a> {
    root: &'a Path,
    set_once: BTreeSet<String>,
    functions: BTreeSet<String>,
    whole: &'a Parsed,
    depth: usize,
}

impl Walk<'_> {
    /// `nested`: this is a substitution of the whole.
    fn run(&self, p: &Parsed, mut st: State, nested: bool) -> Option<String> {
        // Where each open block or group started.
        let mut blocks: Vec<Option<PathBuf>> = Vec::new();
        // What was known where this chain of `&&` and `||` started, whether
        // all of it so far runs for certain, and what was set after that.
        let (mut start, mut sure, mut unsure) = (st.clone(), true, Vec::new());
        let mut before = Op::Semi;
        for (n, part) in p.parts.iter().enumerate() {
            for q in &part.inner {
                if let found @ Some(_) = self.run(q, st.clone(), true) {
                    return found;
                }
            }
            if part.words.first().is_some_and(|w| w.is(&CLOSERS)) {
                // Whether a `cd` in it ran is not known.
                if blocks.pop() != Some(st.cwd.clone()) {
                    st.cwd = None;
                }
            }
            for w in part.words.iter().take_while(|w| w.is(&KEYWORDS) || w.is(&OPENERS)) {
                if w.is(&OPENERS) {
                    blocks.push(st.cwd.clone());
                }
            }
            let piped = before == Op::Pipe || part.end == Op::Pipe;
            if !part.words.is_empty() && part.words.iter().all(|w| assigned(w).is_some()) {
                let runs = blocks.is_empty()
                    && matches!(before, Op::Semi | Op::And)
                    && !matches!(part.end, Op::Pipe | Op::Open);
                for w in &part.words {
                    let name = assigned(w).unwrap_or_default();
                    if runs
                        && self.set_once.contains(name)
                        && let Some(v) = st.value(w)
                    {
                        st.vars.insert(name.into(), v);
                        if !sure {
                            unsure.push(name);
                        }
                    }
                }
                sure &= part.inner.is_empty();
            } else if !part.words.is_empty() {
                sure = false;
                let words = st.command(part);
                if let found @ Some(_) = self.asked(&words, &mut st, piped || before == Op::Or) {
                    return found;
                }
            }
            for b in &part.bodies {
                if let found @ Some(_) = self.body(b, &p.parts[n..], &st, nested) {
                    return found;
                }
            }
            match part.end {
                Op::Semi | Op::Or => {
                    for name in unsure.drain(..) {
                        st.vars.remove(name);
                    }
                }
                // All of the chain ran beside this shell.
                Op::Amp if blocks.is_empty() => {
                    st = start.clone();
                    unsure.clear();
                }
                Op::Open => blocks.push(st.cwd.clone()),
                Op::Close => {
                    st.cwd = blocks.pop().flatten();
                    sure = false;
                }
                _ => {}
            }
            if matches!(part.end, Op::Semi | Op::Amp) && blocks.is_empty() {
                (start, sure) = (st.clone(), true);
            }
            before = part.end;
        }
        None
    }

    /// One program and what it is given. `aside`: it runs in a shell of its
    /// own, or may not run.
    fn asked(&self, words: &[Word], st: &mut State, aside: bool) -> Option<String> {
        let (program, args) = words.split_first()?;
        if program.dynamic || program.glob && !program.is(&["[", "[["]) {
            return Some("a command whose name is not known before it runs".into());
        }
        let args: Vec<&Word> = args.iter().collect();
        match base(&program.text) {
            "sudo" | "doas" => Some("sudo".into()),
            "git" => pushes(&args),
            "rm" => removes(&args, st.cwd.as_deref(), self.root),
            "cd" | "pushd" | "popd" => {
                st.cwd = match args[..] {
                    [to] if !aside && !to.dynamic && !to.glob && !to.text.starts_with('-') => {
                        resolve(st.cwd.as_deref(), &to.text)
                    }
                    _ => None,
                };
                None
            }
            b if RUNNERS.contains(&b) || b == "function" || self.functions.contains(b) => {
                // They may set any variable.
                if matches!(b, "eval" | "source" | ".") {
                    st.vars.clear();
                }
                loose(&args.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join("\n"))
            }
            _ => None,
        }
    }

    /// A heredoc's text is data, unless a shell may read it: the first of
    /// `parts`, or one it is piped to. When the command is not a plain row of
    /// parts, any shell in it may.
    fn body(&self, b: &Body, parts: &[Part], st: &State, nested: bool) -> Option<String> {
        let to = parts.iter().position(|p| p.end != Op::Pipe).unwrap_or(parts.len() - 1);
        let how = parts[..=to]
            .iter()
            .map(|p| runs(&st.command(p)))
            .find(|r| *r != Runs::No)
            .unwrap_or(Runs::No);
        let all = self.whole.all();
        let knotty = nested
            || st
                .command(&parts[0])
                .first()
                .is_some_and(|w| w.is(&["read", "mapfile", "readarray", "exec"]))
            || all.iter().any(|p| {
                !p.inner.is_empty()
                    || p.end == Op::Open
                    || p.words
                        .iter()
                        .take_while(|w| w.is(&KEYWORDS) || w.is(&OPENERS))
                        .any(|w| w.is(&OPENERS))
            });
        // The shell that opened it has already read its variables.
        let text = if b.quoted { b.text.clone() } else { unescaped(&b.text) };
        match how {
            // Most likely it is data: only words that look like it count.
            Runs::No if knotty && all.iter().any(|p| runs(&st.command(p)) != Runs::No) => loose(&text),
            Runs::No => None,
            Runs::Here => check(&text, self.root, st.cwd.clone(), b.quoted, self.depth + 1),
            Runs::Elsewhere => loose(&text).or_else(|| check(&text, self.root, None, b.quoted, self.depth + 1)),
        }
    }
}

/// The text of a heredoc without the backslashes its shell takes away.
fn unescaped(text: &str) -> String {
    let mut out = String::new();
    let mut c = text.chars().peekable();
    while let Some(x) = c.next() {
        match (x, c.peek()) {
            ('\\', Some('\n')) => drop(c.next()),
            ('\\', Some('$' | '`' | '\\')) => out.extend(c.next()),
            _ => out.push(x),
        }
    }
    out
}

/// What a `PreToolUse` hook of claude's prints to have the user asked.
pub fn asks(why: &str) -> String {
    serde_json::json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": "ask", "permissionDecisionReason": why } }).to_string()
}

/// The answer to claude's `PreToolUse` hook, given its JSON: ask, for what
/// is always asked, or nothing, which leaves it to claude's own rules. It
/// never allows. What cannot be read is asked.
pub fn gate(raw: &str, root: Option<&Path>) -> Option<String> {
    let call: serde_json::Value = serde_json::from_str(raw).unwrap_or_default();
    let why = match (call["tool_input"]["command"].as_str(), root) {
        (Some(command), Some(root)) => format!("always asked: {}", always_asked(command, root)?),
        _ => "n8s could not check this command".into(),
    };
    Some(asks(&why))
}

/// Whether this command only looks at a repository and commits in it.
pub fn only_commits(text: &str) -> bool {
    const GIT: [&str; 9] = [
        "add",
        "commit",
        "status",
        "diff",
        "log",
        "show",
        "rm",
        "mv",
        "rev-parse",
    ];
    let commits = |part: &&Part| {
        let words: Vec<&str> = part.words.iter().map(|w| w.text.as_str()).collect();
        match words[..] {
            ["cd" | "head" | "tail", ..] | ["git", "-C", _, ..]
                if words[0] != "git" || words.get(3).is_some_and(|c| GIT.contains(c)) =>
            {
                true
            }
            ["git", c, ..] => GIT.contains(&c),
            _ => false,
        }
    };
    parse(text).is_some_and(|p| {
        let parts: Vec<&Part> = p.all().into_iter().filter(|p| !p.words.is_empty()).collect();
        !parts.is_empty() && parts.iter().all(commits)
    })
}

/// Whether git's own command, after its options, is `push`.
fn pushes(args: &[&Word]) -> Option<String> {
    let mut rest = args.iter();
    while let Some(w) = rest.next() {
        match w.text.as_str() {
            _ if w.dynamic && !w.text.starts_with('-') => {
                return Some("a git command that is not known before it runs".into());
            }
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--exec-path" | "--config-env"
            | "--super-prefix" => drop(rest.next()),
            o if o.starts_with('-') => {}
            "push" | "send-pack" => return Some("git push".into()),
            // `git subtree push`, `git submodule foreach git push`.
            "subtree" | "submodule" | "stash" | "lfs" | "svn" | "bisect" | "rebase" => {
                // `git stash push` stays here.
                let deeper = w.text != "stash"
                    && args
                        .iter()
                        .any(|a| a.text.split(|c: char| !c.is_ascii_alphanumeric()).any(|p| p == "push"));
                return deeper.then(|| "git push".into());
            }
            _ => return None,
        }
    }
    None
}

fn is_recursive(flag: &str) -> bool {
    // rm takes a long option by its first letters.
    match flag.strip_prefix("--") {
        Some(long) => long.starts_with('r'),
        None => flag.starts_with('-') && flag.contains(['r', 'R']),
    }
}

fn removes(args: &[&Word], cwd: Option<&Path>, root: &Path) -> Option<String> {
    let flags = args.iter().take_while(|w| w.text != "--");
    if !flags.clone().any(|w| w.dynamic || is_recursive(&w.text)) {
        return None;
    }
    let mut past = false;
    let mut any = false;
    for w in args {
        if !past && w.text == "--" {
            past = true;
        } else if past || !w.text.starts_with('-') || w.dynamic {
            any = true;
            let inside =
                !w.dynamic && resolve(cwd, &w.text).is_some_and(|p| is_inside(&p, root) || is_temporary(&p, root));
            if !inside {
                return Some("rm -r outside the project".into());
            }
        }
    }
    // Its targets come from elsewhere.
    (!any).then(|| "rm -r outside the project".into())
}

/// `to` from `cwd`, by the text alone.
fn resolve(cwd: Option<&Path>, to: &str) -> Option<PathBuf> {
    let cwd = cwd.or_else(|| to.starts_with('/').then_some(Path::new("/")))?;
    let mut out = PathBuf::new();
    for part in cwd.join(to).components() {
        match part {
            Component::ParentDir => drop(out.pop()),
            Component::CurDir => {}
            p => out.push(p),
        }
    }
    Some(out)
}

/// Below `root`: not the root itself, nor a pattern that may be all of it.
fn is_inside(path: &Path, root: &Path) -> bool {
    path.strip_prefix(root).is_ok_and(|p| {
        p.components()
            .next()
            .is_some_and(|c| !c.as_os_str().to_string_lossy().contains(['*', '?', '[']))
    })
}

/// Below `/tmp`, and not the project or what holds it.
fn is_temporary(path: &Path, root: &Path) -> bool {
    let holds = root.starts_with(path) || root.starts_with("/tmp") && path.to_string_lossy().contains(['*', '?', '[']);
    is_inside(path, Path::new("/tmp")) && !holds
}

/// The same question for text that is not understood: words that look like
/// it are enough.
fn loose(text: &str) -> Option<String> {
    let words: Vec<&str> = text
        .split(|c: char| !(c.is_alphanumeric() || "_-./".contains(c)))
        .filter(|w| !w.is_empty())
        .map(base)
        .collect();
    if words.iter().any(|w| matches!(*w, "sudo" | "doas")) {
        return Some("sudo".into());
    }
    let after = |first: &str| words.iter().position(|w| *w == first).map(|i| &words[i + 1..]);
    if after("git").is_some_and(|w| w.contains(&"push")) {
        return Some("git push".into());
    }
    after("rm")
        .is_some_and(|w| w.iter().any(|w| is_recursive(w)))
        .then(|| "rm -r outside the project".into())
}

/// Programs whose first word after the name says what they do.
const WITH_COMMANDS: [&str; 24] = [
    "cargo",
    "git",
    "npm",
    "pnpm",
    "yarn",
    "bun",
    "go",
    "rustup",
    "gh",
    "docker",
    "podman",
    "kubectl",
    "pip",
    "pip3",
    "uv",
    "poetry",
    "brew",
    "systemctl",
    "apt",
    "pacman",
    "dotnet",
    "mix",
    "terraform",
    "n8s",
];
/// Programs that run the file they are given.
const INTERPRETERS: [&str; 13] = [
    "python", "python3", "node", "ruby", "perl", "php", "lua", "deno", "bash", "sh", "zsh", "fish", "Rscript",
];

/// The kinds of command in `text`, one per part (`cargo test`), which alt+g
/// approves together; or the part that cannot be approved for good, and why.
pub fn kinds(text: &str) -> Result<Vec<String>, String> {
    let shown = |piece: &str, why: &str| {
        let piece = piece.split_whitespace().collect::<Vec<_>>().join(" ");
        let short: String = piece.chars().take(40).collect();
        format!("`{short}{}` is {why}", if short.len() < piece.len() { "…" } else { "" })
    };
    let p = parse(text).ok_or("n8s cannot read all of it")?;
    if let Some((piece, why)) = &p.odd {
        return Err(shown(piece, why));
    }
    let mut out: Vec<String> = Vec::new();
    for part in p.parts.iter().filter(|p| !p.words.is_empty()) {
        let k = kind(&part.words).ok_or_else(|| {
            shown(
                &part.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" "),
                "too open: it can run anything",
            )
        })?;
        if !out.contains(&k) {
            out.push(k);
        }
    }
    if out.is_empty() {
        Err("there is no command in it".into())
    } else {
        Ok(out)
    }
}

fn kind(part: &[Word]) -> Option<String> {
    let mut words: Vec<&str> = part.iter().map(|w| w.text.as_str()).collect();
    // How long it may take does not change what it is.
    if let ["timeout", limit, rest @ ..] = &words[..]
        && limit.starts_with(|c: char| c.is_ascii_digit())
    {
        words = rest.to_vec();
    }
    // A variable set for it can change what it does: part of the kind.
    let set = words.iter().take_while(|w| is_assignment(w)).count();
    let (program, args) = words[set..].split_first()?;
    let name = |w: &&str| {
        w.starts_with(|c: char| c.is_ascii_lowercase())
            && w.chars().all(|c| c.is_ascii_alphanumeric() || "-_:.".contains(c))
    };
    let b = base(program);
    let mut kind: Vec<&str> = words[..=set].to_vec();
    if INTERPRETERS.contains(&b) {
        match args {
            ["-m", module, ..] if b.starts_with("python") => kind.extend(["-m", module]),
            [file, ..] if !file.starts_with('-') => kind.push(file),
            _ => return None,
        }
    } else if matches!(b, "npx" | "bunx") {
        kind.push(args.first().filter(|w| !w.starts_with('-'))?);
    } else if WITH_COMMANDS.contains(&b) {
        // Where git works does not change what it does.
        let args = match args {
            ["-C", _, rest @ ..] if b == "git" => rest,
            all => all,
        };
        let first = args.first().filter(|w| name(w))?;
        kind.push(first);
        match (b, *first) {
            ("npm" | "pnpm" | "yarn" | "bun", "run")
            | ("docker" | "podman", "compose")
            | ("gh", _)
            | ("git", "stash" | "remote" | "worktree") => {
                kind.push(args.get(1).filter(|w| name(w))?);
            }
            // These run a program of any kind.
            ("docker" | "podman" | "kubectl", "run" | "exec")
            | ("uv" | "poetry", "run")
            | ("npm" | "pnpm" | "yarn", "exec" | "dlx")
            | ("git", "submodule" | "bisect" | "rebase")
            | ("n8s", "lock" | "approvals") => return None,
            _ => {}
        }
    } else if b == "sed" && args.iter().any(|a| a.starts_with("-i") || a.starts_with("--in-place")) {
        kind.push("-i");
    } else if b == "find"
        && !args.iter().any(|a| {
            ["-exec", "-ok", "-delete", "-fprint", "-fls"]
                .iter()
                .any(|x| a.starts_with(x))
        })
    {
        // It only looks.
    } else if RUNNERS.contains(&b)
        || KEYWORDS.contains(program)
        || matches!(
            b,
            "sudo" | "doas" | "for" | "case" | "function" | "select" | "[[" | "alias" | "export" | "set"
        )
    {
        return None;
    }
    // Written as it is typed, so that two kinds never look the same.
    let safe = |w: &&str| {
        !w.is_empty()
            && w.chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-./:+=@%,[".contains(c))
    };
    let globbed = part
        .iter()
        .any(|w| w.glob && w.text != "[" && kind.contains(&w.text.as_str()));
    (!globbed && kind.iter().all(safe)).then(|| kind.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::driver::Question;

    fn k(text: &str) -> Option<String> {
        kinds(text).ok().map(|k| k.join(" + "))
    }

    fn asked(text: &str) -> bool {
        always_asked(text, Path::new("/p")).is_some()
    }

    #[test]
    fn a_kind_is_the_program_and_what_it_does() {
        for (text, kind) in [
            ("cargo test --lib foo", "cargo test"),
            ("ls -la src/*.rs", "ls"),
            ("git -C /a/b status -s", "git status"),
            ("npm run build -- --watch", "npm run build"),
            ("gh pr view 3", "gh pr view"),
            ("python3 -m pytest -q", "python3 -m pytest"),
            ("python3 tools/x.py a", "python3 tools/x.py"),
            ("timeout 60 cargo test", "cargo test"),
            ("RUST_BACKTRACE=1 cargo test", "RUST_BACKTRACE=1 cargo test"),
            ("sed -n 1,5p a", "sed"),
            ("sed -i s/a/b/ a", "sed -i"),
            ("find . -name '*.rs'", "find"),
            ("grep 'a b; rm -r /' x 2>/dev/null", "grep"),
            ("rm a.txt # done", "rm"),
            ("[ -f a ]", "["),
        ] {
            assert_eq!(k(text).as_deref(), Some(kind), "{text}");
        }
        assert_ne!(k("./cargo test"), k("cargo test"), "another program");
    }

    #[test]
    fn a_compound_command_has_the_kind_of_each_part() {
        assert_eq!(
            k("cd a && cargo test 2>&1 | tail -5; cargo test --lib").as_deref(),
            Some("cd + cargo test + tail")
        );
        assert_eq!(k("ls\nrm b").as_deref(), Some("ls + rm"));
        assert_eq!(k("ls & rm b").as_deref(), Some("ls + rm"));
        assert_eq!(k("ls &>/dev/null").as_deref(), Some("ls"));
        assert_eq!(k("cargo \\\n  test").as_deref(), Some("cargo test"));
    }

    #[test]
    fn what_is_not_understood_whole_has_no_kind() {
        for text in [
            "",
            "echo $(rm b)",
            "echo `rm b`",
            "echo \"$(rm b)\"",
            "cat <(ls)",
            "ls $X",
            "ls \"$X\"",
            "$X test",
            "ls > out",
            "ls >> out",
            "ls >| out",
            "ls 2>err",
            "ls &> out",
            "wc < in",
            "cat <<E\nx\nE",
            "echo 'open",
            "echo \"open",
            "(ls)",
            "if true; then ls; fi",
            "for i in a; do ls; done",
            "{ ls; }",
            "sh -c 'ls'",
            "bash -c ls",
            "eval ls",
            "env ls",
            "xargs ls",
            "ssh h ls",
            "find . -delete",
            "find . -exec rm {} +",
            "sudo ls",
            "python3 -c 'x'",
            "python3",
            "python3 -",
            "cargo +nightly test",
            "git -c core.pager=x log",
            "docker run x",
            "uv run x",
            "ca{r,t} x",
            "ls {a,b}",
            "c* x",
            "'my tool' x",
            "ls\r",
            "ls $'a'",
            "npx -y x",
            "time ls",
            "ls > /dev/nullx",
            "ls >& out",
            "ls 2>\"/dev/null\"x",
            "ls \\",
            "ls > /dev/null/../x",
        ] {
            assert_eq!(k(text), None, "{text:?}");
        }
    }

    #[test]
    fn git_push_sudo_and_rm_r_outside_are_always_asked() {
        for text in [
            "git push",
            "git -C x push",
            "git -c a=b --no-pager push origin",
            "/usr/bin/git push",
            "g\\it push",
            "'git' \"push\"",
            "X=1 git push",
            "cargo test && git push",
            "ls; (git push)",
            "echo $(git push)",
            "echo \"`git push`\"",
            "cat <(git push)",
            "if true; then git push; fi",
            "! git push",
            "git $X",
            "$X push",
            "sh -c 'git push'",
            "xargs git push",
            "timeout 5 git push",
            "git subtree push",
            "git submodule foreach 'git push'",
            "cat <<E | sh\ngit push\nE",
            "sudo ls",
            "ls | sudo tee x",
            "env sudo ls",
            "FOO=1 sudo ls",
            "while true; do sudo ls; done",
            "rm -r /etc/x",
            "rm -fr ../x",
            "rm -rf ~/x",
            "rm -rf $X",
            "rm -Rf \"$X/y\"",
            "rm --recursive /x",
            "rm --rec /x",
            "rm /x -r",
            "rm -v -f -r /x",
            "rm -rf",
            "rm -r -- /x",
            "rm -rf .",
            "rm -rf /p",
            "rm -rf /p/",
            "rm -rf *",
            "rm -rf a/..",
            "rm -rf a /x",
            "rm -rf /pp/x",
            "\\rm -rf /x",
            "/bin/rm -rf /x",
            "cd / && rm -rf etc",
            "cd $X; rm -rf a",
            "cd && rm -rf a",
            "find / -name x | xargs rm -rf",
            "find . -exec rm -r {} ;",
            "bash -c \"rm -rf /x\"",
            "rm $FLAGS /x",
            "rm {-rf,/x}",
            // A heredoc a shell reads, and what runs inside one.
            "bash <<E\ngit push\nE",
            "bash -x -s <<'E'\nls\nrm -rf /x\nE",
            "sh <<-E\n\tgit push\n\tE",
            "timeout 5 bash <<E\ngit push\nE",
            "timeout -k 1 5 $S <<E\ngit push\nE",
            "env A=1 sh <<E\ngit push\nE",
            "ssh h <<E\nrm -rf /p/a\nE",
            "cat <<E |\ngit push\nE\nsh",
            "cat <<E | tee x | bash\ngit push\nE",
            "cat <<A <<B | sh\nls\nA\ngit push\nB",
            "cat <<E\n$(git push)\nE",
            "cat <<E\na `git push`\nE",
            "cat <<E\n\\\\$(git push)\nE",
            "cat <<E && git push\nx\nE",
            "cat <<E\nx\nE\ngit push",
            "cat <<E\nx\\\nE\nE\ngit push",
            "bash -c \"$(cat <<'E'\ngit push\nE\n)\"",
            "{ cat <<E; } | sh\ngit push\nE",
            "read -r X <<E; eval \"$X\"\ngit push\nE",
            "tee >(sh) <<E\ngit push\nE",
            "bash <<E\n\\$X push\nE",
            "bash <<E\nX=ls\n$X push\nE",
            "bash /dev/stdin <<E\ngit push\nE",
            "sudo tee x <<E\na\nE",
            "bash <<< 'git push'",
            "cat <<E\ngit push",
            "S=sh; cat <<E | $S\ngit push\nE",
            "cd /; bash <<E\nrm -rf p\nE",
            "echo \"$(cat <<'E'\ndon't )\nE\n)\"; git push",
            // Variables: what they hold is looked at, and only if it is certain.
            "G=\"git push\"; $G",
            "G=git; $G push",
            "G=git; P=push; $G \"$P\"",
            "G=git\nH=\"$G push\"\n$H",
            "S=sudo && $S ls",
            "R=\"rm -rf\"; $R /x",
            "D=/x; rm -rf \"$D/y\"",
            "G=\"git push\"; \"$G\" x; $G",
            "X=$(cat a); $X",
            "for X in ls; do $X; done",
            "X=ls; for X in a; do $X; done",
            "if a; then X=ls; fi; $X",
            "a && X=ls; $X",
            "a || X=ls; $X",
            "X=ls; X=git; $X push",
            "X=ls | a; $X",
            "X=ls & $X",
            "X=ls && a & $X",
            "(X=ls); $X",
            "f() { X=ls; }; $X",
            "X=ls; read X; $X",
            "X=ls; unset X; $X",
            "X=ls; . a; $X",
            "X=ls $X",
            "X=; $X git push",
            "IFS=x; X=ls; $X",
            "case a in a) X=ls;; esac; $X",
            "X=~/a; rm -rf $X",
            "X=ls; X+=a; $X",
            // /tmp itself, all of it, and what only looks like it.
            "rm -rf /tmp",
            "rm -rf /tmp/",
            "rm -rf /tmp/*",
            "rm -rf /tmp/../x",
            "rm -rf /tmp/a/..",
            "rm -rf /tmpx/a",
            "rm -rf /tmp/a /x",
            "rm -rf /tmp/$X",
            "cd /tmp && rm -rf *",
            "D=/tmp; rm -rf $D",
            "D=\"/tmp/a /x\"; rm -rf $D",
            "cd /; (cd /tmp/x); rm -rf etc",
            "cd /; cd /tmp/x | a; rm -rf etc",
            "cd /; if a; then cd /tmp/x; fi; rm -rf etc",
            "cd /; cd /tmp/x & rm -rf etc",
            "{ git push; }",
            "t() { env \"$@\"; }; t git push",
            "function t { git push; }",
            "function t { env \"$@\"; }; t sudo ls",
            "f() { git push; }; f",
        ] {
            assert!(asked(text), "{text:?}");
        }
        for text in [
            "git status",
            "git commit -m 'git push later'",
            "git stash push",
            "git log push",
            "git -C push status",
            "echo sudo",
            "grep -rn 'rm -rf /' src",
            "rm a",
            "rm -f /x",
            "rm -rf target",
            "rm -rf ./a/b /p/c",
            "rm -rf a/*",
            "cd a && rm -rf b",
            "cd a && rm -rf ../b",
            "cd /p/a; rm -r b",
            "ls $(pwd) > out",
            "cat <<E > doc\nhello\nE",
            "find . -name x",
            "for i in a b; do ls $i; done",
            "sh -c 'ls -r'",
            "echo a#b; ls",
            "{ ls; }",
            "[ -f a ] && ls",
            "t() { cargo test \"$@\"; }; t --lib",
            // A heredoc's text is data.
            "python3 - <<'E'\nos.system('rm -rf /x')\nE",
            "cat > doc <<'E' && ls\ndon't git push; sudo $(git push)\nE",
            "cat <<\\E\n`git push`\nE",
            "cat <<E\n\\$(git push) \\`sudo\\` $X\nE\nls",
            "cat <<-E\n\tgit push\n\tE\nls",
            "git commit -m \"$(cat <<'E'\nDon't (git push)\nsudo\nE\n)\"",
            "cat <<A; cat <<'B' | head\ngit push\nA\nsudo ls\nB\nls",
            "cat > a.sh <<E; bash a.sh\ngit push\nE",
            "cat <<E | grep a; bash a.sh\nsudo ls\nE",
            "bash <<E\nls\nrm -rf target\nE",
            "git commit -F - <<E 2>&1 | tail -3\nno git push\nE",
            "timeout 60 python3 - $X <<E\nsudo\nE",
            "for i in a; do find . -name $i; python3 - <<E; done\nsudo\nE",
            // Variables set to plain text.
            "T=\"tmux -S x\"; $T ls",
            "T=\"tmux -S x\"\nfor i in 1 2; do $T ls; done",
            "T=tmux && $T ls && echo $($T ls)",
            "A=target; B=$A/debug; $B/n8s ls",
            "D=/tmp/x; rm -rf \"$D\" ${D}y",
            "D=a; cd /p; rm -rf $D",
            "a && X=ls && $X",
            "rm -rf /tmp/x",
            "rm -r /tmp/a/b /tmp/c/* target",
            "cd /tmp/x && rm -rf y",
            "cd /tmp && rm -rf y",
            "cd $X; rm -rf /tmp/a",
            "cd /tmp/x || exit; rm -rf a",
        ] {
            assert_eq!(always_asked(text, Path::new("/p")), None, "{text:?}");
        }
    }

    #[test]
    fn the_gate_asks_or_says_nothing() {
        let root = Some(Path::new("/p"));
        let call = |c: &str| {
            serde_json::json!({ "hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": { "command": c } })
                .to_string()
        };
        let why = |raw: &str, root| {
            gate(raw, root).map(|out| {
                let v: serde_json::Value = serde_json::from_str(&out).unwrap();
                let h = &v["hookSpecificOutput"];
                assert_eq!(
                    (h["hookEventName"].as_str(), h["permissionDecision"].as_str()),
                    (Some("PreToolUse"), Some("ask"))
                );
                h["permissionDecisionReason"].as_str().unwrap().to_string()
            })
        };
        for (command, reason) in [
            ("cargo test && git push", Some("always asked: git push")),
            ("sudo -n true", Some("always asked: sudo")),
            ("rm -r /etc/x", Some("always asked: rm -r outside the project")),
            ("rm -r /tmp/x", None),
            ("rm -r /p/target", None),
            ("rm -r target", None),
            ("ls -l", None),
        ] {
            assert_eq!(why(&call(command), root).as_deref(), reason, "{command}");
        }
        // Not read, no command in it, or no project: asked.
        for raw in ["", "not json", "{}", r#"{"tool_input":{"command":7}}"#] {
            assert!(why(raw, root).unwrap().contains("could not check"), "{raw}");
        }
        assert!(why(&call("ls"), None).is_some());
    }

    fn marked(a: &Approvals, command: &str) -> Ask {
        let mut ask = Ask {
            wants: "run a command".into(),
            command: Some(command.into()),
            lasting: true,
            ..Ask::default()
        };
        a.mark(&mut ask);
        ask
    }

    #[test]
    fn the_file_is_shared_and_every_part_must_be_in_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let mut a = Approvals::new(&store);
        let test = marked(&a, "cargo test --lib");
        assert_eq!(
            (test.kinds.clone(), a.allows(&test, false), a.allows(&test, true)),
            (vec!["cargo test".to_string()], false, true)
        );
        assert!(!a.refresh());
        add(&store, &test.kinds).unwrap();
        add(&store, &["ls".to_string()]).unwrap();
        assert!(a.refresh() && !a.refresh());
        assert!(a.allows(&test, false) && a.allows(&marked(&a, "ls -l && cargo test"), false));
        assert!(
            !a.allows(&marked(&a, "ls -l && cargo run"), false),
            "one part is not approved"
        );
        assert!(!a.allows(&marked(&a, "ls $(cargo test)"), false));
        // Neither one covers what is always asked.
        add(
            &store,
            &["git push".to_string(), "sudo".to_string(), "sudo ls".to_string()],
        )
        .unwrap();
        a.refresh();
        for text in ["ls && git push", "git push", "sudo ls"] {
            let ask = marked(&a, text);
            assert!(
                ask.always_asked.is_some() && ask.kinds.is_empty() && !a.allows(&ask, true) && !a.allows(&ask, false),
                "{text}"
            );
        }
        assert_eq!(list(&store).unwrap().len(), 5);
        remove(&store, "cargo test …").unwrap();
        assert!(remove(&store, "cargo test").is_err());
        assert!(a.refresh() && !a.allows(&test, false));
        // Broken by hand: it approves nothing, and is not written over.
        fs::write(store.dir().join(FILE), "commands = [").unwrap();
        assert!(a.refresh() && !a.allows(&marked(&a, "ls"), false));
        assert!(add(&store, &["ls".to_string()]).is_err());
    }

    #[test]
    fn only_new_kinds_are_offered_or_the_reason_why_not() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        add(&store, &["cd".to_string()]).unwrap();
        let a = Approvals::new(&store);
        let ask = marked(&a, "cd x && cargo test");
        assert_eq!(
            (ask.kinds.len(), ask.new_kinds.clone(), ask.no_kind.clone()),
            (2, vec!["cargo test".to_string()], None)
        );
        for (text, why) in [
            ("cd x && ls $(pwd)", "`$(pwd)` is a variable or a substitution"),
            ("cd x; ls > out", "`> out` is a redirection to or from a file"),
            ("cat <<E\na\nE", "`<<E` is a heredoc"),
            ("cd x; bash -c ls", "`bash -c ls` is too open: it can run anything"),
            ("echo 'open", "n8s cannot read all of it"),
        ] {
            let ask = marked(&a, text);
            assert!(ask.kinds.is_empty() && ask.new_kinds.is_empty(), "{text}");
            assert_eq!(ask.no_kind.as_deref(), Some(why), "{text}");
        }
        assert_eq!(
            marked(&a, "git push").no_kind,
            None,
            "it is always asked, which is said"
        );
    }

    #[test]
    fn a_small_project_in_tmp_is_not_temporary() {
        for text in [
            "rm -rf /tmp/a/p",
            "rm -rf /tmp/a",
            "rm -rf ../../a",
            "rm -rf /tmp/a/p*",
            "rm -rf .",
        ] {
            assert!(always_asked(text, Path::new("/tmp/a/p")).is_some(), "{text}");
        }
        assert_eq!(always_asked("rm -rf x /tmp/b", Path::new("/tmp/a/p")), None);
    }

    #[test]
    fn questions_and_plans_are_never_answered() {
        let dir = tempfile::tempdir().unwrap();
        let a = Approvals::new(&Store::init(dir.path()).unwrap());
        let question = Ask {
            questions: vec![Question::default()],
            ..Ask::default()
        };
        let plan = Ask {
            personal: true,
            ..Ask::default()
        };
        assert!(!a.allows(&question, true) && !a.allows(&plan, true));
        assert!(a.allows(&marked(&a, "n8s shift"), false));
        for text in [
            "n8s shift && ls",
            "n8s shift; ls",
            "n8s shift\nls",
            "n8s shift > /etc/x",
            "x n8s shift",
        ] {
            assert!(!a.allows(&marked(&a, text), false), "{text}");
        }
        let edit = Ask {
            wants: "edit /p/a".into(),
            detail: "+ git push".into(),
            ..Ask::default()
        };
        let mut e = edit.clone();
        a.mark(&mut e);
        assert_eq!(
            (&e, a.allows(&e, true), a.allows(&e, false)),
            (&edit, true, false),
            "an edit has no kind"
        );
        // An extension's own dialog: only its text tells what it is about.
        let mut dialog = Ask {
            title: "Run this?".into(),
            detail: "sudo ls".into(),
            ..Ask::default()
        };
        a.mark(&mut dialog);
        assert!(!a.allows(&dialog, true));
    }

    #[test]
    fn a_command_that_only_commits() {
        for yes in [
            "git add -A",
            "cd /w && git add src/a.rs && git commit -q -m 'a; b'",
            "git -C /w commit -m x",
            "git commit -q -F - <<'E'\nIt's $(x)\nE",
            "git status --short | head -5",
            "git commit -m x 2>&1 | tail -3",
        ] {
            assert!(only_commits(yes), "{yes}");
        }
        for no in [
            "",
            "cargo test",
            "git push",
            "git add -A; make",
            "git -C /w push",
            "git commit -m \"$(cat x)\"",
            "git checkout .",
            "cd /w",
        ] {
            assert_eq!(only_commits(no), no == "cd /w", "{no}");
        }
    }
}
