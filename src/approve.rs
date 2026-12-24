//! Which permissions n8s answers itself (The composer, point 16): under a
//! chat's auto-yes, or by a kind of command approved for the whole project.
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

use crate::drive::Ask;
use crate::nitty::Store;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

/// The project's lasting approvals, under `.nanonities/`.
const FILE: &str = "approvals.toml";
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
    fs::write(&tmp, format!("{HEAD}{}", toml::to_string_pretty(&s)?)).with_context(|| format!("writing {}", tmp.display()))?;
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
    change(store, |all| if all.remove(kind) { Ok(()) } else { bail!("no approval `{kind}`") })
}

impl Approvals {
    pub fn new(store: &Store) -> Approvals {
        let mut a = Approvals { root: store.root.clone(), path: store.dir().join(FILE), stamp: None, commands: BTreeSet::new() };
        a.refresh();
        a
    }

    /// Reads the file again if it changed; whether it did. One that cannot
    /// be read approves nothing.
    pub fn refresh(&mut self) -> bool {
        let stamp = fs::metadata(&self.path).ok().map(|m| (m.ino(), m.len(), m.modified().ok()));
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
            ask.kinds = ask.command.as_deref().and_then(kinds).unwrap_or_default();
        }
    }

    /// Whether a marked ask is answered with a yes, without the user.
    pub fn allows(&self, ask: &Ask, auto: bool) -> bool {
        if !ask.questions.is_empty() || ask.personal || ask.always_asked.is_some() {
            return false;
        }
        auto || (!ask.kinds.is_empty() && ask.kinds.iter().all(|k| self.commands.contains(k)))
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
}

/// A command split at `;`, `&&`, `|` and the like.
#[derive(Debug, Default)]
struct Parsed {
    /// Each part, and those inside its substitutions.
    parts: Vec<Vec<Word>>,
    /// All of it is plain: words, and what joins the parts.
    plain: bool,
}

/// None for what is not understood at all: an open quote, a heredoc.
fn parse(text: &str) -> Option<Parsed> {
    parse_at(text, 0)
}

fn parse_at(text: &str, depth: usize) -> Option<Parsed> {
    if depth > 8 {
        return None;
    }
    let c: Vec<char> = text.chars().collect();
    let mut p = Parsed { plain: true, ..Parsed::default() };
    let mut part: Vec<Word> = Vec::new();
    let mut word: Option<Word> = None;
    let mut inner: Vec<String> = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let next = c.get(i + 1).copied();
        match c[i] {
            ' ' | '\t' => part.extend(word.take()),
            '\n' | ';' | '&' | '|' | '(' | ')' if !(c[i] == '&' && next == Some('>')) => {
                part.extend(word.take());
                p.parts.push(std::mem::take(&mut part));
                p.plain &= !matches!(c[i], '(' | ')');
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
                        '$' | '`' => i = expansion(&c, i, w, &mut inner)?,
                        x => w.text.push(x),
                    }
                    i += 1;
                }
            }
            '$' | '`' => i = expansion(&c, i, word.get_or_insert_default(), &mut inner)?,
            '<' if next == Some('<') => return None,
            '<' | '>' if next == Some('(') => {
                let end = closing(&c, i + 1)?;
                inner.push(c[i + 2..end].iter().collect());
                word.get_or_insert_default().dynamic = true;
                i = end;
            }
            '<' | '>' | '&' => {
                // The number before it is the stream's, not a word.
                if word.as_ref().is_some_and(|w| w.dynamic || !w.text.chars().all(|c| c.is_ascii_digit())) {
                    part.extend(word.take());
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
                let from = i + 1;
                while c.get(i + 1).is_some_and(|c| !c.is_whitespace() && !matches!(c, ';' | '&' | '|' | '<' | '>' | '(' | ')')) {
                    i += 1;
                }
                let to: String = c[from..=i].iter().collect();
                let harmless = if stream { !to.is_empty() && to.chars().all(|c| c.is_ascii_digit() || c == '-') } else { out && to == "/dev/null" };
                p.plain &= harmless;
                // A name in quotes may go on after a space: not followed.
                if to.is_empty() || to.contains(['"', '\'', '\\', '`', '$']) {
                    return None;
                }
            }
            '\r' | '\0' => return None,
            x => {
                let first = word.is_none();
                let w = word.get_or_insert_default();
                w.dynamic |= x == '{' || (first && x == '~');
                w.glob |= matches!(x, '*' | '?' | '[');
                w.text.push(x);
            }
        }
        i += 1;
    }
    part.extend(word);
    p.parts.push(part);
    p.parts.retain(|p| !p.is_empty());
    p.plain &= inner.is_empty() && p.parts.iter().flatten().all(|w| !w.dynamic);
    for text in inner {
        p.parts.extend(parse_at(&text, depth + 1)?.parts);
    }
    Some(p)
}

/// What starts at `$` or at a backquote: the commands in it go to `inner`.
/// Returns its last character's place.
fn expansion(c: &[char], i: usize, w: &mut Word, inner: &mut Vec<String>) -> Option<usize> {
    let next = c.get(i + 1).copied();
    if c[i] == '`' {
        let end = i + 1 + c[i + 1..].iter().position(|c| *c == '`')?;
        inner.push(c[i + 1..end].iter().collect());
        w.dynamic = true;
        return Some(end);
    }
    match next {
        Some('(') => {
            let end = closing(c, i + 1)?;
            inner.push(c[i + 2..end].iter().collect());
            w.dynamic = true;
            Some(end)
        }
        // `${x:-$(…)}` is not followed.
        Some('{') => {
            let end = i + c[i..].iter().position(|c| *c == '}')?;
            if c[i..end].iter().any(|c| matches!(c, '(' | '`')) {
                return None;
            }
            w.dynamic = true;
            Some(end)
        }
        // Text with its own escapes.
        Some('\'' | '"') => None,
        Some(n) if n.is_alphanumeric() || "_@*#?$!-".contains(n) => {
            w.dynamic = true;
            Some(i + 1)
        }
        _ => {
            w.text.push('$');
            Some(i)
        }
    }
}

/// The bracket that closes the one at `i`.
fn closing(c: &[char], i: usize) -> Option<usize> {
    let (mut open, mut quote, mut at) = (0, None, i);
    while at < c.len() {
        match (c[at], quote) {
            ('\\', q) if q != Some('\'') => at += 1,
            (q, Some(o)) if q == o => quote = None,
            (_, Some(_)) => {}
            (q @ ('\'' | '"'), None) => quote = Some(q),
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
    w.split_once('=').is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !n.starts_with(|c: char| c.is_ascii_digit()))
}

/// Words of the shell's own that stand before a command.
const KEYWORDS: [&str; 11] = ["if", "then", "else", "elif", "do", "while", "until", "!", "{", "}", "time"];
/// Programs that run what they are given.
const RUNNERS: [&str; 37] = [
    "sh", "bash", "zsh", "dash", "fish", "ksh", "eval", "exec", "command", "builtin", "source", ".", "env", "xargs", "nohup", "timeout", "nice", "ionice", "setsid",
    "stdbuf", "script", "watch", "parallel", "find", "fd", "ssh", "su", "runuser", "chroot", "unshare", "docker", "podman", "kubectl", "tmux", "trap", "busybox", "flock",
];

/// What in this command is asked whatever was approved: `git push`, `sudo`,
/// or `rm -r` outside `root`, where the command starts.
pub fn always_asked(text: &str, root: &Path) -> Option<String> {
    let Some(p) = parse(text) else { return loose(text) };
    // Where `cd` went; none when that is not known.
    let mut cwd = Some(root.to_path_buf());
    for part in &p.parts {
        let words: Vec<&Word> = part.iter().skip_while(|w| !w.dynamic && KEYWORDS.contains(&w.text.as_str()) || is_assignment(&w.text)).collect();
        let Some((program, args)) = words.split_first() else { continue };
        if program.dynamic || program.glob {
            return Some("a command whose name is not known before it runs".into());
        }
        let found = match base(&program.text) {
            "sudo" | "doas" => Some("sudo".into()),
            "git" => pushes(args),
            "rm" => removes(args, cwd.as_deref(), root),
            "cd" | "pushd" | "popd" => {
                cwd = match args {
                    [to] if !to.dynamic && !to.glob && !to.text.starts_with('-') => cwd.as_deref().map(|c| resolve(c, &to.text)),
                    _ => None,
                };
                None
            }
            b if RUNNERS.contains(&b) => loose(&args.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join("\n")),
            _ => None,
        };
        if found.is_some() {
            return found;
        }
    }
    None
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
    const GIT: [&str; 9] = ["add", "commit", "status", "diff", "log", "show", "rm", "mv", "rev-parse"];
    let commits = |part: &Vec<Word>| {
        let words: Vec<&str> = part.iter().map(|w| w.text.as_str()).collect();
        match words[..] {
            ["cd" | "head" | "tail", ..] | ["git", "-C", _, ..] if words[0] != "git" || words.get(3).is_some_and(|c| GIT.contains(c)) => true,
            ["git", c, ..] => GIT.contains(&c),
            _ => false,
        }
    };
    parse(text).is_some_and(|p| {
        let mut parts = p.parts.iter().filter(|p| !p.is_empty()).peekable();
        parts.peek().is_some() && parts.all(commits)
    })
}

/// Whether git's own command, after its options, is `push`.
fn pushes(args: &[&Word]) -> Option<String> {
    let mut rest = args.iter();
    while let Some(w) = rest.next() {
        match w.text.as_str() {
            _ if w.dynamic && !w.text.starts_with('-') => return Some("a git command that is not known before it runs".into()),
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--exec-path" | "--config-env" | "--super-prefix" => drop(rest.next()),
            o if o.starts_with('-') => {}
            "push" | "send-pack" => return Some("git push".into()),
            // `git subtree push`, `git submodule foreach git push`.
            "subtree" | "submodule" | "stash" | "lfs" | "svn" | "bisect" | "rebase" => {
                // `git stash push` stays here.
                let deeper = w.text != "stash" && args.iter().any(|a| a.text.split(|c: char| !c.is_ascii_alphanumeric()).any(|p| p == "push"));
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
            let inside = !w.dynamic && cwd.map(|c| resolve(c, &w.text)).is_some_and(|p| is_inside(&p, root));
            if !inside {
                return Some("rm -r outside the project".into());
            }
        }
    }
    // Its targets come from elsewhere.
    (!any).then(|| "rm -r outside the project".into())
}

/// `to` from `cwd`, by the text alone.
fn resolve(cwd: &Path, to: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for part in cwd.join(to).components() {
        match part {
            Component::ParentDir => drop(out.pop()),
            Component::CurDir => {}
            p => out.push(p),
        }
    }
    out
}

/// Below `root`: not the root itself, nor a pattern that may be all of it.
fn is_inside(path: &Path, root: &Path) -> bool {
    path.strip_prefix(root).is_ok_and(|p| p.components().next().is_some_and(|c| !c.as_os_str().to_string_lossy().contains(['*', '?', '['])))
}

/// The same question for text that is not understood: words that look like
/// it are enough.
fn loose(text: &str) -> Option<String> {
    let words: Vec<&str> = text.split(|c: char| !(c.is_alphanumeric() || "_-./".contains(c))).filter(|w| !w.is_empty()).map(base).collect();
    if words.iter().any(|w| matches!(*w, "sudo" | "doas")) {
        return Some("sudo".into());
    }
    let after = |first: &str| words.iter().position(|w| *w == first).map(|i| &words[i + 1..]);
    if after("git").is_some_and(|w| w.contains(&"push")) {
        return Some("git push".into());
    }
    after("rm").is_some_and(|w| w.iter().any(|w| is_recursive(w))).then(|| "rm -r outside the project".into())
}

/// Programs whose first word after the name says what they do.
const WITH_COMMANDS: [&str; 24] = [
    "cargo", "git", "npm", "pnpm", "yarn", "bun", "go", "rustup", "gh", "docker", "podman", "kubectl", "pip", "pip3", "uv", "poetry", "brew", "systemctl", "apt", "pacman",
    "dotnet", "mix", "terraform", "n8s",
];
/// Programs that run the file they are given.
const INTERPRETERS: [&str; 13] = ["python", "python3", "node", "ruby", "perl", "php", "lua", "deno", "bash", "sh", "zsh", "fish", "Rscript"];

/// The kinds of command in `text`, one per part (`cargo test`), which alt+g
/// approves together. None when any part cannot be approved for good.
pub fn kinds(text: &str) -> Option<Vec<String>> {
    let p = parse(text).filter(|p| p.plain)?;
    let mut out: Vec<String> = Vec::new();
    for part in &p.parts {
        let k = kind(part)?;
        if !out.contains(&k) {
            out.push(k);
        }
    }
    (!out.is_empty()).then_some(out)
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
    let name = |w: &&str| w.starts_with(|c: char| c.is_ascii_lowercase()) && w.chars().all(|c| c.is_ascii_alphanumeric() || "-_:.".contains(c));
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
            ("npm" | "pnpm" | "yarn" | "bun", "run") | ("docker" | "podman", "compose") | ("gh", _) | ("git", "stash" | "remote" | "worktree") => {
                kind.push(args.get(1).filter(|w| name(w))?);
            }
            // These run a program of any kind.
            ("docker" | "podman" | "kubectl", "run" | "exec") | ("uv" | "poetry", "run") | ("npm" | "pnpm" | "yarn", "exec" | "dlx") | ("git", "submodule" | "bisect" | "rebase") | ("n8s", "lock" | "approvals") => return None,
            _ => {}
        }
    } else if b == "sed" && args.iter().any(|a| a.starts_with("-i") || a.starts_with("--in-place")) {
        kind.push("-i");
    } else if b == "find" && !args.iter().any(|a| ["-exec", "-ok", "-delete", "-fprint", "-fls"].iter().any(|x| a.starts_with(x))) {
        // It only looks.
    } else if RUNNERS.contains(&b) || KEYWORDS.contains(program) || matches!(b, "sudo" | "doas" | "for" | "case" | "function" | "select" | "[[" | "alias" | "export" | "set") {
        return None;
    }
    // Written as it is typed, so that two kinds never look the same.
    let safe = |w: &&str| !w.is_empty() && w.chars().all(|c| c.is_ascii_alphanumeric() || "_-./:+=@%,[".contains(c));
    let globbed = part.iter().any(|w| w.glob && w.text != "[" && kind.contains(&w.text.as_str()));
    (!globbed && kind.iter().all(safe)).then(|| kind.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drive::Question;

    fn k(text: &str) -> Option<String> {
        kinds(text).map(|k| k.join(" + "))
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
        assert_eq!(k("cd a && cargo test 2>&1 | tail -5; cargo test --lib").as_deref(), Some("cd + cargo test + tail"));
        assert_eq!(k("ls\nrm b").as_deref(), Some("ls + rm"));
        assert_eq!(k("ls & rm b").as_deref(), Some("ls + rm"));
        assert_eq!(k("ls &>/dev/null").as_deref(), Some("ls"));
        assert_eq!(k("cargo \\\n  test").as_deref(), Some("cargo test"));
    }

    #[test]
    fn what_is_not_understood_whole_has_no_kind() {
        for text in [
            "", "echo $(rm b)", "echo `rm b`", "echo \"$(rm b)\"", "cat <(ls)", "ls $X", "ls \"$X\"", "$X test", "ls > out", "ls >> out", "ls >| out", "ls 2>err", "ls &> out", "wc < in",
            "cat <<E\nx\nE", "echo 'open", "echo \"open", "(ls)", "if true; then ls; fi", "for i in a; do ls; done", "{ ls; }", "sh -c 'ls'", "bash -c ls", "eval ls", "env ls", "xargs ls",
            "ssh h ls", "find . -delete", "find . -exec rm {} +", "sudo ls", "python3 -c 'x'", "python3", "python3 -", "cargo +nightly test", "git -c core.pager=x log", "docker run x", "uv run x",
            "ca{r,t} x", "ls {a,b}", "c* x", "'my tool' x", "ls\r", "ls $'a'", "npx -y x", "time ls", "ls > /dev/nullx", "ls >& out", "ls 2>\"/dev/null\"x", "ls \\", "ls > /dev/null/../x",
        ] {
            assert_eq!(k(text), None, "{text:?}");
        }
    }

    #[test]
    fn git_push_sudo_and_rm_r_outside_are_always_asked() {
        for text in [
            "git push", "git -C x push", "git -c a=b --no-pager push origin", "/usr/bin/git push", "g\\it push", "'git' \"push\"", "X=1 git push", "cargo test && git push", "ls; (git push)",
            "echo $(git push)", "echo \"`git push`\"", "cat <(git push)", "if true; then git push; fi", "! git push", "git $X", "$X push", "sh -c 'git push'", "xargs git push", "timeout 5 git push",
            "git subtree push", "git submodule foreach 'git push'", "cat <<E | sh\ngit push\nE", "sudo ls", "ls | sudo tee x", "env sudo ls", "FOO=1 sudo ls", "while true; do sudo ls; done",
            "rm -r /etc/x", "rm -fr ../x", "rm -rf ~/x", "rm -rf $X", "rm -Rf \"$X/y\"", "rm --recursive /x", "rm --rec /x", "rm /x -r", "rm -v -f -r /x", "rm -rf", "rm -r -- /x", "rm -rf .",
            "rm -rf /p", "rm -rf /p/", "rm -rf *", "rm -rf a/..", "rm -rf a /x", "rm -rf /pp/x", "\\rm -rf /x", "/bin/rm -rf /x", "cd / && rm -rf etc", "cd $X; rm -rf a", "cd && rm -rf a",
            "find / -name x | xargs rm -rf", "find . -exec rm -r {} ;", "bash -c \"rm -rf /x\"", "rm $FLAGS /x", "python3 - <<'E'\nos.system('rm -rf /x')\nE", "rm {-rf,/x}",
        ] {
            assert!(asked(text), "{text:?}");
        }
        for text in [
            "git status", "git commit -m 'git push later'", "git stash push", "git log push", "git -C push status", "echo sudo", "grep -rn 'rm -rf /' src", "rm a", "rm -f /x", "rm -rf target",
            "rm -rf ./a/b /p/c", "rm -rf a/*", "cd a && rm -rf b", "cd a && rm -rf ../b", "cd /p/a; rm -r b", "ls $(pwd) > out", "cat <<E > doc\nhello\nE", "find . -name x", "for i in a b; do ls $i; done",
            "sh -c 'ls -r'", "echo a#b; ls",
        ] {
            assert_eq!(always_asked(text, Path::new("/p")), None, "{text:?}");
        }
    }

    #[test]
    fn the_gate_asks_or_says_nothing() {
        let root = Some(Path::new("/p"));
        let call = |c: &str| serde_json::json!({ "hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": { "command": c } }).to_string();
        let why = |raw: &str, root| {
            gate(raw, root).map(|out| {
                let v: serde_json::Value = serde_json::from_str(&out).unwrap();
                let h = &v["hookSpecificOutput"];
                assert_eq!((h["hookEventName"].as_str(), h["permissionDecision"].as_str()), (Some("PreToolUse"), Some("ask")));
                h["permissionDecisionReason"].as_str().unwrap().to_string()
            })
        };
        for (command, reason) in [
            ("cargo test && git push", Some("always asked: git push")),
            ("sudo -n true", Some("always asked: sudo")),
            ("rm -r /tmp/x", Some("always asked: rm -r outside the project")),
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
        let mut ask = Ask { wants: "run a command".into(), command: Some(command.into()), lasting: true, ..Ask::default() };
        a.mark(&mut ask);
        ask
    }

    #[test]
    fn the_file_is_shared_and_every_part_must_be_in_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let mut a = Approvals::new(&store);
        let test = marked(&a, "cargo test --lib");
        assert_eq!((test.kinds.clone(), a.allows(&test, false), a.allows(&test, true)), (vec!["cargo test".to_string()], false, true));
        assert!(!a.refresh());
        add(&store, &test.kinds).unwrap();
        add(&store, &["ls".to_string()]).unwrap();
        assert!(a.refresh() && !a.refresh());
        assert!(a.allows(&test, false) && a.allows(&marked(&a, "ls -l && cargo test"), false));
        assert!(!a.allows(&marked(&a, "ls -l && cargo run"), false), "one part is not approved");
        assert!(!a.allows(&marked(&a, "ls $(cargo test)"), false));
        // Neither one covers what is always asked.
        add(&store, &["git push".to_string(), "sudo".to_string(), "sudo ls".to_string()]).unwrap();
        a.refresh();
        for text in ["ls && git push", "git push", "sudo ls"] {
            let ask = marked(&a, text);
            assert!(ask.always_asked.is_some() && ask.kinds.is_empty() && !a.allows(&ask, true) && !a.allows(&ask, false), "{text}");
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
    fn questions_and_plans_are_never_answered() {
        let dir = tempfile::tempdir().unwrap();
        let a = Approvals::new(&Store::init(dir.path()).unwrap());
        let question = Ask { questions: vec![Question::default()], ..Ask::default() };
        let plan = Ask { personal: true, ..Ask::default() };
        assert!(!a.allows(&question, true) && !a.allows(&plan, true));
        let edit = Ask { wants: "edit /p/a".into(), detail: "+ git push".into(), ..Ask::default() };
        let mut e = edit.clone();
        a.mark(&mut e);
        assert_eq!((&e, a.allows(&e, true), a.allows(&e, false)), (&edit, true, false), "an edit has no kind");
        // An extension's own dialog: only its text tells what it is about.
        let mut dialog = Ask { title: "Run this?".into(), detail: "sudo ls".into(), ..Ask::default() };
        a.mark(&mut dialog);
        assert!(!a.allows(&dialog, true));
    }

    #[test]
    fn a_command_that_only_commits() {
        for yes in ["git add -A", "cd /w && git add src/a.rs && git commit -q -m 'a; b'", "git -C /w commit -m x", "git status --short | head -5", "git commit -m x 2>&1 | tail -3"] {
            assert!(only_commits(yes), "{yes}");
        }
        for no in ["", "cargo test", "git push", "git add -A; make", "git -C /w push", "git commit -m \"$(cat x)\"", "git checkout .", "cd /w"] {
            assert_eq!(only_commits(no), no == "cd /w", "{no}");
        }
    }
}
