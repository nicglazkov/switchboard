//! The board as the UI sees it: owned, plain data with everything worked out once per refresh.
//! Time-dependent answers (lamp, cache left, phrases) take `now` so a once-a-second tick re-reads them for free.

use serde::{Deserialize, Serialize};

use crate::api::{ApiCost, ApiFlags, ApiMachine, ApiMem, ApiReaped, ApiReplaced, ApiSession, ApiSessions};
use crate::fmt;
use crate::names::{self, TagKind};

pub const GUARD: u64 = 150_000;
/// Under this a chat is small: going back is cheap even with a cold cache (agent/sb.py SMALL_CTX).
pub const SMALL: u64 = 80_000;
/// Plan numbers younger than this read as now; older ones say how old they are.
pub const LIMITS_FRESH: f64 = 600.0;
/// The five-hour window: weekly numbers older than this read "at least".
pub const FIVE_WINDOW: f64 = 5.0 * 3600.0;
pub const COMPACT: u64 = crate::compact::FALLBACK;
pub const TTL: u64 = 3600;
pub const STALE_CLOSED: f64 = 2.0 * 86400.0;
pub const STALE_OPEN: f64 = 7.0 * 86400.0;
/// Waiting longer than this, a chat is parked: a muted "parked" pill, and it no longer counts as needing you
/// (no badge, no notification). Replying or opening it clears it as usual.
pub const PARKED: f64 = 24.0 * 3600.0;
/// The most of a chat's need a card shows; the details sheet shows all of it.
pub const NEEDS_CARD: usize = 120;
pub const STALLED: f64 = 6.0 * 3600.0;
/// MB: above this the machine header says how much memory Claude is using (spec v2 section 2).
pub const MEM_WARN: f64 = 2000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Lamp {
    /// A message is held by the context guard.
    Held,
    /// Claude asked something and is waiting.
    Wait,
    /// Says busy, nothing for hours.
    Stall,
    /// Working now.
    Run,
    /// Cache still warm: cheap to reply.
    Warm,
    /// Big and expired: replying re-reads everything.
    Cold,
    Idle,
}

impl Lamp {
    pub fn word(self) -> &'static str {
        match self {
            Lamp::Run => crate::chat_states::RUN,
            Lamp::Warm => crate::chat_states::WARM,
            Lamp::Held => crate::chat_states::HELD,
            Lamp::Wait => crate::chat_states::NEED,
            Lamp::Stall => crate::chat_states::STALL,
            Lamp::Cold => crate::chat_states::COLD,
            Lamp::Idle => crate::chat_states::IDLE,
        }
    }
    /// Sort rank, most urgent first.
    pub fn rank(self) -> u8 {
        match self {
            Lamp::Held => 0,
            Lamp::Wait => 1,
            Lamp::Run => 2,
            Lamp::Stall => 3,
            Lamp::Warm => 4,
            Lamp::Cold => 5,
            Lamp::Idle => 6,
        }
    }
    pub fn needs_you(self) -> bool {
        matches!(self, Lamp::Held | Lamp::Wait)
    }
}

/// What a chat is doing, as the server's derive() decided (docs/specs/2026-10-14-live-state.md), most urgent first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Activity {
    /// A message is held for it by the guard.
    Held,
    /// Claude waits on a permission prompt or a question.
    Needs,
    /// Needs, for more than a day: muted, out of the badges.
    Parked,
    /// A turn is open.
    Working,
    /// Working with no progress for more than 6 hours.
    Stalled,
    /// The turn is done.
    Quiet,
}

impl Activity {
    pub fn parse(s: &str) -> Option<Activity> {
        Some(match s {
            "held" => Activity::Held,
            "needs" => Activity::Needs,
            "parked" => Activity::Parked,
            "working" => Activity::Working,
            "stalled" => Activity::Stalled,
            "quiet" => Activity::Quiet,
            _ => return None,
        })
    }
}

/// The prompt cache, as the server knows it: warm until `cold_at`, cold after, or unknown (never a guess).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Cache {
    Warm,
    Cold,
    Unknown,
}

/// Machine data older than this (or a dropped link to the server) greys every view: "as of 2m ago".
pub const LIVE_STALE: f64 = 45.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Closed,
    Terminal,
    Background,
}

/// A chat's size, in three bands: what going back costs once the cache is cold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Band {
    /// Under 80k: going back is cheap.
    Small,
    /// 80k to 150k: resuming re-reads it all; Start fresh is cheaper if the history is not needed.
    Medium,
    /// 150k and up: the guard holds messages once it is cold.
    Big,
}

impl Band {
    pub fn of(ctx: u64) -> Band {
        if ctx < SMALL {
            Band::Small
        } else if ctx < GUARD {
            Band::Medium
        } else {
            Band::Big
        }
    }
    /// Always with the actual size: "145k, resuming re-reads 145k; Start fresh is cheaper if you do not need the
    /// history". A warm chat is cheap to reply to at any size. The same words as agent/sb.py band_words.
    pub fn words(ctx: u64, warm: bool) -> String {
        let k = fmt::k(ctx);
        if warm {
            return format!("{k}, reply while warm");
        }
        match Band::of(ctx) {
            Band::Small => format!("{k}, small, so going back is cheap"),
            Band::Medium => {
                format!("{k}, going back re-reads {k}. Start fresh is cheaper if you don't need the history")
            }
            Band::Big => format!("{k}, big: going back re-reads all {k} at full price"),
        }
    }
}

/// Online state of a machine: on, offline, or answering with an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MachineLamp {
    On,
    Off,
    Warn,
}

/// The flags a session was started with, normalized from either wire form.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Flags {
    /// ultracode | max | xhigh | high | medium | low
    pub effort: Option<String>,
    pub chrome: bool,
    /// opus | sonnet | haiku | fable, when it differs from the machine default
    pub model: Option<String>,
    pub fast: bool,
    /// plan | acceptEdits | bypassPermissions | dontAsk | default | auto
    pub perm: Option<String>,
    pub agent: Option<String>,
    pub remote: bool,
    /// Computer use is on for the chat's folder (Claude Code's built-in computer-use server; Macs only).
    #[serde(default)]
    pub computer: bool,
}

impl Flags {
    /// How many launch flags it runs with, counting the model (always set), as the board's flag button shows it.
    pub fn count(&self) -> usize {
        1 + [
            self.effort.is_some(),
            self.chrome,
            self.fast,
            self.perm.is_some(),
            self.agent.is_some(),
            self.remote,
            self.computer,
        ]
        .iter()
        .filter(|b| **b)
        .count()
    }

    pub fn from_api(f: Option<&ApiFlags>) -> Flags {
        match f {
            Some(ApiFlags::Object(o)) => Flags {
                effort: o.effort.clone().filter(|s| !s.is_empty()),
                chrome: o.chrome.unwrap_or(false),
                model: o.model.clone().filter(|s| !s.is_empty()),
                fast: o.fast.unwrap_or(false),
                perm: o.perm.clone().filter(|s| !s.is_empty()),
                agent: o.agent.clone().filter(|s| !s.is_empty()),
                remote: o.remote.unwrap_or(false),
                computer: o.computer.unwrap_or(false),
            },
            Some(ApiFlags::List(ids)) => {
                let mut f = Flags::default();
                for id in ids {
                    match id.as_str() {
                        "ultracode" | "max" | "xhigh" | "high" | "medium" | "low" => f.effort = Some(id.clone()),
                        "plan" => f.perm = Some("plan".into()),
                        "bypass" | "bypassPermissions" => f.perm = Some("bypassPermissions".into()),
                        "chrome" => f.chrome = true,
                        "remote" => f.remote = true,
                        "fast" => f.fast = true,
                        _ => {}
                    }
                }
                f
            }
            _ => Flags::default(),
        }
    }
}

/// One chip on a row or in the inspector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chip {
    pub id: String,
    pub short: String,
    pub long: String,
    /// Icon name from the shared stroke set (spark, gauge, cube, plan, unlock, globe, remote, bg, term, bolt, check, user).
    pub icon: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub machine: String,
    pub machine_label: String,
    pub sid: String,
    /// "<machine>:<sid>", unique across the fleet.
    pub key: String,
    /// The raw title as the server sent it.
    pub raw_title: String,
    /// Title without the stamp, first line only.
    pub title: String,
    pub topic: String,
    pub tag: Option<String>,
    pub tag_kind: Option<TagKind>,
    /// Folder relative to the machine's Claude folder, or a label for it, as people read it ("~/Documents/site",
    /// "iCloud Drive/Notes", "Home folder").
    pub folder: String,
    /// The folder's address as the server sent it ("" is the Claude folder, `~/...` and `@...` outside it), for
    /// matching and for sending back. Empty from an older server that sent no folder.
    pub folder_addr: String,
    pub folder_short: String,
    pub project: String,
    /// Canonical project id from the server (projects.py), shared across computers.
    #[serde(default)]
    pub project_id: Option<String>,
    /// Durable model/effort switch status (#176): interrupted by restart or waiting to return after one message.
    #[serde(default)]
    pub model_switch: Option<crate::api::ApiModelSwitch>,
    pub active: f64,
    pub ctx: u64,
    /// Where this chat compacts, in tokens, as its computer reports it; 0 when its helper is older and does not
    /// say (read it through `limit()`).
    pub ctx_limit: u64,
    /// "Opus 5.5"
    pub model: String,
    pub kind: Kind,
    pub status: Option<String>,
    pub state: Option<String>,
    pub alive: bool,
    pub held: bool,
    /// The machine this chat's Chrome work goes to (Auto, Start fresh, Continue); None = its own machine.
    pub chrome_machine: Option<String>,
    pub url: Option<String>,
    pub bg_id: Option<String>,
    pub handoff: bool,
    pub repeats: u32,
    pub stalled: bool,
    pub turn_error: Option<String>,
    pub waiting: bool,
    pub stale: bool,
    /// What it is doing, from the server (or worked out from an older server's status).
    pub activity: Activity,
    /// The cache as the server last knew it. Warm turns cold here once `cache_until` passes.
    pub cache: Cache,
    /// When the prompt cache goes cold, on this computer's clock (the server's `cold_at` corrected for clock skew);
    /// 0 when not known.
    pub cache_until: f64,
    /// When its turn began, on this computer's clock; 0 when it does not work or nobody says.
    pub working_since: f64,
    /// When its machine last answered the server, on this computer's clock (0: not known). Older than LIVE_STALE,
    /// every view greys its state.
    #[serde(default)]
    pub as_of: f64,
    pub flags: Flags,
    /// v2: marked Keep running (the reaper leaves it alone).
    pub keep: bool,
    /// Starred: its tab sits at the left and is restored on launch even when the chat has stopped.
    pub star: bool,
    /// Not running, and last active before its machine last started: the restart (a power cut, an update) ended
    /// it, nobody stopped it. A tab it had comes back on launch saying so, with Resume.
    #[serde(default)]
    pub cut: bool,
    /// Asked for Claude in Chrome, but Claude Code started the chat without it.
    #[serde(default)]
    pub chrome_missing: bool,
    /// Claude started this chat (the server's `started_by`), not you. False from a server that does not say.
    #[serde(default)]
    pub by_claude: bool,
    /// The chat it belongs to ("machine:sid"): a sub-chat, whoever started it.
    #[serde(default)]
    pub parent: Option<String>,
    /// The chat it was handed over from, and the one it was handed over to.
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub went_to: Option<String>,
    /// The account it runs on (None: the default one).
    #[serde(default)]
    pub account: Option<String>,
    /// The agent it runs: "codex", "antigravity", "opencode", or None for Claude Code.
    #[serde(default)]
    pub agent: Option<String>,
    /// Antigravity: messages that wait on its computer until its answer is done.
    #[serde(default)]
    pub queued: u32,
    /// The tab group its thread is in (an id of `Snapshot::groups`). Kept in step with `groups` by `Snapshot::regroup`.
    #[serde(default)]
    pub group: Option<String>,
    /// v2: the reaper stopped it.
    pub reaped: Option<Reaped>,
    /// v2: the root chat of its thread and how many older chats the thread has before this one.
    pub thread: Option<String>,
    pub history: u32,
    /// A current summary is written: Start fresh costs no summary run.
    pub handoff_fresh: bool,
    /// Resume vs Start fresh as the agent worked it out (agent/sb.py cost_model), when the agent is new enough.
    pub cost: Option<ApiCost>,
    /// Library tools this chat runs with (empty on older servers).
    #[serde(default)]
    pub tools: Vec<String>,
    /// "auto" or "pick": how its tools were chosen (None on older servers).
    #[serde(default)]
    pub tools_mode: Option<String>,
    #[serde(default)]
    pub codex_tools_missing: bool,
    /// What a waiting chat wants from you ("confirm option 1 or 2"), from its background job. None on older servers.
    #[serde(default)]
    pub needs: Option<String>,
    /// The answer the job suggests. Kept for older clients; this app answers through `ask` now.
    #[serde(default)]
    pub suggested_reply: Option<String>,
    /// What it needs, shaped by kind, as the agent built it (None on older servers: `ask_now` falls back to `needs`).
    #[serde(default)]
    pub ask: Option<crate::ask::Ask>,
    /// What the server asks about the chats this one wants to start or write to, the oldest first.
    #[serde(default)]
    pub starts: Vec<crate::startask::StartAsk>,
    /// Active "Don't start" sub-chat decisions for this chat (#655).
    #[serde(default)]
    pub sub_declines: Vec<crate::api::ApiSubDecline>,
    /// What a Claude chat asks itself and can be told from here, in short, the oldest first (request.rs).
    #[serde(default)]
    pub requests: Vec<crate::talk::ApiRequest>,
    /// Why what it waits for can't be answered from here ("off", "terminal", "prompt", "unshown").
    #[serde(default)]
    pub asks_why: Option<String>,
    /// That is all it waits for: the chat itself asked nothing, and may be working.
    #[serde(default)]
    pub starts_only: bool,
    /// A chat started this one (run_on): who sent it. None: the person's own chat.
    #[serde(default)]
    pub sent: Option<Sent>,
    /// What it was at when Switchboard stopped it by itself: a question it had asked, work in the middle, or a
    /// command left running. Gone once it runs again and has a newer message.
    #[serde(default)]
    pub stop_note: Option<Note>,
    /// Its daily scheduled-task check says the person is needed (a running chat only).
    #[serde(default)]
    pub check: Option<Note>,
    /// Why Switchboard can't follow this chat's status (#513). None when followed normally.
    #[serde(default)]
    pub status_note: Option<String>,
    /// What its agent still needs from the person (#652). None: nothing.
    #[serde(default)]
    pub todo: Option<crate::todo::Count>,
    /// It stopped at a plan limit and can carry on once that has reset. Its time is on the server's clock.
    #[serde(default)]
    pub at_limit: Option<crate::later::AtLimit>,
    /// Its branch and pull request, as far as the server knows them already (#168).
    #[serde(default)]
    pub git: Option<crate::changes::Git>,
    /// This chat took over in a switch and failed to sign in on its first reply (#664): the original chat's key (`machine:sid`).
    #[serde(default)]
    pub handover_login_failed: Option<String>,
}

/// A note the server keeps about a chat (`stop_note`, `check`). `at` is on this computer's clock, 0 when not known.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Note {
    /// asked | working | command (a stop note), schedule (a check)
    pub kind: String,
    pub at: f64,
    /// The question, what it was doing, the command line, or the check's sentence or two for the person.
    pub text: String,
    /// A stop note: the chat's last message.
    pub last: String,
}

impl Note {
    fn from_api(
        n: Option<&crate::api::ApiChatNote>,
        at: impl Fn(Option<f64>) -> Option<f64>,
        max: usize,
    ) -> Option<Note> {
        let n = n?;
        let kind = n.kind.clone().filter(|k| !k.trim().is_empty())?;
        Some(Note {
            kind,
            at: at(n.at).unwrap_or(0.0),
            text: text_field(n.text.as_deref(), max).unwrap_or_default(),
            last: text_field(n.last.as_deref(), 600).unwrap_or_default(),
        })
    }
}

/// The one phrase for a chat that a chat started (run_on), everywhere it is marked.
pub const SENT_BY: &str = "Started by another chat";
/// A finished task stays on the board this long after its sender read the report,
pub const SENT_READ_KEEP: f64 = 10.0 * 60.0;
/// and this long when nobody read it. After that it is in History.
pub const SENT_UNREAD_KEEP: f64 = 24.0 * 3600.0;

/// Who sent a chat that another chat started with run_on. Times are on this computer's clock, 0 when not known.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Sent {
    /// The sending chat's machine and its label; the chat's id and name when the server knows them.
    pub machine: Option<String>,
    pub label: String,
    pub sid: Option<String>,
    pub title: Option<String>,
    /// The task's id (d-...).
    pub id: Option<String>,
    pub done_at: f64,
    pub read_at: f64,
    pub stopped_at: f64,
    pub failed: bool,
}

impl Sent {
    /// The sending chat's key ("<machine>:<sid>"), when both are known.
    pub fn from_key(&self) -> Option<String> {
        Some(format!("{}:{}", self.machine.as_deref()?, self.sid.as_deref()?))
    }
    /// "from Ship the widget on Studio", or "from a chat on Studio" when the chat's name is not known.
    pub fn from_line(&self) -> String {
        match self.title.as_deref().map(names::plain).filter(|t| !t.is_empty()) {
            Some(t) => format!("from {t} on {}", self.label),
            None => format!("from a chat on {}", self.label),
        }
    }
}

/// Where a sent task stands, as its row says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SentState {
    /// Stopped at a prompt (a permission, a question mid-turn), or a message to it is held: only the person can
    /// move it on.
    Asks,
    Working,
    Stalled,
    /// Its turn is over and its sender has read the report.
    Read,
    /// Its turn is over; nobody has read the report yet.
    Done,
    /// It stopped without ever answering, or never started.
    Failed,
}

/// Why and when the reaper stopped a chat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reaped {
    pub at: f64,
    /// idle | stalled | replaced
    pub reason: String,
    pub idle_h: f64,
    /// "auto": Switchboard stopped it by itself. "user": a click on the cleanup card. None from an older server.
    #[serde(default)]
    pub by: Option<String>,
}

impl Reaped {
    fn from_api(r: Option<&ApiReaped>) -> Option<Reaped> {
        let r = r?;
        Some(Reaped {
            at: r.at.unwrap_or(0.0),
            reason: r.reason.clone().unwrap_or_else(|| "idle".into()),
            idle_h: r.idle_h.unwrap_or(0.0),
            by: r.by.clone().filter(|b| !b.is_empty()),
        })
    }
    /// Switchboard stopped it by itself: nobody chose this stop.
    pub fn auto(&self) -> bool {
        self.by.as_deref() == Some("auto")
    }
}

impl Session {
    /// Who answers in it, for a sentence: "Claude", "Codex", "Antigravity", "OpenCode" or "GitHub Copilot".
    pub fn who(&self) -> &'static str {
        if self.is_codex() {
            "Codex"
        } else if let Some(a) = self.acp() {
            a.name()
        } else {
            "Claude"
        }
    }

    /// A chat over ACP (Antigravity and others): no terminal, so opening it shows its messages (talk.rs). Of the actions it has
    /// only Stop (its answer), Rename and Dismiss, and nobody sees it start or stop.
    pub fn is_acp(&self) -> bool {
        self.acp().is_some()
    }

    /// Which of those it runs on. None: another agent.
    pub fn acp(&self) -> Option<crate::accounts::Agent> {
        crate::accounts::Agent::known(self.agent.as_deref()).filter(|a| a.is_acp())
    }

    /// A Claude Code chat: the only kind with a cache, its flags, Switchboard's tools, handoffs and fresh starts.
    pub fn is_claude(&self) -> bool {
        matches!(self.agent.as_deref(), None | Some("") | Some("claude"))
    }

    /// A Codex chat. Use the helper’s controls for available actions.
    pub fn is_codex(&self) -> bool {
        self.agent.as_deref() == Some("codex")
    }

    pub fn background(&self) -> bool {
        self.kind == Kind::Background
    }
    fn busy(&self) -> bool {
        self.activity == Activity::Working
    }
    pub fn heavy(&self) -> bool {
        self.ctx >= GUARD
    }
    pub fn band(&self) -> Band {
        Band::of(self.ctx)
    }
    /// The size and what going back costs, for the cache as it is now.
    pub fn band_words(&self, now: f64) -> String {
        Band::words(self.ctx, self.cache_left(now) > 0 || self.lamp(now) == Lamp::Run)
    }
    /// "Start fresh: about 91k (summary 79k + new chat 12k). Resume: about 290k, because the cache is cold..." for
    /// the cache as it is this second, so it changes the moment the cache cools.
    pub fn cost_line(&self, now: f64) -> Option<String> {
        let c = self.cost.as_ref()?;
        let t = if self.cache_left(now) > 0 { &c.text.warm } else { &c.text.cold };
        Some(t.trim().to_string()).filter(|t| !t.is_empty())
    }
    /// What "How is this estimated?" opens: the inputs, the ratios, and that plan weighting is an estimate.
    pub fn cost_how(&self) -> Option<String> {
        self.cost.as_ref().map(|c| c.how.trim().to_string()).filter(|t| !t.is_empty())
    }
    /// The cheaper choice by the cost model, for the cache as it is now.
    pub fn cost_pick(&self, now: f64) -> Option<crate::actions::Pick> {
        let c = self.cost.as_ref()?;
        let p = if self.cache_left(now) > 0 { &c.pick.warm } else { &c.pick.cold };
        match p.as_str() {
            "fresh" => Some(crate::actions::Pick::Fresh),
            "resume" => Some(crate::actions::Pick::Resume),
            _ => None,
        }
    }
    /// Where this chat compacts: its computer's compact window, never past the model's own. 300k when the
    /// computer does not say, as every chat was measured before.
    pub fn limit(&self) -> u64 {
        if self.ctx_limit > 0 { self.ctx_limit } else { COMPACT }
    }
    pub fn over(&self) -> bool {
        self.ctx >= self.limit()
    }
    /// "98k of 300k", against this chat's own limit.
    pub fn ctx_of_limit(&self) -> String {
        crate::compact::of_limit(self.ctx, self.limit())
    }
    /// The details sheet's "Tools: Auto (5)" or "Tools: 3 picked"; None when the server does not say how.
    pub fn tools_word(&self) -> Option<String> {
        match self.tools_mode.as_deref() {
            Some("auto") => Some(format!("Auto ({})", self.tools.len())),
            Some("pick") => Some(format!("{} picked", self.tools.len())),
            _ => None,
        }
    }
    pub fn ctx_label(&self) -> String {
        fmt::k(self.ctx)
    }
    pub fn ctx_frac(&self) -> f64 {
        (self.ctx as f64 / self.limit() as f64).min(1.0)
    }
    pub fn cache_left(&self, now: f64) -> u64 {
        if self.cache_until > 0.0 { (self.cache_until - now).round().max(0.0) as u64 } else { 0 }
    }
    pub fn cache_frac(&self, now: f64) -> f64 {
        (self.cache_left(now) as f64 / TTL as f64).min(1.0)
    }
    /// The cache this second: warm turns cold the moment `cache_until` passes, on every view at once.
    pub fn cache_now(&self, now: f64) -> Cache {
        match self.cache {
            Cache::Warm | Cache::Cold if self.cache_until > 0.0 => {
                if self.cache_until > now {
                    Cache::Warm
                } else {
                    Cache::Cold
                }
            }
            c => c,
        }
    }
    /// Known to be cold: the next message re-reads the whole context.
    pub fn is_cold(&self, now: f64) -> bool {
        self.cache_now(now) == Cache::Cold
    }
    /// The board's lamp: the server's activity, and for a quiet chat its cache. Cold is the column for big chats
    /// gone cold (going back is costly); a small cold chat sits with the quiet ones, its pill still says cold.
    /// The words every view shows come from `live::live`, which reads the same fields.
    ///
    /// A chat that asked something is "Needs you" (Wait) until it is answered, dismissed or a day old (`parked`).
    /// Its cache does not come into it: cold is a fact of its own, and the row says what an answer then costs. A
    /// parked one is placed like a quiet chat: Cold when it is cold and big, else with the quiet ones.
    pub fn lamp(&self, now: f64) -> Lamp {
        let cooled = || if self.ctx >= GUARD { Lamp::Cold } else { Lamp::Idle };
        match self.activity {
            Activity::Held => Lamp::Held,
            Activity::Needs | Activity::Parked if self.parked(now) => {
                if self.asked_cold(now) {
                    cooled()
                } else {
                    Lamp::Idle
                }
            }
            Activity::Needs | Activity::Parked => Lamp::Wait,
            Activity::Stalled => Lamp::Stall,
            Activity::Working => Lamp::Run,
            Activity::Quiet => match self.cache_now(now) {
                Cache::Warm => Lamp::Warm,
                Cache::Cold => cooled(),
                Cache::Unknown => Lamp::Idle,
            },
        }
    }
    /// Claude asked something and still waits for the answer (needs or parked), whatever the cache: what the
    /// answer card and the reply actions go by. Not the same as "Needs you" (`needs_you`), which ends after a day.
    pub fn asked(&self) -> bool {
        matches!(self.activity, Activity::Needs | Activity::Parked)
    }
    /// It asked something and its cache has since gone cold (Switchboard stops a chat only once it has), so the
    /// answer re-reads the whole chat. Said beside "Needs you", never instead of it.
    pub fn asked_cold(&self, now: f64) -> bool {
        self.asked() && !self.starts_only && (self.is_cold(now) || self.stopped())
    }
    /// The server lists it as stopped (not merely a row with no process named, which older rows and tests have).
    fn stopped(&self) -> bool {
        self.status.as_deref() == Some("stopped")
    }
    /// Switchboard stopped it by itself and it has not run since (the server's `reaped` with by "auto").
    pub fn auto_stopped(&self) -> bool {
        !self.alive && self.reaped.as_ref().is_some_and(|r| r.auto())
    }
    /// What a chat that is not running was in the middle of when it last ran: the saved text alone (what it was
    /// doing, or the command it had left running), to show under a quiet label. It says nothing of a stop. None
    /// for one that waited for an answer (its question shows instead), for one with nothing saved, and for a
    /// running chat.
    pub fn left_off(&self) -> Option<&str> {
        let n = self.stop_note.as_ref().filter(|_| !self.alive)?;
        if !matches!(n.kind.as_str(), "working" | "command") {
            return None;
        }
        Some(n.text.trim()).filter(|t| !t.is_empty())
    }
    /// A running chat's scheduled-task check found something for the person: its sentence or two. None on a
    /// chat that is not running, or held (its message comes first).
    pub fn check_line(&self) -> Option<&str> {
        let c = self.check.as_ref().filter(|_| self.alive && !self.held)?;
        Some(c.text.as_str()).filter(|t| !t.trim().is_empty())
    }
    /// Why this chat's status isn't followed, if Switchboard could not tell which program is its Codex (#513).
    pub fn status_note_line(&self) -> Option<&str> {
        self.status_note.as_deref().map(str::trim).filter(|t| !t.is_empty())
    }
    /// Its machine's data is older than LIVE_STALE (`link`: the app's own link to the server is up).
    pub fn stale_data(&self, now: f64, link: bool) -> bool {
        !link || (self.as_of > 0.0 && now - self.as_of > LIVE_STALE)
    }
    pub fn word(&self, now: f64) -> &'static str {
        if self.turn_error.is_some() {
            return crate::chat_states::FAILED;
        }
        if self.parked(now) {
            return crate::chat_states::PARKED;
        }
        // one that is not running reads as the quiet chat it is: it comes back when it is used
        self.lamp(now).word()
    }
    /// v2: can it be marked Keep running? Only a running background chat can be stopped by the reaper.
    pub fn can_keep(&self) -> bool {
        self.background() && self.alive
    }
    pub fn needs_fresh(&self, now: f64) -> bool {
        self.is_claude() && !self.held && !self.busy() && self.is_cold(now) && self.ctx >= GUARD
    }
    /// What to recommend first: a fresh start instead of going back.
    pub fn recommend_fresh(&self, now: f64) -> bool {
        // (a Codex or Antigravity chat has no Start fresh: going back is all it does)
        self.is_claude() && (self.held || self.lamp(now) == Lamp::Cold || self.needs_fresh(now))
    }

    /// Waiting for an answer for more than a day (PARKED): out of Needs you, with the quiet chats, and it no longer
    /// counts toward the badge or notifications. A held message is never parked.
    ///
    /// Switchboard may stop a chat while it waits, with its question kept. An older server calls that one "parked"
    /// whatever its age, so its age decides here.
    pub fn parked(&self, now: f64) -> bool {
        self.activity == Activity::Parked && !(self.stopped() && now - self.active <= PARKED)
    }

    /// Needs you now: held, or waiting for less than a day. What the badge, the counts and notifications go by.
    /// A task a chat sent reports to that chat, so a question in its last message is not the person's to answer:
    /// it needs you only while it is stopped at a prompt (`sent_asks`).
    pub fn needs_you(&self, now: f64) -> bool {
        self.lamp(now).needs_you() && (self.sent.is_none() || self.sent_asks(now))
    }

    /// A chat started this one with run_on.
    pub fn is_sent(&self) -> bool {
        self.sent.is_some()
    }

    /// A sent task that only the person can move on: a message to it is held, or it is stopped at a prompt (a
    /// permission, a question in the middle of its turn). Its machine says `waiting` for exactly that; a turn that
    /// ended with a question says `idle`, and its report has gone back to the sender.
    ///
    /// Like any chat's need, it lasts a day: after that the task is back in the "Sent by Claude" line, where its row
    /// still says it waits (`sent_waits`).
    pub fn sent_asks(&self, now: f64) -> bool {
        self.is_sent() && (self.held || (self.lamp(now) == Lamp::Wait && self.at_prompt()))
    }

    /// A sent task stopped at a prompt (or with a message held), however long ago: the truth its row tells.
    pub fn sent_waits(&self) -> bool {
        self.is_sent() && (self.held || (self.asked() && self.at_prompt()))
    }

    /// Only the person can move it on: it stands at a prompt, or the server asks about it.
    fn at_prompt(&self) -> bool {
        self.status.as_deref() == Some("waiting") || !self.starts.is_empty()
    }

    /// It works on while the question about another chat waits.
    pub fn works_on(&self) -> bool {
        self.starts_only && self.status.as_deref() == Some("busy")
    }

    /// It writes right now, also while a question about another chat waits.
    pub fn working(&self, now: f64) -> bool {
        self.lamp(now) == Lamp::Run || self.works_on()
    }

    /// Since when it waits for the person.
    pub fn waits_since(&self) -> f64 {
        self.starts.first().filter(|a| self.starts_only && a.asked > 0.0).map_or(self.active, |a| a.asked)
    }

    /// Where a sent task stands (None for the person's own chat).
    pub fn sent_state(&self, now: f64) -> Option<SentState> {
        let sent = self.sent.as_ref()?;
        Some(if self.sent_waits() {
            SentState::Asks
        } else {
            match self.lamp(now) {
                Lamp::Run => SentState::Working,
                Lamp::Stall => SentState::Stalled,
                _ if sent.failed || (self.ctx == 0 && !self.alive) => SentState::Failed,
                _ if sent.read_at > 0.0 => SentState::Read,
                _ => SentState::Done,
            }
        })
    }

    /// When a finished sent task finished: when its report was kept, else when it was last used.
    pub fn sent_done_at(&self) -> f64 {
        self.sent.as_ref().map(|x| x.done_at).filter(|t| *t > 0.0).unwrap_or(self.active)
    }

    /// One line for a sent task's row: "Working 4m", "Waiting for you 12m", "Done 2h ago, report read".
    pub fn sent_line(&self, now: f64) -> Option<String> {
        let span = |t: f64| fmt::mins((now - t).max(60.0) as u64);
        let ago = fmt::ago(self.sent_done_at(), now);
        Some(match self.sent_state(now)? {
            SentState::Asks if self.held => "Message on hold".to_string(),
            SentState::Asks if self.parked(now) => self.waited_days(now),
            SentState::Asks => format!("Waiting for you {}", span(self.active)),
            SentState::Working => "Working".to_string(),
            SentState::Stalled => {
                format!("No activity for {}. Open the sub-chat to check its progress.", span(self.active))
            }
            SentState::Read => format!("Done {ago}, report read"),
            SentState::Done => format!("Finished {ago}. Report unread."),
            SentState::Failed => format!("Ended without a report, {ago}"),
        })
    }

    /// Does a sent task still belong on the board? While it works or waits, always. Once finished: for
    /// SENT_READ_KEEP after its sender read the report, or SENT_UNREAD_KEEP when nobody did. Then it is in History.
    pub fn sent_on_board(&self, now: f64) -> bool {
        let Some(sent) = &self.sent else { return false };
        match self.sent_state(now) {
            Some(SentState::Read) => now - sent.read_at < SENT_READ_KEEP,
            Some(SentState::Done | SentState::Failed) => now - self.sent_done_at() < SENT_UNREAD_KEEP,
            _ => true,
        }
    }

    /// Whole days it has been waiting (at least 1).
    pub fn wait_days(&self, now: f64) -> u64 {
        (((now - self.active) / 86400.0).floor() as u64).max(1)
    }

    /// "Waiting 1 day", "Waiting 2 days"
    fn waited_days(&self, now: f64) -> String {
        let d = self.wait_days(now);
        format!("Waiting {d} {}", if d == 1 { "day" } else { "days" })
    }

    /// What a waiting chat says about itself: "Needs: <need>" while it needs you, "Waiting 2 days: <need>" once it is parked ("Waiting 2 days" with no need known), or None when the
    /// server sent no need and it is not parked (then the usual words stand). `max` clips the need, for cards
    /// (None = all of it).
    pub fn wait_line(&self, now: f64, max: Option<usize>) -> Option<String> {
        if self.held || !self.asked() {
            return None;
        }
        if self.starts_only {
            return self.needs.clone();
        }
        let need = self.needs.as_deref().map(|n| match max {
            Some(m) => clip(n, m),
            None => n.to_string(),
        });
        if self.parked(now) {
            let head = self.waited_days(now);
            return Some(match need {
                Some(n) => format!("{head}: {n}"),
                None => head,
            });
        }
        need.map(|n| format!("Needs: {n}"))
    }

    /// What to answer while it waits (not held): the agent's ask, else an open reply about its need. None otherwise.
    /// A parked chat can still be answered, so this does not go by the lamp.
    pub fn ask_now(&self, _now: f64) -> Option<crate::ask::Ask> {
        // (Antigravity's questions are answered on its own page, with its own answers)
        if self.held || !self.asked() || self.is_acp() || self.starts_only {
            return None;
        }
        Some(self.ask.clone().unwrap_or_else(|| crate::ask::Ask::open(self.needs.as_deref())))
    }

    /// The one short phrase a row says about itself.
    pub fn phrase(&self, now: f64) -> String {
        let l = self.lamp(now);
        if let Some(line) = self.parked(now).then(|| self.wait_line(now, Some(NEEDS_CARD))).flatten() {
            return line;
        }
        match l {
            Lamp::Warm => format!("Warm, {} left", fmt::mins(self.cache_left(now))),
            Lamp::Cold => {
                if self.is_codex() {
                    format!("Cold, re-reads {}", self.ctx_label())
                } else if self.handoff {
                    "Cold, handoff ready".into()
                } else {
                    "Cold, start fresh".into()
                }
            }
            Lamp::Stall => format!("Stalled {}", fmt::sago(self.active, now)),
            Lamp::Idle => {
                if self.alive && !self.background() {
                    "Open, idle".into()
                } else {
                    crate::chat_states::IDLE.into()
                }
            }
            Lamp::Held => "Message on hold".into(),
            Lamp::Wait => self.wait_line(now, Some(NEEDS_CARD)).unwrap_or_else(|| "Waiting for you".into()),
            Lamp::Run => crate::chat_states::RUN.into(),
        }
    }

    /// One plain sentence about what to do, as runs of text where `bold` marks the key words.
    pub fn explain(&self, now: f64) -> Vec<TextRun> {
        let l = self.lamp(now);
        let kk = self.ctx_label();
        let codex = self.is_codex();
        let who = self.who();
        let mut r = Runs::default();
        if self.ctx == 0 && !self.asked() && !self.is_acp() && matches!(l, Lamp::Run | Lamp::Warm | Lamp::Idle) {
            r.t(&if l == Lamp::Run {
                format!("Starting. {who} is working on the first reply.")
            } else {
                "No replies yet, so there's nothing to re-read.".to_string()
            });
        } else if self.held {
            r.t("Your last message is held because going back would re-read ")
                .b(&kk)
                .t(" tokens. ")
                .b("Start fresh")
                .t(" carries your notes and that message into a new chat.");
        } else if let Some(a) = self.starts.first().filter(|_| self.starts_only) {
            r.t(&format!("It {}. That waits for your answer.", a.title().replacen('W', "w", 1)));
        } else if self.asked() {
            r.t(&format!("{who} asked something and is waiting for your answer"));
            if self.url.is_some() {
                r.t(". ").b("Open in Claude").t(" to reply.");
            } else if self.background() {
                r.t(&format!(", on {}.", self.machine_label));
            } else {
                r.t(&format!(", in the terminal on {}.", self.machine_label));
            }
            if self.asked_cold(now) {
                r.t(" Its cache has gone cold, so your answer re-reads ").b(&kk).t(" tokens.");
            }
        } else if l == Lamp::Stall {
            let quiet = fmt::ago(self.active, now);
            let quiet = quiet.strip_suffix(" ago").unwrap_or(&quiet).to_string();
            r.t(&format!(
                "It says it's working, but nothing's happened for {quiet}. It might be stuck, so open it to check{}.",
                if self.background() && self.alive { ", or stop it" } else { "" }
            ));
        } else if self.is_acp() {
            r.t(if l == Lamp::Run {
                "Working now. A message you send waits until it's done."
            } else {
                "Open it and write to go on."
            });
        } else if codex && self.cache_now(now) == Cache::Unknown && l != Lamp::Run {
            r.t(&format!("Going back picks up where it left off, at {kk}."));
        } else if codex && self.cache_now(now) == Cache::Cold && l != Lamp::Run {
            r.t("The cache expired, so your next message re-reads all ").b(&kk).t(".");
        } else if codex && l == Lamp::Warm && self.band() != Band::Small {
            r.t("Replies stay cheap for ")
                .b(&fmt::mins(self.cache_left(now)))
                .t(". After that, going back re-reads all ")
                .b(&kk)
                .t(".");
        } else if l == Lamp::Cold {
            r.t("The cache expired, so replying here re-reads all ")
                .b(&kk)
                .t(" tokens. ")
                .b("Start fresh")
                .t(" writes a summary and opens a new chat with just your notes.");
        } else if l == Lamp::Run {
            r.t("Working now. The cache stays warm while it runs.");
        } else if l == Lamp::Warm && self.heavy() {
            r.t("Replies stay cheap for ")
                .b(&fmt::mins(self.cache_left(now)))
                .t(". After that, start fresh instead of going back.");
        } else if l == Lamp::Warm && self.band() == Band::Medium {
            r.t("Replies stay cheap for ")
                .b(&fmt::mins(self.cache_left(now)))
                .t(". After that, going back re-reads all ")
                .b(&kk)
                .t(", so Start fresh is cheaper if you don't need the history.");
        } else if l == Lamp::Warm {
            r.t("Replies stay cheap for ")
                .b(&fmt::mins(self.cache_left(now)))
                .t(&format!(", and at {kk} it stays cheap to come back to later."));
        } else if self.cache_now(now) == Cache::Unknown && matches!(self.band(), Band::Medium | Band::Big) {
            r.t("Switchboard doesn't know when this cache expires. Once it expires, resuming may read ")
                .b(&kk)
                .t(" tokens again.");
        } else if self.cache_now(now) == Cache::Unknown {
            r.t(&format!(
                "Switchboard doesn't know when this cache expires. Once it expires, resuming may read {kk} tokens again."
            ));
        } else if self.band() == Band::Medium {
            r.t("The cache expired, so going back re-reads all ")
                .b(&kk)
                .t(". ")
                .b("Start fresh")
                .t(" is cheaper if you don't need the history.");
        } else {
            r.t(&format!("The cache expired, but at {kk} going back is cheap."));
        }
        r.0
    }

    pub fn cache_text(&self, now: f64) -> String {
        if self.lamp(now) == Lamp::Run {
            "Warm while it works".into()
        } else if self.cache_left(now) > 0 {
            format!(
                "Warm for {}, until {}",
                fmt::mins(self.cache_left(now)),
                fmt::when(now + self.cache_left(now) as f64, now)
            )
        } else if self.cache_now(now) == Cache::Unknown {
            "Status unknown".into()
        } else if self.cache_until > 0.0 {
            format!("Expired {}", fmt::ago(self.cache_until, now))
        } else {
            "Expired".into()
        }
    }

    pub fn kind_text(&self) -> String {
        let k = match self.kind {
            Kind::Background => "Background",
            Kind::Terminal => "Terminal",
            Kind::Closed => "Closed",
        };
        if self.stalled { format!("{k}, stalled") } else { k.into() }
    }

    /// Chips: what it was started with and what is on. `full` adds remote control and the kind (inspector).
    /// Fixed order so a row always reads the same way: effort, model, speed, permissions, agent, tools, kind.
    pub fn chips(&self, full: bool) -> Vec<Chip> {
        let mut out = Vec::new();
        let f = &self.flags;
        let chip = |id: &str, short: &str, long: &str, icon: &str| Chip {
            id: id.into(),
            short: short.into(),
            long: long.into(),
            icon: icon.into(),
        };
        if let Some(e) = &f.effort {
            let said = (self.tag_kind == Some(TagKind::Ultra) && e == "ultracode")
                || (self.tag_kind == Some(TagKind::Max) && e == "max");
            if !said {
                out.push(match e.as_str() {
                    "ultracode" => chip("ultracode", "UltraCode", "UltraCode", "spark"),
                    "max" => chip("max", "Max", "Max effort", "gauge"),
                    "xhigh" => chip("xhigh", "xhigh", "xhigh effort", "gauge"),
                    other => {
                        let w = crate::actions::effort_word(other);
                        chip("effort", &w, &format!("{w} effort"), "gauge")
                    }
                });
            }
        }
        // The family it ran on when no model was asked for: any family but the usual one (Opus), which goes unsaid.
        let fam = self
            .model
            .split(' ')
            .next()
            .filter(|w| w.len() > 1 && w.chars().all(|c| c.is_ascii_alphabetic()) && *w != "Opus" && *w != "Unknown")
            .filter(|_| self.model.split(' ').nth(1).is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit())));
        if let Some(m) = &f.model {
            let long = if self.model.to_lowercase().starts_with(m.as_str()) { self.model.clone() } else { cap(m) };
            out.push(chip("model", &cap(m), &long, "cube"));
        } else if let Some(fam) = fam {
            out.push(chip("model", fam, &self.model, "cube"));
        }
        if f.fast {
            out.push(chip("fast", "Fast", "Fast mode", "bolt"));
        }
        if let Some(p) = &f.perm {
            out.push(match p.as_str() {
                "plan" => chip("plan", "Plan", "Plan mode", "plan"),
                "bypassPermissions" => chip("bypass", "Bypass", "Skips permissions", "unlock"),
                "acceptEdits" => chip("edits", "Edits", "Accept edits", "check"),
                "dontAsk" => chip("dontask", "Never asks", "Never asks", "unlock"),
                "default" => chip("asks", "Asks", "Asks first", "lock"),
                "auto" => chip("auto", "Auto", "Auto mode", "spark"),
                other => chip("perm", other, other, "lock"),
            });
        }
        if let Some(a) = &f.agent {
            out.push(chip("agent", a, &format!("Agent {a}"), "user"));
        }
        if f.chrome {
            out.push(chip("chrome", "Chrome", "Claude in Chrome", "globe"));
        }
        if f.computer {
            out.push(chip("computer", "Computer", "Computer use", "monitor"));
        }
        if full && f.remote {
            out.push(chip("remote", "Remote", "Remote control", "remote"));
        }
        if full {
            match self.kind {
                Kind::Background => out.push(chip("bg", "Background", "Background", "bg")),
                Kind::Terminal => out.push(chip("term", "Terminal", "Terminal", "term")),
                Kind::Closed => {}
            }
        }
        out
    }
}

fn cap(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// A run of text inside a sentence; `bold` marks the key words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextRun {
    pub text: String,
    pub bold: bool,
}

#[derive(Default)]
struct Runs(Vec<TextRun>);
impl Runs {
    fn t(&mut self, s: &str) -> &mut Self {
        self.0.push(TextRun { text: s.into(), bold: false });
        self
    }
    fn b(&mut self, s: &str) -> &mut Self {
        self.0.push(TextRun { text: s.into(), bold: true });
        self
    }
}

pub fn plain_text(runs: &[TextRun]) -> String {
    runs.iter().map(|r| r.text.as_str()).collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Replaced {
    pub machine: String,
    pub machine_label: String,
    pub sid: String,
    pub key: String,
    pub title: String,
    pub topic: String,
    pub tag: Option<String>,
    pub tag_kind: Option<TagKind>,
    pub folder: String,
    pub active: f64,
    /// fresh | resumed | cleared | renamed | same-name | continued
    pub how: Option<String>,
    pub by_sid: Option<String>,
    pub by_machine: Option<String>,
    pub kind: Kind,
    pub alive: bool,
    pub url: Option<String>,
    pub bg_id: Option<String>,
    pub reaped: Option<Reaped>,
    pub agent: Option<String>,
    pub account: Option<String>,
}

impl Replaced {
    pub fn background(&self) -> bool {
        self.kind == Kind::Background
    }
    /// The key of the chat that replaced it, if the server said.
    pub fn newer_key(&self) -> Option<String> {
        let sid = self.by_sid.as_ref()?;
        Some(format!("{}:{}", self.by_machine.as_deref().unwrap_or(&self.machine), sid))
    }
    /// "Started fresh", "Continued on Laptop", ...
    pub fn how_text(&self, label_of: impl Fn(&str) -> Option<String>) -> String {
        match self.how.as_deref() {
            Some("fresh") => "Started fresh".into(),
            Some("resumed") => "Resumed in a newer copy".into(),
            Some("cleared") => "Cleared, so it started over".into(),
            Some("renamed") => "Renamed".into(),
            Some("same-name") => "A newer chat has the same name".into(),
            Some("same-topic") => "A newer chat picked up the same topic".into(),
            Some("handoff") => "A newer chat started from its handoff".into(),
            Some("compacted") => "Compacted with its thread into a fresh chat".into(),
            Some("handover") => "Went on with another model".into(),
            Some("linked") => "You linked a newer chat to it".into(),
            Some("continued") => match &self.by_machine {
                Some(m) => format!("Continued on {}", label_of(m).unwrap_or_else(|| m.clone())),
                None => "Continued on another computer".into(),
            },
            _ => "Replaced by a newer session".into(),
        }
    }
    /// v2: a thread link (not a rename or a resume), so "Not the same topic" can split it off.
    pub fn can_split(&self) -> bool {
        matches!(self.how.as_deref(), Some("same-topic" | "linked" | "handoff"))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    #[serde(default)]
    pub form: Option<String>,
    pub name: String,
    pub label: String,
    pub os: Option<String>,
    pub online: Option<bool>,
    /// Its link is up and its last answers came too late: what it said before stands.
    #[serde(default)]
    pub slow: Option<bool>,
    pub error: Option<String>,
    pub updated: Option<f64>,
    /// The Claude folder's absolute path, as the machine reports it.
    pub root: String,
    /// Where Claude chats started in the home folder actually land (`agent/sb.py` `_home_work`, #936).
    #[serde(default)]
    pub home_work: Option<String>,
    /// "Home folder" or the Claude folder's last segment.
    pub root_label: String,
    pub sessions: Vec<Session>,
    pub replaced: Vec<Replaced>,
    /// v2: Claude's memory on it.
    pub mem: Option<Mem>,
    /// v2: what it can do, one line ("iOS, Android SDK, CUDA (RTX GPU)"); None when its caps are off.
    pub can: Option<String>,
    /// v2: it shares what it can do, so Auto may pick it.
    pub has_caps: bool,
    /// v2: what its agent can do ("browse", "rename", "summary", "flags", ...).
    #[serde(default)]
    pub features: Vec<String>,
    /// Per-agent capabilities reported by the helper's adapters (#173). Empty on older helpers.
    #[serde(default)]
    pub agent_features: std::collections::BTreeMap<String, Vec<String>>,
    /// v2: Claude in Chrome there.
    #[serde(default)]
    pub chrome: Option<crate::api::ApiChrome>,
    /// Computer use there, as its agent says; None from an older agent or server.
    #[serde(default)]
    pub computer_use: Option<crate::api::ApiComputerUse>,
    /// Antigravity there, when the setting is on and its helper can do it.
    #[serde(default)]
    pub antigravity: Option<crate::talk::ApiAcp>,
    /// OpenCode there, the same way.
    #[serde(default)]
    pub opencode: Option<crate::talk::ApiAcp>,
    /// GitHub Copilot there, the same way.
    #[serde(default)]
    pub copilot: Option<crate::talk::ApiAcp>,
    /// Whether Claude Code and Codex can be installed or updated there from here.
    #[serde(default)]
    pub agent_setup: Option<crate::setup::ApiSetups>,
    /// v2: the machine Chrome sessions go to first.
    #[serde(default)]
    pub chrome_pref: bool,
    /// Setup problems its agent found.
    #[serde(default)]
    pub setup: Vec<crate::api::ApiSetupIssue>,
    /// Its accounts as its helper reports them (empty: only the default one).
    #[serde(default)]
    pub accounts: Vec<crate::accounts::ApiAccountRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mem {
    pub claude_mb: f64,
    pub procs: u32,
    /// Leftover claude processes nothing is using, and their memory.
    pub orphans: u32,
    pub orphan_mb: f64,
}

/// Memory as finely as it is shown (fmt::mem: tenths of a GB from 1000 MB), still on its side of MEM_WARN.
fn mem_shown(mb: f64) -> f64 {
    if mb < 1000.0 {
        return mb.round();
    }
    let tenths = (mb / 100.0).round() * 100.0;
    if mb > MEM_WARN { tenths.max(MEM_WARN + 1.0) } else { tenths }
}

impl Mem {
    fn from_api(m: Option<&ApiMem>) -> Option<Mem> {
        let m = m?;
        Some(Mem {
            claude_mb: m.claude_mb.unwrap_or(0.0).max(0.0),
            procs: m.procs.unwrap_or(0.0).max(0.0) as u32,
            orphans: m.orphans.len() as u32,
            orphan_mb: m.orphans.iter().map(|o| o.mb.unwrap_or(0.0).max(0.0)).sum(),
        })
    }
}

pub fn computer_kind(form: Option<&str>) -> &'static str {
    match form {
        Some("laptop") => "Laptop",
        Some("desktop") => "Desktop",
        Some("server") => "Server",
        Some("mini") => "Mini",
        _ => "Computer",
    }
}

pub fn computer_icon(form: Option<&str>, os: Option<&str>) -> &'static str {
    match form {
        Some("laptop") => "laptop",
        Some("mini") => "mini",
        Some("server") => "server",
        Some("desktop") if os == Some("mac") => "mac",
        Some("desktop") => "tower",
        _ => "desktop",
    }
}

#[test]
fn computer_kind_wins_over_os() {
    assert_eq!(computer_icon(Some("laptop"), Some("linux")), "laptop");
    assert_eq!(computer_icon(Some("server"), Some("mac")), "server");
    assert_eq!(computer_icon(Some("mini"), None), "mini");
    assert_eq!(computer_icon(Some("desktop"), Some("windows")), "tower");
    assert_eq!(computer_kind(None), "Computer");
    assert_eq!(computer_kind(Some("unknown")), "Computer");
    assert_eq!(computer_icon(None, Some("windows")), "desktop");
    assert_eq!(computer_icon(Some("unknown"), Some("mac")), "desktop");
}

impl Machine {
    /// Earlier Windows helpers could install Codex but had no terminal host.
    pub fn needs_windows_codex_update(&self) -> bool {
        self.os.as_deref() == Some("windows") && !self.features.iter().any(|f| f == "codex_windows")
    }

    /// How `agent` (Antigravity, OpenCode) stands there, while it is on.
    pub fn acp(&self, agent: crate::accounts::Agent) -> Option<&crate::talk::ApiAcp> {
        match agent {
            crate::accounts::Agent::Antigravity => self.antigravity.as_ref(),
            crate::accounts::Agent::OpenCode => self.opencode.as_ref(),
            crate::accounts::Agent::Copilot => self.copilot.as_ref(),
            _ => None,
        }
    }

    /// "Claude is using 3.1 GB on Studio, 410 MB of it in a process nothing is using", only above 2 GB.
    pub fn mem_line(&self) -> Option<String> {
        let m = self.mem.as_ref().filter(|m| m.claude_mb > MEM_WARN)?;
        let mut out = format!("Claude is using {} on {}", fmt::mem(m.claude_mb), self.label);
        if m.orphans > 0 {
            let what = if m.orphans == 1 { "a process".to_string() } else { format!("{} processes", m.orphans) };
            out.push_str(&format!(", {} of it in {what} nothing is using", fmt::mem(m.orphan_mb)));
        }
        Some(out)
    }
    /// "3.1 GB" for the machine's row in a list, only above 2 GB.
    pub fn mem_short(&self) -> Option<String> {
        self.mem.as_ref().filter(|m| m.claude_mb > MEM_WARN).map(|m| fmt::mem(m.claude_mb))
    }
    pub fn lamp(&self) -> MachineLamp {
        match self.online {
            Some(false) => MachineLamp::Off,
            None => MachineLamp::Warn,
            Some(true) if self.error.is_some() => MachineLamp::Warn,
            Some(true) => MachineLamp::On,
        }
    }
    pub fn is_offline(&self) -> bool {
        self.online == Some(false)
    }
}

/// Plan usage: the weekly and five-hour windows.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub week: Option<f64>,
    pub week_projected: Option<f64>,
    pub week_reset: Option<f64>,
    pub five_hour: Option<f64>,
    pub five_hour_reset: Option<f64>,
    /// v2: the server's status note (server/notes.py). The apps never write advice of their own.
    #[serde(default)]
    pub note: Option<crate::api::ApiNote>,
    /// When a session last saw these numbers. Usage in the Claude apps does not reach Switchboard until a
    /// session replies, so old numbers say how old they are.
    #[serde(default)]
    pub updated: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tone {
    Ok,
    Warn,
    Bad,
}

impl Plan {
    /// Red needs real use behind it: early in the week a small number can project past 100, and that is worth
    /// amber at most. Past half the week's limit a projection over 100 is red, and so is 90% used whatever the pace.
    pub fn week_tone(&self) -> Tone {
        let used = self.week.unwrap_or(0.0);
        match self.week_projected {
            None => {
                if used >= 80.0 {
                    Tone::Bad
                } else if used >= 50.0 {
                    Tone::Warn
                } else {
                    Tone::Ok
                }
            }
            Some(p) => {
                if used >= 90.0 || (p > 100.0 && used >= 50.0) {
                    Tone::Bad
                } else if p > 85.0 {
                    Tone::Warn
                } else {
                    Tone::Ok
                }
            }
        }
    }
    pub fn five_tone(&self) -> Tone {
        let f = self.five_hour.unwrap_or(0.0);
        if f >= 80.0 {
            Tone::Bad
        } else if f >= 60.0 {
            Tone::Warn
        } else {
            Tone::Ok
        }
    }
    pub fn five_live(&self, now: f64) -> bool {
        self.five_hour_reset.map(|r| r > now).unwrap_or(false)
    }
    /// Seconds since a session last saw the numbers, when known.
    pub fn limits_age(&self, now: f64) -> Option<f64> {
        self.updated.filter(|u| *u > 0.0).map(|u| (now - u).max(0.0))
    }
    /// Older than ten minutes: shown with "as of" and at reduced emphasis.
    pub fn limits_old(&self, now: f64) -> bool {
        self.limits_age(now).is_some_and(|a| a >= LIMITS_FRESH)
    }
    /// "as of 40m ago", or "as of 3:10pm" past an hour; None while the numbers are fresh.
    pub fn as_of(&self, now: f64) -> Option<String> {
        let age = self.limits_age(now).filter(|a| *a >= LIMITS_FRESH)?;
        let u = self.updated?;
        Some(if age < 3600.0 {
            format!("as of {} ago", fmt::sago(u, now))
        } else {
            format!("as of {}", fmt::when(u, now))
        })
    }
    fn week_reset_passed(&self, now: f64) -> bool {
        self.week_reset.is_some_and(|r| r <= now)
    }
    /// The last weekly number is from a week that has reset, and no chat has replied since.
    pub fn week_over(&self, now: f64) -> bool {
        self.week.is_some() && self.week_reset_passed(now)
    }
    /// Where the week ends at this rate; nothing once the week has reset (the number is last week's).
    pub fn week_pace(&self, now: f64) -> Option<f64> {
        self.week_projected.filter(|_| !self.week_over(now))
    }
    /// The line under the week's number: when it resets, or that it has. `reset`: the reset time to show when the
    /// plan has none of its own (the usage report's).
    pub fn week_note(&self, now: f64, reset: Option<f64>) -> String {
        if self.week_over(now) {
            return "The week has reset since".into();
        }
        match self.week_reset.or(reset).filter(|r| *r > now) {
            Some(r) => format!("Resets {}", fmt::when(r, now)),
            None => "Reset time unknown".into(),
        }
    }
    /// A reply showed the week and no 5-hour window at all: the plan does not report one, which is not the same as
    /// no numbers yet. A 5-hour cap then has nothing to be checked against.
    pub fn five_unreported(&self, now: f64) -> bool {
        self.five_hour.is_none() && self.week.is_some() && !self.week_reset_passed(now)
    }
    /// The line under the 5-hour number.
    pub fn five_note(&self, now: f64) -> String {
        match self.five_hour_reset.filter(|_| self.five_hour.is_some()) {
            Some(r) if r > now => format!("Resets {}", fmt::when(r, now)),
            Some(_) => "The window has reset since".into(),
            None if self.five_unreported(now) => "Not reported on this plan".into(),
            None => "Usage unavailable".into(),
        }
    }
    /// The week as it may be shown: "81%"; "at least 81%" once the number is older than the five-hour window (use
    /// since then only adds); "--" when the week has reset since (the status line zeroes it there).
    pub fn week_label(&self, now: f64) -> String {
        match self.week {
            None => "--".into(),
            Some(_) if self.week_reset_passed(now) => "--".into(),
            Some(w) if self.limits_age(now).is_some_and(|a| a > FIVE_WINDOW) => {
                format!("at least {}%", w.round() as i64)
            }
            Some(w) => format!("{}%", w.round() as i64),
        }
    }
    /// The five-hour window: "12%", or "--" once its reset has passed.
    pub fn five_label(&self, now: f64) -> String {
        match self.five_hour {
            None => "--".into(),
            Some(_) if self.five_hour_reset.is_some_and(|r| r <= now) => "--".into(),
            Some(f) => format!("{}%", f.round() as i64),
        }
    }
    /// The server's status note, when it has something to say.
    pub fn note_text(&self) -> Option<&str> {
        self.note.as_ref().map(|n| n.text.trim()).filter(|t| !t.is_empty())
    }
    /// Fraction of the week that has gone by.
    pub fn week_gone(&self, now: f64) -> Option<f64> {
        self.week_reset.map(|r| (1.0 - (r - now) / (7.0 * 86400.0)).clamp(0.0, 1.0))
    }
    pub fn five_gone(&self, now: f64) -> Option<f64> {
        self.five_hour_reset.filter(|r| *r > now).map(|r| (1.0 - (r - now) / (5.0 * 3600.0)).clamp(0.0, 1.0))
    }
}

/// Everything one refresh brought, normalized.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(default)]
    pub matching: Vec<Vec<crate::api::PermissionReview>>,
    #[serde(default)]
    pub master_jobs: Vec<crate::master::Summary>,
    pub machines: Vec<Machine>,
    #[serde(default)]
    pub forecasts: Vec<crate::api::Forecast>,
    pub plan: Plan,
    /// Local time this data was fetched (seconds since the epoch).
    pub fetched_at: f64,
    /// The server's clock when it answered.
    pub server_now: Option<f64>,
    /// Build id of the server's web app.
    pub web: Option<String>,
    /// v2: the live-update version this snapshot is at.
    #[serde(default)]
    pub v: Option<u64>,
    /// v2: the cleanup card.
    #[serde(default)]
    pub cleanup: Option<crate::api::ApiCleanup>,
    /// Tab groups, shared by every Mac, in the tab row's order.
    #[serde(default)]
    pub groups: Vec<crate::groups::Group>,
    /// The usage budget (None on older servers).
    #[serde(default)]
    pub budget: Option<crate::api::ApiBudget>,
    /// The server's own addresses, for the saved list (empty from older servers).
    #[serde(default)]
    pub addresses: Vec<crate::api::ApiAddress>,
    /// The server keeps who sent each chat (so "Move to my chats" has somewhere to be written down).
    #[serde(default)]
    pub origins: bool,
    /// The home computer is away, and this board is what the other computers say about their own chats.
    #[serde(default)]
    pub away: Option<crate::api::ApiAway>,
    /// Something to bring up about the optional settings.
    #[serde(default)]
    pub optional: Option<crate::api::ApiOptional>,
    /// What is news about the chats. None: this app has to see it for itself.
    #[serde(default)]
    pub alerts: Option<Vec<crate::api::ApiAlert>>,
    /// What the server can do that an older one can't.
    #[serde(default)]
    pub features: Vec<String>,
    /// What waits to start, and what became of it.
    #[serde(default)]
    pub later: Vec<crate::later::Item>,
    /// "Notify me about sub-chats too" from GET /api/sessions prefs (off by default).
    #[serde(default)]
    pub sub_notify: bool,
    #[serde(default)]
    pub schedules: Vec<crate::later::Schedule>,
    /// Synced activity history across devices (#171).
    #[serde(default)]
    pub activity: crate::activity::ActivityFeed,
    /// Canonical projects across computers (#228).
    #[serde(default)]
    pub projects: Vec<crate::api::ApiProjectSummary>,
    /// Sleep failover settings, checkpoints and diverged copies (#227).
    #[serde(default)]
    pub failover: crate::failover::FailoverSnapshot,
}

fn root_label(root: &str) -> String {
    let r = root.replace('\\', "/");
    let r = r.trim_end_matches('/');
    let segs: Vec<&str> = r.split('/').collect();
    let n = segs.len();
    if n >= 3 && (segs[n - 2] == "Users" || segs[n - 2] == "home") && !segs[n - 1].is_empty() {
        return "Home folder".into();
    }
    match segs.last() {
        Some(s) if !s.is_empty() => s.to_string(),
        _ => "Home folder".into(),
    }
}

fn is_home(cwd: &str) -> bool {
    let segs: Vec<&str> = cwd.split('/').filter(|s| !s.is_empty()).collect();
    match segs.as_slice() {
        ["Users", _] | ["home", _] => cwd.starts_with('/'),
        [drive, "Users", _] => drive.len() == 2 && drive.ends_with(':'),
        _ => false,
    }
}

/// `s` cut to at most `max` characters at a word break, with "..." when anything was cut.
fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max.saturating_sub(3)).collect();
    let cut = match cut.rfind(char::is_whitespace) {
        Some(i) if i > cut.len() / 2 => cut[..i].to_string(),
        _ => cut,
    };
    format!("{}...", cut.trim_end_matches(|c: char| c.is_whitespace() || c == ',' || c == '.' || c == ':'))
}

/// A server text field cleaned up: one line of trimmed text, None when empty, at most `max` characters.
fn text_field(v: Option<&str>, max: usize) -> Option<String> {
    let t = v?.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() { None } else { Some(t.chars().take(max).collect()) }
}

fn folder_of(folder: Option<&str>, cwd: Option<&str>, root_lbl: &str) -> String {
    match folder {
        Some("") => root_lbl.to_string(),
        Some("~") | Some("~/") => "Home folder".into(),
        Some(f) => crate::places::shown(f, root_lbl),
        None => {
            let cwd = cwd.unwrap_or("").replace('\\', "/");
            let cwd = cwd.trim_end_matches('/');
            if cwd.is_empty() || is_home(cwd) {
                return "Home folder".into();
            }
            let segs: Vec<&str> = cwd.split('/').filter(|s| !s.is_empty()).collect();
            segs[segs.len().saturating_sub(2)..].join("/")
        }
    }
}

/// The project a folder belongs to: worktrees and common parents fold away, so
/// "switchboard/.claude/worktrees/x" is "switchboard" and "Developer/notebook-cli" is "notebook-cli".
pub fn project_of(folder: &str) -> String {
    let mut f = folder.replace('\\', "/");
    // Outside the Claude folder: "~/Documents/site" is in home, "@Data/work" in a place, "iCloud Drive/x" in iCloud.
    for top in ["~/", "iCloud Drive/"] {
        if let Some(rest) = f.strip_prefix(top) {
            f = rest.to_string();
        }
    }
    if f.starts_with('@')
        && let Some((_, rest)) = f.split_once('/')
    {
        f = rest.to_string();
    }
    if let Some(i) = f.find("/.claude/worktrees/") {
        f.truncate(i);
    }
    for p in [
        "Developer/",
        "Documents/Code/",
        "Documents/code/",
        "Documents/",
        "Downloads/",
        "Desktop/Claude/",
        "Desktop/",
        "code/",
        "Code/",
    ] {
        if let Some(rest) = f.strip_prefix(p) {
            f = rest.to_string();
            break;
        }
    }
    f.split('/').find(|s| !s.is_empty()).unwrap_or("").to_string()
}

fn kind_of(k: Option<&str>) -> Kind {
    match k {
        Some("background") => Kind::Background,
        Some("interactive") => Kind::Terminal,
        Some(_) => Kind::Terminal,
        None => Kind::Closed,
    }
}

fn alive(kind: Option<&str>, status: Option<&str>) -> bool {
    kind.is_some() && status != Some("stopped") && status != Some("done")
}

/// `fetched_at`: this computer's clock when the reply arrived. `offset`: add it to a server timestamp to get this
/// computer's clock (`fetched_at` minus the reply's `now`), so a countdown never mixes the two clocks.
pub fn session(s: &ApiSession, m: &ApiMachine, label: &str, root_lbl: &str, fetched_at: f64) -> Session {
    session_at(s, m, label, root_lbl, fetched_at, 0.0)
}

/// Whether a chat was ended by its machine restarting: it is not running, and the last thing it did came before
/// the machine started. `boot` is None when the machine does not say (an older agent), and then nothing is.
pub fn cut_by_restart(running: bool, active: f64, boot: Option<f64>) -> bool {
    !running && active > 0.0 && boot.is_some_and(|b| active < b)
}

pub fn session_at(
    s: &ApiSession,
    m: &ApiMachine,
    label: &str,
    root_lbl: &str,
    fetched_at: f64,
    offset: f64,
) -> Session {
    let local = |t: Option<f64>| t.filter(|t| *t > 0.0).map(|t| t + offset);
    let ctx = s.ctx.unwrap_or(0.0).max(0.0) as u64;
    // a limit outside what Claude Code can have (100k to 1M) is not believed; Antigravity's and OpenCode's can have more
    let acp = crate::accounts::Agent::known(s.agent.as_deref()).is_some_and(|a| a.is_acp());
    let most = if acp { 10_000_000 } else { 1_000_000 };
    let ctx_limit = s.limit.filter(|l| l.is_finite()).map(|l| l as u64).filter(|l| (100_000..=most).contains(l));
    let mtime = local(s.mtime).unwrap_or(0.0);
    let active_raw = local(s.active).unwrap_or(0.0);
    let quiet = fetched_at - mtime.max(active_raw);
    let status = s.status.as_deref();
    let held = s.held.unwrap_or(false);
    // The server's activity; an older server sends only status and state, read the way it read them.
    let activity = match s.activity.as_deref().and_then(Activity::parse) {
        Some(a) => a,
        None => {
            let stalled = s.stalled.unwrap_or(status == Some("busy") && quiet > STALLED);
            let waiting = !stalled
                && (status == Some("waiting")
                    || (s.state.as_deref() == Some("blocked")
                        && status.is_some_and(|x| x != "busy" && x != "stopped")));
            let a = active_raw.max(if active_raw > 0.0 { 0.0 } else { mtime });
            if held {
                Activity::Held
            } else if waiting && a > 0.0 && fetched_at - a > PARKED {
                Activity::Parked
            } else if waiting {
                Activity::Needs
            } else if stalled {
                Activity::Stalled
            } else if status == Some("busy") || s.state.as_deref() == Some("running") {
                Activity::Working
            } else {
                Activity::Quiet
            }
        }
    };
    let (cache, cache_until) = match s.cache.as_deref() {
        Some("warm") | Some("cold") => {
            let until = local(s.cold_at).unwrap_or(0.0);
            (if s.cache.as_deref() == Some("warm") { Cache::Warm } else { Cache::Cold }, until)
        }
        Some(_) => (Cache::Unknown, 0.0),
        // An older server: seconds left as of the machine's answer; none left was cold (its agent always guessed).
        None => match s.cache_left.filter(|l| *l > 0.0) {
            Some(left) => (Cache::Warm, local(m.updated).unwrap_or(fetched_at) + left),
            None if s.cold == Some(false) => (Cache::Unknown, 0.0),
            // A row that says nothing at all about its cache is not known to be cold (never a guess): cold moves a
            // waiting chat out of Needs you, so it has to be said.
            None if s.cold.is_none() && s.cache_left.is_none() => (Cache::Unknown, 0.0),
            None => (Cache::Cold, 0.0),
        },
    };
    let stalled = activity == Activity::Stalled;
    let open = s.kind.is_some() && status.is_some() && status != Some("stopped") && status != Some("done") && !stalled;
    let active = if active_raw > 0.0 {
        active_raw
    } else if mtime > 0.0 {
        mtime
    } else {
        fetched_at
    };
    let idle = fetched_at - active;
    let raw_title = s.title.clone().unwrap_or_default();
    let (topic, tag) = names::split(&raw_title);
    let folder = folder_of(s.folder.as_deref(), s.cwd.as_deref(), root_lbl);
    let project = {
        let p = project_of(if s.folder.as_deref() == Some("") { "" } else { &folder });
        if p.is_empty() { root_lbl.to_string() } else { p }
    };
    let waiting = matches!(activity, Activity::Needs | Activity::Parked);
    let repeats = match &s.repeats {
        Some(serde_json::Value::Number(n)) => n.as_f64().unwrap_or(0.0).max(0.0) as u32,
        Some(serde_json::Value::String(t)) => t.trim().parse::<u32>().unwrap_or(0),
        _ => 0,
    };
    let stale = !held && s.stale.unwrap_or(idle > if open { STALE_OPEN } else { STALE_CLOSED });
    let key = format!("{}:{}", m.name, s.sid);
    // The row's line is the first question's own unless the chat waits for something itself.
    let starts: Vec<_> = s.asks.iter().filter_map(|q| crate::startask::StartAsk::from_api(q, offset)).collect();
    let hint = s.asks.iter().find(|q| starts.first().is_some_and(|a| a.id == q.id)).and_then(|q| q.hint.as_deref());
    let starts_only = activity == Activity::Needs && s.ask.is_none() && hint.is_some() && hint == s.needs.as_deref();
    let needs = if starts_only {
        starts.first().map(|a| a.title())
    } else {
        text_field(s.needs.as_deref().filter(|n| hint != Some(*n)), 300)
    };
    let is_sub = s.parent.as_ref().and_then(|p| p.key()).is_some_and(|k| k != key);
    Session {
        machine: m.name.clone(),
        machine_label: label.to_string(),
        sid: s.sid.clone(),
        key: key.clone(),
        title: names::plain(&raw_title),
        raw_title,
        tag_kind: names::tag_kind(tag.as_deref()),
        topic,
        tag,
        folder_short: if folder.starts_with("iCloud Drive") && !folder.contains('/') {
            folder.clone()
        } else {
            fmt::last_seg(&folder)
        },
        folder_addr: s.folder.clone().unwrap_or_default(),
        folder,
        project,
        project_id: s.project.clone().filter(|p| !p.is_empty()),
        model_switch: s.model_switch.clone(),
        active,
        ctx,
        ctx_limit: ctx_limit.unwrap_or(0),
        model: fmt::model(s.model.as_deref().unwrap_or("")),
        kind: kind_of(s.kind.as_deref()),
        status: s.status.clone(),
        state: s.state.clone(),
        alive: alive(s.kind.as_deref(), status),
        held,
        chrome_machine: s.chrome_machine.clone().filter(|n| !n.is_empty()),
        url: s.url.clone().filter(|u| !u.is_empty()),
        bg_id: s.bg_id.clone().filter(|u| !u.is_empty()),
        handoff: s.handoff.unwrap_or(false),
        repeats,
        turn_error: s.turn_error.clone(),
        stalled,
        waiting,
        stale,
        activity,
        cache,
        cache_until,
        working_since: local(s.working_since).unwrap_or(0.0),
        as_of: local(m.as_of.or(m.updated)).unwrap_or(0.0),
        flags: Flags::from_api(s.flags.as_ref()),
        keep: s.keep.unwrap_or(false),
        star: s.star.unwrap_or(false),
        cut: cut_by_restart(alive(s.kind.as_deref(), status), active, local(m.boot)),
        chrome_missing: s.chrome_missing.unwrap_or(false),
        by_claude: s.started_by.as_deref() == Some("claude"),
        parent: s.parent.as_ref().and_then(|p| p.key()).filter(|k| *k != key),
        from: s.link.as_ref().and_then(|l| l.from.as_ref()?.key()).filter(|k| *k != key),
        went_to: s.link.as_ref().and_then(|l| l.to.as_ref()?.key()).filter(|k| *k != key),
        group: s.group.clone().filter(|g| !g.is_empty()),
        reaped: Reaped::from_api(s.reaped.as_ref()),
        thread: s.thread.clone().filter(|t| !t.is_empty()),
        history: s.history.unwrap_or(0.0).max(0.0) as u32,
        handoff_fresh: s.handoff_fresh.unwrap_or(false),
        cost: s.cost.clone().filter(|c| c.ctx > 0.0 || !c.text.cold.is_empty()),
        tools: s.tools.clone(),
        codex_tools_missing: s.codex_tools_missing,
        tools_mode: s.tools_mode.clone().filter(|m| m == "auto" || m == "pick"),
        account: s.account.clone().filter(|a| !a.trim().is_empty()),
        agent: s.agent.clone().filter(|a| !a.trim().is_empty() && a != "claude"),
        queued: s.queued.unwrap_or(0),
        needs,
        starts,
        requests: match s.agent.as_deref() {
            None | Some("" | "claude") => s.asks.iter().filter_map(crate::request::short).collect(),
            _ => Vec::new(),
        },
        asks_why: s.asks_why.clone(),
        starts_only,
        suggested_reply: text_field(s.suggested_reply.as_deref(), 200),
        ask: s.ask.as_ref().map(|a| crate::ask::Ask::from_api(a, s.needs.as_deref())),
        // A sub-chat is a chat of its own under its parent, never one of the "Sent by Claude" tasks.
        sent: s.sent.as_ref().filter(|_| !is_sub).map(|x| Sent {
            machine: x.machine.clone().filter(|m| !m.is_empty()),
            label: x
                .label
                .clone()
                .or_else(|| x.machine.clone())
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| "another computer".into()),
            sid: x.sid.clone().filter(|m| !m.is_empty()),
            title: text_field(x.title.as_deref(), 200),
            id: x.id.clone().filter(|m| !m.is_empty()),
            done_at: local(x.done_at).unwrap_or(0.0),
            read_at: local(x.read_at).unwrap_or(0.0),
            stopped_at: local(x.stopped_at).unwrap_or(0.0),
            failed: x.failed == Some(true),
        }),
        stop_note: Note::from_api(s.stop_note.as_ref(), local, 300),
        check: Note::from_api(s.check.as_ref(), local, 300),
        status_note: text_field(s.status_note.as_deref(), 400),
        sub_declines: s.sub_declines.iter().filter(|d| !d.id.trim().is_empty()).cloned().collect(),
        todo: s.todo.clone().filter(|t| t.any()),
        at_limit: s.at_limit.clone(),
        git: s.git.clone(),
        handover_login_failed: s
            .handover_login_failed
            .as_deref()
            .filter(|id| !id.is_empty())
            .map(|id| format!("{}:{id}", m.name)),
    }
}

/// A machine's label as the "(for <label>)" name tag carries it: letters, digits and spaces, 20 at most
/// (server/features.py, Dispatch.start).
fn tag_label(label: &str) -> String {
    let s: String = label.chars().filter(|c| c.is_ascii_alphanumeric() || *c == ' ').take(20).collect();
    s.trim().to_lowercase()
}

pub fn replaced(r: &ApiReplaced, m: &ApiMachine, label: &str, root_lbl: &str) -> Replaced {
    let raw = r.title.clone().unwrap_or_default();
    let (topic, tag) = names::split(&raw);
    Replaced {
        machine: m.name.clone(),
        machine_label: label.to_string(),
        sid: r.sid.clone(),
        key: format!("{}:{}", m.name, r.sid),
        title: names::plain(&raw),
        tag_kind: names::tag_kind(tag.as_deref()),
        topic,
        tag,
        folder: folder_of(r.folder.as_deref(), r.cwd.as_deref(), root_lbl),
        active: r.active.unwrap_or(0.0),
        how: r.how.clone(),
        by_sid: r.by.as_ref().and_then(|b| b.sid.clone()),
        by_machine: r.by.as_ref().and_then(|b| b.machine.clone()),
        kind: kind_of(r.kind.as_deref()),
        alive: alive(r.kind.as_deref(), r.status.as_deref()),
        url: r.url.clone().filter(|u| !u.is_empty()),
        bg_id: r.bg_id.clone().filter(|u| !u.is_empty()),
        reaped: Reaped::from_api(r.reaped.as_ref()),
        agent: r.agent.clone(),
        account: r.account.clone(),
    }
}

/// Turns one /api/sessions reply into the board. `fetched_at` is the local time it arrived.
pub fn normalize(raw: &ApiSessions, fetched_at: f64) -> Snapshot {
    // Server timestamps (cold_at, as_of, active) onto this computer's clock: local = server + (received - server now).
    // Whole seconds, so network delay jitter does not make every poll a new board.
    let offset = raw.now.filter(|n| *n > 0.0).map(|n| (fetched_at - n).round()).unwrap_or(0.0);
    let private_todo = raw.features.iter().any(|f| f == "private_todo");
    let machines = raw
        .machines
        .iter()
        .map(|m| {
            let label = m.label.clone().filter(|l| !l.is_empty()).unwrap_or_else(|| m.name.clone());
            let root = m.root.clone().unwrap_or_default();
            let rl = root_label(&root);
            let mut sessions: Vec<Session> = m
                .sessions
                .iter()
                .map(|s| {
                    // An older home could turn a reminder into a waiting chat, or tag a real question
                    // with its id. Ignore only the synthetic wait and keep genuine questions usable.
                    let mut clean;
                    let s = if s.ask.as_ref().is_some_and(|a| a.todo.is_some() || a.source.as_deref() == Some("todo")) {
                        clean = s.clone();
                        if s.ask.as_ref().and_then(|a| a.source.as_deref()) == Some("todo") {
                            clean.ask = None;
                            let summary = s.ask.as_ref().and_then(|a| a.summary.as_deref());
                            if clean.needs.as_deref().map(str::trim) == summary.map(str::trim) {
                                clean.needs = None;
                            }
                            if clean.needs.is_none()
                                && matches!(s.activity.as_deref(), Some("needs" | "parked"))
                                && s.status.as_deref() != Some("waiting")
                                && s.asks.is_empty()
                                && s.held != Some(true)
                            {
                                // Recompute from the real status, including a running turn.
                                clean.activity = None;
                            }
                        } else if let Some(ask) = &mut clean.ask {
                            ask.todo = None;
                        }
                        &clean
                    } else {
                        s
                    };
                    let mut row = session_at(s, m, &label, &rl, fetched_at, offset);
                    if !private_todo {
                        row.todo = None;
                    }
                    row
                })
                .collect();
            if raw.origins != Some(true) {
                // An older server does not say who sent a chat. A name that still ends "(for <a machine>)" is a
                // sent task; any other "(for ...)" is the person's own wording.
                for s in sessions.iter_mut().filter(|s| s.tag_kind == Some(TagKind::For)) {
                    let want = s.tag.as_deref().and_then(|t| t.get(4..)).map(tag_label).unwrap_or_default();
                    let from = raw.machines.iter().find(|o| {
                        !want.is_empty()
                            && tag_label(o.label.as_deref().filter(|l| !l.is_empty()).unwrap_or(&o.name)) == want
                    });
                    if let Some(o) = from {
                        s.sent = Some(Sent {
                            machine: Some(o.name.clone()),
                            label: o.label.clone().filter(|l| !l.is_empty()).unwrap_or_else(|| o.name.clone()),
                            ..Default::default()
                        });
                    }
                }
            }
            sessions.sort_by(|a, b| b.active.total_cmp(&a.active));
            let mut rep: Vec<Replaced> = m.replaced.iter().map(|r| replaced(r, m, &label, &rl)).collect();
            rep.sort_by(|a, b| b.active.total_cmp(&a.active));
            Machine {
                name: m.name.clone(),
                label,
                form: m.form.clone(),
                slow: m.slow,
                os: m.os.clone(),
                online: m.online,
                error: m.error.clone().filter(|e| !e.is_empty()),
                updated: m.updated,
                root,
                home_work: m.home_work.clone().filter(|s| !s.trim().is_empty()),
                root_label: rl,
                sessions,
                replaced: rep,
                mem: Mem::from_api(m.mem.as_ref()),
                can: m.can.clone().filter(|c| !c.is_empty()),
                has_caps: m.caps.as_ref().is_some_and(|c| c.is_object()),
                features: m.features.clone(),
                agent_features: m.agent_features.clone(),
                chrome: m.chrome.clone(),
                computer_use: m.computer_use.clone(),
                antigravity: m.antigravity.clone().filter(|_| !crate::talk::agy_held_back(m.os.as_deref())),
                opencode: m.opencode.clone(),
                copilot: m.copilot.clone(),
                agent_setup: m.agent_setup.clone(),
                chrome_pref: m.chrome_pref == Some(true),
                setup: m.setup.clone(),
                accounts: m.accounts.clone(),
            }
        })
        .collect();
    let s = &raw.summary;
    Snapshot {
        master_jobs: raw.master_jobs.clone(),
        features: raw.features.clone(),
        machines,
        matching: s.matching.clone(),
        forecasts: s.forecasts.clone(),
        plan: Plan {
            week: s.seven_day,
            week_projected: s.week_projected,
            week_reset: s.seven_day_reset,
            five_hour: s.five_hour,
            five_hour_reset: s.five_hour_reset,
            note: s.note.clone().filter(|n| !n.text.trim().is_empty()),
            updated: s.limits_updated,
        },
        fetched_at,
        server_now: raw.now,
        web: raw.web.clone(),
        v: raw.v,
        cleanup: raw.cleanup.clone().filter(|c| !c.items.is_empty()),
        groups: crate::groups::from_api(&raw.groups),
        budget: raw.budget.clone(),
        addresses: s.addresses.as_ref().map(|a| a.list.clone()).unwrap_or_default(),
        origins: raw.origins == Some(true),
        away: raw.away.clone(),
        alerts: raw.alerts.clone(),
        optional: raw.optional.clone().filter(|o| !o.ask.is_empty() || !o.new.is_empty()),
        later: raw.later.iter().filter(|i| !i.id.is_empty()).cloned().collect(),
        sub_notify: raw.prefs.as_ref().and_then(|p| p.sub_notify).unwrap_or(false),
        schedules: raw.schedules.iter().filter(|s| !s.id.is_empty()).cloned().collect(),
        activity: raw.activity.clone(),
        projects: raw.projects.clone(),
        failover: raw.failover.clone(),
    }
}

impl Snapshot {
    pub fn empty() -> Snapshot {
        Snapshot {
            features: Vec::new(),
            machines: Vec::new(),
            matching: Vec::new(),
            forecasts: Vec::new(),
            plan: Plan::default(),
            fetched_at: 0.0,
            server_now: None,
            web: None,
            v: None,
            cleanup: None,
            groups: Vec::new(),
            budget: None,
            addresses: Vec::new(),
            origins: false,
            away: None,
            optional: None,
            later: Vec::new(),
            schedules: Vec::new(),
            activity: crate::activity::ActivityFeed::default(),
            alerts: None,
            master_jobs: Vec::new(),
            sub_notify: false,
            projects: Vec::new(),
            failover: Default::default(),
        }
    }
    /// Whether `s`'s agent supports `feature` on its computer according to `agent_features` (#173).
    /// Returns `None` when the helper is older and did not send per-agent capabilities.
    pub fn agent_has(&self, s: &Session, feature: &str) -> Option<bool> {
        let m = self.machine(&s.machine)?;
        let ag = s.agent.as_deref().filter(|a| !a.is_empty()).unwrap_or("claude");
        let list = m.agent_features.get(ag)?;
        Some(list.iter().any(|f| f == feature))
    }

    pub fn can_start_fresh(&self, s: &Session) -> bool {
        self.agent_has(s, "fresh").unwrap_or_else(|| {
            s.is_claude()
                || (s.is_codex()
                    && self.machine(&s.machine).is_some_and(|m| m.features.iter().any(|f| f == "codex_fresh")))
        })
    }

    /// Whether "Next message only" model switching is supported for `s` (#176).
    /// Uses per-agent `agent_features` when the helper sends it; on older helpers without
    /// `agent_features`, only ACP chats with `model_once` advertise it.
    pub fn supports_model_once(&self, s: &Session) -> bool {
        if let Some(has) = self.agent_has(s, "model_once") {
            return has;
        }
        s.is_acp() && self.machine(&s.machine).is_some_and(|m| m.features.iter().any(|f| f == "model_once"))
    }

    /// Known copies of a project for the Prepare picker, always keeping the currently opened copy.
    pub fn project_copies(
        &self,
        project: Option<&str>,
        current_machine: &str,
        current_folder: &str,
    ) -> Vec<crate::api::ApiProjectCopy> {
        let mut out: Vec<crate::api::ApiProjectCopy> = Vec::new();
        if let Some(pid) = project
            && let Some(p) = self.projects.iter().find(|p| p.id == pid)
        {
            for c in &p.copies {
                if c.machine.is_empty() || c.folder.is_empty() {
                    continue;
                }
                if out.iter().any(|x| x.machine == c.machine && x.folder == c.folder) {
                    continue;
                }
                let label = if c.label.is_empty() {
                    self.label_of(&c.machine).unwrap_or_else(|| c.machine.clone())
                } else {
                    c.label.clone()
                };
                out.push(crate::api::ApiProjectCopy { machine: c.machine.clone(), label, folder: c.folder.clone() });
            }
        }
        if !current_machine.is_empty()
            && !current_folder.is_empty()
            && !out.iter().any(|x| x.machine == current_machine && x.folder == current_folder)
        {
            out.insert(
                0,
                crate::api::ApiProjectCopy {
                    machine: current_machine.to_string(),
                    label: self.label_of(current_machine).unwrap_or_else(|| current_machine.to_string()),
                    folder: current_folder.to_string(),
                },
            );
        }
        out
    }

    /// A time of the server's on this computer's clock.
    pub fn local(&self, at: f64) -> f64 {
        at + self.server_now.filter(|n| *n > 0.0).map_or(0.0, |n| (self.fetched_at - n).round())
    }
    /// What waits in the queue for this chat.
    pub fn later_of(&self, s: &Session) -> Option<&crate::later::Item> {
        self.later.iter().find(|i| i.live() && i.machine == s.machine && i.chat.as_deref() == Some(s.sid.as_str()))
    }
    /// The group a chat is in, by its thread (its own sid when it has none), from `groups`.
    pub fn group_of(&self, s: &Session) -> Option<&crate::groups::Group> {
        crate::groups::group_of(&self.groups, s.thread.as_deref().unwrap_or(&s.sid))
    }
    /// Puts `groups` in place (a change made here, or the server's answer) and marks each session's `group` again.
    pub fn regroup(&mut self, groups: Vec<crate::groups::Group>) {
        self.groups = groups;
        let gs = &self.groups;
        for m in &mut self.machines {
            for s in &mut m.sessions {
                s.group = crate::groups::group_of(gs, s.thread.as_deref().unwrap_or(&s.sid)).map(|g| g.id.clone());
            }
        }
    }
    /// True when `o`, a later answer, draws the same board: equal in everything but the times that move with every
    /// answer. A poll that brings nothing new then costs no redraw.
    pub fn same_board(&self, o: &Snapshot) -> bool {
        let new = o.drawn(o.fetched_at);
        // Both when this one came and now: a computer can go quiet, or be back, between two answers.
        self.drawn(self.fetched_at) == new && self.drawn(o.fetched_at) == new
    }

    /// This board as `same_board` compares it, drawn at `at`. Everything counts unless it is taken out here, so a
    /// new field counts by itself. (Compared only, never shown.)
    fn drawn(&self, at: f64) -> Snapshot {
        let mut s = self.clone();
        // Back to the server's clock: rounding to whole seconds (normalize) can move all times by one.
        let offset = s.server_now.filter(|n| *n > 0.0).map_or(0.0, |n| (s.fetched_at - n).round());
        let back = |t: &mut f64| {
            if *t > 0.0 {
                *t -= offset;
            }
        };
        s.plan.updated = s.plan.updated.filter(|_| s.plan.limits_old(at));
        for m in &mut s.machines {
            m.updated = None;
            if let Some(x) = &mut m.mem {
                x.claude_mb = mem_shown(x.claude_mb);
                x.orphan_mb = mem_shown(x.orphan_mb);
            }
            for a in &mut m.accounts {
                if let Some(l) = &mut a.limits {
                    l.updated = None;
                }
                if let Some(u) = &mut a.usage {
                    (u.at, u.tried) = (None, None);
                }
            }
            for c in &mut m.sessions {
                // when its computer answered shows only once that is a while ago
                if c.stale_data(at, true) {
                    back(&mut c.as_of)
                } else {
                    c.as_of = 0.0
                }
                // a chat with no time of its own was given the time of the answer (session_at)
                if c.active == s.fetched_at {
                    c.active = 0.0
                } else {
                    back(&mut c.active)
                }
                back(&mut c.cache_until);
                back(&mut c.working_since);
                if let Some(x) = &mut c.sent {
                    back(&mut x.done_at);
                    back(&mut x.read_at);
                    back(&mut x.stopped_at);
                }
                for n in c.stop_note.iter_mut().chain(&mut c.check) {
                    back(&mut n.at);
                }
            }
        }
        (s.fetched_at, s.server_now, s.v) = (0.0, None, None);
        s
    }
    /// v2: the machine Chrome sessions go to first, if one is set.
    pub fn chrome_machine(&self) -> Option<&Machine> {
        self.machines.iter().find(|m| m.chrome_pref)
    }
    /// v2: Auto can pick a machine: at least one machine that is not offline shares what it can do.
    pub fn auto_ready(&self) -> bool {
        self.machines.iter().any(|m| m.has_caps && !m.is_offline())
    }
    /// Auto can pick an online machine that shares its capabilities and has `agent` ready (installed and signed in).
    pub fn auto_ready_for(&self, agent: crate::accounts::Agent, account: Option<&str>) -> bool {
        use crate::accounts::{Agent, state_of};
        use crate::setup::{CodexThere, codex_there};
        use crate::talk::AgyState;
        self.machines.iter().any(|m| {
            if !m.has_caps || m.is_offline() || !crate::setup::allows_start(m, agent) {
                return false;
            }
            match agent {
                Agent::Claude => {
                    let missing =
                        m.agent_setup.as_ref().and_then(|s| s.get("claude")).is_some_and(|s| {
                            !s.slow() && s.version.is_none() && s.action.as_deref() == Some("install")
                        });
                    if missing {
                        return false;
                    }
                    let rows: Vec<_> = m
                        .accounts
                        .iter()
                        .filter(|a| Agent::known(a.agent.as_deref()).unwrap_or(Agent::Claude) == Agent::Claude)
                        .collect();
                    if let Some(id) = account.filter(|id| !id.is_empty() && *id != "default") {
                        rows.iter().any(|a| a.id == id && state_of(a).ok())
                    } else if !rows.is_empty() {
                        rows.iter().any(|a| state_of(a).ok())
                    } else {
                        true
                    }
                }
                Agent::Codex => matches!(codex_there(m, account), CodexThere::Ready(_)),
                a => self.acp_on(a) && m.acp(a).is_some_and(|x| x.state() == AgyState::Ready),
            }
        })
    }
    /// The tasks a chat sent that are still on the board (`Session::sent_on_board`), newest first.
    pub fn sent_from(&self, key: &str, now: f64) -> Vec<&Session> {
        let mut out: Vec<&Session> = self
            .machines
            .iter()
            .flat_map(|m| m.sessions.iter())
            .filter(|s| !s.stale && s.sent.as_ref().and_then(|x| x.from_key()).as_deref() == Some(key))
            .filter(|s| s.sent_on_board(now))
            .collect();
        out.sort_by(|a, b| b.active.total_cmp(&a.active));
        out
    }

    /// "2 tasks out: 1 working, 1 done" for a chat that sent some (None when it sent none that are still around).
    pub fn sent_out_line(&self, key: &str, now: f64) -> Option<String> {
        let out = self.sent_from(key, now);
        if out.is_empty() {
            return None;
        }
        let n = |f: fn(SentState) -> bool| out.iter().filter(|s| s.sent_state(now).is_some_and(f)).count();
        let parts: Vec<String> = [
            (n(|x| x == SentState::Asks), "waiting for you"),
            (n(|x| matches!(x, SentState::Working | SentState::Stalled)), "working"),
            (n(|x| matches!(x, SentState::Read | SentState::Done)), "done"),
            (n(|x| x == SentState::Failed), "stopped"),
        ]
        .iter()
        .filter(|(c, _)| *c > 0)
        .map(|(c, w)| format!("{c} {w}"))
        .collect();
        Some(format!("{} {} out: {}", out.len(), if out.len() == 1 { "task" } else { "tasks" }, parts.join(", ")))
    }

    pub fn machine(&self, name: &str) -> Option<&Machine> {
        self.machines.iter().find(|m| m.name == name)
    }
    pub fn label_of(&self, name: &str) -> Option<String> {
        self.machine(name).map(|m| m.label.clone())
    }
    /// Every session on every machine, newest activity first.
    pub fn sessions(&self) -> Vec<&Session> {
        let mut v: Vec<&Session> = self.machines.iter().flat_map(|m| m.sessions.iter()).collect();
        v.sort_by(|a, b| b.active.total_cmp(&a.active));
        v
    }
    /// How many chats need the person now: the number on the Board tab. `only` keeps it to one computer (a lane in
    /// its own window counts its own chats); `hidden` leaves out a chat just acted on. Older questions still
    /// count. Sub-chats count only when `sub_notify` is on.
    pub fn needs_count(&self, now: f64, only: Option<&str>, hidden: impl Fn(&str) -> bool) -> usize {
        self.machines
            .iter()
            .filter(|m| only.is_none_or(|o| o == m.name))
            .flat_map(|m| m.sessions.iter())
            .filter(|s| s.needs_you(now) && (self.sub_notify || s.parent.is_none()) && !hidden(&s.key))
            .count()
    }
    pub fn replaced(&self) -> Vec<&Replaced> {
        let mut v: Vec<&Replaced> = self.machines.iter().flat_map(|m| m.replaced.iter()).collect();
        v.sort_by(|a, b| b.active.total_cmp(&a.active));
        v
    }
    /// Whether a machine's chats can be renamed: its agent says so. One not heard from yet (no feature list, not
    /// online) is given the benefit: the server keeps the name and tells the machine when it is back.
    /// Fork needs the machine's helper to know it (feature "fork"; "codex_fork" for a Codex chat).
    pub fn can_fork(&self, machine: &str) -> bool {
        self.machine(machine).is_some_and(|m| m.features.iter().any(|f| f == "fork"))
    }

    /// This agent (Antigravity, OpenCode) is on: some computer says how it stands there.
    pub fn acp_on(&self, agent: crate::accounts::Agent) -> bool {
        self.machines.iter().any(|m| m.acp(agent).is_some())
    }

    /// Fork for one chat: obeys per-agent `agent_features` (#173), falling back to legacy `fork`/`codex_fork`
    /// machine features on older helpers.
    pub fn can_fork_chat(&self, s: &Session) -> bool {
        if let Some(has) = self.agent_has(s, "fork") {
            return has;
        }
        self.can_fork(&s.machine)
            && (!s.is_codex() || self.machine(&s.machine).is_some_and(|m| m.features.iter().any(|f| f == "codex_fork")))
    }

    pub fn can_rename(&self, machine: &str) -> bool {
        self.machine(machine).is_none_or(|m| {
            m.features.iter().any(|f| f == "rename") || (m.features.is_empty() && m.online != Some(true))
        })
    }
    pub fn can_rename_key(&self, key: &str) -> bool {
        self.session(key)
            .and_then(|s| self.agent_has(s, "rename"))
            .unwrap_or_else(|| self.can_rename(key.split(':').next().unwrap_or("")))
    }
    /// A chat renamed here shows its new name at once, before the server's next snapshot says it.
    pub fn retitle(&mut self, key: &str, raw: &str) -> bool {
        let Some((m, sid)) = key.split_once(':') else { return false };
        let Some(s) =
            self.machines.iter_mut().find(|x| x.name == m).and_then(|x| x.sessions.iter_mut().find(|s| s.sid == sid))
        else {
            return false;
        };
        let (topic, tag) = names::split(raw);
        s.raw_title = raw.to_string();
        s.title = names::plain(raw);
        s.tag_kind = names::tag_kind(tag.as_deref());
        s.topic = topic;
        s.tag = tag;
        true
    }
    pub fn session(&self, key: &str) -> Option<&Session> {
        let (m, sid) = key.split_once(':')?;
        self.machine(m)?.sessions.iter().find(|s| s.sid == sid)
    }
    /// The board chat a background id belongs to on a machine (the newest one, should two ever share it).
    pub fn session_by_bg(&self, machine: &str, bg: &str) -> Option<&Session> {
        self.machine(machine)?
            .sessions
            .iter()
            .filter(|s| s.bg_id.as_deref() == Some(bg))
            .max_by(|a, b| a.active.total_cmp(&b.active))
    }
    /// The chat a terminal tab shows: by its background id (it outlives /clear and is known before a new chat's id is),
    /// else its key or the newer chat that replaced it. The tab's dot and its strip both ask this, so they never split.
    pub fn chat_for(&self, machine: &str, bg: Option<&str>, key: Option<&str>) -> Option<&Session> {
        bg.and_then(|b| self.session_by_bg(machine, b)).or_else(|| key.and_then(|k| self.session(&self.latest_key(k))))
    }
    /// The chat a saved key leads to now: itself while it is on the board, else the newer chat that replaced it
    /// (after /clear, Start fresh, Continue, ...), else the board chat of the same thread.
    pub fn latest_key(&self, key: &str) -> String {
        if self.session(key).is_some() {
            return key.to_string();
        }
        if let Some(mut k) = self.replaced_row(key).and_then(Replaced::newer_key) {
            if self.session(&k).is_some() {
                return k;
            }
            // Index longer chains once. Removing visited links also stops cycles.
            let mut links: std::collections::HashMap<_, _> =
                self.machines.iter().flat_map(|m| &m.replaced).rev().map(|r| (r.key.as_str(), r)).collect();
            let live: std::collections::HashSet<_> =
                self.machines.iter().flat_map(|m| &m.sessions).map(|s| s.key.as_str()).collect();
            while let Some(next) = links.remove(k.as_str()).and_then(Replaced::newer_key) {
                if live.contains(next.as_str()) {
                    return next;
                }
                k = next;
            }
        }
        let sid = key.split_once(':').map(|(_, s)| s).unwrap_or(key);
        self.machines
            .iter()
            .flat_map(|m| m.sessions.iter())
            .find(|s| s.thread.as_deref() == Some(sid))
            .map(|s| s.key.clone())
            .unwrap_or_else(|| key.to_string())
    }
    pub fn replaced_row(&self, key: &str) -> Option<&Replaced> {
        let (m, sid) = key.split_once(':')?;
        self.machine(m)?.replaced.iter().find(|s| s.sid == sid)
    }
    /// Machines that could take a session from `from`: every other machine that is not known to be offline.
    pub fn other_machines(&self, from: &str) -> Vec<&Machine> {
        self.machines.iter().filter(|m| m.name != from && !m.is_offline()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board;

    const NOW: f64 = 1_791_782_309.0;

    fn plan(week: Option<f64>, projected: Option<f64>, reset: f64) -> Plan {
        Plan { week, week_projected: projected, week_reset: Some(reset), ..Default::default() }
    }

    #[test]
    fn the_week_is_not_red_from_an_early_projection_alone() {
        let soon = NOW + 6.0 * 86400.0;
        // Day one, 14% used: on pace for well over 100, but one busy day is no alarm.
        assert_eq!(plan(Some(14.0), Some(160.0), soon).week_tone(), Tone::Warn);
        assert_eq!(plan(Some(55.0), Some(120.0), soon).week_tone(), Tone::Bad);
        assert_eq!(plan(Some(92.0), Some(98.0), soon).week_tone(), Tone::Bad);
        assert_eq!(plan(Some(60.0), Some(90.0), soon).week_tone(), Tone::Warn);
        assert_eq!(plan(Some(30.0), Some(60.0), soon).week_tone(), Tone::Ok);
        assert_eq!(plan(Some(55.0), None, soon).week_tone(), Tone::Warn);
    }

    #[test]
    fn after_the_weekly_reset_the_tile_says_so_and_drops_the_pace() {
        let p = plan(Some(59.0), Some(59.0), NOW - 3600.0);
        assert!(p.week_over(NOW));
        assert_eq!(p.week_label(NOW), "--");
        assert_eq!(p.week_note(NOW, Some(NOW - 3600.0)), "The week has reset since");
        assert_eq!(p.week_pace(NOW), None);
        let live = plan(Some(59.0), Some(80.0), NOW + 86400.0 * 3.0);
        assert!(!live.week_over(NOW));
        assert!(live.week_note(NOW, None).starts_with("Resets "));
        assert_eq!(live.week_pace(NOW), Some(80.0));
        // No number at all: nothing has reset, there is just nothing yet. A reset time that has passed is not shown.
        let none = Plan::default();
        assert!(!none.week_over(NOW));
        assert_eq!(none.week_note(NOW, None), "Reset time unknown");
        assert_eq!(none.week_note(NOW, Some(NOW - 60.0)), "Reset time unknown");
        assert!(none.week_note(NOW, Some(NOW + 3600.0)).starts_with("Resets "));
    }

    #[test]
    fn the_five_hour_line_tells_not_reported_from_not_yet() {
        let mut p = plan(Some(40.0), None, NOW + 86400.0);
        assert_eq!(p.five_note(NOW), "Not reported on this plan");
        assert!(p.five_unreported(NOW));
        p.five_hour = Some(30.0);
        assert!(!p.five_unreported(NOW));
        p.five_hour_reset = Some(NOW + 3600.0);
        assert!(p.five_note(NOW).starts_with("Resets "));
        p.five_hour_reset = Some(NOW - 60.0);
        assert_eq!(p.five_note(NOW), "The window has reset since");
        assert_eq!(Plan::default().five_note(NOW), "Usage unavailable");
        // The week itself has reset and nobody replied: nothing can be said about the plan yet.
        assert_eq!(plan(Some(40.0), None, NOW - 60.0).five_note(NOW), "Usage unavailable");
    }

    fn waiting(quiet: f64, needs: Option<&str>, reply: Option<&str>) -> Session {
        let a = ApiSession {
            sid: "s1".into(),
            title: Some("Fix the build".into()),
            kind: Some("background".into()),
            status: Some("waiting".into()),
            state: Some("blocked".into()),
            active: Some(NOW - quiet),
            mtime: Some(NOW - quiet),
            ctx: Some(40_000.0),
            needs: needs.map(str::to_string),
            suggested_reply: reply.map(str::to_string),
            ..Default::default()
        };
        let m = ApiMachine { name: "studio".into(), ..Default::default() };
        session(&a, &m, "Studio", "Claude", NOW)
    }

    /// A chat that wants to start another one: the server's question is the row's only need, or stands beside the
    /// chat's own.
    #[test]
    fn a_question_about_a_sub_chat_stands_on_its_own() {
        let hint = "Wants to start a Codex chat. To answer, open the newest Switchboard app on a computer.";
        let at = |needs: &str, status: &str| {
            let raw = serde_json::json!({"sid": "s1", "title": "Ship it", "kind": "background", "status": status,
                "activity": "needs", "needs": needs, "active": NOW - 7200.0, "mtime": NOW - 7200.0, "ctx": 40000,
                "cache": "cold", "cold_at": 1.0, "asks": [{"id": "own-1", "kind": "permission"},
                    {"id": "q-1", "by": "switchboard", "asked": NOW - 300.0, "hint": hint, "about": {"do": "start",
                        "agent": "codex", "on": "Studio", "folder": "work", "why": [{"text": "Rules.", "items": []}]}}]});
            let m = ApiMachine { name: "studio".into(), ..Default::default() };
            session(&serde_json::from_value(raw).unwrap(), &m, "Studio", "Claude", NOW)
        };
        let s = at(hint, "busy");
        assert_eq!((s.starts.len(), s.starts_only, s.works_on()), (1, true, true));
        assert!(s.needs_you(NOW) && !s.asked_cold(NOW));
        assert_eq!(s.ask_now(NOW), None, "no second card with a box to type in");
        assert_eq!(s.phrase(NOW), "Wants to start a sub-chat with Codex");
        assert_eq!(s.waits_since(), NOW - 300.0);
        assert_eq!(crate::actions::suggest(&s, NOW).pick, None, "it works, so nothing is suggested");
        // The chat waits for something of its own as well: both show.
        let s = at("Allow it to run npm install?", "waiting");
        assert_eq!((s.starts.len(), s.starts_only, s.works_on()), (1, false, false));
        assert_eq!(s.ask_now(NOW).unwrap().summary, "Allow it to run npm install?");
        assert_eq!(s.waits_since(), NOW - 7200.0);
    }

    #[test]
    fn folders_outside_the_claude_folder_read_nicely() {
        let at = |folder: &str| {
            let a = ApiSession { sid: "s1".into(), folder: Some(folder.into()), ..Default::default() };
            let m = ApiMachine { name: "studio".into(), ..Default::default() };
            session(&a, &m, "Studio", "Claude", NOW)
        };
        let s = at("~/Documents/site");
        assert_eq!((s.folder.as_str(), s.folder_addr.as_str()), ("~/Documents/site", "~/Documents/site"));
        assert_eq!((s.folder_short.as_str(), s.project.as_str()), ("site", "site"));
        let s = at("~/Library/Mobile Documents/com~apple~CloudDocs/Notes/week");
        assert_eq!(s.folder, "iCloud Drive/Notes/week");
        assert_eq!((s.folder_short.as_str(), s.project.as_str()), ("week", "Notes"));
        let s = at("~/Library/Mobile Documents/com~apple~CloudDocs");
        assert_eq!((s.folder.as_str(), s.folder_short.as_str()), ("iCloud Drive", "iCloud Drive"));
        let s = at("~");
        assert_eq!((s.folder.as_str(), s.folder_addr.as_str()), ("Home folder", "~"));
        let s = at("@Data/work/api");
        assert_eq!((s.folder.as_str(), s.project.as_str()), ("@Data/work/api", "work"));
        let s = at("");
        assert_eq!((s.folder.as_str(), s.folder_addr.as_str()), ("Claude", ""));
        let s = at("switchboard/.claude/worktrees/x");
        assert_eq!(s.project, "switchboard", "Claude folder addresses as before");
    }

    #[test]
    fn computer_use_counts_as_a_launch_flag() {
        let flags = Flags { computer: true, ..Default::default() };
        assert_eq!(flags.count(), 2);
    }

    #[test]
    fn a_saved_tab_follows_long_chains_and_stops_on_cycles() {
        let links: Vec<_> = (0..20)
            .map(|i| serde_json::json!({"sid": format!("s{i}"), "by": {"machine":"desk","sid": format!("s{}", i + 1)}}))
            .collect();
        let raw = serde_json::json!({"machines":[{"name":"desk","sessions":[{"sid":"s20"}],"replaced":links}]});
        let mut snap = normalize(&serde_json::from_value(raw).unwrap(), NOW);
        assert_eq!(snap.latest_key("desk:s0"), "desk:s20");
        snap.machines[0].replaced.iter_mut().find(|r| r.sid == "s19").unwrap().by_sid = Some("s1".into());
        assert_eq!(snap.latest_key("desk:s0"), "desk:s0");
    }

    #[test]
    fn a_saved_tab_follows_its_chat_to_the_newest_part() {
        let raw: ApiSessions = serde_json::from_str(
            r#"{"machines":[{"name":"studio","online":true,
                "sessions":[{"sid":"s3","title":"Lights","thread":"s1"},{"sid":"s9","title":"Other","thread":"s9"}],
                "replaced":[{"sid":"s1","title":"Lights","how":"cleared","by":{"machine":"studio","sid":"s2"}},
                            {"sid":"s2","title":"Lights","how":"fresh","by":{"machine":"studio","sid":"s3"}}]}]}"#,
        )
        .unwrap();
        let snap = normalize(&raw, NOW);
        assert_eq!(snap.latest_key("studio:s1"), "studio:s3", "through /clear and Start fresh");
        assert_eq!(snap.latest_key("studio:s9"), "studio:s9", "on the board: itself");
        assert_eq!(snap.latest_key("studio:gone"), "studio:gone", "unknown: unchanged");
    }

    #[test]
    fn a_tab_finds_its_chat_by_background_id_after_a_clear() {
        let raw: ApiSessions = serde_json::from_str(
            r#"{"machines":[{"name":"laptop","online":true,
                "sessions":[{"sid":"new","title":"Canvas","bg_id":"c5ba2d9c","active":1791782300}]}]}"#,
        )
        .unwrap();
        let snap = normalize(&raw, NOW);
        assert_eq!(snap.session_by_bg("laptop", "c5ba2d9c").map(|s| s.sid.as_str()), Some("new"));
        assert!(snap.session_by_bg("studio", "c5ba2d9c").is_none());
    }

    /// One machine ("studio", label Studio) and one sender ("laptop", label "Your Laptop!") with these session rows.
    fn fleet(rows: &str, origins: bool) -> Snapshot {
        let raw: ApiSessions = serde_json::from_str(&format!(
            r#"{{"now":{NOW},"origins":{origins},"machines":[
                {{"name":"studio","label":"Studio","online":true,"sessions":[{rows}]}},
                {{"name":"laptop","label":"Your Laptop!","online":true,
                  "sessions":[{{"sid":"boss","title":"Ship the widget","kind":"interactive","status":"busy",
                               "activity":"working","active":{NOW}}}]}}]}}"#
        ))
        .unwrap();
        normalize(&raw, NOW)
    }

    #[test]
    fn failed_switch_opens_the_original_on_the_same_computer() {
        let snap = fleet(
            r#"{"sid":"new","status":"idle","handover_login_failed":"boss"},{"sid":"boss","status":"stopped"}"#,
            false,
        );
        let original = snap.session("studio:new").unwrap().handover_login_failed.as_deref();
        assert_eq!(original, Some("studio:boss"));
        assert!(snap.session(original.unwrap()).unwrap().stopped());
        assert!(!snap.session("laptop:boss").unwrap().stopped());
        let recovered = fleet(r#"{"sid":"new","status":"idle"}"#, false);
        assert!(recovered.session("studio:new").unwrap().handover_login_failed.is_none());
    }

    #[test]
    fn a_codex_chat_has_no_fresh_start_handoff_or_continue() {
        let snap = fleet(
            &format!(
                r#"{{"sid":"cx1","title":"Fix tests","kind":"background","status":"stopped","agent":"codex",
                    "bg_id":"0123456789abcdef0123","ctx":250000,"active":{}}}"#,
                NOW - 7200.0
            ),
            false,
        );
        let s = snap.session("studio:cx1").unwrap();
        assert!(s.is_codex());
        let ids: Vec<_> = crate::actions::for_session(s, &snap, NOW).iter().map(|a| a.id).collect();
        use crate::actions::ActionId::*;
        assert!(ids.contains(&Resume) && ids.contains(&Dismiss));
        assert!(!ids.iter().any(|i| matches!(i, Fresh | Continue | Handoff | Attach | Keep | Open)));
        assert_eq!(crate::actions::suggest(s, NOW).pick, Some(crate::actions::Pick::Resume));
    }

    #[test]
    fn an_antigravity_chat_offers_only_what_it_can_do() {
        let row = |status: &str, extra: &str| {
            let snap = fleet(
                &format!(
                    r#"{{"sid":"ag1","title":"Fix tests","kind":"background","status":"{status}","agent":"antigravity",
                        "account":"antigravity","bg_id":"0123456789abcdef0123","ctx":250000,"active":{}{extra}}}"#,
                    NOW - 7200.0
                ),
                true,
            );
            let s = snap.session("studio:ag1").unwrap().clone();
            let ids: Vec<_> = crate::actions::for_session(&s, &snap, NOW).iter().map(|a| a.id).collect();
            (s, ids)
        };
        use crate::actions::ActionId::*;
        let (s, ids) = row("busy", "");
        assert_eq!(ids, [Terminal, Stop, Rename, Dismiss]);
        assert_eq!(s.who(), "Antigravity");
        // stopped is a quiet chat like any other: the same way in, and nothing to resume
        for status in ["idle", "stopped"] {
            let (s, ids) = row(status, "");
            assert_eq!(ids, [Terminal, Rename, Dismiss], "{status}");
            assert!(!s.needs_fresh(NOW) && !s.recommend_fresh(NOW));
            let live = crate::live::live(&s, NOW, true, None);
            assert!(live.pill.is_none() && !live.detail.contains("cache"), "{live:?}");
        }
        // its question is not one to answer by typing
        let (s, _) = row("waiting", r#","needs":"Run a command: ls","queued":2"#);
        assert!(s.needs_you(NOW) && s.ask_now(NOW).is_none());
        assert_eq!(s.queued, 2);
    }

    #[test]
    fn without_the_field_no_computer_has_antigravity() {
        assert!(
            !fleet(&format!(r#"{{"sid":"c1","title":"a","active":{NOW}}}"#), true)
                .acp_on(crate::accounts::Agent::Antigravity)
        );
    }

    #[test]
    fn every_system_has_antigravity() {
        for os in ["mac", "linux", "windows"] {
            let raw = serde_json::json!({"machines": [{"name": "tower", "os": os, "antigravity": {"state": "ok"}}]});
            let snap = normalize(&serde_json::from_value(raw).unwrap(), NOW);
            assert!(snap.acp_on(crate::accounts::Agent::Antigravity), "{os}");
        }
    }

    #[test]
    fn a_chat_says_who_started_it_when_the_server_does() {
        let row = |sid: &str, extra: &str| {
            format!(r#"{{"sid":"{sid}","title":"Notes","kind":"interactive","status":"idle","active":{NOW}{extra}}}"#)
        };
        let rows = [
            row("mine", r#","started_by":"you""#),
            row("its", r#","started_by":"claude""#),
            row("old", ""),
            row("odd", r#","started_by":7"#),
            row("null", r#","started_by":null"#),
        ]
        .join(",");
        let snap = fleet(&rows, true);
        let by = |sid: &str| snap.session(&format!("studio:{sid}")).unwrap().by_claude;
        assert!(by("its"));
        assert!(!by("mine") && !by("old"), "yours, and an older server's, carry no mark");
        assert!(!by("odd") && !by("null"), "a value of another kind keeps the chat on the board, unmarked");
    }

    const FROM: &str =
        r#""sent":{"machine":"laptop","label":"Your Laptop!","sid":"boss","title":"Ship the widget","id":"d-1""#;

    #[test]
    fn a_sent_task_says_who_sent_it() {
        let snap = fleet(
            &format!(
                r#"{{"sid":"t1","title":"Run the tests (for Your Laptop)","kind":"background",
            "status":"busy","activity":"working","active":{NOW},{FROM}}}}},
            {{"sid":"mine","title":"Holiday plans","kind":"interactive","status":"idle","activity":"quiet","active":{NOW}}}"#
            ),
            true,
        );
        let t = snap.session("studio:t1").unwrap();
        let sent = t.sent.as_ref().unwrap();
        assert_eq!(sent.from_key().as_deref(), Some("laptop:boss"));
        assert_eq!(sent.from_line(), "from Ship the widget on Your Laptop!");
        assert_eq!(t.sent_state(NOW), Some(SentState::Working));
        let mine = snap.session("studio:mine").unwrap();
        assert!(!mine.is_sent() && mine.sent_state(NOW).is_none() && mine.sent_line(NOW).is_none());
        assert_eq!(snap.sent_out_line("laptop:boss", NOW).as_deref(), Some("1 task out: 1 working"));
        assert_eq!(snap.sent_out_line("studio:mine", NOW), None);
    }

    #[test]
    fn a_question_in_a_sent_tasks_report_does_not_need_you_but_a_prompt_does() {
        // Its turn ended with a question (blocked, idle): the report went to the sender. Not the badge's business.
        let row = |status: &str, extra: &str| {
            format!(
                r#"{{"sid":"t1","title":"Verify the build","kind":"background","status":"{status}","state":"blocked",
                "activity":"needs","active":{},{FROM}}}{extra}}}"#,
                NOW - 600.0
            )
        };
        let snap = fleet(&row("idle", ""), true);
        let s = snap.session("studio:t1").unwrap();
        assert_eq!(s.lamp(NOW), Lamp::Wait, "its own state is what the computer said");
        assert!(!s.needs_you(NOW) && !s.sent_asks(NOW));
        assert_eq!(s.sent_state(NOW), Some(SentState::Done));
        let b = board::build(&snap, NOW, &Default::default(), None);
        let lane = b.lane("studio").unwrap();
        assert_eq!(lane.sent, vec!["studio:t1".to_string()]);
        assert!(lane.cells.iter().all(|c| c.is_empty()), "not in a column");
        assert_eq!((b.column_counts[0], lane.tally.n, lane.tally.need), (0, 0, 0));
        // Stopped at a permission prompt: only the person can move it on. Needs you, in the column, marked as sent.
        let snap = fleet(&row("waiting", ""), true);
        let s = snap.session("studio:t1").unwrap();
        assert!(s.needs_you(NOW) && s.sent_asks(NOW));
        assert_eq!(s.sent_line(NOW).as_deref(), Some("Waiting for you 10m"));
        let b = board::build(&snap, NOW, &Default::default(), None);
        let lane = b.lane("studio").unwrap();
        assert!(lane.sent.is_empty());
        assert_eq!(lane.cells[board::Column::Need.index()], vec!["studio:t1".to_string()]);
        assert_eq!((b.column_counts[0], lane.tally.need), (1, 1));
        assert_eq!(snap.sent_out_line("laptop:boss", NOW).as_deref(), Some("1 task out: 1 waiting for you"));
        // A message held for it is the person's own: that counts too.
        let snap = fleet(&row("idle", "").replace(r#""activity":"needs""#, r#""activity":"held","held":true"#), true);
        assert!(snap.session("studio:t1").unwrap().needs_you(NOW));
    }

    #[test]
    fn a_finished_sent_task_leaves_the_board_soon_after_its_report_is_read() {
        let row = |done_ago: f64, read_ago: Option<f64>| {
            let read = read_ago.map(|r| format!(r#","read_at":{}"#, NOW - r)).unwrap_or_default();
            fleet(
                &format!(
                    r#"{{"sid":"t1","title":"Verify","kind":"background","status":"stopped","activity":"quiet","ctx":9000,
                    "active":{at},{FROM},"done_at":{at}{read}}}}}"#,
                    at = NOW - done_ago
                ),
                true,
            )
        };
        let on = |snap: &Snapshot| {
            !board::build(snap, NOW, &Default::default(), None).lane("studio").unwrap().sent.is_empty()
        };
        let snap = row(300.0, Some(200.0));
        assert_eq!(snap.session("studio:t1").unwrap().sent_line(NOW).as_deref(), Some("Done 5m ago, report read"));
        assert!(on(&snap));
        assert!(!on(&row(3600.0, Some(SENT_READ_KEEP + 1.0))), "read ten minutes ago: History has it");
        let snap = row(3600.0, None);
        assert_eq!(
            snap.session("studio:t1").unwrap().sent_line(NOW).as_deref(),
            Some("Finished 1h ago. Report unread.")
        );
        assert!(on(&snap), "nobody read it: it stays a day");
        assert!(!on(&row(SENT_UNREAD_KEEP + 60.0, None)));
        // and it never takes a Quiet row from the person's own chats
        let b = board::build(&row(SENT_UNREAD_KEEP + 60.0, None), NOW, &Default::default(), None);
        assert!(b.lane("studio").unwrap().cells.iter().all(|c| c.is_empty()));
    }

    #[test]
    fn move_to_my_chats_is_offered_for_a_sent_task_when_the_server_can_keep_it() {
        use crate::actions::{self, ActionId};
        let rows = format!(
            r#"{{"sid":"t1","title":"Verify (for Your Laptop)","kind":"background","status":"idle","active":{NOW},{FROM}}}}},
               {{"sid":"mine","title":"Holiday plans","kind":"interactive","status":"idle","active":{NOW}}}"#
        );
        let has = |snap: &Snapshot, key: &str| {
            actions::for_session(snap.session(key).unwrap(), snap, NOW).iter().any(|x| x.id == ActionId::Adopt)
        };
        let snap = fleet(&rows, true);
        assert!(has(&snap, "studio:t1"));
        assert!(!has(&snap, "studio:mine"), "nothing to move: it is the person's already");
        let a = actions::for_session(snap.session("studio:t1").unwrap(), &snap, NOW);
        assert_eq!(a.iter().find(|x| x.id == ActionId::Adopt).unwrap().title, "Move to my chats");
        // An older server has nowhere to write it down, so the app does not offer what would not stick.
        let old = fleet(&rows.replace(&format!(",{FROM}}}"), ""), false);
        assert!(old.session("studio:t1").unwrap().is_sent() && !has(&old, "studio:t1"));
    }

    #[test]
    fn an_older_server_is_read_by_the_name_tag_and_only_for_a_real_machine() {
        let rows = format!(
            r#"{{"sid":"t1","title":"Nov 3 2:10p Check the build (for Your Laptop)","kind":"background","status":"idle","active":{NOW}}},
               {{"sid":"m1","title":"Gift ideas (for Mum)","kind":"interactive","status":"idle","active":{NOW}}}"#
        );
        let snap = fleet(&rows, false);
        let sent = snap.session("studio:t1").unwrap().sent.clone().unwrap();
        assert_eq!(
            (sent.machine.as_deref(), sent.label.as_str(), sent.sid.as_deref()),
            (Some("laptop"), "Your Laptop!", None)
        );
        assert_eq!(sent.from_line(), "from a chat on Your Laptop!");
        assert!(!snap.session("studio:m1").unwrap().is_sent());
        // A server that keeps origins has the last word: a chat the person took over keeps its old name, not its mark.
        assert!(!fleet(&rows, true).session("studio:t1").unwrap().is_sent());
    }

    #[test]
    fn a_legacy_reminder_without_an_id_does_not_hide_a_running_turn() {
        let raw: ApiSessions = serde_json::from_value(serde_json::json!({
            "machines": [{"name": "studio", "sessions": [
                {"sid": "a", "activity": "needs", "status": "busy", "active": NOW,
                 "needs": " Task ", "ask": {"source": "todo", "summary": "Task"}},
                {"sid": "b", "activity": "working", "status": "idle",
                 "ask": {"source": "todo", "todo": "1", "summary": "Task"}}
            ]}]
        }))
        .unwrap();
        let snap = normalize(&raw, NOW);
        for key in ["studio:a", "studio:b"] {
            let row = snap.session(key).unwrap();
            assert!(row.ask.is_none() && row.needs.is_none());
            assert_eq!(row.activity, Activity::Working);
        }
    }

    #[test]
    fn an_old_checklist_cannot_make_a_chat_wait_or_hide_a_real_question() {
        let mut raw: ApiSessions = serde_json::from_value(serde_json::json!({
            "features": ["todo"], "machines": [{"name": "studio", "sessions": [
                {"sid": "a", "activity": "needs", "status": "idle", "needs": "Old task",
                 "ask": {"source": "todo", "todo": "1", "summary": "Old task"}, "todo": {"open": 1}},
                {"sid": "b", "activity": "needs", "status": "waiting",
                 "ask": {"kind": "open", "summary": "Choose", "todo": "2"}}
            ]}]
        }))
        .unwrap();
        let snap = normalize(&raw, NOW);
        let a = snap.session("studio:a").unwrap();
        assert!(a.todo.is_none() && a.ask.is_none() && a.needs.is_none() && !a.waiting);
        let b = snap.session("studio:b").unwrap();
        assert!(b.waiting && b.ask.as_ref().unwrap().todo.is_none());
        raw.features.push("private_todo".into());
        assert_eq!(normalize(&raw, NOW).session("studio:a").unwrap().todo.as_ref().unwrap().open, 1);
    }

    #[test]
    fn a_fresh_wait_needs_you_and_says_its_need() {
        let s = waiting(600.0, Some("  confirm option 1\n or 2 "), Some("1"));
        assert_eq!(s.lamp(NOW), Lamp::Wait);
        assert!(!s.parked(NOW));
        assert!(s.needs_you(NOW));
        assert_eq!(s.needs.as_deref(), Some("confirm option 1 or 2"), "one tidy line");
        assert_eq!(s.suggested_reply.as_deref(), Some("1"));
        assert_eq!(s.wait_line(NOW, None).as_deref(), Some("Needs: confirm option 1 or 2"));
        assert_eq!(s.phrase(NOW), "Needs: confirm option 1 or 2");
    }

    #[test]
    fn without_a_need_the_usual_words_stand() {
        let s = waiting(600.0, Some("   "), None);
        assert_eq!(s.needs, None);
        assert_eq!(s.wait_line(NOW, None), None);
        assert_eq!(s.phrase(NOW), "Waiting for you");
    }

    #[test]
    fn a_day_later_it_is_parked_and_stops_counting() {
        let s = waiting(2.0 * 86400.0 + 3600.0, Some("pick a name"), None);
        assert!(s.parked(NOW));
        assert_eq!((s.lamp(NOW), s.word(NOW)), (Lamp::Idle, "Parked"), "out of Needs you, with the quiet chats");
        assert_eq!(s.phrase(NOW), "Waiting 2 days: pick a name");
        assert!(s.ask_now(NOW).is_some(), "it can still be answered");
        assert!(!s.needs_you(NOW));
        assert_eq!(s.wait_line(NOW, None).as_deref(), Some("Waiting 2 days: pick a name"));
        let one = waiting(PARKED + 60.0, None, None);
        assert_eq!(one.wait_line(NOW, None).as_deref(), Some("Waiting 1 day"));
        let edge = waiting(PARKED, None, None);
        assert!(edge.needs_you(NOW));
        assert!(!edge.parked(NOW));
        let after = waiting(PARKED + 1.0, None, None);
        assert!(after.parked(NOW));
        assert!(!after.needs_you(NOW));
        // Just under a day: not yet.
        assert!(!waiting(PARKED - 60.0, None, None).parked(NOW));

        let fresh = waiting(600.0, None, None);
        let t = board::tally([&s, &fresh], NOW);
        assert_eq!((t.wait, t.idle, t.need), (1, 1, 1));
    }

    /// One waiting chat on "studio", its cache as given (`cache` is the JSON after the activity).
    fn asking(activity: &str, ctx: u64, cache: &str, extra: &str) -> Snapshot {
        fleet(
            &format!(
                r#"{{"sid":"q1","title":"Pick a name","kind":"background","status":"waiting","state":"blocked",
                "activity":"{activity}","needs":"pick a name","ctx":{ctx},"active":{},{cache}{extra}}}"#,
                NOW - 600.0
            ),
            true,
        )
    }

    #[test]
    fn a_question_needs_you_whatever_the_cache_and_cold_is_said_beside_it() {
        let warm = format!(r#""cache":"warm","cold_at":{}"#, NOW + 100.0);
        let snap = asking("needs", 40_000, &warm, "");
        let s = snap.session("studio:q1").unwrap();
        let col = |now: f64| {
            let b = board::build(&snap, now, &Default::default(), None);
            let lane = b.lane("studio").unwrap();
            (b.locate("studio:q1").map(|x| x.1), b.column_counts[0], lane.tally.need, lane.tally.wait)
        };
        let explain = |now: f64| plain_text(&s.explain(now));
        // Warm, and after the cache runs out: it needs you everywhere, in the same words.
        for now in [NOW, NOW + 101.0] {
            assert_eq!(s.lamp(now), Lamp::Wait);
            assert!(s.needs_you(now) && s.asked() && s.ask_now(now).is_some());
            assert_eq!(col(now), (Some(board::Column::Need), 1, 1, 1));
            assert_eq!((s.word(now), s.phrase(now).as_str()), ("Needs you", "Needs: pick a name"));
            assert!(explain(now).starts_with("Claude asked something and is waiting for your answer"));
        }
        // Cold is a fact of its own: what the answer costs.
        assert!(!s.asked_cold(NOW) && !explain(NOW).contains("cold"));
        assert!(s.asked_cold(NOW + 101.0));
        assert!(explain(NOW + 101.0).ends_with("Its cache has gone cold, so your answer re-reads 40k tokens."));
        // A big one too, and its row carries the cost.
        let big = asking("needs", 200_000, r#""cache":"cold","cold_at":1.0"#, "");
        let b = board::build(&big, NOW, &Default::default(), None);
        assert_eq!((b.locate("studio:q1").map(|x| x.1), b.column_counts[0]), (Some(board::Column::Need), 1));
        let l = crate::live::live(big.session("studio:q1").unwrap(), NOW, true, None);
        assert_eq!((l.word, l.pill, l.expensive.as_deref()), ("Needs you", Some("cold"), Some("re-reads 200k")));
        // A cache nobody knows, and an older server that said cold by a flag.
        for cache in [r#""cache":"unknown""#, r#""ctx_limit":300000"#, r#""cold":true,"cache_left":0"#] {
            let u = asking("needs", 40_000, cache, "");
            assert!(u.session("studio:q1").unwrap().needs_you(NOW), "{cache}");
        }
    }

    #[test]
    fn a_parked_chat_leaves_the_column_and_the_counts_stay_right() {
        let at = |ctx: u64, cache: &str| {
            let snap = asking("parked", ctx, cache, "");
            let b = board::build(&snap, NOW, &Default::default(), None);
            let s = snap.session("studio:q1").unwrap();
            assert!(s.parked(NOW) && !s.needs_you(NOW));
            assert_eq!((s.word(NOW), b.column_counts[0]), ("Parked", 0));
            assert!(s.phrase(NOW).starts_with("Waiting 1 day: pick a name"));
            b.locate("studio:q1").map(|x| x.1)
        };
        assert_eq!(at(40_000, r#""cache":"cold","cold_at":1.0"#), Some(board::Column::Quiet));
        assert_eq!(at(40_000, r#""cache":"unknown""#), Some(board::Column::Quiet));
        assert_eq!(at(200_000, r#""cache":"cold","cold_at":1.0"#), Some(board::Column::Cold), "a big cold one");
        let snap = asking("parked", 40_000, r#""cache":"cold","cold_at":1.0"#, "");
        let fresh = waiting(600.0, None, None);
        let t = board::tally([snap.session("studio:q1").unwrap(), &fresh], NOW);
        assert_eq!((t.wait, t.need, t.idle), (1, 1, 1));
    }

    /// A chat Switchboard stopped while it waited for an answer, `ago` seconds after it asked. `activity`: "needs" or
    /// "parked" by its age from this server, always "parked" from an older one.
    fn stopped_asking(ctx: u64, ago: f64, activity: &str, extra: &str) -> Snapshot {
        fleet(
            &format!(
                r#"{{"sid":"q1","title":"Pick a name","kind":"background","status":"stopped","state":"blocked",
                "activity":"{activity}","needs":"pick a name","ctx":{ctx},"active":{at},"cache":"cold","cold_at":1.0,
                "ask":{{"kind":"choose","summary":"Which name should the app have?",
                        "options":[{{"label":"Harbor","reply":"Harbor"}},{{"label":"Pier","reply":"Pier"}}]}},
                "reaped":{{"at":{at},"reason":"idle","idle_h":7,"by":"auto"}},
                "stop_note":{{"kind":"asked","at":{at},"text":"Which name should the app have?","last":"Two names fit."}}{extra}}}"#,
                at = NOW - ago
            ),
            true,
        )
    }

    #[test]
    fn a_chat_stopped_while_it_waited_still_needs_you_with_its_question() {
        for activity in ["needs", "parked"] {
            let snap = stopped_asking(40_000, 3.0 * 3600.0, activity, "");
            let s = snap.session("studio:q1").unwrap();
            assert!(!s.alive && s.asked() && s.auto_stopped() && !s.parked(NOW));
            // exactly as a cold asked chat that still runs: never Stopped, never Parked
            assert_eq!((s.lamp(NOW), s.word(NOW)), (Lamp::Wait, "Needs you"));
            assert_eq!(s.phrase(NOW), "Needs: pick a name");
            assert_eq!(s.left_off(), None, "its question is the line; no second one");
            let said = plain_text(&s.explain(NOW));
            assert!(said.starts_with("Claude asked something and is waiting for your answer, on Studio."), "{said}");
            assert!(said.ends_with("your answer re-reads 40k tokens.") && !said.contains("Stopped"), "{said}");
            // the answer card stays, with the agent's own question and choices
            assert_eq!(s.ask_now(NOW).unwrap().summary, "Which name should the app have?");
            assert!(s.needs_you(NOW));
            assert_eq!(snap.needs_count(NOW, None, |_| false), 1);
            let b = board::build(&snap, NOW, &Default::default(), None);
            assert_eq!((b.locate("studio:q1").map(|x| x.1), b.column_counts[0]), (Some(board::Column::Need), 1));
            // the strip and the inspector's head
            let l = crate::live::live(s, NOW, true, None);
            assert_eq!((l.word, l.detail.as_str()), ("Needs you", "Which name should the app have?"));
            assert_eq!(l.pill, Some("cold"), "not a parked pill");
            // a reply resumes it first: the chat's own actions offer the resume
            let acts = crate::actions::for_session(s, &snap, NOW);
            assert!(acts.iter().any(|a| a.id == crate::actions::ActionId::Resume && !a.disabled));
        }
        // A day after it asked it is parked, as it would have been running.
        let snap = stopped_asking(40_000, 3.0 * 86400.0, "parked", "");
        let s = snap.session("studio:q1").unwrap();
        assert!(s.parked(NOW) && !s.needs_you(NOW));
        assert_eq!((s.lamp(NOW), s.phrase(NOW).as_str()), (Lamp::Idle, "Waiting 3 days: pick a name"));
        let big = stopped_asking(200_000, 3.0 * 86400.0, "parked", "");
        assert_eq!(big.session("studio:q1").unwrap().lamp(NOW), Lamp::Cold);
    }

    #[test]
    fn a_chat_stopped_in_the_middle_of_something_says_so_in_one_line() {
        let row = |kind: &str, text: &str| {
            fleet(
                &format!(
                    r#"{{"sid":"w1","title":"Build it","kind":"background","status":"stopped","activity":"quiet",
                    "ctx":40000,"active":{at},"cache":"cold","cold_at":1.0,
                    "reaped":{{"at":{at},"reason":"stalled","idle_h":24,"by":"auto"}},
                    "stop_note":{{"kind":"{kind}","at":{at},"text":"{text}","last":"On it."}}}}"#,
                    at = NOW - 3600.0
                ),
                true,
            )
        };
        let snap = row("working", "Running the test suite");
        let s = snap.session("studio:w1").unwrap();
        // the saved text alone, and the word any quiet chat has: nothing names a stop
        assert_eq!((s.word(NOW), s.left_off()), ("Quiet", Some("Running the test suite")));
        assert!(!s.phrase(NOW).contains("Stopped") && !plain_text(&s.explain(NOW)).contains("Stopped"));
        let snap = row("command", "npm run dev");
        let s = snap.session("studio:w1").unwrap();
        assert_eq!((s.word(NOW), s.left_off()), ("Quiet", Some("npm run dev")));
        assert!(s.auto_stopped() && !s.asked());
        assert_eq!(
            board::build(&snap, NOW, &Default::default(), None).locate("studio:w1").map(|x| x.1),
            Some(board::Column::Quiet),
            "with the quiet ones"
        );
        // a kind this app does not know says nothing, nor does a note with no text, and a row without a note is
        // as before
        assert_eq!(row("later", "x").session("studio:w1").unwrap().left_off(), None);
        assert_eq!(row("working", "  ").session("studio:w1").unwrap().left_off(), None);
        let plain =
            fleet(r#"{"sid":"w1","title":"Build it","kind":"background","status":"stopped","stop_note":7}"#, true);
        let p = plain.session("studio:w1").unwrap();
        assert!(p.stop_note.is_none() && p.left_off().is_none() && !p.auto_stopped());
    }

    #[test]
    fn a_scheduled_task_check_shows_on_a_running_chat_only() {
        let row = |status: &str, extra: &str| {
            fleet(
                &format!(
                    r#"{{"sid":"c1","title":"Nightly report","kind":"background","status":"{status}","activity":"quiet",
                    "ctx":40000,"active":{NOW},
                    "check":{{"kind":"schedule","at":{NOW},"text":"  The nightly report failed twice.\n Look at the log. "}}{extra}}}"#
                ),
                true,
            )
        };
        let snap = row("idle", "");
        let s = snap.session("studio:c1").unwrap();
        assert_eq!(s.check_line(), Some("The nightly report failed twice. Look at the log."));
        assert!(!s.needs_you(NOW), "a quiet line, never a badge");
        assert_eq!(snap.needs_count(NOW, None, |_| false), 0);
        assert_eq!(row("stopped", "").session("studio:c1").unwrap().check_line(), None);
        let none =
            fleet(r#"{"sid":"c1","title":"Nightly report","kind":"background","status":"idle","check":"soon"}"#, true);
        assert_eq!(none.session("studio:c1").unwrap().check_line(), None, "an odd value is dropped");
    }

    #[test]
    fn status_note_is_parsed_and_trimmed() {
        let snap = fleet(
            r#"{"sid":"x1","agent":"codex","title":"Tests","kind":"background","status":"idle","status_note":"  This chat's status isn't followed.  "}"#,
            true,
        );
        let s = snap.session("studio:x1").unwrap();
        assert_eq!(s.status_note_line(), Some("This chat's status isn't followed."));
        assert_eq!(s.raw_title, "Tests", "rename must not include the status explanation");
        let blank = fleet(r#"{"sid":"x2","title":"Tests","status":"idle","status_note":"  "}"#, true);
        assert_eq!(blank.session("studio:x2").unwrap().status_note_line(), None);
        let odd = fleet(r#"{"sid":"x3","title":"Tests","status":"idle","status_note":9}"#, true);
        assert_eq!(odd.session("studio:x3").unwrap().status_note_line(), None);
    }

    #[test]
    fn the_needs_count_is_for_the_computers_asked_about() {
        let warm = format!(r#""cache":"warm","cold_at":{}"#, NOW + 100.0);
        let snap = asking("needs", 40_000, &warm, "");
        assert_eq!(snap.needs_count(NOW, None, |_| false), 1);
        assert_eq!(snap.needs_count(NOW, Some("studio"), |_| false), 1);
        assert_eq!(snap.needs_count(NOW, Some("laptop"), |_| false), 0, "a lane's window counts its own chats");
        assert_eq!(snap.needs_count(NOW, None, |k| k == "studio:q1"), 0, "one just acted on is left out");
        assert_eq!(snap.needs_count(NOW + 200.0, None, |_| false), 1, "gone cold: it still needs you");
    }

    #[test]
    fn sub_chats_do_not_add_to_needs_count_unless_sub_notify_is_on() {
        let mk = |prefs: &str| {
            let raw: ApiSessions = serde_json::from_str(&format!(
                r#"{{"now":{NOW},"prefs":{prefs},"machines":[{{"name":"studio","label":"Studio","online":true,"sessions":[
                    {{"sid":"p1","title":"Parent","kind":"background","status":"idle","activity":"quiet","active":{t}}},
                    {{"sid":"c1","title":"Child","kind":"background","status":"waiting","activity":"needs","active":{t},"parent":{{"machine":"studio","sid":"p1"}}}}
                ]}}]}}"#,
                t = NOW - 60.0
            ))
            .unwrap();
            normalize(&raw, NOW)
        };
        let off = mk("{}");
        assert!(off.session("studio:c1").unwrap().needs_you(NOW), "still shows quietly on the parent's row");
        assert_eq!(off.needs_count(NOW, None, |_| false), 0, "no badge for sub-chats by default");
        assert_eq!(mk(r#"{"sub_notify":false}"#).needs_count(NOW, None, |_| false), 0);
        assert_eq!(
            mk(r#"{"sub_notify":"yes"}"#).needs_count(NOW, None, |_| false),
            0,
            "invalid value falls back to off"
        );
        assert_eq!(mk(r#"{"sub_notify":true}"#).needs_count(NOW, None, |_| false), 1, "counts when turned on");
    }

    #[test]
    fn a_held_message_needs_you_however_cold_the_chat_is() {
        // The guard holds a message because the chat is cold: going cold cannot be what ends it.
        let snap = asking("held", 200_000, r#""cache":"cold","cold_at":1.0"#, r#","held":true"#);
        let s = snap.session("studio:q1").unwrap();
        assert_eq!(s.lamp(NOW), Lamp::Held);
        assert!(s.needs_you(NOW) && !s.asked_cold(NOW));
        let b = board::build(&snap, NOW, &Default::default(), None);
        assert_eq!((b.locate("studio:q1").map(|x| x.1), b.column_counts[0]), (Some(board::Column::Need), 1));
    }

    #[test]
    fn a_sent_task_at_a_prompt_needs_you_for_a_day_cold_or_not() {
        let at = |activity: &str| {
            let snap = asking(activity, 40_000, r#""cache":"cold","cold_at":1.0"#, &format!(",{FROM}}}"));
            let s = snap.session("studio:q1").unwrap().clone();
            let b = board::build(&snap, NOW, &Default::default(), None);
            (s, b.lane("studio").unwrap().sent.len(), b.column_counts[0])
        };
        let (s, sent, need) = at("needs");
        assert!(s.sent_asks(NOW) && s.needs_you(NOW));
        assert_eq!((sent, need), (0, 1));
        assert_eq!(s.sent_line(NOW).as_deref(), Some("Waiting for you 10m"));
        // A day old: back in its own line, which still says it waits.
        let (s, sent, need) = at("parked");
        assert!(s.sent_waits() && !s.sent_asks(NOW) && !s.needs_you(NOW));
        assert_eq!((sent, need), (1, 0));
        assert_eq!(s.sent_state(NOW), Some(SentState::Asks), "not Done: it never finished");
        assert_eq!(s.sent_line(NOW).as_deref(), Some("Waiting 1 day"));
        assert!(s.sent_on_board(NOW + 30.0 * 86400.0), "it stays on the board while it waits");
    }

    #[test]
    fn held_and_working_chats_are_never_parked() {
        // The server says held (it outranks parked); an older server's held flag reads the same.
        let mut s = waiting(3.0 * 86400.0, None, None);
        s.held = true;
        s.activity = Activity::Held;
        assert!(!s.parked(NOW));
        assert!(s.needs_you(NOW));
        assert_eq!(s.wait_line(NOW, None), None);
        let mut s = waiting(3.0 * 86400.0, None, None);
        s.waiting = false;
        s.activity = Activity::Working;
        assert!(!s.parked(NOW));
    }

    #[test]
    fn cards_clip_a_long_need() {
        let long = "confirm the migration plan for the database tables and then the cache layer and finally the search index rebuild that follows";
        let s = waiting(600.0, Some(long), None);
        let card = s.wait_line(NOW, Some(60)).unwrap();
        assert!(card.ends_with("..."));
        assert!(card.chars().count() <= "Needs: ".len() + 60);
        assert_eq!(s.wait_line(NOW, None).unwrap(), format!("Needs: {long}"));
        // The server's caps hold here too.
        let s = waiting(600.0, Some(&"x".repeat(400)), Some(&"y".repeat(300)));
        assert_eq!(s.needs.unwrap().len(), 300);
        assert_eq!(s.suggested_reply.unwrap().len(), 200);
    }

    #[test]
    fn a_waiting_chat_always_has_something_to_answer() {
        let s = waiting(600.0, Some("pick a name"), None);
        let a = s.ask_now(NOW).unwrap();
        assert_eq!((a.kind, a.summary.as_str()), (crate::ask::AskKind::Open, "pick a name"));
        let mut s = waiting(600.0, Some("pick a name"), None);
        s.held = true;
        assert_eq!(s.ask_now(NOW), None);

        let raw = r#"{"sid": "s1", "status": "waiting", "state": "blocked", "active": 1791781709, "needs": "the need",
            "ask": {"kind": "task", "steps": ["Plug it in"], "done_reply": "Done, plugged in."}}"#;
        let a: ApiSession = serde_json::from_str(raw).unwrap();
        let s = session(&a, &ApiMachine { name: "studio".into(), ..Default::default() }, "Studio", "Claude", NOW);
        let k = s.ask_now(NOW).unwrap();
        assert_eq!(k.kind, crate::ask::AskKind::Task);
        assert_eq!(k.summary, "the need", "the need stands in for a missing summary");
        // an odd ask never sinks the row
        let a: ApiSession = serde_json::from_str(r#"{"sid": "x", "status": "waiting", "ask": "oops"}"#).unwrap();
        assert_eq!(a.ask, None);
    }

    #[test]
    fn older_servers_parse_without_the_new_fields() {
        let a: ApiSession = serde_json::from_str(r#"{"sid": "x", "status": "waiting", "needs": 5}"#).unwrap();
        assert_eq!(a.needs, None);
        assert_eq!(a.suggested_reply, None);
    }

    #[test]
    fn a_codex_chat_without_a_cost_estimate_never_shows_a_price() {
        let m = ApiMachine { name: "work".into(), ..Default::default() };
        let a: ApiSession = serde_json::from_str(r#"{"sid":"x","agent":"codex","status":"idle","ctx":5000}"#).unwrap();
        let chat = session(&a, &m, "Work", "Work", NOW);
        assert_eq!(chat.cost_line(NOW), None);
        assert_eq!(chat.cost_how(), None);
    }

    #[test]
    fn a_star_is_read_and_defaults_off() {
        let m = ApiMachine { name: "studio".into(), ..Default::default() };
        let a: ApiSession = serde_json::from_str(r#"{"sid": "x", "status": "idle", "star": true}"#).unwrap();
        assert!(session(&a, &m, "Studio", "Claude", NOW).star);
        let a: ApiSession = serde_json::from_str(r#"{"sid": "x", "status": "idle"}"#).unwrap();
        assert!(!session(&a, &m, "Studio", "Claude", NOW).star);
    }

    #[test]
    fn a_chat_its_machines_restart_ended_is_told_apart() {
        let boot = NOW - 600.0;
        let m = ApiMachine { name: "studio".into(), boot: Some(boot), ..Default::default() };
        let at = |status: &str, active: f64| {
            let a: ApiSession = serde_json::from_str(&format!(
                r#"{{"sid": "x", "kind": "background", "status": "{status}", "active": {active}, "mtime": {active}}}"#
            ))
            .unwrap();
            session(&a, &m, "Studio", "Claude", NOW).cut
        };
        assert!(at("stopped", boot - 3000.0), "last active before the restart, and not running");
        assert!(!at("stopped", boot + 60.0), "stopped after the restart: somebody stopped it");
        assert!(!at("idle", boot - 3000.0), "running again");
        // a machine that does not say when it started (an older agent or server): nothing is taken for cut off
        let m = ApiMachine { name: "studio".into(), ..Default::default() };
        let a: ApiSession =
            serde_json::from_str(r#"{"sid": "x", "kind": "background", "status": "stopped", "active": 5}"#).unwrap();
        assert!(!session(&a, &m, "Studio", "Claude", NOW).cut);
        assert!(!cut_by_restart(false, 0.0, Some(boot)), "no time known for the chat");
    }

    #[test]
    fn groups_come_with_the_snapshot_and_follow_the_thread() {
        let raw: ApiSessions = serde_json::from_str(
            r#"{"machines": [{"name": "studio", "sessions": [
                {"sid": "s1", "thread": "t1", "status": "idle", "group": "g1"},
                {"sid": "s2", "status": "idle"}]}],
               "groups": [{"id": "g1", "name": "Server", "color": "cyan", "members": ["t1"]}, {"id": "", "members": []},
                          {"id": "g2", "name": 7, "color": "plaid", "members": ["s9", 3]}]}"#,
        )
        .unwrap();
        let mut snap = normalize(&raw, NOW);
        assert_eq!(snap.groups.len(), 2, "a group without an id is dropped");
        assert_eq!(
            (snap.groups[1].name.as_str(), snap.groups[1].color, snap.groups[1].members.clone()),
            ("", crate::groups::GroupColor::Grey, vec!["s9".to_string()])
        );
        let s1 = snap.session("studio:s1").unwrap().clone();
        assert_eq!(s1.group.as_deref(), Some("g1"));
        assert_eq!(snap.group_of(&s1).map(|g| g.name.as_str()), Some("Server"));
        // A change made here: s2 (no thread, so its own sid) joins g2, s1 leaves.
        let mut gs = snap.groups.clone();
        crate::groups::Op::Add { id: "g2".into(), thread: "s2".into(), index: None }.apply(&mut gs, "");
        crate::groups::Op::Remove { thread: "t1".into() }.apply(&mut gs, "");
        snap.regroup(gs);
        assert_eq!(snap.groups.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(), vec!["g2"]);
        assert_eq!(snap.session("studio:s1").unwrap().group, None);
        assert_eq!(snap.session("studio:s2").unwrap().group.as_deref(), Some("g2"));
        // An older server: no groups at all.
        let old: ApiSessions = serde_json::from_str(r#"{"machines": [], "groups": "nope"}"#).unwrap();
        assert!(normalize(&old, NOW).groups.is_empty());
    }

    #[test]
    fn supports_model_once_checks_agent_features_and_old_helpers() {
        let raw: ApiSessions = serde_json::from_str(
            r#"{"machines": [
                {"name": "old", "online": true, "features": ["model_once"], "sessions": [
                    {"sid": "s1", "status": "idle"},
                    {"sid": "s2", "agent": "codex", "status": "idle"},
                    {"sid": "s3", "agent": "antigravity", "status": "idle"}
                ]},
                {"name": "new", "online": true, "features": ["model_once"],
                 "agent_features": {"claude": ["model_once"], "codex": ["resume"]},
                 "sessions": [
                    {"sid": "s4", "status": "idle"},
                    {"sid": "s5", "agent": "codex", "status": "idle"}
                ]}
            ]}"#,
        )
        .unwrap();
        let snap = normalize(&raw, NOW);
        // Older helper without agent_features: only ACP chats get model_once
        assert!(!snap.supports_model_once(snap.session("old:s1").unwrap()));
        assert!(!snap.supports_model_once(snap.session("old:s2").unwrap()));
        assert!(snap.supports_model_once(snap.session("old:s3").unwrap()));
        // New helper with agent_features: obeys each agent's own capability list
        assert!(snap.supports_model_once(snap.session("new:s4").unwrap()));
        assert!(!snap.supports_model_once(snap.session("new:s5").unwrap()));
    }

    #[test]
    fn fresh_uses_the_chats_own_controls() {
        let raw: ApiSessions = serde_json::from_str(
            r#"{"machines":[
            {"name":"new","online":true,"agent_features":{"codex":["fresh"],"claude":[]},
             "sessions":[{"sid":"cx","agent":"codex","status":"idle"},{"sid":"cl","agent":"claude","status":"idle"}]},
            {"name":"legacy","online":true,"features":["codex_fresh"],
             "sessions":[{"sid":"cx","agent":"codex","status":"idle"}]},
            {"name":"denied","online":true,"features":["codex_fresh"],"agent_features":{"codex":[]},
             "sessions":[{"sid":"cx","agent":"codex","status":"idle"}]},
            {"name":"old","online":true,
             "sessions":[{"sid":"cx","agent":"codex","status":"idle"},{"sid":"cl","agent":"claude","status":"idle"}]}
        ]}"#,
        )
        .unwrap();
        let snap = normalize(&raw, NOW);
        let fresh = |key| snap.can_start_fresh(snap.session(key).unwrap());
        assert!(fresh("legacy:cx") && !fresh("denied:cx"));
        assert!(fresh("new:cx") && !fresh("new:cl"));
        assert!(!fresh("old:cx") && fresh("old:cl"));
    }

    #[test]
    fn can_fork_chat_and_unknown_agent_follow_agent_features() {
        let raw: ApiSessions = serde_json::from_str(
            r#"{"machines": [
                {"name": "new", "online": true, "features": [],
                 "agent_features": {
                    "codex": ["start", "resume", "fork", "terminal"],
                    "quill": ["start", "resume", "stop", "dismiss", "rename", "transcript"]
                 },
                 "sessions": [
                    {"sid": "cx", "agent": "codex", "status": "idle"},
                    {"sid": "ql", "agent": "quill", "status": "idle"}
                ]}
            ]}"#,
        )
        .unwrap();
        let snap = normalize(&raw, NOW);
        let cx = snap.session("new:cx").unwrap();
        let ql = snap.session("new:ql").unwrap();
        assert!(snap.can_fork_chat(cx), "agent_features advertises fork without legacy codex_fork");
        assert!(!snap.can_fork_chat(ql), "quill does not advertise fork");
        assert!(!ql.is_claude(), "unknown agent must not be misclassified as Claude Code");
    }

    #[test]
    fn project_copies_lists_every_copy_and_keeps_current() {
        let raw: ApiSessions = serde_json::from_str(
            r#"{"machines": [
                {"name": "studio", "label": "Studio", "online": true, "sessions": []},
                {"name": "laptop", "label": "Laptop", "online": true, "sessions": []}
            ], "projects": [
                {"id": "p-app", "name": "app", "copies": [
                    {"machine": "studio", "label": "Studio", "folder": "code/app"},
                    {"machine": "laptop", "label": "Laptop", "folder": "work/app"},
                    {"machine": "laptop", "label": "Laptop", "folder": "work/app"}
                ]}
            ]}"#,
        )
        .unwrap();
        let snap = normalize(&raw, NOW);
        let copies = snap.project_copies(Some("p-app"), "studio", "code/app");
        assert_eq!(copies.len(), 2);
        assert_eq!((copies[0].machine.as_str(), copies[0].folder.as_str()), ("studio", "code/app"));
        assert_eq!((copies[1].machine.as_str(), copies[1].folder.as_str()), ("laptop", "work/app"));

        // If the opened folder is not yet in projects, keep it at the front without losing the others
        let extra = snap.project_copies(Some("p-app"), "laptop", "other/app");
        assert_eq!(extra.len(), 3);
        assert_eq!(extra[0].folder, "other/app");
    }
}
