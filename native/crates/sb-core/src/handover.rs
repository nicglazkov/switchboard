//! Switching a chat to another model (#628). A model of the same provider keeps the chat as it is; another
//! provider's model gets the chat handed over: the transcript to read and a short note. This is what the panel at a
//! chat's top right lists, and what it sends.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::accounts::{Account, Agent, Runs, State, chat_runs};
use crate::actions::{ModelChoice, model_menu};
use crate::api::{ApiModel, ApiModels, lenient_f64, lenient_strings};
use crate::model::{Machine, Session};
use crate::{fmt, setup, talk};

/// What a computer's helper lists when it can hand a chat over.
pub const FEATURE: &str = "handover";
/// What a computer's helper and server list when they support choosing summary vs whole chat (#966).
pub const MOVE_WHOLE: &str = "move_whole";

/// The server's and the helper's word for: a chat can start under another one (#627).
pub const SUB_FEATURE: &str = "sub_chats";
/// A computer (and its server) that take a model for Antigravity, for OpenCode, and for GitHub Copilot.
pub const AGY_MODEL: &str = "agy_model";
pub const OPENCODE_MODEL: &str = "opencode_model";
pub const COPILOT_MODEL: &str = "copilot_model";
/// The most the server takes, in characters.
pub const SAY_MAX: usize = 18_000;
pub const NOTE_MAX: usize = 100_000;

/// POST /api/handover
#[derive(Debug, Clone, Default, PartialEq, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct HandoverRequest {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub same_only: bool,
    pub machine: String,
    pub sid: String,
    /// claude | codex | antigravity | opencode | copilot
    pub agent: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// For Antigravity, OpenCode and GitHub Copilot only where the computer takes one (`takes_model`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// How hard it thinks: one of the model's `efforts`. Left out, the agent picks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub say: String,
    /// The note as the person edited it. Left out, the server's own goes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// "idle": once the reply going on now has ended.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// The person said yes to the new agent working in this folder (after a need "trust").
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub trust: bool,
    /// "summary" or "whole". Left out, the server uses its default ("summary").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Only what would go over. Nothing starts.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub preview: bool,
}

/// One transfer choice ("Send a summary" or "Send the whole chat") returned by preview.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct MoveChoice {
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub line: String,
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub recommended: bool,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub tokens_guess: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub context_pct: Option<f64>,
    #[serde(default)]
    pub delivery: String,
    #[serde(default)]
    pub reason: Option<String>,
}

/// Uncommitted file counts returned by move preview when snapshot support is present (#179).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct WorkCounts {
    #[serde(default)]
    pub staged: usize,
    #[serde(default)]
    pub unstaged: usize,
    #[serde(default)]
    pub untracked: usize,
}

/// Uncommitted work transfer preview included in POST /api/continue preview (#179, #966).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct WorkPreview {
    #[serde(default)]
    pub supported: bool,
    #[serde(default)]
    pub can_carry: bool,
    #[serde(default)]
    pub dirty: bool,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub dst_folder: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub counts: WorkCounts,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub excluded_secrets: Vec<String>,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub ignored_files: Vec<String>,
    #[serde(default)]
    pub included_ignored: Vec<String>,
}

impl WorkPreview {
    /// Short summary of staged, changed, and new files to carry into a new worktree.
    pub fn counts_line(&self) -> String {
        let mut parts = Vec::new();
        if self.counts.staged > 0 {
            parts.push(format!("{} staged", self.counts.staged));
        }
        if self.counts.unstaged > 0 {
            parts.push(format!("{} changed", self.counts.unstaged));
        }
        if self.counts.untracked > 0 {
            parts.push(format!("{} new", self.counts.untracked));
        }
        if parts.is_empty() {
            "Clean branch; opens a matching worktree.".into()
        } else {
            format!("{}.", parts.join(", "))
        }
    }
}

/// What `preview` answers (for both /api/handover and /api/continue).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Preview {
    #[serde(default)]
    pub note: String,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub messages: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub tokens_guess: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub context_limit: Option<f64>,
    #[serde(default)]
    pub recommended: Option<String>,
    #[serde(default)]
    pub choices: Vec<MoveChoice>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub uncommitted: Option<f64>,
    #[serde(default)]
    pub native_file: bool,
    #[serde(default, deserialize_with = "crate::api::lenient_opt")]
    pub work: Option<WorkPreview>,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub carries: Vec<String>,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub lost: Vec<String>,
}

impl Preview {
    pub fn recommended_mode(&self) -> Option<&str> {
        self.recommended
            .as_deref()
            .filter(|rec| self.choices.iter().any(|c| c.available && c.mode == *rec))
            .or_else(|| self.choices.iter().find(|c| c.available && c.recommended).map(|c| c.mode.as_str()))
    }

    pub fn default_mode(&self) -> String {
        if let Some(mode) = self.recommended_mode() {
            return mode.to_owned();
        }
        if let Some(c) = self.choices.iter().find(|c| c.available) {
            return c.mode.clone();
        }
        "summary".to_string()
    }

    /// True if at least one choice is available to send (or if an older server sent no choices list).
    pub fn can_send(&self) -> bool {
        self.choices.is_empty() || self.choices.iter().any(|c| c.available)
    }

    /// "GPT-5.5 starts by reading the full transcript (84 messages, about 31k tokens) and this note." It never says
    /// the model remembers the chat.
    pub fn line(&self, model: &str) -> String {
        let n = self.messages.map(|n| n.max(0.) as u64).filter(|n| *n > 0);
        let messages = n.map(|n| if n == 1 { "1 message".to_string() } else { format!("{n} messages") });
        let tokens = self.tokens_guess.filter(|t| *t >= 1.).map(|t| {
            let n = if t >= 1000. { format!("{}k", (t / 1000.).round()) } else { t.round().to_string() };
            format!("about {n} tokens")
        });
        let size: Vec<String> = messages.into_iter().chain(tokens).collect();
        let size = if size.is_empty() { String::new() } else { format!(" ({})", size.join(", ")) };
        format!(
            "{model} starts with your note and next message. It can look up earlier messages in a saved chat file{size}."
        )
    }
}

/// What makes an agent usable on that computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fix {
    Install,
    Update,
    SignIn,
}

impl Fix {
    pub fn label(self) -> &'static str {
        match self {
            Fix::Install => "Install",
            Fix::Update => "Update",
            Fix::SignIn => "Sign in",
        }
    }
}

/// One provider in the panel.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub agent: Agent,
    /// The chat runs on this provider, on whichever account. Never when that isn't certain.
    pub own: bool,
    /// The chat runs on it and on this account now: its models keep the whole chat.
    pub same: bool,
    /// The account a chat would run on. None: that computer's own choice.
    pub account: Option<String>,
    /// The accounts signed in there, the default one first.
    pub accounts: Vec<Login>,
    /// Why nothing can run on it there. None: it can.
    pub why: Option<String>,
    pub fix: Option<Fix>,
    pub models: Vec<ModelChoice>,
    /// Its models are on their way. There are none until then.
    pub loading: bool,
    /// They couldn't be read, so nobody knows what it has.
    pub failed: bool,
    /// Why there is only "Default" to pick.
    pub note: Option<String>,
}

impl Group {
    pub fn login(&self) -> Option<&Login> {
        self.accounts.iter().find(|a| Some(&a.id) == self.account.as_ref())
    }

    /// The model the chat's next message goes to: the one picked for it, else the one it runs on.
    pub fn next(&self, s: &Session) -> Option<&ModelChoice> {
        let picked = s.flags.model.as_deref().and_then(|id| self.models.iter().find(|m| m.id == id));
        let running = self.models.iter().find(|m| is_running(m, &s.model));
        if self.agent.is_acp() {
            // A pending choice can disappear from the list after an account change.
            if s.flags.model.as_deref().is_some_and(|id| !id.is_empty()) { picked } else { running }
        } else if known(&s.model) {
            // A provider alias and a pinned version can have the same display
            // name. Prefer the exact selection only if the running name agrees.
            picked.filter(|m| is_running(m, &s.model)).or(running)
        } else {
            picked
        }
    }

    /// The chat goes on with `m` if nothing is changed. Antigravity and OpenCode take another model at the chat's
    /// next message, so until then that is the one picked, not the one it ran on.
    pub fn is_on(&self, m: &ModelChoice, s: &Session) -> bool {
        self.same && self.next(s).is_some_and(|n| n.id == m.id)
    }
}

/// An account a chat could run on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    pub id: String,
    pub name: String,
    /// "Plan used up, back Fri 2pm", while it is.
    pub spent: Option<String>,
}

/// The agent a chat runs on, as the panel groups them. `Silk` stands for any other API: `name_of` says which.
pub fn agent_of(s: &Session, accts: &[Account]) -> Agent {
    if s.is_codex() {
        Agent::Codex
    } else if let Some(a) = s.acp() {
        a
    } else if accts.iter().any(|a| a.metered && s.account.as_deref() == Some(a.id.as_str())) {
        Agent::Silk
    } else {
        Agent::Claude
    }
}

/// Whether it's certain what the chat runs on: a provider this app knows, on an account the computer still has.
pub fn is_known(m: &Machine, s: &Session) -> bool {
    let account = s.account.as_deref().map(str::trim).filter(|a| !a.is_empty()).unwrap_or("default");
    !matches!(chat_runs(s.agent.as_deref(), Some(account), &m.accounts), Runs::Unknown(_))
        && (account == "default"
            // (such a chat is listed under its agent's name, which is no account of the computer's)
            || s.acp().is_some_and(|a| a.key() == account)
            || m.accounts.iter().any(|a| a.id == account))
}

/// How the panel names a provider.
pub fn provider(agent: Agent) -> &'static str {
    match agent {
        Agent::Claude => "Claude",
        Agent::Codex => "Codex",
        a => a.name(),
    }
}

/// How the panel names what this chat runs on. An API of the person's own has no name but its account's.
/// `runs`: what `chat_runs` says for it.
pub fn name_of(s: &Session, runs: &Runs, accts: &[Account]) -> String {
    match runs {
        Runs::Agent(a) => provider(*a).to_string(),
        Runs::OwnApi => {
            let own = accts.iter().find(|a| s.account.as_ref() == Some(&a.id));
            own.map_or(runs.name(), |a| &a.name).to_string()
        }
        Runs::Unknown(_) => runs.name().to_string(),
    }
}

/// What the button and the panel call the chat's model. Until it's known there's only the provider.
pub fn model_name(s: &Session, runs: &Runs, accts: &[Account]) -> String {
    if known(&s.model) {
        s.model.clone()
    } else if let Some(id) = s.flags.model.as_deref().filter(|id| !id.trim().is_empty()) {
        id_name(agent_of(s, accts), id)
    } else {
        name_of(s, runs, accts)
    }
}

/// Whether the board's name for a model names one.
fn known(running: &str) -> bool {
    !running.trim().is_empty() && running != fmt::model("")
}

/// Whether `m` is the model the chat runs on. `running` is the board's name for it ("Opus 5.5").
pub fn is_running(m: &ModelChoice, running: &str) -> bool {
    let same = |v: &str| !v.is_empty() && v.eq_ignore_ascii_case(running);
    known(running) && !m.id.is_empty() && (same(&m.name) || same(&fmt::model(&m.version)) || same(&fmt::model(&m.id)))
}

/// Every provider this chat could go on with, by name (no favorites). One that is switched off, or that the
/// computer's helper is too old for, isn't there at all. One that needs an install or a sign-in says so.
pub fn groups(
    m: &Machine,
    s: &Session,
    accts: &[Account],
    lists: &Lists,
    picked: &HashMap<Agent, String>,
    at: f64,
) -> Vec<Group> {
    list_groups(m, s, accts, lists, picked, at, false)
}

/// The same for a sub-chat of it: on this chat's account, and with another provider on that one's default account,
/// also when its plan is used up.
pub fn sub_groups(
    m: &Machine,
    s: &Session,
    accts: &[Account],
    lists: &Lists,
    picked: &HashMap<Agent, String>,
    at: f64,
) -> Vec<Group> {
    list_groups(m, s, accts, lists, picked, at, true)
}

/// Whether a sub-chat can start under a chat on this computer: the server and the computer's helper have to know how.
pub fn takes_subs(server: &[String], m: &Machine) -> bool {
    let has = |l: &[String]| l.iter().any(|f| f == SUB_FEATURE);
    has(server) && has(&m.features)
}

fn list_groups(
    m: &Machine,
    s: &Session,
    accts: &[Account],
    lists: &Lists,
    picked: &HashMap<Agent, String>,
    at: f64,
    sub: bool,
) -> Vec<Group> {
    let now = agent_of(s, accts);
    let known = is_known(m, s);
    let mine = s.account.as_deref().unwrap_or("default");
    let mut out = Vec::new();
    for agent in [Agent::Antigravity, Agent::Claude, Agent::Codex, Agent::Copilot, Agent::OpenCode, Agent::Silk] {
        let own = known && agent == now;
        if !own && m.agent_features.get(agent.key()).is_some_and(|row| !row.iter().any(|v| v == "start")) {
            continue;
        }
        let state = match agent {
            Agent::Antigravity | Agent::OpenCode | Agent::Copilot => acp(m, agent),
            Agent::Codex => codex(m, accts),
            Agent::Claude => claude(m, accts),
            _ => None, // (Silk Compute only for a chat that is on it)
        };
        let (why, fix) = match state {
            // the chat runs there, so its own agent works, whatever the last look said
            _ if own => (None, None),
            Some(v) => v,
            None => continue,
        };
        let accounts: Vec<Login> = if agent.is_acp() {
            Vec::new() // (it names no account)
        } else {
            there(m, accts, agent).into_iter().filter(|(_, s)| s.ok()).map(|(a, _)| login(a, at)).collect()
        };
        let has = |id: &str| accounts.iter().find(|a| a.id == id);
        // the one picked here, else the chat's own, else one with something left of its plan
        let account = (picked.get(&agent).and_then(|id| has(id)))
            .or_else(|| has(mine).filter(|_| own))
            .or_else(|| accounts.iter().find(|a| a.spent.is_none() && !own && !sub))
            .or_else(|| accounts.first().filter(|_| !own))
            .map(|a| a.id.clone())
            // From a chat paid per use, or on an account that's gone, Claude is always said by name: left out, the
            // server would stay on that account.
            .or_else(|| (agent == Agent::Claude && (now == Agent::Silk || !known)).then(|| "default".to_string()));
        let same = own && account.as_deref().is_none_or(|a| a == mine);
        let list = if takes_model(m, agent) { lists.get(&list_key(agent, account.as_deref())) } else { Some(&None) };
        let loading = why.is_none() && list.is_none() && agent != Agent::Silk;
        let failed = why.is_none() && matches!(list, Some(None)) && takes_model(m, agent) && agent != Agent::Silk;
        let note = match (failed, why.is_none() && !takes_model(m, agent)) {
            (true, _) => Some(unread(agent)),
            (_, true) => Some(no_pick(m, agent)),
            _ => None,
        };
        let list = list.and_then(|l| l.as_ref());
        let models = if why.is_some() || loading { Vec::new() } else { models(agent, s, m, list) };
        out.push(Group { agent, own, same, account, accounts, why, fix, loading, failed, note, models });
    }
    out
}

/// What the agents list, by `list_key`. Not there: on its way. None: it failed.
pub type Lists = HashMap<(Agent, String), Option<ApiModels>>;

/// Whose list a group shows. Each Codex account has its own, the others have one for all.
pub fn list_key(agent: Agent, account: Option<&str>) -> (Agent, String) {
    (agent, account.filter(|_| agent == Agent::Codex).unwrap_or_default().to_string())
}

/// Whether a list is really this agent's. A server that doesn't know the account or the agent answers with Claude's.
pub fn is_of(l: &ApiModels, agent: Agent) -> bool {
    match (agent, l.agent.as_deref()) {
        (Agent::Claude, None) => true,
        (_, a) => a == Some(agent.key()),
    }
}

fn login(a: &Account, at: f64) -> Login {
    let spent = a.limit(at).map(|w| match w.reset.filter(|r| *r > at) {
        Some(r) => format!("Usage limit reached. Resets {}.", fmt::when_exact(r, at)),
        None => "Usage limit reached. Reset time unknown.".into(),
    });
    Login { id: a.id.clone(), name: a.name.clone(), spent }
}

/// Why no chat can be handed over on this computer. None: one can.
pub fn too_old(m: &Machine) -> Option<String> {
    (!m.features.iter().any(|f| f == FEATURE)).then(|| format!("Update Switchboard on {} to switch agents.", m.label))
}

/// Whether a chat of `agent` on `m` can be given a model. One over ACP only where the computer says so.
pub fn takes_model(m: &Machine, agent: Agent) -> bool {
    if let Some(row) = m.agent_features.get(agent.key()) {
        return row.iter().any(|v| v == "relaunch");
    }
    let need = match agent {
        Agent::Antigravity => AGY_MODEL,
        Agent::OpenCode => OPENCODE_MODEL,
        Agent::Copilot => COPILOT_MODEL,
        _ => return true,
    };
    m.features.iter().any(|f| f == need)
}

/// Said where no model can be picked for a chat of `agent` on `m`: why, and what helps.
pub fn no_pick(m: &Machine, agent: Agent) -> String {
    let name = provider(agent);
    if m.os.as_deref() == Some("windows") && agent != Agent::Antigravity {
        return format!("On Windows, {name} uses its default model. You can't choose a different model here yet.");
    }
    let note = m.acp(agent).and_then(|a| a.models_note.clone());
    note.unwrap_or_else(|| {
        format!(
            "Switchboard hasn't received the model list for {name} on {0}. You can use the default model. To get the list, choose Check again in Settings > Computers or update Switchboard there.",
            m.label
        )
    })
}

/// Said where the list didn't come.
pub fn unread(agent: Agent) -> String {
    format!("Couldn't load models for {}. Use the default model or choose Reload models.", provider(agent))
}

/// Why it can't be used there, and what helps.
type Usable = (Option<String>, Option<Fix>);

fn acp(m: &Machine, agent: Agent) -> Option<Usable> {
    let a = m.acp(agent)?;
    let fix = a.fix().map(|(run, _, _)| match run {
        talk::AgyRun::SignIn => Fix::SignIn,
        talk::AgyRun::Install => Fix::Install,
        talk::AgyRun::Update => Fix::Update,
    });
    let why = a.why_not(agent, &m.label);
    let fix = fix.filter(|_| why.is_some());
    Some((why, fix))
}

/// The accounts of `agent` on `m`, the default one first, with how each is there.
fn there<'a>(m: &Machine, accts: &'a [Account], agent: Agent) -> Vec<(&'a Account, &'a State)> {
    let on = |a: &'a Account| a.machines.iter().find(|x| x.machine == m.name).map(|x| (a, &x.state));
    let mut v: Vec<_> = accts.iter().filter(|a| a.agent == agent && !a.metered).filter_map(on).collect();
    v.sort_by_key(|(a, _)| !a.default);
    v
}

fn codex(m: &Machine, accts: &[Account]) -> Option<Usable> {
    if !m.features.iter().any(|f| f == "codex") {
        return None;
    }
    if m.needs_windows_codex_update() {
        return Some((Some("Update Switchboard on that Windows computer to run Codex chats.".into()), None));
    }
    let all = there(m, accts, Agent::Codex);
    if all.iter().any(|(_, s)| s.ok()) {
        return Some((None, None));
    }
    let setup = m.agent_setup.as_ref().and_then(|s| s.get(Agent::Codex.key()));
    if let Some(s) = setup.filter(|s| s.slow()) {
        return Some((Some(format!("Codex on {}: {}", m.label, s.line())), None));
    }
    let missing = setup.and_then(|c| c.action());
    let installs = matches!(missing, Some((setup::Op::Install, _)));
    if installs || all.iter().any(|(_, s)| **s == State::NotInstalled) {
        let fix = installs.then_some(Fix::Install);
        return Some((Some(format!("Install Codex on {} to use it here.", m.label)), fix));
    }
    Some((Some(format!("Sign in to Codex on {} to use this account.", m.label)), Some(Fix::SignIn)))
}

fn claude(m: &Machine, accts: &[Account]) -> Option<Usable> {
    let all = there(m, accts, Agent::Claude);
    // (nothing said about it: the computer's own login)
    if all.is_empty() || all.iter().any(|(_, s)| s.ok()) {
        return Some((None, None));
    }
    Some((Some(format!("Sign in to Claude Code on {} to use this account.", m.label)), Some(Fix::SignIn)))
}

/// What a model without a name of its own is called. OpenCode's keep the whole id: "opencode/claude-sonnet-5" and
/// "anthropic/claude-sonnet-5" are paid for differently.
pub fn id_name(agent: Agent, id: &str) -> String {
    if agent == Agent::OpenCode { id.to_string() } else { fmt::model(id) }
}

/// The models of a list as it has them, for an agent other than Claude. None when it's another agent's list.
pub fn listed(agent: Agent, l: &ApiModels) -> Vec<ModelChoice> {
    let plain = |v: &ApiModel| ModelChoice {
        id: v.id.clone(),
        name: if v.label.is_empty() || v.label == v.id { id_name(agent, &v.id) } else { v.label.clone() },
        desc: v.description.clone(),
        version: v.version.clone(),
        more: false,
        about: v.about.clone(),
        efforts: if matches!(agent, Agent::Antigravity | Agent::Codex) { v.efforts.clone() } else { Vec::new() },
    };
    if is_of(l, agent) { l.models.iter().filter(|v| !v.id.is_empty()).map(plain).collect() } else { Vec::new() }
}

/// An agent's models for the panel. With no list there is one: whatever the agent itself starts with.
fn models(agent: Agent, s: &Session, machine: &Machine, list: Option<&ApiModels>) -> Vec<ModelChoice> {
    let list = list.filter(|l| is_of(l, agent));
    let rows: Vec<ModelChoice> = match agent {
        // (without a list the menu has built-in names, which may be wrong)
        Agent::Claude if list.is_some_and(|l| !l.models.is_empty()) => {
            let catalog = list.unwrap();
            model_menu(list)
                .into_iter()
                .filter(|c| !c.id.is_empty())
                .map(|mut choice| {
                    if let Some(row) = catalog.models.iter().chain(&catalog.more).find(|r| r.id == choice.id) {
                        choice.efforts = row.efforts.clone();
                    }
                    choice
                })
                .collect()
        }
        Agent::Silk => machine
            .accounts
            .iter()
            .filter(|a| s.account.as_deref() == Some(a.id.as_str()))
            .flat_map(|a| &a.models)
            .map(|m| ModelChoice {
                id: m.id.clone(),
                name: m.label.clone().unwrap_or_else(|| m.id.clone()),
                ..Default::default()
            })
            .collect(),
        Agent::Codex | Agent::Antigravity | Agent::OpenCode | Agent::Copilot => {
            list.map(|l| listed(agent, l)).unwrap_or_default()
        }
        _ => Vec::new(),
    };
    if rows.is_empty() { vec![ModelChoice { name: "Default".into(), ..Default::default() }] } else { rows }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn studio(extra: serde_json::Value) -> crate::model::Snapshot {
        let mut m = serde_json::json!({"name": "studio", "label": "Studio", "online": true, "features": ["codex"],
            "sessions": [{"sid": "a1", "title": "Fix the search", "model": "claude-opus-5-5", "status": "idle"},
                         {"sid": "b1", "title": "Tidy", "agent": "codex", "model": "gpt-5.5", "status": "idle"}]});
        m.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let raw = serde_json::json!({"machines": [m]});
        crate::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.)
    }

    fn on(s: &crate::model::Snapshot, sid: &str) -> Vec<Group> {
        let m = s.machine("studio").unwrap();
        let chat = m.sessions.iter().find(|x| x.sid == sid).unwrap();
        let src = crate::accounts::Sources { machines: &s.machines, listed: None, plan: &s.plan, default_usage: None };
        groups(m, chat, &crate::accounts::build(&src, 1791782400.), &HashMap::new(), &HashMap::new(), 1791782400.)
    }

    #[test]
    fn switch_respects_explicit_controls_over_machine_flags() {
        let s = studio(serde_json::json!({"antigravity": {"state": "ok", "signed_in": true},
            "agent_features": {"antigravity": [], "claude": ["start"]}}));
        assert!(!on(&s, "a1").iter().any(|g| g.agent == Agent::Antigravity));
        assert!(!takes_model(s.machine("studio").unwrap(), Agent::Claude));
    }

    #[test]
    fn providers_come_by_name_and_only_the_chats_own_keeps_the_chat() {
        let s = studio(serde_json::json!({"antigravity": {"state": "ok", "signed_in": true},
            "accounts": [{"id": "codex", "name": "Codex", "agent": "codex", "signed_in": true, "default": true}]}));
        let g = on(&s, "a1");
        let names: Vec<_> = g.iter().map(|g| (provider(g.agent), g.same)).collect();
        assert_eq!(names, [("Antigravity", false), ("Claude", true), ("Codex", false)]);
        assert!(g.iter().all(|g| g.why.is_none()), "{g:?}");
        assert_eq!(g[0].models[0].name, "Default", "takes no model: what the agent starts with");
        assert_eq!(g[2].account.as_deref(), Some("codex"));
        let g = on(&s, "b1");
        assert!(g.iter().find(|g| g.agent == Agent::Codex).unwrap().same);
    }

    #[test]
    fn codex_on_windows_says_why_and_offers_nothing() {
        for setup in [
            serde_json::json!({"codex": {"action": "install", "command": "get codex"}}),
            serde_json::json!({"codex": {"version": "0.180.0", "action": "update", "command": "codex update"}}),
        ] {
            let s = studio(serde_json::json!({"os": "windows", "agent_setup": setup}));
            let g = on(&s, "a1").into_iter().find(|g| g.agent == Agent::Codex).unwrap();
            assert!(g.fix.is_none() && g.models.is_empty() && g.why.is_some_and(|w| w.contains("Windows")));
        }
    }

    #[test]
    fn unseen_codex_is_not_called_missing_in_handover() {
        let s = studio(serde_json::json!({"agent_setup": {"codex": {
            "state": "unknown", "why": "Can't tell whether Codex is on this computer. Check again.",
            "version": null, "action": "install", "command": "get codex"}}}));
        let g = on(&s, "a1").into_iter().find(|g| g.agent == Agent::Codex).unwrap();
        assert!(g.fix.is_none(), "{g:?}");
        let machine = &s.machines[0];
        assert!(matches!(crate::setup::codex_there(machine, None),
            crate::setup::CodexThere::No(why, None) if why.contains("Can't tell")));
        assert!(g.why.as_deref().is_some_and(|w| w.contains("Can't tell") && !w.contains("Install")), "{g:?}");
    }

    #[test]
    fn a_chat_is_kept_whole_only_when_its_provider_and_account_are_known() {
        let row = |id: &str, agent: &str| serde_json::json!({"id": id, "name": id, "agent": agent, "signed_in": true});
        let chat = |sid: &str, agent: &str, account: &str| serde_json::json!({"sid": sid, "title": sid, "agent": agent, "account": account, "status": "idle"});
        let s = studio(serde_json::json!({"accounts": [row("work", "claude"), row("codex", "codex")], "sessions": [
            {"sid": "plain", "title": "plain", "status": "idle"},
            chat("work", "claude", "work"), chat("codex", "codex", "codex"), chat("gone", "claude", "gone"),
            chat("codex-gone", "codex", "codex-9"), chat("new", "newagent", "default"),
            // (as their computers list them)
            chat("agy", "antigravity", "antigravity"), chat("oc", "opencode", "opencode")],
            "antigravity": {"state": "ok"}, "opencode": {"state": "ok"}}));
        let kept = |sid: &str| on(&s, sid).into_iter().filter(|g| g.same).map(|g| g.agent).collect::<Vec<_>>();
        assert_eq!(kept("plain"), [Agent::Claude]);
        assert_eq!(kept("work"), [Agent::Claude]);
        assert_eq!(kept("codex"), [Agent::Codex]);
        assert_eq!((kept("agy"), kept("oc")), (vec![Agent::Antigravity], vec![Agent::OpenCode]));
        for sid in ["gone", "codex-gone", "new"] {
            assert_eq!(kept(sid), [], "{sid}");
            for g in on(&s, sid).into_iter().filter(|g| !Agent::ACP.contains(&g.agent)) {
                assert!(!g.own && g.account.as_deref().is_some_and(|a| a != "gone" && a != "codex-9"), "{sid}: {g:?}");
            }
        }
    }

    #[test]
    fn a_chat_is_named_after_what_it_runs_on() {
        let api = |id: &str, name: &str, preset: &str| {
            serde_json::json!({"id": id, "name": name, "agent": "claude", "signed_in": true, "metered": true,
                "endpoint": {"preset": preset}})
        };
        let s = studio(serde_json::json!({"accounts": [api("own", "Lab", "custom"), api("silk", "Work", "silk")],
            "sessions": [
                {"sid": "agy", "title": "A", "agent": "antigravity", "status": "idle"},
                {"sid": "own", "title": "B", "account": "own", "status": "idle"},
                {"sid": "house", "title": "C", "account": "own", "model": "house-1", "status": "idle"},
                {"sid": "gone", "title": "F", "account": "gone", "status": "idle"},
                {"sid": "new", "title": "G", "agent": "newagent", "status": "idle"},
                {"sid": "silk", "title": "D", "account": "silk", "status": "idle"},
                {"sid": "claude", "title": "E", "model": "<synthetic>", "status": "idle"}]}));
        let src = crate::accounts::Sources { machines: &s.machines, listed: None, plan: &s.plan, default_usage: None };
        let accts = crate::accounts::build(&src, 1791782400.);
        let said = |sid: &str| {
            let chat = s.session(&format!("studio:{sid}")).unwrap();
            let rows = &s.machine("studio").unwrap().accounts;
            let runs = crate::accounts::chat_runs(chat.agent.as_deref(), chat.account.as_deref(), rows);
            (name_of(chat, &runs, &accts), model_name(chat, &runs, &accts))
        };
        let both = |n: &str| (n.to_string(), n.to_string());
        assert_eq!(said("agy"), both("Antigravity"), "never Unknown");
        assert_eq!(said("own"), both("Lab"), "an API of one's own by its account");
        assert_eq!(said("house"), ("Lab".into(), "house-1".into()));
        assert_eq!(said("silk"), both("Silk Compute"));
        assert_eq!(said("claude"), both("Claude"));
        assert_eq!(said("gone"), both("Unknown provider"), "its account was removed");
        assert_eq!(said("new"), both("newagent"), "from a newer server");
    }

    #[test]
    fn a_sub_chat_needs_a_server_and_a_helper_that_know_it() {
        let all = ["sub_chats".to_string()];
        let (old, new) = (studio(serde_json::json!({})), studio(serde_json::json!({"features": ["sub_chats"]})));
        let m = |s: &crate::model::Snapshot| s.machine("studio").unwrap().clone();
        assert!(takes_subs(&all, &m(&new)));
        assert!(!takes_subs(&[], &m(&new)) && !takes_subs(&all, &m(&old)));
        let raw: crate::api::ApiSessions =
            serde_json::from_str(r#"{"machines": [], "features": ["sub_chats"]}"#).unwrap();
        assert_eq!(crate::model::normalize(&raw, 0.).features, all);
    }

    #[test]
    fn what_cannot_run_there_says_what_to_do_or_is_not_there() {
        let s = studio(serde_json::json!({"features": [], "antigravity": {"state": "signed_out", "signed_in": false}}));
        let g = on(&s, "a1");
        assert_eq!(g.iter().map(|g| g.agent).collect::<Vec<_>>(), [Agent::Antigravity, Agent::Claude]);
        assert_eq!((g[0].fix, g[0].models.len()), (Some(Fix::SignIn), 0));
        assert_eq!(g[0].why.as_deref(), Some("Sign in to Antigravity on Studio."));
        let s = studio(serde_json::json!({
            "accounts": [{"id": "codex", "name": "Codex", "agent": "codex", "signed_in": false}]}));
        let g = on(&s, "a1");
        assert_eq!(g[1].fix, Some(Fix::SignIn), "{g:?}");
    }

    #[test]
    fn an_account_with_plan_left_comes_first_and_another_one_starts_a_new_chat() {
        let s = studio(serde_json::json!({}));
        let at = 1791782400.;
        let mk = |id: &str, agent, default, pct| {
            let mut a = crate::accounts::unlisted(id);
            (a.agent, a.default, a.state) = (agent, default, State::SignedIn);
            a.machines = vec![crate::accounts::OnMachine {
                machine: "studio".into(),
                label: "Studio".into(),
                state: State::SignedIn,
                folders: vec![],
            }];
            a.windows = vec![crate::accounts::Win {
                kind: crate::accounts::WinKind::Week,
                pct: Some(pct),
                reset: Some(at + 7200.),
                absent: false,
                pace: None,
                sub: None,
                group: None,
            }];
            a
        };
        let accts = [
            mk("default", Agent::Claude, true, 100.),
            mk("work", Agent::Claude, false, 20.),
            mk("codex", Agent::Codex, true, 100.),
            mk("codex-2", Agent::Codex, false, 5.),
        ];
        let on = |picked: &[(Agent, &str)]| {
            let picked = picked.iter().map(|(a, id)| (*a, id.to_string())).collect();
            groups(s.machine("studio").unwrap(), s.session("studio:a1").unwrap(), &accts, &HashMap::new(), &picked, at)
        };
        let g = on(&[]);
        assert_eq!((g[0].same, g[0].account.as_deref()), (true, Some("default")), "its own, even used up");
        assert!(g[0].login().unwrap().spent.as_deref().unwrap().starts_with("Usage limit reached. Resets "));
        assert_eq!((g[1].account.as_deref(), g[1].login().unwrap().spent.as_deref()), (Some("codex-2"), None));
        let g = on(&[(Agent::Claude, "work"), (Agent::Codex, "codex")]);
        assert_eq!((g[0].same, g[0].account.as_deref()), (false, Some("work")), "another account reads the transcript");
        // a sub-chat: on this chat's account, or the other provider's default one, used up or not
        let subs = |picked: &HashMap<Agent, String>| {
            let (m, chat) = (s.machine("studio").unwrap(), s.session("studio:a1").unwrap());
            let g = sub_groups(m, chat, &accts, &HashMap::new(), picked, at);
            g.iter().map(|g| g.account.clone().unwrap()).collect::<Vec<_>>()
        };
        assert_eq!(subs(&HashMap::new()), ["default", "codex"]);
        assert_eq!(subs(&HashMap::from([(Agent::Codex, "codex-2".to_string())])), ["default", "codex-2"]);
        assert_eq!(g[1].account.as_deref(), Some("codex"), "the pick counts, even used up");
    }

    fn list(v: serde_json::Value) -> ApiModels {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn a_provider_shows_only_its_own_models() {
        let acct = |id: &str| serde_json::json!({"id": id, "name": id, "agent": "codex", "signed_in": true});
        let s = studio(serde_json::json!({"accounts": [acct("codex"), acct("codex-2")]}));
        let src = crate::accounts::Sources { machines: &s.machines, listed: None, plan: &s.plan, default_usage: None };
        let accts = crate::accounts::build(&src, 1791782400.);
        let codex = |lists: &Lists, on: &str| {
            let picked = HashMap::from([(Agent::Codex, on.to_string())]);
            let (m, chat) = (s.machine("studio").unwrap(), s.session("studio:a1").unwrap());
            let g = groups(m, chat, &accts, lists, &picked, 1791782400.);
            let g = g.into_iter().find(|g| g.agent == Agent::Codex).unwrap();
            (g.loading, g.models.into_iter().map(|m| m.id).collect::<Vec<_>>())
        };
        let one = |id: &str| list(serde_json::json!({"models": [{"id": id}], "agent": "codex"}));
        let claude = list(serde_json::json!({"models": [{"id": "opus"}, {"id": "haiku"}]}));
        let key = |id: &str| list_key(Agent::Codex, Some(id));
        let ids = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // two accounts, two lists; the other one's never stands in while its own is on the way
        let mut lists = HashMap::from([(key("codex"), Some(one("gpt-6.3-astra")))]);
        lists.insert(list_key(Agent::Claude, None), Some(claude.clone()));
        assert_eq!(codex(&lists, "codex"), (false, ids(&["gpt-6.3-astra"])));
        assert_eq!(codex(&lists, "codex-2"), (true, vec![]), "late");
        lists.insert(key("codex-2"), Some(one("gpt-6-luna")));
        assert_eq!(codex(&lists, "codex-2"), (false, ids(&["gpt-6-luna"])));
        // failed, empty, and Claude's list under a Codex account: only its own default
        for bad in [None, Some(list(serde_json::json!({"models": [], "agent": "codex"}))), Some(claude)] {
            lists.insert(key("codex-2"), bad);
            assert_eq!(codex(&lists, "codex-2"), (false, ids(&[""])));
        }
    }

    #[test]
    fn claude_has_no_made_up_models_either() {
        let s = studio(serde_json::json!({}));
        let g = |lists: &Lists| {
            let (m, chat) = (s.machine("studio").unwrap(), s.session("studio:a1").unwrap());
            groups(m, chat, &[], lists, &HashMap::new(), 1791782400.).remove(0)
        };
        assert!(g(&HashMap::new()).loading);
        let failed = g(&HashMap::from([(list_key(Agent::Claude, None), None)]));
        assert_eq!(failed.models.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["Default"]);
    }

    #[test]
    fn antigravity_models_show_only_where_it_takes_one() {
        let lists = HashMap::from([(
            list_key(Agent::Antigravity, None),
            Some(list(
                serde_json::json!({"models": [{"id": "gemini-3-pro", "label": "Gemini 3 Pro"}], "agent": "antigravity"}),
            )),
        )]);
        for (features, want) in [(vec![], "Default"), (vec![AGY_MODEL], "Gemini 3 Pro")] {
            let s =
                studio(serde_json::json!({"features": features, "antigravity": {"state": "ok", "signed_in": true}}));
            let g = groups(
                s.machine("studio").unwrap(),
                s.session("studio:a1").unwrap(),
                &[],
                &lists,
                &HashMap::new(),
                1791782400.,
            );
            assert_eq!(g[0].models.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), [want], "{features:?}");
        }
    }

    #[test]
    fn an_antigravity_chat_goes_on_as_itself() {
        let mut s =
            studio(serde_json::json!({"features": [AGY_MODEL], "antigravity": {"state": "ok", "signed_in": true}}));
        let chat = &mut s.machines[0].sessions[0];
        (chat.agent, chat.account) = (Some("antigravity".into()), Some("antigravity".into())); // as the server sends it
        let (m, chat) = (s.machine("studio").unwrap(), s.session("studio:a1").unwrap());
        let g = groups(m, chat, &[], &HashMap::new(), &HashMap::new(), 1791782400.).remove(0);
        assert!(g.agent == Agent::Antigravity && g.own && g.same, "a new chat would lose what it knows");
    }

    #[test]
    fn each_agents_chat_shows_its_own_models_and_where_it_goes_on() {
        let row = |id: &str, agent: &str| serde_json::json!({"id": id, "name": id, "agent": agent, "signed_in": true, "default": true});
        let ids = |a: Agent| match a {
            Agent::Claude => ["claude-opus-5-5", "claude-sonnet-5"],
            Agent::Codex => ["gpt-5.5", "gpt-5.4"],
            Agent::Antigravity => ["gemini-4-neon", "gemini-helium"],
            _ => ["opencode/big-pickle", "opencode/grok-code"],
        };
        let all = [Agent::Claude, Agent::Codex, Agent::Antigravity, Agent::OpenCode];
        let lists: Lists = all
            .iter()
            .map(|a| {
                let models: Vec<_> =
                    ids(*a).iter().map(|id| serde_json::json!({"id": id, "label": id, "efforts": ["low"]})).collect();
                let l = serde_json::json!({"models": models, "agent": (*a != Agent::Claude).then_some(a.key())});
                let account = (*a == Agent::Codex).then_some("codex");
                (list_key(*a, account), Some(serde_json::from_value(l).unwrap()))
            })
            .collect();
        for agent in all {
            let [ran, picked] = ids(agent);
            // None: nothing was picked. Else the other one was, and the chat hasn't run on it yet.
            for pick in [None, Some(picked)] {
                let s = studio(serde_json::json!({"features": [AGY_MODEL, OPENCODE_MODEL],
                    "accounts": [row("codex", "codex")], "antigravity": {"state": "ok", "signed_in": true},
                    "opencode": {"state": "ok", "signed_in": true},
                    "sessions": [{"sid": "x", "title": "x", "status": "idle", "agent": agent.key(), "model": ran,
                        "account": if agent == Agent::Claude { "default" } else { agent.key() },
                        "flags": {"model": pick}}]}));
                let (m, chat) = (s.machine("studio").unwrap(), s.session("studio:x").unwrap());
                let src = crate::accounts::Sources {
                    machines: &s.machines,
                    listed: None,
                    plan: &s.plan,
                    default_usage: None,
                };
                let accts = crate::accounts::build(&src, 1791782400.);
                let g = groups(m, chat, &accts, &lists, &HashMap::new(), 1791782400.);
                for g in &g {
                    let has: Vec<_> = g.models.iter().map(|m| m.id.as_str()).filter(|id| !id.is_empty()).collect();
                    assert!(has.iter().all(|id| ids(g.agent).contains(id)), "{:?} shows {has:?}", g.agent);
                    if g.agent == Agent::Codex && !has.is_empty() {
                        assert!(g.models.iter().all(|m| m.efforts == ["low"]));
                    }
                    if g.agent.is_acp() {
                        assert_eq!(has, ids(g.agent), "{agent:?}");
                        let levels = g.models.iter().all(|m| m.efforts.is_empty());
                        assert_eq!(levels, g.agent == Agent::OpenCode, "OpenCode's effort can't be picked");
                    }
                }
                let own = g.iter().find(|g| g.same).unwrap_or_else(|| panic!("{agent:?} has no chat of its own"));
                assert_eq!(own.agent, agent);
                let expected = if agent.is_acp() { pick.unwrap_or(ran) } else { ran };
                assert_eq!(own.next(chat).map(|m| m.id.as_str()), Some(expected));
                let on: Vec<_> = own.models.iter().filter(|m| own.is_on(m, chat)).map(|m| m.id.as_str()).collect();
                assert_eq!(on, [if agent.is_acp() { pick.unwrap_or(ran) } else { ran }], "{agent:?} {pick:?}");
                let mut unreported = chat.clone();
                unreported.model = fmt::model("");
                let marked: Vec<_> =
                    own.models.iter().filter(|m| own.is_on(m, &unreported)).map(|m| m.id.as_str()).collect();
                assert_eq!(marked, pick.into_iter().collect::<Vec<_>>());
                if !agent.is_acp() && pick.is_some() {
                    let mut aliases = own.clone();
                    let mut alias = aliases.next(chat).unwrap().clone();
                    alias.id = picked.into();
                    alias.name = chat.model.clone();
                    aliases.models.retain(|m| m.id != picked);
                    aliases.models.push(alias);
                    let marked: Vec<_> =
                        aliases.models.iter().filter(|m| aliases.is_on(m, chat)).map(|m| m.id.as_str()).collect();
                    assert_eq!(marked, [picked]);
                }
            }
        }
    }

    #[test]
    fn the_same_model_from_two_providers_has_two_names() {
        let ids = ["opencode/claude-sonnet-5", "anthropic/claude-sonnet-5"];
        let models = ids.map(|id| serde_json::json!({"id": id, "label": id}));
        let l: ApiModels = serde_json::from_value(serde_json::json!({"agent": "opencode", "models": models})).unwrap();
        assert_eq!(listed(Agent::OpenCode, &l).iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ids);
    }

    #[test]
    fn where_only_the_default_is_there_it_says_why() {
        let group = |more: serde_json::Value, list: Option<Option<ApiModels>>| {
            let mut v = serde_json::json!({"antigravity": {"state": "ok", "signed_in": true}});
            v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            let s = studio(v);
            let lists = list.map(|l| (list_key(Agent::Antigravity, None), l)).into_iter().collect();
            let (m, chat) = (s.machine("studio").unwrap(), s.session("studio:a1").unwrap());
            groups(m, chat, &[], &lists, &HashMap::new(), 1791782400.).remove(0)
        };
        let note = |more, list| group(more, list).note.unwrap_or_default();
        assert!(note(serde_json::json!({"os": "windows"}), None).contains("Check again"));
        assert!(note(serde_json::json!({}), None).contains("Check again"));
        let why = serde_json::json!({"antigravity": {"state": "ok", "signed_in": true, "models_note": "Ask it once."}});
        assert_eq!(note(why, None), "Ask it once.");
        let takes = || serde_json::json!({"features": [AGY_MODEL]});
        assert_eq!(note(takes(), Some(None)), unread(Agent::Antigravity));
        assert_eq!(note(takes(), None), "", "it is still being read");
        let l = list(serde_json::json!({"agent": "antigravity", "models": [
            {"id": "gemini-4-neon", "label": "Gemini 4 Neon", "efforts": ["low", "high"]}]}));
        let g = group(takes(), Some(Some(l)));
        assert_eq!((g.note, g.models[0].efforts.clone()), (None, vec!["low".to_string(), "high".to_string()]));
    }

    #[test]
    fn an_older_helper_is_named_before_anything_is_tried() {
        let s = studio(serde_json::json!({}));
        assert!(too_old(s.machine("studio").unwrap()).unwrap().contains("Studio"));
        let s = studio(serde_json::json!({"features": ["handover"]}));
        assert_eq!(too_old(s.machine("studio").unwrap()), None);
    }

    #[test]
    fn the_running_model_is_known_by_any_of_its_names() {
        let c = ModelChoice {
            id: "opus".into(),
            name: "Opus 5.5".into(),
            version: "claude-opus-5-5".into(),
            ..Default::default()
        };
        assert!(is_running(&c, "Opus 5.5"));
        assert!(!is_running(&c, "Opus 5") && !is_running(&c, ""));
        let x = ModelChoice { id: "gpt-5.5".into(), ..Default::default() };
        assert!(is_running(&x, "GPT-5.5"));
        let gemini = ModelChoice { id: "gemini-4".into(), name: "Gemini 4".into(), ..Default::default() };
        assert!(!is_running(&gemini, &fmt::model("")), "a model nobody knows is none of the list");
    }

    #[test]
    fn the_line_says_what_the_new_model_reads() {
        let raw = r#"{"ok": true, "note": "n", "messages": 84, "tokens_guess": 31000}"#;
        let p: Preview = serde_json::from_str(raw).unwrap();
        let line = "GPT-5.5 starts with your note and next message. It can look up earlier messages in a saved chat file (84 messages, about 31k tokens).";
        assert_eq!(p.line("GPT-5.5"), line);
        assert_eq!(
            Preview::default().line("Codex"),
            "Codex starts with your note and next message. It can look up earlier messages in a saved chat file."
        );
    }

    #[test]
    fn a_request_sends_only_what_was_picked() {
        let r = HandoverRequest {
            machine: "studio".into(),
            sid: "a1".into(),
            agent: "codex".into(),
            preview: true,
            ..Default::default()
        };
        let want = serde_json::json!({"machine": "studio", "sid": "a1", "agent": "codex", "preview": true});
        assert_eq!(serde_json::to_value(&r).unwrap(), want);
    }

    #[test]
    fn preview_choices_pick_recommended_available_mode() {
        let raw = r#"{
            "ok": true,
            "note": "Short",
            "messages": 10,
            "tokens_guess": 12000,
            "context_limit": 200000,
            "recommended": "whole",
            "native_file": true,
            "uncommitted": 2,
            "choices": [
                {"mode": "summary", "label": "Send a summary", "line": "Short note", "available": true, "recommended": false, "tokens_guess": 800, "context_pct": 1, "delivery": "summary"},
                {"mode": "whole", "label": "Send the whole chat", "line": "Moves the file", "available": true, "recommended": true, "tokens_guess": 12000, "context_pct": 6, "delivery": "native_file"}
            ]
        }"#;
        let p: Preview = serde_json::from_str(raw).unwrap();
        assert_eq!(p.default_mode(), "whole");
        assert!(p.can_send());
        assert!(p.native_file);
        let mut top_only = p.clone();
        top_only.choices[1].recommended = false;
        assert_eq!(top_only.recommended_mode(), Some("whole"));
        top_only.choices[1].available = false;
        assert_eq!(top_only.recommended_mode(), None);
        assert_eq!(top_only.default_mode(), "summary");
        assert_eq!(p.uncommitted, Some(2.0));

        let blocked = r#"{
            "ok": true,
            "recommended": "summary",
            "choices": [
                {"mode": "summary", "label": "Send a summary", "line": "Short note", "available": true, "recommended": true},
                {"mode": "whole", "label": "Send the whole chat", "line": "Too long", "available": false, "recommended": false, "reason": "Too long for the new model."}
            ]
        }"#;
        let p2: Preview = serde_json::from_str(blocked).unwrap();
        assert_eq!(p2.default_mode(), "summary");
        assert!(p2.can_send());
        assert_eq!(p2.choices[1].reason.as_deref(), Some("Too long for the new model."));

        let with_work = r#"{
            "ok": true,
            "choices": [
                {"mode": "summary", "label": "Send a summary", "line": "Short note", "available": true, "recommended": false},
                {"mode": "whole", "label": "Send the whole chat", "line": "Moves the file", "available": true, "recommended": true}
            ],
            "work": {
                "supported": true,
                "can_carry": true,
                "dirty": true,
                "counts": {"staged": 1, "unstaged": 2, "untracked": 1},
                "excluded_secrets": [".env"],
                "ignored_files": ["local.cache"]
            }
        }"#;
        let p3: Preview = serde_json::from_str(with_work).unwrap();
        assert_eq!(p3.default_mode(), "whole", "recommendation only on the choice");
        let w = p3.work.as_ref().unwrap();
        assert!(w.supported && w.can_carry && w.dirty);
        assert_eq!(w.counts_line(), "1 staged, 2 changed, 1 new.");
        assert_eq!(w.excluded_secrets, vec![".env"]);
    }
}
