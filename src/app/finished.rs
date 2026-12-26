//! How long a chat whose turn ended stays in "Recent chats", whether it
//! finished or asks something: until the user was active elsewhere for
//! `[finished] after` minutes since the end or since it was last on screen,
//! until `[finished] hours` real hours passed since then, or until `n8s` is
//! started again. One not on screen since its answer stays, and so does one
//! that asks in the middle of a turn. Moving down closes nothing, and only a
//! new line or answer brings a chat back up.
//!
//! The sidebar's loop counts, into a file, so that a sidebar started over
//! goes on from there.

use crate::app::rows::{Item, heads, speaks};
use crate::domain::config::FinishedLimits;
use crate::domain::nitty::NittyId;
use crate::store::{Store, replace};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;

/// The count and the conversations whose turn ended, under `.nanonities/`.
///
/// Not `finished.json`: there a conversation has the id of its first chat, and
/// all that ever finished would come back.
const FINISHED: &str = "finished-by-end.json";

/// When `n8s` was started last, in milliseconds since the epoch.
const RESTARTED: &str = "restarted";

/// The count alone is written this often, in seconds of it, and so is the time
/// a chat was on screen, in real ones.
const SAVE_EVERY: u64 = 60;

/// `n8s` is started, and no other terminal shows it.
pub fn restarted(store: &Store) -> Result<()> {
    let now = crate::domain::clock::millis().to_string();
    Ok(replace(&store.dir().join(RESTARTED), &now)?)
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Kept {
    /// When its last turn ended, in seconds since the epoch.
    ended: u64,
    /// The count when it finished or was last on screen.
    at: u64,
    /// The start of `n8s` it finished or was last on screen in.
    start: u64,
    /// When its turn ended or it was last on screen, in seconds since the
    /// epoch; 0 in a file written before this was kept.
    #[serde(default)]
    left: u64,
    /// On screen since its last turn ended.
    seen: bool,
    /// Moved to "Closed chats".
    moved: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Finished {
    /// The seconds in which the user was active in n8s.
    active: u64,
    /// By conversation.
    chats: BTreeMap<NittyId, Kept>,
    /// Those that ended with a question are among them; not so in a file
    /// written before they moved.
    #[serde(default)]
    questions: bool,
    /// The last look, and the user's last key known then.
    #[serde(skip)]
    looked: Option<(u64, u64)>,
    /// The count and the time it was written at.
    #[serde(skip)]
    saved: Option<(u64, u64)>,
}

/// The seconds from `last` to `now` that lie within `away` after one of the two
/// keys.
fn covered(last: u64, now: u64, before: u64, key: u64, away: u64) -> u64 {
    let first = now.min(before + away).saturating_sub(last);
    let second = now.min(key + away).saturating_sub(last.max(before + away).max(key));
    first + second
}

impl Finished {
    /// What was kept. Without a file, all that has ended by now has moved
    /// already: a first run does not fill "Recent chats".
    pub fn load(store: &Store, rows: &[Item]) -> Finished {
        let file = fs::read_to_string(store.dir().join(FINISHED)).ok();
        if let Some(kept) = file.and_then(|t| serde_json::from_str(&t).ok()) {
            return kept;
        }
        let mut new = Finished {
            questions: true,
            ..Finished::default()
        };
        new.look(rows, 0);
        new.chats.values_mut().for_each(|k| k.moved = true);
        new
    }

    /// Counts, moves what is due and marks in `rows` what stays. `key` is the
    /// user's last key in seconds since the epoch, none when no terminal
    /// shows n8s.
    pub fn tick(
        &mut self,
        store: &Store,
        rows: &mut [Item],
        key: Option<u64>,
        limits: FinishedLimits,
        now: u64,
    ) -> Result<()> {
        let start = fs::read_to_string(store.dir().join(RESTARTED))
            .ok()
            .and_then(|t| t.trim().parse().ok())
            .unwrap_or(0);
        let before = self.chats.clone();
        self.step(rows, key, start, limits, now);
        // While a chat is on screen its count goes with the total, and its
        // time with the clock: alone they are no reason to write at once.
        let same = before.len() == self.chats.len()
            && before.iter().zip(&self.chats).all(|((a, old), (b, new))| {
                let old = Kept {
                    at: new.at,
                    left: new.left,
                    ..old.clone()
                };
                a == b && old == *new
            });
        let on_screen = before
            .iter()
            .any(|(id, old)| self.chats.get(id).is_some_and(|k| k.left != old.left));
        let due =
            |(active, at): (u64, u64)| self.active >= active + SAVE_EVERY || (on_screen && now >= at + SAVE_EVERY);
        if !same || self.saved.is_none_or(due) {
            replace(&store.dir().join(FINISHED), &serde_json::to_string(self)?)?;
            self.saved = Some((self.active, now));
        }
        Ok(())
    }

    fn step(&mut self, rows: &mut [Item], key: Option<u64>, start: u64, limits: FinishedLimits, now: u64) {
        let (last, before) = self.looked.unwrap_or((now, 0));
        let pressed = key.unwrap_or(before);
        self.active += covered(last, now, before, pressed, limits.away);
        self.looked = Some((now, pressed));

        self.look(rows, start);
        for (flow, k) in &mut self.chats {
            // Not kept before: its hours start now.
            if k.left == 0 {
                k.left = now;
            }
            k.moved |= k.seen && k.start != start;
            if key.is_some() && rows.iter().any(|r| r.flow == *flow && r.shown) {
                (k.seen, k.at, k.left, k.start) = (true, self.active, now, start);
            }
            k.moved |= limits.after > 0 && k.seen && self.active.saturating_sub(k.at) >= limits.after;
            k.moved |= limits.real > 0 && k.seen && now.saturating_sub(k.left) >= limits.real;
        }
        for r in rows.iter_mut() {
            r.kept = self.chats.get(&r.flow).filter(|k| !k.moved).map(|k| k.ended);
        }
    }

    /// Takes in the turns that ended since the last look, and forgets the chats
    /// that went on.
    fn look(&mut self, rows: &[Item], start: u64) {
        let done: BTreeMap<NittyId, u64> = heads(rows)
            .into_iter()
            .filter(|k| speaks(rows, &rows[*k]).over())
            .map(|k| {
                // An older chat of it may have ended last.
                let of = rows.iter().filter(|r| r.flow == rows[k].flow && r.over());
                (rows[k].flow, of.map(|r| r.since).max().unwrap_or(0))
            })
            .collect();
        self.chats.retain(|flow, _| done.contains_key(flow));
        // A question from before they were kept: whether it was on screen is not
        // known. It counts as seen when it ended, or it would stay until opened.
        let old = !std::mem::replace(&mut self.questions, true);
        for (flow, ended) in done {
            let asks = || rows.iter().any(|r| r.flow == flow && r.over() && r.question.is_some());
            let seen = old && !self.chats.contains_key(&flow) && asks();
            let k = self.chats.entry(flow).or_default();
            if ended > k.ended {
                *k = Kept {
                    ended,
                    at: self.active,
                    left: ended,
                    start,
                    seen,
                    moved: false,
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::rows::tests::item;
    use crate::domain::nitty::State;

    const L: FinishedLimits = FinishedLimits {
        after: 3600,
        away: 300,
        real: 0,
    };
    const HOURS: FinishedLimits = FinishedLimits { real: 8 * 3600, ..L };

    fn done(id: NittyId, since: u64) -> Item {
        let mut i = item(id, None, 1, State::Open, since * 1000);
        (i.waiting, i.since) = (true, since);
        i
    }

    /// The conversations that stay.
    fn kept(rows: &[Item]) -> Vec<u32> {
        rows.iter().filter(|r| r.kept.is_some()).map(|r| r.id.0).collect()
    }

    /// Looks every second for `secs`, with a key at each if `busy`.
    fn pass(f: &mut Finished, rows: &mut [Item], start: u64, now: &mut u64, secs: u64, busy: bool) {
        let mut key = *now;
        for _ in 0..secs {
            *now += 1;
            if busy {
                key = *now;
            }
            f.step(rows, Some(key), start, L, *now);
        }
    }

    /// 1 was on screen when it finished, 2 was not; both are left now.
    fn two() -> (Finished, Vec<Item>, u64) {
        let mut rows = vec![done(NittyId(1), 1_000), done(NittyId(2), 1_000)];
        rows[0].shown = true;
        let mut f = Finished::default();
        f.step(&mut rows, Some(1_000), 7, L, 1_000);
        rows[0].shown = false;
        (f, rows, 1_000)
    }

    #[test]
    fn an_active_hour_elsewhere_moves_a_read_chat_only() {
        let (mut f, mut rows, mut now) = two();
        pass(&mut f, &mut rows, 7, &mut now, 3_599, true);
        assert_eq!(kept(&rows), [1, 2]);
        pass(&mut f, &mut rows, 7, &mut now, 1, true);
        assert_eq!(kept(&rows), [2], "not opened since its answer: it stays");
        // Read, and an hour later.
        rows[1].shown = true;
        pass(&mut f, &mut rows, 7, &mut now, 5_000, true);
        assert_eq!(kept(&rows), [2], "time in the chat itself does not count");
        rows[1].shown = false;
        pass(&mut f, &mut rows, 7, &mut now, 3_600, true);
        assert!(kept(&rows).is_empty());
        // Looked at in "Closed chats", it stays there; a new answer brings it up.
        rows[0].shown = true;
        pass(&mut f, &mut rows, 7, &mut now, 1, true);
        assert!(kept(&rows).is_empty());
        rows[0].since = now;
        pass(&mut f, &mut rows, 7, &mut now, 1, true);
        assert_eq!(kept(&rows), [1]);
    }

    #[test]
    fn lunch_does_not_count() {
        let (mut f, mut rows, mut now) = two();
        pass(&mut f, &mut rows, 7, &mut now, 3_000, true);
        pass(&mut f, &mut rows, 7, &mut now, 9_000, false);
        assert_eq!((f.active, kept(&rows)), (3_300, vec![1, 2]));
        // Nor does a computer that slept.
        now += 9_000;
        pass(&mut f, &mut rows, 7, &mut now, 299, true);
        assert_eq!(kept(&rows), [1, 2]);
        pass(&mut f, &mut rows, 7, &mut now, 2, true);
        assert_eq!(kept(&rows), [2]);
    }

    #[test]
    fn opening_it_starts_its_hour_again() {
        let (mut f, mut rows, mut now) = two();
        pass(&mut f, &mut rows, 7, &mut now, 3_000, true);
        rows[0].shown = true;
        pass(&mut f, &mut rows, 7, &mut now, 1, true);
        rows[0].shown = false;
        pass(&mut f, &mut rows, 7, &mut now, 3_599, true);
        assert_eq!(kept(&rows), [1, 2]);
        pass(&mut f, &mut rows, 7, &mut now, 1, true);
        assert_eq!(kept(&rows), [2]);
    }

    #[test]
    fn a_start_moves_what_was_read_before_it() {
        let (mut f, mut rows, mut now) = two();
        pass(&mut f, &mut rows, 8, &mut now, 1, true);
        assert_eq!(kept(&rows), [2]);
        // Read in this start: it goes at the next.
        rows[1].shown = true;
        pass(&mut f, &mut rows, 8, &mut now, 1, true);
        assert_eq!(kept(&rows), [2]);
        pass(&mut f, &mut rows, 9, &mut now, 1, true);
        assert!(kept(&rows).is_empty());
    }

    #[test]
    fn without_a_terminal_nothing_is_read() {
        let mut rows = vec![done(NittyId(1), 1_000)];
        rows[0].shown = true;
        let mut f = Finished::default();
        f.step(&mut rows, None, 7, L, 1_000);
        rows[0].shown = false;
        f.step(&mut rows, Some(1_001), 8, L, 1_001);
        assert_eq!(kept(&rows), [1]);
    }

    #[test]
    fn a_new_line_forgets_it_and_an_older_chat_that_finishes_counts() {
        let (mut f, mut rows, mut now) = two();
        pass(&mut f, &mut rows, 7, &mut now, 3_600, true);
        assert_eq!(kept(&rows), [2]);
        rows[0].waiting = false;
        pass(&mut f, &mut rows, 7, &mut now, 1, true);
        assert!(!f.chats.contains_key(&NittyId(1)));
        (rows[0].waiting, rows[0].since) = (true, now);
        pass(&mut f, &mut rows, 7, &mut now, 1, true);
        assert_eq!(kept(&rows), [1, 2]);

        // 1 is an older chat of 2's, and finished after it.
        rows[0].flow = NittyId(2);
        rows[0].wrote = 0;
        pass(&mut f, &mut rows, 7, &mut now, 1, true);
        assert_eq!(f.chats[&NittyId(2)].ended, rows[0].since);
    }

    #[test]
    fn a_first_run_moves_all_and_a_later_one_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let mut rows = vec![done(NittyId(1), 1_000), done(NittyId(2), 1_000)];
        let mut f = Finished::load(&store, &rows);
        f.tick(&store, &mut rows, Some(1_000), L, 1_000).unwrap();
        assert!(kept(&rows).is_empty());
        rows[1].since = 1_001;
        rows[1].shown = true;
        f.tick(&store, &mut rows, Some(1_001), L, 1_001).unwrap();
        assert_eq!(kept(&rows), [2]);
        // Another sidebar, then another start.
        rows[1].shown = false;
        let mut f = Finished::load(&store, &rows);
        f.tick(&store, &mut rows, Some(1_002), L, 1_002).unwrap();
        assert_eq!(kept(&rows), [2]);
        restarted(&store).unwrap();
        f.tick(&store, &mut rows, Some(1_003), L, 1_003).unwrap();
        assert!(kept(&rows).is_empty());
    }

    /// A question at the end of a turn.
    fn question(id: NittyId, since: u64) -> Item {
        let mut i = done(id, since);
        i.question = Some("red?".into());
        i
    }

    #[test]
    fn a_question_moves_after_the_hour_or_a_start() {
        for start in [7, 8] {
            let (mut f, mut rows, mut now) = two();
            for r in &mut rows {
                r.question = Some("red?".into());
            }
            pass(&mut f, &mut rows, 7, &mut now, 3_599, true);
            assert_eq!(kept(&rows), [1, 2]);
            assert!(rows[0].current());
            pass(&mut f, &mut rows, start, &mut now, 1, true);
            assert_eq!(kept(&rows), [2], "2 was not opened since it asked");
            assert!(!rows[0].current() && rows[1].current());
            // Its line stays, and a line written in it brings it back.
            assert_eq!(rows[0].says(now), "asks: red?");
            rows[0].waiting = false;
            pass(&mut f, &mut rows, start, &mut now, 1, true);
            assert!(rows[0].current() && !f.chats.contains_key(&NittyId(1)));
        }
    }

    #[test]
    fn eight_real_hours_move_what_was_read_with_n8s_closed_too() {
        let (mut f, mut rows, now) = two();
        rows[0].question = Some("red?".into());
        let end = now + HOURS.real;
        f.step(&mut rows, None, 7, HOURS, end - 1);
        assert_eq!(kept(&rows), [1, 2]);
        // Closed and opened: what was written goes on.
        let mut f: Finished = serde_json::from_str(&serde_json::to_string(&f).unwrap()).unwrap();
        f.step(&mut rows, None, 7, HOURS, end);
        assert_eq!(kept(&rows), [2], "2 was not opened since its answer");
        // On screen, however long, it stays; its hours start when it is left.
        rows[1].shown = true;
        f.step(&mut rows, Some(end), 7, HOURS, end + 90_000);
        assert_eq!(kept(&rows), [2]);
        rows[1].shown = false;
        f.step(&mut rows, None, 7, HOURS, end + 90_000 + HOURS.real - 1);
        assert_eq!(kept(&rows), [2]);
        f.step(&mut rows, None, 7, HOURS, end + 90_000 + HOURS.real);
        assert!(kept(&rows).is_empty());
    }

    #[test]
    fn a_question_in_the_middle_of_a_turn_never_moves() {
        let mut rows = vec![question(NittyId(1), 1_000)];
        (rows[0].asks, rows[0].shown) = (true, true);
        let mut f = Finished::default();
        f.step(&mut rows, Some(1_000), 7, HOURS, 1_000);
        rows[0].shown = false;
        f.step(&mut rows, Some(900_000), 8, HOURS, 900_000);
        assert!(f.chats.is_empty() && rows[0].current());
    }

    #[test]
    fn a_file_without_questions_or_times_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let old = r#"{"active":50,"chats":{
            "1":{"ended":1000,"at":40,"start":0,"seen":true,"moved":false},
            "2":{"ended":1000,"at":40,"start":0,"seen":false,"moved":false}}}"#;
        fs::write(store.dir().join(FINISHED), old).unwrap();
        let now = 100_000;
        let mut rows = vec![
            done(NittyId(1), 1_000),
            done(NittyId(2), 1_000),
            question(NittyId(3), 1_000),
            question(NittyId(4), now - 10),
        ];
        let mut f = Finished::load(&store, &rows);
        assert_eq!(f.active, 50);
        f.tick(&store, &mut rows, None, HOURS, now).unwrap();
        // 1's hours start now; 3 ended long ago and counts as seen.
        assert_eq!(kept(&rows), [1, 2, 4]);
        // Written once, a question is as any other: 5 was not opened.
        rows.push(question(NittyId(5), now));
        let mut f = Finished::load(&store, &rows);
        f.tick(&store, &mut rows, None, HOURS, now + HOURS.real).unwrap();
        assert_eq!(kept(&rows), [2, 5]);
    }

    #[test]
    fn the_time_on_screen_is_written_without_a_key_too() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let mut rows = vec![done(NittyId(1), 1_000)];
        rows[0].shown = true;
        let mut f = Finished::default();
        for now in [1_000, 1_030, 1_060] {
            f.tick(&store, &mut rows, Some(1), HOURS, now).unwrap();
        }
        assert_eq!(Finished::load(&store, &rows).chats[&NittyId(1)].left, 1_060);
    }
}
