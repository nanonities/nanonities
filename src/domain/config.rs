//! Configuration in layers: global, project, nitty, command line.
//! A later layer overrides an earlier one, key by key.

use crate::domain::harness::Harness;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const DEFAULT_FOCUS_KEY: &str = "M-s";
/// Names the global layer's file in place of the default path; n8s sets it
/// in every pane, so the sidebar and the panes read the same file.
pub const CONFIG_ENV: &str = "N8S_CONFIG";

/// What `n8s` shows on the right when it starts, with `headless` on.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Start {
    /// Nothing, with a new prompt.
    #[default]
    Empty,
    /// What was there when it was left.
    Last,
}

/// One layer of configuration. Every key is optional.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    /// The agent CLI: `pi`, `claude`.
    pub harness: Option<Harness>,
    /// The model given to the harness; unset means the harness's own default.
    pub llm: Option<String>,
    /// The tmux key that moves between the sidebar and the main area,
    /// as tmux names it; `M-s` (Alt+s) when unset.
    pub focus_key: Option<String>,
    /// The keys of n8s's own panes (`keys.rs`), by what they do: `find =
    /// "M-f"`. Empty: no key, only the menu.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub keys: BTreeMap<String, String>,
    /// The same for those that work on a harness's own screen too.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub screen_keys: BTreeMap<String, String>,
    /// Drive the harness headless, with n8s's own input under the timeline
    /// (`headless.rs`); off when unset.
    pub headless: Option<bool>,
    /// `empty` or `last`: the right side when `n8s` starts; `empty` when
    /// unset. Only with `headless`.
    pub start: Option<Start>,
    /// claude's `--permission-mode`: what it allows before it asks. Unset,
    /// claude's own default holds.
    pub permission_mode: Option<String>,
    /// Lets chats offer to draft an issue about n8s (`feedback.rs`). Read
    /// from the user's own file only: `over` leaves it out, or a cloned
    /// project could turn it on.
    pub contributions: Option<bool>,
    /// The program to run per harness, when it is not the harness's default.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub commands: BTreeMap<String, String>,
    /// The subject cut. Unset keys keep the values in `ShiftCfg`.
    #[serde(default)]
    pub shift: ShiftCfg,
    /// The budget cut. Unset keys keep the values in `BudgetCfg`.
    #[serde(default)]
    pub budget: BudgetCfg,
    /// Ending idle harness processes. Unset keys keep the starting values.
    #[serde(default)]
    pub idle: IdleCfg,
    /// How long a finished chat stays in "Recent chats". Unset keys keep the
    /// starting values.
    #[serde(default)]
    pub finished: FinishedCfg,
    /// What a claude session starts without. Unset keys keep the values in
    /// `ClaudeCfg`.
    #[serde(default)]
    pub claude: ClaudeCfg,
    /// Where chats go on when their harness is at its usage limit; unset, on
    /// the other harness.
    #[serde(default)]
    pub fallback: FallbackCfg,
    /// Whether n8s asks to switch harness at a usage limit; it does when
    /// unset. "Never ask" sets it to false in the user's own file.
    pub switch_at_limit: Option<bool>,
}

/// The harness that takes over at another one's usage limit (`fallback.rs`),
/// and its model; without `llm`, that harness's own default.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FallbackCfg {
    pub harness: Option<Harness>,
    pub llm: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BadFallback {
    #[error("[fallback] names an llm but no harness")]
    NoHarness,
    #[error("[fallback] llm `{0}` runs only on claude")]
    ClaudeModel(String),
    #[error("[fallback] llm `{0}` does not run on codex, which takes OpenAI's models only")]
    NotCodex(String),
}

impl FallbackCfg {
    pub fn check(&self) -> Result<(), BadFallback> {
        match (self.harness, &self.llm) {
            (None, Some(_)) => Err(BadFallback::NoHarness),
            (Some(Harness::Pi | Harness::Codex), Some(l)) if is_claude_model(l) => {
                Err(BadFallback::ClaudeModel(l.clone()))
            }
            (Some(Harness::Codex), Some(l)) if codex_model(l).is_none() => Err(BadFallback::NotCodex(l.clone())),
            _ => Ok(()),
        }
    }

    /// The harness that goes on from one on `from`.
    pub fn target(&self, from: Harness) -> Harness {
        self.harness.filter(|h| *h != from).unwrap_or(from.other())
    }

    /// The layer that a chat starts with when it goes on from one on `from`:
    /// the one that takes over, with the model that this names for it.
    pub fn after(&self, from: Harness) -> Result<Layer, BadFallback> {
        self.check()?;
        let to = self.target(from);
        Ok(Layer {
            harness: Some(to),
            llm: self.llm.clone().filter(|_| self.harness == Some(to)),
            ..Layer::default()
        })
    }
}

/// What every claude session carries in its first request. Measured on claude
/// 2.1.358, of about 29.7k tokens: the claude.ai connectors take 2.2k, the
/// `Skill` tool with its list 7.2k, the scheduling tools 1.6k. A skill typed
/// as `/name` still loads.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClaudeCfg {
    /// Load the claude.ai connectors; off when unset. A project's own MCP
    /// servers load either way.
    pub connectors: Option<bool>,
    /// The tools a session does not get. A layer replaces the whole list;
    /// an empty one gives them all back.
    pub without: Option<Vec<String>>,
}

impl ClaudeCfg {
    pub const WITHOUT: [&str; 6] = [
        "Skill",
        "CronCreate",
        "CronDelete",
        "CronList",
        "ScheduleWakeup",
        "RemoteTrigger",
    ];
}

/// The context sizes, in tokens, where a nitty's row warns and where the next
/// line is cut with a handoff. Tokens and not percent: the cost goes with the
/// size of the context, and past 200k the window is taken as 1M, so a percent
/// would never be reached. Measured on 442 claude transcripts: a cut at 100k
/// saves about 44% of the context sent. A cut of 0 turns the cut off.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BudgetCfg {
    pub warn: Option<u64>,
    pub cut: Option<u64>,
    /// A line for a chat whose cache is cold and that holds as much is not
    /// sent at once: continuing is suggested first. 0: off.
    pub cold: Option<u64>,
    /// The relay (`relay.rs`): inside a turn, the handoff is asked for at
    /// `relay` tokens and every other tool refused at `stop`. 0: off.
    pub relay: Option<u64>,
    pub stop: Option<u64>,
}

impl BudgetCfg {
    pub const WARN: u64 = 70_000;
    pub const CUT: u64 = 100_000;
    /// A starting value.
    pub const COLD: u64 = 50_000;
    /// Replayed on 37 sessions: a lower relay costs more than it saves.
    pub const RELAY: u64 = 120_000;
    pub const STOP: u64 = 150_000;
}

/// When the harness process of an idle chat ends (`idle.rs`). An idle claude
/// holds about 75 MB (9 measured on 2026-12-23: 61 to 105 MB of PSS, up to
/// 9 MB more in swap). The rest are starting values: after an hour the
/// provider's cache has expired, and 12 idle claudes stay under 1 GB.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IdleCfg {
    /// Minutes idle, fractions allowed; 0 turns this off.
    pub after: Option<f64>,
    /// How many processes may live before the longest idle ends; 0: any.
    pub cap: Option<usize>,
    /// Over the cap, a chat used in the last `quiet` minutes still stays.
    pub quiet: Option<f64>,
}

impl IdleCfg {
    pub const AFTER: f64 = 60.0;
    pub const CAP: usize = 12;
    pub const QUIET: f64 = 5.0;
}

/// `[idle]` with its defaults applied, in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IdleLimits {
    pub after: f64,
    pub cap: usize,
    pub quiet: f64,
}

impl From<&IdleCfg> for IdleLimits {
    fn from(c: &IdleCfg) -> IdleLimits {
        IdleLimits {
            after: c.after.unwrap_or(IdleCfg::AFTER) * 60.0,
            cap: c.cap.unwrap_or(IdleCfg::CAP),
            quiet: c.quiet.unwrap_or(IdleCfg::QUIET) * 60.0,
        }
    }
}

/// When a chat whose turn ended, with a question or without, moves from "Recent
/// chats" to "Closed chats" (`finished.rs`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FinishedCfg {
    /// Minutes of the user's activity in other chats, fractions allowed; 0:
    /// only when `n8s` is started again.
    pub after: Option<f64>,
    /// Minutes after a key in which the user still counts as active.
    pub away: Option<f64>,
    /// Real hours since it was last on screen, those with n8s closed
    /// included, fractions allowed; 0: never by the clock alone.
    pub hours: Option<f64>,
}

impl FinishedCfg {
    pub const AFTER: f64 = 60.0;
    pub const AWAY: f64 = 5.0;
    /// A starting value.
    pub const HOURS: f64 = 8.0;
}

/// `[finished]` with its defaults applied, in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FinishedLimits {
    pub after: u64,
    pub away: u64,
    /// Of `hours`.
    pub real: u64,
}

impl From<&FinishedCfg> for FinishedLimits {
    fn from(c: &FinishedCfg) -> FinishedLimits {
        let secs = |minutes: f64| (minutes * 60.0).ceil() as u64;
        FinishedLimits {
            after: secs(c.after.unwrap_or(FinishedCfg::AFTER)),
            away: secs(c.away.unwrap_or(FinishedCfg::AWAY)),
            real: secs(c.hours.unwrap_or(FinishedCfg::HOURS) * 60.0),
        }
    }
}

/// The subject cut. The scores were measured on this project's own chats, 347
/// lines whose subject was marked by hand; the rest are starting values. What
/// they decide: `classify::leaves`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShiftCfg {
    pub min_words: Option<usize>,
    /// A line this similar to its conversation stays in it.
    pub same_above: Option<f32>,
    /// One that is less so leaves when another chat is more similar by this.
    pub other_margin: Option<f32>,
    /// A chat moves by itself when another place is more similar by this.
    pub regroup_margin: Option<f32>,
    /// One that is not even this similar leaves without another chat.
    pub unlike_below: Option<f32>,
    /// A chat this unlike its place, with no better one, moves to the top.
    pub regroup_top_below: Option<f32>,
    /// The same, once the context is over budget: the session is left
    /// anyway, so a wrong cut costs only the handoff.
    pub same_above_over_budget: Option<f32>,
    /// A new subject goes under a nitty of the tree only when it is
    /// at least this similar; else it opens at the top.
    pub place_above: Option<f32>,
    /// A new topic's nitty joins the nearest group of topics only when
    /// it is at least this similar to one of its nitties; else it opens a
    /// new group.
    pub join_above: Option<f32>,
    /// A line is split only between parts less similar than this, to each
    /// other and to what the session is about; 0 turns the split off.
    pub split_below: Option<f32>,
}

impl ShiftCfg {
    pub const MIN_WORDS: usize = 4;
    /// With `OTHER_MARGIN` and `UNLIKE_BELOW`: 2% of the lines of their own
    /// conversation leave it, and 28 or 29 of 63 new subjects are found.
    pub const SAME_ABOVE: f32 = 0.57;
    pub const OTHER_MARGIN: f32 = 0.08;
    /// 10 of the 160 chats judged in this project move, 9 of them rightly.
    pub const REGROUP_MARGIN: f32 = 0.10;
    /// Low, because a short follow-up is often unlike its chat: at 0.55, 51% of
    /// those of `tests/subjects` left wrongly. What stays is the agent's to
    /// move, with `n8s shift`.
    pub const UNLIKE_BELOW: f32 = 0.35;
    pub const REGROUP_TOP_BELOW: f32 = 0.35;
    pub const SAME_ABOVE_OVER_BUDGET: f32 = 0.58;
    /// 7% of the lines of other projects still find a parent.
    pub const PLACE_ABOVE: f32 = 0.71;
    /// 4% of the lines of other projects join a topic.
    pub const JOIN_ABOVE: f32 = 0.66;
    /// 2% of the neighbouring lines of one chat are under it, and 26% of the
    /// lines of two chats.
    pub const SPLIT_BELOW: f32 = 0.35;
    /// Starting values: a longer line is taken as a paste, and so is a
    /// line break after this many characters; more parts are one list.
    pub const SPLIT_MAX_WORDS: usize = 300;
    pub const SPLIT_WRAP: usize = 60;
    pub const SPLIT_MAX_PARTS: usize = 6;

    pub fn min_words(&self) -> usize {
        self.min_words.unwrap_or(Self::MIN_WORDS)
    }

    pub fn same_above(&self) -> f32 {
        self.same_above.unwrap_or(Self::SAME_ABOVE)
    }

    pub fn other_margin(&self) -> f32 {
        self.other_margin.unwrap_or(Self::OTHER_MARGIN)
    }

    pub fn regroup_margin(&self) -> f32 {
        self.regroup_margin.unwrap_or(Self::REGROUP_MARGIN)
    }

    pub fn unlike_below(&self) -> f32 {
        self.unlike_below.unwrap_or(Self::UNLIKE_BELOW)
    }

    pub fn regroup_top_below(&self) -> f32 {
        self.regroup_top_below.unwrap_or(Self::REGROUP_TOP_BELOW)
    }

    pub fn same_above_over_budget(&self) -> f32 {
        self.same_above_over_budget.unwrap_or(Self::SAME_ABOVE_OVER_BUDGET)
    }

    pub fn place_above(&self) -> f32 {
        self.place_above.unwrap_or(Self::PLACE_ABOVE)
    }

    pub fn join_above(&self) -> f32 {
        self.join_above.unwrap_or(Self::JOIN_ABOVE)
    }

    pub fn split_below(&self) -> f32 {
        self.split_below.unwrap_or(Self::SPLIT_BELOW)
    }
}

impl Layer {
    /// This layer with `top` laid over it.
    pub fn over(mut self, top: Layer) -> Layer {
        // codex shares no model with the others: the one set below for
        // another harness is not meant for it, nor its own for them.
        let codex = [self.harness, top.harness].contains(&Some(Harness::Codex));
        if top.harness.is_some() && top.harness != self.harness && codex {
            self.llm = None;
        }
        if top.harness.is_some() {
            self.harness = top.harness;
        }
        if top.llm.is_some() {
            self.llm = top.llm;
        }
        if top.focus_key.is_some() {
            self.focus_key = top.focus_key;
        }
        self.headless = top.headless.or(self.headless);
        self.start = top.start.or(self.start);
        self.permission_mode = top.permission_mode.or(self.permission_mode);
        self.keys.extend(top.keys);
        self.screen_keys.extend(top.screen_keys);
        self.commands.extend(top.commands);
        self.shift.min_words = top.shift.min_words.or(self.shift.min_words);
        self.shift.same_above = top.shift.same_above.or(self.shift.same_above);
        self.shift.other_margin = top.shift.other_margin.or(self.shift.other_margin);
        self.shift.regroup_margin = top.shift.regroup_margin.or(self.shift.regroup_margin);
        self.shift.unlike_below = top.shift.unlike_below.or(self.shift.unlike_below);
        self.shift.regroup_top_below = top.shift.regroup_top_below.or(self.shift.regroup_top_below);
        self.shift.same_above_over_budget = top.shift.same_above_over_budget.or(self.shift.same_above_over_budget);
        self.shift.place_above = top.shift.place_above.or(self.shift.place_above);
        self.shift.join_above = top.shift.join_above.or(self.shift.join_above);
        self.shift.split_below = top.shift.split_below.or(self.shift.split_below);
        self.budget.warn = top.budget.warn.or(self.budget.warn);
        self.budget.cut = top.budget.cut.or(self.budget.cut);
        self.budget.cold = top.budget.cold.or(self.budget.cold);
        self.budget.relay = top.budget.relay.or(self.budget.relay);
        self.budget.stop = top.budget.stop.or(self.budget.stop);
        self.idle.after = top.idle.after.or(self.idle.after);
        self.idle.cap = top.idle.cap.or(self.idle.cap);
        self.idle.quiet = top.idle.quiet.or(self.idle.quiet);
        self.finished.after = top.finished.after.or(self.finished.after);
        self.finished.away = top.finished.away.or(self.finished.away);
        self.finished.hours = top.finished.hours.or(self.finished.hours);
        self.claude.connectors = top.claude.connectors.or(self.claude.connectors);
        self.claude.without = top.claude.without.or(self.claude.without);
        self.fallback.harness = top.fallback.harness.or(self.fallback.harness);
        self.fallback.llm = top.fallback.llm.or(self.fallback.llm);
        self.switch_at_limit = top.switch_at_limit.or(self.switch_at_limit);
        self
    }
}

/// What a session is launched with, once every layer is applied.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub harness: Harness,
    pub llm: Option<String>,
    /// The program to run, if a layer names one for this harness.
    pub command: Option<String>,
    pub focus_key: String,
    pub headless: bool,
    pub start: Start,
    pub permission_mode: Option<String>,
    pub min_words: usize,
    pub same_above: f32,
    pub other_margin: f32,
    pub regroup_margin: f32,
    pub unlike_below: f32,
    pub regroup_top_below: f32,
    pub same_above_over_budget: f32,
    pub place_above: f32,
    pub join_above: f32,
    pub split_below: f32,
    /// Tokens of context: the row's warning, and the budget cut.
    pub budget_warn: u64,
    pub budget_cut: u64,
    /// The context from which a cold chat suggests to continue.
    pub budget_cold: u64,
    /// The same inside a turn: the handoff is asked for, then tools are refused.
    pub budget_relay: u64,
    pub budget_stop: u64,
    pub idle: IdleLimits,
    pub finished: FinishedLimits,
    pub connectors: bool,
    /// Tools a claude session does not get.
    pub without: Vec<String>,
}

/// Whether the claude CLI runs this model: `anthropic/...`, or a bare
/// Claude id or alias. Another provider's copy of a Claude model is not.
pub fn is_claude_model(llm: &str) -> bool {
    match llm.split_once('/') {
        Some((provider, _)) => provider == "anthropic",
        None => ["claude", "opus", "sonnet", "haiku", "fable"]
            .iter()
            .any(|p| llm.starts_with(p)),
    }
}

/// The id codex knows this model by: a bare one, or `openai/...`. None for
/// what it does not run.
pub fn codex_model(llm: &str) -> Option<&str> {
    let id = llm.strip_prefix("openai/").unwrap_or(llm);
    (!id.contains('/') && !is_claude_model(id)).then_some(id)
}

/// Settings for a session not started yet: a Claude model always runs on
/// the claude CLI. `cli` is the last layer; when it asks for another
/// harness without naming a model, the configured model of the other one is
/// left out and that harness uses its own default.
pub fn resolve_new(layers: impl IntoIterator<Item = Layer>, cli: Layer) -> Settings {
    let other_asked = cli.llm.is_none() && cli.harness.is_some_and(|h| h != Harness::Claude);
    let claude_asked = cli.llm.is_none() && cli.harness == Some(Harness::Claude);
    let configured = layers.into_iter().fold(Layer::default(), Layer::over);
    let on_claude = configured.harness == Some(Harness::Claude);
    let mut merged = configured.over(cli);
    if merged.llm.as_deref().is_some_and(is_claude_model) {
        if other_asked {
            merged.llm = None;
        } else {
            merged.harness = Some(Harness::Claude);
        }
    } else if claude_asked && !on_claude {
        merged.llm = None;
    }
    resolve([merged])
}

/// Merges the layers, first to last, and applies the defaults.
pub fn resolve(layers: impl IntoIterator<Item = Layer>) -> Settings {
    let merged = layers.into_iter().fold(Layer::default(), Layer::over);
    let harness = merged.harness.unwrap_or_default();
    let command = merged.commands.get(harness.name()).cloned();
    let focus_key = merged.focus_key.unwrap_or_else(|| DEFAULT_FOCUS_KEY.to_string());
    Settings {
        harness,
        llm: merged.llm,
        command,
        focus_key,
        headless: merged.headless.unwrap_or(false),
        start: merged.start.unwrap_or_default(),
        permission_mode: merged.permission_mode,
        min_words: merged.shift.min_words(),
        same_above: merged.shift.same_above(),
        other_margin: merged.shift.other_margin(),
        regroup_margin: merged.shift.regroup_margin(),
        unlike_below: merged.shift.unlike_below(),
        regroup_top_below: merged.shift.regroup_top_below(),
        same_above_over_budget: merged.shift.same_above_over_budget(),
        place_above: merged.shift.place_above(),
        join_above: merged.shift.join_above(),
        split_below: merged.shift.split_below(),
        budget_warn: merged.budget.warn.unwrap_or(BudgetCfg::WARN),
        budget_cut: merged.budget.cut.unwrap_or(BudgetCfg::CUT),
        budget_cold: merged.budget.cold.unwrap_or(BudgetCfg::COLD),
        budget_relay: merged.budget.relay.unwrap_or(BudgetCfg::RELAY),
        budget_stop: merged.budget.stop.unwrap_or(BudgetCfg::STOP),
        idle: (&merged.idle).into(),
        finished: (&merged.finished).into(),
        connectors: merged.claude.connectors.unwrap_or(false),
        without: merged
            .claude
            .without
            .unwrap_or_else(|| ClaudeCfg::WITHOUT.map(String::from).to_vec()),
    }
}

pub const AUTO: &str = "auto";

/// Written, not left out: it also wins over a global `auto`.
pub const OFF: &str = "default";

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(text: &str) -> Layer {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn the_fallback_is_the_other_harness_and_merged_by_key() {
        let of = |a: &str, b: &str, from| {
            let l = layer(a).over(layer(b)).fallback.after(from)?;
            Ok((l.harness.unwrap(), l.llm))
        };
        let (pi, claude) = (Harness::Pi, Harness::Claude);
        assert_eq!(of("", "", claude), Ok((pi, None)));
        assert_eq!(of("", "", pi), Ok((claude, None)));
        let two = ("[fallback]\nharness = 'pi'", "[fallback]\nllm = 'xai/grok-4.7'");
        assert_eq!(of(two.0, two.1, claude), Ok((pi, Some("xai/grok-4.7".into()))));
        assert_eq!(of(two.0, two.1, pi), Ok((claude, None)), "its model is pi's");
        let opus = "[fallback]\nharness = 'claude'\nllm = 'opus'";
        assert_eq!(of(opus, "", pi), Ok((claude, Some("opus".into()))));
        assert_eq!(of("[fallback]\nllm = 'x/y'", "", pi), Err(BadFallback::NoHarness));
        assert!(matches!(
            of("[fallback]\nharness = 'pi'\nllm = 'opus'", "", claude),
            Err(BadFallback::ClaudeModel(_))
        ));
        let codex = "[fallback]\nharness = 'codex'";
        assert_eq!(of(codex, "", claude), Ok((Harness::Codex, None)));
        assert_eq!(of(codex, "", pi), Ok((Harness::Codex, None)));
        assert_eq!(of(codex, "", Harness::Codex), Ok((claude, None)));
        assert_eq!(of("", "", Harness::Codex), Ok((claude, None)));
        assert!(matches!(
            of(codex, "[fallback]\nllm = 'opus'", pi),
            Err(BadFallback::ClaudeModel(_))
        ));
        assert!(matches!(
            of(codex, "[fallback]\nllm = 'xai/grok-4.7'", pi),
            Err(BadFallback::NotCodex(_))
        ));
    }

    #[test]
    fn the_harness_asked_for_does_not_get_the_model_of_the_other() {
        let on = |harness| Layer {
            harness: Some(harness),
            ..Layer::default()
        };
        let of = |config: &str, asked| resolve_new([layer(config)], on(asked)).llm;
        assert_eq!(of("harness = 'pi'\nllm = 'xai/grok-4.7'", Harness::Claude), None);
        assert_eq!(of("llm = 'xai/grok-4.7'", Harness::Claude), None);
        assert_eq!(of("harness = 'claude'\nllm = 'opus'", Harness::Pi), None);
        assert_eq!(
            of("harness = 'claude'\nllm = 'my-gateway'", Harness::Claude).as_deref(),
            Some("my-gateway")
        );
    }

    #[test]
    fn codex_shares_no_model_with_the_others() {
        let of = |below: &str, top: &str| {
            let s = resolve_new([layer(below)], layer(top));
            (s.harness, s.llm)
        };
        let codex = "harness = 'codex'";
        assert_eq!(of("llm = 'xai/grok-4.7'", codex), (Harness::Codex, None));
        assert_eq!(of("llm = 'anthropic/x'", codex), (Harness::Codex, None));
        let gpt = "harness = 'codex'\nllm = 'gpt-6'";
        assert_eq!(of(gpt, codex), (Harness::Codex, Some("gpt-6".into())));
        assert_eq!(of(gpt, "harness = 'pi'"), (Harness::Pi, None));
        assert_eq!(of(gpt, "harness = 'claude'"), (Harness::Claude, None));
        assert_eq!(of(gpt, "llm = 'opus'"), (Harness::Claude, Some("opus".into())));
        assert_eq!(codex_model("openai/gpt-6"), Some("gpt-6"));
        assert_eq!(codex_model("gpt-6"), Some("gpt-6"));
        assert_eq!(codex_model("xai/grok-4.7"), None);
        assert_eq!(codex_model("opus"), None);
    }

    #[test]
    fn the_hours_of_a_finished_chat_are_merged_and_in_seconds() {
        let of = |a: &str, b: &str| resolve([layer(a), layer(b)]).finished;
        let start = FinishedLimits {
            after: 3_600,
            away: 300,
            real: 8 * 3_600,
        };
        assert_eq!(of("", ""), start);
        let half = FinishedLimits { real: 1_800, ..start };
        assert_eq!(of("[finished]\nhours = 0.5", "[finished]\nafter = 60"), half);
        assert_eq!(of("[finished]\nhours = 3", "[finished]\nhours = 0").real, 0);
    }

    #[test]
    fn defaults_to_pi_and_the_harness_model() {
        let s = resolve([]);
        assert_eq!(s.harness, Harness::Pi);
        assert_eq!(s.llm, None);
        assert_eq!(s.command, None);
    }

    #[test]
    fn a_later_layer_overrides_key_by_key() {
        let global = layer("harness = \"claude\"\nllm = \"sonnet\"\n[commands]\nclaude = \"/opt/claude\"");
        let project = layer("llm = \"opus\"");
        let s = resolve([global, project]);
        assert_eq!(s.harness, Harness::Claude);
        assert_eq!(s.llm.as_deref(), Some("opus"));
        assert_eq!(s.command.as_deref(), Some("/opt/claude"));
    }

    #[test]
    fn a_command_applies_only_to_its_harness() {
        let s = resolve([layer("[commands]\nclaude = \"/opt/claude\"")]);
        assert_eq!(s.harness, Harness::Pi);
        assert_eq!(s.command, None);
    }

    #[test]
    fn a_claude_model_runs_on_the_claude_cli() {
        for llm in ["anthropic/claude-opus-5-5", "claude-sonnet-5-6", "opus", "sonnet"] {
            let config = layer(&format!(
                "harness = \"pi\"\nllm = \"{llm}\"\n[commands]\nclaude = \"/opt/claude\""
            ));
            let s = resolve_new([config], Layer::default());
            assert_eq!((s.harness, s.llm.as_deref()), (Harness::Claude, Some(llm)));
            assert_eq!(s.command.as_deref(), Some("/opt/claude"));
        }
        let s = resolve_new([], layer("harness = \"pi\"\nllm = \"opus\""));
        assert_eq!(s.harness, Harness::Claude);
        let s = resolve_new([layer("llm = \"xai/grok-4.7\"")], Layer::default());
        assert_eq!((s.harness, s.llm.as_deref()), (Harness::Pi, Some("xai/grok-4.7")));
    }

    #[test]
    fn asking_for_pi_leaves_out_the_configured_claude_model() {
        let s = resolve_new(
            [layer("harness = \"claude\"\nllm = \"anthropic/claude-opus-5-5\"")],
            layer("harness = \"pi\""),
        );
        assert_eq!((s.harness, s.llm), (Harness::Pi, None));
    }

    #[test]
    fn the_budget_has_defaults_and_layers() {
        let s = resolve([]);
        assert_eq!((s.budget_warn, s.budget_cut), (BudgetCfg::WARN, BudgetCfg::CUT));
        let s = resolve([
            layer("[budget]\nwarn = 40_000\ncut = 60_000"),
            layer("[budget]\ncut = 0"),
        ]);
        assert_eq!((s.budget_warn, s.budget_cut), (40_000, 0));
        assert_eq!(s.budget_cold, BudgetCfg::COLD);
        let s = resolve([layer("[budget]\ncold = 60_000"), layer("[budget]\ncold = 0")]);
        assert_eq!(s.budget_cold, 0);
        assert_eq!((s.budget_relay, s.budget_stop), (BudgetCfg::RELAY, BudgetCfg::STOP));
        let s = resolve([
            layer("[budget]\nrelay = 40_000\nstop = 50_000"),
            layer("[budget]\nstop = 0"),
        ]);
        assert_eq!((s.budget_relay, s.budget_stop), (40_000, 0));
    }

    #[test]
    fn the_scores_have_starting_values_and_layers() {
        assert_eq!(resolve([]).unlike_below, ShiftCfg::UNLIKE_BELOW);
        let s = resolve([
            layer("[shift]\nunlike_below = 0.3"),
            // A key of an older n8s changes nothing.
            layer("[shift]\nother_margin = 0.2\nwindow = 4"),
        ]);
        assert_eq!((s.unlike_below, s.other_margin), (0.3, 0.2));
    }

    #[test]
    fn over_budget_the_same_subject_has_its_own_score() {
        assert_eq!(resolve([]).same_above_over_budget, ShiftCfg::SAME_ABOVE_OVER_BUDGET);
        let s = resolve([
            layer("[shift]\nsame_above_over_budget = 0.6"),
            layer("[shift]\nsame_above = 0.3"),
        ]);
        assert_eq!((s.same_above_over_budget, s.same_above), (0.6, 0.3));
    }

    #[test]
    fn headless_is_off_until_asked_for() {
        assert!(!resolve([]).headless);
        assert!(resolve([layer("headless = true"), layer("llm = \"opus\"")]).headless);
        assert!(!resolve([layer("headless = true"), layer("headless = false")]).headless);
    }

    #[test]
    fn a_start_is_empty_unless_a_layer_says_last() {
        assert_eq!(resolve([]).start, Start::Empty);
        assert_eq!(
            resolve([layer("start = \"last\""), layer("headless = true")]).start,
            Start::Last
        );
        assert_eq!(
            resolve([layer("start = \"last\""), layer("start = \"empty\"")]).start,
            Start::Empty
        );
        assert!(toml::from_str::<Layer>("start = \"ask\"").is_err());
    }

    #[test]
    fn the_permission_mode_is_claudes_own_until_set() {
        assert_eq!(resolve([]).permission_mode, None);
        let s = resolve([layer("permission_mode = \"auto\""), layer("headless = true")]);
        assert_eq!(s.permission_mode.as_deref(), Some("auto"));
    }

    #[test]
    fn claude_starts_without_some_tools_until_a_layer_gives_them_back() {
        let s = resolve([]);
        assert!(!s.connectors);
        assert_eq!(s.without, ClaudeCfg::WITHOUT);
        let s = resolve([
            layer("[claude]\nconnectors = true"),
            layer("[claude]\nwithout = [\"Skill\"]"),
        ]);
        assert!(s.connectors);
        assert_eq!(s.without, ["Skill"]);
        assert!(resolve([layer("[claude]\nwithout = []")]).without.is_empty());
    }

    #[test]
    fn an_unknown_key_is_refused() {
        assert!(toml::from_str::<Layer>("harnes = \"pi\"").is_err());
    }

    #[test]
    fn a_missing_file_is_an_empty_layer() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Layer::load(&dir.path().join("none.toml")).unwrap(), Layer::default());
    }
}
