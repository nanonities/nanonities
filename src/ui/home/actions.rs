//! The menu of all actions, and what each of them does here or asks for.

use super::Home;
use super::asks::Key;
use super::input::Action;
use super::known::ChatSnapshot;
use crate::app::fallback::{Choice, Offer};
use crate::app::target::Target;
use crate::domain::harness::Harness;
use crate::domain::keys::Verb;
use crate::domain::nitty::{NittyId, State};
use crate::domain::shift::WAIT;
use crate::harness::driver::Answer;
use crate::ui::keys::tip;
use crate::ui::menu::{Item, Menu, Picked};
use std::time::Instant;

/// The `?` menu, and what was asked when it opened: its answers are for that,
/// with so many of its questions replied to.
pub(super) struct Opened {
    pub(super) menu: Menu,
    ask: Option<(Key, usize)>,
    offer: Option<Offer>,
}

impl Home {
    /// The key of `v` as the user reads it.
    pub(super) fn label(&self, v: Verb) -> String {
        self.keys.label(v)
    }

    /// Whether a line waits, and can still stay where it was written.
    pub(super) fn stays(&self) -> bool {
        if self.held_since.is_some_and(|at| at.elapsed() < WAIT) {
            return true;
        }
        match self.destination() {
            Target::New { .. } => self.new_waits,
            Target::Chat(id) => self.held.iter().any(|h| self.app.flows.together(*h, id)),
        }
    }

    /// The ask on screen and how many of its questions have a reply.
    pub(super) fn asked_now(&self) -> Option<(Key, usize)> {
        self.asked.as_ref().map(|(k, _, replies)| (k.clone(), replies.len()))
    }

    /// The menu of all actions: what is asked comes first.
    pub(super) fn open_menu(&mut self, back: bool) {
        self.sync(Instant::now());
        let keys = &self.keys;
        let item = |v| Item::new(keys, v);
        let mut first = Vec::new();
        if let Some(q) = self.question() {
            let options = q.options.iter().take(9).enumerate();
            first.extend(options.map(|(i, (label, _))| Item::option(keys, i, label)));
            first.push(item(Verb::No));
        } else if let Some((id, a)) = self.permission() {
            first.extend([item(Verb::Yes), item(Verb::YesChat)]);
            if self.others_run(id) {
                first.push(item(Verb::YesAll));
            }
            if !a.kinds.is_empty() {
                first.push(item(Verb::YesKind));
            }
            first.push(item(Verb::No));
            if !a.detail.trim().is_empty() {
                first.push(item(Verb::View));
            }
        } else if let Some(offer) = self.switch() {
            first.extend(offer.installed.then(|| item(Verb::Yes)));
            first.extend([item(Verb::No), item(Verb::Never)]);
        }
        if self.queue().len() > 1 {
            first.push(item(Verb::List));
        }
        if self.known.values().any(ChatSnapshot::auto) {
            first.push(item(Verb::AutoOff));
        }
        if self.stays() {
            first.push(item(Verb::Stay));
        }
        let menu = Menu::new(keys, first, back);
        self.menu = Some(Opened {
            menu,
            ask: self.asked_now(),
            offer: self.switch().cloned(),
        });
    }

    /// What a key or a click in the menu came to.
    pub(super) fn picked(&mut self, p: Picked, now: Instant) -> Action {
        if p == Picked::Nothing {
            return Action::None;
        }
        let Some(open) = self.menu.take() else {
            return Action::None;
        };
        let Picked::Do(verb, i) = p else {
            return if open.menu.back { Action::Back } else { Action::None };
        };
        let answers = matches!(
            verb,
            Verb::Yes
                | Verb::No
                | Verb::Never
                | Verb::YesChat
                | Verb::YesAll
                | Verb::YesKind
                | Verb::Option
                | Verb::View
        );
        self.sync(now);
        if answers && (open.ask != self.asked_now() || open.offer.as_ref() != self.switch()) {
            self.status = "what was asked has changed: nothing was answered".into();
            return Action::None;
        }
        self.act(verb, i, false, now)
    }

    /// Whether another chat than `id` is in a turn.
    pub(super) fn others_run(&self, id: NittyId) -> bool {
        self.known.iter().any(|(i, k)| *i != id && k.driven_busy())
    }

    /// Does what a shortcut, the menu or the left pane asks for. `sign`: it
    /// came from the left pane.
    pub(super) fn act(&mut self, verb: Verb, i: usize, sign: bool, now: Instant) -> Action {
        let permission = self.permission().is_some();
        match verb {
            Verb::Yes if permission => return self.answer(Answer::Allow, now),
            Verb::No if self.ask().is_some() => return self.answer(Answer::Deny, now),
            Verb::Yes => return self.choose(Choice::Yes, now),
            Verb::No => return self.choose(Choice::No, now),
            Verb::Never => return self.choose(Choice::Never, now),
            Verb::YesChat => return self.auto(false, now),
            Verb::YesAll => return self.auto(true, now),
            Verb::YesKind => return self.lasting(now),
            Verb::AutoOff => return self.auto_off(),
            Verb::Option => {
                let label = self.question().and_then(|q| q.options.get(i)).map(|o| o.0.clone());
                return label.map_or(Action::None, |l| self.reply(l, now));
            }
            Verb::View if permission => self.toggle_full(),
            Verb::View => {}
            Verb::List => self.toggle_list(),
            Verb::Mode => return Action::Mode,
            Verb::Map => return Action::Map,
            Verb::Stats => return Action::Stats,
            Verb::Menu => self.open_menu(sign),
            Verb::Up => return self.step(-1),
            Verb::Down => return self.step(1),
            Verb::New | Verb::Harness => {
                // Only a new chat chooses its harness.
                let on = match (verb, self.destination()) {
                    (Verb::Harness, Target::New { on }) => Harness::step(on, self.editor.default_harness),
                    (Verb::Harness, Target::Chat(_)) => Harness::step(None, self.editor.default_harness),
                    _ => None,
                };
                self.set_target(Target::New { on });
                return Action::New(on);
            }
            // The line goes with it.
            Verb::Continue if let Some((id, _)) = self.cold_here() => {
                return Action::Continue(id, self.editor.take());
            }
            Verb::Close => match self.closes() {
                Some(id) => return Action::Close(id),
                None => self.status = "no chat to close here".into(),
            },
            Verb::Pane
            | Verb::Back
            | Verb::Forward
            | Verb::Waiting
            | Verb::Find
            | Verb::Continue
            | Verb::Screen
            | Verb::Move
            | Verb::Rename
            | Verb::Undo
            | Verb::Stay
            | Verb::Bar
            | Verb::Quit => return Action::Pass(verb, i),
        }
        Action::None
    }

    /// The chat that the `✕` of the input box closes: a proposal has nothing
    /// to close.
    pub(super) fn closes(&self) -> Option<NittyId> {
        self.chat()
            .filter(|k| k.nitty.state() != State::Proposed)
            .map(|k| k.nitty.id)
    }

    /// The keys useful now, for the key bar.
    pub(super) fn tips(&self) -> Vec<String> {
        let t = |v, what: &str| tip(&self.keys, v, what);
        let esc = |what: &str| Some(format!("esc {what}"));
        if self.menu.is_some() {
            return ["↑↓ choose", "↵ do it", "esc back"].map(String::from).into();
        }
        if !self.listed().is_empty() {
            return ["↑↓ choose", "tab complete", "esc close the list"]
                .map(String::from)
                .into();
        }
        let mut out = if self.list.is_some() || self.reading() {
            vec![Some("↑↓ scroll".into()), esc("back")]
        } else if self.stays() {
            vec![esc("stay in this chat")]
        } else if self.question().is_some() {
            vec![t(Verb::Option, "answer"), t(Verb::No, "no answer")]
        } else if self.permission().is_some() {
            vec![
                t(Verb::Yes, "yes"),
                t(Verb::No, "no"),
                t(Verb::YesChat, "yes to its turn"),
                t(Verb::View, "show all"),
            ]
        } else if let Some(offer) = self.switch() {
            let yes = offer
                .installed
                .then(|| t(Verb::Yes, &format!("switch to {}", offer.to)));
            let no = [t(Verb::No, "no"), t(Verb::Never, "never ask")];
            yes.into_iter().chain(no).collect()
        } else if self.cold_here().is_some() {
            vec![t(Verb::Continue, "continue in a new chat"), Some("↵ send here".into())]
        } else if self.busy() {
            vec![esc("interrupt"), t(Verb::New, "new chat")]
        } else {
            vec![t(Verb::New, "new chat"), t(Verb::Close, "close")]
        };
        if !self.stays() && self.ask().is_none() {
            out.extend([
                t(Verb::Up, "chat above"),
                t(Verb::Find, "find"),
                t(Verb::Pane, "left pane"),
            ]);
        } else {
            out.push(t(Verb::Pane, "left pane"));
        }
        if self.editor.is_empty() {
            out.push(t(Verb::Menu, "all keys"));
        }
        out.into_iter().flatten().collect()
    }
}
