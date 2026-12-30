//! The wire format of the Switchboard server, exactly as it sends it. Every field is optional or defaulted so
//! an older or newer server never sinks a whole refresh; `model.rs` turns this into the shapes the UI uses.

use serde::{Deserialize, Serialize};

/// GET /api/sessions
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiSessions {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub master_jobs: Vec<crate::master::Summary>,
    /// A machine or a chat the app can't read (a field of a kind it doesn't expect, from a newer server) is left
    /// out; the rest of the board still shows.
    #[serde(default, deserialize_with = "lenient_vec")]
    pub machines: Vec<ApiMachine>,
    #[serde(default)]
    pub now: Option<f64>,
    #[serde(default)]
    pub summary: ApiSummary,
    #[serde(default)]
    pub web: Option<String>,
    /// v2: the live-update version; it moves whenever something on the board changed.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub v: Option<u64>,
    /// v2: the cleanup card: chats not in use and what they hold, and what was stopped from it today.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub cleanup: Option<ApiCleanup>,
    /// Tab groups, shared by every Mac (missing on older servers).
    #[serde(default, deserialize_with = "lenient_vec")]
    pub groups: Vec<ApiGroup>,
    /// The usage budget: its settings and where today stands (missing on older servers).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub budget: Option<ApiBudget>,
    /// True from a server that says who sent each chat (`sent` on a row). An older one says nothing, and a chat's
    /// "(for <machine>)" name tag is all there is to go by (model::normalize).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub origins: Option<bool>,
    /// Set when this is not the home computer answering: it is away, and the helper on this computer put the
    /// board together from what the other computers say about their own chats (sb-link standin.rs).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub away: Option<ApiAway>,
    /// Something to bring up about the optional settings. Missing when there's nothing, and on older servers.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub optional: Option<ApiOptional>,
    /// What this server can do that an older one can't.
    #[serde(default, deserialize_with = "lenient_vec")]
    pub features: Vec<String>,
    /// What waits to start, and what became of it.
    #[serde(default, deserialize_with = "lenient_vec")]
    pub later: Vec<crate::later::Item>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub schedules: Vec<crate::later::Schedule>,
    /// Synced activity history across devices (#171).
    #[serde(default)]
    pub activity: crate::activity::ActivityFeed,
    /// What is news about the chats, newest first (#158). None from an older server, and while the home computer is away.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub alerts: Option<Vec<ApiAlert>>,
    /// Subset of prefs mirrored on /api/sessions (e.g. sub_ask, sub_notify). None from an older server.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub prefs: Option<ApiSessionPrefs>,
    /// Canonical projects and which computers hold a copy (#228). Empty from an older server.
    #[serde(default, deserialize_with = "lenient_vec")]
    pub projects: Vec<ApiProjectSummary>,
    /// Sleep failover settings, checkpoints and diverged copies (#227). Default empty from an older server.
    #[serde(default)]
    pub failover: crate::failover::FailoverSnapshot,
}

/// Durable model/effort switch state on a session row (#176).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiModelSwitch {
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub from_model: String,
    #[serde(default)]
    pub from_effort: String,
    #[serde(default)]
    pub to_model: String,
    #[serde(default)]
    pub to_effort: String,
    #[serde(default)]
    pub once: bool,
    #[serde(default)]
    pub note: String,
}

/// One computer's copy of a canonical project in GET /api/sessions `projects`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiProjectCopy {
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub folder: String,
}

/// One canonical project summary in GET /api/sessions `projects` (#228).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiProjectSummary {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub copies: Vec<ApiProjectCopy>,
}

/// Subset of server prefs mirrored on GET /api/sessions.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiSessionPrefs {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub sub_ask: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub sub_notify: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub chat_notify: Option<bool>,
}

/// A chat asks something, or finished a long turn. It leaves the list when that is over or was dismissed on any device.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAlert {
    pub id: String,
    pub machine: String,
    pub sid: String,
    /// "ask" or "finished".
    #[serde(default)]
    pub kind: String,
    /// The computer's name for people.
    #[serde(default, rename = "where")]
    pub on: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub text: String,
}

impl ApiAlert {
    /// The chat's key.
    pub fn key(&self) -> String {
        format!("{}:{}", self.machine, self.sid)
    }
}

/// The settings an earlier install is asked about, or the ones an update brought: keys of GET /api/setup/options.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiOptional {
    #[serde(default)]
    pub ask: Vec<String>,
    #[serde(default)]
    pub new: Vec<String>,
}

/// The home computer is away, and what is shown in its place. Every sentence is the stand-in's own.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAway {
    /// Since when (unix seconds, this computer's clock).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub since: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub home: Option<ApiAwayHome>,
    /// The computers whose chats are showing, and the ones that are not, with why ("unreachable",
    /// "needs_update", "refused", "is_home").
    #[serde(default, deserialize_with = "lenient_vec")]
    pub showing: Vec<ApiAwayComputer>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub missing: Vec<ApiAwayComputer>,
    /// The list of devices this was put together from: when the home computer signed it and when it runs out.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub roster: Option<ApiAwayRoster>,
    /// "Home is away. Showing chats from Laptop and Tower."
    #[serde(default, deserialize_with = "lenient_opt")]
    pub line: Option<String>,
    /// "Mini needs an update before it can answer while the home computer is away."
    #[serde(default, deserialize_with = "lenient_vec")]
    pub notes: Vec<String>,
    /// What cannot be done meanwhile ("new_chat", "move", "history", "files", "usage", "library", "settings",
    /// "notifications"), and the one sentence that says so.
    #[serde(default, deserialize_with = "lenient_vec")]
    pub lacks: Vec<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub lacks_line: Option<String>,
}

impl ApiAway {
    /// The banner's line. An answer without one still says the one thing that is known.
    pub fn line(&self) -> &str {
        self.line.as_deref().map(str::trim).filter(|l| !l.is_empty()).unwrap_or("Home is away.")
    }
    pub fn home_status(&self, now: f64) -> String {
        let why = "Home may be asleep, off or out of reach.";
        match self.home.as_ref().and_then(|h| h.last_seen).filter(|s| *s > 0. && *s <= now) {
            Some(s) if now - s < 60. => format!("{why} Last seen less than a minute ago."),
            Some(s) => format!("{why} Last seen {} ago.", crate::fmt::mins((now - s) as u64)),
            None => why.to_owned(),
        }
    }

    /// A computer whose chats are not showing, by its machine name.
    pub fn missing_of(&self, machine: &str) -> Option<&ApiAwayComputer> {
        self.missing.iter().find(|c| c.machine == machine)
    }
    /// The one reason for everything that is greyed out.
    pub fn reason(&self) -> &str {
        self.lacks_line.as_deref().map(str::trim).filter(|l| !l.is_empty()).unwrap_or(AWAY_REASON)
    }
}

/// Said of one thing that needs the home computer while it is away (the stand-in's own refusal).
pub const AWAY_REASON: &str = "Reconnect your home computer to use this.";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAwayHome {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub id: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub last_seen: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAwayComputer {
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub label: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub why: Option<String>,
}

impl ApiAwayComputer {
    /// Why its chats are not showing, as its row of the board says it (the stand-in's own sentences).
    pub fn sentence(&self) -> String {
        let label = if self.label.trim().is_empty() { &self.machine } else { &self.label };
        match self.why.as_deref() {
            Some("is_home") => "The home computer is away.".to_string(),
            Some("needs_update") => {
                format!("{label} needs an update before it can answer while the home computer is away.")
            }
            Some("refused") => {
                format!("{label} refused the connection. Check this device's access on your home computer.")
            }
            _ => format!("Can't reach {label}. Check its connection and try again."),
        }
    }
    /// The same in a word or two, under the computer's name.
    pub fn word(&self) -> &'static str {
        match self.why.as_deref() {
            Some("is_home") => "Away",
            Some("needs_update") => "Needs an update",
            Some("refused") => "Not answering",
            _ => "Not reachable",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAwayRoster {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub at: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub expires: Option<f64>,
}

/// Who sent a chat that another chat started with run_on (server/features.py, Dispatch.mark). Times are on the
/// server's clock.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiSent {
    /// The sending chat's machine, its label, the chat's id and its name. Only the machine is known for a task
    /// sent before the server kept origins.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub machine: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub label: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub sid: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub title: Option<String>,
    /// The task's id (d-...), on the chat the task started (not on one made from it later).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub id: Option<String>,
    /// When it finished and its report was kept; when the sender read that report; when its process was stopped.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub done_at: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub read_at: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub stopped_at: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub failed: Option<bool>,
}

/// The usage budget (docs/specs/2026-10-13-usage-budget.md), from the snapshot or GET/POST /api/budget. Percents are
/// of the weekly limit, except the 5-hour ones (of the 5-hour window).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiBudget {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub settings: Option<ApiBudgetSettings>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub status: Option<ApiBudgetStatus>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiBudgetSettings {
    /// Soft daily budget, percent of the week per day; None is off.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub daily: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub five_hour: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub hard: Option<ApiBudgetHard>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub lifted_until: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiBudgetHard {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub on: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub daily: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub five_hour: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiBudgetStatus {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub known: Option<bool>,
    /// Percent of the week used today.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub today: Option<f64>,
    /// Today's budget as it stands: the setting, or more near the reset when the week has room left. None from an
    /// older server (then the setting stands).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub daily: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub over_daily: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub over_budget: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub over_hard: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub hard_reason: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub lifted: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub blocking: Option<bool>,
    /// One plain sentence or two on where usage stands.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub summary: Option<String>,
    /// An API account that pays by credit (Silk Compute): no plan limits, so nothing to budget.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub metered: Option<bool>,
}

impl ApiBudget {
    pub fn settings(&self) -> ApiBudgetSettings {
        self.settings.clone().unwrap_or_default()
    }
    pub fn status(&self) -> ApiBudgetStatus {
        self.status.clone().unwrap_or_default()
    }
}

impl ApiBudgetSettings {
    pub fn hard(&self) -> ApiBudgetHard {
        self.hard.clone().unwrap_or_default()
    }
}

impl ApiBudgetStatus {
    pub fn over_daily(&self) -> bool {
        self.over_daily == Some(true)
    }
    pub fn over_budget(&self) -> bool {
        self.over_budget == Some(true)
    }
    pub fn over_hard(&self) -> bool {
        self.over_hard == Some(true)
    }
    pub fn lifted(&self) -> bool {
        self.lifted == Some(true)
    }
    pub fn blocking(&self) -> bool {
        self.blocking == Some(true)
    }
}

/// One tab group: its members are thread sids, in order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiGroup {
    pub id: String,
    #[serde(default, deserialize_with = "lenient_string")]
    pub name: String,
    #[serde(default, deserialize_with = "lenient_string")]
    pub color: String,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub members: Vec<String>,
}

/// POST /api/groups: every group after the change, and the one a create made.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiGroupsReply {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub groups: Vec<ApiGroup>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub group: Option<ApiGroup>,
}

pub(crate) fn lenient_string<'de, D>(d: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_str().unwrap_or_default().to_string())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiMachine {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub form: Option<String>,
    pub name: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub os: Option<String>,
    #[serde(default)]
    pub online: Option<bool>,
    /// Its link is up and its last answers came too late: what it said before stands.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub slow: Option<bool>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub updated: Option<f64>,
    /// When the server last heard from it (server clock); its sessions' states are as of then. Older servers send
    /// only `updated`.
    #[serde(default)]
    pub as_of: Option<f64>,
    /// When the machine last started (server clock); absent from an older server or agent. A chat that was last
    /// active before it and is not running was cut off by the restart.
    #[serde(default)]
    pub boot: Option<f64>,
    #[serde(default)]
    pub root: Option<String>,
    /// Where Claude chats started in the home folder actually land (e.g. `~/Claude` or `~/Desktop/Claude`, #936).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub home_work: Option<String>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub sessions: Vec<ApiSession>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub replaced: Vec<ApiReplaced>,
    /// v2: Claude's memory on the machine.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub mem: Option<ApiMem>,
    /// v2: what the machine can do (null when the user has not turned it on for this machine).
    #[serde(default)]
    pub caps: Option<serde_json::Value>,
    /// v2: the one-line summary of `caps` ("iOS, Android SDK, CUDA (RTX GPU)").
    #[serde(default)]
    pub can: Option<String>,
    /// v2: what the machine's agent can do ("flags", "browse", "rename", "summary", ...); empty for an older agent.
    #[serde(default, deserialize_with = "lenient_vec")]
    pub features: Vec<String>,
    /// Per-agent feature capabilities reported by the helper's adapters (#173). Empty on older helpers.
    #[serde(default)]
    pub agent_features: std::collections::BTreeMap<String, Vec<String>>,
    /// v2: Claude in Chrome there (never read from a browser profile, only whether the extension is installed).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub chrome: Option<ApiChrome>,
    /// v2: the machine Chrome sessions go to first.
    #[serde(default)]
    pub chrome_pref: Option<bool>,
    /// Whether its chats can have computer use (built in on a Mac, Windows-MCP on a PC); None from an older agent.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub computer_use: Option<ApiComputerUse>,
    /// Antigravity there. Missing while the setting is off, and from a helper that can't do it yet.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub antigravity: Option<crate::talk::ApiAcp>,
    /// OpenCode there, the same way.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub opencode: Option<crate::talk::ApiAcp>,
    /// GitHub Copilot there, the same way.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub copilot: Option<crate::talk::ApiAcp>,
    /// Claude Code and Codex there: whether they can be installed or updated from here. Missing from an older server.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub agent_setup: Option<crate::setup::ApiSetups>,
    /// Problems with its Claude Code setup that would bite a chat later (agent setup_issues).
    #[serde(default, deserialize_with = "lenient_vec")]
    pub setup: Vec<ApiSetupIssue>,
    /// Its accounts (empty: only the default one, or an older helper).
    #[serde(default, deserialize_with = "lenient_vec")]
    pub accounts: Vec<crate::accounts::ApiAccountRow>,
}

/// One setup problem on a machine. `fix` names the repair its agent can make (POST /api/setup_fix), if any.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiSetupIssue {
    pub id: String,
    #[serde(default)]
    pub tone: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub fix: Option<String>,
}

/// Computer use on a machine: `why` when it can't, `note` when it can but something is in the way (a Windows desktop
/// left disconnected), `via` how ("windows-mcp" on Windows).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiComputerUse {
    #[serde(default)]
    pub supported: bool,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub via: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiChrome {
    #[serde(default)]
    pub installed: bool,
    #[serde(default)]
    pub connector: bool,
    #[serde(default)]
    pub connected: bool,
}

/// v2: the cleanup card. Nothing is stopped without a click.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiCleanup {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub items: Vec<ApiCleanItem>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiCleanItem {
    pub machine: String,
    #[serde(default)]
    pub label: Option<String>,
    /// A chat, or a leftover Claude process (`pid`).
    #[serde(default)]
    pub sid: Option<String>,
    #[serde(default)]
    pub pid: Option<u64>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub mb: Option<f64>,
    /// A leftover process: who started it. "claude" (a helper Claude started and left behind) or "outside"
    /// (Claude started by hand, outside Switchboard). Missing on a chat and from an older server.
    #[serde(default, deserialize_with = "lenient_opt", skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// A leftover process's command line (120 characters at most, the home folder shortened to ~).
    #[serde(default, deserialize_with = "lenient_opt", skip_serializing_if = "Option::is_none")]
    pub cmd: Option<String>,
    /// The server stops this one by itself: nothing to click.
    #[serde(default, deserialize_with = "lenient_opt", skip_serializing_if = "Option::is_none")]
    pub auto: Option<bool>,
}

impl ApiCleanItem {
    /// A leftover process Claude started outside Switchboard (by hand, in a terminal that is gone).
    pub fn outside(&self) -> bool {
        self.by.as_deref() == Some("outside")
    }
    /// A helper Claude started by itself and left behind.
    pub fn helper(&self) -> bool {
        self.by.as_deref() == Some("claude")
    }
    /// A chat on the board (not a leftover process).
    pub fn is_chat(&self) -> bool {
        self.sid.is_some() && self.pid.is_none() && self.by.is_none()
    }
    /// Whether the cleanup card lists it. A chat the server says it puts to rest by itself (`auto`) asks for no
    /// click and is left off. Every other chat stays: one that never stops by itself, and every chat from an older
    /// server, which sends no flag. A leftover process is always listed (a helper the server stops by itself is
    /// only sent when the person asked to see those).
    pub fn listed(&self) -> bool {
        !(self.is_chat() && self.auto == Some(true))
    }
    /// The server stops it by itself, so its row asks for no click.
    pub fn stops_itself(&self) -> bool {
        self.helper() && self.auto == Some(true)
    }
    /// The row's title: the server's own for a chat or an older server's process, ours for a labelled process.
    pub fn row_title(&self) -> String {
        if self.outside() {
            "Claude started outside Switchboard".into()
        } else if self.helper() {
            "Leftover Claude helper".into()
        } else {
            self.title.clone().unwrap_or_else(|| "Chat".into())
        }
    }
    /// The row's second line: why it is listed. A helper the server stops by itself says so.
    pub fn row_why(&self) -> String {
        let why = self.why.clone().unwrap_or_default();
        if !self.stops_itself() {
            return why;
        }
        match why.trim().trim_end_matches('.') {
            "" => "Switchboard stops it on its own.".into(),
            w => format!("{w}. Switchboard stops it on its own."),
        }
    }
    /// The command line, for a labelled process that has one.
    pub fn row_cmd(&self) -> Option<String> {
        self.by.as_ref()?;
        self.cmd.as_deref().map(str::trim).filter(|c| !c.is_empty()).map(str::to_string)
    }
}

/// v2: GET /api/prefs, the New sheet's memory and the flags the server passes on.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiPrefs {
    #[serde(default)]
    pub chrome_machine: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub last: Option<ApiSetup>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub presets: Vec<ApiSetup>,
    /// Every flag Switchboard passes, and whether it takes a value.
    #[serde(default)]
    pub takes: std::collections::HashMap<String, bool>,
    #[serde(default)]
    pub aliases: std::collections::HashMap<String, String>,
    /// v2: the look every device shares: the app's theme and the terminal's scheme, size, cursor and blink.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub appearance: Option<crate::term::scheme::Appearance>,
    /// Who writes Start fresh and Compact summaries: "opus" (the default) or "sonnet".
    #[serde(default)]
    pub summary_model: Option<String>,
    /// Stop idle chats: hours a finished, cold chat is left alone before the server stops it; 0 is never. None
    /// from a server that does not do this.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub auto_stop_h: Option<f64>,
    /// Stop chats held by a leftover command: hours a chat that only a command it started keeps up is left
    /// alone; 0 is never. None from a server that does not do this.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub cmd_stop_h: Option<f64>,
    /// Show all chats: the lists also hold the chats Claude started (off: only yours). None from a server
    /// that does not hide them.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub show_all_chats: Option<bool>,
    /// Whether chats may start other chats on their own (#627). None from a server that does not know the setting.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub chat_starts: Option<bool>,
    /// "Sub-chats ask before they act", off by default (kept for older servers/apps; `never_ask` replaces it).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub sub_ask: Option<bool>,
    /// Per-provider "Never ask me before using this provider" (all true by default). None from an older server.
    #[serde(default, deserialize_with = "lenient_bool_map")]
    pub never_ask: Option<std::collections::BTreeMap<String, bool>>,
    /// "Notify me about sub-chats too", off by default. None from an older server.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub sub_notify: Option<bool>,
    /// "Messages between chats", off by default; requires explicit confirmation to enable. None from an older server.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub chat_notify: Option<bool>,
    /// How many chats that other chats started may work at a time (#914). None from a server that does not say.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub sub_limits: Option<ApiSubLimits>,
    /// Whether every chat that stops at a plan limit carries on by itself (#166). None from an older server.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub continue_at_reset: Option<bool>,
    /// Whether the home computer looks for newer model notes once a day. None from a server that does not know it.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub model_notes_updates: Option<bool>,
    /// Google Antigravity chats, on every computer (#95). None from a server that does not know them.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub antigravity: Option<bool>,
    /// OpenCode chats, the same way (#715).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub opencode: Option<bool>,
    /// GitHub Copilot chats, the same way (#716).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub copilot: Option<bool>,
    /// The opt-in switches (server/options.py): features that send chat text to Claude, and changes to each
    /// machine's own Claude setup. All off for a new server. Shown as the server words them.
    #[serde(default, deserialize_with = "lenient_vec")]
    pub options: Vec<ApiOption>,
    /// Compact long chats at: the value behind the `setup_compact_window` switch. None from an older server.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub compact: Option<ApiCompactAt>,
    /// Whether iPhone notifications are set up on the server, and what that means.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub push: Option<ApiPush>,
    /// The kinds of iPhone push the server sends, each with its own switch (held, jobs, cleanup, budget). The view
    /// lists them with their words; a plain `{kind: bool}` (the stored prefs) is read too. Empty from an older server.
    #[serde(default, deserialize_with = "notify_kinds")]
    pub notify: Vec<ApiNotify>,
    /// No notifications between two times of day (#158). None from an older server.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub quiet_hours: Option<ApiQuiet>,
    /// Phone notifications without names or words. None from an older server.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub hide_alert_text: Option<bool>,
}

/// Quiet hours, by the home computer's clock: "22:00" to "07:00". A POST may name any of the three.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiQuiet {
    pub on: bool,
    pub from: String,
    pub to: String,
}

impl ApiQuiet {
    /// The times to offer for one end: every full hour, and the one set now (a phone can set any minute). Never the
    /// other end's, which the server refuses.
    pub fn times(cur: &str, other: &str) -> Vec<String> {
        let mut all: Vec<String> = (0..24).map(|h| format!("{h:02}:00")).chain([cur.to_string()]).collect();
        all.sort();
        all.dedup();
        all.retain(|t| t != other);
        all
    }
}

impl ApiPrefs {
    /// One opt-in switch by key (`ai_auto_machine`, ...), when the server knows it.
    pub fn option(&self, key: &str) -> Option<&ApiOption> {
        self.options.iter().find(|o| o.key == key)
    }

    /// The options of one kind ("ai" or "setup"), in the server's order.
    pub fn options_of<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = &'a ApiOption> + 'a {
        self.options.iter().filter(move |o| o.kind == kind)
    }

    /// Flips one option here, as soon as it is clicked; the POST that saves it follows.
    pub fn set_option(&mut self, key: &str, on: bool) {
        if let Some(o) = self.options.iter_mut().find(|o| o.key == key) {
            o.on = on;
        }
    }

    /// Flips one kind of iPhone notification here; `notify_body` is the POST that saves it.
    pub fn set_notify(&mut self, key: &str, on: bool) {
        if let Some(n) = self.notify.iter_mut().find(|n| n.key == key) {
            n.on = on;
        }
    }

    /// Whether "Never ask me before using <provider>" is on for `provider`. Falls back to `!sub_ask` on older servers.
    pub fn never_ask_for(&self, provider: &str) -> Option<bool> {
        if let Some(map) = &self.never_ask {
            return Some(map.get(provider).copied().unwrap_or(true));
        }
        self.sub_ask.map(|ask| !ask)
    }

    /// Updates one provider's `never_ask` choice locally before the server answers.
    pub fn set_never_ask(&mut self, provider: &str, on: bool) {
        self.never_ask.get_or_insert_with(Default::default).insert(provider.to_string(), on);
    }
}

/// Deserializes an optional `{key: bool}` map leniently: bad entries are ignored, non-object yields None.
fn lenient_bool_map<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<std::collections::BTreeMap<String, bool>>, D::Error> {
    let v = Option::<serde_json::Value>::deserialize(d)?;
    Ok(v.and_then(|v| v.as_object().cloned())
        .map(|obj| obj.into_iter().filter_map(|(k, v)| v.as_bool().map(|b| (k, b))).collect()))
}

/// The POST /api/prefs body that turns one kind of iPhone notification on or off; the others stay as they are.
pub fn notify_body(key: &str, on: bool) -> serde_json::Value {
    serde_json::json!({ "notify": option_body(key, on) })
}

/// One kind of iPhone push: its key, label and what it is for, and whether it is on.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiNotify {
    pub key: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub explain: String,
    #[serde(default = "yes")]
    pub on: bool,
}

fn yes() -> bool {
    true
}

/// The kinds in the server's order, with its words, for a reply that only has `{kind: bool}`.
const NOTIFY_KINDS: [(&str, &str, &str); 5] = [
    ("ask", "Questions", "When a chat asks you something or needs a permission. One per question."),
    (
        "finished",
        "Finished chats",
        "When a chat finishes working after five minutes or more. Not for chats that other chats sent.",
    ),
    (
        "held",
        "Held messages",
        "When the guard holds a message you typed into a big chat that went cold. One per held message.",
    ),
    (
        "jobs",
        "Finished tasks",
        "When something you started from an app finishes or fails while the app isn't showing it.",
    ),
    ("budget", "Hard limit", "When the daily usage budget stops new chats."),
];

/// Nobody manages sleeping chats (#645), so an older server's "Chats not in use" kind is not shown.
const NOTIFY_GONE: &str = "cleanup";

fn notify_kinds<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<ApiNotify>, D::Error> {
    let mut kinds = every_kind(d)?;
    kinds.retain(|n| n.key != NOTIFY_GONE);
    Ok(kinds)
}

fn every_kind<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<ApiNotify>, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|x| serde_json::from_value::<ApiNotify>(x).ok())
            .filter(|n| !n.key.is_empty())
            .collect(),
        serde_json::Value::Object(m) => {
            let word = |k: &str| NOTIFY_KINDS.iter().find(|n| n.0 == k);
            let mut out: Vec<ApiNotify> = NOTIFY_KINDS
                .iter()
                .filter(|n| m.contains_key(n.0))
                .map(|(k, label, explain)| ApiNotify {
                    key: k.to_string(),
                    label: label.to_string(),
                    explain: explain.to_string(),
                    on: m.get(*k).and_then(|v| v.as_bool()) != Some(false),
                })
                .collect();
            for (k, v) in &m {
                if word(k).is_none() {
                    out.push(ApiNotify {
                        key: k.clone(),
                        label: k.clone(),
                        explain: String::new(),
                        on: v.as_bool() != Some(false),
                    });
                }
            }
            out
        }
        _ => Vec::new(),
    })
}

/// The POST /api/prefs body that turns one opt-in switch on or off: `{"<key>": true|false}`.
pub fn option_body(key: &str, on: bool) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert(key.to_string(), serde_json::Value::Bool(on));
    serde_json::Value::Object(m)
}

/// One opt-in switch: its key, its kind ("ai" sends chat text to Claude, "setup" changes each machine's Claude
/// setup), its label, whether it is on, what it does when on, and what happens when it is off.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiOption {
    pub key: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub on: bool,
    #[serde(default)]
    pub explain: String,
    #[serde(default)]
    pub off: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotifyChange {
    pub was: std::collections::BTreeMap<String, bool>,
    pub now: std::collections::BTreeMap<String, bool>,
}

/// GET /api/setup/options: every optional setting, in the words of server/options.py, for the setup screen.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiSetupOptions {
    /// Acknowledged changes on save. Older servers don't report these.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_notify: Option<NotifyChange>,
    pub options: Vec<ApiSetupOption>,
    /// The ones an update brought that nobody has been told about yet.
    #[serde(default)]
    pub new: Vec<String>,
    /// The one-time question to an earlier install, while nobody has answered it.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub ask: Option<ApiOptionAsk>,
    /// The note about settings an update brought.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub news: Option<ApiOptionNews>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiOptionAsk {
    pub keys: Vec<String>,
    pub title: String,
    pub text: String,
    /// The two answers' labels.
    pub keep: String,
    pub off: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiOptionNews {
    pub keys: Vec<String>,
    pub title: String,
    pub text: String,
    pub done: String,
}

/// One of them: what it does, what it sends or changes, what it uses of a plan (empty: nothing), and where it is
/// changed later.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiSetupOption {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub does: String,
    #[serde(default)]
    pub sends: String,
    #[serde(default)]
    pub usage: String,
    #[serde(default)]
    pub on: bool,
    #[serde(default, rename = "where")]
    pub place: String,
}

/// iPhone notifications: `ready` once the server has its APNs key, `explain` in words, and `setup`, the file to add
/// while it is not ready.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiPush {
    #[serde(default)]
    pub ready: bool,
    #[serde(default)]
    pub explain: String,
    #[serde(default)]
    pub setup: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
}

/// One model the picker offers (GET /api/models): `id` goes to --model ("opus", or a full id for a family no alias
/// covers, or a pinned older version), `detail` is the version the alias points at today ("Fable 5.2", from Claude
/// Code's own model catalog) or empty, `description` the catalog's line for it, `version` the full id behind it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiModel {
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub version: String,
    /// The effort levels this model takes and the one it starts at, as the machine's catalog says (empty: not said).
    #[serde(default, deserialize_with = "lenient_strings")]
    pub efforts: Vec<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub default_effort: Option<String>,
    /// The agent's own default model (Codex).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub default: Option<bool>,
    /// What it's good and bad at. Missing when nobody has written a note for exactly this model.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub about: Option<ApiModelAbout>,
}

/// A model's note (server/model_notes.json).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiModelAbout {
    #[serde(default)]
    pub summary: String,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub strengths: Vec<String>,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub weaknesses: Vec<String>,
    /// "2026-12-25", or only the month.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub checked: Option<String>,
}

impl ApiModelAbout {
    /// Enough to show: a sentence, and something on both sides or on neither ("Too new to say"). One side alone
    /// would read as praise or as a warning.
    pub fn usable(&self) -> bool {
        !self.summary.trim().is_empty() && self.strengths.is_empty() == self.weaknesses.is_empty()
    }
    /// "Checked December 2026"
    pub fn checked_line(&self) -> Option<String> {
        const MONTHS: [&str; 12] = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        let mut at = self.checked.as_deref()?.trim().split('-');
        let year = at.next()?.parse::<u32>().ok().filter(|y| (2000..3000).contains(y))?;
        let month = MONTHS.get(at.next()?.parse::<usize>().ok()?.checked_sub(1)?)?;
        Some(format!("Checked {month} {year}"))
    }
}

#[cfg(test)]
mod about_tests {
    use super::*;

    #[test]
    fn a_models_note_says_when_it_was_checked() {
        let line = |c: &str| ApiModelAbout { checked: Some(c.into()), ..Default::default() }.checked_line();
        assert_eq!(line("2026-12-25").as_deref(), Some("Checked December 2026"));
        assert_eq!(line("2026-01").as_deref(), Some("Checked January 2026"));
        assert_eq!((line("soon"), line("2026-13"), line("2026-00")), (None, None, None));
    }

    #[test]
    fn half_a_note_or_an_odd_one_is_not_shown() {
        let m: ApiModel =
            serde_json::from_str(r#"{"id": "x", "about": {"summary": "Fast.", "strengths": ["Speed"]}}"#).unwrap();
        assert!(!m.about.unwrap().usable());
        let new = ApiModelAbout { summary: "Too new to say.".into(), ..Default::default() };
        assert!(new.usable(), "a model nobody can judge yet still says so");
        let m: ApiModel = serde_json::from_str(r#"{"id": "x", "about": 7}"#).unwrap();
        assert_eq!(m.about, None);
    }

    #[test]
    fn sub_ask_and_sub_notify_deserialize_leniently() {
        let p: ApiPrefs =
            serde_json::from_str(r#"{"sub_ask": false, "sub_notify": true, "chat_notify": false}"#).unwrap();
        assert_eq!((p.sub_ask, p.sub_notify, p.chat_notify), (Some(false), Some(true), Some(false)));
        let old: ApiPrefs = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!((old.sub_ask, old.sub_notify, old.chat_notify), (None, None, None));
        let bad: ApiPrefs =
            serde_json::from_str(r#"{"sub_ask": "yes", "sub_notify": 1, "chat_notify": "yes"}"#).unwrap();
        assert_eq!((bad.sub_ask, bad.sub_notify, bad.chat_notify), (None, None, None));
        let s: ApiSessions = serde_json::from_str(
            r#"{"machines": [], "prefs": {"sub_ask": true, "sub_notify": false, "chat_notify": true}}"#,
        )
        .unwrap();
        assert_eq!(
            s.prefs,
            Some(ApiSessionPrefs { sub_ask: Some(true), sub_notify: Some(false), chat_notify: Some(true) })
        );
        let per: ApiPrefs =
            serde_json::from_str(r#"{"never_ask": {"claude": true, "codex": false, "silk": "bad"}}"#).unwrap();
        assert_eq!(per.never_ask_for("claude"), Some(true));
        assert_eq!(per.never_ask_for("codex"), Some(false));
        assert_eq!(per.never_ask_for("silk"), Some(true), "invalid entry falls back to true");
        let leg: ApiPrefs = serde_json::from_str(r#"{"sub_ask": true}"#).unwrap();
        assert_eq!(leg.never_ask_for("codex"), Some(false), "falls back to !sub_ask on older servers");
    }
}

/// GET /api/models: the main list, and `more`, the other versions the catalog offers (an older server sends none).
/// `efforts`: every level the machines' models take (an older server sends none).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiModels {
    #[serde(default)]
    pub models: Vec<ApiModel>,
    #[serde(default)]
    pub more: Vec<ApiModel>,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub efforts: Vec<String>,
    /// Whose models these are: "codex", "antigravity". Not said for Claude's.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub agent: Option<String>,
}

/// A New sheet setup: the last one used, or a preset.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiSetup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub flags: Vec<Vec<String>>,
    #[serde(default)]
    pub other: Option<String>,
}

/// v2: GET /api/browse, every chat on every machine.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiBrowse {
    #[serde(default)]
    pub total: Option<u64>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub rows: Vec<ApiBrowseRow>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub facets: Option<ApiFacets>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiBrowseRow {
    #[serde(default, deserialize_with = "lenient_opt", skip_serializing_if = "Option::is_none")]
    pub parent: Option<ApiChatRef>,
    pub machine: String,
    /// The agent it runs, as on a chat of the board. Only Antigravity's rows are marked by it.
    #[serde(default, deserialize_with = "lenient_opt", skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    pub sid: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub ctx: Option<f64>,
    #[serde(default)]
    pub size: Option<f64>,
    #[serde(default)]
    pub last: Option<f64>,
    /// Its file's time: what the server sorts by when it has no `last`. Missing from a server that does not send it.
    #[serde(default, deserialize_with = "lenient_opt", skip_serializing_if = "Option::is_none")]
    pub mtime: Option<f64>,
    #[serde(default)]
    pub started: Option<f64>,
    /// live | quiet | stopped | archived | replaced
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub first_prompt: Option<String>,
    #[serde(default)]
    pub last_prompt: Option<String>,
    /// One row per thread: its earlier chats, newest first, each with what Additional history shows.
    #[serde(default, deserialize_with = "lenient_vec")]
    pub history: Vec<ApiBrowseRow>,
    #[serde(default)]
    pub history_count: Option<u64>,
    /// A summary (handoff) is written for this chat.
    #[serde(default)]
    pub handoff: Option<bool>,
    /// A chat started this one (run_on): who sent it.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub sent: Option<ApiSent>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiFacets {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub machines: Vec<ApiFacetMachine>,
    /// Folders (under each machine's Claude folder) that have chats, for History's folder filter.
    #[serde(default)]
    pub folders: Vec<String>,
    #[serde(default)]
    pub states: std::collections::HashMap<String, u64>,
    /// How many chats were sent by a chat (None on an older server: History then has no filter for them).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub sent: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiFacetMachine {
    pub name: String,
    #[serde(default)]
    pub label: Option<String>,
}

/// v2: GET /api/files/<machine>?folder=<address>: one folder, or one file (`file`). The address is one of the
/// three a client may name (see `places`): `site/app` under the Claude folder, `~/Documents/site`, `@Data/work`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiFiles {
    #[serde(default)]
    pub root: String,
    /// The folder's address, as the machine writes it ("" for the Claude folder).
    #[serde(default)]
    pub folder: String,
    /// The folder as people read it: "~/Documents/site", or a full path for a place outside home.
    #[serde(default)]
    pub shown: String,
    /// May Claude work here: "yes", "ask" (never answered) or "no" (once said no in Claude's own prompt). None from
    /// an older agent, which only ever listed the Claude folder (always yes).
    #[serde(default)]
    pub trust: Option<String>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub dirs: Vec<ApiFileDir>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub files: Vec<ApiFileEntry>,
    #[serde(default)]
    pub more: bool,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub file: Option<ApiFile>,
    /// "privacy": macOS keeps the helper out of this folder (Files and Folders), so it is not empty, only closed.
    #[serde(default)]
    pub blocked: Option<String>,
    /// What to do about `blocked`, in words.
    #[serde(default)]
    pub hint: Option<String>,
}

impl ApiFiles {
    /// macOS keeps the helper out of this folder: show the switch, not an empty list.
    pub fn privacy_blocked(&self) -> bool {
        self.blocked.as_deref() == Some("privacy")
    }
}

/// v2: GET /api/places/<machine>: where the file browser and New can go on a machine. An older agent answers
/// `{old: true, roam: false, places: [claude]}`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiPlaces {
    /// Chats may start anywhere in the machine's home folder ("Anywhere in home" in Settings).
    #[serde(default)]
    pub roam: bool,
    /// The machine's agent predates places: only its Claude folder can be browsed.
    #[serde(default)]
    pub old: bool,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub places: Vec<ApiPlace>,
    #[serde(default)]
    pub os: Option<String>,
}

/// One place in the sidebar. `kind`: claude, home, desktop, documents, downloads, code, icloud, or place (one added
/// at the machine). `state`: ok, privacy (macOS keeps the helper out) or missing.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiPlace {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub shown: String,
    #[serde(default = "ok_state")]
    pub state: String,
}

fn ok_state() -> String {
    "ok".into()
}

impl ApiPlace {
    pub fn is_ok(&self) -> bool {
        self.state == "ok"
    }
    pub fn privacy(&self) -> bool {
        self.state == "privacy"
    }
    pub fn missing(&self) -> bool {
        self.state == "missing"
    }
}

impl ApiPlaces {
    /// The place an address is in: the one whose folder is the longest that contains it. The Claude folder ("")
    /// holds only plain addresses, never `~` or `@` ones.
    pub fn place_of(&self, addr: &str) -> Option<&ApiPlace> {
        let addr = addr.trim_end_matches('/');
        self.places.iter().filter(|p| crate::places::contains(&p.folder, addr)).max_by_key(|p| p.folder.len())
    }

    /// The places added at the machine (`@` ones), after the usual folders.
    pub fn added(&self) -> impl Iterator<Item = &ApiPlace> {
        self.places.iter().filter(|p| p.kind == "place")
    }

    /// The Claude folder, home and the usual folders under it, iCloud Drive.
    pub fn usual(&self) -> impl Iterator<Item = &ApiPlace> {
        self.places.iter().filter(|p| p.kind != "place")
    }
}

/// v2: GET /api/folder_check/<machine>?folder=: may Claude work there, before New sends it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiFolderCheck {
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub shown: String,
    /// "yes", "ask" or "no".
    #[serde(default)]
    pub trust: String,
}

impl ApiFolderCheck {
    /// Starting there needs the user's yes first.
    pub fn needs_yes(&self) -> bool {
        self.trust != "yes"
    }
    /// The user once said no to this folder in Claude's own prompt.
    pub fn declined(&self) -> bool {
        self.trust == "no"
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiFileDir {
    pub folder: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiFileEntry {
    pub name: String,
    #[serde(default)]
    pub size: f64,
    #[serde(default)]
    pub mtime: f64,
    /// False for a name that looks like a key or a secret: listed, never read.
    #[serde(default)]
    pub open: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiFile {
    pub name: String,
    #[serde(default)]
    pub size: f64,
    #[serde(default)]
    pub mtime: f64,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub binary: bool,
    #[serde(default)]
    pub cut: bool,
    #[serde(default)]
    pub text: Option<String>,
}

/// v2: POST /api/pair (Add a machine): a code from the hub and the line to paste on the new machine, per OS.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiPair {
    pub code: String,
    #[serde(default)]
    pub expires: f64,
    #[serde(default)]
    pub hub: String,
    #[serde(default)]
    pub install: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub note: Option<String>,
}

/// v2: GET /api/summary/<machine>/<sid>, read from the chat's transcript on its machine.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiChatSummary {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub first: Option<ApiSaid>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub recent: Vec<ApiSaid>,
    #[serde(default)]
    pub answer: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub ctx: Option<f64>,
    #[serde(default)]
    pub size: Option<f64>,
    #[serde(default)]
    pub last: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiSaid {
    #[serde(default)]
    pub ts: Option<f64>,
    #[serde(default)]
    pub text: Option<String>,
}

/// v2 (spec section 2): `{"claude_mb": 3120, "procs": 7, "orphans": [{"pid", "mb", "age_h"}]}`
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiMem {
    #[serde(default)]
    pub claude_mb: Option<f64>,
    #[serde(default)]
    pub procs: Option<f64>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub orphans: Vec<ApiOrphan>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiOrphan {
    #[serde(default)]
    pub pid: Option<f64>,
    #[serde(default)]
    pub mb: Option<f64>,
    #[serde(default)]
    pub age_h: Option<f64>,
}

/// v2: the reaper stopped this chat. `{"at", "reason": "idle" | "stalled" | "replaced", "idle_h"}`
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiReaped {
    #[serde(default)]
    pub at: Option<f64>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub idle_h: Option<f64>,
    /// "auto" (Switchboard stopped it by itself) or "user" (a click on the cleanup card). Missing on older servers.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub by: Option<String>,
}

/// A note the server keeps about a chat: what it was at when Switchboard stopped it (`stop_note`: kind "asked",
/// "working" or "command"), or what its daily scheduled-task check found (`check`: kind "schedule"). Every
/// field is optional and an odd one is dropped.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiChatNote {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub kind: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub at: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub text: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub last: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiSession {
    pub sid: String,
    /// The account it runs on ("default" when missing: a chat from before accounts).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub account: Option<String>,
    /// The agent that runs it ("claude").
    #[serde(default, deserialize_with = "lenient_opt")]
    pub agent: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    /// Relative to the machine's Claude folder; "" means the Claude folder itself; missing means use cwd.
    #[serde(default)]
    pub folder: Option<String>,
    /// Canonical project id across computers (server/projects.py), when known.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub project: Option<String>,
    /// Durable model/effort switch status (#176): pending one-message return or interrupted by restart.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub model_switch: Option<ApiModelSwitch>,
    #[serde(default)]
    pub mtime: Option<f64>,
    #[serde(default)]
    pub active: Option<f64>,
    #[serde(default)]
    pub ctx: Option<f64>,
    /// Where this chat compacts, in tokens: the computer's compact window, never past the model's own. Missing
    /// from an older helper.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub limit: Option<f64>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub cache_left: Option<f64>,
    /// An older server's word that the cache is cold (newer ones send `cache`).
    #[serde(default)]
    pub cold: Option<bool>,
    /// The server's live state (server/fleet.py derive): held | needs | parked | working | stalled | quiet. Missing on
    /// older servers; the app then reads `status` (model::session).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub activity: Option<String>,
    /// warm | cold | unknown
    #[serde(default, deserialize_with = "lenient_opt")]
    pub cache: Option<String>,
    /// When the cache goes cold, on the server's clock (epoch seconds), when known.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub cold_at: Option<f64>,
    /// When its turn began (server clock), while it works and the server knows.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub working_since: Option<f64>,
    /// ctx at or over the guard's 150k: an "expensive" badge.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub heavy: Option<bool>,
    /// "interactive" | "background" | null (closed)
    #[serde(default)]
    pub kind: Option<String>,
    /// "busy" | "idle" | "waiting" | "stopped" | "done" | null
    #[serde(default)]
    pub status: Option<String>,
    /// "working" | "blocked" | "running" | "done" | null
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub bg_id: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub handoff: Option<bool>,
    #[serde(default)]
    pub stale: Option<bool>,
    #[serde(default)]
    pub stalled: Option<bool>,
    #[serde(default)]
    pub turn_error: Option<String>,
    #[serde(default)]
    pub held: Option<bool>,
    /// This chat's own Chrome machine (the server's chrome.json), when one was picked or carried over.
    #[serde(default)]
    pub chrome_machine: Option<String>,
    #[serde(default)]
    pub repeats: Option<serde_json::Value>,
    #[serde(default)]
    pub flags: Option<ApiFlags>,
    /// v2: marked Keep running, so the reaper leaves it alone.
    #[serde(default)]
    pub keep: Option<bool>,
    /// Starred (a favorite): its tab sits at the left and comes back on launch. Follows the chat's thread.
    #[serde(default)]
    pub star: Option<bool>,
    /// Launched with Claude in Chrome, but Claude Code started it without the connection.
    #[serde(default)]
    pub chrome_missing: Option<bool>,
    /// Who started the chat: "you" or "claude". Missing from an older server.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub started_by: Option<String>,
    /// The tab group its thread is in (an id from `groups`).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub group: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub reaped: Option<ApiReaped>,
    /// v2: the root chat of its thread, and how many older chats the thread has.
    #[serde(default)]
    pub thread: Option<String>,
    #[serde(default)]
    pub history: Option<f64>,
    /// A summary written after the chat's last reply, so Start fresh does not need a new one.
    #[serde(default)]
    pub handoff_fresh: Option<bool>,
    /// Resume vs Start fresh, worked out by the agent (agent/sb.py cost_model). The apps only display it.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub cost: Option<ApiCost>,
    /// Library tools this chat was started or attached with. Missing on older servers, so it defaults to empty.
    #[serde(default, deserialize_with = "lenient_strings")]
    pub tools: Vec<String>,
    /// "auto" (the server picked its tools) or "pick" (you did). Missing on older servers.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub tools_mode: Option<String>,
    #[serde(default)]
    pub codex_tools_missing: bool,
    /// What a blocked or waiting chat wants from you (the background job's `needs`, up to 300 characters). Missing on
    /// older servers.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub needs: Option<String>,
    /// Antigravity: messages that wait on the chat's computer until its answer is done.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub queued: Option<u32>,
    /// The answer the job suggests (up to 200 characters): the details sheet's "Reply: ..." button types it.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub suggested_reply: Option<String>,
    /// What a waiting chat needs, shaped by kind (see `ask`). Present only while it waits; missing on older servers.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub ask: Option<ApiAsk>,
    /// What it asks, in short: its own questions, and the server's about its sub-chats (see `startask`).
    #[serde(default, deserialize_with = "lenient_vec")]
    pub asks: Vec<crate::startask::ApiQuestion>,
    /// Active "Don't start" sub-chat decisions for this chat (#655). Empty when none or on older servers.
    #[serde(default, deserialize_with = "lenient_vec")]
    pub sub_declines: Vec<ApiSubDecline>,
    /// It waits for something that can't be answered from an app: "terminal", "off", "prompt" or "unshown".
    #[serde(default, deserialize_with = "lenient_opt")]
    pub asks_why: Option<String>,
    /// A chat started this one (run_on): who sent it. Missing on a person's chat and on older servers.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub sent: Option<ApiSent>,
    /// The chat that started this one, or that the person started it from (#627): it sits under that chat.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub parent: Option<ApiChatRef>,
    /// Where this chat came from or went on to, when it was handed to another model (#628).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub link: Option<ApiChatLink>,
    /// What the chat was at when Switchboard stopped it by itself (a question it had asked, work in the middle,
    /// a command left running). Dropped once it runs again and has a newer message. Missing on older servers.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub stop_note: Option<ApiChatNote>,
    /// A running chat with a scheduled task: its daily check says the person is needed, in a sentence or two.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub check: Option<ApiChatNote>,
    /// Why Switchboard can't follow this chat's live status (#487, #513). Missing when followed normally.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub status_note: Option<String>,
    /// What the agent still needs from the person (#652): how many. Missing: nothing, or an older server.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub todo: Option<crate::todo::Count>,
    /// It stopped at a plan limit and can carry on once that has reset (#166).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub at_limit: Option<crate::later::AtLimit>,
    /// Its branch, who else works in the folder, and its pull request (#168), where known.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub git: Option<crate::changes::Git>,
    /// This chat took over in a switch and failed to sign in on its first reply (#664): the original chat's sid.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub handover_login_failed: Option<String>,
}

/// One active "Don't start" decision on a chat, so the details sheet can show it and take it back (#655).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiSubDecline {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub line: String,
    #[serde(default)]
    pub at: f64,
}

/// One chat, as another chat's row names it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiChatRef {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub machine: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub sid: Option<String>,
}

impl ApiChatRef {
    /// "machine:sid", when both are there.
    pub fn key(&self) -> Option<String> {
        let word = |v: &Option<String>| v.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
        Some(format!("{}:{}", word(&self.machine)?, word(&self.sid)?))
    }
}

/// `link` on a session row: `from` on the newer chat, `to` on the older one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiChatLink {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub kind: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub from: Option<ApiChatRef>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub to: Option<ApiChatRef>,
}

/// The `ask` object on a session row, as the agent builds it. Every field is optional and an odd one is dropped, so
/// `crate::ask::Ask::from_api` decides what is usable.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAsk {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub kind: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub summary: Option<String>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub options: Vec<ApiAskOption>,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub assumptions: Vec<String>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub questions: Vec<ApiAskQuestion>,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub steps: Vec<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub done_reply: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub fix: Option<ApiAskFix>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub source: Option<String>,
    /// The transcript mtime it was built from (a number or a string).
    #[serde(default, rename = "for")]
    pub at: Option<serde_json::Value>,
    /// This is an item of the chat's list (#652), and answered there: its id.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub todo: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAskOption {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub label: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub reply: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub recommended: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAskQuestion {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub q: Option<String>,
    #[serde(default, deserialize_with = "question_options")]
    pub options: Vec<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub multi: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub about_you: Option<bool>,
    /// An option's index or its label (null: none).
    #[serde(default)]
    pub recommended: Option<serde_json::Value>,
}

// Keep positions until the question's numeric recommendation has been matched.
fn question_options<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::Array(items) => items.into_iter().map(|x| x.as_str().unwrap_or_default().into()).collect(),
        _ => Vec::new(),
    })
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAskFix {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub action: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub label: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub alt_reply: Option<String>,
}

/// GET /api/usage: the plan's numbers over time. This week day by day (weekly-percent points used each local day
/// since the reset), the 5-hour window and the week now, and the final percent of past weeks, newest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiUsage {
    #[serde(default)]
    pub ok: bool,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub now: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub tz: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub five: Option<ApiUsageWindow>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub week: Option<ApiUsageWindow>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub days: Vec<ApiUsageDay>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub weeks: Vec<ApiUsageWeek>,
    /// When the 5-hour and weekly numbers were last seen, on the server's clock. None from an older server.
    #[serde(default, deserialize_with = "lenient_f64")]
    pub updated: Option<f64>,
    /// The account's own usage report, as Claude Code gave it to one machine. None from an older server, or when
    /// no machine has reported one (`account_support` says why).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub account: Option<ApiAccount>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub account_support: Option<ApiAccountSupport>,
    /// The chats that used the most since the week began. None from an older server.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub top: Option<ApiTop>,
}

/// GET /api/usage `top`: the chats that used the most of the plan since the weekly limit last reset, largest
/// first, as far as Switchboard's helpers saw. The figures are estimates from each chat's tokens (weighted the way
/// the cost estimates are), never the plan's own numbers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiTop {
    /// When the week began, on the server's clock. None while no reset is known.
    #[serde(default, deserialize_with = "lenient_f64")]
    pub since: Option<f64>,
    /// Weighted tokens of every chat on every machine this week: what `share` is a percent of.
    #[serde(default, deserialize_with = "lenient_f64")]
    pub total: Option<f64>,
    /// How many chats that total is made of (a thread counts once where the server could tell).
    #[serde(default, deserialize_with = "lenient_f64")]
    pub chats: Option<f64>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub rows: Vec<ApiTopRow>,
    /// Machines whose helper can count, all machines, and those still reading their transcripts for the first time.
    #[serde(default, deserialize_with = "lenient_f64")]
    pub able: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub machines: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub pending: Option<f64>,
}

/// One chat of `top`. A chat that was resumed, started fresh or compacted is one row with what came before it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiTopRow {
    #[serde(default, deserialize_with = "lenient_string")]
    pub machine: String,
    #[serde(default, deserialize_with = "lenient_string")]
    pub sid: String,
    #[serde(default, deserialize_with = "lenient_string")]
    pub name: String,
    /// The machine's name for people.
    #[serde(default, deserialize_with = "lenient_string")]
    pub label: String,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub weighted: Option<f64>,
    /// Percent of `total`, 0 to 100.
    #[serde(default, deserialize_with = "lenient_f64")]
    pub share: Option<f64>,
    /// The apps list this chat now, so it can be opened.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub alive: Option<bool>,
    /// A chat sent it (run_on).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub sent: Option<bool>,
    /// How many chats the row adds up.
    #[serde(default, deserialize_with = "lenient_f64")]
    pub parts: Option<f64>,
}

/// Claude Code's own usage report for the account (its /usage, structured): every limit the plan has, extra usage,
/// and the week by product. Times are on the server's clock.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAccount {
    /// Opaque fingerprint for joining usage reports within one provider.
    #[serde(default, deserialize_with = "lenient_opt", skip_serializing_if = "Option::is_none")]
    pub usage_id: Option<String>,
    /// When the report was made. None when the only try so far failed (`error` says how).
    #[serde(default, deserialize_with = "lenient_f64")]
    pub at: Option<f64>,
    /// When a report was last asked for; later than `at` when that try failed.
    #[serde(default, deserialize_with = "lenient_f64")]
    pub tried: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub error: Option<String>,
    /// The machine that asked.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub machine: Option<String>,
    /// "pro", "max", "team", "enterprise"; None for a login that is not a Claude plan.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub plan: Option<String>,
    /// False when plan limits do not apply to that machine's login (an API key, Bedrock, Vertex).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub available: Option<bool>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub limits: Vec<ApiLimit>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub extra: Option<ApiExtra>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub products: Option<ApiProducts>,
    /// Codex: the plan has a week and no 5-hour window.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub no_session: Option<bool>,
    /// Codex: the account's credits, as Codex says them.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub credits: Option<ApiCredits>,
    /// An API account (Silk Compute): it pays by credit, so a balance in money stands in for the plan windows.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub metered: Option<bool>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub balance: Option<f64>,
    /// "USD".
    #[serde(default, deserialize_with = "lenient_opt")]
    pub currency: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub plan_active: Option<bool>,
    /// What is left of the plan, in money.
    #[serde(default, deserialize_with = "lenient_f64")]
    pub plan_remaining: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub plan_allowance: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub plan_used_pct: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub resets_at: Option<f64>,
}

/// Money as the apps show it: "$42.50", or "42.50 EUR" in another currency.
pub fn money(v: f64, currency: Option<&str>) -> String {
    match currency.map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) if !c.eq_ignore_ascii_case("usd") => format!("{v:.2} {}", c.to_uppercase()),
        _ => format!("${v:.2}"),
    }
}

/// Codex credits: whether the account has any, unlimited, and the balance as Codex writes it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiCredits {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub has: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub unlimited: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub balance: Option<String>,
}

impl ApiCredits {
    /// "Unlimited", "120 credits", or None with no credits.
    pub fn text(&self) -> Option<String> {
        if self.unlimited == Some(true) {
            return Some("Unlimited".into());
        }
        if self.has != Some(true) {
            return None;
        }
        self.balance.as_deref().map(str::trim).filter(|b| !b.is_empty()).map(|b| match crate::fmt::count(b) {
            n if n == "1" => "1 credit".into(),
            n => format!("{n} credits"),
        })
    }
}

/// One limit of the plan: `kind` is "session" (the 5-hour window), "weekly_all" or "weekly_scoped" (one model or
/// surface, named by `label`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiLimit {
    #[serde(default, deserialize_with = "lenient_f64")]
    pub previous_at: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub added_at: Option<f64>,
    #[serde(default, deserialize_with = "lenient_string")]
    pub kind: String,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub pct: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub reset: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub label: Option<String>,
    /// The source's own reading: "normal", "warning", "critical".
    #[serde(default, deserialize_with = "lenient_opt")]
    pub severity: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub active: Option<bool>,
}

/// An amount in the currency's minor units (cents for USD), with how many decimals the currency has.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiMoney {
    #[serde(default, deserialize_with = "lenient_f64")]
    pub minor: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub currency: Option<String>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub exp: Option<f64>,
}

/// Extra usage: what is spent past the plan's limits this month, and the monthly limit on it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiExtra {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub enabled: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub used: Option<ApiMoney>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub limit: Option<ApiMoney>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub balance: Option<ApiMoney>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub pct: Option<f64>,
    /// Why it is off, in the source's words ("org_level_disabled_until").
    #[serde(default, deserialize_with = "lenient_opt")]
    pub reason: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub limit_reached: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub auto_reload: Option<bool>,
}

/// The week so far by product (Claude Code, Chats, Cowork, ...), as the account reports it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiProducts {
    #[serde(default, deserialize_with = "lenient_f64")]
    pub as_of: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub start: Option<f64>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub rows: Vec<ApiProduct>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiProduct {
    #[serde(default, deserialize_with = "lenient_string")]
    pub key: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub name: Option<String>,
    /// Share of the week's use so far, 0 to 100.
    #[serde(default, deserialize_with = "lenient_f64")]
    pub pct: Option<f64>,
    /// The same use as a share of the weekly limit.
    #[serde(default, deserialize_with = "lenient_f64")]
    pub of_limit: Option<f64>,
}

/// How many machines could report the account's usage (their helper is new enough), and how many are online.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAccountSupport {
    #[serde(default, deserialize_with = "lenient_f64")]
    pub able: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub online: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub machines: Option<f64>,
}

/// The 5-hour window or the week: percent used, when it resets, and (the week) the projected percent at reset.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiUsageWindow {
    #[serde(default, deserialize_with = "lenient_f64")]
    pub pct: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub reset: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub pace: Option<f64>,
}

/// One local day of this week: "2026-10-13" and the weekly-percent points used that day (None when unknown).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiUsageDay {
    #[serde(default)]
    pub day: String,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub used: Option<f64>,
}

/// A past week: when it reset and the final percent it reached.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiUsageWeek {
    #[serde(default, deserialize_with = "lenient_f64")]
    pub reset: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub pct: Option<f64>,
}

/// A number, or None for null, a string or anything else.
pub(crate) fn lenient_f64<'de, D>(d: D) -> Result<Option<f64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_f64().filter(|x| x.is_finite()))
}

/// What each choice costs, as token weights (tokens times API price ratios), for a warm and a cold cache.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiCost {
    #[serde(default)]
    pub ctx: f64,
    /// small | medium | big
    #[serde(default)]
    pub band: String,
    #[serde(default)]
    pub condensed: f64,
    #[serde(default)]
    pub condensed_guessed: bool,
    #[serde(default)]
    pub note: f64,
    #[serde(default)]
    pub summary_ready: bool,
    #[serde(default)]
    pub summary_model: Option<String>,
    #[serde(default)]
    pub resume: ApiCostResume,
    #[serde(default)]
    pub fresh: ApiCostFresh,
    /// "resume" | "fresh", for each cache state.
    #[serde(default)]
    pub pick: WarmCold,
    /// "Start fresh: about 91k (summary 79k + new chat 12k). Resume: about 290k, because the cache is cold..."
    #[serde(default)]
    pub text: WarmCold,
    /// "145k, resuming re-reads 145k; Start fresh is cheaper if you do not need the history"
    #[serde(default)]
    pub band_text: WarmCold,
    /// The "How is this estimated?" text: inputs, ratios, and that plan usage weighting is an estimate.
    #[serde(default)]
    pub how: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiCostResume {
    #[serde(default)]
    pub warm: f64,
    #[serde(default)]
    pub cold: f64,
    #[serde(default)]
    pub each: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiCostFresh {
    #[serde(default)]
    pub summary: f64,
    #[serde(default)]
    pub first: f64,
    #[serde(default)]
    pub each: f64,
    #[serde(default)]
    pub total: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WarmCold {
    #[serde(default)]
    pub warm: String,
    #[serde(default)]
    pub cold: String,
}

/// The server sends an object (`{effort, chrome, model, fast, perm, agent, remote}`); the design lab's sample sends
/// a list of ids (`["ultracode", "plan"]`). Both are accepted.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ApiFlags {
    Object(ApiFlagObject),
    List(Vec<String>),
    Other(serde_json::Value),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiFlagObject {
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub chrome: Option<bool>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub fast: Option<bool>,
    #[serde(default)]
    pub perm: Option<String>,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub remote: Option<bool>,
    /// Computer use is on for the chat's folder (Macs).
    #[serde(default)]
    pub computer: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiReplaced {
    pub sid: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub agent: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub account: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub active: Option<f64>,
    #[serde(default)]
    pub how: Option<String>,
    #[serde(default)]
    pub by: Option<ApiBy>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub bg_id: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub reaped: Option<ApiReaped>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiBy {
    #[serde(default)]
    pub sid: Option<String>,
    #[serde(default)]
    pub machine: Option<String>,
}

/// GET /api/summary, and the `summary` inside /api/sessions.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiSummary {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub matching: Vec<Vec<PermissionReview>>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub forecasts: Vec<Forecast>,
    #[serde(default)]
    pub five_hour: Option<f64>,
    #[serde(default)]
    pub seven_day: Option<f64>,
    #[serde(default)]
    pub five_hour_reset: Option<f64>,
    #[serde(default)]
    pub seven_day_reset: Option<f64>,
    #[serde(default)]
    pub week_projected: Option<f64>,
    /// When a session last saw the plan numbers (unix seconds). Switchboard learns them only when a session replies.
    #[serde(default)]
    pub limits_updated: Option<f64>,
    #[serde(default)]
    pub sessions: Option<i64>,
    #[serde(default)]
    pub running: Option<i64>,
    #[serde(default)]
    pub cold: Option<i64>,
    #[serde(default)]
    pub online: Option<i64>,
    #[serde(default)]
    pub machines: Option<i64>,
    /// v2: the one status line every client shows (server/notes.py), or null when there is nothing to say.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub note: Option<ApiNote>,
    /// Every address the server can be reached at (server/addresses.py), for the app to remember. Missing on older
    /// servers.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub addresses: Option<ApiAddresses>,
}

/// The server's own addresses: `{"port": 8130, "list": [{"kind": "lan", "host": "192.0.2.10", "url": ...}]}`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAddresses {
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub list: Vec<ApiAddress>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAddress {
    /// lan | bonjour | tailscale | magicdns
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub host: String,
    /// "http://192.0.2.10:8130"
    #[serde(default)]
    pub url: String,
}

/// The server's status note: the thing most worth knowing right now (server/notes.py).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiNote {
    /// need | cooling | burn | week | five | pace
    #[serde(default)]
    pub kind: String,
    /// need | warm | warn | bad | ok
    #[serde(default)]
    pub tone: String,
    #[serde(default)]
    pub text: String,
    /// Set when the note is about one chat.
    #[serde(default)]
    pub machine: Option<String>,
    #[serde(default)]
    pub sid: Option<String>,
}

impl ApiNote {
    /// "<machine>:<sid>" when the note is about one chat.
    pub fn key(&self) -> Option<String> {
        Some(format!("{}:{}", self.machine.as_deref()?, self.sid.as_deref()?))
    }
}

impl ApiSummary {
    /// A real Switchboard summary always carries these counts. Used by the host probe so some other
    /// device at the saved address, on another network, is never mistaken for the server.
    pub fn looks_real(&self) -> bool {
        self.sessions.is_some()
            && self.running.is_some()
            && self.cold.is_some()
            && self.online.is_some()
            && self.machines.is_some()
    }
}

/// GET /api/folders/<machine>?parent=<rel>: one level of the folder tree.
/// Without `parent` the server sends the flat list with recents (`folders: [{folder, recent}]`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiFolders {
    #[serde(default)]
    pub ok: Option<bool>,
    #[serde(default)]
    pub root: Option<String>,
    /// Present only on a tree reply.
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub folders: Vec<ApiFolder>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiFolder {
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub kids: Option<bool>,
    #[serde(default)]
    pub recent: Option<f64>,
}

/// POST replies. Jobs come back as `{ok, job, machine: "server"}`; plain verbs as the machine's reply.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiPostReply {
    #[serde(default)]
    pub ok: Option<bool>,
    #[serde(default)]
    pub job: Option<String>,
    #[serde(default)]
    pub machine: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

/// GET /api/job/server/<id>
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiJob {
    /// A card answer need not appear as a user turn in the transcript.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub answered: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub unchecked: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub need: Option<String>,
    #[serde(default)]
    pub ok: Option<bool>,
    /// "queued" | "running" | "done" | "error"
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub step: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    /// On an error: the computer may have got it all the same (a message, a start), and nobody can tell.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub maybe_sent: Option<bool>,
    /// A failed switch of models: the old chat's reply was stopped, and it doesn't go on by itself.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub stopped: Option<ApiChatRef>,
    /// What came along when a move finished.
    #[serde(default, deserialize_with = "lenient_strings")]
    pub carried: Vec<String>,
    /// What stayed behind when a move finished (e.g. uncommitted files).
    #[serde(default, deserialize_with = "lenient_strings")]
    pub not_carried: Vec<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub sid: Option<String>,
    #[serde(default)]
    pub machine: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    /// The background id of the chat a resume or new job started (spec v2 section 1: "Resume and open").
    #[serde(default)]
    pub bg_id: Option<String>,
    /// v2, a job sent to "auto": "Auto picked Laptop. Has Xcode 26." once the machine is chosen.
    #[serde(default)]
    pub picked: Option<String>,
    /// "claude" | "rules": who made that pick.
    #[serde(default)]
    pub by: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
}

/// v2: GET /api/thread/<machine>/<sid>, the thread oldest first.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiThread {
    #[serde(default)]
    pub ok: Option<bool>,
    #[serde(default)]
    pub thread: Option<String>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub chats: Vec<ApiThreadChat>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiThreadChat {
    pub machine: String,
    pub sid: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub started: Option<f64>,
    #[serde(default)]
    pub ended: Option<f64>,
    #[serde(default)]
    pub ctx: Option<f64>,
    /// fresh | resumed | continued | handoff | same-topic | linked | current
    #[serde(default)]
    pub how: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    /// The chat this thread was asked for.
    #[serde(default)]
    pub this: Option<bool>,
}

/// v2: GET /api/chats?q=&exclude=<machine>/<sid>, older chats for "This continues...".
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiChats {
    #[serde(default)]
    pub ok: Option<bool>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub chats: Vec<ApiChatPick>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiChatPick {
    pub machine: String,
    pub sid: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub started: Option<f64>,
    #[serde(default)]
    pub ended: Option<f64>,
    #[serde(default)]
    pub ctx: Option<f64>,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub in_thread: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RouteAlternative {
    pub label: String,
    pub why: String,
}

/// v2: POST /api/route, where Auto would run a task.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiRoute {
    #[serde(default)]
    pub alternatives: Vec<RouteAlternative>,
    #[serde(default)]
    pub ok: Option<bool>,
    #[serde(default)]
    pub machine: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub create: Option<bool>,
    #[serde(default)]
    pub why: Option<String>,
    /// "claude" | "rules"
    #[serde(default)]
    pub by: Option<String>,
    /// false when Claude picks are off (Settings, Let Claude pick for Auto), so the rules picked. Absent otherwise.
    #[serde(default)]
    pub ai: Option<bool>,
}

impl ApiRoute {
    /// The rules picked because Claude picks are turned off, so the app can say where to turn them on.
    pub fn ai_off(&self) -> bool {
        self.ai == Some(false)
    }
}

/// v2: the reply to the keep verb.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiKeep {
    #[serde(default)]
    pub ok: Option<bool>,
    #[serde(default)]
    pub keep: Option<bool>,
    /// The reply to the star verb.
    #[serde(default)]
    pub star: Option<bool>,
}

pub(crate) fn lenient_vec<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let v = serde_json::Value::deserialize(d)?;
    match v {
        serde_json::Value::Array(items) => {
            Ok(items.into_iter().filter_map(|x| serde_json::from_value(x).ok()).collect())
        }
        _ => Ok(Vec::new()),
    }
}

/// An optional object that is dropped (None) when it is not the expected shape, so one odd field never sinks a refresh.
pub(crate) fn lenient_opt<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(if v.is_null() { None } else { serde_json::from_value(v).ok() })
}

/// "Compact long chats at" as the server holds it (GET /api/prefs `compact`): the value, whether it is applied,
/// and the range it takes. Missing from a server that only has the switch.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiCompactAt {
    pub at: u64,
    #[serde(default)]
    pub on: bool,
    #[serde(default)]
    pub min: Option<u64>,
    #[serde(default)]
    pub max: Option<u64>,
    #[serde(default)]
    pub recommended: Option<u64>,
    #[serde(default)]
    pub stops: Vec<u64>,
}

/// One computer's own compact window, from its helper: the CLAUDE_CODE_AUTO_COMPACT_WINDOW entry in its Claude
/// Code settings (`set`, as written in `raw`, `value` as Claude Code reads it), whether Switchboard wrote it
/// (`own`), and whether a window is chosen another way there (`other`: "setting" or "models").
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiCompactSeen {
    #[serde(default)]
    pub set: bool,
    #[serde(default)]
    pub own: bool,
    #[serde(default)]
    pub value: Option<u64>,
    #[serde(default)]
    pub raw: Option<String>,
    #[serde(default)]
    pub other: Option<String>,
}

/// v2: GET /api/flags?machine=&sid=: what one chat runs with (the flags drawer's "Active now").
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiFlagsView {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub active: Vec<ApiFlagItem>,
    /// Flags on its command line Switchboard does not carry over (a relaunch leaves them out).
    #[serde(default, deserialize_with = "lenient_vec")]
    pub other: Vec<String>,
    /// "Opus · High · Asks first", for the terminal's header.
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub short: String,
    /// False when that machine's agent does not report every flag yet.
    #[serde(default)]
    pub complete: bool,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub running: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiFlagItem {
    pub name: String,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub text: String,
    /// live | key | relaunch | locked
    #[serde(default)]
    pub how: String,
}

/// v2: POST /api/flags: each change against what it runs with, and how it gets there.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiFlagsPlan {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub changes: Vec<ApiFlagChange>,
    /// Slash commands typed into the chat, in order (only when nothing needs a relaunch).
    #[serde(default)]
    pub cmds: Vec<String>,
    #[serde(default)]
    pub relaunch: bool,
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub busy: bool,
    #[serde(default)]
    pub dropped: Vec<String>,
    /// What POST /api/relaunch takes: {model, effort, flags}.
    #[serde(default)]
    pub body: serde_json::Value,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiFlagChange {
    pub name: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
    #[serde(default)]
    pub how: String,
    #[serde(default)]
    pub cmd: Option<String>,
}

/// v2: POST /api/relaunch's answer: a job, or what to run in the chat's own terminal (`need` "terminal").
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiRelaunch {
    #[serde(default)]
    pub ok: Option<bool>,
    #[serde(default)]
    pub job: Option<String>,
    #[serde(default)]
    pub need: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

/// v2: GET /api/machines (Settings): every machine as configured, in order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiMachines {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub machines: Vec<ApiMachineRow>,
    #[serde(default)]
    pub max: Option<u64>,
}

/// Live OS keep-awake status reported by the computer's helper (`held`, `battery`, `unavailable`, `off`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAwakeState {
    #[serde(default)]
    pub state: String,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub at: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiMachineRow {
    #[serde(default)]
    pub manual_form: Option<bool>,
    pub name: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub os: Option<String>,
    #[serde(default)]
    pub form: Option<String>,
    #[serde(default)]
    pub keep_awake: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub awake_state: Option<ApiAwakeState>,
    /// "link" (paired with switchboard-node) or "ssh".
    #[serde(default)]
    pub via: Option<String>,
    /// user@host for an ssh machine.
    #[serde(default)]
    pub target: Option<String>,
    /// The Claude folder as picked in Settings ("~/Desktop/Claude"); None while the machine uses its home folder.
    #[serde(default)]
    pub root: Option<String>,
    /// The Claude folder as shown: the one picked, else the one the machine reports using.
    #[serde(default)]
    pub root_shown: Option<String>,
    /// Nobody has picked this machine's Claude folder yet: Settings asks.
    #[serde(default)]
    pub needs_root: bool,
    /// Where the machine thinks its Claude folder is ("~/Desktop/Claude" on a Mac when it exists).
    #[serde(default)]
    pub root_suggest: Option<String>,
    #[serde(default)]
    pub online: Option<bool>,
    #[serde(default)]
    pub updated: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub versions: Option<ApiVersions>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub features: Vec<String>,
    /// What this computer's Claude Code settings say about the compact window, as its helper read them. None from
    /// an older helper, and when the file could not be read.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub compact: Option<ApiCompactSeen>,
    /// Auto may send work here.
    #[serde(default)]
    pub auto: bool,
    /// What Auto sees it can do, in one line.
    #[serde(default)]
    pub can: Option<String>,
    /// "Anywhere in home": chats and the file browser may go anywhere in its home folder, not only its Claude
    /// folder. None from an older server.
    #[serde(default)]
    pub roam: Option<bool>,
    /// The questions of its Antigravity chats may be answered from Switchboard. None from an older server.
    #[serde(default)]
    pub agy_answers: Option<bool>,
    /// The same for its OpenCode chats.
    #[serde(default)]
    pub opencode_answers: Option<bool>,
    /// The same for its GitHub Copilot chats.
    #[serde(default)]
    pub copilot_answers: Option<bool>,
    /// The same for its Claude chats.
    #[serde(default)]
    pub claude_answers: Option<bool>,
    /// Antigravity sub-chats start and get messages there without asking (#925). None from an older server.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub agy_free: Option<bool>,
    /// Other computers' chats may run one command on a snapshot copy here (#225). Off until turned on in Settings.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub remote_run: Option<bool>,
    /// Its own limit on chats that other chats started; 0 is no limit. None: the one for every computer.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub sub_max: Option<u32>,
    /// The file answer.on is there: they may be answered whatever the four say.
    #[serde(default)]
    pub answer_file: bool,
}

impl ApiMachineRow {
    pub fn has(&self, feature: &str) -> bool {
        self.features.iter().any(|f| f == feature)
    }
}

/// How many chats that other chats started may work at a time: of one chat, on one computer and on all. Then how many
/// tasks may wait in line, of one chat and of all. 0 is no limit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiSubLimits {
    pub chat: u32,
    pub computer: u32,
    pub all: u32,
    pub line: u32,
    pub lines: u32,
}

/// The build of Switchboard's agent and of Claude Code on a machine.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiVersions {
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub claude: Option<String>,
}

/// GET /api/machines/<name>/folders?path=: one level of folders under a machine's home folder, to pick its Claude folder.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiRootDirs {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub shown: String,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub folders: Vec<ApiRootDir>,
    #[serde(default)]
    pub current: Option<String>,
    #[serde(default)]
    pub set: bool,
    #[serde(default)]
    pub suggest: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiRootDir {
    pub name: String,
    /// Home-relative, with forward slashes.
    pub path: String,
    #[serde(default)]
    pub kids: bool,
}

/// GET /api/machines/<name>/mcp: the MCP servers Claude Code has configured there, with every secret taken out.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiMcp {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub servers: Vec<ApiMcpServer>,
    #[serde(default)]
    pub root: Option<String>,
    /// The saved agents (--agent) and output styles in that Claude Code's own folder, for the New sheet's pickers.
    /// Empty from a machine whose Switchboard predates them.
    #[serde(default, deserialize_with = "lenient_vec")]
    pub agents: Vec<ApiNamed>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub styles: Vec<ApiNamed>,
}

/// A saved agent or output style: its name and the line it describes itself with.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiNamed {
    pub name: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiMcpServer {
    pub name: String,
    /// user, local, project or plugin
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub plugin: Option<String>,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub url: Option<String>,
    /// Names only: the values never leave the machine.
    #[serde(default)]
    pub env: Vec<String>,
    #[serde(default)]
    pub headers: Vec<String>,
    #[serde(default)]
    pub status: Option<String>,
    /// For local scope: the folder under the Claude folder it belongs to.
    #[serde(default)]
    pub folder: Option<String>,
}

impl ApiMcpServer {
    /// "npx -y @modelcontextprotocol/server-github", or the URL.
    pub fn line(&self) -> String {
        match (&self.command, &self.url) {
            (Some(c), _) => {
                std::iter::once(c.as_str()).chain(self.args.iter().map(|a| a.as_str())).collect::<Vec<_>>().join(" ")
            }
            (None, Some(u)) => u.clone(),
            _ => String::new(),
        }
    }

    /// "User", "Project", "Local, in proj", "Plugin tools".
    pub fn scope_label(&self) -> String {
        match self.scope.as_str() {
            "user" => "User".into(),
            "project" => "Project".into(),
            "local" => match self.folder.as_deref().filter(|f| !f.is_empty()) {
                Some(f) => format!("Local, in {f}"),
                None => "Local".into(),
            },
            "plugin" => match &self.plugin {
                Some(p) => format!("Plugin {p}"),
                None => "Plugin".into(),
            },
            o => o.to_string(),
        }
    }
}

/// GET /api/machines/<name>/caps: what Settings shows under Capabilities.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiCapsView {
    /// Auto may send work here.
    #[serde(default)]
    pub on: bool,
    /// The user's own lines: "this machine can also do...".
    #[serde(default)]
    pub extra: Vec<String>,
    #[serde(default)]
    pub off: Vec<String>,
    /// What was found, each with its switch; None before the machine has answered.
    #[serde(default)]
    pub tools: Option<Vec<ApiCapTool>>,
    #[serde(default)]
    pub measured: Option<f64>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub can: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiCapTool {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub on: bool,
}

/// v2: POST /api/upload's answer: where the file landed on the chat's machine.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiUpload {
    #[serde(default)]
    pub ok: Option<bool>,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub error: Option<String>,
}

/// POST /api/compact: without confirm, what compacting a History thread costs; with it, the job.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiCompact {
    #[serde(default)]
    pub chats: u64,
    /// How many of them could be read (a machine that is offline leaves its chats out).
    #[serde(default)]
    pub found: u64,
    /// How many already have a written summary (those are used as they are).
    #[serde(default)]
    pub notes: u64,
    #[serde(default)]
    pub machine: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub sid: Option<String>,
    #[serde(default)]
    pub cost: Option<ApiCompactCost>,
    #[serde(default)]
    pub job: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiCompactCost {
    #[serde(default)]
    pub tokens: f64,
    #[serde(default)]
    pub summary: f64,
    #[serde(default)]
    pub first: f64,
    #[serde(default)]
    pub total: f64,
    #[serde(default)]
    pub each: f64,
    #[serde(default)]
    pub text: String,
}

/// GET /api/handoff/<machine>/<sid>: a chat's written summary.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApiHandoff {
    #[serde(default)]
    pub text: String,
}

/// A list of strings that drops anything that is not one (and reads null or a non-list as empty).
pub(crate) fn lenient_strings<'de, D>(d: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::Array(items) => items.into_iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    })
}

/// machine -> tool -> its state there.
pub type ApiLibraryMachines = std::collections::BTreeMap<String, std::collections::BTreeMap<String, ApiToolOnMachine>>;

/// GET /api/library: the tool library, the tools on for every new chat, and what each machine has.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiLibrary {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub tools: Vec<ApiTool>,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub defaults: Vec<String>,
    /// From each machine's last answer, kept while it is offline.
    #[serde(default, deserialize_with = "lenient_machine_tools")]
    pub machines: ApiLibraryMachines,
}

impl ApiLibrary {
    pub fn tool(&self, name: &str) -> Option<&ApiTool> {
        self.tools.iter().find(|t| t.name == name)
    }

    pub fn is_default(&self, name: &str) -> bool {
        self.defaults.iter().any(|d| d == name)
    }

    /// The server knows Auto (its tools say whether they are in it). An older one does not: New chat keeps the list.
    pub fn has_auto(&self) -> bool {
        self.tools.iter().any(|t| t.auto.is_some())
    }

    /// What Auto gives a chat: (skills in Auto, skills in all, MCP tools in Auto), for "All skills + 4 MCP tools". A
    /// tool that is both counts as an MCP tool.
    pub fn auto_counts(&self) -> (usize, usize, usize) {
        let mcp = |t: &ApiTool| t.kinds.iter().any(|k| k == "mcp");
        let skills: Vec<&ApiTool> = self.tools.iter().filter(|t| !mcp(t)).collect();
        let in_auto = |t: &ApiTool| t.auto != Some(false);
        (
            skills.iter().filter(|t| in_auto(t)).count(),
            skills.len(),
            self.tools.iter().filter(|t| mcp(t) && in_auto(t)).count(),
        )
    }

    /// The tool's state on `machine`, if the machine has said anything about it.
    pub fn on_machine(&self, machine: &str, tool: &str) -> Option<&ApiToolOnMachine> {
        self.machines.get(machine).and_then(|m| m.get(tool))
    }
}

fn lenient_machine_tools<'de, D>(d: D) -> Result<ApiLibraryMachines, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    let mut out = ApiLibraryMachines::new();
    if let serde_json::Value::Object(machines) = v {
        for (m, tools) in machines {
            let mut row = std::collections::BTreeMap::new();
            if let serde_json::Value::Object(tools) = tools {
                for (t, state) in tools {
                    if let Ok(st) = serde_json::from_value::<ApiToolOnMachine>(state) {
                        row.insert(t, st);
                    }
                }
            }
            out.insert(m, row);
        }
    }
    Ok(out)
}

/// One tool in the library.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiTool {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// "skill" and or "mcp".
    #[serde(default, deserialize_with = "lenient_strings")]
    pub kinds: Vec<String>,
    /// "local" (copied to machines); "hosted" is reserved.
    #[serde(default)]
    pub mode: String,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub secrets: Vec<ApiToolSecret>,
    /// A skill declares secrets: its scripts run through Claude's Bash, so Claude could read them.
    #[serde(default)]
    pub skill_secrets: bool,
    #[serde(default)]
    pub latest: u32,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub versions: Vec<ApiToolVersion>,
    /// In Auto: given to every chat that starts with tools "auto" (a skill or an MCP tool alike). None from an older
    /// server, which has no Auto.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub auto: Option<bool>,
    /// When Claude should reach for it, one line; Auto passes it on.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub when: Option<String>,
}

/// A secret a tool needs, by name only. The value lives in each machine's keychain.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiToolSecret {
    pub name: String,
    #[serde(default)]
    pub about: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiToolVersion {
    pub v: u32,
    /// Epoch seconds.
    #[serde(default)]
    pub at: f64,
    /// The machine that published it.
    #[serde(default)]
    pub by: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub note: String,
}

/// One tool on one machine.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiToolOnMachine {
    #[serde(default)]
    pub connected: bool,
    /// The version installed there, if any.
    #[serde(default)]
    pub installed: Option<u32>,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub missing_secrets: Vec<String>,
    #[serde(default)]
    pub error: Option<String>,
}

/// GET /api/library/sources?machine=: what can be imported from that machine.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiLibrarySources {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub skills: Vec<ApiSkillSource>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub mcp: Vec<ApiMcpSource>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiSkillSource {
    pub name: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub files: u64,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiMcpSource {
    pub name: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub args: Vec<String>,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub env_names: Vec<String>,
    #[serde(default)]
    pub scope: String,
}

impl ApiMcpSource {
    /// "npx -y @modelcontextprotocol/server-github".
    pub fn line(&self) -> String {
        self.command.iter().chain(self.args.iter()).map(|a| a.as_str()).collect::<Vec<_>>().join(" ")
    }
}

/// POST /api/library/import (and publish): the tool and the version it stored.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiToolStored {
    #[serde(default)]
    pub tool: String,
    #[serde(default)]
    pub version: u32,
}

#[cfg(test)]
mod board_tests {
    use super::*;

    #[test]
    fn odd_summary_rows_do_not_hide_the_server_or_the_board() {
        let raw = r#"{"machines":[{"name":"desk"}],"summary":{
            "sessions":0,"running":0,"cold":0,"online":1,"machines":1,
            "matching":[
                [{"machine":"desk","sid":"a","id":"skip","title":"","command":"","folder":"","review":""},
                 {"id":"partial"}],
                [{"machine":"desk","sid":"b","id":"keep","title":"","command":"","folder":"","review":""}]
            ],
            "forecasts":[{},{"account":"default","window":"week","first":1,"last":2,"at":3,"reset":4,"reached":false}]
        }}"#;
        let s: ApiSessions = serde_json::from_str(raw).unwrap();
        assert!(s.summary.looks_real());
        assert_eq!(s.machines.len(), 1);
        assert_eq!(s.summary.matching.len(), 1);
        assert_eq!(s.summary.matching[0][0].id, "keep");
        assert_eq!(s.summary.forecasts.len(), 1);
    }

    #[test]
    fn one_unreadable_chat_does_not_sink_the_board() {
        let raw = r#"{"machines":[
            {"name":"studio","sessions":[{"sid":"a","title":"Fine"},{"sid":"b","mtime":"soon"},{"title":"no sid"}]},
            {"name":"laptop","sessions":"none"},
            {"sessions":[]},
            7],"now":1.0}"#;
        let s: ApiSessions = serde_json::from_str(raw).expect("the board still reads");
        let names: Vec<&str> = s.machines.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["studio", "laptop"]);
        let sids: Vec<&str> = s.machines[0].sessions.iter().map(|x| x.sid.as_str()).collect();
        assert_eq!(sids, vec!["a"]);
        assert!(s.machines[1].sessions.is_empty());
    }
}

#[cfg(test)]
mod library_tests {
    use super::*;

    #[test]
    fn a_library_reads() {
        let raw = r#"{"tools":[{"name":"web-fetch","description":"Fetch blocked pages","kinds":["skill","mcp"],"mode":"local",
            "secrets":[{"name":"WEB_FETCH_KEY","about":"API key"}],"skill_secrets":true,"latest":3,
            "versions":[{"v":1,"at":1791000000,"by":"studio","sha256":"ab","size":1200,"note":""},{"v":3,"at":1791000500.5,"by":"studio","sha256":"cd","size":1300,"note":"faster"}]},
            {"name":"odd","kinds":null,"secrets":"no","versions":[{"nope":1}]}],
          "defaults":["web-fetch", 7],
          "machines":{"studio":{"web-fetch":{"connected":true,"installed":3,"missing_secrets":[],"error":null}},
                      "tower":{"web-fetch":{"connected":true,"installed":null,"missing_secrets":["WEB_FETCH_KEY"],"error":"no keychain"},"odd":"bad"},
                      "win":null}}"#;
        let lib: ApiLibrary = serde_json::from_str(raw).unwrap();
        assert_eq!(lib.tools.len(), 2);
        let t = lib.tool("web-fetch").unwrap();
        assert_eq!(t.kinds, vec!["skill", "mcp"]);
        assert!(t.skill_secrets);
        assert_eq!(t.latest, 3);
        assert_eq!(t.versions[1].note, "faster");
        assert_eq!(t.secrets[0].name, "WEB_FETCH_KEY");
        let odd = lib.tool("odd").unwrap();
        assert!(odd.kinds.is_empty() && odd.secrets.is_empty() && odd.versions.is_empty());
        assert_eq!(lib.defaults, vec!["web-fetch"]);
        assert!(lib.is_default("web-fetch") && !lib.is_default("odd"));
        assert_eq!(lib.on_machine("studio", "web-fetch").unwrap().installed, Some(3));
        let b = lib.on_machine("tower", "web-fetch").unwrap();
        assert_eq!(b.installed, None);
        assert_eq!(b.missing_secrets, vec!["WEB_FETCH_KEY"]);
        assert_eq!(b.error.as_deref(), Some("no keychain"));
        assert!(lib.on_machine("tower", "odd").is_none());
        assert!(lib.machines.get("win").unwrap().is_empty());
        assert_eq!(serde_json::from_str::<ApiLibrary>("{}").unwrap(), ApiLibrary::default());
    }

    #[test]
    fn budget_reads_leniently() {
        let raw = r#"{"budget": {"settings": {"daily": 14.3, "five_hour": null, "hard": {"on": true, "daily": 20.0}, "lifted_until": null},
          "status": {"known": true, "today": 22.0, "over_daily": true, "over_budget": true, "over_hard": true, "hard_reason": "daily",
                     "lifted": false, "blocking": true, "summary": "Today: 22% of the week."}}}"#;
        let s: ApiSessions = serde_json::from_str(raw).unwrap();
        let b = s.budget.unwrap();
        assert_eq!(b.settings().daily, Some(14.3));
        assert_eq!(b.settings().hard().on, Some(true));
        assert!(b.status().blocking() && b.status().over_daily() && !b.status().lifted());
        // Odd types drop the field, not the snapshot; an older server has no budget.
        let odd: ApiSessions =
            serde_json::from_str(r#"{"budget": {"settings": {"daily": "lots"}, "status": 3}}"#).unwrap();
        assert_eq!(odd.budget.unwrap().settings().daily, None);
        assert!(serde_json::from_str::<ApiSessions>("{}").unwrap().budget.is_none());
    }

    #[test]
    fn auto_reads_leniently() {
        // A server with Auto: tools say whether they are in it; skills count whole, MCP tools only when in Auto.
        let raw = r#"{"tools":[{"name":"a","kinds":["mcp"],"auto":true,"when":"blocked pages"},{"name":"b","kinds":["mcp"],"auto":false},
          {"name":"c","kinds":["skill"],"auto":"yes","when":null},{"name":"d","kinds":["skill"]}]}"#;
        let lib: ApiLibrary = serde_json::from_str(raw).unwrap();
        assert!(lib.has_auto());
        assert_eq!(lib.auto_counts(), (2, 2, 1));
        assert_eq!(lib.tool("a").unwrap().when.as_deref(), Some("blocked pages"));
        assert_eq!(lib.tool("c").unwrap().auto, None);
        // An older server: no Auto.
        let old: ApiLibrary = serde_json::from_str(r#"{"tools":[{"name":"a","kinds":["mcp"]}]}"#).unwrap();
        assert!(!old.has_auto());
        let s: ApiSession = serde_json::from_str(r#"{"sid":"a","tools":["x"],"tools_mode":"auto"}"#).unwrap();
        assert_eq!(s.tools_mode.as_deref(), Some("auto"));
        let s: ApiSession = serde_json::from_str(r#"{"sid":"a","tools_mode":7}"#).unwrap();
        assert_eq!(s.tools_mode, None);
    }

    #[test]
    fn sources_read() {
        let raw = r#"{"skills":[{"name":"video-notes","path":"/Users/you/.claude/skills/video-notes","files":4,"size":9100}],
          "mcp":[{"name":"github","command":"npx","args":["-y","@modelcontextprotocol/server-github"],"env_names":["GITHUB_TOKEN"],"scope":"user"},
                 {"name":"remote","command":null}]}"#;
        let s: ApiLibrarySources = serde_json::from_str(raw).unwrap();
        assert_eq!(s.skills[0].files, 4);
        assert_eq!(s.mcp.len(), 2);
        assert_eq!(s.mcp[0].env_names, vec!["GITHUB_TOKEN"]);
        assert_eq!(s.mcp[0].line(), "npx -y @modelcontextprotocol/server-github");
        assert_eq!(s.mcp[1].command, None);
        assert!(s.mcp[1].args.is_empty());
        let stored: ApiToolStored = serde_json::from_str(r#"{"ok":true,"tool":"github","version":2}"#).unwrap();
        assert_eq!(stored, ApiToolStored { tool: "github".into(), version: 2 });
    }

    #[test]
    fn session_tools_default_to_empty() {
        let old: ApiSession = serde_json::from_str(r#"{"sid":"a"}"#).unwrap();
        assert!(old.tools.is_empty());
        let null: ApiSession = serde_json::from_str(r#"{"sid":"a","tools":null}"#).unwrap();
        assert!(null.tools.is_empty());
        let new: ApiSession = serde_json::from_str(r#"{"sid":"a","tools":["web-fetch","video-notes"]}"#).unwrap();
        assert_eq!(new.tools, vec!["web-fetch", "video-notes"]);
    }
}

#[cfg(test)]
mod options_tests {
    use super::*;

    /// The shape server/options.py view() returns, inside GET /api/prefs.
    const PREFS: &str = r#"{"ok": true, "chrome_machine": null, "presets": [], "summary_model": "opus", "auto_stop_h": 6,
      "options": [
        {"key": "ai_ask_cards", "kind": "ai", "label": "Summarize waiting chats", "on": false,
         "explain": "Uses your Claude plan to write a short summary of what a waiting chat is asking. The chat's last message is sent to Claude.",
         "off": "When off, the card shows what the chat says it needs, as it said it."},
        {"key": "ai_auto_machine", "kind": "ai", "label": "Let Claude pick for Auto", "on": true,
         "explain": "Uses your Claude plan to pick the computer for a task sent to Auto.", "off": "When off, Auto picks by fixed rules."},
        {"key": "setup_explore_agent", "kind": "setup", "label": "Explore agent on Sonnet", "on": false,
         "explain": "Writes ~/.claude/agents/Explore.md on each computer.",
         "off": "When off, Switchboard deletes the file only if it's the one Switchboard wrote."},
        {"kind": "ai", "label": "no key"}, "odd"],
      "push": {"ready": false, "explain": "Notifications are off.", "setup": "~/.config/switchboard/apns.json"}}"#;

    #[test]
    fn options_and_push_read() {
        let p: ApiPrefs = serde_json::from_str(PREFS).unwrap();
        assert_eq!(p.options.len(), 3, "a row with no key, and one that is not an object, are dropped");
        assert_eq!(p.auto_stop_h, Some(6.0));
        let old: ApiPrefs = serde_json::from_str(r#"{"ok": true}"#).unwrap();
        assert_eq!(old.auto_stop_h, None, "an older server: the setting is not shown");
        assert_eq!(old.cmd_stop_h, None, "nor the 0.9.6 one");
        let new: ApiPrefs = serde_json::from_str(r#"{"auto_stop_h": 6, "cmd_stop_h": 24}"#).unwrap();
        assert_eq!(new.cmd_stop_h, Some(24.0));
        let odd: ApiPrefs = serde_json::from_str(r#"{"cmd_stop_h": "soon"}"#).unwrap();
        assert_eq!(odd.cmd_stop_h, None, "an odd value hides the row, nothing more");
        assert_eq!((old.show_all_chats, odd.show_all_chats), (None, None), "nor Show all chats");
        assert_eq!((old.antigravity, odd.antigravity), (None, None), "nor Antigravity: no switch");
        for (sent, want) in [("true", Some(true)), ("false", Some(false)), ("\"yes\"", None)] {
            let p: ApiPrefs = serde_json::from_str(&format!(r#"{{"antigravity": {sent}}}"#)).unwrap();
            assert_eq!(p.antigravity, want);
        }
        let all: ApiPrefs = serde_json::from_str(r#"{"show_all_chats": true}"#).unwrap();
        assert_eq!(all.show_all_chats, Some(true));
        let odd: ApiPrefs = serde_json::from_str(r#"{"show_all_chats": "yes"}"#).unwrap();
        assert_eq!(odd.show_all_chats, None);
        let ai: Vec<&str> = p.options_of("ai").map(|o| o.key.as_str()).collect();
        assert_eq!(ai, ["ai_ask_cards", "ai_auto_machine"]);
        assert_eq!(p.options_of("setup").count(), 1);
        let a = p.option("ai_ask_cards").unwrap();
        assert_eq!(a.label, "Summarize waiting chats");
        assert!(!a.on);
        assert!(a.off.starts_with("When off,"));
        assert!(p.option("ai_auto_machine").unwrap().on);
        let push = p.push.as_ref().unwrap();
        assert!(!push.ready);
        assert_eq!(push.setup.as_deref(), Some("~/.config/switchboard/apns.json"));
    }

    #[test]
    fn a_leftover_process_is_labelled_by_who_started_it() {
        let item = |extra: &str| -> ApiCleanItem {
            serde_json::from_str(&format!(
                r#"{{"machine": "studio", "pid": 4242, "title": "Claude process", "why": "Its terminal is gone. Started 9h ago", "mb": 310{extra}}}"#
            ))
            .unwrap()
        };
        // an older server: as before
        let old = item("");
        assert_eq!((old.row_title().as_str(), old.row_cmd()), ("Claude process", None));
        assert_eq!(old.row_why(), "Its terminal is gone. Started 9h ago");
        // a chat the server stops by itself needs no click and is not listed; any other chat is, and so is every
        // chat from an older server (no flag) and every leftover process
        let chat = |more: &str| -> ApiCleanItem {
            serde_json::from_str(&format!(
                r#"{{"machine": "studio", "sid": "a", "title": "Tax summary", "reason": "idle"{more}}}"#
            ))
            .unwrap()
        };
        assert!(chat("").is_chat() && chat("").listed(), "an older server, or a chat that never stops by itself");
        assert!(!chat(r#", "auto": true"#).listed());
        assert!(chat(r#", "auto": false"#).listed() && chat(r#", "auto": "yes""#).listed());
        assert!(!old.is_chat() && old.listed());
        assert!(!old.stops_itself());
        assert!(!serde_json::to_string(&old).unwrap().contains("\"by\""), "sent back to Stop as it came");
        let out = item(r#", "by": "outside", "cmd": " claude --resume ~/code/site ""#);
        assert_eq!(out.row_title(), "Claude started outside Switchboard");
        assert_eq!(out.row_cmd().as_deref(), Some("claude --resume ~/code/site"));
        assert_eq!(out.row_why(), "Its terminal is gone. Started 9h ago", "the server's own words");
        assert!(!out.stops_itself(), "never without a click");
        let helper = item(r#", "by": "claude", "cmd": "claude -p summarize", "auto": true"#);
        assert_eq!(helper.row_title(), "Leftover Claude helper");
        assert!(helper.stops_itself() && helper.listed(), "shown because the person asked to see helpers");
        assert_eq!(helper.row_why(), "Its terminal is gone. Started 9h ago. Switchboard stops it on its own.");
        assert!(!item(r#", "by": "claude""#).stops_itself(), "listed without auto: a click still stops it");
        assert!(!item(r#", "by": "outside", "auto": true"#).stops_itself());
        // odd values are dropped, the row stays
        let odd = item(r#", "by": 3, "cmd": ["x"], "auto": "yes""#);
        assert_eq!((odd.by, odd.cmd, odd.auto), (None, None, None));
    }

    #[test]
    fn push_ready_has_no_setup() {
        let raw = r#"{"push": {"ready": true, "explain": "Notifications go through Apple.", "setup": null}}"#;
        let push = serde_json::from_str::<ApiPrefs>(raw).unwrap().push.unwrap();
        assert!(push.ready && push.setup.is_none());
    }

    #[test]
    fn an_older_server_has_no_options() {
        let p: ApiPrefs = serde_json::from_str(r#"{"ok": true, "presets": [], "options": "nope", "push": 3}"#).unwrap();
        assert!(p.options.is_empty() && p.push.is_none() && p.option("ai_ask_cards").is_none());
    }

    #[test]
    fn set_option_and_body() {
        let mut p: ApiPrefs = serde_json::from_str(PREFS).unwrap();
        p.set_option("ai_ask_cards", true);
        assert!(p.option("ai_ask_cards").unwrap().on);
        p.set_option("not_a_key", true);
        assert_eq!(p.options.len(), 3);
        assert_eq!(option_body("setup_explore_agent", false), serde_json::json!({"setup_explore_agent": false}));
        assert_eq!(option_body("ai_chat_names", true).to_string(), r#"{"ai_chat_names":true}"#);
    }

    #[test]
    fn route_says_when_claude_picks_are_off() {
        let raw = r#"{"ok": true, "machine": "studio", "label": "Studio", "folder": "", "create": false,
            "why": "free memory", "by": "rules", "ai": false}"#;
        assert!(serde_json::from_str::<ApiRoute>(raw).unwrap().ai_off());
        let r: ApiRoute =
            serde_json::from_str(r#"{"ok": true, "machine": "studio", "by": "claude", "ms": 900}"#).unwrap();
        assert!(!r.ai_off());
    }
}

#[cfg(test)]
mod places_tests {
    use super::*;

    #[test]
    fn places_read() {
        let raw = r#"{"ok": true, "roam": true, "os": "mac", "places": [
            {"kind": "claude", "name": "Claude folder", "folder": "", "shown": "~/Desktop/Claude", "state": "ok"},
            {"kind": "home", "name": "Home", "folder": "~", "shown": "~", "state": "ok"},
            {"kind": "documents", "name": "Documents", "folder": "~/Documents", "shown": "~/Documents", "state": "ok"},
            {"kind": "downloads", "name": "Downloads", "folder": "~/Downloads", "shown": "~/Downloads", "state": "privacy"},
            {"kind": "code", "name": "Developer", "folder": "~/Developer", "shown": "~/Developer", "state": "missing"},
            {"kind": "place", "name": "Data", "folder": "@Data", "shown": "/Volumes/Data", "state": "ok"},
            "odd"]}"#;
        let p: ApiPlaces = serde_json::from_str(raw).unwrap();
        assert!(p.roam && !p.old);
        assert_eq!(p.places.len(), 6, "a row that is not an object is dropped");
        assert!(p.places[3].privacy() && p.places[4].missing() && p.places[2].is_ok());
        assert_eq!(p.place_of("~/Documents/site").unwrap().name, "Documents");
        assert_eq!(p.place_of("~/Music").unwrap().name, "Home");
        assert_eq!(p.place_of("notes").unwrap().kind, "claude");
        assert_eq!(p.place_of("@Data/work").unwrap().name, "Data");
        assert!(p.place_of("@Other").is_none());
        assert_eq!(p.added().count(), 1);
        assert_eq!(p.usual().count(), 5);
    }

    #[test]
    fn an_old_agent_has_only_its_claude_folder() {
        let raw = r#"{"ok": true, "roam": false, "old": true, "places": [{"kind": "claude", "name": "Claude folder", "folder": ""}]}"#;
        let p: ApiPlaces = serde_json::from_str(raw).unwrap();
        assert!(p.old && !p.roam);
        assert!(p.places[0].is_ok(), "no state reads as ok");
        assert!(p.place_of("~/Documents").is_none());
    }

    #[test]
    fn files_carry_the_address_trust_and_privacy() {
        let raw = r#"{"ok": true, "root": "Claude", "folder": "~/Documents/site", "shown": "~/Documents/site", "trust": "ask",
            "dirs": [{"folder": "~/Documents/site/app", "name": "app"}, {"name": "no folder"}],
            "files": [{"name": "a.md", "size": 10, "mtime": 1.5, "open": true}], "more": false}"#;
        let f: ApiFiles = serde_json::from_str(raw).unwrap();
        assert_eq!(f.folder, "~/Documents/site");
        assert_eq!(f.shown, "~/Documents/site");
        assert_eq!(f.trust.as_deref(), Some("ask"));
        assert_eq!(f.dirs.len(), 1, "a dir with no address is dropped");
        assert_eq!(f.dirs[0].folder, "~/Documents/site/app");
        assert!(!f.privacy_blocked());

        let blocked = r#"{"ok": true, "root": "Claude", "folder": "~/Downloads", "shown": "~/Downloads", "trust": "ask",
            "dirs": [], "files": [], "more": false, "blocked": "privacy",
            "hint": "macOS permission not granted for ~/Downloads."}"#;
        let f: ApiFiles = serde_json::from_str(blocked).unwrap();
        assert!(f.privacy_blocked());
        assert!(f.hint.unwrap().starts_with("macOS"));

        // An older agent: no shown, no trust.
        let old: ApiFiles =
            serde_json::from_str(r#"{"root": "/Users/you/Claude", "folder": "", "dirs": [], "files": []}"#).unwrap();
        assert!(old.trust.is_none() && old.shown.is_empty() && old.blocked.is_none());
    }

    #[test]
    fn folder_check_reads() {
        let c: ApiFolderCheck = serde_json::from_str(
            r#"{"ok": true, "folder": "~/Documents/site", "shown": "~/Documents/site", "trust": "ask"}"#,
        )
        .unwrap();
        assert!(c.needs_yes() && !c.declined());
        let c: ApiFolderCheck =
            serde_json::from_str(r#"{"ok": true, "folder": "x", "shown": "~/Claude/x", "trust": "yes"}"#).unwrap();
        assert!(!c.needs_yes());
        let c: ApiFolderCheck = serde_json::from_str(r#"{"ok": true, "folder": "~/a", "trust": "no"}"#).unwrap();
        assert!(c.needs_yes() && c.declined());
    }

    #[test]
    fn machines_say_whether_they_roam() {
        let raw = r#"{"ok": true, "machines": [{"name": "studio", "label": "Studio", "roam": false, "agy_answers": true, "answer_file": true, "features": ["places"]},
            {"name": "old", "label": "Old"}]}"#;
        let m: ApiMachines = serde_json::from_str(raw).unwrap();
        assert_eq!(m.machines[0].roam, Some(false));
        assert!(m.machines[0].has("places"));
        assert_eq!(m.machines[1].roam, None, "an older server says nothing");
        assert_eq!((m.machines[0].agy_answers, m.machines[0].answer_file), (Some(true), true));
        assert_eq!((m.machines[1].agy_answers, m.machines[1].answer_file), (None, false));
    }

    #[test]
    fn notify_kinds_read_as_the_view_lists_them() {
        let raw = r#"{"ok": true, "notify": [
            {"key": "held", "label": "Held messages", "explain": "When the guard holds a message.", "on": true},
            {"key": "jobs", "label": "Finished tasks", "explain": "When something finishes.", "on": false},
            {"label": "no key"}, 7]}"#;
        let mut p: ApiPrefs = serde_json::from_str(raw).unwrap();
        assert_eq!(p.notify.len(), 2);
        assert_eq!(p.notify[1].label, "Finished tasks");
        assert!(!p.notify[1].on);
        p.set_notify("jobs", true);
        assert!(p.notify[1].on);
        assert_eq!(notify_body("held", false), serde_json::json!({"notify": {"held": false}}));
    }

    #[test]
    fn notify_kinds_read_from_the_stored_prefs_too() {
        let raw = r#"{"ok": true, "notify": {"held": false, "jobs": true, "cleanup": true, "budget": true}}"#;
        let p: ApiPrefs = serde_json::from_str(raw).unwrap();
        let keys: Vec<&str> = p.notify.iter().map(|n| n.key.as_str()).collect();
        assert_eq!(keys, ["held", "jobs", "budget"], "in the server's order, with its words, and no chats to clean up");
        assert!(!p.notify[0].on && p.notify[1].on);
        assert_eq!(p.notify[2].label, "Hard limit");
        let list: ApiPrefs = serde_json::from_str(r#"{"notify": [{"key": "cleanup"}, {"key": "jobs"}]}"#).unwrap();
        assert_eq!(list.notify.iter().map(|n| n.key.as_str()).collect::<Vec<_>>(), ["jobs"]);
        let new: ApiPrefs =
            serde_json::from_str(r#"{"notify": {"finished": false, "held": true, "ask": true}}"#).unwrap();
        let words: Vec<(&str, bool)> = new.notify.iter().map(|n| (n.label.as_str(), n.on)).collect();
        assert_eq!(words, [("Questions", true), ("Finished chats", false), ("Held messages", true)]);
        let none: ApiPrefs = serde_json::from_str(r#"{"ok": true}"#).unwrap();
        assert!(none.notify.is_empty());
        let odd: ApiPrefs = serde_json::from_str(r#"{"notify": "x"}"#).unwrap();
        assert!(odd.notify.is_empty());
    }
}

/// GET /api/server (server/serverctl.py): Settings > Server.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiServer {
    /// "0.8.11"; empty when the server can't tell (an install from before it kept its version).
    pub version: String,
    pub commit: String,
    /// "systemd", "launchd", "plain", "windows" or "checkout".
    pub mode: String,
    /// When it started (epoch seconds).
    pub started: f64,
    pub host: String,
    pub os: String,
    pub python: String,
    pub hub: ApiServerHub,
    pub downloads: ApiServerPart,
    pub disk: Option<ApiDisk>,
    /// It can restart and update itself; when not, `why_not` says why in words.
    pub can_manage: bool,
    pub start_at_login: Option<bool>,
    pub why_not: Option<String>,
    pub update: Option<ApiServerUpdate>,
    /// The install line, which also updates it by hand.
    pub install_line: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiServerHub {
    pub installed: bool,
    pub running: bool,
    pub version: String,
    /// Terminals open through it, and computers linked to it.
    pub open: u32,
    pub linked: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiServerPart {
    pub running: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiDisk {
    pub free: u64,
    pub total: u64,
}

/// How far the last update got (selfupdate.py). `ok` is None while it runs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiServerUpdate {
    /// starting, downloading, unpacking, checking, server, hub, downloads, restarting, starting_up, done.
    pub step: String,
    pub version: String,
    pub from: String,
    pub started: f64,
    pub at: f64,
    pub ok: Option<bool>,
    pub error: Option<String>,
    pub got: u64,
    pub total: u64,
    pub finished: Option<f64>,
}

/// GET /api/server/logs
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiServerLogs {
    pub text: String,
}

impl ApiMachineRow {
    /// Human-readable status of the helper's live OS wake lock, when reported.
    pub fn awake_status_line(&self) -> Option<&'static str> {
        let state = self.awake_state.as_ref()?.state.as_str();
        match state {
            "held" => Some("Keeping awake now."),
            "battery" => Some("Paused on battery."),
            "unavailable" => Some("The operating system could not keep this computer awake."),
            "off" if self.keep_awake == Some(true) => Some("Waiting for active work."),
            _ => None,
        }
    }
}

#[cfg(test)]
mod awake_state_tests {
    use super::*;

    #[test]
    fn awake_state_deserializes_and_reports_os_hold_status() {
        for (raw_state, keep_awake, expected) in [
            (r#"{"state":"held","at":1790000000}"#, true, Some("Keeping awake now.")),
            (r#"{"state":"battery","at":1790000000}"#, true, Some("Paused on battery.")),
            (
                r#"{"state":"unavailable","at":1790000000}"#,
                true,
                Some("The operating system could not keep this computer awake."),
            ),
            (r#"{"state":"off","at":1790000000}"#, true, Some("Waiting for active work.")),
            (r#"{"state":"off","at":1790000000}"#, false, None),
            ("null", true, None),
        ] {
            let json = format!(r#"{{"name":"studio","keep_awake":{keep_awake},"awake_state":{raw_state}}}"#);
            let row: ApiMachineRow = serde_json::from_str(&json).unwrap();
            assert_eq!(row.awake_status_line(), expected, "state={raw_state} keep_awake={keep_awake}");
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Forecast {
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub group: String,
    pub account: String,
    pub window: String,
    pub first: f64,
    pub last: f64,
    pub at: f64,
    pub reset: f64,
    pub reached: bool,
}

impl Forecast {
    /// Usage lists every pool. After reset can target only the account-wide plan.
    pub fn applies(&self, account: &str, provider: &str, account_only: bool, now: f64) -> bool {
        let source = match self.provider.as_str() {
            "" if self.group.is_empty() && self.account == "default" => "claude",
            "" if self.group.is_empty() && self.account == "codex-default" => "codex",
            "" => return false,
            known => known,
        };
        self.account == account
            && source == provider
            && (!account_only || self.group.is_empty())
            && matches!(self.window.as_str(), "five" | "week")
            && (0.0..=600.).contains(&(now - self.last))
            && self.reset > now
            && (self.reached || (self.at > now && self.at < self.reset))
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PermissionReview {
    pub machine: String,
    pub sid: String,
    pub id: String,
    pub title: String,
    pub command: String,
    pub folder: String,
    pub review: String,
}
