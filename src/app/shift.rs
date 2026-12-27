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

use crate::app::conversation::turns_of;
use crate::app::create;
use crate::app::ctx::Ctx;
use crate::app::run;
use crate::domain::classify::{self, Verdict};
use crate::domain::clock;
use crate::domain::config::ShiftCfg;
use crate::domain::harness::Harness;
use crate::domain::nitty::NittyId;
use crate::domain::nitty::{Nitty, without_header};
use crate::domain::relay::Relay;
use crate::domain::shift::{Accepted, HandingOff, HoldReason, Offer, SubjectShift, WAIT};
use crate::domain::split::{self, Plan};
use crate::domain::text::{self, title_of};
use crate::domain::turn;
use crate::harness::thread::claude_user_lines;
use crate::store::Store;
use crate::store::embedding;
use crate::store::held::{self, through};
use crate::store::notice;
use anyhow::{Context, Result};
use std::fs;
use std::path::PathBuf;

/// Whether `message` is still nitty `id`'s subject, given its recent user
/// lines (oldest first) and the session's last reply. The model is loaded
/// only when a score is needed. A session's first line is never cut: it is
/// the seed, with its `[nanonities]` header, and always belongs to its own
/// nitty. A closing request is never cut either: it has no subject of its
/// own. A line that answers the last reply is not cut either, only the
/// budget can still move it: it names one of the numbered points, says yes
/// or no to a question, or is similar to one of the reply's lines. Any other
/// line may be split: see [`split_plan`]. Over budget, the same subject takes
/// a higher score, since the session is left anyway.
pub fn judge(ctx: &Ctx, id: NittyId, lines: &[String], reply: &str, message: &str) -> Result<Verdict> {
    // The first message tells of the chats before too, in its header and in the
    // seed's first line: not what this one is about.
    let own = |l: &str| {
        let line = without_header(l);
        if line.len() < l.len() {
            classify::about("", line)
        } else {
            line.to_string()
        }
    };
    let lines: Vec<String> = lines.iter().map(|l| own(turn::strip(l))).collect();
    let message = turn::strip(message);
    if lines.iter().all(|l| l.trim().is_empty())
        || message.trim_start().starts_with("[nanonities]")
        || classify::is_closing(message)
    {
        return Ok(Verdict::Same);
    }
    let n = ctx.store.get(id)?;
    let settings = ctx.launch_settings()?;
    let context = classify::context(&n.title, lines.iter().map(String::as_str), settings.window);
    let cfg = ShiftCfg {
        min_words: Some(settings.min_words),
        same_above: Some(settings.same_above),
        same_above_over_budget: Some(settings.same_above_over_budget),
        window: Some(settings.window),
        here_above: Some(settings.here_above),
        place_above: Some(settings.place_above),
        join_above: Some(settings.join_above),
        answer_above: Some(settings.answer_above),
        split_below: Some(settings.split_below),
    };
    let answer = classify::is_answer(message, reply) || classify::is_yes_no(message, reply);
    let score = if answer || text::words(message) < cfg.min_words() || context.trim().is_empty() {
        None
    } else {
        embedding::score(message, &context).ok()
    };
    let over = over_budget(ctx, &n, settings.budget_cut);
    let mut v = if answer {
        Verdict::Same
    } else {
        classify::verdict(message, &context, score, over, &cfg)
    };
    if v == Verdict::Shift
        && embedding::reply_score(message, reply, cfg.min_words()).is_ok_and(|s| s >= cfg.answer_above())
    {
        v = Verdict::Same;
    }
    if !answer {
        v = match split_plan(message, &context, reply, &cfg) {
            // Without a part that stays, a line that belongs here as a whole
            // is not split.
            Ok(Some(p)) if p.new.is_empty() => v,
            Ok(Some(p)) if !p.here.is_empty() || (v == Verdict::Shift && p.new.len() > 1) => Verdict::Split(p),
            _ => v,
        };
    }
    if v == Verdict::Same && over {
        return Ok(Verdict::Budget);
    }
    Ok(v)
}

/// Where the parts of `message` go, or none when it has no parts. A part
/// stays when it would as a line of its own; it is new only when it is
/// also under `split_below` for the session's subject and for every part
/// that stays.
fn split_plan(message: &str, context: &str, reply: &str, cfg: &ShiftCfg) -> Result<Option<Plan>> {
    let below = cfg.split_below();
    let parts = split::parts(message, cfg.min_words());
    if below <= 0.0 || parts.is_empty() || context.trim().is_empty() {
        return Ok(None);
    }
    let texts: Vec<String> = parts
        .iter()
        .map(|r| split::unnumbered(&message[r.clone()]).to_string())
        .collect();
    let mut stays = Vec::new();
    let mut alike = Vec::new();
    for t in &texts {
        stays.push(
            classify::is_closing(t)
                || embedding::score(t, context)? >= below.min(cfg.same_above())
                || embedding::reply_score(t, reply, cfg.min_words())? >= cfg.answer_above(),
        );
        alike.push(embedding::scores(t, &texts)?);
    }
    Ok(Some(split::plan(&stays, |i, j| alike[i][j] >= below)))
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
    /// Over budget: its session was asked for a handoff, if it still runs.
    HandingOff,
}

/// Makes the cut of a nitty's line on offer.
pub fn accept(ctx: &Ctx, id: NittyId) -> Result<Done> {
    let n = ctx.store.get(id)?;
    let offer = held::offer(&n)?.with_context(|| format!("nitty {id}: no line waits"))?;
    match offer.accept() {
        Accepted::NewSubject(line) => {
            let parent = placement(ctx, &n, &line);
            Ok(Done::Opened(vec![open_subject(ctx, &n, parent, &line)?]))
        }
        Accepted::Split(line, plan) => Ok(Done::Opened(open_split(ctx, &n, &line, plan)?)),
        Accepted::HandingOff(waits) => {
            match running(ctx, &n)? {
                Some(pane) => ask_handoff(ctx, &n, &waits, &pane)?,
                // Nothing to hand off from: the line opens a child without one.
                // It goes on with this chat's topic, so nothing is looked for.
                None => drop(open_subject(ctx, &n, Some(n.id), &waits.line)?),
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
    let line = shift.refuse();
    match pane {
        None => crate::app::headless::send(ctx, id, &line)?,
        // Enter sends it again.
        Some(pane) if in_input => ctx.tmux.keys(&pane, &["Enter"])?,
        Some(pane) => ctx.tmux.type_line(&pane, &line)?,
    }
    Ok(true)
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

/// The waiting line of the shown nitty, if it is still waiting.
pub fn waiting(store: &Store, id: NittyId) -> bool {
    store.get(id).is_ok_and(|n| held::holds_line(&n))
}

/// Opens the child under `parent`, and drops the waiting line.
fn open_subject(ctx: &Ctx, n: &Nitty, parent: Option<NittyId>, line: &str) -> Result<NittyId> {
    let child = new_subject(ctx, n, parent, line, "", line.trim())?;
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
        children.push(new_subject(
            ctx,
            n,
            placement(ctx, n, about),
            about,
            split::NOTE,
            &seed,
        )?);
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

/// Where the subjects of a new prompt go, or none when it is about one. No
/// session holds any of them yet, so parts are only compared to each other.
fn new_plan(ctx: &Ctx, text: &str) -> Result<Option<Plan>> {
    let s = ctx.launch_settings()?;
    let parts = split::parts(text, s.min_words);
    if s.split_below <= 0.0 || parts.is_empty() {
        return Ok(None);
    }
    let texts: Vec<String> = parts
        .iter()
        .map(|r| split::unnumbered(&text[r.clone()]).to_string())
        .collect();
    let alike = texts
        .iter()
        .map(|t| embedding::scores(t, &texts))
        .collect::<Result<Vec<_>, _>>()?;
    let plan = split::plan(&vec![false; texts.len()], |i, j| alike[i][j] >= s.split_below);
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

/// Creates the nitty of a new subject under `parent`: titled by `about`,
/// seeded with the names of `n` and of its parent, a `note` if any, and `line`.
fn new_subject(ctx: &Ctx, n: &Nitty, parent: Option<NittyId>, about: &str, note: &str, line: &str) -> Result<NittyId> {
    let under = match parent.and_then(|p| ctx.store.get(p).ok()) {
        Some(p) => format!("{} \"{}\", the chat it is shown under.", p.id, p.title),
        None => "none, a top-level chat.".into(),
    };
    let seed = format!(
        "New subject, from nitty {} \"{}\".\nParent: {under}{}{note}\n\n{line}",
        n.id,
        n.title,
        if note.is_empty() { "" } else { "\n" },
    );
    Ok(create::create_from(&ctx.store, parent, &title_of(about), &seed, Some(n.id))?.id)
}

/// The parent of a new subject. The conversation it was typed in comes first:
/// a line that goes on with it goes at its end, under `n`, even when an earlier
/// chat of it is more alike. Else the most similar nitty anywhere in the tree,
/// or none (the top) when nothing reaches `[shift] place_above`. It only decides
/// where the new nitty sits. Without the model it stays under `n`.
pub fn placement(ctx: &Ctx, n: &Nitty, message: &str) -> Option<NittyId> {
    let Ok(mut all) = ctx.store.all() else {
        return Some(n.id);
    };
    let (here, above) = ctx
        .launch_settings()
        .map_or((ShiftCfg::HERE_ABOVE, ShiftCfg::PLACE_ABOVE), |s| {
            (s.here_above, s.place_above)
        });
    let path = n.ancestors.iter().filter_map(|id| all.iter().find(|a| a.id == *id));
    let prompts: Vec<String> = path
        .chain([n])
        .flat_map(|c| turns_of(&ctx.store, c))
        .map(|t| t.prompt)
        .collect();
    let written = classify::written(&prompts, message);
    if !written.is_empty() && embedding::score(message, &written).is_ok_and(|s| s >= here) {
        return Some(n.id);
    }
    // Shallow first, then by id: a tie goes to the deeper, then the newer.
    all.sort_by_key(|a| (a.level(), a.id));
    let texts: Vec<String> = all.iter().map(|a| classify::about(&a.title, &a.seed)).collect();
    match embedding::scores(message, &texts) {
        Ok(scores) => {
            let scored: Vec<(NittyId, f32)> = all.iter().map(|a| a.id).zip(scores).collect();
            classify::place(&scored, above)
        }
        Err(_) => Some(n.id),
    }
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
