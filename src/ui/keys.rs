//! The keyboard of n8s's own panes: what a key pressed there asks for, and
//! how a pane asks the left one to do it.

use crate::app::ctx::Ctx;
use crate::app::left;
use crate::app::tmux::KEYS;
use crate::domain::keys::{Code, Key, Keys, Verb, quiet};
use anyhow::Result;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::time::{Duration, Instant};

const REFRESH: Duration = Duration::from_secs(1);

/// What a key asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Asked {
    pub verb: Verb,
    /// Which answer, from 0, of [`Verb::Option`].
    pub i: usize,
    /// Another pane or tmux asked, not a key pressed here.
    pub sign: bool,
}

fn read(k: &KeyEvent) -> Option<Key> {
    let mut shift = k.modifiers.contains(KeyModifiers::SHIFT);
    let code = match k.code {
        KeyCode::Char(c) => {
            shift = c.is_uppercase() || (shift && c.is_alphabetic());
            Code::Char(c.to_ascii_lowercase())
        }
        KeyCode::Up => Code::Up,
        KeyCode::Down => Code::Down,
        KeyCode::Left => Code::Left,
        KeyCode::Right => Code::Right,
        KeyCode::Tab => Code::Tab,
        KeyCode::BackTab => {
            shift = true;
            Code::Tab
        }
        KeyCode::PageUp => Code::PageUp,
        KeyCode::PageDown => Code::PageDown,
        KeyCode::Home => Code::Home,
        KeyCode::End => Code::End,
        KeyCode::F(n) => Code::F(n),
        _ => return None,
    };
    Some(Key {
        ctrl: k.modifiers.contains(KeyModifiers::CONTROL),
        alt: k.modifiers.contains(KeyModifiers::ALT),
        shift,
        code,
    })
}

/// None for a key that only types or moves. `typing`: a sign that is a
/// shortcut, as `?`, is text now.
pub fn asked(keys: &Keys, k: &KeyEvent, typing: bool) -> Option<Asked> {
    if k.kind == KeyEventKind::Release {
        return None;
    }
    if let KeyCode::Char(c) = k.code
        && let Some((verb, i)) = Verb::of_sign(c)
    {
        return Some(Asked { verb, i, sign: true });
    }
    let key = read(k)?;
    let types = matches!(key.code, Code::Char(_)) && !key.ctrl && !key.alt;
    let (verb, i) = keys.verb(key).filter(|_| !(types && typing))?;
    Some(Asked { verb, i, sign: false })
}

/// The same for the prompt, whose ctrl+k cuts the line when there is text and
/// finds a chat when there is none. On another key, `find` always finds.
pub fn asked_typing(keys: &Keys, k: &KeyEvent, typing: bool) -> Option<Asked> {
    let cuts = typing && k.code == KeyCode::Char('k') && k.modifiers == KeyModifiers::CONTROL;
    asked(keys, k, typing).filter(|a| !(cuts && a.verb == Verb::Find))
}

/// Has the left pane do it. It gets the keyboard for what goes on there.
pub fn pass(ctx: &Ctx, verb: Verb, i: usize) -> Result<()> {
    let Some(ws) = ctx.tmux.workspace()? else { return Ok(()) };
    if matches!(verb, Verb::Pane | Verb::Find | Verb::Move | Verb::Rename | Verb::Menu) {
        left::select(ctx)?;
    }
    if verb == Verb::Pane {
        return Ok(());
    }
    ctx.tmux.sign(&ws.sidebar, verb, i)
}

/// The shortcuts, read again each second.
#[derive(Default)]
pub struct Fresh {
    pub keys: Keys,
    read: Option<Instant>,
    wrong: String,
}

impl Fresh {
    /// Wrong ones are told once, and the ones before stay.
    pub fn read(&mut self, ctx: &Ctx) -> Option<String> {
        if self.read.is_some_and(|t| t.elapsed() < REFRESH) {
            return None;
        }
        self.read = Some(Instant::now());
        match ctx.keys() {
            Ok(k) => {
                self.keys = k;
                self.wrong.clear();
                None
            }
            Err(e) => {
                let e = format!("{e:#}");
                (e != self.wrong).then(|| {
                    self.wrong.clone_from(&e);
                    e
                })
            }
        }
    }
}

/// This pane's part of the key bar, written when it changes.
#[derive(Default)]
pub struct Bar(String);

impl Bar {
    pub fn show(&mut self, ctx: &Ctx, items: &[String]) {
        let text = quiet(&items.join(" · "));
        if text != self.0
            && let Ok(me) = std::env::var("TMUX_PANE")
            && ctx.tmux.set(&me, KEYS, &text).is_ok()
        {
            self.0 = text;
        }
    }
}

/// `alt+x close`, for the key bar; nothing for a verb without a key.
pub fn tip(keys: &Keys, verb: Verb, what: &str) -> Option<String> {
    keys.key(verb).map(|k| format!("{k} {what}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_the_same_however_the_terminal_says_shift() {
        let keys = Keys::default();
        let at = |code, m| asked(&keys, &KeyEvent::new(code, m), false).map(|a| a.verb);
        let (alt, shift) = (KeyModifiers::ALT, KeyModifiers::SHIFT);
        assert_eq!(at(KeyCode::Char('M'), alt), Some(Verb::Map));
        assert_eq!(at(KeyCode::Char('m'), alt | shift), Some(Verb::Map));
        assert_eq!(at(KeyCode::Char('m'), alt), Some(Verb::Mode));
        assert_eq!(at(KeyCode::Char('?'), shift), Some(Verb::Menu));
        assert_eq!(at(KeyCode::Tab, KeyModifiers::NONE), Some(Verb::Pane));
        assert_eq!(at(KeyCode::BackTab, shift), None);
        assert_eq!(at(KeyCode::Char('x'), KeyModifiers::NONE), None);
        let mark = KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE);
        assert_eq!(asked(&keys, &mark, true), None, "it is typed");
        let sign = KeyEvent::new(KeyCode::Char(Verb::Option.sign_of(2)), KeyModifiers::NONE);
        assert_eq!(
            asked(&keys, &sign, true),
            Some(Asked {
                verb: Verb::Option,
                i: 2,
                sign: true
            })
        );
    }

    #[test]
    fn ctrl_k_finds_only_from_an_empty_prompt_unless_it_was_given_away() {
        let k = KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL);
        let at = |keys: &Keys, typing| asked_typing(keys, &k, typing).map(|a| a.verb);
        assert_eq!(at(&Keys::default(), false), Some(Verb::Find));
        assert_eq!(at(&Keys::default(), true), None);
        let own = [("map".to_string(), "C-k".to_string())].into();
        let theirs = Keys::new(&own, &Default::default(), "M-s").unwrap();
        assert_eq!(at(&theirs, true), Some(Verb::Map));
    }
}
