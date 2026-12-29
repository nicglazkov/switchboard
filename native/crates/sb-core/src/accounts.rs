//! Accounts: the wire rows the server sends (GET /api/accounts, `accounts` on each machine of /api/sessions, the
//! answers of POST /api/accounts) and the view every app draws from them: the header's usage chip, its popover, the
//! Accounts window and the New sheet's profile switcher. The apps only ever read `Account`, so when the wire changes
//! only `build` does.
//!
//! The default account (id "default") is the machine's own Claude Code login: its limits are the machine-level plan
//! numbers (`Plan`) and its plan name comes from the usage report. Other accounts carry their own `limits` and
//! `usage`. Fields for agents after Claude Code (Codex's missing 5-hour window, Gemini's daily count, Silk's balance)
//! are read when a helper sends them and are otherwise absent.

use serde::{Deserialize, Serialize};

use crate::api::{ApiAccount, lenient_f64, lenient_opt, lenient_strings, lenient_vec};
use crate::model::{Activity, Machine, Plan, Session, Tone};
use crate::{fmt, usage};

pub const DEFAULT_ID: &str = "default";

// ---------- wire ----------

/// One account on one machine, as the helper reports it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAccountRow {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub color: Option<String>,
    /// "claude" today; "codex", "gemini" and "silk" later.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub agent: Option<String>,
    /// "plan" or "api_key".
    #[serde(default, deserialize_with = "lenient_opt")]
    pub auth: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub default: Option<bool>,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub folders: Vec<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub home: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub has_key: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub signed_in: Option<bool>,
    /// Claude Code's authMethod ("claude.ai", "console", "apiKey", "none").
    #[serde(default, deserialize_with = "lenient_opt")]
    pub method: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub limits: Option<ApiRowLimits>,
    /// The account's own usage report (same shape as GET /api/usage `account`).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub usage: Option<ApiAccount>,
    /// An API account (Silk Compute): a balance, no plan windows.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub metered: Option<bool>,
    /// A Claude Code account on another API: `preset` is "silk" or "custom".
    #[serde(default, deserialize_with = "lenient_opt")]
    pub endpoint: Option<ApiEndpoint>,
    /// The models that API offers, for the New chat picker.
    #[serde(default, deserialize_with = "lenient_vec")]
    pub models: Vec<ApiAcctModel>,
    /// False when the agent's program is not on that machine.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub installed: Option<bool>,
    /// Codex: the plan has no 5-hour window.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub no_five_hour: Option<bool>,
    /// The agent refused the account's key.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub key_ok: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub error: Option<String>,
    /// The plan's name when the agent says it itself ("Plus", "AI Pro").
    #[serde(default, deserialize_with = "lenient_opt")]
    pub plan: Option<String>,
    /// Requests per day (Gemini): today's count and the plan's number. Always an estimate.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub today: Option<ApiToday>,
    /// Credit balance and the plan's allowance (Silk).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub balance: Option<ApiBalance>,
    /// Spend this week, in dollars, when the server knows it.
    #[serde(default, deserialize_with = "lenient_f64")]
    pub week_cost: Option<f64>,
    /// A model of its API went away or moved up, and what replaced it (on the wire for a week).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub models_note: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiEndpoint {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub preset: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAcctModel {
    #[serde(default)]
    pub id: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub label: Option<String>,
    /// The effort levels it takes and the one it starts at, as its agent lists them (Codex), when known.
    #[serde(default, deserialize_with = "lenient_strings")]
    pub efforts: Vec<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub default_effort: Option<String>,
    /// The agent's own default model.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub default: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiRowLimits {
    #[serde(default, deserialize_with = "lenient_f64")]
    pub five_hour: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub five_hour_reset: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub seven_day: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub seven_day_reset: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub updated: Option<f64>,
    /// The plan has no 5-hour window (Codex on some plans).
    #[serde(default, alias = "no_five_hour", deserialize_with = "lenient_opt")]
    pub no_five: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiToday {
    #[serde(default, deserialize_with = "lenient_f64")]
    pub used: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub cap: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiBalance {
    /// Dollars.
    #[serde(default, deserialize_with = "lenient_f64")]
    pub credits: Option<f64>,
    /// Percent of the plan's allowance used.
    #[serde(default, deserialize_with = "lenient_f64")]
    pub plan_used: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub plan_reset: Option<f64>,
}

/// GET /api/accounts: per machine, then one line per account across machines.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAccounts {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub machines: Vec<ApiAccountsMachine>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub accounts: Vec<ApiAccountSummary>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAccountsMachine {
    #[serde(default)]
    pub machine: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub label: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub online: Option<bool>,
    /// The helper there knows accounts.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub can: Option<bool>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub accounts: Vec<ApiAccountRow>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAccountSummary {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub color: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub agent: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub default: Option<bool>,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub machines: Vec<String>,
}

/// The answer to POST /api/accounts, whatever the op.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAccountReply {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub ok: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub account: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub accounts: Vec<ApiAccountRow>,
    /// login / logout: the terminal to open.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub ws: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub bg: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub machine: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub label: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub action: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub removed: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub error: Option<String>,
    /// install / update: "running", nothing was started because the agent's chats run there.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub need: Option<String>,
    /// status of one agent: what its computer found just now.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub agent_setup: Option<crate::setup::ApiSetups>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub antigravity: Option<crate::talk::ApiAcp>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub opencode: Option<crate::talk::ApiAcp>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub copilot: Option<crate::talk::ApiAcp>,
}

impl ApiAccountReply {
    /// The version a status of this agent found.
    pub fn setup_version(&self, agent: Agent) -> Option<String> {
        match agent {
            Agent::Antigravity => return self.antigravity.as_ref()?.version.clone(),
            Agent::OpenCode => return self.opencode.as_ref()?.version.clone(),
            Agent::Copilot => return self.copilot.as_ref()?.version.clone(),
            _ => {}
        }
        self.agent_setup.as_ref()?.get(agent.key())?.version.clone()
    }

    /// The row `add` and `set` answer with (`account` is the id in other answers).
    pub fn row(&self) -> Option<ApiAccountRow> {
        self.account.as_ref().filter(|v| v.is_object()).and_then(|v| serde_json::from_value(v.clone()).ok())
    }
}

// ---------- view ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Agent {
    Claude,
    Codex,
    Gemini,
    Silk,
    /// Google's Antigravity, over ACP: its chats show as a page (talk.rs) and it has no account of its own in the
    /// Accounts window.
    Antigravity,
    /// OpenCode, the same way. It needs no sign-in: it has free models, and a provider can be added in it.
    OpenCode,
    /// GitHub's Copilot CLI, the same way (#716). It doesn't say whether it is signed in.
    Copilot,
}

/// How an agent's mark is drawn: the shape is the agent, the letter inside says it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Circle,
    Hexagon,
    /// A rounded square turned 45 degrees.
    Gem,
    Square,
}

impl Agent {
    pub const ALL: [Agent; 7] =
        [Agent::Claude, Agent::Codex, Agent::Gemini, Agent::Silk, Agent::Antigravity, Agent::OpenCode, Agent::Copilot];
    /// The agents whose chats have a page in place of a terminal (talk.rs). Each is on only while its setting is.
    pub const ACP: [Agent; 3] = [Agent::Antigravity, Agent::OpenCode, Agent::Copilot];
    /// The agents the apps show: groups, the Add account choices and the switcher. Gemini CLI is left out while its
    /// support is on hold; its accounts are not listed.
    pub const SHOWN: [Agent; 3] = [Agent::Claude, Agent::Codex, Agent::Silk];

    pub fn is_acp(self) -> bool {
        Agent::ACP.contains(&self)
    }

    pub fn shown(self) -> bool {
        Agent::SHOWN.contains(&self)
    }

    pub fn parse(s: Option<&str>) -> Agent {
        Agent::known(s).unwrap_or(Agent::Claude)
    }
    /// None: one this app doesn't know, from a newer server. Not said is Claude, as before there were others.
    pub fn known(s: Option<&str>) -> Option<Agent> {
        Some(match s.map(str::trim).unwrap_or("") {
            "" | "claude" => Agent::Claude,
            "codex" => Agent::Codex,
            "gemini" => Agent::Gemini,
            "silk" => Agent::Silk,
            crate::talk::ANTIGRAVITY => Agent::Antigravity,
            crate::talk::OPENCODE => Agent::OpenCode,
            crate::talk::COPILOT => Agent::Copilot,
            _ => return None,
        })
    }
    pub const fn key(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
            Agent::Gemini => "gemini",
            Agent::Silk => "silk",
            Agent::Antigravity => crate::talk::ANTIGRAVITY,
            Agent::OpenCode => crate::talk::OPENCODE,
            Agent::Copilot => crate::talk::COPILOT,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Agent::Claude => "Claude Code",
            Agent::Codex => "Codex CLI",
            Agent::Gemini => "Gemini CLI",
            Agent::Silk => "Silk Compute",
            Agent::Antigravity => "Antigravity",
            Agent::OpenCode => "OpenCode",
            Agent::Copilot => "GitHub Copilot",
        }
    }
    pub fn letter(self) -> &'static str {
        match self {
            Agent::Claude => "C",
            Agent::Codex => "X",
            Agent::Gemini => "G",
            Agent::Silk => "S",
            Agent::Antigravity => "A",
            Agent::OpenCode => "O",
            Agent::Copilot => "P",
        }
    }
    pub fn shape(self) -> Shape {
        match self {
            Agent::Claude => Shape::Circle,
            Agent::Codex => Shape::Hexagon,
            Agent::Gemini | Agent::Antigravity => Shape::Gem,
            Agent::Silk | Agent::OpenCode | Agent::Copilot => Shape::Square,
        }
    }
    /// The vendor's install page, for "isn't on this Mac".
    pub fn install_url(self) -> &'static str {
        match self {
            Agent::Claude => "https://docs.anthropic.com/en/docs/claude-code/setup",
            Agent::Codex => "https://github.com/openai/codex",
            Agent::Gemini => "https://github.com/google-gemini/gemini-cli",
            Agent::Silk => "https://silkcompute.com/docs/claude-code",
            Agent::Antigravity => "https://antigravity.google",
            Agent::OpenCode => "https://opencode.ai",
            Agent::Copilot => "https://github.com/github/copilot-cli",
        }
    }
    /// For Claude and `ACP`: the setting of a computer that lets its questions be answered from Switchboard.
    pub fn answers(self) -> &'static str {
        match self {
            Agent::Claude => "claude_answers",
            Agent::OpenCode => "opencode_answers",
            Agent::Copilot => "copilot_answers",
            _ => "agy_answers",
        }
    }
    /// Its name after "a" or "an".
    pub fn a_name(self) -> String {
        let an = self.name().starts_with(['A', 'O']);
        format!("{} {}", if an { "an" } else { "a" }, self.name())
    }
}

/// A profile's color: one of eight, each with a light and a dark value. A color the palette does not have is kept
/// as sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    Named(usize),
    Custom(u32),
}

/// name, light, dark
pub const COLORS: [(&str, u32, u32); 8] = [
    ("Teal", 0x0C7480, 0x3CC7C2),
    ("Violet", 0x6B4FD8, 0xA893FF),
    ("Indigo", 0x3F55C9, 0x8C9BFF),
    ("Orange", 0xB4541A, 0xF59A5B),
    ("Olive", 0x57731B, 0xA8C76A),
    ("Slate", 0x4F6475, 0x9DB2C3),
    ("Plum", 0x9A3B8F, 0xE58AD9),
    ("Sand", 0x8A6A2E, 0xD9B877),
];

impl Color {
    pub fn parse(hex: Option<&str>, default: bool) -> Color {
        let fallback = if default { Color::Named(0) } else { Color::Named(5) };
        let Some(h) = hex.map(|h| h.trim().trim_start_matches('#')) else { return fallback };
        let Ok(v) = u32::from_str_radix(h, 16) else { return fallback };
        if h.len() != 6 {
            return fallback;
        }
        COLORS.iter().position(|c| c.1 == v || c.2 == v).map(Color::Named).unwrap_or(Color::Custom(v))
    }
    pub fn rgb(self, dark: bool) -> u32 {
        match self {
            Color::Named(i) => {
                let c = COLORS[i.min(7)];
                if dark { c.2 } else { c.1 }
            }
            Color::Custom(v) => v,
        }
    }
    /// What Add and Set send.
    pub fn hex(self) -> String {
        format!("#{:06x}", self.rgb(false))
    }
    /// The mark's letter on this color.
    pub fn letter_rgb(dark: bool) -> u32 {
        if dark { 0x0B1112 } else { 0xFFFFFF }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WinKind {
    Five,
    Week,
    Today,
    Plan,
}

/// One limit window of an account, ready to draw as a label, a meter and a number.
#[derive(Debug, Clone, PartialEq)]
pub struct Win {
    pub kind: WinKind,
    /// Percent used; None while not known.
    pub pct: Option<f64>,
    /// The plan has no such window: a dashed track and "--".
    pub absent: bool,
    pub reset: Option<f64>,
    /// Where an even pace would be by now, 0 to 1 (weekly windows only).
    pub pace: Option<f32>,
    /// "412 of 1,500 today, estimate"
    pub sub: Option<String>,
    /// Model group name when an agent has separate limits per group (e.g. Antigravity's "Gemini Models" and
    /// "Claude and GPT models"). None for single-group accounts.
    pub group: Option<String>,
}

impl Win {
    pub fn label(&self) -> &'static str {
        match self.kind {
            WinKind::Five => "5h",
            WinKind::Week => "Week",
            WinKind::Today => "Today",
            WinKind::Plan => "Plan",
        }
    }
    /// The Accounts table's header word for the main column on this window.
    pub fn long_label(&self) -> &'static str {
        match self.kind {
            WinKind::Five => "5 hours",
            WinKind::Week => "Week",
            WinKind::Today => "Today",
            WinKind::Plan => "Plan",
        }
    }
    pub fn frac(&self) -> f32 {
        (self.pct.unwrap_or(0.0) / 100.0).clamp(0.0, 1.0) as f32
    }
    pub fn value(&self) -> String {
        match self.pct {
            Some(p) if !self.absent && (99.5..100.0).contains(&p) => "99%".into(),
            Some(p) if !self.absent => format!("{}%", p.round() as i64),
            _ => "--".into(),
        }
    }
    pub fn tone(&self) -> Tone {
        tone(self.pct.filter(|_| !self.absent).unwrap_or(0.0))
    }
    pub fn hit(&self, now: f64) -> bool {
        !self.absent && self.pct.is_some_and(|p| p >= 100.0) && self.reset.is_none_or(|r| r > now)
    }
    /// "34%, resets in 2h 10m", "58%, resets Thu 9am", "Not on this plan".
    pub fn line(&self, now: f64) -> String {
        // A plan paid in money (Silk Compute): what is left of it, as the report says it
        if let (WinKind::Plan, None, Some(sub)) = (self.kind, self.pct, &self.sub) {
            return if self.absent {
                sub.clone()
            } else {
                format!("{}, {}", sub.replace(" of the plan left", " left"), self.reset_words(now))
            };
        }
        if self.absent {
            return "Not on this plan".into();
        }
        if self.pct.is_none() {
            return "No numbers yet".into();
        }
        format!("{}, {}", self.value(), self.reset_words(now))
    }
    /// "resets in 2h 10m", "resets Thu 9am", "resets at midnight", "resets Jan 1".
    pub fn reset_words(&self, now: f64) -> String {
        match (self.kind, self.reset.filter(|r| *r > now)) {
            (WinKind::Today, _) => "resets at midnight".into(),
            (WinKind::Five, Some(r)) => format!("resets in {}", fmt::until(r - now)),
            (WinKind::Plan, Some(r)) => format!("resets {}", fmt::md(r)),
            (_, Some(r)) => format!("resets {}", fmt::when_exact(r, now)),
            (_, None) => "reset not known yet".into(),
        }
    }
    pub fn short_reset(&self, now: f64) -> String {
        match (self.kind, self.reset.filter(|r| *r > now)) {
            (WinKind::Today, _) => "at midnight".into(),
            (WinKind::Five, Some(r)) if r - now < 60. => "in <1m".into(),
            (WinKind::Five, Some(r)) => format!("in {}", fmt::until(r - now)),
            (WinKind::Plan, Some(r)) => fmt::md(r),
            (_, Some(r)) => fmt::when_exact(r, now),
            (_, None) => String::new(),
        }
    }

    pub fn spoken(&self, now: f64) -> String {
        let mut reset = self.short_reset(now);
        for (short, long) in [
            ("Mon ", "Monday "),
            ("Tue ", "Tuesday "),
            ("Wed ", "Wednesday "),
            ("Thu ", "Thursday "),
            ("Fri ", "Friday "),
            ("Sat ", "Saturday "),
            ("Sun ", "Sunday "),
        ] {
            reset = reset.replace(short, long);
        }
        reset = reset.replace("am", " AM").replace("pm", " PM").replace("<1m", "under a minute");
        let label = if self.kind == WinKind::Five { "5 hours" } else { self.label() };
        let mut words = format!("{label}, {}", self.value().replace('%', " percent used"));
        if !reset.is_empty() {
            words.push_str(&format!(", resets {reset}"));
        }
        words
    }

    /// The Accounts table's Resets cell.
    pub fn reset_cell(&self, now: f64) -> String {
        match (self.kind, self.reset.filter(|r| *r > now)) {
            (WinKind::Today, _) => "at midnight".into(),
            (WinKind::Plan, Some(r)) => fmt::md(r),
            (_, Some(r)) => fmt::when_exact(r, now),
            (_, None) => "--".into(),
        }
    }
}

/// Fill below 80, warn from 80, bad at 100.
pub fn tone(pct: f64) -> Tone {
    if pct >= 100.0 {
        Tone::Bad
    } else if pct >= 80.0 {
        Tone::Warn
    } else {
        Tone::Ok
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum State {
    SignedIn,
    /// Signed in or not is not known yet (an older helper, or no status read yet).
    Unknown,
    SignedOut,
    /// An API-key account with no key saved.
    NoKey,
    KeyRejected,
    NotInstalled,
    Error(String),
}

impl State {
    /// In a word or two. `Account::word` knows about API keys too.
    pub fn word(&self) -> &str {
        match self {
            State::SignedIn => "Signed in",
            State::Unknown => "Not known yet",
            State::SignedOut => "Signed out",
            State::NoKey => "No key",
            State::KeyRejected => "Key rejected",
            State::NotInstalled => "Not installed",
            State::Error(_) => "Error",
        }
    }
    pub fn ok(&self) -> bool {
        matches!(self, State::SignedIn | State::Unknown)
    }
    /// Shown in the alarm style (red) rather than quietly.
    pub fn alarm(&self) -> bool {
        matches!(self, State::NoKey | State::KeyRejected | State::NotInstalled | State::Error(_))
    }
}

/// Where an account is on one machine.
#[derive(Debug, Clone, PartialEq)]
pub struct OnMachine {
    pub machine: String,
    pub label: String,
    pub state: State,
    /// The folders tied to the account on this machine (a folder is a path on one computer).
    pub folders: Vec<String>,
}

/// An account problem on one computer: what to say, and the button that fixes it there.
#[derive(Debug, Clone, PartialEq)]
pub struct Attention {
    /// The machine to send the fix to.
    pub machine: String,
    pub label: String,
    pub state: State,
    /// "Signed out on Laptop"
    pub line: String,
    /// "Sign in on Laptop"; None when no button fixes it (an error the agent reported).
    pub button: Option<String>,
}

impl OnMachine {
    pub fn attention(&self) -> Option<Attention> {
        let button = match self.state {
            State::SignedIn | State::Unknown => return None,
            State::SignedOut => Some("Sign in on"),
            State::NoKey => Some("Add key on"),
            State::KeyRejected => Some("Replace key on"),
            State::NotInstalled => Some("Get it on"),
            State::Error(_) => None,
        };
        Some(Attention {
            machine: self.machine.clone(),
            label: self.label.clone(),
            state: self.state.clone(),
            line: format!("{} on {}", self.state.word(), self.label),
            button: button.map(|b| format!("{b} {}", self.label)),
        })
    }
}

/// The state of an account that is on several machines, whichever of them is listed first: working anywhere counts
/// as working, and what is wrong elsewhere is in `Account::attention`.
fn state_across(ms: &[OnMachine], api_key: bool) -> State {
    let rank = |s: &State| match s {
        State::SignedIn => 0,
        State::Unknown if api_key => 1, // (it has a key there, and nothing said the key is bad)
        State::KeyRejected => 2,
        State::NoKey => 3,
        State::SignedOut => 4,
        State::Error(_) => 5,
        State::Unknown => 6, // (it may work there: a computer that can't tell never says it isn't there)
        State::NotInstalled => 7, // (only when every computer says so)
    };
    ms.iter().map(|m| &m.state).min_by_key(|s| rank(s)).cloned().unwrap_or(State::Unknown)
}

/// Fills in how the default account is on the computers in `said` (machine, label, state), as each said itself. The
/// list leaves that account out on a computer where it's the only one, so nothing else says how it is there.
/// `Unknown`: it's there, but the computer hasn't said. A state the list does give stays.
pub fn fill_told(accts: &mut [Account], said: Vec<(String, String, State)>) {
    let Some(a) = accts.iter_mut().find(|a| a.id == DEFAULT_ID) else { return };
    for (machine, label, state) in said {
        match a.machines.iter_mut().find(|m| m.machine == machine) {
            Some(m) if m.state == State::Unknown => m.state = state,
            Some(_) => {}
            None => a.machines.push(OnMachine { machine, label, state, folders: Vec::new() }),
        }
    }
    a.state = state_across(&a.machines, a.api_key);
}

#[derive(Debug, Clone, PartialEq)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub agent: Agent,
    pub color: Color,
    pub default: bool,
    pub api_key: bool,
    /// Short plan ("Max", "Plus", "AI Pro"); None when not known.
    pub plan: Option<String>,
    pub state: State,
    /// In the order they are shown; the main window is the last one.
    pub windows: Vec<Win>,
    /// "$38.20" (Silk).
    pub balance: Option<String>,
    pub running: u32,
    pub waiting: u32,
    pub folders: Vec<String>,
    pub machines: Vec<OnMachine>,
    pub week_cost: Option<f64>,
    /// An API account: it pays by credit (no plan limits, no budget by them).
    pub metered: bool,
    /// Its API's models for the picker, (id, label). Empty for a plan account.
    pub models: Vec<(String, String)>,
    /// The same models as the agent listed them, with their effort levels (Codex).
    pub model_rows: Vec<ApiAcctModel>,
    /// What changed in its models lately ("GLM 5.3 is no longer offered, so Opus now uses GLM 5.4.").
    pub models_note: Option<String>,
    /// Why its limits or balance have never been read ("Silk Compute could not be reached."): None once a report came.
    pub usage_error: Option<String>,
    /// Why the newest refresh failed while older numbers are kept.
    pub refresh_error: Option<String>,
    /// When the limits were last read (unix seconds on the server's clock), so old numbers say how old they are.
    pub usage_at: Option<f64>,
    /// False: a stand-in for one that isn't in the list (`unlisted`).
    pub listed: bool,
}

/// Whose icon an account or a chat shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Runs {
    Agent(Agent),
    /// Claude Code on an API of the user's own choosing: it can be any server, so no provider is named.
    OwnApi,
    /// A provider this app doesn't know, by the server's name for it, or an account that's gone (no name).
    Unknown(Option<String>),
}

impl From<Agent> for Runs {
    fn from(a: Agent) -> Runs {
        Runs::Agent(a)
    }
}

impl Runs {
    pub fn name(&self) -> &str {
        match self {
            Runs::Agent(a) => a.name(),
            Runs::OwnApi => "Your own API",
            Runs::Unknown(name) => name.as_deref().unwrap_or("Unknown provider"),
        }
    }
    /// `agent`: the word a newer server has for it.
    fn unknown(agent: Option<&str>) -> Runs {
        Runs::Unknown(agent.map(|a| a.trim().chars().take(40).collect()))
    }
}

impl ApiAccountRow {
    /// A Claude Code account on another API. None: on Anthropic's own.
    fn other_api(&self) -> Option<Runs> {
        let preset = self.endpoint.as_ref()?.preset.as_deref()?;
        Some(if preset == "silk" { Agent::Silk.into() } else { Runs::OwnApi })
    }
}

/// What a chat runs on. `rows`: its computer's accounts.
pub fn chat_runs(agent: Option<&str>, account: Option<&str>, rows: &[ApiAccountRow]) -> Runs {
    let account = account.map(str::trim).filter(|a| !a.is_empty()).unwrap_or(DEFAULT_ID);
    let row = rows.iter().find(|r| r.id == account);
    let agent = agent.map(str::trim).filter(|a| !a.is_empty()).or(row.and_then(|r| r.agent.as_deref()));
    match (Agent::known(agent), row) {
        (None, _) => Runs::unknown(agent),
        (Some(Agent::Claude), Some(r)) => r.other_api().unwrap_or(Agent::Claude.into()),
        // An account that was removed can have been on any API.
        (Some(Agent::Claude), None) if account != DEFAULT_ID => Runs::Unknown(None),
        (Some(a), _) => a.into(),
    }
}

/// The same for a chat in History, which doesn't always say its account. Another maker's model there means another API:
/// the computer's only one, else no provider is named. With none there, its account is gone.
pub fn past_runs(agent: Option<&str>, model: Option<&str>, rows: &[ApiAccountRow]) -> Runs {
    let Some(known) = Agent::known(agent) else { return Runs::unknown(agent) };
    match known {
        Agent::Claude if model.and_then(maker).is_some() => {
            let mut apis = rows.iter().filter_map(ApiAccountRow::other_api);
            match (apis.next(), apis.next()) {
                (Some(one), None) => one,
                (None, _) => Runs::Unknown(None),
                _ => Runs::OwnApi,
            }
        }
        a => a.into(),
    }
}

/// Who makes a model another API offers: how the model's name starts, and the name of the maker's icon file.
pub const MAKERS: [(&str, &str); 5] =
    [("deepseek", "deepseek"), ("kimi", "kimi"), ("glm", "zai"), ("qwen", "qwen"), ("hy", "hunyuan")];

/// The maker of `model` (its id or its label) by its icon's name. None: not known, so none is shown.
pub fn maker(model: &str) -> Option<&'static str> {
    let m = model.trim().to_ascii_lowercase();
    // (the whole first word: "hy4" is one of theirs, "hyper" isn't)
    let starts = |s: &str| m.strip_prefix(s).is_some_and(|r| !r.starts_with(|c: char| c.is_alphabetic()));
    MAKERS.iter().find(|(s, _)| starts(s)).map(|(_, icon)| *icon)
}

impl Account {
    pub fn runs(&self) -> Runs {
        match self.agent {
            Agent::Claude if !self.listed => Runs::Unknown(None),
            Agent::Claude if self.metered => Runs::OwnApi,
            a => a.into(),
        }
    }
    /// "Max", "API key", "Antigravity", or "plan unknown".
    pub fn plan_short(&self) -> String {
        if self.agent.is_acp() {
            return self.agent.name().into();
        }
        if self.metered {
            return "Credits".into();
        }
        match &self.plan {
            Some(p) => p.clone(),
            None if self.api_key => "API key".into(),
            None => "plan unknown".into(),
        }
    }
    /// "Max plan", "API key", "Google AI Pro", "Plan not read yet".
    pub fn plan_long(&self) -> String {
        if self.metered {
            return "Pays by credit".into();
        }
        match (&self.plan, self.agent) {
            (Some(p), Agent::Gemini) => format!("Google {p}"),
            (Some(p), _) => format!("{p} plan"),
            (None, _) if self.api_key => "API key".into(),
            (None, _) => "Plan not read yet".into(),
        }
    }
    /// What stands in for the limits while none are read: why, when the only tries failed.
    pub fn unread_line(&self) -> String {
        self.usage_error.clone().unwrap_or_else(|| "Plan not read yet. Limits show after the first reply.".into())
    }
    /// Signed in, with no limits read yet: "Checking limits" stands in for the meters. Never for an account on an
    /// API Switchboard reads nothing from (a custom endpoint): there is nothing to wait for.
    pub fn checking(&self) -> bool {
        !self.reports_nothing()
            && self.state.ok()
            && self.windows.iter().all(|w| (w.pct.is_none() && w.sub.is_none()) || w.absent)
            && self.balance.is_none()
    }
    /// An agent or API that reports no usage (OpenCode, GitHub Copilot, or Claude Code on a custom endpoint):
    /// no meters, no balance, and no "checking" either.
    pub fn reports_nothing(&self) -> bool {
        matches!(self.agent, Agent::OpenCode | Agent::Copilot)
            || (self.metered && self.agent != Agent::Silk && self.windows.is_empty() && self.balance.is_none())
    }
    pub fn usage_windows(&self) -> impl Iterator<Item = &Win> {
        self.windows.iter().filter(|w| !w.absent && (w.pct.is_some() || w.sub.is_some()))
    }

    pub fn usage_name(&self) -> String {
        if self.agent.is_acp() {
            return self.agent.name().into();
        }
        match (self.id.as_str(), self.name.as_str()) {
            ("default", "Default") => "Claude".into(),
            ("codex-default", "Default") | ("codex", "codex") if self.agent == Agent::Codex => "Codex".into(),
            _ => self.name.clone(),
        }
    }

    /// Age of the newest reading.
    pub fn usage_age(&self, now: f64) -> Option<String> {
        let at = self.usage_at?;
        let age = now - at;
        Some(format!("Last checked {} ago", fmt::until(age.max(0.))))
    }
    /// The live window closest to or at its limit, used for warning checks across multi-group accounts.
    pub fn hottest(&self, now: f64) -> Option<&Win> {
        self.windows
            .iter()
            .filter(|w| !w.absent && w.pct.is_some() && w.reset.is_none_or(|r| r > now))
            .max_by(|a, b| a.pct.unwrap_or(0.0).total_cmp(&b.pct.unwrap_or(0.0)))
            .or_else(|| self.main())
    }
    /// True when any live window is at 80% or higher (warn or bad tone).
    pub fn near_limit(&self, now: f64) -> bool {
        self.windows.iter().any(|w| !w.absent && w.reset.is_none_or(|r| r > now) && w.tone() != Tone::Ok)
    }
    /// Every computer where this account needs something, also when it works on another one.
    pub fn attention(&self) -> Vec<Attention> {
        self.machines.iter().filter_map(OnMachine::attention).collect()
    }
    /// The computers a sign-out can go to: where it is known to be signed in.
    pub fn sign_out_on(&self) -> Vec<&OnMachine> {
        self.machines.iter().filter(|m| m.state == State::SignedIn).collect()
    }
    /// The computer a sign-in goes to: the first that is on and known to be signed out.
    pub fn sign_in_on(&self, on: impl Fn(&str) -> bool) -> Option<String> {
        self.machines.iter().find(|m| m.state == State::SignedOut && on(&m.machine)).map(|m| m.machine.clone())
    }
    /// The button in its details, and the computer it goes to: "Sign out" where it's signed in, else "Sign in" where
    /// it's signed out. None when no computer that is on is known to be either.
    pub fn sign_button(&self, on: impl Fn(&str) -> bool) -> Option<(&'static str, String)> {
        let out = self.sign_out_on().into_iter().find(|m| !self.api_key && on(&m.machine));
        out.map(|m| ("Sign out", m.machine.clone())).or_else(|| Some(("Sign in", self.sign_in_on(on)?)))
    }
    /// How it is on one of its computers, in a word or two.
    pub fn word_on(&self, m: &OnMachine) -> String {
        self.word_for(&m.state)
    }
    /// How it is over all its computers, in the same words: the Accounts table's pill.
    pub fn word(&self) -> String {
        self.word_for(&self.state)
    }
    fn word_for(&self, s: &State) -> String {
        match s {
            State::Unknown if self.api_key => "Uses an API key".into(),
            _ => s.word().into(),
        }
    }
    /// Keep a folder or login action bound to its displayed computer.
    pub fn on_computer(&self, m: &OnMachine) -> Self {
        let mut one = self.clone();
        one.machines = vec![m.clone()];
        one.folders = m.folders.clone();
        one.state = state_across(&one.machines, self.api_key);
        one
    }

    /// The folders tied to it on one machine.
    pub fn folders_on(&self, machine: &str) -> Vec<String> {
        self.machines.iter().find(|m| m.machine == machine).map(|m| m.folders.clone()).unwrap_or_default()
    }
    /// Tie `folder` on `machine`: the `set` to send there, with that machine's own folders and the new one.
    pub fn tie_op(&self, machine: &str, folder: &str) -> (String, Vec<String>) {
        let mut v = self.folders_on(machine);
        if !v.iter().any(|x| x == folder) {
            v.push(folder.to_string());
        }
        (machine.to_string(), v)
    }
    /// Untie `folder`: a `set` for each machine that has it, each with its own folders less that one. Another
    /// machine's folders never travel with it.
    pub fn untie_ops(&self, folder: &str) -> Vec<(String, Vec<String>)> {
        self.machines
            .iter()
            .filter(|m| m.folders.iter().any(|x| x == folder))
            .map(|m| (m.machine.clone(), m.folders.iter().filter(|x| *x != folder).cloned().collect()))
            .collect()
    }
    /// The window that sums the account up: the week, today, or the plan.
    pub fn main(&self) -> Option<&Win> {
        self.windows.iter().rev().find(|w| !w.absent && w.kind != WinKind::Five).or(self.windows.last())
    }
    pub fn five(&self) -> Option<&Win> {
        self.windows.iter().find(|w| w.kind == WinKind::Five)
    }
    /// The window at its limit with the latest reset, when one is.
    pub fn limit(&self, now: f64) -> Option<&Win> {
        self.windows
            .iter()
            .filter(|w| w.hit(now))
            .max_by(|a, b| a.reset.unwrap_or(0.0).total_cmp(&b.reset.unwrap_or(0.0)))
    }
    /// "Limit, back Fri 2pm"
    pub fn limit_words(&self, now: f64) -> Option<String> {
        let w = self.limit(now)?;
        Some(match w.reset.filter(|r| *r > now) {
            Some(r) => format!("Limit, back {}", fmt::when_exact(r, now)),
            None => "Limit reached".into(),
        })
    }
    /// The name to show beside a "Default" tag: the tag is left out when the name says it already.
    pub fn default_tag(&self) -> bool {
        self.default && !self.name.eq_ignore_ascii_case("default")
    }
    /// "2 running", "2 waiting", or nothing.
    pub fn activity(&self) -> Option<(String, bool)> {
        if self.running > 0 {
            Some((format!("{} running", self.running), true))
        } else if self.waiting > 0 {
            Some((format!("{} waiting", self.waiting), false))
        } else {
            None
        }
    }
    /// The state line in place of the limits, for an account that can't show them.
    pub fn state_line(&self) -> Option<String> {
        Some(match &self.state {
            State::SignedIn | State::Unknown => return None,
            State::SignedOut if self.agent == Agent::Antigravity => format!(
                "Not signed in on {}. Open Accounts and sign in to Antigravity.",
                self.machines.first().map(|m| m.label.as_str()).unwrap_or("this computer")
            ),
            State::SignedOut => "Sign in to see limits".into(),
            State::NoKey => "Add a key to use it".into(),
            State::KeyRejected => format!("{} refused the key", self.agent.name()),
            State::NotInstalled => format!("{} isn't on this computer", self.agent.name()),
            State::Error(e) => e.clone(),
        })
    }
    /// The folder this account is tied to that holds `folder` (the folder itself or one above it): its length, so
    /// the closest tie wins.
    pub fn tie_len(&self, folder: &str) -> Option<usize> {
        // Compare Windows paths like the remote helper, even on a Mac or Linux desktop.
        let windows = |s: &str| {
            let s = s.trim();
            matches!(s.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', b'/' | b'\\', ..])
                || s.starts_with(r"\\")
                || s.starts_with("//")
        };
        let f = norm_folder(folder);
        if f.is_empty() {
            return None;
        }
        let folded = f.to_lowercase();
        self.folders
            .iter()
            .filter_map(|x| {
                let (path, parent) = if windows(folder) || windows(x) {
                    (&folded, norm_folder(x).to_lowercase())
                } else {
                    (&f, norm_folder(x))
                };
                (!parent.is_empty() && (path == &parent || path.starts_with(&format!("{parent}/"))))
                    .then_some(parent.len())
            })
            .max()
    }
    pub fn tied_to(&self, folder: &str) -> bool {
        self.tie_len(folder).is_some()
    }
}

/// A folder as tied folders are compared: forward slashes, no trailing slash, and the home folder as "~" (the
/// sheet may know a machine's Claude folder as "~/Claude" while the account has it in full).
fn norm_folder(f: &str) -> String {
    let f = f.trim().replace('\\', "/");
    let f = f.trim_end_matches('/');
    // /Users/<name>, /home/<name> or C:/Users/<name>, a folder name at a time. Written as one text with its slashes,
    // the next text in the program can follow straight after, and artifact_paths.py takes that for somebody's folder.
    let path = f.strip_prefix("c:").or_else(|| f.strip_prefix("C:")).unwrap_or(f);
    let mut parts = path.splitn(4, '/');
    if let (Some(""), Some(top), Some(_)) = (parts.next(), parts.next(), parts.next())
        && (top.eq_ignore_ascii_case("users") || (path == f && top.eq_ignore_ascii_case("home")))
    {
        return parts.next().map_or("~".into(), |tail| format!("~/{tail}"));
    }
    f.to_string()
}

/// The folder a Claude chat really starts in: a chat in the home folder moves to `home_work` (or `root` when not
/// home, else `~/Claude`), matching `agent/sb.py` `launch_dir` (#936).
pub fn effective_folder(folder: &str, home_work: Option<&str>, root: Option<&str>) -> String {
    if norm_folder(folder) != "~" {
        return folder.to_string();
    }
    if let Some(hw) = home_work.filter(|s| !s.trim().is_empty()) {
        return hw.to_string();
    }
    if let Some(r) = root.filter(|s| !s.trim().is_empty() && norm_folder(s) != "~") {
        return r.to_string();
    }
    "~/Claude".into()
}

/// "Max" from "max", "Pro" from "pro", "Team" from "team".
pub fn plan_short(raw: &str) -> Option<String> {
    let p = raw.trim();
    let mut c = p.chars();
    let first = c.next()?;
    Some(format!("{}{}", first.to_uppercase(), c.as_str().replace('_', " ")))
}

/// What a chat runs on: its `account`, or the default for a chat from before accounts.
pub fn account_of(s: &Session) -> &str {
    s.account.as_deref().filter(|a| !a.is_empty()).unwrap_or(DEFAULT_ID)
}

fn week_pace(reset: Option<f64>, now: f64) -> Option<f32> {
    reset.filter(|r| *r > now).map(|r| (1.0 - (r - now) / (7.0 * 86400.0)).clamp(0.0, 1.0) as f32)
}

pub fn state_of(r: &ApiAccountRow) -> State {
    if r.installed == Some(false) {
        return State::NotInstalled;
    }
    if let Some(e) = r.error.as_deref().map(str::trim).filter(|e| !e.is_empty()) {
        return State::Error(e.to_string());
    }
    if r.key_ok == Some(false) {
        return State::KeyRejected;
    }
    let api_key = r.auth.as_deref() == Some("api_key");
    if api_key && r.has_key == Some(false) {
        return State::NoKey;
    }
    match (r.signed_in, r.method.as_deref()) {
        // (there is no sign-in for an account on a key: the one it has was refused)
        (Some(false), _) | (_, Some("none")) if api_key => {
            if r.has_key == Some(true) {
                State::KeyRejected
            } else {
                State::NoKey
            }
        }
        (Some(false), _) | (_, Some("none")) => State::SignedOut,
        (Some(true), _) => State::SignedIn,
        _ => State::Unknown,
    }
}

/// Merges two reports of one account (two machines): known beats unknown, newer limits beat older ones.
fn merge(into: &mut ApiAccountRow, r: &ApiAccountRow) {
    if into.name.is_empty() {
        into.name = r.name.clone();
    }
    into.color = into.color.clone().or(r.color.clone());
    into.agent = into.agent.clone().or(r.agent.clone());
    into.auth = into.auth.clone().or(r.auth.clone());
    into.has_key = into.has_key.or(r.has_key);
    into.no_five_hour = into.no_five_hour.or(r.no_five_hour);
    into.metered = into.metered.or(r.metered);
    into.endpoint = into.endpoint.clone().or(r.endpoint.clone());
    into.models_note = into.models_note.clone().or(r.models_note.clone());
    for m in &r.models {
        if !into.models.iter().any(|x| x.id == m.id) {
            into.models.push(m.clone());
        }
    }
    // Signed in anywhere counts as signed in.
    into.signed_in = match (into.signed_in, r.signed_in) {
        (Some(true), _) | (_, Some(true)) => Some(true),
        (a, b) => a.or(b),
    };
    if into.signed_in == Some(true) && into.method.as_deref() == Some("none") {
        into.method = r.method.clone();
    }
    into.method = into.method.clone().or(r.method.clone());
    for f in &r.folders {
        if !into.folders.contains(f) {
            into.folders.push(f.clone());
        }
    }
    let upd = |l: &Option<ApiRowLimits>| l.as_ref().and_then(|l| l.updated).unwrap_or(0.0);
    if r.limits.is_some() && upd(&r.limits) >= upd(&into.limits) {
        into.limits = r.limits.clone();
    }
    let at = |u: &Option<ApiAccount>| u.as_ref().and_then(|u| u.at).unwrap_or(0.0);
    if r.usage.is_some() && at(&r.usage) >= at(&into.usage) {
        into.usage = r.usage.clone();
    }
    into.plan = into.plan.clone().or(r.plan.clone());
    into.today = into.today.clone().or(r.today.clone());
    into.balance = into.balance.clone().or(r.balance.clone());
    into.week_cost = into.week_cost.or(r.week_cost);
    if r.installed == Some(true) {
        into.installed = Some(true);
    }
}

/// What every account view is built from.
pub struct Sources<'a> {
    /// The machines of the last /api/sessions, with their `accounts` and chats.
    pub machines: &'a [Machine],
    /// The last GET /api/accounts (or the status op's rows), which has the signed-in state.
    pub listed: Option<&'a ApiAccounts>,
    /// The machine-level plan numbers: the default account's limits.
    pub plan: &'a Plan,
    /// GET /api/usage `account`: the default account's plan name.
    pub default_usage: Option<&'a ApiAccount>,
}

/// Every account, grouped by agent (Claude Code first), the default first in its group, then by name.
pub fn build(src: &Sources, now: f64) -> Vec<Account> {
    build_rows(src, now, false).into_iter().map(|(a, _)| a).collect()
}

// Registry IDs route actions. For reading usage, even codex-default may be a
// different login on each computer. Join the two feeds for that computer first.
fn build_rows(src: &Sources, now: f64, reading: bool) -> Vec<(Account, Option<String>)> {
    // id -> (merged row, [(machine, label, state)])
    let mut rows: Vec<(ApiAccountRow, Vec<OnMachine>)> = Vec::new();
    // The picker groups by ID. Usage can split one ID by provider and sign-in.
    // Keep first-seen order without rescanning a fleet on every insert.
    let mut picker_rows = std::collections::HashMap::<String, usize>::new();
    let mut positions = std::collections::HashMap::<(usize, String), usize>::new();
    let mut add = |machine: &str, label: &str, r: &ApiAccountRow| {
        let id = if r.id.trim().is_empty() { DEFAULT_ID.to_string() } else { r.id.trim().to_string() };
        let on = OnMachine {
            machine: machine.to_string(),
            label: label.to_string(),
            state: state_of(r),
            folders: r.folders.clone(),
        };
        let provider = Agent::known(r.agent.as_deref());
        let index = if reading {
            rows.iter().position(|(x, ms)| {
                x.id == id
                    && Agent::known(x.agent.as_deref()) == provider
                    && (ms[0].machine == machine
                        || (provider != Some(Agent::Codex)
                            && id != DEFAULT_ID
                            && x.auth.as_deref() == Some("api_key")
                            && r.auth.as_deref() == Some("api_key")))
            })
        } else {
            picker_rows.get(&id).copied()
        };
        let key = (index.unwrap_or(rows.len()), machine.to_string());
        match index {
            Some(i) => {
                let (x, ms) = &mut rows[i];
                merge(x, r);
                match positions.get(&key).and_then(|j| ms.get_mut(*j)) {
                    Some(m) => {
                        if m.state == State::Unknown {
                            m.state = on.state;
                        }
                        for f in on.folders {
                            if !m.folders.contains(&f) {
                                m.folders.push(f);
                            }
                        }
                    }
                    None => {
                        positions.insert(key, ms.len());
                        ms.push(on);
                    }
                }
            }
            None => {
                let mut x = r.clone();
                if !reading {
                    picker_rows.insert(id.clone(), rows.len());
                }
                positions.insert(key, 0);
                x.id = id;
                rows.push((x, vec![on]));
            }
        }
    };
    // The listing first: it carries sign-in states.
    if let Some(l) = src.listed {
        for m in &l.machines {
            let label = m.label.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| m.machine.clone());
            for r in &m.accounts {
                add(&m.machine, &label, r);
            }
        }
    }
    for m in src.machines {
        for r in &m.accounts {
            add(&m.name, &m.label, r);
        }
    }
    if !rows.iter().any(|(r, _)| r.id == DEFAULT_ID) {
        let ms = src
            .machines
            .iter()
            .map(|m| OnMachine {
                machine: m.name.clone(),
                label: m.label.clone(),
                state: State::Unknown,
                folders: Vec::new(),
            })
            .collect();
        rows.insert(
            0,
            (
                ApiAccountRow {
                    id: DEFAULT_ID.into(),
                    name: "Default".into(),
                    default: Some(true),
                    agent: Some("claude".into()),
                    ..Default::default()
                },
                ms,
            ),
        );
    }
    // Compare verified sign-ins only after building each machine's complete reading.
    if reading {
        for (row, machines) in &mut rows {
            if row.id == DEFAULT_ID
                && let Some(sample) =
                    src.default_usage.filter(|u| machines.iter().any(|m| u.machine.as_ref() == Some(&m.machine)))
                && row.usage.as_ref().is_none_or(|old| old.usage_id == sample.usage_id && old.at < sample.at)
            {
                row.usage = Some(sample.clone());
            }
        }
    }
    let split = reading && rows.iter().filter(|(r, _)| r.id == DEFAULT_ID).count() > 1;
    let sessions: Vec<&Session> = src.machines.iter().flat_map(|m| m.sessions.iter()).filter(|s| !s.is_acp()).collect();
    let mut out: Vec<_> = rows
        .into_iter()
        // (one of a provider this app doesn't know isn't Claude's, so it isn't listed)
        .filter(|(r, _)| Agent::known(r.agent.as_deref()).is_some())
        .map(|(r, ms)| {
            let default = r.id == DEFAULT_ID || r.default == Some(true);
            // Silk Compute is a Claude Code account on Silk's API: its row says so by its endpoint.
            let silk = r.endpoint.as_ref().and_then(|e| e.preset.as_deref()) == Some("silk");
            let agent = if silk { Agent::Silk } else { Agent::parse(r.agent.as_deref()) };
            let api_key = r.auth.as_deref() == Some("api_key");
            let usage = if default && !reading {
                src.default_usage.or(r.usage.as_ref())
            } else if r.id == DEFAULT_ID && !split && src.default_usage.is_some_and(|u| u.machine.is_none()) {
                r.usage.as_ref().or(src.default_usage)
            } else {
                r.usage.as_ref()
            };
            let plan = r
                .plan
                .as_deref()
                .and_then(plan_short)
                .or_else(|| usage.and_then(|u| u.plan.as_deref()).and_then(plan_short))
                .filter(|_| !api_key || agent == Agent::Silk);
            // Signed in anywhere: the account's state is the best one across machines.
            let state = state_across(&ms, api_key);
            let metered = r.metered == Some(true) || usage.is_some_and(|u| u.metered == Some(true));
            // Claude Code on another API that is not Silk's (a custom endpoint): Switchboard reads no usage from it,
            // so it has no windows to wait for, and its report's "no balance" is no failure.
            let quiet = metered && agent != Agent::Silk;
            let fallback = if reading {
                r.id == DEFAULT_ID && !split && usage.is_none_or(|u| u.limits.is_empty())
            } else {
                default
            };
            let mut windows = if quiet { Vec::new() } else { windows_of(&r, usage, agent, fallback, src.plan, now) };
            if reading
                && !metered
                && let Some(u) = usage
            {
                for w in &mut windows {
                    let kind = match w.kind {
                        WinKind::Five => "session",
                        WinKind::Week => "weekly_all",
                        _ => continue,
                    };
                    if let Some(limit) = u.limits.iter().find(|l| l.kind == kind) {
                        let measured = r.limits.as_ref().and_then(|l| l.updated);
                        let expired = limit.reset.is_some_and(|t| t <= now && measured.is_none_or(|at| at < t));
                        if expired || (u.at.is_some() && u.at >= measured) {
                            w.reset = limit.reset;
                            w.pct = limit.pct.filter(|_| limit.reset.is_none_or(|t| t > now));
                            w.absent = false;
                            if w.kind == WinKind::Week {
                                w.pace = week_pace(w.reset, now);
                            }
                        }
                        if limit.reset == w.reset && limit.pct == w.pct {
                            w.sub = usage_note(limit, now, agent.name(), w.pct);
                        } else if w.pct.is_none() {
                            w.sub = Some("Not available right now".into());
                        }
                    }
                }
            }
            let balance = r
                .balance
                .as_ref()
                .and_then(|b| b.credits)
                .map(|c| format!("${c:.2}"))
                .or_else(|| usage.and_then(|u| u.balance.map(|b| crate::api::money(b, u.currency.as_deref()))))
                .or_else(|| usage.and_then(|u| u.credits.as_ref()).and_then(|c| c.text()));
            let models = r
                .models
                .iter()
                .filter(|m| !m.id.trim().is_empty())
                .map(|m| {
                    let label = m.label.as_deref().map(str::trim).filter(|l| !l.is_empty()).unwrap_or(&m.id);
                    (m.id.clone(), label.to_string())
                })
                .collect();
            let mine = sessions
                .iter()
                .filter(|s| account_of(s) == r.id && (!reading || ms.iter().any(|m| m.machine == s.machine)));
            let running = mine.clone().filter(|s| s.alive && matches!(s.activity, Activity::Working)).count() as u32;
            let held = mine.filter(|s| s.alive && matches!(s.activity, Activity::Held)).count() as u32;
            let any_hit = windows.iter().any(|w| w.hit(now));
            let name = if r.name.trim().is_empty() {
                if default { "Default".into() } else { r.id.clone() }
            } else {
                r.name.trim().to_string()
            };
            let identity = usage
                .filter(|_| reading && matches!(agent, Agent::Codex | Agent::Claude) && !api_key && state.ok())
                .and_then(|u| u.usage_id.clone());
            (
                Account {
                    color: Color::parse(r.color.as_deref(), default),
                    id: r.id.clone(),
                    name,
                    agent,
                    default,
                    api_key,
                    plan,
                    state,
                    windows,
                    balance,
                    running,
                    waiting: if any_hit { held } else { 0 },
                    folders: r.folders.clone(),
                    machines: ms,
                    week_cost: r.week_cost,
                    metered,
                    models,
                    model_rows: r.models.iter().filter(|m| !m.id.trim().is_empty()).cloned().collect(),
                    models_note: r.models_note.clone().filter(|n| !n.trim().is_empty()),
                    usage_error: usage
                        .filter(|u| u.at.is_none() && !quiet)
                        .and_then(|u| u.error.as_deref())
                        .map(str::trim)
                        .filter(|e| !e.is_empty())
                        .map(str::to_string),
                    refresh_error: usage
                        .filter(|u| u.at.is_some() && !quiet)
                        .and_then(|u| u.error.as_deref())
                        .map(str::trim)
                        .filter(|e| !e.is_empty())
                        .map(str::to_string),
                    usage_at: [usage.and_then(|u| u.at), r.limits.as_ref().and_then(|l| l.updated)]
                        .into_iter()
                        .flatten()
                        .max_by(f64::total_cmp)
                        .or(if fallback { src.plan.updated } else { None }),
                    listed: true,
                },
                identity,
            )
        })
        .filter(|(a, _)| a.agent.shown())
        .collect();
    out.sort_by(|(a, _), (b, _)| {
        a.agent.cmp(&b.agent).then(b.default.cmp(&a.default)).then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

fn plan_left(used: f64) -> String {
    let left = (100.0 - used).max(0.0);
    if left > 0.0 && left < 0.5 {
        "<1% of the plan left".into()
    } else {
        format!("{}% of the plan left", left.round() as i64)
    }
}

fn windows_of(
    r: &ApiAccountRow,
    usage: Option<&ApiAccount>,
    agent: Agent,
    default: bool,
    plan: &Plan,
    now: f64,
) -> Vec<Win> {
    let live = |p: Option<f64>, reset: Option<f64>| p.filter(|_| reset.is_none_or(|x| x > now));
    match agent {
        Agent::Gemini => {
            let t = r.today.clone().unwrap_or_default();
            let pct = t.used.zip(t.cap).filter(|(_, c)| *c > 0.0).map(|(u, c)| (u / c * 100.0).clamp(0.0, 100.0));
            let sub = t.used.zip(t.cap).map(|(u, c)| {
                format!("{} of {} today, estimate", thousands(u.round() as i64), thousands(c.round() as i64))
            });
            vec![Win { kind: WinKind::Today, pct, absent: false, reset: None, pace: None, sub, group: None }]
        }
        Agent::Silk => {
            // The report (/v1/balance): a plan, when one is active, with what is left of it and when it renews.
            if let Some(u) = usage.filter(|u| u.metered == Some(true)) {
                let on = u.plan_active == Some(true);
                let pct = live(u.plan_used_pct.filter(|_| on), u.resets_at);
                let sub = if !on {
                    Some("No plan active".to_string())
                } else if u.resets_at.is_some_and(|t| t <= now) {
                    Some("Not available right now".to_string())
                } else if u.plan_remaining == Some(0.) {
                    Some(format!(
                        "{} of the plan left. Chats use credits until the plan renews.",
                        crate::api::money(0., u.currency.as_deref())
                    ))
                } else {
                    u.plan_remaining
                        .map(|v| format!("{} of the plan left", crate::api::money(v, u.currency.as_deref())))
                        .or_else(|| pct.map(plan_left))
                };
                return vec![Win {
                    kind: WinKind::Plan,
                    pct,
                    absent: !on,
                    reset: u.resets_at.filter(|t| on && *t > now),
                    pace: None,
                    sub,
                    group: None,
                }];
            }
            let b = r.balance.clone().unwrap_or_default();
            let pct = live(b.plan_used, b.plan_reset);
            vec![Win {
                kind: WinKind::Plan,
                pct,
                absent: false,
                reset: b.plan_reset,
                pace: None,
                sub: pct.map(plan_left),
                group: None,
            }]
        }
        _ => {
            let (five, five_r, week, week_r, no_five) = if default && r.limits.is_none() {
                (plan.five_hour, plan.five_hour_reset, plan.week, plan.week_reset, plan.five_unreported(now))
            } else {
                let mut l = r.limits.clone().unwrap_or_default();
                // No limits on the row: the account's own report has them (session = 5 hours, weekly_all = week).
                if let Some(u) = usage.filter(|_| l.five_hour.is_none() && l.seven_day.is_none()) {
                    let find = |k: &str| u.limits.iter().find(|x| x.kind == k);
                    if let Some(x) = find("session") {
                        (l.five_hour, l.five_hour_reset) = (x.pct, x.reset);
                    }
                    if let Some(x) = find("weekly_all") {
                        (l.seven_day, l.seven_day_reset) = (x.pct, x.reset);
                    }
                }
                let no_five = l.no_five == Some(true)
                    || r.no_five_hour == Some(true)
                    || usage.is_some_and(|u| u.no_session == Some(true))
                    || (agent == Agent::Codex && l.five_hour.is_none());
                (l.five_hour, l.five_hour_reset, l.seven_day, l.seven_day_reset, no_five)
            };
            vec![
                Win {
                    kind: WinKind::Five,
                    pct: live(five, five_r),
                    absent: no_five && five.is_none(),
                    reset: five_r,
                    pace: None,
                    sub: None,
                    group: None,
                },
                Win {
                    kind: WinKind::Week,
                    pct: live(week, week_r),
                    absent: false,
                    reset: week_r,
                    pace: week_pace(week_r, now),
                    sub: None,
                    group: None,
                },
            ]
        }
    }
}

fn usage_note(r: &crate::api::ApiLimit, now: f64, provider: &str, pct: Option<f64>) -> Option<String> {
    if pct.is_none() {
        return Some("Not available right now".into());
    }
    if let Some(at) = r.previous_at {
        return Some(format!("Last reading: {} ago", fmt::until((now - at).max(0.))));
    }
    r.added_at.map(|at| format!("{provider} reported lower usage at {}.", fmt::time(at)))
}

/// Converts an Antigravity usage report (`machines[].antigravity.usage`) into windows, keeping "Gemini Models"
/// and "Claude and GPT models" apart. Each group keeps its own 5h and Week meters.
pub fn agy_windows(usage: Option<&ApiAccount>, now: f64) -> Vec<Win> {
    let Some(u) = usage else { return Vec::new() };
    let live = |p: Option<f64>, reset: Option<f64>| p.filter(|_| reset.is_none_or(|x| x > now));
    let mut out: Vec<Win> = u
        .limits
        .iter()
        .filter_map(|r| {
            let kind = match r.kind.as_str() {
                "session_scoped" => WinKind::Five,
                "weekly_scoped" => WinKind::Week,
                _ => return None,
            };
            let group = r.label.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
            let pace = if kind == WinKind::Week { week_pace(r.reset, now) } else { None };
            let pct = live(r.pct, r.reset);
            let sub = usage_note(r, now, "Google", pct);
            Some(Win { kind, pct, absent: false, reset: r.reset.filter(|t| *t > now), pace, sub, group })
        })
        .collect();
    let group_rank = |g: Option<&str>| match g {
        Some("Gemini Models") => 0u8,
        Some("Claude and GPT models") => 1,
        Some(_) => 2,
        None => 3,
    };
    let kind_rank = |k: WinKind| if k == WinKind::Five { 0u8 } else { 1 };
    out.sort_by(|a, b| {
        group_rank(a.group.as_deref())
            .cmp(&group_rank(b.group.as_deref()))
            .then(a.group.cmp(&b.group))
            .then(kind_rank(a.kind).cmp(&kind_rank(b.kind)))
    });
    out
}

/// One row per computer for each enabled ACP agent (Antigravity, OpenCode, GitHub Copilot) that is installed there,
/// for the usage panel and header chip warning. Not-installed agents are skipped; installed signed-out agents say so.
pub fn acp_rows(machines: &[Machine], enabled: impl Fn(Agent) -> bool, now: f64) -> Vec<Account> {
    let mut out = Vec::new();
    for agent in Agent::ACP {
        if !enabled(agent) {
            continue;
        }
        for m in machines {
            let Some(a) = m.acp(agent) else { continue };
            let state = match a.state() {
                crate::talk::AgyState::Missing => continue,
                crate::talk::AgyState::Ready if a.signed_in == Some(false) => State::SignedOut,
                crate::talk::AgyState::Ready => State::SignedIn,
                crate::talk::AgyState::SignedOut => State::SignedOut,
                crate::talk::AgyState::Old => {
                    State::Error(a.why_not(agent, &m.label).unwrap_or_else(|| format!("{} is too old.", agent.name())))
                }
                crate::talk::AgyState::Unknown => State::Unknown,
            };
            let usage = (agent == Agent::Antigravity && state == State::SignedIn).then_some(()).and(a.usage.as_ref());
            let windows = if agent == Agent::Antigravity { agy_windows(usage, now) } else { Vec::new() };
            let running = m
                .sessions
                .iter()
                .filter(|s| s.acp() == Some(agent) && s.alive && matches!(s.activity, Activity::Working))
                .count() as u32;
            let waiting = m
                .sessions
                .iter()
                .filter(|s| s.acp() == Some(agent) && s.alive && matches!(s.activity, Activity::Held))
                .count() as u32;
            let any_hit = windows.iter().any(|w| w.hit(now));
            out.push(Account {
                id: format!("{}{}:{}", ACP_FOCUS, agent.key(), m.name),
                name: m.label.clone(),
                agent,
                color: Color::Named(5),
                default: false,
                api_key: false,
                plan: None,
                state: state.clone(),
                windows,
                balance: None,
                running,
                waiting: if any_hit { waiting } else { 0 },
                folders: Vec::new(),
                machines: vec![OnMachine {
                    machine: m.name.clone(),
                    label: m.label.clone(),
                    state,
                    folders: Vec::new(),
                }],
                week_cost: None,
                metered: false,
                models: Vec::new(),
                model_rows: Vec::new(),
                models_note: a.models_note.clone(),
                usage_error: usage
                    .filter(|u| u.at.is_none())
                    .and_then(|u| u.error.as_deref())
                    .map(str::trim)
                    .filter(|e| !e.is_empty())
                    .map(str::to_string),
                refresh_error: usage
                    .filter(|u| u.at.is_some())
                    .and_then(|u| u.error.as_deref())
                    .map(str::trim)
                    .filter(|e| !e.is_empty())
                    .map(str::to_string),
                usage_at: usage.and_then(|u| u.at),
                listed: true,
            });
        }
    }
    out
}

/// A read-only total and the original, separately addressable logins.
pub struct UsageGroup {
    pub row: Account,
    pub members: Vec<Account>,
}

impl UsageGroup {
    pub fn matches(&self, key: &str) -> bool {
        self.members.iter().any(|a| usage_key(a) == key)
    }
}

pub fn usage_key(a: &Account) -> String {
    if (a.agent == Agent::Codex || a.id == DEFAULT_ID || (a.agent == Agent::Claude && !a.api_key))
        && let Some(m) = a.machines.first()
    {
        format!("{}:{}", a.id, m.machine)
    } else {
        a.id.clone()
    }
}

pub fn usage_groups(src: &Sources, enabled: impl Fn(Agent) -> bool, now: f64) -> Vec<UsageGroup> {
    let mut rows = build_rows(src, now, true);
    for a in acp_rows(src.machines, enabled, now) {
        let identity = src
            .machines
            .iter()
            .find(|m| m.name == a.machines[0].machine)
            .and_then(|m| m.acp(a.agent))
            .and_then(|x| x.usage.as_ref())
            .filter(|_| a.agent == Agent::Antigravity && a.state == State::SignedIn)
            .and_then(|u| u.usage_id.clone());
        rows.push((a, identity));
    }
    let mut groups: Vec<UsageGroup> = Vec::new();
    let mut seen = std::collections::BTreeMap::new();
    for (a, identity) in rows {
        let key = identity.filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()));
        let index = key.map(|k| *seen.entry((a.agent, k)).or_insert(groups.len()));
        if let Some(g) = index.and_then(|i| groups.get_mut(i)) {
            let row = &mut g.row;
            let quality = |r: &Account| {
                (
                    r.usage_windows().any(|w| w.pct.is_some()) || r.balance.is_some(),
                    r.refresh_error.is_none() && r.usage_error.is_none(),
                )
            };
            if a.usage_at > row.usage_at || (a.usage_at == row.usage_at && quality(&a) > quality(row)) {
                row.usage_at = a.usage_at;
                row.windows = a.windows.clone();
                row.plan = a.plan.clone();
                row.balance = a.balance.clone();
                row.refresh_error = a.refresh_error.clone();
                row.usage_error = a.usage_error.clone();
            }
            row.running += a.running;
            row.waiting += a.waiting;
            for m in &a.machines {
                if !row.machines.iter().any(|x| x.machine == m.machine) {
                    row.machines.push(m.clone());
                }
            }
            let name = a.usage_name();
            if a.agent == Agent::Codex && name != "Codex" && !g.members.iter().any(|x| x.usage_name() == name) {
                if row.name == "Codex" {
                    row.name = name;
                } else {
                    row.name.push_str(&format!(" / {name}"));
                }
            }
            g.members.push(a);
        } else {
            let mut row = a.clone();
            row.name = a.usage_name();
            groups.push(UsageGroup { row, members: vec![a] });
        }
    }
    groups
}

/// Keys here are only for matching focus and rendering, never for a command.
pub fn usage_list(groups: &[UsageGroup], focus: Option<&str>) -> Vec<Account> {
    groups
        .iter()
        .map(|g| {
            let mut row = g.row.clone();
            row.id = focus
                .filter(|f| g.matches(f))
                .map(str::to_owned)
                .unwrap_or_else(|| usage_key(g.members.first().unwrap_or(&g.row)));
            row
        })
        .collect()
}

pub fn thousands(n: i64) -> String {
    let d = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// The account a chat runs on; the default one when no chat is in focus. A chat whose account is not in the list
/// (removed, hidden, or not read yet) has none: it is never shown as the default's.
pub fn focused<'a>(accts: &'a [Account], focus: Option<&str>) -> Option<&'a Account> {
    match focus.map(str::trim).filter(|f| !f.is_empty()) {
        Some(f) => accts.iter().find(|a| a.id == f),
        None => accts.iter().find(|a| a.default).or(accts.first()),
    }
}

/// The account a New chat starts on: the one picked in the sheet while it is still listed, else the folder's tie,
/// else the default.
pub fn start_account<'a>(accts: &'a [Account], picked: Option<&str>, folder: Option<&str>) -> Option<&'a Account> {
    picked
        .and_then(|id| accts.iter().find(|a| a.id == id))
        .or_else(|| folder.and_then(|f| tied(accts, f)))
        .or_else(|| focused(accts, None))
}

/// Whether `model` can go with a chat on `a`. An account on its own API takes only the models it lists; a Claude
/// plan account takes none of those (a model of another account's API means nothing to Anthropic's).
pub fn model_fits(accts: &[Account], a: &Account, model: &str) -> bool {
    if model.is_empty() || a.agent == Agent::Codex {
        return true;
    }
    if a.metered {
        return a.models.iter().any(|m| m.0 == model);
    }
    !accts.iter().filter(|x| x.metered).any(|x| x.models.iter().any(|m| m.0 == model))
}

/// Whether `name` is taken on `machine`: the helper checks names per computer, and the same account on a second
/// computer is added there with the same name.
pub fn name_taken(accts: &[Account], name: &str, machine: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && accts.iter().any(|a| a.name.eq_ignore_ascii_case(name) && a.machines.iter().any(|m| m.machine == machine))
}

/// A stand-in for a chat's account that is not in the list: its id, its state not known, nothing read.
pub fn unlisted(id: &str) -> Account {
    Account {
        id: id.to_string(),
        name: id.to_string(),
        agent: Agent::Claude,
        color: Color::Named(5),
        default: false,
        api_key: false,
        plan: None,
        state: State::Unknown,
        windows: Vec::new(),
        balance: None,
        running: 0,
        waiting: 0,
        folders: Vec::new(),
        machines: Vec::new(),
        week_cost: None,
        metered: false,
        models: Vec::new(),
        model_rows: Vec::new(),
        models_note: None,
        usage_error: None,
        refresh_error: None,
        usage_at: None,
        listed: false,
    }
}

/// What the header chip says after the account's name.
#[derive(Debug, Clone, PartialEq)]
pub enum ChipBody {
    /// Its windows as meters (Claude: 5h and Week; Codex: Week; Gemini: Today; Silk: balance then Plan).
    Windows,
    /// "Limit, back Fri 2pm", in the alarm style.
    Limit(String),
    SignedOut,
    /// Not installed, no key, key refused, an error: the state word in the alarm style.
    Alarm(String),
    /// Signed in with no numbers yet.
    Checking,
    /// The chat's account is not in the list (removed, or not read yet): its id, and nothing else is known.
    Unlisted,
}

/// Another account beside the main one in the chip, with warnings first.
#[derive(Debug, Clone, PartialEq)]
pub struct Other {
    pub id: String,
    pub name: String,
    pub runs: Runs,
    pub color: Color,
    pub value: String,
    pub limit: bool,
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chip {
    pub who: Account,
    pub body: ChipBody,
    pub others: Vec<Other>,
}

impl Chip {
    /// True when the focused account OR any other account is at its limit or in an alarm state.
    pub fn alarm(&self) -> bool {
        matches!(self.body, ChipBody::Limit(_) | ChipBody::Alarm(_)) || self.others.iter().any(|o| o.limit)
    }
    /// True when any account is close to its limit (80% or higher) and none is at 100% yet.
    pub fn warn(&self) -> bool {
        !self.alarm()
            && (self.who.windows.iter().any(|w| !w.absent && matches!(w.tone(), Tone::Warn))
                || self.others.iter().any(|o| matches!(o.tone, Tone::Warn)))
    }
    /// What a screen reader says for it, and its tooltip: the providers' names are nowhere else in it.
    pub fn label(&self) -> String {
        let also: Vec<String> =
            self.others.iter().map(|o| format!("{} ({}) {}", o.name, o.runs.name(), o.value)).collect();
        let also = if also.is_empty() { String::new() } else { format!(" Also {}.", also.join(", ")) };
        if self.who.agent.is_acp() {
            let (agent, name) = (self.who.agent.name(), &self.who.name);
            // (its row is named after the computer; one that isn't listed has only the agent's name)
            let on = if name == agent { String::new() } else { format!(" on {name}") };
            return format!("This chat runs on {agent}{on}.{also} Open usage");
        }
        if self.body == ChipBody::Unlisted {
            return format!("This chat runs on {}, an account not in the list.{also} Open usage", self.who.name);
        }
        let (who, plan) = (&self.who, self.who.plan_short());
        format!("This chat runs on {} ({}), {plan}.{also} Open usage", who.name, who.runs().name())
    }
}

/// Before the agent's key, in place of an account's id: the chat in focus runs on an agent that has no accounts here.
pub const ACP_FOCUS: &str = "acp:";

pub fn chip(accts: &[Account], focus: Option<&str>, now: f64) -> Option<Chip> {
    let (who, listed) = match focused(accts, focus) {
        Some(a) => (a.clone(), true),
        None => (unlisted(focus.map(str::trim).filter(|f| !f.is_empty())?), false),
    };
    // (these have no accounts, so they are never in the list)
    let who = match Agent::known(Some(
        who.id.strip_prefix(ACP_FOCUS).map_or(who.id.as_str(), |f| f.split(':').next().unwrap_or(f)),
    ))
    .filter(|a| !listed && a.is_acp())
    {
        Some(agent) => Account { name: agent.name().into(), agent, ..who },
        None => who,
    };
    let body = match &who.state {
        _ if !listed => ChipBody::Unlisted,
        State::SignedOut => ChipBody::SignedOut,
        s if s.alarm() => ChipBody::Alarm(s.word().to_string()),
        _ => match who.limit_words(now) {
            Some(l) => ChipBody::Limit(l),
            None if who.checking() => ChipBody::Checking,
            None => ChipBody::Windows,
        },
    };
    let mut others: Vec<Other> = accts
        .iter()
        .filter(|a| a.id != who.id && a.state.ok())
        .filter_map(|a| {
            let limit = a.limit(now).is_some();
            let near = a.near_limit(now);
            if !limit
                && !near
                && a.running == 0
                && (!listed || (a.balance.is_none() && a.usage_windows().all(|w| w.pct.is_none())))
            {
                return None;
            }
            let best = a.hottest(now);
            let value = if limit {
                "Limit".into()
            } else if a.agent == Agent::Silk && a.balance.is_some() {
                a.balance.clone().unwrap_or_default()
            } else {
                best.map(|w| w.value()).unwrap_or_else(|| "--".into())
            };
            Some(Other {
                id: a.id.clone(),
                name: a.name.clone(),
                runs: a.runs(),
                color: a.color,
                value,
                limit,
                tone: if limit { Tone::Bad } else { best.map(|w| w.tone()).unwrap_or(Tone::Ok) },
            })
        })
        .collect();
    // Keep warnings visible when the header only has room for a few entries.
    others.sort_by_key(|o| (!o.limit, !matches!(o.tone, Tone::Warn)));
    Some(Chip { who, body, others })
}

/// The popover's rows: the focused account first, then the rest in their order. A chat on an account not in the
/// list puts the default first, untagged (see `focus_listed`).
pub fn popover_order<'a>(accts: &'a [Account], focus: Option<&str>) -> Vec<&'a Account> {
    let first = focused(accts, focus).or_else(|| focused(accts, None)).map(|a| a.id.clone());
    let mut v: Vec<&Account> = accts.iter().collect();
    v.sort_by_key(|a| Some(&a.id) != first.as_ref());
    v
}

/// A chat is in focus and its account is in the list: the popover's first row is tagged "This chat".
pub fn focus_listed(accts: &[Account], focus: Option<&str>) -> bool {
    focus.is_some_and(|f| focused(accts, Some(f)).is_some())
}

/// "1 on this Mac", "5 accounts".
pub fn count_words(n: usize) -> String {
    if n == 1 { "1 account".into() } else { format!("{n} accounts") }
}

/// The profile a New chat in `folder` opens on: the account tied to it, if any.
pub fn tied<'a>(accts: &'a [Account], folder: &str) -> Option<&'a Account> {
    // max_by_key keeps the last equal match. The helper keeps the first.
    accts.iter().rev().filter_map(|a| a.tie_len(folder).map(|n| (n, a))).max_by_key(|(n, _)| *n).map(|(_, a)| a)
}

/// A usage report's plan, for the default account when there is no report yet.
pub fn default_plan_name(u: Option<&ApiAccount>) -> Option<String> {
    usage::plan_name(u)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: f64 = 1_800_000_000.0;

    fn machine(name: &str, accounts: serde_json::Value) -> Machine {
        Machine {
            name: name.into(),
            label: name.to_uppercase(),
            form: None,
            os: None,
            online: Some(true),
            slow: None,
            error: None,
            updated: None,
            root: String::new(),
            home_work: None,
            root_label: String::new(),
            sessions: vec![],
            replaced: vec![],
            mem: None,
            can: None,
            has_caps: false,
            features: vec![],
            agent_features: Default::default(),
            chrome: None,
            computer_use: None,
            antigravity: None,
            opencode: None,
            copilot: None,
            agent_setup: Default::default(),
            chrome_pref: false,
            setup: vec![],
            accounts: serde_json::from_value(accounts).unwrap(),
        }
    }

    fn plan() -> Plan {
        Plan {
            week: Some(58.0),
            week_reset: Some(NOW + 3.0 * 86400.0),
            five_hour: Some(34.0),
            five_hour_reset: Some(NOW + 7800.0),
            ..Default::default()
        }
    }

    fn build_from(ms: &[Machine], usage: Option<&ApiAccount>) -> Vec<Account> {
        let p = plan();
        build(&Sources { machines: ms, listed: None, plan: &p, default_usage: usage }, NOW)
    }

    #[test]
    fn a_home_folder_is_compared_as_a_tilde() {
        for (from, to) in [
            ("/Users/you/web", "~/web"),
            ("/users/you", "~"),
            ("/home/you/web/app/", "~/web/app"),
            ("C:\\Users\\you\\web", "~/web"),
            ("c:/users/you", "~"),
            // Not a home folder: left as they are.
            ("/Users", "/Users"),
            ("/srv/users/you", "/srv/users/you"),
            ("/usersold/you/web", "/usersold/you/web"),
            ("C:/home/you", "C:/home/you"),
            ("D:/Users/you", "D:/Users/you"),
            ("~/web", "~/web"),
            ("", ""),
        ] {
            assert_eq!(norm_folder(from), to, "{from}");
        }
    }

    #[test]
    fn with_no_registry_there_is_one_default_account_on_the_machine_plan() {
        let ms = [machine("desk", json!([]))];
        let u = ApiAccount { plan: Some("max".into()), ..Default::default() };
        let a = build_from(&ms, Some(&u));
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].id, "default");
        assert_eq!(a[0].plan_short(), "Max");
        assert_eq!(a[0].windows[0].value(), "34%");
        assert_eq!(a[0].windows[1].value(), "58%");
        assert!(a[0].windows[1].pace.is_some());
        let c = chip(&a, None, NOW).unwrap();
        assert_eq!(c.body, ChipBody::Windows);
        assert!(c.others.is_empty(), "one account: nothing beside it");
        assert!(!a[0].default_tag(), "a default named Default needs no tag");
    }

    #[test]
    fn reconnect_resolves_equal_labels_only_inside_the_current_scope() {
        let directory = |prefix: &str, count: usize| {
            let fleet: Vec<_> = (0..count)
                .map(|n| {
                    machine(
                        &format!("{prefix}{n}"),
                        json!([
                            {"id":format!("{prefix}-work"),"name":"Work","signed_in":true}
                        ]),
                    )
                })
                .collect();
            build_from(&fleet, None)
        };
        let first = directory("a", 3000);
        let picked = start_account(&first, Some("a-work"), None).unwrap();
        assert_eq!(picked.machines.len(), 3000);
        let second = directory("b", 3);
        let next = start_account(&second, Some(&picked.id), None).unwrap();
        assert!(next.default, "a missing ID must not pick a namesake");
        let next = start_account(&second, Some("b-work"), None).unwrap();
        assert_eq!(next.id, "b-work");
        assert!(next.machines.iter().all(|m| m.machine.starts_with('b')));
        let back = directory("a", 1);
        assert_eq!(start_account(&back, Some("a-work"), None).unwrap().machines.len(), 1);
    }

    #[test]
    fn rows_from_two_machines_are_one_account_with_the_newest_limits() {
        let ms = [
            machine(
                "desk",
                json!([{"id":"default","name":"Personal","default":true},
                       {"id":"work","name":"Work","color":"#6b4fd8","limits":{"seven_day":40,"seven_day_reset":NOW+86400.0,"updated":NOW-600.0}}]),
            ),
            machine(
                "tower",
                json!([{"id":"work","name":"Work","signed_in":true,"limits":{"seven_day":44,"seven_day_reset":NOW+86400.0,"updated":NOW-60.0}}]),
            ),
        ];
        let a = build_from(&ms, None);
        assert_eq!(a.len(), 2);
        let w = a.iter().find(|a| a.id == "work").unwrap();
        assert_eq!(w.main().unwrap().value(), "44%");
        assert_eq!(w.state, State::SignedIn);
        assert_eq!(w.machines.len(), 2);
        assert_eq!(w.color, Color::Named(1));
        assert_eq!(a[0].name, "Personal", "the default comes first");
        assert!(a[0].default_tag());
    }

    #[test]
    fn signed_in_is_said_only_when_a_computer_said_so() {
        let a = build_from(
            &[machine(
                "studio",
                json!([{"id":"work","name":"Work"}, {"id":"key","name":"Key","auth":"api_key","has_key":true}]),
            )],
            None,
        );
        let word = |id: &str| {
            let a = a.iter().find(|x| x.id == id).unwrap();
            assert!(a.state.ok(), "it isn't said to be broken");
            assert_eq!(a.word(), a.word_on(&a.machines[0]), "one page doesn't say both");
            a.word_on(&a.machines[0])
        };
        assert_eq!((word("work"), word("key")), ("Not known yet".into(), "Uses an API key".into()));
    }

    #[test]
    fn a_computer_with_only_the_default_account_says_how_it_is() {
        use State::{NotInstalled, SignedIn, SignedOut, Unknown};
        // studio's list and what each computer said, to the whole account and its computers
        let all = |studio: serde_json::Value, said: &[(&str, State)]| {
            let mut a = build_from(&[machine("studio", studio), machine("laptop", json!([]))], None);
            fill_told(&mut a, said.iter().map(|(m, s)| (m.to_string(), m.to_string(), s.clone())).collect());
            let a = a.into_iter().find(|a| a.id == DEFAULT_ID).unwrap();
            (a.state, a.machines.into_iter().map(|m| (m.machine, m.state)).collect::<Vec<_>>())
        };
        let on = |s: State, l: State| vec![("studio".to_string(), s), ("laptop".to_string(), l)];
        // only the default account everywhere
        for (s, l, whole) in [
            (Unknown, Unknown, Unknown),
            (SignedIn, Unknown, SignedIn),
            (SignedOut, Unknown, SignedOut),
            (SignedOut, SignedOut, SignedOut),
            (SignedOut, SignedIn, SignedIn),
        ] {
            let said = [("studio", s.clone()), ("laptop", l.clone())];
            assert_eq!(all(json!([]), &said), (whole, on(s, l)));
        }
        // not installed as a whole only when every computer says so (#626)
        for (s, l, whole) in [
            (Unknown, NotInstalled, Unknown),
            (NotInstalled, Unknown, Unknown),
            (NotInstalled, NotInstalled, NotInstalled),
            (SignedOut, NotInstalled, SignedOut),
        ] {
            let said = [("studio", s.clone()), ("laptop", l.clone())];
            assert_eq!(all(json!([]), &said), (whole, on(s, l)));
        }
        // studio lists it beside another account, the laptop has only that one
        let two = json!([{"id":"default","name":"Default","default":true,"signed_in":false},
                         {"id":"work","name":"Work","signed_in":true}]);
        assert_eq!(all(two.clone(), &[("laptop", SignedIn)]), (SignedIn, on(SignedOut, SignedIn)));
        assert_eq!(all(two.clone(), &[("laptop", SignedOut)]), (SignedOut, on(SignedOut, SignedOut)));
        assert_eq!(all(two.clone(), &[("laptop", Unknown)]), (SignedOut, on(SignedOut, Unknown)));
        assert_eq!(all(two, &[("studio", SignedIn)]).1, [("studio".to_string(), SignedOut)], "the list wins");
    }

    #[test]
    fn sign_in_and_sign_out_go_where_they_can_work() {
        use State::{SignedIn, SignedOut, Unknown};
        let (out, sign_in) = ("Sign out", "Sign in");
        // studio, laptop (None: off, and never asked), the whole account, the button and where it goes
        for (studio, laptop, whole, button) in [
            (Some(SignedIn), Some(SignedIn), SignedIn, Some((out, "studio"))),
            (Some(SignedIn), Some(SignedOut), SignedIn, Some((out, "studio"))),
            (Some(SignedIn), Some(Unknown), SignedIn, Some((out, "studio"))),
            (Some(SignedIn), None, SignedIn, Some((out, "studio"))),
            (Some(SignedOut), Some(SignedIn), SignedIn, Some((out, "laptop"))),
            (Some(SignedOut), Some(SignedOut), SignedOut, Some((sign_in, "studio"))),
            (Some(SignedOut), Some(Unknown), SignedOut, Some((sign_in, "studio"))),
            (Some(SignedOut), None, SignedOut, Some((sign_in, "studio"))),
            (Some(Unknown), Some(SignedIn), SignedIn, Some((out, "laptop"))),
            (Some(Unknown), Some(SignedOut), SignedOut, Some((sign_in, "laptop"))),
            (Some(Unknown), Some(Unknown), Unknown, None),
            (Some(Unknown), None, Unknown, None),
            (None, Some(SignedIn), SignedIn, Some((out, "laptop"))),
            (None, Some(SignedOut), SignedOut, Some((sign_in, "laptop"))),
            (None, Some(Unknown), Unknown, None),
            (None, None, Unknown, None),
        ] {
            let mut a = build_from(&[machine("studio", json!([])), machine("laptop", json!([]))], None);
            let said = [("studio", &studio), ("laptop", &laptop)];
            let state = |s: &Option<State>| s.clone().unwrap_or(Unknown);
            fill_told(&mut a, said.map(|(m, s)| (m.into(), m.into(), state(s))).to_vec());
            let on = |m: &str| said.iter().any(|(n, s)| *n == m && s.is_some());
            let got = a[0].sign_button(on);
            let got = got.as_ref().map(|(b, m)| (*b, m.as_str()));
            assert_eq!((a[0].state.clone(), got), (whole, button), "{studio:?} {laptop:?}");
        }
        // It was signed in on the laptop when that went off: nothing can be signed out there now.
        let mut a = build_from(&[machine("studio", json!([])), machine("laptop", json!([]))], None);
        let said = [("studio", SignedOut), ("laptop", SignedIn)];
        fill_told(&mut a, said.map(|(m, s)| (m.into(), m.into(), s)).to_vec());
        assert_eq!(a[0].sign_button(|m| m == "studio"), Some((sign_in, "studio".into())));
        assert_eq!(a[0].sign_button(|_| false), None);
    }

    #[test]
    fn a_problem_on_one_computer_is_named_whichever_is_listed_first() {
        let studio = machine(
            "studio",
            json!([{"id":"work","name":"Work","signed_in":true},
                   {"id":"key","name":"Key","auth":"api_key","has_key":true},
                   {"id":"both","name":"Both","signed_in":false}]),
        );
        let laptop = machine(
            "laptop",
            json!([{"id":"work","name":"Work","signed_in":false,"method":"none"},
                   {"id":"key","name":"Key","auth":"api_key","has_key":false},
                   {"id":"both","name":"Both","agent":"claude","installed":false}]),
        );
        for ms in [[studio.clone(), laptop.clone()], [laptop, studio]] {
            let a = build_from(&ms, None);
            let of = |id: &str| a.iter().find(|x| x.id == id).unwrap();
            let work = of("work");
            assert_eq!(work.state, State::SignedIn, "it works on one of them");
            let [need] = &work.attention()[..] else { panic!("{:?}", work.attention()) };
            assert_eq!((need.machine.as_str(), need.line.as_str()), ("laptop", "Signed out on LAPTOP"));
            assert_eq!(need.button.as_deref(), Some("Sign in on LAPTOP"));
            assert_eq!(work.sign_out_on().iter().map(|m| m.machine.as_str()).collect::<Vec<_>>(), ["studio"]);
            let key = of("key");
            assert!(key.state.ok(), "{:?}", key.state);
            assert_eq!(key.attention()[0].button.as_deref(), Some("Add key on LAPTOP"));
            assert_eq!(key.attention().len(), 1);
            assert_eq!(of("both").state, State::SignedOut);
            assert_eq!(of("both").attention().len(), 2);
        }
    }

    #[test]
    fn an_account_that_may_work_on_a_computer_that_has_not_said_can_be_picked() {
        // (#626) Codex isn't on the laptop, and studio hasn't said how the account is there
        let studio = machine("studio", json!([{"id":"cx","name":"Codex","agent":"codex"}]));
        let laptop = machine("laptop", json!([{"id":"cx","name":"Codex","agent":"codex","installed":false}]));
        for ms in [[studio.clone(), laptop.clone()], [laptop, studio]] {
            let a = build_from(&ms, None);
            let cx = a.iter().find(|x| x.id == "cx").unwrap();
            assert_eq!(cx.state, State::Unknown);
            assert!(cx.state.ok(), "the account menu lets you pick it");
            let [need] = &cx.attention()[..] else { panic!("{:?}", cx.attention()) };
            assert_eq!(
                need.button.as_deref(),
                Some("Get it on LAPTOP"),
                "and what is wrong on the laptop is still said"
            );
        }
    }

    #[test]
    fn states_come_from_the_row() {
        let ms = [machine(
            "desk",
            json!([{"id":"default","name":"Default"},
                   {"id":"a","name":"A","signed_in":false},
                   {"id":"b","name":"B","method":"none"},
                   {"id":"c","name":"C","auth":"api_key","has_key":false},
                   {"id":"d","name":"D","agent":"codex","installed":false,"signed_in":false},
                   {"id":"e","name":"E","auth":"api_key","has_key":true,"signed_in":false,"method":"api_key"},
                   {"id":"f","name":"F","auth":"api_key","signed_in":false}]),
        )];
        let a = build_from(&ms, None);
        let st = |id: &str| a.iter().find(|x| x.id == id).unwrap().state.clone();
        assert_eq!(st("a"), State::SignedOut);
        assert_eq!(st("b"), State::SignedOut);
        assert_eq!(st("c"), State::NoKey);
        assert_eq!(st("d"), State::NotInstalled);
        assert_eq!(st("e"), State::KeyRejected, "its key is kept and refused: there is no sign-in for it");
        assert_eq!(st("f"), State::NoKey);
        let needs = |id: &str| a.iter().find(|x| x.id == id).unwrap().attention()[0].button.clone().unwrap();
        assert_eq!((needs("d").as_str(), needs("e").as_str()), ("Get it on DESK", "Replace key on DESK"));
        assert_eq!(chip(&a, Some("a"), NOW).unwrap().body, ChipBody::SignedOut);
        assert_eq!(chip(&a, Some("c"), NOW).unwrap().body, ChipBody::Alarm("No key".into()));
    }

    #[test]
    fn a_window_at_100_is_the_limit_until_it_resets() {
        let ms = [machine(
            "desk",
            json!([{"id":"default","name":"Personal"},
                   {"id":"work","name":"Work","signed_in":true,
                    "limits":{"five_hour":100,"five_hour_reset":NOW+3900.0,"seven_day":100,"seven_day_reset":NOW+2.0*86400.0}}]),
        )];
        let a = build_from(&ms, None);
        let c = chip(&a, Some("work"), NOW).unwrap();
        assert!(matches!(c.body, ChipBody::Limit(ref s) if s.starts_with("Limit, back ")));
        assert!(c.alarm());
        // Seen from the default account, Work shows beside it as "Limit".
        let c = chip(&a, None, NOW).unwrap();
        assert_eq!(c.who.id, "default");
        assert_eq!(c.others.len(), 1);
        assert_eq!(c.others[0].value, "Limit");
        assert_eq!(c.others[0].tone, Tone::Bad);
        // Past the reset it is not a limit any more.
        let later =
            build(&Sources { machines: &ms, listed: None, plan: &plan(), default_usage: None }, NOW + 3.0 * 86400.0);
        assert!(later.iter().all(|x| x.limit(NOW + 3.0 * 86400.0).is_none()));
    }

    #[test]
    fn codex_has_no_five_hour_window_and_gemini_is_hidden() {
        let ms = [machine(
            "desk",
            json!([{"id":"default","name":"Personal"},
                   {"id":"cx","name":"Codex","agent":"codex","plan":"plus","signed_in":true,
                    "limits":{"seven_day":22,"seven_day_reset":NOW+86400.0}},
                   {"id":"gm","name":"Gemini","agent":"gemini","plan":"AI Pro","signed_in":true,"today":{"used":412,"cap":1500}},
                   {"id":"sk","name":"Silk","agent":"silk","auth":"api_key","has_key":true,"signed_in":true,
                    "balance":{"credits":38.2,"plan_used":39,"plan_reset":NOW+10.0*86400.0}}]),
        )];
        let a = build_from(&ms, None);
        let cx = a.iter().find(|x| x.id == "cx").unwrap();
        assert!(cx.five().unwrap().absent);
        assert_eq!(cx.five().unwrap().line(NOW), "Not on this plan");
        assert_eq!(cx.five().unwrap().value(), "--");
        assert_eq!(cx.plan_short(), "Plus");
        assert!(a.iter().all(|x| x.id != "gm"));
        // A Codex row whose limits are only in its own report, with credits and no session window.
        let ms2 = [machine(
            "desk",
            json!([{"id":"default","name":"Personal"},
                   {"id":"c2","name":"Codex","agent":"codex","no_five_hour":true,"signed_in":true,
                    "usage":{"at":NOW,"plan":"plus","no_session":true,
                             "limits":[{"kind":"weekly_all","pct":40,"reset":NOW+86400.0}],
                             "credits":{"has":true,"unlimited":false,"balance":"2500.0000000000"}}}]),
        )];
        let a2 = build_from(&ms2, None);
        let c2 = a2.iter().find(|x| x.id == "c2").unwrap();
        assert!(c2.five().unwrap().absent);
        assert_eq!(c2.main().unwrap().value(), "40%");
        assert_eq!(c2.balance.as_deref(), Some("2,500 credits"));
        let sk = a.iter().find(|x| x.id == "sk").unwrap();
        assert_eq!(sk.balance.as_deref(), Some("$38.20"));
        assert_eq!(sk.main().unwrap().sub.as_deref(), Some("61% of the plan left"));
        // Silk Compute as #96 sends it: a Claude Code account on Silk's endpoint, metered, with its API's models.
        let ms3 = [machine(
            "desk",
            json!([{"id":"default","name":"Personal"},
                   {"id":"silk","name":"Silk","agent":"claude","auth":"api_key","has_key":true,"signed_in":true,
                    "metered":true,"no_five_hour":true,"endpoint":{"preset":"silk"},
                    "models":[{"id":"kimi-k3","label":"Kimi K3"},{"id":"odd-1"}],
                    "usage":{"at":NOW,"plan":"Silk Compute","metered":true,"no_session":true,"limits":[],
                             "balance":42.5,"currency":"USD","plan_active":true,"plan_remaining":3.75,
                             "resets_at":NOW+3.0*86400.0}}]),
        )];
        let a3 = build_from(&ms3, None);
        let s3 = a3.iter().find(|x| x.id == "silk").unwrap();
        assert_eq!((s3.agent, s3.metered), (Agent::Silk, true));
        assert_eq!((s3.plan_short(), s3.plan_long()), ("Credits".to_string(), "Pays by credit".to_string()));
        assert_eq!(s3.balance.as_deref(), Some("$42.50"));
        assert_eq!(s3.main().unwrap().sub.as_deref(), Some("$3.75 of the plan left"));
        assert_eq!(s3.main().unwrap().reset, Some(NOW + 3.0 * 86400.0));
        assert!(s3.main().unwrap().line(NOW).starts_with("$3.75 left, resets "));
        assert_eq!(s3.models, vec![("kimi-k3".into(), "Kimi K3".into()), ("odd-1".into(), "odd-1".into())]);
        assert_eq!(s3.usage_error, None);
        let mut empty = ms3[0].accounts[1].clone();
        empty.usage.as_mut().unwrap().plan_remaining = Some(0.);
        let windows = windows_of(&empty, empty.usage.as_ref(), Agent::Silk, false, &plan(), NOW);
        assert!(windows[0].sub.as_ref().unwrap().starts_with("$0.00 of the plan left. Chats use credits"));
        assert_eq!(windows[0].reset, Some(NOW + 3. * 86400.));
        // Its balance never read: the reason stands in for "Plan not read yet", until a report comes.
        let ms4 = [machine(
            "desk",
            json!([{"id":"default","name":"Personal"},
                   {"id":"silk","name":"Silk","agent":"claude","auth":"api_key","has_key":true,"signed_in":true,
                    "metered":true,"endpoint":{"preset":"silk"},
                    "usage":{"at":null,"tried":NOW,"error":"Silk Compute could not be reached.","limits":[]}}]),
        )];
        let s4 = build_from(&ms4, None).into_iter().find(|x| x.id == "silk").unwrap();
        assert!(s4.checking());
        assert_eq!(s4.unread_line(), "Silk Compute could not be reached.");
        let ms5 = [machine(
            "desk",
            json!([{"id":"default","name":"Personal"},
                   {"id":"silk","name":"Silk","agent":"claude","auth":"api_key","has_key":true,"signed_in":true,
                    "metered":true,"endpoint":{"preset":"silk"},
                    "usage":{"at":NOW,"tried":NOW,"error":"Silk Compute could not be reached.","balance":5.0}}]),
        )];
        let s5 = build_from(&ms5, None).into_iter().find(|x| x.id == "silk").unwrap();
        assert_eq!(
            (s5.usage_error, s5.balance.as_deref()),
            (None, Some("$5.00")),
            "a later failure keeps the last balance"
        );
        // Grouped by agent in a fixed order.
        let order: Vec<Agent> = a.iter().map(|x| x.agent).collect();
        assert_eq!(order, vec![Agent::Claude, Agent::Codex, Agent::Silk], "Gemini CLI accounts are not shown");
    }

    #[test]
    fn antigravity_only_shows_full_when_nothing_remains() {
        for (pct, value, tone, hit) in
            [(99.6, "99%", Tone::Warn, false), (99.96, "99%", Tone::Warn, false), (100.0, "100%", Tone::Bad, true)]
        {
            let usage = serde_json::from_value(json!({
                "at": NOW,
                "limits": [{"kind": "weekly_scoped", "pct": pct, "label": "Gemini Models"}]
            }))
            .unwrap();
            let windows = agy_windows(Some(&usage), NOW);
            let w = &windows[0];
            assert_eq!(w.value(), value);
            assert!(w.line(NOW).starts_with(value));
            assert_eq!(w.tone(), tone);
            assert_eq!(w.hit(NOW), hit);
        }
    }

    #[test]
    fn meters_turn_amber_at_80_and_red_at_100() {
        assert_eq!(tone(79.0), Tone::Ok);
        assert_eq!(tone(80.0), Tone::Warn);
        assert_eq!(tone(99.4), Tone::Warn);
        assert_eq!(tone(100.0), Tone::Bad);
    }

    #[test]
    fn acp_activity_does_not_count_again_on_a_named_account() {
        let raw = json!({"machines":[{"name":"desk","accounts":[{"id":"opencode","agent":"claude"}],
            "sessions":[{"sid":"a","kind":"background","activity":"working","agent":"opencode","account":"opencode"},
                        {"sid":"b","kind":"background","activity":"working","agent":"claude","account":"opencode"}]}]});
        let snap = crate::model::normalize(&serde_json::from_value(raw).unwrap(), NOW);
        let rows = build_from(&snap.machines, None);
        assert_eq!(rows.iter().find(|a| a.id == "opencode").unwrap().running, 1);
    }

    #[test]
    fn signed_in_with_no_numbers_says_checking() {
        let ms =
            [machine("desk", json!([{"id":"default","name":"Default"},{"id":"w","name":"Work","signed_in":true}]))];
        let a = build_from(&ms, None);
        let c = chip(&a, Some("w"), NOW).unwrap();
        assert_eq!(c.body, ChipBody::Checking);
        assert_eq!(c.who.plan_short(), "plan unknown");
    }

    #[test]
    fn colors_map_to_the_palette_in_either_mode() {
        assert_eq!(Color::parse(Some("#0C7480"), false), Color::Named(0));
        assert_eq!(Color::parse(Some("#a893ff"), false), Color::Named(1));
        assert_eq!(Color::parse(Some("#3a7bd5"), false), Color::Custom(0x3a7bd5));
        assert_eq!(Color::parse(None, true), Color::Named(0));
        assert_eq!(Color::parse(Some("junk"), false), Color::Named(5));
        assert_eq!(Color::Named(1).hex(), "#6b4fd8");
        assert_eq!(Color::Named(1).rgb(true), 0xA893FF);
    }

    #[test]
    fn folder_case_follows_the_chosen_computer() {
        let rows = machine("desk", json!([{"id":"work","name":"Work","folders":[r"D:\Code\Tools"]}]));
        let list = build_from(&[rows], None);
        assert_eq!(tied(&list, "d:/code/TOOLS/src").map(|a| a.id.as_str()), Some("work"));
        assert!(tied(&list, "d:/code/toolset").is_none());
        let mut local = list.iter().find(|a| a.id == "work").unwrap().clone();
        let mut second = local.clone();
        second.id = "other".into();
        assert_eq!(tied(&[local.clone(), second], "D:/Code/Tools").unwrap().id, "work");
        local.folders = vec!["/work/Tools".into()];
        assert!(!local.tied_to("/work/tools/src"));
    }

    #[test]
    fn folders_tie_an_account_whatever_the_trailing_slash() {
        let ms = [machine(
            "desk",
            json!([{"id":"default","name":"Default"},{"id":"w","name":"Work","folders":["/Users/you/work/"]}]),
        )];
        let a = build_from(&ms, None);
        assert_eq!(tied(&a, "/Users/you/work").map(|a| a.id.as_str()), Some("w"));
        assert!(tied(&a, "/Users/you/play").is_none());
        assert_eq!(tied(&a, "~/work/app").map(|a| a.id.as_str()), Some("w"));
        // #936: home folder moves to ~/Claude or ~/Desktop/Claude, and tied-account lookup follows it
        assert_eq!(
            effective_folder("~", Some("/Users/you/Desktop/Claude"), Some("/Users/you")),
            "/Users/you/Desktop/Claude"
        );
        assert_eq!(effective_folder("/Users/you", None, Some("/Users/you/Claude")), "/Users/you/Claude");
        assert_eq!(effective_folder("/Users/you", None, Some("/Users/you")), "~/Claude");
        assert_eq!(
            effective_folder("/Users/you/work", Some("/Users/you/Claude"), Some("/Users/you")),
            "/Users/you/work"
        );
        let two = vec![
            Account { id: "home-a".into(), folders: vec!["/Users/you".into()], ..a[0].clone() },
            Account { id: "claude-b".into(), folders: vec!["/Users/you/Claude".into()], ..a[0].clone() },
        ];
        assert_eq!(
            tied(&two, &effective_folder("~", Some("/Users/you/Claude"), Some("/Users/you"))).map(|a| a.id.as_str()),
            Some("claude-b")
        );
        assert_eq!(
            tied(&two[..1], &effective_folder("~", Some("/Users/you/Claude"), Some("/Users/you")))
                .map(|a| a.id.as_str()),
            Some("home-a")
        );
        assert_eq!(
            start_account(
                &two,
                Some("home-a"),
                Some(&effective_folder("~", Some("/Users/you/Claude"), Some("/Users/you")))
            )
            .map(|a| a.id.as_str()),
            Some("home-a"),
            "explicit pick always wins"
        );
    }

    #[test]
    fn the_wire_reply_parses_leniently() {
        let v: ApiAccounts = serde_json::from_value(json!({
            "ok": true,
            "machines": [{"machine":"desk","label":"Desk","online":true,"can":true,
                          "accounts":[{"id":"work","name":"Work","color":null,"limits":"bad","folders":[1,"/x"]}]}],
            "accounts": [{"id":"work","name":"Work","machines":["desk"]}]
        }))
        .unwrap();
        assert_eq!(v.machines[0].accounts[0].folders, vec!["/x".to_string()]);
        assert!(v.machines[0].accounts[0].limits.is_none());
        let r: ApiAccountReply = serde_json::from_value(json!({"ok":true,"account":{"id":"w","name":"W"}})).unwrap();
        assert_eq!(r.row().unwrap().id, "w");
        let r: ApiAccountReply = serde_json::from_value(json!({"ok":true,"account":"w","ws":"ws://h/term"})).unwrap();
        assert!(r.row().is_none());
        assert_eq!(r.ws.as_deref(), Some("ws://h/term"));
    }

    #[test]
    fn popover_puts_the_chat_account_first() {
        let ms = [machine("desk", json!([{"id":"default","name":"Personal"},{"id":"w","name":"Work"}]))];
        let a = build_from(&ms, None);
        let o = popover_order(&a, Some("w"));
        assert_eq!(o[0].id, "w");
        let o = popover_order(&a, None);
        assert_eq!(o[0].id, "default");
    }

    #[test]
    fn a_chat_on_an_account_not_listed_is_never_tagged_as_the_default() {
        let ms = [machine("desk", json!([{"id":"default","name":"Personal"},{"id":"w","name":"Work"}]))];
        let a = build_from(&ms, None);
        assert!(focused(&a, Some("gone")).is_none());
        assert_eq!(focused(&a, None).map(|x| x.id.as_str()), Some("default"));
        let c = chip(&a, Some("gone"), NOW).unwrap();
        assert_eq!((c.who.id.as_str(), c.who.default), ("gone", false));
        assert_eq!(c.body, ChipBody::Unlisted);
        let c = chip(&a, Some("antigravity"), NOW).unwrap();
        assert_eq!((c.who.agent, c.who.name.as_str()), (Agent::Antigravity, "Antigravity"));
        assert_eq!(c.label(), "This chat runs on Antigravity. Open usage");
        // a chat on a computer without a row yet: the agent's name, never another computer's numbers
        let c = chip(&a, Some("acp:antigravity:desk"), NOW).unwrap();
        assert_eq!((c.who.agent, c.who.name.as_str()), (Agent::Antigravity, "Antigravity"));
        assert!(c.who.windows.is_empty());
        // somebody's own account named opencode is itself, and an OpenCode chat isn't on it
        let ms = [machine("desk", json!([{"id":"default","name":"Personal"},{"id":"opencode","name":"Mine"}]))];
        let own = build_from(&ms, None);
        let who = |id: &str| chip(&own, Some(id), NOW).unwrap().who;
        assert_eq!((who("opencode").agent, who("opencode").name.as_str()), (Agent::Claude, "Mine"));
        assert_eq!((who("acp:opencode").agent, who("acp:opencode").name.as_str()), (Agent::OpenCode, "OpenCode"));
        assert!(!c.alarm());
        assert!(c.others.is_empty());
        // The panel still lists the default first, but not as "This chat".
        assert_eq!(popover_order(&a, Some("gone"))[0].id, "default");
        assert!(!focus_listed(&a, Some("gone")));
        assert!(focus_listed(&a, Some("w")));
        assert!(!focus_listed(&a, None));
    }

    #[test]
    fn a_stale_pick_gives_way_to_the_folders_tie() {
        let ms = [machine(
            "desk",
            json!([{"id":"default","name":"Personal"},{"id":"w","name":"Work","folders":["/Users/you/work"]}]),
        )];
        let a = build_from(&ms, None);
        let pick = |p: Option<&str>, f: Option<&str>| start_account(&a, p, f).map(|x| x.id.clone());
        assert_eq!(pick(Some("removed"), Some("/Users/you/work/app")).as_deref(), Some("w"));
        assert_eq!(pick(Some("default"), Some("/Users/you/work")).as_deref(), Some("default"), "a pick wins");
        assert_eq!(pick(Some("removed"), Some("/Users/you/play")).as_deref(), Some("default"));
        assert_eq!(pick(None, None).as_deref(), Some("default"));
    }

    #[test]
    fn folders_are_kept_and_changed_per_computer() {
        let ms = [
            machine("desk", json!([{"id":"w","name":"Work","folders":["/Users/you/work","/Users/you/site"]}])),
            machine("tower", json!([{"id":"w","name":"Work","folders":["/home/you/work"]}])),
        ];
        let a = build_from(&ms, None);
        let w = a.iter().find(|x| x.id == "w").unwrap();
        assert_eq!(w.folders.len(), 3, "the account shows every computer's ties");
        assert_eq!(w.folders_on("tower"), vec!["/home/you/work".to_string()]);
        let mut both = w.clone();
        both.machines[1].folders.push("/Users/you/site".into());
        let one = both.on_computer(&both.machines[1]);
        assert_eq!(one.untie_ops("/Users/you/site"), vec![("tower".into(), vec!["/home/you/work".into()])]);
        // Untie one: only the computer that has it hears about it, with its own list.
        assert_eq!(w.untie_ops("/Users/you/site"), vec![("desk".to_string(), vec!["/Users/you/work".to_string()])]);
        assert_eq!(w.untie_ops("/home/you/work"), vec![("tower".to_string(), vec![])]);
        // Tie one on a computer: its own list and the new folder, nothing from the other.
        assert_eq!(
            w.tie_op("tower", "/home/you/x"),
            ("tower".to_string(), vec!["/home/you/work".into(), "/home/you/x".into()])
        );
    }

    #[test]
    fn a_name_is_taken_only_on_the_computer_it_is_on() {
        let ms = [
            machine("desk", json!([{"id":"default","name":"Personal"},{"id":"work","name":"Work"}])),
            machine("tower", json!([{"id":"default","name":"Personal"}])),
        ];
        let a = build_from(&ms, None);
        assert!(name_taken(&a, "work", "desk"));
        assert!(!name_taken(&a, "Work", "tower"), "the same account goes on a second computer by the same name");
        assert!(!name_taken(&a, "", "desk"));
    }

    #[test]
    fn an_account_on_a_custom_api_is_settled_with_nothing_to_show() {
        // As the helper sends it today (usage.error set) and as it may later (no error): either way no "checking"
        // and no failure line.
        for usage in [
            json!({"at":null,"tried":NOW,"error":"This API does not report a balance.","metered":true,"limits":[]}),
            json!({"at":null,"metered":true,"limits":[]}),
            serde_json::Value::Null,
        ] {
            let ms = [machine(
                "desk",
                json!([{"id":"default","name":"Personal"},
                       {"id":"own","name":"Work","agent":"claude","auth":"api_key","has_key":true,"signed_in":true,
                        "metered":true,"endpoint":{"preset":"custom"},"usage":usage}]),
            )];
            let a = build_from(&ms, None);
            let o = a.iter().find(|x| x.id == "own").unwrap();
            assert_eq!((o.agent, o.runs()), (Agent::Claude, Runs::OwnApi));
            assert!(o.reports_nothing());
            assert!(!o.checking());
            assert!(o.windows.is_empty());
            assert_eq!(o.usage_error, None);
            assert_eq!(chip(&a, Some("own"), NOW).unwrap().body, ChipBody::Windows);
        }
    }

    #[test]
    fn a_provider_nobody_knows_is_never_shown_as_claude() {
        let ms =
            [machine("desk", json!([{"id":"default","name":"Personal"},{"id":"new","name":"New","agent":"newagent"}]))];
        let a = build_from(&ms, None);
        assert!(a.iter().all(|x| x.id != "new"), "not in Claude Code's list");
        for id in ["gone", "new"] {
            let c = chip(&a, Some(id), NOW).unwrap();
            assert_eq!((c.body, c.who.runs().name()), (ChipBody::Unlisted, "Unknown provider"));
        }
    }

    #[test]
    fn a_chat_shows_who_runs_it() {
        let rows: Vec<ApiAccountRow> = serde_json::from_value(json!([
            {"id":"default","name":"Personal"},
            {"id":"silk","name":"Silk","metered":true,"endpoint":{"preset":"silk"}},
            {"id":"own","name":"Own","metered":true,"endpoint":{"preset":"custom"}}]))
        .unwrap();
        let claude = || Runs::Agent(Agent::Claude);
        let silk = || Runs::Agent(Agent::Silk);
        for (agent, account, want) in [
            (None, None, claude()),
            (Some("claude"), Some("default"), claude()),
            (None, Some("default"), claude()),
            (Some("claude"), Some("gone"), Runs::Unknown(None)),
            (None, Some("gone"), Runs::Unknown(None)),
            (Some("newagent"), None, Runs::Unknown(Some("newagent".into()))),
            (Some("newagent"), Some("silk"), Runs::Unknown(Some("newagent".into()))),
            (Some("claude"), Some("silk"), silk()),
            (Some("claude"), Some("own"), Runs::OwnApi),
            (Some("codex"), Some("codex"), Agent::Codex.into()),
            (Some("antigravity"), None, Agent::Antigravity.into()),
        ] {
            assert_eq!(chat_runs(agent, account, &rows), want, "{agent:?} {account:?}");
        }
        assert_eq!(chat_runs(None, None, &[]), claude(), "an older server lists no accounts");
        assert_eq!(past_runs(None, Some("claude-opus-5-5"), &rows), claude());
        assert_eq!(past_runs(None, Some("kimi-k3"), &rows[..1]), Runs::Unknown(None), "its account is gone");
        assert_eq!(past_runs(Some("newagent"), None, &rows).name(), "newagent");
        assert_eq!(Runs::Unknown(None).name(), "Unknown provider");
        assert_eq!(past_runs(None, Some("kimi-k3"), &rows[..2]), silk(), "the only other API there");
        assert_eq!(past_runs(None, Some("kimi-k3"), &rows), Runs::OwnApi, "one of two: no guess");
        assert_eq!(past_runs(Some("codex"), Some("gpt-6.3-astra"), &rows), Agent::Codex.into());
    }

    #[test]
    fn a_models_maker_is_known_by_its_first_word_or_not_at_all() {
        for (model, want) in [
            ("deepseek-v4.1-flash-1214-uncensored", Some("deepseek")),
            ("Kimi K3", Some("kimi")),
            ("glm-5.3-uncensored", Some("zai")),
            ("GLM 5.4", Some("zai")),
            ("qwen4-35b-a3b-uncensored", Some("qwen")),
            ("Hy4", Some("hunyuan")),
            ("hyper-1", None),
            ("kimino", None),
            ("Default", None),
            ("claude-opus-5-5", None),
            ("my-qwen-4", None),
            ("", None),
        ] {
            assert_eq!(maker(model), want, "{model}");
        }
    }

    #[test]
    fn a_model_goes_only_with_an_account_that_takes_it() {
        let ms = [machine(
            "desk",
            json!([{"id":"default","name":"Personal"},
                   {"id":"silk","name":"Silk","metered":true,"endpoint":{"preset":"silk"},
                    "models":[{"id":"kimi-k3","label":"Kimi K3"}]},
                   {"id":"own","name":"Own","metered":true,"endpoint":{"preset":"custom"}}]),
        )];
        let a = build_from(&ms, None);
        let get = |id: &str| a.iter().find(|x| x.id == id).unwrap();
        assert!(!model_fits(&a, get("silk"), "opus"));
        assert!(model_fits(&a, get("silk"), "kimi-k3"));
        assert!(model_fits(&a, get("silk"), ""));
        assert!(!model_fits(&a, get("own"), "opus"));
        assert!(!model_fits(&a, get("default"), "kimi-k3"));
        assert!(model_fits(&a, get("default"), "opus"));
    }

    #[test]
    fn usage_handles_an_empty_group_and_numeric_boundaries() {
        let m = machine("desk", json!([{"id":"default","name":"Home Office"}]));
        let row = build_from(&[m], None).remove(0);
        let key = usage_key(&row);
        let groups = [UsageGroup { row, members: vec![] }];
        assert_eq!(usage_list(&groups, Some("missing"))[0].id, key);
        assert_eq!(thousands(i64::MIN), "-9,223,372,036,854,775,808");
        assert_eq!(plan_left(99.96), "<1% of the plan left");
        assert_eq!(plan_left(100.0), "0% of the plan left");
    }

    #[test]
    fn usage_names_keep_custom_spelling_and_hide_an_absent_window() {
        let ms = [machine(
            "desk",
            json!([
                {"id":"default","name":"Home Office"},
                {"id":"codex","name":"codex","agent":"codex","signed_in":true,"limits":{"seven_day":0}},
                {"id":"codex-default","name":"C Studio","agent":"codex","signed_in":true}
            ]),
        )];
        let all = build_from(&ms, None);
        assert_eq!(all[0].usage_name(), "Home Office");
        let cx = all.iter().find(|a| a.id == "codex").unwrap();
        assert_eq!(cx.usage_name(), "Codex");
        assert_eq!(cx.usage_windows().map(Win::label).collect::<Vec<_>>(), vec!["Week"]);
        assert_eq!(cx.usage_windows().next().unwrap().short_reset(NOW), "");
        assert_eq!(all.iter().find(|a| a.id == "codex-default").unwrap().usage_name(), "C Studio");
    }

    #[test]
    fn default_usage_requires_verified_identity() {
        let make = |name: &str, tier: &str, reset: f64| {
            machine(
                name,
                json!([{
                    "id":"default","agent":"claude","signed_in":true,
                    "usage":{"plan":tier,"limits":[{"kind":"session","reset":reset,"pct":20},{"kind":"weekly_all","reset":reset,"pct":20}]}
                }]),
            )
        };
        let mut ms = [make("a", "pro", NOW + 1.), make("b", "pro", NOW + 1.), make("c", "pro", NOW + 1.)];
        let read = |ms: &[Machine]| {
            usage_groups(&Sources { machines: ms, listed: None, plan: &plan(), default_usage: None }, |_| false, NOW)
        };
        assert_eq!(read(&ms).len(), 3);
        ms[0].accounts[0].usage.as_mut().unwrap().usage_id = Some("a".repeat(32));
        ms[2].accounts[0].usage.as_mut().unwrap().usage_id = Some("b".repeat(32));
        assert_eq!(read(&ms).len(), 3);
        ms[2] = make("c", "max", NOW + 1.);
        assert_eq!(read(&ms).len(), 3);
        for m in &mut ms {
            m.accounts[0].usage.as_mut().unwrap().usage_id = Some("a".repeat(32));
        }
        assert_eq!(read(&ms)[0].row.machines.len(), 3);
        for m in &mut ms {
            m.accounts[0].usage.as_mut().unwrap().usage_id = Some("z".repeat(32));
        }
        assert_eq!(read(&ms).len(), 3);
        for m in &mut ms {
            m.accounts[0].usage.as_mut().unwrap().usage_id = None;
        }
        ms[2] = make("c", "pro", NOW + 600.);
        assert_eq!(read(&ms).len(), 3);
        ms[2] = make("c", "pro", NOW - 7. * 86400.);
        assert_eq!(read(&ms).len(), 3);
        ms[2] = make("c", "pro", NOW + 86400.);
        let groups = read(&ms);
        assert_eq!(groups.len(), 3);
        assert_ne!(usage_key(&groups[0].row), usage_key(&groups[1].row));
    }

    #[test]
    fn a_newer_meter_can_still_predate_the_reset() {
        for (updated, expected) in [(NOW - 15., None), (NOW - 5., Some(41.))] {
            let ms = [machine(
                "one",
                json!([{
                    "id":"work", "agent":"claude", "signed_in":true,
                    "limits":{"seven_day":41,"updated":updated},
                    "usage":{"at":NOW-20., "limits":[{"kind":"weekly_all","pct":22,"reset":NOW-10.}]}
                }]),
            )];
            let src = Sources { machines: &ms, listed: None, plan: &plan(), default_usage: None };
            let groups = usage_groups(&src, |_| false, NOW);
            let work = groups.iter().find(|g| g.row.id == "work").unwrap();
            let week = work.row.windows.iter().find(|w| w.kind == WinKind::Week).unwrap();
            assert_eq!(week.pct, expected);
        }
    }

    #[test]
    fn named_logins_are_local_until_verified() {
        let make = |name: &str, key: &str| {
            machine(
                name,
                json!([{
                    "id":"work", "agent":"claude", "signed_in":true, "usage":{"usage_id":key, "at":NOW}
                }]),
            )
        };
        let ms = [make("a", &"a".repeat(32)), make("b", &"b".repeat(32))];
        let groups =
            usage_groups(&Sources { machines: &ms, listed: None, plan: &plan(), default_usage: None }, |_| false, NOW);
        let keys: Vec<_> = groups.iter().filter(|g| g.row.id == "work").map(|g| usage_key(&g.row)).collect();
        assert_eq!(keys.len(), 2);
        assert_ne!(keys[0], keys[1]);
    }

    #[test]
    fn reports_join_only_within_a_provider_by_identity_and_keep_focus() {
        let hash = "0123456789abcdef0123456789abcdef";
        let make = |name: &str, id: &str, label: &str, at: f64, pct: f64, digest: Option<&str>| {
            let mut m = machine(
                name,
                json!([{"id":id, "name":label,"agent":"codex","signed_in":true,
                "usage":{"usage_id":digest,"at":at,"limits":[{"kind":"weekly_all","pct":pct}]}}]),
            );
            m.antigravity = Some(serde_json::from_value(json!({"state":"ok","signed_in":true,"version":"1.6.4",
                "usage":{"usage_id":digest,"at":at,"limits":[{"kind":"weekly_scoped","pct":pct,"label":"Gemini Models"}]}})).unwrap());
            m
        };
        let ms = [
            make("a", "codex-default", "Default", NOW, 77., Some(hash)),
            make("b", "work", "My Work", NOW - 30., 76., Some(hash)),
            make("c", "codex-default", "Default", NOW, 77., None),
            make("d", "codex-default", "Default", NOW, 77., None),
        ];
        let groups =
            usage_groups(&Sources { machines: &ms, listed: None, plan: &plan(), default_usage: None }, |_| true, NOW);
        let rows = usage_list(&groups, Some("work:b"));
        assert_eq!(rows.len(), 7);
        assert_eq!(rows[0].name, "Claude");
        let order = popover_order(&rows, Some("work:b"));
        assert_eq!(order[0].name, "My Work");
        assert_eq!(order[1].name, "Claude");
        assert_eq!(order[2].name, "Codex");
        assert_eq!(order[0].machines.len(), 2);
        assert_eq!(order[0].usage_windows().count(), 1);
        assert_eq!(order[0].usage_windows().next().unwrap().spoken(NOW), "Week, 77 percent used");
        let rows = usage_list(&groups, Some("acp:antigravity:b"));
        let chip = chip(&rows, Some("acp:antigravity:b"), NOW).unwrap();
        assert_eq!(chip.others.len(), 6);
        assert_eq!(chip.others.iter().filter(|o| o.name == "My Work").count(), 1);
        assert_eq!(chip.who.name, "Antigravity");
        assert_eq!(chip.who.machines.len(), 2);
        assert_eq!(chip.who.windows[0].value(), "77%");

        let mut tied = [
            make("a", "codex-default", "Default", NOW, 77., Some(hash)),
            make("b", "work", "My Work", NOW, 77., Some(hash)),
        ];
        tied[0].accounts[0].usage.as_mut().unwrap().error = Some("Refresh failed".into());
        for _ in 0..2 {
            let groups = usage_groups(
                &Sources { machines: &tied, listed: None, plan: &plan(), default_usage: None },
                |_| false,
                NOW,
            );
            let group = groups.iter().find(|g| g.row.agent == Agent::Codex).unwrap();
            assert_eq!(group.members.len(), 2);
            assert!(group.row.refresh_error.is_none());
            tied.reverse();
        }
    }

    #[test]
    fn shared_google_uses_seven_minute_reading_and_labels_older_limit() {
        let mut ms = [machine("a", json!([])), machine("b", json!([])), machine("c", json!([]))];
        for (m, age) in ms.iter_mut().zip([34., 7., 0.]) {
            m.antigravity = Some(
                serde_json::from_value(json!({
                    "state": if age == 0. { "signed_out" } else { "ok" }, "signed_in": age > 0.,
                    "usage":{"at":NOW-age*60., "usage_id":"a".repeat(32), "limits":[
                        {"kind":"weekly_scoped","pct": if age == 34. { None } else { Some(1.) }, "added_at":NOW-420.},
                        {"kind":"session_scoped","pct":40,"previous_at":NOW-2040.,"reset":NOW+60.}
                    ]}
                }))
                .unwrap(),
            );
        }
        let groups = usage_groups(
            &Sources { machines: &ms, listed: None, plan: &plan(), default_usage: None },
            |a| a == Agent::Antigravity,
            NOW,
        );
        let mut google = groups.iter().map(|g| &g.row).filter(|a| a.agent == Agent::Antigravity);
        let card = google.next().unwrap();
        assert_eq!(card.machines.len(), 2);
        assert_eq!(card.usage_at, Some(NOW - 420.));
        assert!(card.windows[0].sub.as_ref().unwrap().contains("Last reading: 34m ago"));
        assert!(card.windows[1].sub.as_ref().unwrap().contains("Google reported lower usage"));
        assert!(google.next().unwrap().state_line().unwrap().contains("Not signed in"));
        let expired = agy_windows(ms[1].antigravity.as_ref().unwrap().usage.as_ref(), NOW + 61.);
        assert_eq!(expired[0].pct, None);
        assert_eq!(expired[0].sub.as_deref(), Some("Not available right now"));
    }

    #[test]
    fn antigravity_keeps_both_groups_apart_and_handles_missing_reset() {
        let usage: ApiAccount = serde_json::from_value(json!({
            "at": NOW - 120.0,
            "limits": [
                {"kind": "weekly_scoped", "pct": 10.0, "reset": NOW + 4.0 * 86400.0, "label": "Gemini Models"},
                {"kind": "session_scoped", "pct": 39.0, "reset": NOW + 7200.0, "label": "Gemini Models"},
                {"kind": "weekly_scoped", "pct": 0.0, "label": "Claude and GPT models"},
                {"kind": "session_scoped", "pct": 85.0, "reset": NOW + 3600.0, "label": "Claude and GPT models"},
                {"kind": "unknown_kind", "pct": 50.0, "label": "Ignored"}
            ]
        }))
        .unwrap();
        let ws = agy_windows(Some(&usage), NOW);
        assert_eq!(ws.len(), 4);
        assert_eq!(ws[0].group.as_deref(), Some("Gemini Models"));
        assert_eq!((ws[0].kind, ws[0].pct), (WinKind::Five, Some(39.0)));
        assert_eq!(ws[1].group.as_deref(), Some("Gemini Models"));
        assert_eq!((ws[1].kind, ws[1].pct), (WinKind::Week, Some(10.0)));
        assert_eq!(ws[2].group.as_deref(), Some("Claude and GPT models"));
        assert_eq!((ws[2].kind, ws[2].pct), (WinKind::Five, Some(85.0)));
        assert_eq!(ws[3].group.as_deref(), Some("Claude and GPT models"));
        assert_eq!(ws[3].short_reset(NOW), "");
        assert_eq!((ws[3].kind, ws[3].pct, ws[3].reset), (WinKind::Week, Some(0.0), None));
    }

    #[test]
    fn antigravity_offline_keeps_old_numbers_with_age_and_signed_out_shows_no_limits() {
        let mut studio = machine("studio", json!([]));
        studio.online = Some(false);
        studio.antigravity = Some(
            serde_json::from_value(json!({
                "state": "ok",
                "signed_in": true,
                "version": "1.6.4",
                "usage": {
                    "at": NOW - 7200.0,
                    "error": "Antigravity took too long to answer",
                    "limits": [
                        {"kind": "weekly_scoped", "pct": 42.0, "reset": NOW + 86400.0, "label": "Gemini Models"}
                    ]
                }
            }))
            .unwrap(),
        );
        let mut laptop = machine("laptop", json!([]));
        laptop.antigravity = Some(
            serde_json::from_value(json!({
                "state": "signed_out",
                "signed_in": false,
                "version": "1.6.4"
            }))
            .unwrap(),
        );
        let rows = acp_rows(&[studio, laptop], |a| a == Agent::Antigravity, NOW);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "STUDIO");
        assert_eq!(rows[0].windows.len(), 1);
        assert_eq!(rows[0].windows[0].pct, Some(42.0));
        assert_eq!(rows[0].usage_age(NOW).as_deref(), Some("Last checked 2h ago"));
        assert_eq!(rows[0].refresh_error.as_deref(), Some("Antigravity took too long to answer"));
        assert_eq!(rows[1].name, "LAPTOP");
        assert_eq!(rows[1].state, State::SignedOut);
        assert!(rows[1].windows.is_empty());
    }

    #[test]
    fn opencode_copilot_report_nothing_and_chip_warns_when_any_account_is_near_or_at_limit() {
        let mut studio = machine("studio", json!([{"id": "default", "name": "Personal", "signed_in": true}]));
        studio.antigravity = Some(
            serde_json::from_value(json!({
                "state": "ok",
                "signed_in": true,
                "version": "1.6.4",
                "usage": {
                    "at": NOW - 60.0,
                    "limits": [
                        {"kind": "weekly_scoped", "pct": 12.0, "reset": NOW + 86400.0, "label": "Gemini Models"},
                        {"kind": "session_scoped", "pct": 88.0, "reset": NOW + 3600.0, "label": "Claude and GPT models"}
                    ]
                }
            }))
            .unwrap(),
        );
        studio.opencode = Some(serde_json::from_value(json!({"state": "ok", "signed_in": true})).unwrap());
        studio.copilot = Some(serde_json::from_value(json!({"state": "ok", "signed_in": true})).unwrap());

        let mut all = build_from(&[studio.clone()], None);
        all.extend(acp_rows(&[studio.clone()], |_| true, NOW));
        assert!(all.iter().find(|a| a.agent == Agent::OpenCode).unwrap().reports_nothing());
        assert!(all.iter().find(|a| a.agent == Agent::Copilot).unwrap().reports_nothing());

        // Antigravity is at 88% (close to limit) while Claude is at 58% -> chip warns!
        let c = chip(&all, None, NOW).unwrap();
        assert!(!c.alarm());
        assert!(c.warn());
        assert_eq!(c.others.len(), 1);
        assert_eq!(c.others[0].value, "88%");
        assert_eq!(c.others[0].tone, Tone::Warn);

        // Two computers with different Antigravity usage stay separate and never swap numbers.
        let mut laptop = machine("laptop", json!([]));
        laptop.antigravity = Some(
            serde_json::from_value(json!({
                "state": "ok",
                "signed_in": true,
                "version": "1.6.4",
                "usage": {
                    "at": NOW - 60.0,
                    "limits": [
                        {"kind": "weekly_scoped", "pct": 100.0, "reset": NOW + 86400.0, "label": "Gemini Models"}
                    ]
                }
            }))
            .unwrap(),
        );
        let both = acp_rows(&[studio, laptop], |a| a == Agent::Antigravity, NOW);
        assert_eq!(both.len(), 2);
        assert_eq!(both[0].hottest(NOW).and_then(|w| w.pct), Some(88.0));
        assert_eq!(both[1].hottest(NOW).and_then(|w| w.pct), Some(100.0));
        let mut with_limit = build_from(&[machine("studio", json!([{"id": "default", "name": "Personal"}]))], None);
        with_limit.extend(both);
        let c2 = chip(&with_limit, None, NOW).unwrap();
        assert!(c2.alarm());
    }
}
