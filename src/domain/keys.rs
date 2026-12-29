//! What the keys do in n8s's own panes, and how the user names them.
//!
//! A [`Verb`] is one thing a key asks for; `[keys]` in the configuration
//! gives it another key, `[screen_keys]` another alt+shift key, one that
//! tmux takes whichever program has the screen. Everything has a way without
//! them, the `?` menu included, so a terminal that takes a key for itself
//! costs no function.

use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Verb {
    Pane,
    Up,
    Down,
    Back,
    Forward,
    Waiting,
    Find,
    New,
    Close,
    Continue,
    Harness,
    Screen,
    Move,
    Rename,
    Undo,
    Stay,
    Yes,
    No,
    Never,
    YesChat,
    YesAll,
    YesKind,
    AutoOff,
    Option,
    View,
    List,
    Mode,
    Map,
    Stats,
    Bar,
    Menu,
    Quit,
}

/// Each verb, its name in `[keys]`, its key, and what the menu calls it.
const VERBS: [(Verb, &str, &str, &str); 32] = [
    (Verb::Pane, "pane", "Tab", "the other pane"),
    (Verb::Up, "up", "M-Up", "the chat above"),
    (Verb::Down, "down", "M-Down", "the chat below"),
    (Verb::Back, "back", "M-Left", "back to the chat before"),
    (Verb::Forward, "forward", "M-Right", "forward again"),
    (Verb::Waiting, "waiting", "M-w", "next chat that waits"),
    (Verb::Find, "find", "C-k", "find a chat"),
    (Verb::New, "new", "C-n", "new chat"),
    (Verb::Close, "close", "M-x", "close the chat"),
    (Verb::Continue, "continue", "M-c", "continue in a new chat"),
    (Verb::Harness, "harness", "M-h", "next harness"),
    (Verb::Screen, "screen", "M-r", "its own screen"),
    (Verb::Move, "move", "M-t", "move to a topic"),
    (Verb::Rename, "rename", "M-e", "rename the topic"),
    (Verb::Undo, "undo", "M-u", "undo the last regrouping"),
    (Verb::Stay, "stay", "", "keep the line here"),
    (Verb::Yes, "yes", "M-y", "yes, this time"),
    (Verb::No, "no", "M-n", "no"),
    (Verb::Never, "never", "M-q", "never ask this"),
    (Verb::YesChat, "yes_chat", "M-a", "yes to all of its turn"),
    (Verb::YesAll, "yes_all", "M-A", "yes in every chat"),
    (Verb::YesKind, "yes_kind", "M-g", "yes from now on"),
    (Verb::AutoOff, "auto_off", "M-o", "end every auto-yes"),
    (Verb::Option, "option", "M-1", "choose an answer"),
    (Verb::View, "view", "M-v", "show all it would do"),
    (Verb::List, "list", "M-l", "list all that waits"),
    (Verb::Mode, "mode", "M-m", "claude's auto mode"),
    (Verb::Map, "map", "M-M", "map on or off"),
    (Verb::Stats, "stats", "", "statistics on or off"),
    (Verb::Bar, "bar", "", "left pane on or off"),
    (Verb::Menu, "menu", "?", "all keys"),
    (Verb::Quit, "quit", "", "leave n8s"),
];

/// The first of the characters that stand for a verb between the panes. They
/// are for private use: no keyboard types them.
const SIGNS: u32 = 0xF500;

impl Verb {
    fn row(self) -> &'static (Verb, &'static str, &'static str, &'static str) {
        &VERBS[self as usize]
    }

    pub fn name(self) -> &'static str {
        self.row().1
    }

    pub fn says(self) -> &'static str {
        self.row().3
    }

    /// What one pane types into the other to ask for this, whatever its key.
    pub fn sign(self) -> char {
        self.sign_of(0)
    }

    /// The same for the answer `i`, from 0, when this is [`Verb::Option`].
    pub fn sign_of(self, i: usize) -> char {
        let at = if i == 0 { self as usize } else { VERBS.len() + i };
        char::from_u32(SIGNS + at as u32).expect("a private use character")
    }

    /// As [`Keys::verb`] says it.
    pub fn of_sign(c: char) -> Option<(Verb, usize)> {
        let at = u32::from(c).checked_sub(SIGNS)? as usize;
        match at.checked_sub(VERBS.len()) {
            Some(i @ 1..=8) => Some((Verb::Option, i)),
            Some(_) => None,
            None => VERBS.get(at).map(|v| (v.0, 0)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Code {
    Char(char),
    Up,
    Down,
    Left,
    Right,
    Tab,
    PageUp,
    PageDown,
    Home,
    End,
    F(u8),
}

/// A key as pressed. A letter is lower case, with `shift` for the upper one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub code: Code,
}

/// The names of tmux, and what the user reads.
const NAMES: [(Code, &str, &str); 9] = [
    (Code::Up, "Up", "↑"),
    (Code::Down, "Down", "↓"),
    (Code::Left, "Left", "←"),
    (Code::Right, "Right", "→"),
    (Code::Tab, "Tab", "tab"),
    (Code::PageUp, "PPage", "pgup"),
    (Code::PageDown, "NPage", "pgdn"),
    (Code::Home, "Home", "home"),
    (Code::End, "End", "end"),
];

impl Key {
    /// Reads a key as tmux names it: `M-x`, `C-k`, `M-S-Up`, `Tab`, `F2`.
    pub fn parse(text: &str) -> Option<Key> {
        let mut key = Key {
            ctrl: false,
            alt: false,
            shift: false,
            code: Code::Tab,
        };
        let mut rest = text;
        while rest.len() > 2 && rest.is_char_boundary(2) {
            match &rest[..2] {
                "C-" => key.ctrl = true,
                "M-" => key.alt = true,
                "S-" => key.shift = true,
                _ => break,
            }
            rest = &rest[2..];
        }
        let mut chars = rest.chars();
        key.code = match (chars.next()?, chars.next()) {
            (c, None) if !c.is_control() && c != ' ' => {
                key.shift |= c.is_ascii_uppercase();
                Code::Char(c.to_ascii_lowercase())
            }
            _ => match rest {
                "BTab" => {
                    key.shift = true;
                    Code::Tab
                }
                "PageUp" => Code::PageUp,
                "PageDown" => Code::PageDown,
                _ => match rest.strip_prefix('F').and_then(|n| n.parse().ok()) {
                    Some(n @ 1..=12) => Code::F(n),
                    _ => NAMES.iter().find(|n| n.1 == rest)?.0,
                },
            },
        };
        Some(key)
    }

    /// `alt+shift+x`.
    pub fn label(&self) -> String {
        let mut out = String::new();
        for (on, name) in [(self.ctrl, "ctrl+"), (self.alt, "alt+"), (self.shift, "shift+")] {
            if on {
                out.push_str(name);
            }
        }
        match self.code {
            Code::Char(c) => out.push(c),
            Code::F(n) => out.push_str(&format!("f{n}")),
            code => out.push_str(NAMES.iter().find(|n| n.0 == code).map_or("", |n| n.2)),
        }
        out
    }

    fn plain(&self) -> bool {
        !self.ctrl && !self.alt && !matches!(self.code, Code::Tab | Code::F(_))
    }

    /// Terminals send these as tab, enter, backspace and a line break.
    fn ambiguous(&self) -> bool {
        self.ctrl && !self.alt && matches!(self.code, Code::Char('i' | 'm' | 'h' | 'j' | '['))
    }
}

/// The keys tmux takes on every screen: the name in `[screen_keys]`, the
/// place in `tmux.conf`, the key.
const SCREEN: [(&str, &str, &str); 12] = [
    ("left", "@LEFT@", "M-S-Left"),
    ("right", "@RIGHT@", "M-S-Right"),
    ("up", "@UP@", "M-S-Up"),
    ("down", "@DOWN@", "M-S-Down"),
    ("new", "@NEW@", "M-N"),
    ("close", "@CLOSE@", "M-X"),
    ("continue", "@CONTINUE@", "M-C"),
    ("harness", "@HARNESS@", "M-H"),
    ("stay", "@STAY@", "M-S"),
    ("screen", "@SCREEN@", "M-R"),
    ("scroll", "@SCROLL@", "M-S-PPage"),
    ("bar", "@BAR_KEY@", "M-B"),
];

/// What `[keys]`, `[screen_keys]` and `focus_key` come to.
#[derive(Debug, Clone, PartialEq)]
pub struct Keys {
    own: BTreeMap<Verb, Key>,
    /// As tmux names them, in the order of `SCREEN`; empty for none.
    screen: Vec<String>,
}

impl Default for Keys {
    fn default() -> Keys {
        Keys::new(
            &BTreeMap::new(),
            &BTreeMap::new(),
            crate::domain::config::DEFAULT_FOCUS_KEY,
        )
        .expect("the default keys")
    }
}

impl Keys {
    pub fn new(own: &BTreeMap<String, String>, screen: &BTreeMap<String, String>, focus: &str) -> Result<Keys, String> {
        if let Some(name) = screen.keys().find(|n| !SCREEN.iter().any(|s| s.0 == *n)) {
            let all: Vec<&str> = SCREEN.iter().map(|s| s.0).collect();
            return Err(format!("[screen_keys] {name}: not one of {}", all.join(", ")));
        }
        if let Some(name) = own.keys().find(|n| !VERBS.iter().any(|v| v.1 == *n)) {
            let all: Vec<&str> = VERBS.iter().map(|v| v.1).collect();
            return Err(format!("[keys] {name}: not one of {}", all.join(", ")));
        }
        // Theirs first: a key the user gives away is no longer the default of
        // another one.
        let mut taken: BTreeMap<Key, String> = BTreeMap::new();
        if let Some(k) = Key::parse(focus) {
            taken.insert(k, "focus_key".into());
        }
        let mut on_screen = vec![String::new(); SCREEN.len()];
        for theirs in [true, false] {
            for (i, (name, _, default)) in SCREEN.iter().enumerate() {
                let given = screen.get(*name);
                if given.is_some() != theirs {
                    continue;
                }
                let text = given.map_or(*default, String::as_str);
                if text.is_empty() {
                    continue;
                }
                let place = format!("[screen_keys] {name}");
                let key = Key::parse(text)
                    .filter(|k| !k.plain() && !k.ambiguous())
                    .ok_or(format!("{place}: no key \"{text}\", or one without alt or ctrl"))?;
                match taken.get(&key) {
                    Some(other) if theirs => return Err(format!("{place}: {} is {other}", key.label())),
                    Some(_) => {}
                    None => {
                        taken.insert(key, place);
                        on_screen[i] = text.to_string();
                    }
                }
            }
        }
        let mut out = BTreeMap::new();
        for theirs in [true, false] {
            for (verb, name, default, _) in &VERBS {
                let given = own.get(*name);
                if given.is_some() != theirs {
                    continue;
                }
                let text = given.map_or(*default, String::as_str);
                if text.is_empty() {
                    continue;
                }
                let place = format!("[keys] {name}");
                let key = Key::parse(text)
                    .filter(|k| !k.ambiguous() && (!k.plain() || (*verb == Verb::Menu && is_mark(k))))
                    .ok_or(format!("{place}: no key \"{text}\", or one without alt or ctrl"))?;
                let mut keys = vec![key];
                if *verb == Verb::Option {
                    if key.code != Code::Char('1') {
                        return Err(format!("{place}: the key of the first answer, as M-1"));
                    }
                    keys = ('1'..='9')
                        .map(|c| Key {
                            code: Code::Char(c),
                            ..key
                        })
                        .collect();
                }
                let other = keys.iter().find_map(|k| taken.get(k));
                match other {
                    Some(other) if theirs => return Err(format!("{place}: {} is {other}", key.label())),
                    Some(_) => {}
                    None => {
                        taken.extend(keys.into_iter().map(|k| (k, place.clone())));
                        out.insert(*verb, key);
                    }
                }
            }
        }
        Ok(Keys {
            own: out,
            screen: on_screen,
        })
    }

    /// What this key asks for. For one of the model's options, also which,
    /// from 0.
    pub fn verb(&self, key: Key) -> Option<(Verb, usize)> {
        let first = self.own.get(&Verb::Option).copied();
        if let (Code::Char(c @ '1'..='9'), Some(first)) = (key.code, first)
            && key
                == (Key {
                    code: key.code,
                    ..first
                })
        {
            return Some((Verb::Option, c as usize - '1' as usize));
        }
        self.own.iter().find(|(_, k)| **k == key).map(|(v, _)| (*v, 0))
    }

    /// The key of `verb` as the user reads it: for one without a key, that of
    /// the menu, which has everything.
    pub fn label(&self, verb: Verb) -> String {
        self.key(verb).unwrap_or_else(|| {
            let menu = self.key(Verb::Menu).unwrap_or("?".into());
            format!("{menu} menu")
        })
    }

    /// The same, or none.
    pub fn key(&self, verb: Verb) -> Option<String> {
        match self.own.get(&verb) {
            Some(k) if verb == Verb::Option => Some(format!("{}…9", k.label())),
            Some(k) => Some(k.label()),
            None => self.on_screen(verb.name()),
        }
    }

    /// The key of the answer `i`, from 0.
    pub fn option(&self, i: usize) -> Option<String> {
        let first = *self.own.get(&Verb::Option)?;
        let code = Code::Char(char::from_digit(i as u32 + 1, 10)?);
        Some(Key { code, ..first }.label())
    }

    /// The alt+shift key of `name`.
    pub fn on_screen(&self, name: &str) -> Option<String> {
        let i = SCREEN.iter().position(|s| s.0 == name)?;
        Key::parse(&self.screen[i]).map(|k| k.label())
    }

    /// `tmux.conf` with these keys in their places. A verb without a key is
    /// bound to one no terminal sends, and a default not used any more is
    /// freed: the server may have it from an earlier start.
    pub fn fill(&self, conf: &str) -> String {
        let mut out = conf.to_string();
        let mut free = String::new();
        for (i, (_, place, default)) in SCREEN.iter().enumerate() {
            let key = match self.screen[i].as_str() {
                "" => format!("User{}", 900 + i),
                k => k.replace('"', "").replace('#', "\\#").replace(';', "\\;"),
            };
            out = out.replace(place, &key);
            if !self.screen.iter().any(|k| k == default) {
                free.push_str(&format!("unbind -qn {default}\n"));
            }
        }
        for v in &VERBS {
            out = out.replace(&format!("@SIGN:{}@", v.1), &v.0.sign().to_string());
        }
        let short = |name: &str, what: &str| self.on_screen(name).map(|k| format!("{k} {what}"));
        let bar = [
            ("new", "new"),
            ("close", "close"),
            ("continue", "continue"),
            ("screen", "timeline"),
            ("left", "left pane"),
            ("up", "chat above"),
        ];
        let bar: Vec<String> = bar.iter().filter_map(|(n, w)| short(n, w)).collect();
        out.replace("@BAR@", &quiet(&bar.join(" · "))).replace("@FREE@", &free)
    }
}

/// A sign that can be typed alone, in an empty input.
fn is_mark(k: &Key) -> bool {
    matches!(k.code, Code::Char(c) if !c.is_alphanumeric())
}

/// `text` without what a tmux format would read as its own.
pub fn quiet(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '#' | '{' | '}' | ',' | '\''))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(all: &[(&str, &str)]) -> BTreeMap<String, String> {
        all.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn keys(own: &[(&str, &str)], screen: &[(&str, &str)]) -> Result<Keys, String> {
        Keys::new(&map(own), &map(screen), "M-s")
    }

    fn at(k: &Keys, key: &str) -> Option<Verb> {
        k.verb(Key::parse(key).unwrap()).map(|v| v.0)
    }

    #[test]
    fn the_table_is_in_the_order_of_the_verbs_and_the_defaults_do_not_clash() {
        let k = Keys::default();
        for (i, (verb, name, default, _)) in VERBS.iter().enumerate() {
            assert_eq!((*verb as usize, verb.name()), (i, *name));
            assert_eq!(Verb::of_sign(verb.sign()), Some((*verb, 0)));
            assert_eq!(k.own.contains_key(verb), !default.is_empty(), "{name}");
        }
        assert!(k.screen.iter().all(|s| !s.is_empty()));
        assert_eq!(Verb::of_sign('x'), None);
        assert_eq!(Verb::of_sign(Verb::Option.sign_of(8)), Some((Verb::Option, 8)));
        assert_eq!(Verb::of_sign(Verb::Option.sign_of(9)), None);
    }

    #[test]
    fn keys_are_read_as_tmux_names_them() {
        let label = |t: &str| Key::parse(t).map(|k| k.label());
        assert_eq!(label("M-X").as_deref(), Some("alt+shift+x"));
        assert_eq!(label("M-S-PPage").as_deref(), Some("alt+shift+pgup"));
        assert_eq!(label("C-k").as_deref(), Some("ctrl+k"));
        assert_eq!(label("F2").as_deref(), Some("f2"));
        assert_eq!((label("M-"), label("Foo"), label("")), (None, None, None));
    }

    #[test]
    fn a_key_can_be_changed_taken_from_another_verb_or_left_out() {
        let k = keys(&[("find", "M-x"), ("map", "")], &[]).unwrap();
        assert_eq!(
            (at(&k, "M-x"), at(&k, "C-k"), at(&k, "M-M")),
            (Some(Verb::Find), None, None)
        );
        assert_eq!(k.label(Verb::Find), "alt+x");
        assert_eq!(k.label(Verb::Close), "alt+shift+x", "the other key it has");
        assert_eq!(k.label(Verb::Map), "? menu");
        let k = keys(&[("option", "C-1")], &[]).unwrap();
        assert_eq!(k.verb(Key::parse("C-3").unwrap()), Some((Verb::Option, 2)));
        assert_eq!(at(&k, "M-3"), None);
    }

    #[test]
    fn what_cannot_be_a_shortcut_is_refused_and_says_why() {
        for (own, screen, says) in [
            (("find", "x"), None, "[keys] find"),
            (("find", "C-i"), None, "[keys] find"),
            (("found", "M-f"), None, "not one of"),
            (("find", "M-X"), None, "is [screen_keys] close"),
            (("find", "M-s"), None, "is focus_key"),
            (("option", "M-z"), None, "first answer"),
            (("find", "C-k"), Some(("closed", "M-X")), "not one of"),
            (("find", "C-k"), Some(("close", "x")), "[screen_keys] close"),
        ] {
            let e = keys(&[own], &screen.into_iter().collect::<Vec<_>>()).unwrap_err();
            assert!(e.contains(says), "{e}");
        }
        let e = keys(&[("find", "M-f"), ("close", "M-f")], &[]).unwrap_err();
        assert!(e.contains("alt+f is [keys] find"), "{e}");
        assert!(keys(&[("find", "M-X")], &[("close", "")]).is_ok(), "given away");
    }

    #[test]
    fn the_tmux_file_gets_the_keys_and_frees_the_old_ones() {
        let conf = "@FREE@bind -n @CLOSE@ x '@SIGN:close@'\nbind -n @NEW@ y\n@BAR@";
        let out = keys(&[], &[("close", "M-Q"), ("new", "")]).unwrap().fill(conf);
        let sign = Verb::Close.sign();
        assert!(
            out.contains(&format!("bind -n M-Q x '{sign}'\nbind -n User904 y")),
            "{out}"
        );
        assert!(
            out.contains("unbind -qn M-X\n") && out.contains("unbind -qn M-N\n"),
            "{out}"
        );
        assert!(
            !out.contains("unbind -qn M-C") && out.contains("alt+shift+q close"),
            "{out}"
        );
    }
}
