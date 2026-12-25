//! A subject cut: the line waits one second, then opens a child, unless
//! Alt+Shift+s sends it back into the session that was withheld from.
//!
//! The files live in the nitty's folder. `shift` is the waiting line.
//! `shift-pass` tells the hook (pi's or claude's) to let the next line
//! through.
//!
//! The budget cut uses the same wait: a line on the same subject, sent
//! while the context is over budget, waits one second too; then n8s types
//! the handoff prompt, keeps the line in `handoff-wait`, and once the
//! session has written `handoff.md` the line opens a child seeded with it.
//!
//! A line holding several subjects waits the same way, whole, with its
//! plan (`split.rs`): then each new part opens a chat, and the parts of the
//! current subject are typed into the session.
//!
//! A new prompt with several subjects waits too, in `.nanonities/new-split`,
//! since it has no nitty yet: then each subject opens a chat, or, with
//! Alt+Shift+s, the whole prompt opens one.

use crate::classify::{self, Verdict};
use crate::config::ShiftCfg;
use crate::nitty::{AGENTS, ASKING, NITTY, Nitty, Store, WAITING, without_header};
use crate::notice;
use crate::run::{self, Ctx};
use crate::split::{self, Plan};
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const SHIFT: &str = "shift";
pub const PASS: &str = "shift-pass";
pub const USAGE: &str = "usage";
/// The line waiting for its session's handoff.
pub const HANDOFF_WAIT: &str = "handoff-wait";
/// The handoff the session writes when its context is over budget.
pub const HANDOFF: &str = "handoff.md";
/// How long a withheld line waits for Alt+Shift+s.
pub const WAIT: Duration = Duration::from_secs(1);
pub const EXTENSION: &str = include_str!("pi-shift.ts");

pub fn extension_path(store: &Store) -> PathBuf {
    store.dir().join("pi-shift.ts")
}

/// Writes the pi hook next to the nitties. The same text every time.
pub fn install_extension(store: &Store) -> Result<PathBuf> {
    let path = extension_path(store);
    fs::write(&path, EXTENSION).with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

/// The claude hook's settings, given with `--settings`: `n8s
/// claude-submit` on every prompt, `n8s claude-stop` at the end of every
/// turn, `n8s claude-ask` when it asks the user, `n8s claude-gate` before
/// every shell command, `n8s edited` after every file edit, and the relay's
/// `n8s claude-before` and `n8s claude-after` around every tool. `connectors` off, the claude.ai
/// ones are not loaded. Written at each launch, since the path of the
/// binary may change.
pub fn install_claude_settings(store: &Store, exe: &Path, connectors: bool) -> Result<PathBuf> {
    let path = store.dir().join("claude-settings.json");
    let exe = sh_quote(&exe.display().to_string());
    let hook =
        |sub: &str| serde_json::json!([ { "hooks": [ { "type": "command", "command": format!("{exe} {sub}") } ] } ]);
    let mut edited = hook("edited");
    edited[0]["matcher"] = "Edit|Write".into();
    // claude goes on when a hook fails: a gate that cannot run asks.
    let unsure = sh_quote(&crate::approve::asks("n8s could not check this command"));
    let mut gate = hook("claude-gate");
    gate[0]["matcher"] = "Bash".into();
    gate[0]["hooks"][0]["command"] = format!("{exe} claude-gate || echo {unsure}").into();
    let both = |a: serde_json::Value, sub: &str| serde_json::json!([a[0], hook(sub)[0]]);
    let (before, after) = (both(gate, "claude-before"), both(edited, "claude-after"));
    let mut json = serde_json::json!({
        "hooks": { "UserPromptSubmit": hook("claude-submit"), "Stop": hook("claude-stop"), "PermissionRequest": hook("claude-ask"), "PreToolUse": before, "PostToolUse": after, "PostToolUseFailure": hook("claude-after") }
    });
    if !connectors {
        json["disableClaudeAiConnectors"] = true.into();
    }
    fs::write(&path, serde_json::to_string_pretty(&json)?).with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

/// Whether this claude command has the settings with the hook that has some
/// commands always asked, whatever claude's mode.
pub fn gated(argv: &[String]) -> bool {
    let file = argv
        .iter()
        .position(|a| a == "--settings")
        .and_then(|i| argv.get(i + 1));
    let json = file
        .and_then(|f| fs::read_to_string(f).ok())
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .unwrap_or_default();
    let list = |v: &serde_json::Value| v.as_array().cloned().unwrap_or_default();
    list(&json["hooks"]["PreToolUse"])
        .iter()
        .filter(|g| g["matcher"] == "Bash")
        .flat_map(|g| list(&g["hooks"]))
        .any(|h| h["command"].as_str().is_some_and(|c| c.contains(" claude-gate")))
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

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
pub fn judge(ctx: &Ctx, id: u32, lines: &[String], reply: &str, message: &str) -> Result<Verdict> {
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
    let lines: Vec<String> = lines.iter().map(|l| own(notice::strip(l))).collect();
    let message = notice::strip(message);
    if lines.iter().all(|l| l.trim().is_empty())
        || message.trim_start().starts_with("[nanonities]")
        || classify::is_closing(message)
    {
        return Ok(Verdict::Same);
    }
    let n = ctx.store.get(id)?;
    let settings = ctx.launch_settings()?;
    let context = classify::context(&n.meta.title, lines.iter().map(String::as_str), settings.window);
    let cfg = ShiftCfg {
        min_words: Some(settings.min_words),
        same_above: Some(settings.same_above),
        same_above_over_budget: Some(settings.same_above_over_budget),
        window: Some(settings.window),
        place_above: Some(settings.place_above),
        join_above: Some(settings.join_above),
        answer_above: Some(settings.answer_above),
        split_below: Some(settings.split_below),
    };
    let answer = classify::is_answer(message, reply) || classify::is_yes_no(message, reply);
    let score = if answer || classify::words(message) < cfg.min_words() || context.trim().is_empty() {
        None
    } else {
        classify::score(message, &context).ok()
    };
    let over = over_budget(ctx, &n, settings.budget_cut);
    let mut v = if answer {
        Verdict::Same
    } else {
        classify::verdict(message, &context, score, over, &cfg)
    };
    if v == Verdict::Shift
        && classify::reply_score(message, reply, cfg.min_words()).is_ok_and(|s| s >= cfg.answer_above())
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
                || classify::score(t, context)? >= below.min(cfg.same_above())
                || classify::reply_score(t, reply, cfg.min_words())? >= cfg.answer_above(),
        );
        alike.push(classify::scores(t, &texts)?);
    }
    Ok(Some(split::plan(&stays, |i, j| alike[i][j] >= below)))
}

/// Whether the nitty's context, as its harness last reported it, has
/// reached `cut` tokens. A cut of 0 is off.
pub fn over_budget(ctx: &Ctx, n: &crate::nitty::Nitty, cut: u64) -> bool {
    cut > 0 && crate::usage::of(&ctx.store.root, n).is_some_and(|u| u.held() >= cut)
}

/// Takes the `shift-pass` marker: true once after Alt+Shift+s.
fn take_pass(store: &Store, id: u32) -> Result<bool> {
    let pass = store.get(id)?.file(PASS);
    if pass.exists() {
        fs::remove_file(pass)?;
        return Ok(true);
    }
    Ok(false)
}

/// A line went through to nitty `id`'s session: the session is no longer
/// waiting, and a line the user wrote moves the chat up in "Recent chats".
/// The prompts n8s types itself and agents' messages do not.
pub fn through(store: &Store, id: u32, line: &str) -> Result<()> {
    let n = store.get(id)?;
    for f in [WAITING, ASKING].map(|f| n.file(f)) {
        if f.exists() {
            fs::remove_file(f)?;
        }
    }
    let line = line.trim_start();
    let typed = ["[nanonities]", crate::harness::HANDOFF_PREFIX];
    if !line.is_empty() && !typed.iter().any(|p| line.starts_with(p)) && !crate::thread::from_agent(line) {
        store.wrote(&n)?;
        crate::relay::new_turn(&n)?;
    }
    Ok(())
}

/// What claude's `UserPromptSubmit` hook prints for one prompt: a block on a
/// new subject, after the line is offered; the notice, if a shared file
/// changed, when the line goes through; nothing otherwise. `input` is the
/// hook's JSON (`prompt`, `transcript_path`).
pub fn claude_submit(ctx: &Ctx, id: u32, input: &str) -> Result<Option<String>> {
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
    if crate::thread::from_agent(text) {
        through(&ctx.store, id, text)?;
        return Ok(None);
    }
    // n8s judged the line before it sent it.
    if std::env::var_os(crate::drive::DRIVEN).is_some() || take_pass(&ctx.store, id)? {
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
    let reply = last_reply(&crate::thread::claude(&transcript), text);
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
fn notice_context(ctx: &Ctx, id: u32) -> Result<Option<String>> {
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
pub fn last_reply(entries: &[crate::thread::Entry], prompt: &str) -> String {
    reply_texts(entries, prompt).join("\n")
}

fn reply_texts<'a>(entries: &'a [crate::thread::Entry], prompt: &str) -> Vec<&'a str> {
    use crate::thread::Entry;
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

/// The user's own lines in a claude transcript (JSONL), oldest first.
pub fn claude_user_lines(transcript: &str) -> Vec<String> {
    transcript
        .lines()
        .filter_map(|line| claude_user_line(&serde_json::from_str(line).ok()?))
        .collect()
}

/// The user's own line that an entry of a claude transcript is, if it is one:
/// not a tool result, not a meta entry, not a slash command, not a subagent's.
pub fn claude_user_line(v: &serde_json::Value) -> Option<String> {
    if v["type"] != "user" || v["isMeta"] == true || v["isSidechain"] == true || v["isCompactSummary"] == true {
        return None;
    }
    let text = match &v["message"]["content"] {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(blocks) => blocks
            .iter()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return None,
    };
    let t = text.trim();
    let own = !(t.is_empty()
        || t.starts_with("<command-")
        || t.starts_with("<local-command")
        || crate::thread::from_agent(t));
    own.then(|| t.to_string())
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Holds `message` for [`WAIT`]. A second offer replaces the first.
pub fn offer(store: &Store, id: u32, message: &str) -> Result<()> {
    hold(store, id, message, "")
}

/// Holds `message` for [`WAIT`], then asks for a handoff.
pub fn offer_budget(store: &Store, id: u32, message: &str) -> Result<()> {
    hold(store, id, message, " budget")
}

/// Holds `message` for [`WAIT`], then sends its parts where `plan` says.
pub fn offer_split(store: &Store, id: u32, message: &str, plan: &Plan) -> Result<()> {
    hold(store, id, message, &format!(" split {plan}"))
}

fn hold(store: &Store, id: u32, message: &str, kind: &str) -> Result<()> {
    let n = store.get(id)?;
    let text = format!("{}{kind}\n{}", now_ms(), message);
    let path = n.file(SHIFT);
    fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
    let pass = n.file(PASS);
    if pass.exists() {
        fs::remove_file(pass)?;
    }
    Ok(())
}

struct Pending {
    id: u32,
    at: u128,
    message: String,
    budget: bool,
}

fn pending(store: &Store) -> Result<Vec<Pending>> {
    let mut out = Vec::new();
    for n in store.all()? {
        let path = n.file(SHIFT);
        if !path.is_file() {
            continue;
        }
        let text = fs::read_to_string(&path)?;
        let Some((head, message)) = text.split_once('\n') else {
            continue;
        };
        let mut head = head.split_whitespace();
        let Some(Ok(at)) = head.next().map(str::parse::<u128>) else {
            continue;
        };
        let budget = head.next() == Some("budget");
        out.push(Pending {
            id: n.id,
            at,
            message: message.to_string(),
            budget,
        });
    }
    Ok(out)
}

/// Nitties with a line still waiting: true for a budget cut.
pub fn waiting_ids(store: &Store) -> Result<Vec<(u32, bool)>> {
    let mut out: Vec<(u32, bool)> = pending(store)?.into_iter().map(|p| (p.id, p.budget)).collect();
    out.extend(
        store
            .all()?
            .into_iter()
            .filter(|n| n.file(HANDOFF_WAIT).is_file())
            .map(|n| (n.id, true)),
    );
    Ok(out)
}

/// Lines that have waited long enough, and were not refused: the id, the
/// line, and whether it is a budget cut.
pub fn due(store: &Store) -> Result<Vec<(u32, String, bool)>> {
    let now = now_ms();
    Ok(pending(store)?
        .into_iter()
        .filter(|p| now.saturating_sub(p.at) >= WAIT.as_millis())
        .map(|p| (p.id, p.message, p.budget))
        .collect())
}

/// A budget cut's line has waited: the session is asked for its handoff,
/// while its context is still cached, and the line waits for it.
pub fn ask_handoff(ctx: &Ctx, id: u32) -> Result<()> {
    let n = ctx.store.get(id)?;
    let path = n.file(SHIFT);
    let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let Some((_, message)) = text.split_once('\n') else {
        anyhow::bail!("nitty {id}: shift file has no message");
    };
    let Some(p) = ctx.tmux.pane_of(id)?.filter(|p| p.state == "running" && !p.dead) else {
        // Nothing to hand off from: the line opens a child without one.
        commit(ctx, id)?;
        return Ok(());
    };
    let handoff = n.file(HANDOFF);
    if handoff.exists() {
        fs::remove_file(&handoff)?;
    }
    fs::write(n.file(HANDOFF_WAIT), message)?;
    fs::remove_file(&path)?;
    crate::relay::new_turn(&n)?;
    if is_claude(&n) {
        // The blocked line is still in claude's input; ctrl+c empties it.
        ctx.tmux.keys(&p.id, &["C-c"])?;
    }
    type_in(ctx, &n, &p.id, &crate::harness::handoff_prompt(&handoff))
}

/// Nitties whose handoff is written while their line waits for it.
pub fn handoffs_ready(store: &Store) -> Result<Vec<u32>> {
    Ok(store
        .all()?
        .into_iter()
        .filter(|n| n.file(HANDOFF_WAIT).is_file() && fs::metadata(n.file(HANDOFF)).is_ok_and(|m| m.len() > 0))
        .map(|n| n.id)
        .collect())
}

/// The budget cut's child: under the same nitty, on the same harness, of the
/// same kind,
/// seeded with the handoff and then the user's line. The parent stays open.
pub fn commit_handoff(ctx: &Ctx, id: u32) -> Result<u32> {
    let n = ctx.store.get(id)?;
    let message = fs::read_to_string(n.file(HANDOFF_WAIT))?;
    let handoff = fs::read_to_string(n.file(HANDOFF))?;
    let seed = format!(
        "Continues nitty {} \"{}\", whose context went over budget. Its handoff:\n\n{}\n\n{}\n\n{}",
        n.id,
        n.meta.title,
        handoff.trim(),
        crate::prompt::LINE,
        message.trim()
    );
    let child = ctx
        .store
        .create_kind(Some(n.id), &n.meta.title, &seed, Some(n.id), &n.meta.kind)?;
    fs::remove_file(n.file(HANDOFF_WAIT))?;
    let layer = crate::config::Layer {
        harness: n.meta.harness.clone(),
        llm: n.meta.llm.clone(),
        ..crate::config::Layer::default()
    };
    run::open(ctx, child.id, layer)?;
    run::show(ctx, child.id, true)?;
    Ok(child.id)
}

/// Sends the waiting line back into its session, typed into its pane. The
/// hook (pi's or claude's) lets it through once.
pub fn stay(ctx: &Ctx, id: u32) -> Result<bool> {
    let n = ctx.store.get(id)?;
    let wait = n.file(HANDOFF_WAIT);
    if wait.is_file() {
        // The handoff was already asked for, and claude's input emptied:
        // the line is typed again, after the handoff turn.
        let message = fs::read_to_string(&wait)?;
        crate::relay::stay(&n)?;
        if crate::headless::takes(ctx, &n)? {
            fs::remove_file(&wait)?;
            return crate::headless::send(ctx, id, &message).map(|()| true);
        }
        let Some(p) = ctx.tmux.pane_of(id)? else {
            anyhow::bail!("nitty {id} has no pane to stay in");
        };
        fs::write(n.file(PASS), "")?;
        fs::remove_file(&wait)?;
        ctx.tmux.type_line(&p.id, &message)?;
        return Ok(true);
    }
    let path = n.file(SHIFT);
    if !path.is_file() {
        return Ok(false);
    }
    let text = fs::read_to_string(&path)?;
    let Some((head, message)) = text.split_once('\n') else {
        return Ok(false);
    };
    if head.ends_with(" budget") {
        crate::relay::stay(&n)?;
    }
    if crate::headless::takes(ctx, &n)? {
        fs::remove_file(&path)?;
        return crate::headless::send(ctx, id, message).map(|()| true);
    }
    let Some(p) = ctx.tmux.pane_of(id)? else {
        anyhow::bail!("nitty {id} has no pane to stay in");
    };
    fs::write(n.file(PASS), "")?;
    fs::remove_file(&path)?;
    if is_claude(&n) {
        // A blocked prompt stays in claude's input: Enter sends it again.
        ctx.tmux.keys(&p.id, &["Enter"])?;
    } else {
        ctx.tmux.type_line(&p.id, message)?;
    }
    Ok(true)
}

/// claude in its own screen: a line its hook blocked stays in its input.
fn is_claude(n: &crate::nitty::Nitty) -> bool {
    n.meta.harness.as_deref() == Some("claude") && !crate::headless::driven(n)
}

/// Gives n8s's own words, or a line that waited, to the running session.
fn type_in(ctx: &Ctx, n: &crate::nitty::Nitty, pane: &str, text: &str) -> Result<()> {
    if crate::headless::line(ctx, n, text)? {
        Ok(())
    } else {
        ctx.tmux.type_line(pane, text)
    }
}

/// The waiting line of the shown nitty, if it is still waiting.
pub fn waiting(store: &Store, id: u32) -> bool {
    store
        .get(id)
        .is_ok_and(|n| n.file(SHIFT).is_file() || n.file(HANDOFF_WAIT).is_file())
}

/// Opens the child, or a split line's, and drops the waiting line.
pub fn commit(ctx: &Ctx, id: u32) -> Result<Vec<u32>> {
    let n = ctx.store.get(id)?;
    let path = n.file(SHIFT);
    let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let Some((head, message)) = text.split_once('\n') else {
        anyhow::bail!("nitty {id}: shift file has no message");
    };
    if let Some((_, plan)) = head.split_once(" split ") {
        return commit_split(ctx, &n, message, plan.parse()?);
    }
    let child = new_subject(ctx, &n, message, "", message.trim())?;
    fs::remove_file(path)?;
    if let Some(p) = running(ctx, &n)?
        && is_claude(&n)
    {
        // The blocked line is still in claude's input; ctrl+c empties it.
        ctx.tmux.keys(&p, &["C-c"])?;
    }
    start(ctx, &n, child)?;
    run::show(ctx, child, true)?;
    Ok(vec![child])
}

/// A split line's chats: one per new subject, each seeded with the whole
/// line and its own part marked. The parts that stay are typed into the
/// session, which keeps the main area; without any, the first new chat is
/// shown. When the session has ended, they open a chat too.
fn commit_split(ctx: &Ctx, n: &Nitty, line: &str, plan: Plan) -> Result<Vec<u32>> {
    let message = notice::strip(line);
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
        children.push(new_subject(ctx, n, split::unnumbered(&own), split::NOTE, &seed)?);
    }
    fs::remove_file(n.file(SHIFT))?;
    if let Some(p) = &pane {
        if is_claude(n) {
            // The blocked line is still in claude's input; ctrl+c empties it.
            ctx.tmux.keys(p, &["C-c"])?;
        }
        if !here.is_empty() {
            // No hook judges a driven chat's lines: nothing to let through.
            if !crate::headless::driven(n) {
                fs::write(n.file(PASS), "")?;
            }
            type_in(ctx, n, p, &split::kept(message, &parts, &here))?;
        }
    }
    for &c in &children {
        start(ctx, n, c)?;
    }
    if left {
        // One conversation: the end of it is where the next line goes.
        let at = if crate::headless::in_main(ctx)? {
            children.len() - 1
        } else {
            0
        };
        run::show(ctx, children[at], true)?;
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
fn start(ctx: &Ctx, n: &Nitty, child: u32) -> Result<()> {
    let layer = crate::config::Layer {
        harness: n.meta.harness.clone(),
        llm: n.meta.llm.clone(),
        ..crate::config::Layer::default()
    };
    run::open(ctx, child, layer).map(drop)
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
        .map(|t| classify::scores(t, &texts))
        .collect::<Result<Vec<_>>>()?;
    let plan = split::plan(&vec![false; texts.len()], |i, j| alike[i][j] >= s.split_below);
    Ok((plan.new.len() > 1).then_some(plan))
}

/// A prompt for a new chat: opens and shows it, or, when it holds several
/// subjects, lets it wait as a cut does and returns none. `kept` runs once
/// the store has the text, before the chat is shown: that may end the pane
/// this runs in.
pub fn new_prompt(ctx: &Ctx, text: &str, harness: Option<String>, kept: impl FnOnce()) -> Result<Option<u32>> {
    anyhow::ensure!(
        !new_waits(&ctx.store),
        "the prompt before this one still waits for its chats"
    );
    // Without the model it is one chat.
    if let Ok(Some(plan)) = new_plan(ctx, text) {
        offer_new(&ctx.store, text, harness.as_deref(), &plan)?;
        kept();
        return Ok(None);
    }
    open_new(ctx, text, harness, kept).map(Some)
}

/// Holds a new prompt for [`WAIT`], then opens a chat for each of its subjects.
pub fn offer_new(store: &Store, text: &str, harness: Option<&str>, plan: &Plan) -> Result<()> {
    let held = format!("{} {} {plan}\n{text}", now_ms(), harness.unwrap_or("-"));
    crate::nitty::replace(&store.dir().join(NEW_SPLIT), &held)
}

/// Whether a new prompt waits to be split.
pub fn new_waits(store: &Store) -> bool {
    store.dir().join(NEW_SPLIT).is_file()
}

struct Held {
    at: u128,
    harness: Option<String>,
    plan: Result<Plan>,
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
    let harness = head.next().filter(|h| *h != "-").map(String::from);
    Ok(Some(Held {
        at,
        harness,
        plan: head.next().unwrap_or_default().parse(),
        text: text.to_string(),
    }))
}

fn open_new(ctx: &Ctx, text: &str, harness: Option<String>, kept: impl FnOnce()) -> Result<u32> {
    let n = ctx.store.create(None, &title_of(text), text)?;
    // From here the chat holds the text.
    kept();
    let _ = fs::remove_file(ctx.store.dir().join(NEW_SPLIT));
    run::open(
        ctx,
        n.id,
        crate::config::Layer {
            harness,
            ..crate::config::Layer::default()
        },
    )?;
    run::show(ctx, n.id, true)?;
    Ok(n.id)
}

/// Alt+Shift+s on a new prompt that waits: one chat has all of it.
pub fn keep_new(ctx: &Ctx) -> Result<Option<u32>> {
    let Some(h) = held_new(&ctx.store)? else {
        return Ok(None);
    };
    open_new(ctx, &h.text, h.harness, || {}).map(Some)
}

/// Opens the chats of a new prompt that has waited long enough: top-level
/// ones, each seeded with the whole prompt and its own part marked. The
/// first is shown.
pub fn split_new(ctx: &Ctx) -> Result<Option<Vec<u32>>> {
    let Some(h) = held_new(&ctx.store)? else {
        return Ok(None);
    };
    if now_ms().saturating_sub(h.at) < WAIT.as_millis() {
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
            crate::config::Layer {
                harness: h.harness.clone(),
                ..crate::config::Layer::default()
            },
        )?;
    }
    run::show(ctx, ids[0], true)?;
    Ok(Some(ids))
}

/// Creates the nitty of a new subject: titled and placed by `about`, seeded
/// with a pointer to `n`, a `note` if any, and `line`.
fn new_subject(ctx: &Ctx, n: &Nitty, about: &str, note: &str, line: &str) -> Result<u32> {
    let pointer = n.file(AGENTS);
    let pointer = if pointer.exists() { pointer } else { n.file(NITTY) };
    let seed = format!(
        "New subject, from nitty {} \"{}\".\nParent: {}{}{note}\n\n{line}",
        n.id,
        n.meta.title,
        pointer.display(),
        if note.is_empty() { "" } else { "\n" },
    );
    let parent = placement(ctx, n, about);
    Ok(ctx.store.create_from(parent, &title_of(about), &seed, Some(n.id))?.id)
}

/// The parent of a new subject: the most similar nitty anywhere in the tree,
/// or none (the top) when nothing reaches `[shift] place_above`. Placement
/// follows meaning, not where the line was typed; the match only decides
/// where the new nitty sits. Without the model it stays under `n`.
pub fn placement(ctx: &Ctx, n: &crate::nitty::Nitty, message: &str) -> Option<u32> {
    let Ok(mut all) = ctx.store.all() else {
        return Some(n.id);
    };
    // Shallow first, then by id: a tie goes to the deeper, then the newer.
    all.sort_by_key(|a| (a.level(), a.id));
    let texts: Vec<String> = all.iter().map(|a| classify::about(&a.meta.title, &a.seed)).collect();
    let above = ctx
        .launch_settings()
        .map_or(crate::config::ShiftCfg::PLACE_ABOVE, |s| s.place_above);
    match classify::scores(message, &texts) {
        Ok(scores) => {
            let scored: Vec<(u32, f32)> = all.iter().map(|a| a.id).zip(scores).collect();
            classify::place(&scored, above)
        }
        Err(_) => Some(n.id),
    }
}

pub fn title_of(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("untitled");
    if line.chars().count() <= 60 {
        return line.to_string();
    }
    let cut: String = line.chars().take(59).collect();
    format!("{}…", cut.trim_end())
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
        use crate::thread::Entry::*;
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
    fn the_claude_settings_run_this_binary_on_every_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let path = install_claude_settings(&store, Path::new("/opt/it's/n8s"), true).unwrap();
        let read = |p: PathBuf| serde_json::from_str::<serde_json::Value>(&fs::read_to_string(p).unwrap()).unwrap();
        let v = read(path);
        assert!(v.get("disableClaudeAiConnectors").is_none());
        let off = read(install_claude_settings(&store, Path::new("/opt/it's/n8s"), false).unwrap());
        assert_eq!(off["disableClaudeAiConnectors"], true);
        assert_eq!(off["hooks"], v["hooks"]);
        let cmd = &v["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"];
        assert_eq!(cmd, r#"'/opt/it'\''s/n8s' claude-submit"#);
        assert_eq!(
            v["hooks"]["PermissionRequest"][0]["hooks"][0]["command"],
            r#"'/opt/it'\''s/n8s' claude-ask"#
        );
        assert_eq!(v["hooks"]["PreToolUse"][0]["matcher"], "Bash");
        let with = |f: &Path| gated(&["claude".into(), "--settings".into(), f.display().to_string()]);
        assert!(with(&store.dir().join("claude-settings.json")));
        fs::write(dir.path().join("old.json"), r#"{"hooks":{"Stop":[]}}"#).unwrap();
        assert!(
            !with(&dir.path().join("old.json")) && !with(&dir.path().join("none.json")) && !gated(&["claude".into()])
        );
        // The binary is not there: the gate asks.
        let gate = v["hooks"]["PreToolUse"][0]["hooks"][0]["command"].as_str().unwrap();
        assert!(gate.starts_with(r#"'/opt/it'\''s/n8s' claude-gate || "#), "{gate}");
        let out = std::process::Command::new("sh").args(["-c", gate]).output().unwrap();
        let said: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(out.status.success() && said["hookSpecificOutput"]["permissionDecision"] == "ask");
        assert_eq!(v["hooks"]["PostToolUse"][0]["matcher"], "Edit|Write");
        // The relay's run for every tool, beside those two.
        for (event, i, sub) in [
            ("PreToolUse", 1, "claude-before"),
            ("PostToolUse", 1, "claude-after"),
            ("PostToolUseFailure", 0, "claude-after"),
        ] {
            let h = &v["hooks"][event][i];
            assert!(
                h.get("matcher").is_none() && h["hooks"][0]["command"].as_str().unwrap().ends_with(sub),
                "{event}"
            );
        }
        assert_eq!(
            v["hooks"]["PostToolUse"][0]["hooks"][0]["command"],
            r#"'/opt/it'\''s/n8s' edited"#
        );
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
        let due = due(&store).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].1, "a different subject entirely");
        assert!(!due[0].2);
        offer_budget(&store, n.id, "go on with it").unwrap();
        assert_eq!(waiting_ids(&store).unwrap(), [(n.id, true)]);
        // stay needs a pane; the file half is what the hook reads.
        fs::write(n.file(PASS), "").unwrap();
        fs::remove_file(n.file(SHIFT)).unwrap();
        assert!(!waiting(&store, n.id));
        assert!(n.file(PASS).is_file());
    }
}
