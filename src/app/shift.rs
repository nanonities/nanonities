//! A subject cut: the line waits one second, then opens a child, unless
//! Alt+Shift+s sends it back into the session that was withheld from.
//!
//! The states of a held line are a [`SubjectShift`], kept in the nitty's folder
//! by `store/held.rs`.
//!
//! The budget cut uses the same wait: a line on the same subject, sent
//! while the context is over budget, waits one second too; then n8s types
//! the handoff prompt, the line waits on, and once the session has written
//! its handoff the line opens a child seeded with it.
//!
//! A line holding several subjects waits the same way, whole, with its
//! plan (`split.rs`): then each new part opens a chat, and the parts of the
//! current subject are typed into the session.
//!
//! A new prompt with several subjects waits too, in `.nanonities/new-split`,
//! since it has no nitty yet: then each subject opens a chat, or, with
//! Alt+Shift+s, the whole prompt opens one.

use crate::app::alike::{self, Chats, Until};
use crate::app::create;
use crate::app::ctx::Ctx;
use crate::app::late::{self, Late, Place};
use crate::app::late_line;
use crate::app::run;
use crate::domain::classify::{self, Verdict};
use crate::domain::clock;
use crate::domain::config::{Settings, ShiftCfg};
use crate::domain::harness::Harness;
use crate::domain::nitty::Nitty;
use crate::domain::nitty::NittyId;
use crate::domain::prompt::{self, CLOSING_PREFIX};
use crate::domain::relay::Relay;
use crate::domain::shift::{Accepted, HandingOff, HoldReason, Offer, SubjectShift, WAIT};
use crate::domain::split::{self, Plan};
use crate::domain::text::{self, title_of};
use crate::domain::turn;
use crate::harness::thread::claude_user_lines;
use crate::store::Store;
use crate::store::cases::{self, Case};
use crate::store::embedding;
use crate::store::held::{self, through};
use crate::store::notice;
use anyhow::{Context, Result};
use std::fs;
use std::path::PathBuf;

/// Whether `message` is still nitty `id`'s subject, given its recent user
/// lines (oldest first) and the session's last reply. A session's first line
/// is never cut: it is the seed, with its `[nanonities]` header, and always
/// belongs to its own nitty. A line that by its words stays (`classify.rs`) is
/// not cut either, only the budget can still move it. Any other line is
/// scored, and may be split: see [`split_plan`]. Without all the scores of its
/// own conversation it goes in, and is asked about again (`late_line.rs`).
pub fn judge(ctx: &Ctx, id: NittyId, lines: &[String], reply: &str, message: &str) -> Result<Verdict> {
    let message = turn::strip(message);
    let n = ctx.store.get(id)?;
    let lines: Vec<String> = lines
        .iter()
        .filter(|l| !l.starts_with(CLOSING_PREFIX) && !prompt::is_own(l))
        .map(|l| turn::clean(&n, l))
        .collect();
    if lines.iter().all(|l| l.trim().is_empty())
        || message.trim_start().starts_with("[nanonities]")
        || classify::is_closing(message)
        // The line before it is about to move, and what is written after it
        // goes along: another offer would take its place.
        || held::offer(&n)?.is_some_and(|o| o.reason == HoldReason::Agent)
    {
        return Ok(Verdict::Same);
    }
    let settings = ctx.launch_settings()?;
    let cfg = bars(&settings);
    let over = over_budget(ctx, &n, settings.budget_cut);
    let stays = || Ok(if over { Verdict::Budget } else { Verdict::Same });
    if text::words(message) < cfg.min_words()
        || classify::is_answer(message, reply)
        || classify::is_yes_no(message, reply)
        || classify::points_back(message, reply)
    {
        return stays();
    }
    let until = Until::for_a_line();
    let chats = Chats::read(&ctx.store)?;
    let more = classify::reply_lines(reply, cfg.min_words()).into_iter().chain(lines);
    let home = chats.home(id, message, more);
    let Some(scored) = chats.score(id, message, home.clone(), until) else {
        if !over && !home.is_empty() && embedding::enabled() {
            // Without it the line only stays.
            late_line::keep(&n, message, home).ok();
        }
        return stays();
    };
    let leaves = scored.leaves(over, &cfg);
    match split_plan(message, &home, &cfg, until) {
        // Without a part that stays, a line that belongs here as a whole
        // is not split.
        Some(p) if !p.new.is_empty() && (!p.here.is_empty() || (leaves && p.new.len() > 1)) => Ok(Verdict::Split(p)),
        _ if leaves => Ok(Verdict::Shift),
        _ => stays(),
    }
}

/// The scores a line is judged by, as they are configured.
pub(crate) fn bars(s: &Settings) -> ShiftCfg {
    ShiftCfg {
        min_words: Some(s.min_words),
        same_above: Some(s.same_above),
        other_margin: Some(s.other_margin),
        regroup_margin: Some(s.regroup_margin),
        unlike_below: Some(s.unlike_below),
        regroup_top_below: Some(s.regroup_top_below),
        same_above_over_budget: Some(s.same_above_over_budget),
        place_above: Some(s.place_above),
        join_above: Some(s.join_above),
        split_below: Some(s.split_below),
    }
}

/// Where the parts of `message` go, or none when it has no parts, or not all
/// their scores are known. A part is new only when it is under `split_below`
/// for every text of its conversation (`home`) and for every part that stays.
fn split_plan(message: &str, home: &[String], cfg: &ShiftCfg, until: Until) -> Option<Plan> {
    let below = cfg.split_below();
    let texts = part_texts(message, cfg.min_words());
    if below <= 0.0 || texts.is_empty() {
        return None;
    }
    let asked = [home, &texts].concat();
    let mut stays = Vec::new();
    let mut alike = Vec::new();
    for t in &texts {
        let mut scores: Vec<f32> = until.scores(t, &asked, asked.len())?.into_iter().flatten().collect();
        alike.push(scores.split_off(home.len()));
        stays.push(classify::is_closing(t) || scores.iter().any(|s| *s >= below));
    }
    Some(split::plan(&stays, |i, j| alike[i][j] >= below))
}

/// The parts of a line, each as a line of its own.
fn part_texts(message: &str, min_words: usize) -> Vec<String> {
    split::parts(message, min_words)
        .into_iter()
        .map(|r| split::unnumbered(&message[r]).to_string())
        .collect()
}

/// Whether the nitty's context, as its harness last reported it, has
/// reached `cut` tokens. A cut of 0 is off.
pub fn over_budget(ctx: &Ctx, n: &crate::domain::nitty::Nitty, cut: u64) -> bool {
    cut > 0 && crate::harness::usage::of(&ctx.store.root, n).is_some_and(|u| u.held() >= cut)
}

/// What claude's `UserPromptSubmit` hook prints for one prompt: a block on a
/// new subject, after the line is offered; the notice, if a shared file
/// changed, when the line goes through; nothing otherwise. `input` is the
/// hook's JSON (`prompt`, `transcript_path`).
pub fn claude_submit(ctx: &Ctx, id: NittyId, input: &str) -> Result<Option<String>> {
    #[derive(serde::Deserialize)]
    struct Submit {
        #[serde(default)]
        prompt: String,
        #[serde(default)]
        transcript_path: Option<PathBuf>,
    }
    let s: Submit = serde_json::from_str(input).context("reading the hook's JSON")?;
    let text = s.prompt.trim();
    if text.is_empty() || text.starts_with('/') {
        return Ok(None);
    }
    // A subagent's report or a background task's end: claude submits it as a
    // prompt, but the user did not write it. It is not judged and does not use
    // up the pass; the notice and the notes wait for the user's next line.
    if crate::domain::entry::from_agent(text) {
        through(&ctx.store, id, text)?;
        return Ok(None);
    }
    // n8s judged the line before it sent it.
    if std::env::var_os(crate::harness::drive::DRIVEN).is_some() || held::take_pass(&ctx.store.get(id)?)? {
        through(&ctx.store, id, &s.prompt)?;
        return notice_context(ctx, id);
    }
    let transcript = s
        .transcript_path
        .as_ref()
        .and_then(|p| fs::read_to_string(p).ok())
        .unwrap_or_default();
    let mut lines = claude_user_lines(&transcript);
    // The transcript may already hold this prompt.
    if lines.last().is_some_and(|l| l.trim() == text) {
        lines.pop();
    }
    let reply = last_reply(&crate::harness::thread::claude(&transcript), text);
    let reason = match judge(ctx, id, &lines, &reply, &s.prompt)? {
        Verdict::Same => {
            through(&ctx.store, id, &s.prompt)?;
            return notice_context(ctx, id);
        }
        Verdict::Shift => {
            offer(&ctx.store, id, &s.prompt)?;
            "n8s: new subject. A child opens unless you press alt+shift+s."
        }
        Verdict::Split(plan) => {
            offer_split(&ctx.store, id, &s.prompt, &plan)?;
            "n8s: several subjects. Each new one opens a chat unless you press alt+shift+s."
        }
        Verdict::Budget => {
            offer_budget(&ctx.store, id, &s.prompt)?;
            "n8s: over budget. This session writes a handoff, then your line opens a child, unless you press alt+shift+s."
        }
    };
    let out = serde_json::json!({ "decision": "block", "reason": reason });
    Ok(Some(out.to_string()))
}

/// The notice and the queued notes as claude's hook gives them: context added after the prompt.
fn notice_context(ctx: &Ctx, id: NittyId) -> Result<Option<String>> {
    let n = ctx.store.get(id)?;
    let Some(note) = notice::added(&ctx.store, &n)? else {
        return Ok(None);
    };
    let out = serde_json::json!({
        "hookSpecificOutput": { "hookEventName": "UserPromptSubmit", "additionalContext": note }
    });
    Ok(Some(out.to_string()))
}

/// The text of the last reply before `prompt`: the assistant's text after
/// the last user line, or after the one before it when the transcript
/// already holds `prompt`. Tool calls are not part of it.
pub fn last_reply(entries: &[crate::domain::entry::Entry], prompt: &str) -> String {
    reply_texts(entries, prompt).join("\n")
}

fn reply_texts<'a>(entries: &'a [crate::domain::entry::Entry], prompt: &str) -> Vec<&'a str> {
    use crate::domain::entry::Entry;
    let user = |e: &Entry| matches!(e, Entry::User(_));
    let mut end = entries.len();
    if let Some(i) = entries.iter().rposition(user)
        && let Entry::User(t) = &entries[i]
        && t.trim() == prompt.trim()
    {
        end = i;
    }
    let start = entries[..end].iter().rposition(user).map_or(0, |i| i + 1);
    entries[start..end]
        .iter()
        .filter_map(|e| {
            if let Entry::Assistant(t) = e {
                Some(t.as_str())
            } else {
                None
            }
        })
        .collect()
}

/// Holds `message` for [`WAIT`]. A second offer replaces the first.
pub fn offer(store: &Store, id: NittyId, message: &str) -> Result<()> {
    hold(store, id, message, HoldReason::NewSubject)
}

/// Holds `message` for [`WAIT`], then asks for a handoff.
pub fn offer_budget(store: &Store, id: NittyId, message: &str) -> Result<()> {
    hold(store, id, message, HoldReason::Budget)
}

/// Holds `message` for [`WAIT`], then sends its parts where `plan` says.
pub fn offer_split(store: &Store, id: NittyId, message: &str, plan: &Plan) -> Result<()> {
    hold(store, id, message, HoldReason::Split(plan.clone()))
}

/// Lets the user keep `message`, which its session has already, for
/// [`crate::domain::shift::LATE_WAIT`]; then moves it to a chat of its own.
pub fn offer_late(store: &Store, id: NittyId, message: &str) -> Result<()> {
    hold(store, id, message, HoldReason::Late)
}

/// `n8s shift`, run by the agent of chat `id` in its own turn: offers to move
/// the user's latest line, which it did not answer. It only offers: the move
/// stops the turn, and with it the shell this runs in. An error says why the
/// line stays, to the agent.
pub fn by_agent(store: &Store, id: NittyId) -> Result<()> {
    let n = store.get(id)?;
    let line = late_line::latest(store, &n)
        .context("nothing to move: this chat has only the line it started from. Answer it here")?;
    anyhow::ensure!(
        !held::is_kept(&n, &line)?,
        "the user kept this line in this chat. Answer it here"
    );
    // A line of the user's that no session has yet is not written over.
    anyhow::ensure!(
        !waiting(store, id),
        "another line of this chat waits to leave it. Answer this one here"
    );
    // A sandbox that only reads refuses the file.
    hold(store, id, &line, HoldReason::Agent).context("this line cannot leave this chat. Answer it here")
}

fn hold(store: &Store, id: NittyId, message: &str, reason: HoldReason) -> Result<()> {
    let offer = Offer {
        since: clock::millis(),
        line: message.to_string(),
        reason,
    };
    Ok(held::hold(&store.get(id)?, &offer)?)
}

/// Nitties with a line still waiting: true for a budget cut.
pub fn waiting_ids(store: &Store) -> Result<Vec<(NittyId, bool)>> {
    let all = store.all()?;
    let offered = all.iter().filter_map(|n| {
        let offer = held::offer(n).ok()??;
        Some((n.id, offer.reason == HoldReason::Budget))
    });
    let handing_off = all.iter().filter(|n| held::is_handing_off(&n.dir));
    Ok(offered.chain(handing_off.map(|n| (n.id, true))).collect())
}

/// Nitties whose line has waited long enough, and was not refused. One that
/// cannot be read is among them: [`accept`] says what is wrong with it.
pub fn due(store: &Store) -> Result<Vec<NittyId>> {
    let now = clock::millis();
    let is_due = |n: &Nitty| match held::offer(n) {
        Ok(offer) => offer.is_some_and(|o| o.is_due(now)),
        Err(_) => true,
    };
    Ok(store.all()?.iter().filter(|n| is_due(n)).map(|n| n.id).collect())
}

/// What a line that was not refused came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Done {
    /// It opened these chats.
    Opened(Vec<NittyId>),
    /// It left the session that had it already, for this chat.
    Moved(NittyId),
    /// Over budget: its session was asked for a handoff, if it still runs.
    HandingOff,
}

/// Makes the cut of a nitty's line on offer.
pub fn accept(ctx: &Ctx, id: NittyId) -> Result<Done> {
    let n = ctx.store.get(id)?;
    let offer = held::offer(&n)?.with_context(|| format!("nitty {id}: no line waits"))?;
    match offer.accept() {
        Accepted::NewSubject(line) => {
            let place = placed(ctx, &n, &line);
            Ok(Done::Opened(vec![open_subject(ctx, &n, &place, &line)?]))
        }
        Accepted::Moved(line) => Ok(Done::Moved(late_line::go(ctx, &n, &line, true)?)),
        Accepted::Unanswered(line) => Ok(Done::Moved(late_line::go(ctx, &n, &line, false)?)),
        Accepted::Split(line, plan) => Ok(Done::Opened(open_split(ctx, &n, &line, plan)?)),
        Accepted::HandingOff(waits) => {
            match running(ctx, &n)? {
                Some(pane) => ask_handoff(ctx, &n, &waits, &pane)?,
                // Nothing to hand off from: the line opens a child without one.
                // It goes on with this chat's topic, so nothing is looked for.
                None => {
                    let under = Place {
                        parent: Some(n.id),
                        late: None,
                    };
                    open_subject(ctx, &n, &under, &waits.line)?;
                }
            }
            Ok(Done::HandingOff)
        }
    }
}

/// A budget cut's line has waited: the session is asked for its handoff,
/// while its context is still cached, and the line waits for it.
fn ask_handoff(ctx: &Ctx, n: &Nitty, waits: &HandingOff, pane: &str) -> Result<()> {
    let handoff = held::wait_for_handoff(n, waits)?;
    held::new_turn(n)?;
    if is_claude(n) {
        // The blocked line is still in claude's input; ctrl+c empties it.
        ctx.tmux.keys(pane, &["C-c"])?;
    }
    type_in(ctx, n, pane, &crate::domain::prompt::handoff_prompt(&handoff))
}

/// Nitties whose handoff is written while their line waits for it.
pub fn handoffs_ready(store: &Store) -> Result<Vec<NittyId>> {
    let ready = |n: &Nitty| held::is_handing_off(&n.dir) && held::has_handoff(n);
    Ok(store.all()?.iter().filter(|n| ready(n)).map(|n| n.id).collect())
}

/// The budget cut's child: under the same nitty, on the same harness, of the
/// same kind, seeded with the handoff and then the user's line. The parent
/// stays open.
pub fn commit_handoff(ctx: &Ctx, id: NittyId) -> Result<NittyId> {
    let n = ctx.store.get(id)?;
    let waits = held::handing_off(&n)?.with_context(|| format!("nitty {id}: no line waits for a handoff"))?;
    let seed = waits.into_seed(&n, &held::handoff(&n)?);
    let child = create::create_kind(&ctx.store, Some(n.id), &n.title, &seed, Some(n.id), n.kind.clone())?;
    held::drop_handing_off(&n)?;
    start(ctx, &n, child.id)?;
    run::show(ctx, child.id, true)?;
    Ok(child.id)
}

/// Sends the waiting line back into its session, typed into its pane. The
/// hook (pi's or claude's) lets it through once.
pub fn keep_here(ctx: &Ctx, id: NittyId) -> Result<bool> {
    let n = ctx.store.get(id)?;
    let Some(shift) = held::shift(&n)? else {
        return Ok(false);
    };
    if let SubjectShift::Offered(o) = &shift
        && o.reason.is_in_session()
    {
        // The session has it already.
        if o.reason == HoldReason::Agent {
            tell_kept(ctx, &n, &o.line)?;
        } else {
            held::drop_offer(&n)?;
        }
        late_line::forget(&n, &o.line)?;
        cases::add(
            &ctx.store,
            &Case::Kept {
                chat: id,
                line: &o.line,
            },
        );
        return Ok(true);
    }
    if shift.over_budget() {
        held::set_relay(&n, &Relay::Kept)?;
    }
    let pane = if crate::app::headless::takes(ctx, &n)? {
        None
    } else {
        let pane = ctx.tmux.pane_of(id)?;
        let pane = pane.with_context(|| format!("nitty {id} has no pane to stay in"))?;
        held::let_pass(&n)?;
        Some(pane.id)
    };
    // A blocked prompt stays in claude's input, until the handoff is asked for.
    let in_input = matches!(shift, SubjectShift::Offered(_)) && is_claude(&n);
    match &shift {
        SubjectShift::Offered(_) => held::drop_offer(&n)?,
        SubjectShift::HandingOff(_) => held::drop_handing_off(&n)?,
    }
    let wrong = matches!(&shift, SubjectShift::Offered(o) if o.reason != HoldReason::Budget);
    let line = shift.refuse();
    if wrong {
        cases::add(&ctx.store, &Case::Kept { chat: id, line: &line });
    }
    match pane {
        None => crate::app::headless::send(ctx, id, &line)?,
        // Enter sends it again.
        Some(pane) if in_input => ctx.tmux.keys(&pane, &["Enter"])?,
        Some(pane) => ctx.tmux.type_line(&pane, &line)?,
    }
    Ok(true)
}

/// The session left `line` for another chat, and the user keeps it: it is told
/// to answer. In a turn that still runs, the harness reads that at its end.
fn tell_kept(ctx: &Ctx, n: &Nitty, line: &str) -> Result<()> {
    let text = prompt::kept_prompt(line);
    let pane = if crate::app::headless::takes(ctx, n)? {
        None
    } else {
        Some(running(ctx, n)?.with_context(|| format!("nitty {} has no pane to stay in", n.id))?)
    };
    held::set_kept(n, line)?;
    held::drop_offer(n)?;
    match pane {
        None => crate::app::headless::send(ctx, n.id, &text),
        Some(pane) => ctx.tmux.type_line(&pane, &text),
    }
}

/// claude in its own screen: a line its hook blocked stays in its input.
fn is_claude(n: &crate::domain::nitty::Nitty) -> bool {
    n.harness() == Some(Harness::Claude) && !crate::harness::drive::driven(n)
}

/// Gives n8s's own words, or a line that waited, to the running session.
fn type_in(ctx: &Ctx, n: &crate::domain::nitty::Nitty, pane: &str, text: &str) -> Result<()> {
    if crate::app::headless::line(ctx, n, text)? {
        Ok(())
    } else {
        ctx.tmux.type_line(pane, text)
    }
}

/// Whether a line of the nitty is held back from its session.
pub fn waiting(store: &Store, id: NittyId) -> bool {
    let late = |n: &Nitty| matches!(held::shift(n), Ok(Some(SubjectShift::Offered(o))) if o.reason.is_in_session());
    store.get(id).is_ok_and(|n| held::holds_line(&n) && !late(&n))
}

/// Opens the child at `place`, and drops the waiting line.
fn open_subject(ctx: &Ctx, n: &Nitty, place: &Place, line: &str) -> Result<NittyId> {
    let child = new_subject(ctx, n, place, line, "", line.trim())?;
    held::drop_offer(n)?;
    if let Some(p) = running(ctx, n)?
        && is_claude(n)
    {
        // The blocked line is still in claude's input; ctrl+c empties it.
        ctx.tmux.keys(&p, &["C-c"])?;
    }
    start(ctx, n, child)?;
    run::show(ctx, child, true)?;
    Ok(child)
}

/// A split line's chats: one per new subject, each seeded with the whole
/// line and its own part marked. The parts that stay are typed into the
/// session, which keeps the main area; without any, the first new chat is
/// shown. When the session has ended, they open a chat too.
fn open_split(ctx: &Ctx, n: &Nitty, line: &str, plan: Plan) -> Result<Vec<NittyId>> {
    let message = turn::strip(line);
    let parts = split::parts(message, ctx.launch_settings()?.min_words);
    let Plan { here, mut new } = plan;
    anyhow::ensure!(
        here.iter().chain(new.iter().flatten()).all(|&i| i < parts.len()),
        "nitty {}: the split does not match its line",
        n.id
    );
    let pane = running(ctx, n)?;
    if pane.is_none() && !here.is_empty() {
        new.insert(0, here.clone());
    }
    let left = pane.is_none() || here.is_empty();
    let mut children = Vec::new();
    for group in &new {
        let own = split::text(message, &parts, group);
        let seed = split::marked(message, &parts, group);
        let about = split::unnumbered(&own);
        children.push(new_subject(ctx, n, &placed(ctx, n, about), about, split::NOTE, &seed)?);
    }
    held::drop_offer(n)?;
    if let Some(p) = &pane {
        if is_claude(n) {
            // The blocked line is still in claude's input; ctrl+c empties it.
            ctx.tmux.keys(p, &["C-c"])?;
        }
        if !here.is_empty() {
            // No hook judges a driven chat's lines: nothing to let through.
            if !crate::harness::drive::driven(n) {
                held::let_pass(n)?;
            }
            type_in(ctx, n, p, &split::kept(message, &parts, &here))?;
        }
    }
    for &c in &children {
        start(ctx, n, c)?;
    }
    if left {
        // Each is a conversation of its own.
        run::show(ctx, children[0], true)?;
    }
    Ok(children)
}

/// The nitty's pane, when its harness runs.
fn running(ctx: &Ctx, n: &Nitty) -> Result<Option<String>> {
    Ok(ctx
        .tmux
        .pane_of(n.id)?
        .filter(|p| p.state == "running" && !p.dead)
        .map(|p| p.id))
}

/// Starts a new subject's session, on the harness of the nitty it came from.
pub(crate) fn start(ctx: &Ctx, n: &Nitty, child: NittyId) -> Result<()> {
    run::open(ctx, child, ctx.same_as(n)).map(drop)
}

/// A new prompt waiting to be split, under `.nanonities/`: when it was sent,
/// the harness asked for (`-` for the configured one) and the plan; then the
/// prompt.
const NEW_SPLIT: &str = "new-split";

/// Where the subjects of a new prompt go, or none when it is about one, or
/// that is not known. No session holds any of them yet, so parts are only
/// compared to each other.
fn new_plan(ctx: &Ctx, text: &str) -> Result<Option<Plan>> {
    let s = ctx.launch_settings()?;
    let texts = part_texts(text, s.min_words);
    if s.split_below <= 0.0 || texts.is_empty() {
        return Ok(None);
    }
    let until = Until::for_a_line();
    let scored = |t: &String| until.scores(t, &texts, texts.len());
    let Some(alike) = texts.iter().map(scored).collect::<Option<Vec<_>>>() else {
        return Ok(None);
    };
    let plan = split::plan(&vec![false; texts.len()], |i, j| {
        alike[i][j].is_some_and(|a| a >= s.split_below)
    });
    Ok((plan.new.len() > 1).then_some(plan))
}

/// A prompt for a new chat: opens and shows it, or, when it holds several
/// subjects, lets it wait as a cut does and returns none. `kept` runs once
/// the store has the text, before the chat is shown: that may end the pane
/// this runs in.
pub fn new_prompt(ctx: &Ctx, text: &str, harness: Option<Harness>, kept: impl FnOnce()) -> Result<Option<NittyId>> {
    anyhow::ensure!(
        !new_waits(&ctx.store),
        "the prompt before this one still waits for its chats"
    );
    // Without the model it is one chat.
    if let Ok(Some(plan)) = new_plan(ctx, text) {
        offer_new(&ctx.store, text, harness, &plan)?;
        kept();
        return Ok(None);
    }
    open_new(ctx, text, harness, kept).map(Some)
}

/// Holds a new prompt for [`WAIT`], then opens a chat for each of its subjects.
pub fn offer_new(store: &Store, text: &str, harness: Option<Harness>, plan: &Plan) -> Result<()> {
    let held = format!(
        "{} {} {plan}\n{text}",
        clock::millis(),
        harness.map_or("-", Harness::name)
    );
    Ok(crate::store::replace(&store.dir().join(NEW_SPLIT), &held)?)
}

/// Whether a new prompt waits to be split.
pub fn new_waits(store: &Store) -> bool {
    store.dir().join(NEW_SPLIT).is_file()
}

struct Held {
    at: u64,
    harness: Option<Harness>,
    plan: Result<Plan, split::BadPlan>,
    text: String,
}

fn held_new(store: &Store) -> Result<Option<Held>> {
    let path = store.dir().join(NEW_SPLIT);
    if !path.is_file() {
        return Ok(None);
    }
    let all = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let (head, text) = all.split_once('\n').context("the waiting prompt has no text")?;
    let mut head = head.splitn(3, ' ');
    let at = head.next().and_then(|t| t.parse().ok()).unwrap_or(0);
    let harness = head.next().and_then(|h| h.parse().ok());
    Ok(Some(Held {
        at,
        harness,
        plan: head.next().unwrap_or_default().parse(),
        text: text.to_string(),
    }))
}

fn open_new(ctx: &Ctx, text: &str, harness: Option<Harness>, kept: impl FnOnce()) -> Result<NittyId> {
    let n = ctx.store.create(None, &title_of(text), text)?;
    // From here the chat holds the text.
    kept();
    let _ = fs::remove_file(ctx.store.dir().join(NEW_SPLIT));
    run::open(
        ctx,
        n.id,
        crate::domain::config::Layer {
            harness,
            ..crate::domain::config::Layer::default()
        },
    )?;
    run::show(ctx, n.id, true)?;
    Ok(n.id)
}

/// Alt+Shift+s on a new prompt that waits: one chat has all of it.
pub fn keep_new(ctx: &Ctx) -> Result<Option<NittyId>> {
    let Some(h) = held_new(&ctx.store)? else {
        return Ok(None);
    };
    cases::add(&ctx.store, &Case::KeptWhole { line: &h.text });
    open_new(ctx, &h.text, h.harness, || {}).map(Some)
}

/// Opens the chats of a new prompt that has waited long enough: top-level
/// ones, each seeded with the whole prompt and its own part marked. The
/// first is shown.
pub fn split_new(ctx: &Ctx) -> Result<Option<Vec<NittyId>>> {
    let Some(h) = held_new(&ctx.store)? else {
        return Ok(None);
    };
    if u128::from(clock::millis().saturating_sub(h.at)) < WAIT.as_millis() {
        return Ok(None);
    }
    let parts = split::parts(&h.text, ctx.launch_settings()?.min_words);
    let Some(plan) = h.plan.ok().filter(|p| p.new.iter().flatten().all(|&i| i < parts.len())) else {
        // The plan does not match the prompt: nothing is lost in one chat.
        return open_new(ctx, &h.text, h.harness, || {}).map(|id| Some(vec![id]));
    };
    let mut ids = Vec::new();
    for group in &plan.new {
        let own = split::text(&h.text, &parts, group);
        let seed = format!("{}\n\n{}", split::NOTE, split::marked(&h.text, &parts, group));
        ids.push(ctx.store.create(None, &title_of(split::unnumbered(&own)), &seed)?.id);
    }
    fs::remove_file(ctx.store.dir().join(NEW_SPLIT))?;
    for &id in &ids {
        run::open(
            ctx,
            id,
            crate::domain::config::Layer {
                harness: h.harness,
                ..crate::domain::config::Layer::default()
            },
        )?;
    }
    run::show(ctx, ids[0], true)?;
    Ok(Some(ids))
}

/// Creates the nitty of a new subject at `place`: titled by `about`,
/// seeded with the names of `n` and of its parent, a `note` if any, and `line`.
pub(crate) fn new_subject(ctx: &Ctx, n: &Nitty, place: &Place, about: &str, note: &str, line: &str) -> Result<NittyId> {
    let under = match place.parent.and_then(|p| ctx.store.get(p).ok()) {
        Some(p) => format!("{} \"{}\", the chat it is shown under.", p.id, p.title),
        None => "none, a top-level chat.".into(),
    };
    let seed = format!(
        "New subject, from nitty {} \"{}\".\nParent: {under}{}{note}\n\n{line}",
        n.id,
        n.title,
        if note.is_empty() { "" } else { "\n" },
    );
    let child = create::create_from(&ctx.store, place.parent, &title_of(about), &seed, Some(n.id))?;
    if let Some(late) = &place.late {
        // Without it the chat only keeps the place it has.
        late.keep(&child).ok();
    }
    Ok(child.id)
}

/// The parent of a new subject. The conversation it was typed in comes first:
/// a line that goes on with it goes at its end, under `n`, even when an earlier
/// chat of it is more alike. Else the most similar other chat, or none (the
/// top) when nothing reaches `[shift] place_above`. It only decides where the
/// new nitty sits. Without the scores it stays under `n`, until they come.
pub fn placement(ctx: &Ctx, n: &Nitty, message: &str) -> Option<NittyId> {
    placed(ctx, n, message).parent
}

fn placed(ctx: &Ctx, n: &Nitty, message: &str) -> Place {
    let cfg = ctx.launch_settings().map(|s| bars(&s)).unwrap_or_default();
    let until = Until::for_a_line();
    let Ok(chats) = Chats::read(&ctx.store) else {
        return Place {
            parent: Some(n.id),
            late: None,
        };
    };
    let reply = alike::last_turn(&ctx.store, n, message).map_or(String::new(), |t| t.reply());
    // The harness may have recorded the line this is a part of.
    let mut home = chats.home(n.id, message, classify::reply_lines(&reply, cfg.min_words()));
    home.retain(|t| !t.contains(message.trim()));
    let scored = chats.score(n.id, message, home.clone(), until);
    let parent = scored.as_ref().map_or(Some(n.id), |s| late::place(n.id, s, &cfg));
    let known = home.is_empty() || scored.is_some_and(|s| s.whole);
    let late = (!known && embedding::enabled()).then(|| Late::new(message, n.id, home, parent));
    Place { parent, late }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::Duration as StdDuration;

    #[test]
    fn claude_user_lines_are_the_users_own() {
        let t = [
            r#"{"type":"user","message":{"role":"user","content":"first question here"}}"#,
            r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"an answer"}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"ls output"}]}}"#,
            r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"<local-command-caveat>x"}}"#,
            r#"{"type":"user","message":{"role":"user","content":"<command-name>/clear</command-name>"}}"#,
            r#"{"type":"user","isSidechain":true,"message":{"role":"user","content":"a subagent's task"}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"text","text":"second"},{"type":"image"}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":"<task-notification>\n<task-id>a1</task-id>"}}"#,
            r#"{"type":"user","message":{"role":"user","content":"<agent-message from=\"a1\">\nreport"}}"#,
            "not json",
        ]
        .join("\n");
        assert_eq!(claude_user_lines(&t), ["first question here", "second"]);
    }

    #[test]
    fn the_last_reply_is_the_text_after_the_last_user_line() {
        use crate::domain::entry::Entry::*;
        let e = [
            User("first".into()),
            Assistant("old 1. a".into()),
            User("second".into()),
            Assistant("let me look".into()),
            Tool("Read: x".into()),
            Assistant("1. yes\n2. no".into()),
        ];
        assert_eq!(last_reply(&e, "third"), "let me look\n1. yes\n2. no");
        let mut held = e.to_vec();
        held.push(User("third".into()));
        assert_eq!(last_reply(&held, " third "), "let me look\n1. yes\n2. no");
        assert_eq!(last_reply(&[], "x"), "");
    }

    #[test]
    fn an_offer_waits_then_is_due_and_a_stay_clears_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let n = store.create(None, "topic", "seed").unwrap();
        offer(&store, n.id, "a different subject entirely").unwrap();
        assert!(waiting(&store, n.id));
        assert!(due(&store).unwrap().is_empty());
        thread::sleep(StdDuration::from_millis(1100));
        assert_eq!(due(&store).unwrap(), [n.id]);
        offer_budget(&store, n.id, "go on with it").unwrap();
        assert_eq!(waiting_ids(&store).unwrap(), [(n.id, true)]);
        // stay needs a pane; the file half is what the hook reads.
        held::let_pass(&n).unwrap();
        held::drop_offer(&n).unwrap();
        assert!(!waiting(&store, n.id));
        assert!(held::may_pass(&n));
    }
}
