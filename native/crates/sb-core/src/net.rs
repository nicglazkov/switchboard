//! HTTP to the Switchboard server, with the same fallback across saved addresses as the iPhone app
//! (ios/Shared/HostResolver.swift): every candidate is probed at once, the earliest one that answers wins, and once
//! a later one answers the earlier ones get only a short grace, so a LAN probe hanging away from home costs nothing.
//! Nothing is built in: with no saved address the server is looked for on the local network (discover.rs).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::api::{
    ApiBrowse, ApiChatSummary, ApiChats, ApiFiles, ApiFolders, ApiGroupsReply, ApiJob, ApiKeep, ApiPair, ApiPostReply,
    ApiPrefs, ApiRoute, ApiSessions, ApiSummary, ApiThread,
};

/// The server's port when an address leaves it out.
pub const PORT: u16 = 8130;

/// How long the local network search waits for answers.
pub const BROWSE_FOR: Duration = Duration::from_millis(1500);

/// A LAN address answers at once or not at all; anything else (a Tailscale address can take a few seconds to wake
/// after a network change) gets longer.
pub fn probe_timeout(base: &str) -> Duration {
    if is_lan(base) { Duration::from_millis(2500) } else { Duration::from_secs(6) }
}

/// Whether the address is on the local network: a private IPv4 address or a .local name.
pub fn is_lan(base: &str) -> bool {
    let rest = base.split_once("://").map(|(_, r)| r).unwrap_or(base);
    let host = rest.split(['/', ':']).next().unwrap_or("");
    if host.to_ascii_lowercase().ends_with(".local") {
        return true;
    }
    host.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| ip.is_private() || ip.is_link_local())
}

/// Why what was typed can't be the server's address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadAddress {
    /// An https:// address. The apps talk to the server over plain http, on the home network or Tailscale.
    Https,
    /// Not an address.
    NotOne,
}

impl BadAddress {
    /// The words for the person who typed it.
    pub fn says(self) -> &'static str {
        match self {
            BadAddress::Https => "Switchboard connects over http. Use the http:// address.",
            BadAddress::NotOne => "That's not an address. Try something like 192.0.2.10:8130 or studio.local.",
        }
    }
}

/// A server address as typed ("192.0.2.10", "studio.local:8130", "http://studio.local:8130/#board", "[fd7a::1]") as
/// a base URL: http://, the default port when none is given, and nothing after the port (a pasted link's path or
/// query is dropped). An IPv6 address goes in brackets.
pub fn parse_base(typed: &str) -> Result<String, BadAddress> {
    let t = typed.trim();
    let rest = match t.split_once("://") {
        Some((s, r)) if s.eq_ignore_ascii_case("http") => r,
        Some((s, _)) if s.eq_ignore_ascii_case("https") => return Err(BadAddress::Https),
        Some(_) => return Err(BadAddress::NotOne),
        None => t,
    };
    let rest = rest.split(['/', '?', '#']).next().unwrap_or("");
    if rest.is_empty() || rest.contains(char::is_whitespace) || rest.contains('@') {
        return Err(BadAddress::NotOne);
    }
    let port = |p: &str| p.parse::<u16>().ok().filter(|p| *p > 0).ok_or(BadAddress::NotOne);
    if let Some(v6) = rest.strip_prefix('[') {
        let (h, tail) = v6.split_once(']').ok_or(BadAddress::NotOne)?;
        let ip = h.parse::<std::net::Ipv6Addr>().map_err(|_| BadAddress::NotOne)?;
        let p = match tail.strip_prefix(':') {
            Some(p) => port(p)?,
            None if tail.is_empty() => PORT,
            None => return Err(BadAddress::NotOne),
        };
        return Ok(format!("http://[{ip}]:{p}"));
    }
    if let Ok(ip) = rest.parse::<std::net::Ipv6Addr>() {
        return Ok(format!("http://[{ip}]:{PORT}"));
    }
    let host_ok =
        |h: &str| !h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    match rest.rsplit_once(':') {
        Some((h, p)) if host_ok(h) => Ok(format!("http://{h}:{}", port(p)?)),
        None if host_ok(rest) => Ok(format!("http://{rest}:{PORT}")),
        _ => Err(BadAddress::NotOne),
    }
}

/// `parse_base`, for callers that only need to know whether it is an address the app can use.
pub fn normalize_base(typed: &str) -> Option<String> {
    parse_base(typed).ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreError {
    /// No candidate answered, or the connection dropped.
    Unreachable,
    /// The server was reached but its answer did not come in time (a machine it had to ask is slow). What was
    /// asked for may still happen.
    Timeout,
    /// The server answered with an error.
    Server { status: u16, message: String },
    /// The reply was not what Switchboard sends.
    Bad(String),
    /// Nothing was done: the chat still has work running that this would cut off (subagents, background commands,
    /// a reply). Ask, then send again with `when` "idle" (queued until they finish) or "now".
    Busy { message: String, busy: Vec<BusyInfo> },
    /// Nothing was done: the chat would start in a folder Claude was never let into (the server's 409 with need
    /// "trust"). Ask, naming the folder, then send the same request again with `trust: true`. `declined`: the user
    /// once said no to it in Claude's own prompt. `own`: what the settings that the folder brings for the agent have to
    /// do with it: "new", "changed" since the yes, or "unsure" (nobody can tell).
    Trust { message: String, folder_shown: String, declined: bool, own: Option<String> },
    /// Nothing was done: another chat of the same line of switches works in the folder (need "other_chat"). `key` is
    /// that chat.
    OtherChat { message: String, key: String },
}

/// What is still running in one chat (the server's need "busy" answer).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
pub struct BusyInfo {
    #[serde(default)]
    pub subagents: Vec<String>,
    #[serde(default)]
    pub commands: Vec<String>,
    #[serde(default)]
    pub replying: bool,
    #[serde(default)]
    pub pending: Vec<String>,
    #[serde(default)]
    pub summary: String,
    /// On a list of chats (the cleanup card): which one.
    #[serde(default)]
    pub title: Option<String>,
}

impl BusyInfo {
    /// Only a reply in progress: "when it finishes" rather than "when they finish".
    pub fn only_reply(&self) -> bool {
        self.replying && self.subagents.is_empty() && self.commands.is_empty() && self.pending.is_empty()
    }
}

impl std::fmt::Display for CoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CoreError::Unreachable => {
                write!(
                    f,
                    "Can't reach your home computer. Check that it's awake and connected to the network. Then try \
                     again."
                )
            }
            CoreError::Timeout => {
                write!(
                    f,
                    "Switchboard is taking a long time to answer. It may still be working on it, so give it a moment \
                     before trying again."
                )
            }
            CoreError::Server { message, .. } => write!(f, "{message}"),
            CoreError::Bad(m) => write!(f, "{m}"),
            CoreError::Busy { message, .. } => write!(f, "{message}"),
            CoreError::Trust { message, .. } | CoreError::OtherChat { message, .. } => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for CoreError {}

pub type Probe = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// The earliest candidate whose probe says yes. All are asked at once; once a later one says yes, the earlier ones
/// get `grace` more before the best answer so far wins.
pub fn first_preferred(candidates: &[String], grace: Duration, probe: Probe) -> Option<String> {
    if candidates.is_empty() {
        return None;
    }
    let (tx, rx) = mpsc::channel::<(usize, bool)>();
    for (i, c) in candidates.iter().enumerate() {
        let tx = tx.clone();
        let c = c.clone();
        let probe = probe.clone();
        thread::Builder::new()
            .name(format!("sb-probe-{i}"))
            .spawn(move || {
                let ok = probe(&c);
                let _ = tx.send((i, ok));
            })
            .ok()?;
    }
    drop(tx);
    let mut results: Vec<Option<bool>> = vec![None; candidates.len()];
    let mut deadline: Option<Instant> = None;
    loop {
        let got = match deadline {
            Some(d) => {
                let left = d.saturating_duration_since(Instant::now());
                match rx.recv_timeout(left) {
                    Ok(v) => Some(v),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => None,
                }
            }
            None => rx.recv().ok(),
        };
        let Some((i, ok)) = got else {
            // grace is over (or every probe finished): the best answer so far wins
            return results.iter().position(|r| *r == Some(true)).map(|i| candidates[i].clone());
        };
        results[i] = Some(ok);
        for (j, r) in results.iter().enumerate() {
            match r {
                None => break,
                Some(true) => return Some(candidates[j].clone()),
                Some(false) => {}
            }
        }
        if ok && deadline.is_none() {
            deadline = Some(Instant::now() + grace);
        }
    }
}

/// Looks for servers on the local network: their addresses, best first.
pub type Discover = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

/// Finds the server and remembers it for `ttl`. With no candidates it asks `discover`, when it has one.
pub struct Resolver {
    probing: Mutex<(u64, std::sync::Weak<std::sync::OnceLock<Option<String>>>)>,
    candidates: Mutex<Vec<String>>,
    ttl: Duration,
    grace: Duration,
    probe: Probe,
    discover: Option<Discover>,
    /// Off while the desktop app runs its own search on the empty board, where the user picks among the servers.
    discover_on: AtomicBool,
    cached: Mutex<Option<(String, Instant)>>,
    /// Counts changes to the addresses (and forgetting the answer), so a lookup that started before one does not
    /// cache its answer. Lookups of the same addresses may all cache theirs: each one is good.
    generation: AtomicU64,
    /// What each probe found (address, answered), newest last, until `take_outcomes`. Probes still running when the
    /// race is decided add theirs when they finish.
    outcomes: Arc<Mutex<Vec<(String, bool)>>>,
}

/// How many probe outcomes are kept between two looks.
const OUTCOMES_MAX: usize = 64;

impl Resolver {
    pub fn new(candidates: Vec<String>, ttl: Duration, probe: Probe) -> Resolver {
        Resolver {
            probing: Mutex::new((0, std::sync::Weak::new())),
            candidates: Mutex::new(candidates),
            ttl,
            grace: Duration::from_millis(400),
            probe,
            discover: None,
            discover_on: AtomicBool::new(true),
            cached: Mutex::new(None),
            generation: AtomicU64::new(0),
            outcomes: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn with_discovery(mut self, discover: Discover) -> Resolver {
        self.discover = Some(discover);
        self
    }

    /// Whether a lookup with no saved address searches the local network itself.
    pub fn set_discovery(&self, on: bool) {
        if self.discover_on.swap(on, Ordering::SeqCst) != on && self.candidates().is_empty() {
            self.invalidate();
        }
    }

    /// The saved addresses, in order of preference.
    pub fn candidates(&self) -> Vec<String> {
        self.candidates.lock().map(|c| c.clone()).unwrap_or_default()
    }

    /// New saved addresses, or the same ones in a new order. The next call looks again, unless the server in use is
    /// still one of them (a reorder after a connect, or a learned address added, keeps the connection).
    pub fn set_candidates(&self, candidates: Vec<String>) {
        let Ok(mut addresses) = self.candidates.lock() else { return };
        if *addresses == candidates {
            return;
        }
        let Ok(mut cached) = self.cached.lock() else { return };
        if cached.as_ref().is_some_and(|(u, _)| !candidates.contains(u)) {
            *cached = None;
        }
        *addresses = candidates;
        self.generation.fetch_add(1, Ordering::SeqCst);
    }

    /// What the probes found since the last call: (address, answered), oldest first.
    pub fn take_outcomes(&self) -> Vec<(String, bool)> {
        self.outcomes.lock().map(|mut o| std::mem::take(&mut *o)).unwrap_or_default()
    }

    fn fresh(&self) -> Option<String> {
        self.cached.lock().ok()?.as_ref().filter(|(_, at)| at.elapsed() < self.ttl).map(|(url, _)| url.clone())
    }

    pub fn resolve(&self) -> Option<String> {
        // Share only overlapping probes. A later tap can retry immediately,
        // and a new address generation never waits for the previous one.
        for _ in 0..2 {
            let generation = self.generation.load(Ordering::SeqCst);
            if let Some(url) = self.fresh() {
                return Some(url);
            }
            let flight = {
                let mut active = self.probing.lock().ok()?;
                if active.0 == generation
                    && let Some(existing) = active.1.upgrade()
                {
                    existing
                } else {
                    let flight = Arc::new(std::sync::OnceLock::new());
                    *active = (generation, Arc::downgrade(&flight));
                    flight
                }
            };
            let found = flight.get_or_init(|| self.fresh().or_else(|| self.probe_addresses())).clone();
            let mut cached = self.cached.lock().ok()?;
            if self.generation.load(Ordering::SeqCst) != generation {
                continue;
            }
            if let Some(url) = found {
                *cached = Some((url.clone(), Instant::now()));
                return Some(url);
            }
            if let Some((url, at)) = cached.as_ref()
                && at.elapsed() < self.ttl
            {
                return Some(url.clone());
            }
            *cached = None;
            return None;
        }
        self.fresh()
    }

    fn probe_addresses(&self) -> Option<String> {
        let mut candidates = self.candidates();
        if candidates.is_empty()
            && self.discover_on.load(Ordering::SeqCst)
            && let Some(d) = &self.discover
        {
            candidates = d();
        }
        let (probe, seen) = (self.probe.clone(), self.outcomes.clone());
        let noted: Probe = Arc::new(move |c: &str| {
            let ok = probe(c);
            if let Ok(mut s) = seen.lock() {
                s.push((c.to_string(), ok));
                let over = s.len().saturating_sub(OUTCOMES_MAX);
                s.drain(..over);
            }
            ok
        });
        first_preferred(&candidates, self.grace, noted)
    }

    /// The last answer, without probing.
    pub fn current(&self) -> Option<String> {
        self.cached.lock().ok()?.as_ref().map(|(u, _)| u.clone())
    }

    pub fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut c) = self.cached.lock() {
            *c = None;
        }
    }
}

/// POST /api/new
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct NewRequest {
    pub machine: String,
    pub folder: String,
    pub create: bool,
    pub prompt: String,
    /// opus | sonnet | haiku | null (the machine's default)
    pub model: Option<String>,
    /// normal | max | ultracode
    pub mode: String,
    /// v2: low | medium | high | xhigh (None: the machine's default). Sent only when set, so a plain start reads
    /// the same to an older server.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// v2: the options as flags, like [["--chrome"], ["--add-dir", "notes"]].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<Vec<String>>,
    /// v2: "Other flags", as typed.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub other: String,
    /// This chat's own Chrome machine: Auto sends a Chrome session there, and its continuations keep it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chrome_machine: Option<String>,
    /// Library tools to start with: "auto", or the picked list (an older server adds its defaults to a list). Not
    /// sent when None, for older servers.
    #[serde(skip_serializing_if = "Tools::is_none")]
    pub tools: Tools,
    /// The user said yes to Claude working in this folder (after a need "trust"). Sent only when true.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub trust: bool,
    /// The account to run it on (None: the folder's tied account, else the default). Sent only when set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// "codex" for a Codex chat (None: Claude Code). Sent only when set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// A Codex chat's own options, in place of the Claude flags, mode and tools.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codex: Option<CodexOptions>,
    /// The chat's name, given at the start (None: named from its first message). Sent only when set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Computer use for this chat's folder: Some(true) turns it on (the machine must have it). Sent only when set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub computer: Option<bool>,
    /// The chat this one belongs to: it starts as its sub-chat. Sent only when set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<crate::api::ApiChatRef>,
}

/// A Codex chat's start options (server/flags.py parse_codex). Only what is set is sent.
#[derive(Debug, Clone, Default, PartialEq, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CodexOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// low | medium | high | xhigh
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// on-request | never | auto (Codex reviews its own requests)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval: Option<String>,
    /// read-only | workspace-write | danger-full-access
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
    /// No approvals and no sandbox at all.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub bypass: bool,
    /// Live web search.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub search: bool,
    /// A config.toml profile by name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// More folders Codex may write in.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub add_dirs: Vec<String>,
    /// A new git worktree for the chat.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub worktree: bool,
    /// Claude in Chrome's browser tools, the same ones a Claude chat gets.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub chrome: bool,
}

/// The tools a new chat asks for.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Tools {
    /// Say nothing (an older server, and nothing picked).
    #[default]
    None,
    /// The server picks: every skill, and the MCP tools in Auto.
    Auto,
    Pick(Vec<String>),
}

impl Tools {
    pub fn is_none(&self) -> bool {
        matches!(self, Tools::None)
    }
}

impl<'de> serde::Deserialize<'de> for Tools {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
        match value {
            serde_json::Value::Null => Ok(Self::None),
            serde_json::Value::String(s) if s == "auto" => Ok(Self::Auto),
            other => serde_json::from_value(other).map(Self::Pick).map_err(serde::de::Error::custom),
        }
    }
}

impl Serialize for Tools {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Tools::None => s.serialize_none(),
            Tools::Auto => s.serialize_str("auto"),
            Tools::Pick(v) => v.serialize(s),
        }
    }
}

/// POST /api/continue
#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ContinueRequest {
    pub machine: String,
    pub sid: String,
    pub to: String,
    pub folder: String,
    pub create: bool,
    /// "idle" or "now", once the user has answered a need "busy".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// The user said yes to Claude working in the folder (after a need "trust"). Sent only when true.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub trust: bool,
    /// "summary" or "whole". Left out, the server uses its default ("summary").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Only what would move (choices, context fill, uncommitted warning). Nothing starts.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub preview: bool,
    /// Bring uncommitted git changes and untracked files along into a new isolated worktree (#179).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub carry_work: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_ignored: Vec<String>,
    /// Stable client id for an unresolved move so retries after a lost answer never start a second chat.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

#[derive(Serialize)]
struct ActionBody<'a> {
    machine: &'a str,
    verb: &'a str,
    sid: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    close: Option<bool>,
    /// v2 keep: on or off.
    #[serde(skip_serializing_if = "Option::is_none")]
    on: Option<bool>,
    /// v2 link: the older chat.
    #[serde(skip_serializing_if = "Option::is_none")]
    to: Option<ChatRef<'a>>,
    /// v2 unlink on an older chat: the chats that carry on from it go their own way.
    #[serde(skip_serializing_if = "Option::is_none")]
    older: Option<bool>,
    /// v2 rename: the new name.
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
    /// "idle" or "now", once the user has answered a need "busy".
    #[serde(skip_serializing_if = "Option::is_none")]
    when: Option<&'a str>,
    /// resume: a copy of the chat instead (Fork).
    #[serde(skip_serializing_if = "Option::is_none")]
    fork: Option<bool>,
}

#[derive(Serialize)]
struct ChatRef<'a> {
    machine: &'a str,
    sid: &'a str,
}

/// POST /api/route
#[derive(Serialize)]
struct RouteBody<'a> {
    prompt: &'a str,
    folder: &'a str,
    rules: bool,
    /// v2: a Chrome session; Auto prefers this chat's Chrome machine.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    chrome: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    chrome_machine: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    account: Option<&'a str>,
}

pub struct Client {
    resolver: Resolver,
    agent: ureq::Agent,
    /// For uploads and library changes, which the server may take minutes over.
    stream_agent: ureq::Agent,
    /// How long a call waits for its answer: `quick` for what the server knows by itself, `patient` for what it has
    /// to ask a machine for.
    quick: Duration,
    patient: Duration,
    user_agent: String,
}

/// The board's own polls: the server answers these from what it already has.
const QUICK: Duration = Duration::from_secs(20);
/// Longer than the server waits for a machine (40 s by default, 60 s for a setup fix), so its own answer, good or
/// bad, gets here before this side gives up.
const PATIENT: Duration = Duration::from_secs(65);

/// Whether the server answers `path` by itself, without asking a machine.
fn quick_path(path: &str) -> bool {
    let p = path.split('?').next().unwrap_or(path);
    const OWN: [&str; 8] = [
        "/api/sessions",
        "/api/summary",
        "/api/prefs",
        "/api/tabs",
        "/api/app",
        "/api/models",
        "/api/groups",
        "/api/budget",
    ];
    // Login, restart and update can spend 30 seconds verifying Windows tasks.
    OWN.contains(&p) || matches!(p, "/api/server" | "/api/server/logs")
}

/// The most an answer to a GET may be, as it comes and unpacked.
const ANSWER_MAX: u64 = 64 * 1024 * 1024;

/// An answer the server packed with gzip, read to `max` bytes and no further, however small it came.
fn unpack(raw: &[u8], max: u64) -> Result<Vec<u8>, CoreError> {
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(raw)
        .take(max + 1)
        .read_to_end(&mut out)
        .map_err(|_| CoreError::Bad("The server's answer came damaged.".into()))?;
    if out.len() as u64 > max {
        return Err(CoreError::Bad("The server's answer was too big to read.".into()));
    }
    Ok(out)
}

/// The server ends a live stream after ten minutes; past this, a silent one counts as gone.
const STREAM_FOR: Duration = Duration::from_secs(660);
/// The server sends a beat every 15 seconds; a live stream silent for this long is a dead link (a sleep or a network
/// change can leave one open with nothing on the other end), so it is dropped and opened again.
const STREAM_IDLE: Duration = Duration::from_secs(45);

thread_local! {
    /// Set when a POST failed after it may have reached the server, so `with_base` does not send it a second time.
    static MAYBE_SENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a request failed before any of it reached the server: the name did not resolve, nothing answered the
/// connect, or the connect timed out. Only then is a POST safe to send again (a second /api/new starts a second chat).
fn before_send(e: &ureq::Error) -> bool {
    use std::io::ErrorKind as K;
    match e {
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => true,
        ureq::Error::Timeout(t) => matches!(t, ureq::Timeout::Resolve | ureq::Timeout::Connect),
        ureq::Error::Io(e) => {
            matches!(e.kind(), K::ConnectionRefused | K::AddrNotAvailable | K::NetworkUnreachable | K::HostUnreachable)
        }
        _ => false,
    }
}

/// What a request that got no answer says: `Timeout` when the server was reached and then took too long (so the
/// address is fine and nothing is asked twice), `Unreachable` otherwise.
fn failed(e: &ureq::Error) -> CoreError {
    match e {
        ureq::Error::Timeout(t) if !matches!(t, ureq::Timeout::Resolve | ureq::Timeout::Connect) => CoreError::Timeout,
        ureq::Error::Io(e) if e.kind() == std::io::ErrorKind::TimedOut => CoreError::Timeout,
        ureq::Error::BodyExceedsLimit(_) => CoreError::Bad("The server's answer was too big to read.".into()),
        _ => CoreError::Unreachable,
    }
}

/// A POST that failed, noted as maybe done unless it failed before anything was sent.
fn post_failed(e: &ureq::Error) -> CoreError {
    if !before_send(e) {
        MAYBE_SENT.with(|m| m.set(true));
    }
    failed(e)
}

// Once response headers arrived, even a network error while reading the body is too late to retry.
fn reply_failed(e: &ureq::Error) -> CoreError {
    MAYBE_SENT.with(|m| m.set(true));
    failed(e)
}

fn agent(timeout: Duration, user_agent: &str) -> ureq::Agent {
    let cfg = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .timeout_connect(Some(timeout.min(Duration::from_secs(6))))
        .http_status_as_error(false)
        .user_agent(user_agent)
        .build();
    ureq::Agent::new_with_config(cfg)
}

/// Counts only a real Switchboard reply, so some other device at a saved address on another network is skipped.
pub fn http_probe(user_agent: String) -> Probe {
    Arc::new(move |base: &str| {
        let a = agent(probe_timeout(base), &user_agent);
        match a.get(&format!("{base}/api/summary")).header("X-Switchboard", "1").call() {
            Ok(mut r) if r.status().as_u16() == 200 => {
                r.body_mut().read_json::<ApiSummary>().map(|s| s.looks_real()).unwrap_or(false)
            }
            _ => false,
        }
    })
}

/// The summary of the server at `base`, when a real Switchboard server answers there.
pub fn summary_at(base: &str, user_agent: &str) -> Option<ApiSummary> {
    let a = agent(probe_timeout(base), user_agent);
    read_summary(a, base)
}

/// A replacement port must answer itself. A proxy or redirect could lead to another home.
pub fn installed_summary(port: u16) -> Option<ApiSummary> {
    let base = format!("http://localhost:{port}");
    let cfg =
        ureq::Agent::config_builder().proxy(None).max_redirects(0).timeout_global(Some(probe_timeout(&base))).build();
    read_summary(ureq::Agent::new_with_config(cfg), &base)
}

fn read_summary(a: ureq::Agent, base: &str) -> Option<ApiSummary> {
    let mut r = a.get(&format!("{base}/api/summary")).header("X-Switchboard", "1").call().ok()?;
    if r.status().as_u16() != 200 {
        return None;
    }
    r.body_mut().read_json::<ApiSummary>().ok().filter(|s| s.looks_real())
}

impl Client {
    /// `candidates` in order of preference. Empty: look on the local network, then on this computer itself (a
    /// server does not hear its own question on some systems).
    pub fn new(candidates: Vec<String>, user_agent: &str) -> Client {
        let discover: Discover = Arc::new(|| {
            let mut found = crate::discover::browse(BROWSE_FOR);
            let own = crate::ports::here()[0];
            found.push(format!("http://127.0.0.1:{own}"));
            if own != PORT {
                found.push(format!("http://127.0.0.1:{PORT}")); // (a computer that joined another home since)
            }
            found
        });
        let resolver = Resolver::new(candidates, Duration::from_secs(60), http_probe(user_agent.to_string()))
            .with_discovery(discover);
        Client::with_resolver(resolver, user_agent)
    }

    /// Reuse the HTTP pools without sharing the board's mutable address list.
    pub(crate) fn for_page(&self) -> Self {
        let resolver = Resolver::new(self.resolver.candidates(), self.resolver.ttl, self.resolver.probe.clone());
        if let Some(base) = self.base().filter(|b| resolver.candidates().contains(b)) {
            *resolver.cached.lock().unwrap_or_else(|e| e.into_inner()) = Some((base, Instant::now()));
        }
        Self {
            resolver,
            agent: self.agent.clone(),
            stream_agent: self.stream_agent.clone(),
            quick: self.quick,
            patient: self.patient,
            user_agent: self.user_agent.clone(),
        }
    }

    pub fn with_resolver(resolver: Resolver, user_agent: &str) -> Client {
        Client {
            resolver,
            agent: agent(QUICK, user_agent),
            stream_agent: agent(STREAM_FOR, user_agent),
            quick: QUICK,
            patient: PATIENT,
            user_agent: user_agent.to_string(),
        }
    }

    /// How long a call to `path` waits for its answer.
    fn patience(&self, path: &str) -> Duration {
        if quick_path(path) { self.quick } else { self.patient }
    }

    /// The server in use, if one was found.
    pub fn base(&self) -> Option<String> {
        self.resolver.current()
    }

    pub fn resolver(&self) -> &Resolver {
        &self.resolver
    }

    /// Runs `f` against the resolved server; on a dropped connection it looks for the server again once. A POST that
    /// may have reached the server is not sent again, so a timeout never runs an action twice. An answer that was
    /// only slow (`Timeout`) is not asked for again either, and the server stays the one in use.
    fn with_base<T>(&self, f: impl Fn(&str) -> Result<T, CoreError>) -> Result<T, CoreError> {
        let base = self.resolver.resolve().ok_or(CoreError::Unreachable)?;
        MAYBE_SENT.with(|m| m.set(false));
        match f(&base) {
            Err(CoreError::Unreachable) => {
                self.resolver.invalidate();
                if MAYBE_SENT.with(|m| m.replace(false)) {
                    return Err(CoreError::Unreachable);
                }
                let again = self.resolver.resolve().ok_or(CoreError::Unreachable)?;
                f(&again)
            }
            other => other,
        }
    }

    fn get_bytes(&self, base: &str, path: &str) -> Result<Vec<u8>, CoreError> {
        self.read_bytes(base, path, self.patience(path))
    }

    fn read_bytes(&self, base: &str, path: &str, wait: Duration) -> Result<Vec<u8>, CoreError> {
        let mut r = self
            .agent
            .get(&format!("{base}{path}"))
            .config()
            .timeout_global(Some(wait))
            .build()
            .header("X-Switchboard", "1")
            .header("Accept-Encoding", "gzip")
            .call()
            .map_err(|e| failed(&e))?;
        let status = r.status().as_u16();
        let packed = r.headers().get("Content-Encoding").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"gzip"));
        let mut body = r.body_mut().with_config().limit(ANSWER_MAX).read_to_vec().map_err(|e| failed(&e))?;
        if packed {
            body = unpack(&body, ANSWER_MAX)?;
        }
        check(status, &body)?;
        Ok(body)
    }

    /// A POST with the same headers as every other, returning the status and body unchecked, so the caller can
    /// read fields `check` drops (like /api/term's `need`).
    fn post_raw<B: Serialize>(&self, base: &str, path: &str, body: &B) -> Result<(u16, Vec<u8>), CoreError> {
        self.post_raw_as(base, path, body, None)
    }

    /// `post_raw`, with the request's own id when it has one: the server gives a repeat its first answer.
    fn post_raw_as<B: Serialize>(
        &self,
        base: &str,
        path: &str,
        body: &B,
        id: Option<&str>,
    ) -> Result<(u16, Vec<u8>), CoreError> {
        let mut r = self
            .agent
            .post(&format!("{base}{path}"))
            .config()
            .timeout_global(Some(self.patience(path)))
            .build()
            .header("X-Switchboard", "1")
            .header("Content-Type", "application/json");
        if let Some(id) = id {
            r = r.header("X-Request-Id", id);
        }
        let mut r = r.send_json(body).map_err(|e| post_failed(&e))?;
        let status = r.status().as_u16();
        let out = r.body_mut().read_to_vec().map_err(|e| reply_failed(&e))?;
        Ok((status, out))
    }

    fn post_json<B: Serialize>(&self, base: &str, path: &str, body: &B) -> Result<Vec<u8>, CoreError> {
        let (status, out) = self.post_raw(base, path, body)?;
        check(status, &out)?;
        Ok(out)
    }

    /// POST /api/term. Returns the status, the body and the server that answered (the hub shares its host).
    pub fn term(&self, req: &crate::term::TermRequest) -> Result<(u16, Vec<u8>, String), CoreError> {
        self.with_base(|base| {
            let (status, body) = self.post_raw(base, "/api/term", req)?;
            Ok((status, body, base.to_string()))
        })
    }

    /// GET /api/sessions. Returns the parsed reply, the raw bytes (for the cache) and the server it came from.
    pub fn sessions(&self) -> Result<(ApiSessions, Vec<u8>, String), CoreError> {
        self.sessions_at("/api/sessions")
    }

    pub(crate) fn sessions_at(&self, path: &str) -> Result<(ApiSessions, Vec<u8>, String), CoreError> {
        // Only an ordinary board GET can take this shortcut. A cached route
        // may have stopped answering while another address is still good.
        let cached = self.resolver.fresh().filter(|_| self.resolver.candidates().len() > 1);
        let read = |base: &str, wait| {
            let raw = self.read_bytes(base, path, wait)?;
            let parsed: ApiSessions =
                serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))?;
            Ok((parsed, raw, base.to_string()))
        };
        if let Some(base) = cached.filter(|_| matches!(path, "/api/sessions" | "/api/sessions?changes=1")) {
            match read(&base, self.quick.min(Duration::from_millis(1200))) {
                Err(CoreError::Timeout | CoreError::Unreachable) => self.resolver.invalidate(),
                result => return result,
            }
            let next = self.resolver.resolve().ok_or(CoreError::Unreachable)?;
            return read(&next, self.patience(path));
        }
        self.with_base(|base| read(base, self.patience(path)))
    }

    pub fn summary(&self) -> Result<ApiSummary, CoreError> {
        self.with_base(|base| {
            let raw = self.get_bytes(base, "/api/summary")?;
            serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    /// One level of a machine's folder tree (`parent` = Some("") for the top), or the flat list with recents (None).
    pub fn folders(&self, machine: &str, parent: Option<&str>) -> Result<ApiFolders, CoreError> {
        let path = match parent {
            Some(p) => format!("/api/folders/{}?parent={}", enc(machine), enc(p)),
            None => format!("/api/folders/{}", enc(machine)),
        };
        self.with_base(|base| {
            let raw = self.get_bytes(base, &path)?;
            serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    pub fn job(&self, id: &str) -> Result<ApiJob, CoreError> {
        let path = format!("/api/job/server/{}", enc(id));
        self.with_base(|base| {
            let raw = self.get_bytes(base, &path)?;
            serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    /// POST /api/job/cancel: a job still waiting for its chat's work to end stops there, and nothing changes.
    pub fn cancel_job(&self, id: &str) -> Result<(), CoreError> {
        let body = serde_json::json!({ "job": id });
        self.with_base(|base| self.post_json(base, "/api/job/cancel", &body).map(|_| ()))
    }

    /// POST /api/setup_fix: the machine's agent repairs one setup problem.
    pub fn setup_fix(&self, machine: &str, fix: &str) -> Result<(), CoreError> {
        let body = serde_json::json!({ "machine": machine, "fix": fix });
        self.with_base(|base| self.post_json(base, "/api/setup_fix", &body).map(|_| ()))
    }

    /// POST /api/action. `verb` is one of resume, fresh, handoff, stop, dismiss, pass.
    pub fn action(
        &self,
        machine: &str,
        verb: &str,
        sid: &str,
        close: Option<bool>,
        when: Option<&str>,
    ) -> Result<ApiPostReply, CoreError> {
        let body =
            ActionBody { machine, verb, sid, close, on: None, to: None, older: None, name: None, when, fork: None };
        self.with_base(|base| parse_reply(&self.post_json(base, "/api/action", &body)?))
    }

    pub(crate) fn wake_legacy(
        &self,
        machine: &str,
        sid: &str,
        verb: &str,
        id: &str,
    ) -> Result<ApiPostReply, CoreError> {
        let body = serde_json::json!({"machine": machine, "sid": sid, "verb": verb});
        self.with_base(|base| {
            let (status, out) = self.post_raw_as(base, "/api/action", &body, Some(id))?;
            check(status, &out)?;
            parse_reply(&out)
        })
    }

    /// Fork: a copy of the chat with the same history (POST /api/action verb resume, fork true).
    pub fn fork(&self, machine: &str, sid: &str, when: Option<&str>) -> Result<ApiPostReply, CoreError> {
        let body = ActionBody {
            machine,
            verb: "resume",
            sid,
            close: None,
            on: None,
            to: None,
            older: None,
            name: None,
            when,
            fork: Some(true),
        };
        self.with_base(|base| parse_reply(&self.post_json(base, "/api/action", &body)?))
    }

    /// v2: Keep running on or off. Returns what the server stored.
    pub fn keep(&self, machine: &str, sid: &str, on: bool) -> Result<bool, CoreError> {
        let body = ActionBody {
            machine,
            verb: "keep",
            sid,
            close: None,
            on: Some(on),
            to: None,
            older: None,
            name: None,
            when: None,
            fork: None,
        };
        self.with_base(|base| {
            let raw = self.post_json(base, "/api/action", &body)?;
            saved_flag(&raw, |r| r.keep)
        })
    }

    /// A task a chat sent becomes one of the person's own chats (`on` false: a sent task again).
    pub fn adopt(&self, machine: &str, sid: &str, on: bool) -> Result<(), CoreError> {
        let body = ActionBody {
            machine,
            verb: "adopt",
            sid,
            close: None,
            on: Some(on),
            to: None,
            older: None,
            name: None,
            when: None,
            fork: None,
        };
        self.with_base(|base| self.post_json(base, "/api/action", &body).map(|_| ()))
    }

    /// Star on or off (`on` None toggles). Returns what the server stored.
    pub fn star(&self, machine: &str, sid: &str, on: Option<bool>) -> Result<bool, CoreError> {
        let body = ActionBody {
            machine,
            verb: "star",
            sid,
            close: None,
            on,
            to: None,
            older: None,
            name: None,
            when: None,
            fork: None,
        };
        self.with_base(|base| {
            let raw = self.post_json(base, "/api/action", &body)?;
            saved_flag(&raw, |r| r.star)
        })
    }

    /// v2: "This continues...": links (machine, sid) to the older chat (to_machine, to_sid). Returns the thread.
    pub fn link(&self, machine: &str, sid: &str, to_machine: &str, to_sid: &str) -> Result<ApiThread, CoreError> {
        let body = ActionBody {
            machine,
            verb: "link",
            sid,
            close: None,
            on: None,
            to: Some(ChatRef { machine: to_machine, sid: to_sid }),
            older: None,
            name: None,
            when: None,
            fork: None,
        };
        self.with_base(|base| {
            Ok(serde_json::from_slice(&self.post_json(base, "/api/action", &body)?).unwrap_or_default())
        })
    }

    /// v2: "Not the same topic". `older`: on a replaced (older) chat, the chats that carry on from it split off.
    pub fn unlink(&self, machine: &str, sid: &str, older: bool) -> Result<ApiThread, CoreError> {
        let body = ActionBody {
            machine,
            verb: "unlink",
            sid,
            close: None,
            on: None,
            to: None,
            older: older.then_some(true),
            name: None,
            when: None,
            fork: None,
        };
        self.with_base(|base| {
            Ok(serde_json::from_slice(&self.post_json(base, "/api/action", &body)?).unwrap_or_default())
        })
    }

    /// v2: GET /api/thread/<machine>/<sid>
    pub fn thread(&self, machine: &str, sid: &str) -> Result<ApiThread, CoreError> {
        let path = format!("/api/thread/{}/{}", enc(machine), enc(sid));
        self.with_base(|base| {
            let raw = self.get_bytes(base, &path)?;
            serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    /// v2: GET /api/chats?q=&exclude=<machine>/<sid>
    pub fn chats(&self, q: &str, exclude: Option<(&str, &str)>) -> Result<ApiChats, CoreError> {
        let mut path = format!("/api/chats?q={}", enc(q));
        if let Some((m, sid)) = exclude {
            path.push_str(&format!("&exclude={}", enc(&format!("{m}/{sid}"))));
        }
        self.with_base(|base| {
            let raw = self.get_bytes(base, &path)?;
            serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    /// v2: POST /api/route. `rules`: the instant rule-based pick only (the New session preview).
    pub fn route(
        &self,
        prompt: &str,
        folder: &str,
        rules: bool,
        chrome: bool,
        chrome_machine: Option<&str>,
    ) -> Result<ApiRoute, CoreError> {
        self.route_for(prompt, folder, rules, chrome, chrome_machine, None, None)
    }

    /// POST /api/route for a specific agent/account.
    #[allow(clippy::too_many_arguments)]
    pub fn route_for(
        &self,
        prompt: &str,
        folder: &str,
        rules: bool,
        chrome: bool,
        chrome_machine: Option<&str>,
        agent: Option<&str>,
        account: Option<&str>,
    ) -> Result<ApiRoute, CoreError> {
        let body = RouteBody { prompt, folder, rules, chrome, chrome_machine, agent, account };
        self.with_base(|base| {
            let raw = self.post_json(base, "/api/route", &body)?;
            serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    /// GET /api/shared_files (#222)
    pub fn shared_files(&self) -> Result<crate::shared_files::ApiSharedFiles, CoreError> {
        self.get_json("/api/shared_files")
    }

    /// POST /api/shared_files/mode (#222)
    pub fn shared_file_mode(&self, id: &str, mode: &str, source: Option<&str>) -> Result<(), CoreError> {
        let mut body = serde_json::json!({"id": id, "mode": mode});
        if let Some(s) = source {
            body["source"] = s.into();
        }
        self.with_base(|base| self.post_json(base, "/api/shared_files/mode", &body).map(|_| ()))
    }

    /// POST /api/shared_files/diff (#222)
    pub fn shared_file_diff(&self, id: &str, source: &str) -> Result<crate::shared_files::ApiSharedDiff, CoreError> {
        self.shared_diff_for(id, source, None)
    }

    pub fn shared_diff_for(
        &self,
        id: &str,
        source: &str,
        target: Option<&str>,
    ) -> Result<crate::shared_files::ApiSharedDiff, CoreError> {
        let mut body = serde_json::json!({"id": id, "source": source});
        if let Some(target) = target {
            body["targets"] = serde_json::json!([target]);
        }
        self.with_base(|base| {
            let raw = self.post_json(base, "/api/shared_files/diff", &body)?;
            serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    /// POST /api/shared_files/apply (#222)
    pub fn shared_file_apply(
        &self,
        id: &str,
        source: &str,
        source_sha256: &str,
        expected: &std::collections::HashMap<String, Option<String>>,
    ) -> Result<crate::shared_files::ApiSharedApply, CoreError> {
        let body = serde_json::json!({"id": id, "source": source, "source_sha256": source_sha256,
                                      "targets": expected.keys().collect::<Vec<_>>(), "expected": expected});
        self.with_base(|base| {
            let raw = self.post_json(base, "/api/shared_files/apply", &body)?;
            serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    /// POST /api/shared_files/undo (#222)
    pub fn shared_file_undo(&self, id: &str, batch: &str) -> Result<crate::shared_files::ApiSharedUndo, CoreError> {
        let body = serde_json::json!({"id": id, "batch_id": batch});
        self.with_base(|base| {
            let raw = self.post_json(base, "/api/shared_files/undo", &body)?;
            serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    pub fn review_note(&self, body: &serde_json::Value) -> Result<(), CoreError> {
        self.with_base(|base| self.post_json(base, "/api/shared_files/note", body).map(|_| ()))
    }

    /// GET /api/project_notes (#223)
    pub fn project_notes(&self, machine: &str, sid: &str) -> Result<crate::project_notes::ApiProjectNotes, CoreError> {
        self.get_json(&format!(
            "/api/project_notes?machine={}&sid={}&compare=1&include_local=1",
            enc(machine),
            enc(sid)
        ))
    }

    fn get_json<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, CoreError> {
        self.with_base(|base| {
            let raw = self.get_bytes(base, path)?;
            serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    /// POST /api/wake: what a sleeping chat offers, or with `how` its start. The server's 404 is an older one.
    pub fn wake(&self, machine: &str, sid: &str, how: Option<&str>) -> Result<crate::asleep::ApiWake, CoreError> {
        self.wake_as(machine, sid, how, None)
    }

    pub(crate) fn wake_as(
        &self,
        machine: &str,
        sid: &str,
        how: Option<&str>,
        id: Option<&str>,
    ) -> Result<crate::asleep::ApiWake, CoreError> {
        let mut body = serde_json::json!({"machine": machine, "sid": sid});
        if let Some(how) = how {
            body["how"] = how.into();
        }
        self.with_base(|base| {
            let (status, out) = self.post_raw_as(base, "/api/wake", &body, id)?;
            check(status, &out)?;
            serde_json::from_slice(&out).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    /// POST /api/tabs: the chats a desktop app has open in tabs.
    pub fn tabs(&self, body: &serde_json::Value) -> Result<serde_json::Value, CoreError> {
        self.with_base(|base| Ok(serde_json::from_slice(&self.post_json(base, "/api/tabs", body)?).unwrap_or_default()))
    }

    /// v2: POST /api/upload?machine=&name= with the file as the body. `sent` counts the bytes as they go out, for a
    /// progress bar.
    pub fn upload(
        &self,
        machine: &str,
        name: &str,
        data: &[u8],
        sent: &std::sync::atomic::AtomicU64,
    ) -> Result<crate::api::ApiUpload, CoreError> {
        self.upload_once(machine, name, data, sent, &crate::talk::new_id())
    }

    pub fn upload_once(
        &self,
        machine: &str,
        name: &str,
        data: &[u8],
        sent: &std::sync::atomic::AtomicU64,
        id: &str,
    ) -> Result<crate::api::ApiUpload, CoreError> {
        use std::sync::atomic::Ordering;
        self.with_base(|base| {
            sent.store(0, Ordering::Relaxed);
            let check_url = format!("{base}/api/file-check?machine={}&size={}", enc(machine), data.len());
            let mut preflight =
                self.stream_agent.get(&check_url).header("X-Switchboard", "1").call().map_err(|e| post_failed(&e))?;
            let status = preflight.status().as_u16();
            let reply = preflight.body_mut().read_to_vec().map_err(|e| post_failed(&e))?;
            if status != 404 {
                check(status, &reply)?;
            }
            let mut reader = Counted { inner: data, sent };
            let url = format!("{base}/api/upload?machine={}&name={}", enc(machine), enc(name));
            // The long-lived agent: the server passes a big file to its machine in chunks before it answers.
            let mut r = self
                .stream_agent
                .post(&url)
                .header("X-Switchboard", "1")
                .header("X-Request-Id", id)
                .header("Content-Type", "application/octet-stream")
                .header("Content-Length", &data.len().to_string())
                .send(ureq::SendBody::from_reader(&mut reader))
                .map_err(|e| post_failed(&e))?;
            let status = r.status().as_u16();
            let out = r.body_mut().read_to_vec().map_err(|e| reply_failed(&e))?;
            check(status, &out)?;
            let u: crate::api::ApiUpload =
                serde_json::from_slice(&out).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))?;
            if u.path.is_empty() {
                return Err(CoreError::Bad(
                    "The computer didn't return the file's location. Check for the file before uploading it again."
                        .into(),
                ));
            }
            Ok(u)
        })
    }

    /// v2: GET /api/app (the newest build on the download page)
    pub fn app_latest(&self) -> Result<crate::update::ApiApp, CoreError> {
        self.get_json("/api/app")
    }

    /// Settings > Server: GET /api/server. A server from before 0.8.11 answers 404.
    pub fn server_info(&self) -> Result<crate::api::ApiServer, CoreError> {
        self.get_json("/api/server")
    }

    /// GET /api/server/logs?part=server|hub|downloads&lines=N
    pub fn server_logs(&self, part: &str, lines: u32) -> Result<String, CoreError> {
        self.get_json::<crate::api::ApiServerLogs>(&format!("/api/server/logs?part={}&lines={lines}", enc(part)))
            .map(|l| l.text)
    }

    pub fn server_login(&self, on: bool) -> Result<(), CoreError> {
        self.with_base(|base| self.post_json(base, "/api/server/login", &serde_json::json!({"on":on})).map(|_| ()))
    }

    /// POST /api/server/restart: the server, the hub and the downloads stop and start again.
    pub fn server_restart(&self) -> Result<(), CoreError> {
        self.with_base(|base| self.post_json(base, "/api/server/restart", &serde_json::json!({})).map(|_| ()))
    }

    /// POST /api/server/update {version, sha256}: the server installs that release's kit (its SHA-256 from the
    /// signed list, see update::server_offer) and restarts.
    pub fn server_update(&self, version: &str, sha256: &str) -> Result<(), CoreError> {
        let body = serde_json::json!({"version": version, "sha256": sha256});
        self.with_base(|base| self.post_json(base, "/api/server/update", &body).map(|_| ()))
    }

    /// v2: GET /api/machines
    pub fn machines(&self) -> Result<crate::api::ApiMachines, CoreError> {
        self.get_json("/api/machines")
    }

    /// v2: POST /api/machines {op: rename|root|order|remove|add, ...}; answers with the list as it is now.
    pub fn machines_edit(&self, body: &serde_json::Value) -> Result<crate::api::ApiMachines, CoreError> {
        self.with_base(|base| self.machines_edit_at(base, body))
    }

    pub fn machines_edit_at(&self, base: &str, body: &serde_json::Value) -> Result<crate::api::ApiMachines, CoreError> {
        let raw = self.post_json(base, "/api/machines", body)?;
        serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
    }

    /// v2, Settings: GET /api/machines/<name>/folders?path= (the folders under its home folder)
    pub fn machine_folders(&self, name: &str, path: &str) -> Result<crate::api::ApiRootDirs, CoreError> {
        self.get_json(&format!("/api/machines/{}/folders?path={}", enc(name), enc(path)))
    }

    /// v2, Settings: GET /api/machines/<name>/mcp
    pub fn machine_mcp(&self, name: &str) -> Result<crate::api::ApiMcp, CoreError> {
        self.get_json(&format!("/api/machines/{}/mcp", enc(name)))
    }

    /// v2, Settings: GET /api/machines/<name>/caps
    pub fn machine_caps(&self, name: &str) -> Result<crate::api::ApiCapsView, CoreError> {
        self.get_json(&format!("/api/machines/{}/caps", enc(name)))
    }

    /// v2: GET /api/flags?machine=&sid=
    pub fn flags_view(&self, machine: &str, sid: &str) -> Result<crate::api::ApiFlagsView, CoreError> {
        self.get_json(&format!("/api/flags?machine={}&sid={}", enc(machine), enc(sid)))
    }

    /// v2: POST /api/flags {machine, sid, want}
    pub fn flags_plan(
        &self,
        machine: &str,
        sid: &str,
        want: &serde_json::Value,
    ) -> Result<crate::api::ApiFlagsPlan, CoreError> {
        let body = serde_json::json!({"machine": machine, "sid": sid, "want": want});
        self.with_base(|base| {
            let raw = self.post_json(base, "/api/flags", &body)?;
            serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    /// v2: POST /api/relaunch. A need "terminal" comes back as the reply (its command), a need "busy" as CoreError::Busy.
    pub fn relaunch(&self, body: &serde_json::Value) -> Result<crate::api::ApiRelaunch, CoreError> {
        self.relaunch_at("/api/relaunch", body)
    }

    /// The same, at another path: POST /api/action with verb relaunch takes only what changes.
    pub fn relaunch_at(&self, path: &str, body: &serde_json::Value) -> Result<crate::api::ApiRelaunch, CoreError> {
        self.with_base(|base| {
            let mut payload = body.clone();
            let id = payload.as_object_mut().and_then(|o| o.remove("_request_id"));
            let (status, raw) = self.post_raw_as(base, path, &payload, id.as_ref().and_then(|v| v.as_str()))?;
            let r: crate::api::ApiRelaunch = serde_json::from_slice(&raw).unwrap_or_default();
            if r.need.as_deref() == Some("terminal") {
                return Ok(r);
            }
            check(status, &raw)?;
            Ok(r)
        })
    }

    /// v2: GET /api/prefs
    pub fn prefs(&self) -> Result<ApiPrefs, CoreError> {
        self.get_json("/api/prefs")
    }

    /// GET /api/setup/options from the server the app is on.
    pub fn options(&self) -> Result<crate::api::ApiSetupOptions, CoreError> {
        self.get_json("/api/setup/options")
    }

    /// The one-time question about the optional settings: keep them on, or turn them off. The first answer counts.
    pub fn answer_options(&self, keep: bool) -> Result<(), CoreError> {
        let body = serde_json::json!({"answer": if keep { "keep" } else { "off" }});
        self.with_base(|base| self.post_json(base, "/api/setup/options/answer", &body).map(|_| ()))
    }

    /// The note about new optional settings was read.
    pub fn seen_options(&self) -> Result<(), CoreError> {
        self.with_base(|base| self.post_json(base, "/api/setup/options", &serde_json::json!({})).map(|_| ()))
    }

    /// GET /api/setup/options from the server at `base` and no other: setup asks the one it just installed.
    pub fn setup_options(&self, base: &str) -> Result<crate::api::ApiSetupOptions, CoreError> {
        let raw = self.get_bytes(base, "/api/setup/options")?;
        serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
    }

    /// POST /api/setup/options {"<key>": true|false, ...} to the server at `base`: all of them are saved, or none.
    pub fn save_setup_options(
        &self,
        base: &str,
        body: &serde_json::Value,
    ) -> Result<crate::api::ApiSetupOptions, CoreError> {
        let raw = self.post_json(base, "/api/setup/options", body)?;
        serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
    }

    /// GET /api/models: the models the machines' Claude Code takes (an older server answers 404).
    pub fn models(&self) -> Result<crate::api::ApiModels, CoreError> {
        self.get_json::<crate::api::ApiModels>("/api/models")
    }

    /// GET /api/models?account=<id>: an account's own list (a Codex account's, as its Codex lists them).
    pub fn models_of(&self, account: &str) -> Result<crate::api::ApiModels, CoreError> {
        self.get_json::<crate::api::ApiModels>(&format!("/api/models?account={}", enc(account)))
    }

    pub fn models_of_on(&self, account: &str, machine: &str) -> Result<crate::api::ApiModels, CoreError> {
        self.get_json::<crate::api::ApiModels>(&format!(
            "/api/models?account={}&machine={}",
            enc(account),
            enc(machine)
        ))
    }

    /// Models reported by one computer. Older servers may return a fleet-wide list.
    pub fn models_for(&self, agent: &str, machine: &str) -> Result<crate::api::ApiModels, CoreError> {
        self.get_json::<crate::api::ApiModels>(&format!("/api/models?agent={}&machine={}", enc(agent), enc(machine)))
    }

    /// v2: POST /api/prefs with only the fields that change (chrome_machine, presets, last).
    /// POST /api/chrome: one chat's own Chrome machine, or None to clear it.
    pub fn set_chrome(&self, machine: &str, sid: &str, chrome_machine: Option<&str>) -> Result<(), CoreError> {
        let body = serde_json::json!({ "machine": machine, "sid": sid, "chrome_machine": chrome_machine });
        self.with_base(|base| self.post_json(base, "/api/chrome", &body).map(|_| ()))
    }

    // Never retry a control on another home after a lost reply.
    pub fn master_job(
        &self,
        home: &str,
        id: &str,
        op: &str,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value, CoreError> {
        if self.base().as_deref() == Some(home) && id.is_empty() && matches!(op, "estimate" | "create") {
            let path = if op == "estimate" { "/api/master/estimate" } else { "/api/master" };
            let bytes = self.post_json(home, path, body)?;
            let mut reply: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|_| CoreError::Bad("Could not read the job.".into()))?;
            if reply["ok"] == true {
                if op == "estimate" && reply["preview"] == true {
                    if reply["plan_version"].as_u64().unwrap_or(0) < 2 {
                        return Err(CoreError::Bad("Update the home computer before starting a job.".into()));
                    }
                    return Ok(reply);
                }
                if op == "create" && reply["job"]["id"].as_str().is_some_and(crate::master::valid) {
                    return Ok(reply["job"].take());
                }
            }
            return Err(CoreError::Bad("Could not confirm the job.".into()));
        }
        if self.base().as_deref() != Some(home)
            || !crate::master::valid(id)
            || !matches!(op, "" | "pause" | "resume" | "stop" | "limits" | "checks" | "replace_master")
        {
            return Err(CoreError::Bad("Reopen the job from the board.".into()));
        }
        let path = format!("/api/master/{id}");
        let bytes = if op.is_empty() {
            self.get_bytes(home, &path)?
        } else {
            self.post_json(home, &format!("{path}/{op}"), body)?
        };
        let mut reply: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| CoreError::Bad("Could not read the job.".into()))?;
        if reply["ok"] != true || reply["job"]["id"] != id {
            return Err(CoreError::Bad("Could not confirm the job.".into()));
        }
        Ok(reply["job"].take())
    }

    /// POST /api/budget with {op: set|lift|unlift, ...}: the budget after the change.
    pub fn budget_op(&self, body: &serde_json::Value) -> Result<crate::api::ApiBudget, CoreError> {
        self.with_base(|base| {
            serde_json::from_slice(&self.post_json(base, "/api/budget", body)?)
                .map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    pub fn sent_work(&self) -> Result<crate::later::DispatchList, CoreError> {
        self.get_json("/api/dispatch")
    }

    pub fn stop_sent_work(&self, id: &str) -> Result<crate::later::Dispatch, CoreError> {
        if !id.strip_prefix("d-").is_some_and(|s| s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit())) {
            return Err(CoreError::Bad("Unknown task.".into()));
        }
        self.with_base(|base| {
            let bytes = self.post_json(base, &format!("/api/dispatch/{id}/stop"), &serde_json::json!({}))?;
            serde_json::from_slice(&bytes).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    /// GET /api/later/<id>.
    pub fn later_item(&self, id: &str) -> Result<crate::later::Item, CoreError> {
        self.get_json::<crate::later::ApiItem>(&format!("/api/later/{id}")).map(|r| r.item)
    }

    /// POST /api/later with {op, ...}: the list after the change.
    pub fn later_op(&self, body: &serde_json::Value) -> Result<Vec<crate::later::Item>, CoreError> {
        self.later_receipt(body, None)
    }

    pub(crate) fn later_receipt(
        &self,
        body: &serde_json::Value,
        id: Option<&str>,
    ) -> Result<Vec<crate::later::Item>, CoreError> {
        self.with_base(|base| {
            let (status, out) = self.post_raw_as(base, "/api/later", body, id)?;
            check(status, &out)?;
            list_receipt::<crate::later::ApiDone>(&out, "items").map(|d| d.items)
        })
    }

    pub fn schedules_op(&self, body: &serde_json::Value) -> Result<Vec<crate::later::Schedule>, CoreError> {
        self.schedules_receipt(body, &crate::talk::new_id()).map(|r| r.schedules)
    }

    pub(crate) fn schedules_receipt(
        &self,
        body: &serde_json::Value,
        id: &str,
    ) -> Result<crate::later::ApiSchedules, CoreError> {
        self.with_base(|base| {
            let (status, out) = self.post_raw_as(base, "/api/schedules", body, Some(id))?;
            check(status, &out)?;
            list_receipt(&out, "schedules")
        })
    }

    /// POST /api/activity with {op, ...}: synced read/unread/clear/keep updates.
    pub fn activity_op(&self, body: &serde_json::Value) -> Result<crate::activity::ActivityFeed, CoreError> {
        self.with_base(|base| {
            serde_json::from_slice::<crate::activity::ActivityFeed>(&self.post_json(base, "/api/activity", body)?)
                .map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    pub fn schedule_item(&self, id: &str) -> Result<crate::later::Schedule, CoreError> {
        self.get_json::<crate::later::ApiScheduleItem>(&format!("/api/schedules/{id}")).map(|r| r.schedule)
    }

    /// POST /api/groups with {op, ...} (groups.rs builds it).
    pub fn groups(&self, body: &serde_json::Value) -> Result<ApiGroupsReply, CoreError> {
        self.with_base(|base| {
            serde_json::from_slice(&self.post_json(base, "/api/groups", body)?)
                .map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    pub fn set_prefs(&self, body: &serde_json::Value) -> Result<(), CoreError> {
        let res = self.with_base(|base| self.post_json(base, "/api/prefs", body).map(|_| ()));
        match res {
            Ok(()) => Ok(()),
            Err(err @ (CoreError::Unreachable | CoreError::Timeout)) => {
                // #621: if the reply was lost after the server saved, re-read /api/prefs and accept what is saved.
                if let Ok(live) = self.get_json::<serde_json::Value>("/api/prefs")
                    && prefs_saved(&live, body)
                {
                    return Ok(());
                }
                Err(err)
            }
            Err(err) => Err(err),
        }
    }

    /// v2: GET /api/browse?<query>, the query already encoded.
    pub fn browse(&self, query: &str) -> Result<ApiBrowse, CoreError> {
        self.get_json(&format!("/api/browse?{query}"))
    }

    /// v2: GET /api/files/<machine>?folder=..[&name=..], the Claude folder one level at a time, or one file.
    pub fn files(&self, machine: &str, folder: &str, name: Option<&str>) -> Result<ApiFiles, CoreError> {
        let mut p = format!("/api/files/{}?folder={}", enc(machine), enc(folder));
        if let Some(n) = name {
            p.push_str(&format!("&name={}", enc(n)));
        }
        self.get_json(&p)
    }

    /// GET /api/places/<machine>: the browser's sidebar and where New can go.
    pub fn places(&self, machine: &str) -> Result<crate::api::ApiPlaces, CoreError> {
        self.get_json(&format!("/api/places/{}", enc(machine)))
    }

    /// GET /api/folder_check/<machine>?folder=: may Claude work there yet.
    pub fn folder_check(&self, machine: &str, folder: &str) -> Result<crate::api::ApiFolderCheck, CoreError> {
        self.get_json(&format!("/api/folder_check/{}?folder={}", enc(machine), enc(folder)))
    }

    /// POST /api/privacy_settings {machine}: opens Files and Folders in System Settings on that Mac's own screen.
    /// True when it opened.
    pub fn privacy_settings(&self, machine: &str) -> Result<bool, CoreError> {
        let body = serde_json::json!({ "machine": machine });
        self.with_base(|base| {
            let raw = self.post_json(base, "/api/privacy_settings", &body)?;
            let v: serde_json::Value =
                serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))?;
            Ok(v.get("opened").and_then(|o| o.as_bool()).unwrap_or(true))
        })
    }

    /// v2: POST /api/pair, Add a machine.
    pub fn pair(&self) -> Result<ApiPair, CoreError> {
        self.with_base(|base| {
            let raw = self.post_json(base, "/api/pair", &serde_json::json!({}))?;
            serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    /// GET /api/keys/readiness: how devices connect to this server and what is left before the network port can
    /// close. None from a server that has no such route (every one from before keys).
    pub fn keys_readiness(&self) -> Result<Option<crate::keys::Readiness>, CoreError> {
        match self.get_json::<serde_json::Value>("/api/keys/readiness") {
            Ok(v) => Ok(Some(crate::keys::read_readiness(&v))),
            Err(CoreError::Server { status: 404, .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// GET /api/keys/devices: the devices paired with the home computer.
    pub fn keys_devices(&self) -> Result<Vec<crate::keys::Device>, CoreError> {
        self.keys_devices_and_notes().map(|(devices, _)| devices)
    }

    /// GET /api/keys/devices on one pinned server address, never failing over to another.
    pub fn keys_devices_at(&self, base: &str) -> Result<Vec<crate::keys::Device>, CoreError> {
        let raw = self.get_bytes(base, "/api/keys/devices")?;
        let v: serde_json::Value =
            serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))?;
        crate::keys::read_devices(&v).ok_or_else(|| CoreError::Bad("Unexpected reply: no list of devices".into()))
    }

    /// ... and what the home computer says about the list as a whole (nothing from a server that does not say).
    pub fn keys_devices_and_notes(&self) -> Result<(Vec<crate::keys::Device>, crate::keys::ListNotes), CoreError> {
        self.keys_devices_and_notes_with_base().map(|(devices, notes, _)| (devices, notes))
    }

    /// GET /api/keys/devices with the address that answered.
    pub fn keys_devices_and_notes_with_base(
        &self,
    ) -> Result<(Vec<crate::keys::Device>, crate::keys::ListNotes, String), CoreError> {
        self.with_base(|base| {
            let raw = self.get_bytes(base, "/api/keys/devices")?;
            let v: serde_json::Value =
                serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))?;
            let devices = crate::keys::read_devices(&v)
                .ok_or_else(|| CoreError::Bad("Unexpected reply: no list of devices".into()))?;
            Ok((devices, crate::keys::ListNotes::read(&v), base.to_string()))
        })
    }

    /// GET /api/push/devices: the phones that get notifications and aren't paired. None from a server without the route.
    pub fn unpaired_phones(&self) -> Result<Vec<crate::keys::PushPhone>, CoreError> {
        match self.get_json::<serde_json::Value>("/api/push/devices") {
            Ok(v) => crate::keys::read_unpaired_phones(&v)
                .ok_or_else(|| CoreError::Bad("Unexpected reply: no list of phones".into())),
            Err(CoreError::Server { status: 404, .. }) => Ok(vec![]),
            Err(e) => Err(e),
        }
    }

    /// POST /api/push/devices {"remove": id}: what that row stands for (notifications or widget updates) stops until
    /// the phone's app signs up again.
    pub fn remove_phone(&self, id: &str) -> Result<(), CoreError> {
        let body = serde_json::json!({ "remove": id });
        match self.with_base(|base| self.post_json(base, "/api/push/devices", &body).map(|_| ())) {
            Err(CoreError::Server { status: 404, .. }) => Ok(()), // gone already
            r => r,
        }
    }

    /// POST /api/keys/devices {"rename": id, "name": name}: renames a paired phone.
    pub fn rename_phone(&self, id: &str, name: &str) -> Result<(), CoreError> {
        self.with_base(|base| self.rename_phone_at(base, id, name))
    }

    /// POST /api/keys/devices {"rename": id, "name": name} on one pinned server address.
    pub fn rename_phone_at(&self, base: &str, id: &str, name: &str) -> Result<(), CoreError> {
        let body = serde_json::json!({"rename": id, "name": name});
        self.post_json(base, "/api/keys/devices", &body).map(|_| ())
    }

    pub fn setup_devices_at(&self, base: &str) -> Result<Vec<crate::keys::Device>, CoreError> {
        let raw = self.get_bytes(base, "/api/keys/devices")?;
        let v: serde_json::Value =
            serde_json::from_slice(&raw).map_err(|_| CoreError::Bad("Check paired devices again.".into()))?;
        crate::keys::read_devices(&v)
            .filter(|rows| v["devices"].as_array().is_some_and(|a| a.len() == rows.len()))
            .ok_or_else(|| CoreError::Bad("Check paired devices again.".into()))
    }

    pub fn remove_device_at(&self, base: &str, id: &str) -> Result<(), CoreError> {
        let body = serde_json::json!({"remove": id});
        self.post_json(base, "/api/keys/devices", &body).map(|_| ())
    }

    pub fn keys_remove_device(&self, id: &str) -> Result<(), CoreError> {
        let body = serde_json::json!({ "remove": id });
        self.with_base(|base| self.post_json(base, "/api/keys/devices", &body).map(|_| ()))
    }

    /// POST /api/keys/devices {"stay_for": pair}: this home computer stays home and settles a rival trial restore (#572).
    pub fn keys_home_stay(&self, pair: &str) -> Result<(), CoreError> {
        let body = serde_json::json!({ "stay_for": pair });
        let reply = self.with_base(|base| self.post_json(base, "/api/keys/devices", &body))?;
        if !crate::keys::stay_confirmed(&reply) {
            return Err(CoreError::Bad("Check which computer is home before trying again.".into()));
        }
        Ok(())
    }

    /// POST /api/keys/mode {"keys": "off" | "both" | "only"} (`keys::CLOSE_PORT_ROUTE`): how devices connect to
    /// the server. Ok(Ok(restarting)) when the server took it, Ok(Err(..)) for its 409 in its own words (what is
    /// in the way, or the command to run when it cannot restart itself), Err for anything else.
    pub fn keys_set_mode(&self, mode: &str) -> Result<Result<bool, crate::keys::ModeRefusal>, CoreError> {
        let Some(route) = crate::keys::CLOSE_PORT_ROUTE else {
            return Err(CoreError::Bad(crate::keys::CLOSE_BY_HAND.into()));
        };
        let body = serde_json::json!({ "keys": mode });
        self.with_base(|base| {
            let (status, out) = self.post_raw(base, route, &body)?;
            if let Some(answer) = crate::keys::read_mode_answer(status, &out) {
                return Ok(answer);
            }
            check(status, &out)?;
            Err(CoreError::Bad("Unexpected reply to the change".into()))
        })
    }

    /// POST /api/pair_device: a code and a link that pair one device with the home computer.
    pub fn pair_device(&self) -> Result<crate::keys::PairOffer, CoreError> {
        self.with_base(|base| {
            let raw = self.post_json(base, "/api/pair_device", &serde_json::json!({}))?;
            let v: serde_json::Value =
                serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))?;
            crate::keys::read_offer(&v).ok_or_else(|| CoreError::Bad("Unexpected reply: no code".into()))
        })
    }

    /// POST /api/compact: the cost of compacting this chat's History thread, or with `confirm`, the job.
    pub fn compact(&self, machine: &str, sid: &str, confirm: bool) -> Result<crate::api::ApiCompact, CoreError> {
        let body = serde_json::json!({ "machine": machine, "sid": sid, "confirm": confirm });
        self.with_base(|base| {
            let raw = self.post_json(base, "/api/compact", &body)?;
            serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    /// GET /api/handoff/<machine>/<sid>: the chat's written summary.
    pub fn handoff_text(&self, machine: &str, sid: &str) -> Result<String, CoreError> {
        let h: crate::api::ApiHandoff = self.get_json(&format!("/api/handoff/{}/{}", enc(machine), enc(sid)))?;
        Ok(h.text)
    }

    /// GET /api/accounts: every account on every machine, from the server's last poll.
    pub fn accounts(&self) -> Result<crate::accounts::ApiAccounts, CoreError> {
        self.get_json("/api/accounts")
    }

    /// POST /api/accounts {op, machine, ...}: add, set, remove, key, login, logout, status.
    pub fn account_op(&self, body: &serde_json::Value) -> Result<crate::accounts::ApiAccountReply, CoreError> {
        self.with_base(|base| {
            serde_json::from_slice(&self.post_json(base, "/api/accounts", body)?)
                .map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    /// POST /api/accounts op login or logout: the terminal ticket the agent's own sign-in runs in.
    pub fn account_login(&self, body: &serde_json::Value) -> Result<crate::term::TermTicket, CoreError> {
        match self.agent_setup(body)? {
            crate::setup::Reply::Ticket(t) => Ok(t),
            crate::setup::Reply::Running(message) => Err(CoreError::Server { status: 409, message }),
        }
    }

    /// POST /api/accounts op install or update: the ticket too, or that the agent's chats run there.
    pub fn agent_setup(&self, body: &serde_json::Value) -> Result<crate::setup::Reply, CoreError> {
        self.with_base(|base| {
            // (ok:false with a question in it is no error, so this comes before the check)
            let (status, raw) = self.post_raw(base, "/api/accounts", body)?;
            if let Some(why) = crate::setup::running(&raw) {
                return Ok(crate::setup::Reply::Running(why));
            }
            check(status, &raw)?;
            let r: crate::accounts::ApiAccountReply =
                serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))?;
            let ws =
                r.ws.filter(|w| !w.is_empty())
                    .ok_or_else(|| CoreError::Bad("The server sent no terminal address.".into()))?;
            Ok(crate::setup::Reply::Ticket(crate::term::TermTicket {
                ws: crate::term::absolute_ws(&ws, base),
                bg: r.bg.filter(|b| !b.is_empty()),
                title: None,
                machine: r.machine.unwrap_or_default(),
                label: r.label.filter(|l| !l.is_empty()),
            }))
        })
    }

    /// GET /api/budget?account=: one account's daily budget and hard limit.
    pub fn account_budget(&self, account: &str) -> Result<crate::api::ApiBudget, CoreError> {
        self.get_json(&format!("/api/budget?account={}", enc(account)))
    }

    /// GET /api/usage?account=: one account's usage (the default's is `usage`).
    pub fn account_usage(&self, account: &str) -> Result<crate::api::ApiUsage, CoreError> {
        self.get_json(&format!("/api/usage?account={}", enc(account)))
    }

    /// GET /api/usage: this week by day, the 5-hour window and week, and past weeks.
    pub fn usage(&self) -> Result<crate::api::ApiUsage, CoreError> {
        self.get_json("/api/usage")
    }

    /// POST /api/usage/refresh: asks one machine's Claude Code for the account's usage now; the usage after it.
    pub fn usage_refresh(&self) -> Result<crate::api::ApiUsage, CoreError> {
        self.with_base(|base| {
            serde_json::from_slice(&self.post_json(base, "/api/usage/refresh", &serde_json::json!({}))?)
                .map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    /// v2: GET /api/summary/<machine>/<sid>
    pub fn chat_summary(&self, machine: &str, sid: &str) -> Result<ApiChatSummary, CoreError> {
        self.get_json(&format!("/api/summary/{}/{}", enc(machine), enc(sid)))
    }

    /// Stop returns an optional job. Rename returns an optional note from the helper.
    pub fn desktop_action(&self, body: &serde_json::Value, id: &str) -> Result<Option<String>, CoreError> {
        self.with_base(|base| {
            let (status, out) = self.post_raw_as(base, "/api/action", body, Some(id))?;
            check(status, &out)?;
            let reply: serde_json::Value =
                serde_json::from_slice(&out).map_err(|_| CoreError::Bad("No answer. Check the chat.".into()))?;
            if reply["ok"] != true {
                return Err(CoreError::Bad("Check the chat before trying again.".into()));
            }
            if body["verb"] == "rename" { Ok(action_note(&out)) } else { Ok(parse_reply(&out)?.job) }
        })
    }

    pub fn rename(&self, machine: &str, sid: &str, name: &str) -> Result<Option<String>, CoreError> {
        let body = ActionBody {
            machine,
            verb: "rename",
            sid,
            close: None,
            on: None,
            to: None,
            older: None,
            name: Some(name),
            when: None,
            fork: None,
        };
        let out = self.with_base(|base| self.post_json(base, "/api/action", &body))?;
        Ok(action_note(&out))
    }

    /// v2: GET /api/stream, the server's live updates. `seen` hears the version on connect and on every change;
    /// this returns when the stream ends (the server closes it every ten minutes), drops, or `seen` says stop.
    pub fn stream(&self, seen: impl FnMut(u64) -> bool) -> Result<(), CoreError> {
        self.stream_idle(STREAM_IDLE, seen)
    }

    /// `stream`, given up as a dead link once nothing came for `idle`. The stream is read from a socket of its own
    /// (see `open_stream`), which closes the moment this returns: nothing is left reading a dead link.
    fn stream_idle(&self, idle: Duration, mut seen: impl FnMut(u64) -> bool) -> Result<(), CoreError> {
        self.stream_data(idle, "", |_, data| seen(legacy_version(data).unwrap_or(0)))
    }

    pub(crate) fn board_data(&self, since: &str, seen: impl FnMut(&str, &str) -> bool) -> Result<(), CoreError> {
        self.stream_data(STREAM_IDLE, &format!("?changes=1&since={since}"), seen)
    }

    fn stream_data(
        &self,
        idle: Duration,
        query: &str,
        mut seen: impl FnMut(&str, &str) -> bool,
    ) -> Result<(), CoreError> {
        use std::io::BufRead;
        let base = self.resolver.resolve().ok_or(CoreError::Unreachable)?;
        let mut lines = match open_stream(&base, &self.user_agent, idle, query) {
            Ok(l) => l,
            Err(e) => {
                if e == CoreError::Unreachable {
                    self.resolver.invalidate();
                }
                return Err(e);
            }
        };
        let began = Instant::now();
        let mut line = String::new();
        loop {
            line.clear();
            match lines.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {}
                // Silent for `idle` (the read timed out), or the link broke.
                Err(_) => {
                    self.resolver.invalidate();
                    return Err(CoreError::Unreachable);
                }
            }
            // The server ends a stream itself well before this; one that runs on is started over.
            if began.elapsed() > STREAM_FOR {
                break;
            }
            if let Some(data) = line.trim_end().strip_prefix("data:")
                && !seen(&base, data.trim())
            {
                break;
            }
        }
        Ok(())
    }

    /// A POST that may take minutes (the library packs a tool on one machine or pushes it to others before it
    /// answers), on the long-lived agent.
    fn post_long(&self, base: &str, path: &str, body: &serde_json::Value) -> Result<Vec<u8>, CoreError> {
        let mut r = self
            .stream_agent
            .post(&format!("{base}{path}"))
            .header("X-Switchboard", "1")
            .header("Content-Type", "application/json")
            .send_json(body)
            .map_err(|e| post_failed(&e))?;
        let status = r.status().as_u16();
        let out = r.body_mut().read_to_vec().map_err(|e| reply_failed(&e))?;
        check(status, &out)?;
        Ok(out)
    }

    /// Library: GET /api/library
    pub fn library(&self) -> Result<crate::api::ApiLibrary, CoreError> {
        self.get_json("/api/library")
    }

    /// Library: GET /api/library/sources?machine= (the skills and MCP servers that machine can give)
    pub fn library_sources(&self, machine: &str) -> Result<crate::api::ApiLibrarySources, CoreError> {
        self.get_json(&format!("/api/library/sources?machine={}", enc(machine)))
    }

    /// Library: POST /api/library/import {machine, kind, source, tool?, description?}
    /// Sent once, never retried: each import stores a new version.
    pub fn library_import(&self, body: &serde_json::Value) -> Result<crate::api::ApiToolStored, CoreError> {
        let base = self.resolver.resolve().ok_or(CoreError::Unreachable)?;
        let raw = self.post_long(&base, "/api/library/import", body)?;
        serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
    }

    /// Library: POST /api/library/<verb> for connect, defaults, rollback, delete and attach (answers only ok). Each
    /// is idempotent, and connect and rollback push bundles to machines first, so they get the long timeout.
    pub fn library_post(&self, verb: &str, body: &serde_json::Value) -> Result<(), CoreError> {
        let path = format!("/api/library/{verb}");
        self.with_base(|base| self.post_long(base, &path, body).map(|_| ()))
    }

    /// Library: POST /api/library/new {machine, tool, brief}, a start like /api/new.
    pub fn library_new(&self, body: &serde_json::Value) -> Result<ApiPostReply, CoreError> {
        self.with_base(|base| parse_reply(&self.post_json(base, "/api/library/new", body)?))
    }

    pub fn projects(&self, body: Option<&serde_json::Value>) -> Result<serde_json::Value, CoreError> {
        let id = crate::talk::new_id();
        self.with_base(|base| {
            let bytes = if let Some(op) = body {
                let (status, out) = self.post_raw_as(base, "/api/projects", op, Some(&id))?;
                check(status, &out)?;
                out
            } else {
                self.get_bytes(base, "/api/projects")?
            };
            serde_json::from_slice::<serde_json::Value>(&bytes)
                .ok()
                .filter(|v| v["ok"] == true && v["projects"].is_array() && v["computers"].is_object())
                .ok_or_else(|| CoreError::Bad("Could not read projects. Reload the list.".into()))
        })
    }

    pub fn queue_start(&self, req: &NewRequest, when: serde_json::Value, id: &str) -> Result<(), CoreError> {
        let mut body = serde_json::to_value(req).map_err(|e| CoreError::Bad(e.to_string()))?;
        body["when"] = when;
        self.with_base(|base| {
            // An older server might ignore when and start immediately.
            let list = self.get_bytes(base, "/api/later")?;
            if !serde_json::from_slice::<serde_json::Value>(&list)
                .is_ok_and(|v| v["ok"] == true && v["items"].is_array())
            {
                return Err(CoreError::Bad("Update the home server to schedule chats.".into()));
            }
            let (status, out) = self.post_raw_as(base, "/api/new", &body, Some(id))?;
            check(status, &out)?;
            if serde_json::from_slice::<serde_json::Value>(&out).is_ok_and(|v| {
                v["ok"] == true && v["queued"] == true && v["later"].as_str().is_some_and(|s| !s.is_empty())
            }) {
                Ok(())
            } else {
                Err(CoreError::Bad("Check Scheduled work on the board before trying again.".into()))
            }
        })
    }

    pub fn new_session(&self, req: &NewRequest) -> Result<ApiPostReply, CoreError> {
        self.with_base(|base| parse_reply(&self.post_json(base, "/api/new", req)?))
    }

    /// `new_session` with an id for the request, so that sending it again starts nothing twice.
    pub fn new_session_once(&self, req: &NewRequest, id: &str) -> Result<ApiPostReply, CoreError> {
        self.with_base(|base| {
            let (status, out) = self.post_raw_as(base, "/api/new", req, Some(id))?;
            check(status, &out)?;
            chat_receipt(&out)
        })
    }

    /// Voice sends one text turn. Never surface a raw error or response body.
    // A spoken turn belongs to one home. Never retry it through discovery.
    pub(crate) fn spoken(
        &self,
        base: &str,
        body: &serde_json::Value,
        rid: &str,
    ) -> Result<serde_json::Value, CoreError> {
        if self.base().as_deref() != Some(base) {
            return Err(CoreError::Unreachable);
        }
        let path = if body["voice"] == true { "/api/message" } else { "/api/voice_mode" };
        let response = self.post_raw_as(base, path, body, Some(rid)).and_then(|(code, raw)| {
            check(code, &raw)?;
            serde_json::from_slice::<serde_json::Value>(&raw).map_err(|e| CoreError::Bad(e.to_string()))
        });
        if body["voice"] == true
            && self.base().as_deref() == Some(base)
            && matches!(crate::talk::outcome(&response), crate::talk::Outcome::Unsure)
        {
            let key = serde_json::json!({"machine": body["machine"], "sid": body["sid"], "id": body["id"]});
            if let Ok(job) = self.post_json(base, "/api/message_receipt", &key).and_then(|raw| lookup_ticket(&raw)) {
                return Ok(serde_json::json!({"ok": true, "job": job, "machine": "server"}));
            }
        }
        let value = response?;
        if value["ok"] != true && value["job"].as_str().is_none() {
            return Err(CoreError::Bad("Check whether the message arrived.".into()));
        }
        Ok(value)
    }

    pub(crate) fn spoken_job(&self, base: &str, id: &str) -> Result<ApiJob, CoreError> {
        let raw = self.get_bytes(base, &format!("/api/job/server/{}", enc(id)))?;
        serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(e.to_string()))
    }

    pub(crate) fn spoken_stop(&self, base: &str, machine: &str, sid: &str) -> Result<(), CoreError> {
        if self.base().as_deref() != Some(base) {
            return Err(CoreError::Unreachable);
        }
        let body = serde_json::json!({"machine":machine,"sid":sid,"when":"voice"});
        self.post_json(base, "/api/interrupt", &body).map(|_| ())
    }

    pub(crate) fn spoken_feed(
        &self,
        base: &str,
        machine: &str,
        sid: &str,
        after: Option<u64>,
    ) -> Result<crate::talk::ApiTranscript, CoreError> {
        let at = after.map(|n| format!("?after={n}")).unwrap_or_default();
        let path = format!("/api/transcript/{}/{}{at}", enc(machine), enc(sid));
        let raw = self.get_bytes(base, &path)?;
        serde_json::from_slice(&raw).map_err(|e| CoreError::Bad(e.to_string()))
    }

    pub fn voice(&self, body: &serde_json::Value) -> Option<serde_json::Value> {
        let raw = self.with_base(|base| self.post_json(base, "/api/voice", body)).ok()?;
        serde_json::from_slice(&raw).ok()
    }

    /// POST /api/handover with preview: what would go over. Nothing starts.
    pub fn handover_preview(
        &self,
        req: &crate::handover::HandoverRequest,
    ) -> Result<crate::handover::Preview, CoreError> {
        self.with_base(|base| {
            let (status, out) = self.post_raw_as(base, "/api/handover", req, None)?;
            check(status, &out)?;
            serde_json::from_slice(&out).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    /// POST /api/handover under an id: sent again with the same one, it gets the first answer.
    pub fn handover(&self, req: &crate::handover::HandoverRequest, id: &str) -> Result<ApiPostReply, CoreError> {
        self.with_base(|base| {
            let (status, out) = self.post_raw_as(base, "/api/handover", req, Some(id))?;
            check(status, &out)?;
            chat_receipt(&out)
        })
    }

    /// GET /api/limit-switch?machine=...&sid=...: other accounts with limits and cost notes (#167).
    pub fn limit_switch_options(&self, machine: &str, sid: &str) -> Result<crate::limit_switch::Options, CoreError> {
        self.get_json(&format!("/api/limit-switch?machine={}&sid={}", enc(machine), enc(sid)))
    }

    /// POST /api/limit-switch {op: "preview", ...}: what comes along, what stays behind, and token estimate.
    pub fn limit_switch_preview(&self, body: &serde_json::Value) -> Result<crate::handover::Preview, CoreError> {
        self.with_base(|base| {
            let (status, out) = self.post_raw_as(base, "/api/limit-switch", body, None)?;
            check(status, &out)?;
            serde_json::from_slice(&out).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    /// POST /api/limit-switch {op: "confirm", confirmed: true, ...}: starts the confirmed switch.
    pub fn limit_switch_confirm(
        &self,
        req: &crate::limit_switch::ConfirmRequest,
        id: &str,
    ) -> Result<ApiPostReply, CoreError> {
        self.with_base(|base| {
            let (status, out) = self.post_raw_as(base, "/api/limit-switch", req, Some(id))?;
            check(status, &out)?;
            switch_receipt(&out)
        })
    }

    pub fn pending_updates(&self) -> Result<crate::update::PendingList, CoreError> {
        self.get_json("/api/updates")
    }

    pub fn defer_update(&self, item: &crate::update::ComputerUpdate) -> Result<(), CoreError> {
        let body = serde_json::json!({"id": item.id, "target": item.target});
        self.with_base(|base| {
            let out = self.post_json(base, "/api/updates/later", &body)?;
            update_later_receipt(&out)
        })
    }

    pub fn subagents(&self, machine: &str, sid: &str) -> Result<crate::talk::Subagents, CoreError> {
        self.get_json(&format!("/api/subagents/{}/{}", enc(machine), enc(sid)))
    }

    pub fn subagent_text(
        &self,
        machine: &str,
        sid: &str,
        id: &str,
        before: Option<u64>,
    ) -> Result<crate::talk::ApiTranscript, CoreError> {
        let older = before.map(|n| format!("&before={n}")).unwrap_or_default();
        self.get_json(&format!("/api/transcript/{}/{}?subagent={}{older}", enc(machine), enc(sid), enc(id)))
    }

    /// GET /api/transcript/<machine>/<sid>
    pub fn transcript(
        &self,
        machine: &str,
        sid: &str,
        after: Option<u64>,
        before: Option<u64>,
    ) -> Result<crate::talk::ApiTranscript, CoreError> {
        let at = match (after, before) {
            (Some(n), _) => format!("?after={n}&follow=1"),
            (None, Some(n)) => format!("?before={n}"),
            (None, None) => String::new(),
        };
        self.get_json(&format!("/api/transcript/{}/{}{at}", enc(machine), enc(sid)))
    }

    /// The same from one place in the chat: `what` is "at" (with some of what came before), "from" or "before".
    pub fn transcript_from(
        &self,
        machine: &str,
        sid: &str,
        what: &str,
        o: u64,
    ) -> Result<crate::talk::ApiTranscript, CoreError> {
        self.get_json(&format!("/api/transcript/{}/{}?{what}={o}", enc(machine), enc(sid)))
    }

    /// GET /api/search: where something was said, in every chat.
    pub fn search_said(&self, q: &crate::said::Query, before: Option<&str>) -> Result<crate::said::Found, CoreError> {
        self.get_json(&q.path(before))
    }

    /// The same, only what holds this text, out of the whole chat (a computer with `transcript_find`).
    pub fn find_in_chat(
        &self,
        machine: &str,
        sid: &str,
        text: &str,
        after: Option<u64>,
        before: Option<u64>,
    ) -> Result<crate::talk::ApiTranscript, CoreError> {
        let at = match (after, before) {
            (Some(n), _) => format!("&after={n}"),
            (None, Some(n)) => format!("&before={n}"),
            (None, None) => String::new(),
        };
        self.get_json(&format!("/api/transcript/{}/{}?find={}{at}", enc(machine), enc(sid), enc(text)))
    }

    /// GET /api/todo/<machine>/<sid>
    pub fn todo(&self, machine: &str, sid: &str) -> Result<crate::todo::ApiList, CoreError> {
        self.get_json(&format!("/api/todo/{}/{}", enc(machine), enc(sid)))
    }

    /// POST /api/todo. The same one twice is fine, so it can be sent again.
    pub fn todo_act(&self, body: &serde_json::Value) -> Result<crate::todo::ApiDone, CoreError> {
        if !matches!(body["do"].as_str(), Some("done" | "dismiss")) {
            return Err(CoreError::Bad("Unknown reminder action.".into()));
        }
        self.with_base(|base| {
            let (status, raw) = self.post_raw(base, "/api/todo/private", body)?;
            let done: crate::todo::ApiDone = serde_json::from_slice(&raw).unwrap_or_default();
            if status == 409 && done.item.is_some() {
                return Ok(crate::todo::ApiDone { changed: true, ..done });
            }
            check(status, &raw)?;
            Ok(done)
        })
    }

    pub fn evidence(&self, base: &str, body: &serde_json::Value) -> Result<serde_json::Value, CoreError> {
        let raw = self.post_json(base, "/api/chat-evidence", body)?;
        serde_json::from_slice(&raw).map_err(|_| CoreError::Bad("Cannot read the chat evidence.".into()))
    }

    /// GET /api/changes/<machine>/<sid>. `scope`: all (since the branch began) or uncommitted.
    pub fn changes(&self, machine: &str, sid: &str, scope: &str) -> Result<crate::changes::Changes, CoreError> {
        self.get_json(&format!("/api/changes/{}/{}?scope={}", enc(machine), enc(sid), enc(scope)))
    }

    /// GET /api/changes/<machine>/<sid>/file: one changed file, named exactly as the list had it.
    pub fn change_file(
        &self,
        machine: &str,
        sid: &str,
        file: &crate::changes::File,
        scope: &str,
    ) -> Result<crate::changes::Diff, CoreError> {
        let old = file.old.as_deref().map(|o| format!("&old={}", enc(o))).unwrap_or_default();
        let (m, s, p, scope) = (enc(machine), enc(sid), enc(&file.path), enc(scope));
        self.get_json(&format!("/api/changes/{m}/{s}/file?path={p}{old}&scope={scope}"))
    }

    /// GET /api/pr/<machine>/<sid>. `fresh`: ask GitHub, not what the server still has from a moment ago.
    pub fn pull(&self, machine: &str, sid: &str, fresh: bool) -> Result<crate::changes::Pull, CoreError> {
        let q = if fresh { "?fresh=1" } else { "" };
        self.get_json(&format!("/api/pr/{}/{}{q}", enc(machine), enc(sid)))
    }

    /// POST /api/pr. Public for others, so only ever for the person's own press, and never sent a second time by itself.
    pub fn review_answer(&self, row: &crate::api::PermissionReview, choice: &str) -> Result<(), CoreError> {
        let body =
            serde_json::json!({"machine":row.machine,"sid":row.sid,"id":row.id,"review":row.review,"choice":choice});
        self.with_base(|base| chat_receipt(&self.post_json(base, "/api/answer", &body)?).map(|_| ()))
    }

    pub fn dismiss_alert_at(&self, base: &str, id: &str) -> Result<(), CoreError> {
        self.post_json(base, "/api/alerts", &serde_json::json!({"dismiss": id})).map(|_| ())
    }

    pub fn watch_pull(&self, body: &serde_json::Value) -> Result<(), CoreError> {
        self.with_base(|base| {
            let (status, raw) = self.post_raw(base, "/api/pr", body)?;
            check(status, &raw)?;
            Ok(())
        })
    }

    pub fn open_pull(&self, body: &serde_json::Value) -> Result<crate::changes::Opened, CoreError> {
        use crate::changes::{Opened, Pr};
        #[derive(Default, serde::Deserialize)]
        #[serde(default)]
        struct Reply {
            need: Option<String>,
            error: Option<String>,
            existed: bool,
            pr: Option<Pr>,
        }
        self.with_base(|base| {
            let (status, raw) = self.post_raw(base, "/api/pr", body)?;
            let r: Reply = serde_json::from_slice(&raw).unwrap_or_default();
            if status == 409 && matches!(r.need.as_deref(), Some("look" | "push")) {
                return Ok(Opened::Look(
                    r.error.unwrap_or_else(|| "The chat changed before it could open. Select it again.".into()),
                ));
            }
            check(status, &raw)?;
            let pr = r.pr.ok_or_else(|| CoreError::Bad("The answer has no pull request in it.".into()))?;
            Ok(Opened::Pr { pr, existed: r.existed })
        })
    }

    /// GET /api/asks/<machine>/<sid>
    pub fn requests(&self, machine: &str, sid: &str) -> Result<crate::talk::ApiRequests, CoreError> {
        self.get_json(&format!("/api/asks/{}/{}", enc(machine), enc(sid)))
    }

    /// POST /api/answer. The same answer twice goes in once.
    pub fn answer(&self, machine: &str, sid: &str, id: &str, choice: crate::talk::Choice) -> Result<(), CoreError> {
        let body = serde_json::json!({"machine": machine, "sid": sid, "id": id, "choice": choice.key()});
        self.with_base(|base| chat_receipt(&self.post_json(base, "/api/answer", &body)?).map(|_| ()))
    }

    /// POST /api/answer with all an answer can hold: a message with a no, or the answers to a question.
    pub fn answer_request(
        &self,
        machine: &str,
        sid: &str,
        id: &str,
        reply: &crate::request::Reply,
    ) -> Result<(), CoreError> {
        let mut body = serde_json::json!({"machine": machine, "sid": sid, "id": id, "choice": reply.choice.key()});
        if let Some(m) = &reply.message {
            body["message"] = m.as_str().into();
        }
        if let Some(a) = &reply.answers {
            body["answers"] = a.iter().map(|a| serde_json::json!({"pick": a.pick, "text": a.text})).collect();
        }
        self.with_base(|base| chat_receipt(&self.post_json(base, "/api/answer", &body)?).map(|_| ()))
    }

    /// POST /api/answer to a question of the server's own: yes or no. What it gives back is why nothing started although
    /// the person said yes.
    pub fn answer_start(&self, machine: &str, sid: &str, id: &str, yes: bool) -> Result<Option<String>, CoreError> {
        let pick = if yes { 0 } else { 1 };
        let body = serde_json::json!({"machine": machine, "sid": sid, "id": id, "choice": "answer",
            "answers": [{"pick": [pick]}]});
        let out = self.with_base(|base| self.post_json(base, "/api/answer", &body))?;
        Ok(action_note(&out))
    }

    /// POST /api/subchats/decline/clear: take back a "Don't start" sub-chat decision (#655).
    pub fn clear_sub_decline(&self, machine: &str, sid: &str, id: &str) -> Result<(), CoreError> {
        let body = serde_json::json!({"machine": machine, "sid": sid, "id": id});
        self.with_base(|base| self.post_json(base, "/api/subchats/decline/clear", &body).map(|_| ()))
    }

    /// POST /api/message: a job. `id` is the message's own.
    pub fn message(&self, machine: &str, sid: &str, text: &str, id: &str) -> Result<ApiPostReply, CoreError> {
        let body = message_body(machine, sid, text, id);
        self.with_base(|base| message_receipt(&self.post_json(base, "/api/message", &body)?))
    }

    pub fn lookup_message(&self, machine: &str, sid: &str, id: &str) -> Result<String, CoreError> {
        let body = serde_json::json!({"machine": machine, "sid": sid, "id": id});
        self.with_base(|base| lookup_ticket(&self.post_json(base, "/api/message_receipt", &body)?))
    }

    /// POST /api/interrupt
    pub fn interrupt(&self, machine: &str, sid: &str) -> Result<(), CoreError> {
        let body = serde_json::json!({"machine": machine, "sid": sid});
        self.with_base(|base| self.post_json(base, "/api/interrupt", &body).map(|_| ()))
    }

    pub fn continue_session(&self, req: &ContinueRequest) -> Result<ApiPostReply, CoreError> {
        self.with_base(|base| chat_receipt(&self.post_json(base, "/api/continue", req)?))
    }

    pub fn continue_preview(&self, req: &ContinueRequest) -> Result<crate::handover::Preview, CoreError> {
        self.with_base(|base| {
            let (status, out) = self.post_raw_as(base, "/api/continue", req, None)?;
            check(status, &out)?;
            serde_json::from_slice(&out).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    pub fn prep_plan(
        &self,
        machine: &str,
        folder: &str,
        project: Option<&str>,
    ) -> Result<crate::prep::PrepPlan, CoreError> {
        let mut body = serde_json::json!({
            "op": "plan",
            "machine": machine,
            "folder": folder,
        });
        if let Some(pid) = project.filter(|s| !s.is_empty()) {
            body["project"] = serde_json::json!(pid);
        }
        self.with_base(|base| {
            let (status, out) = self.post_raw_as(base, "/api/prep", &body, None)?;
            check(status, &out)?;
            serde_json::from_slice(&out).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    pub fn prep_hint(&self, machine: &str, folder: &str) -> Option<String> {
        let body = serde_json::json!({"op": "hint", "machine": machine, "folder": folder});
        let reply = self.with_base(|base| self.post_json(base, "/api/prep", &body)).ok()?;
        let value: serde_json::Value = serde_json::from_slice(&reply).ok()?;
        if value["ok"] != true || value["machine"] != machine || value["folder"] != folder {
            return None;
        }
        value["hint"].as_str().filter(|s| !s.is_empty()).map(str::to_owned)
    }

    pub fn prep_run(
        &self,
        req: &crate::prep::PrepRunRequest,
        id: &str,
    ) -> Result<crate::prep::PrepRunResult, CoreError> {
        self.with_base(|base| {
            let (status, out) = self.post_raw_as(base, "/api/prep", req, Some(id))?;
            check(status, &out)?;
            serde_json::from_slice(&out).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))
        })
    }

    pub fn failover_set_machine(&self, machine: &str, enabled: bool) -> Result<(), CoreError> {
        let body = serde_json::json!({"op": "setting", "machine": machine, "enabled": enabled});
        self.with_base(|base| self.post_json(base, "/api/failover", &body).map(|_| ()))
    }

    pub fn release_push_guard(&self, machine: &str, sid: &str) -> Result<(), CoreError> {
        let body = serde_json::json!({"op":"release_guard", "machine":machine, "sid":sid});
        self.with_base(|base| self.post_json(base, "/api/failover", &body).map(|_| ()))
    }

    pub fn failover_saves(&self, machine: &str, sid: &str, enabled: bool) -> Result<(), CoreError> {
        let body = serde_json::json!({"op":"reply_saves", "machine":machine, "sid":sid, "enabled":enabled});
        self.with_base(|base| self.post_json(base, "/api/failover", &body).map(|_| ()))
    }

    pub fn failover_mark_safe(&self, machine: &str, sid: &str, safe: bool) -> Result<(), CoreError> {
        let body = crate::failover::mark_safe_body(machine, sid, safe);
        self.with_base(|base| self.post_json(base, "/api/failover", &body).map(|_| ()))
    }

    pub fn failover_carry_on(
        &self,
        machine: &str,
        sid: &str,
        to: Option<&str>,
    ) -> Result<crate::failover::ForkSummary, CoreError> {
        let mut body = serde_json::json!({"op": "carry_on", "machine": machine, "sid": sid});
        if let Some(dst) = to.filter(|s| !s.is_empty()) {
            body["to"] = serde_json::json!(dst);
        }
        self.with_base(|base| {
            let (status, out) = self.post_raw_as(base, "/api/failover", &body, None)?;
            check(status, &out)?;
            let r: crate::failover::ForkReply =
                serde_json::from_slice(&out).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))?;
            Ok(r.fork)
        })
    }

    pub fn failover_resolve(&self, fork_id: &str, choice: &str) -> Result<crate::failover::ForkSummary, CoreError> {
        self.failover_resolve_primary(fork_id, choice, None)
    }

    pub fn failover_resolve_primary(
        &self,
        fork_id: &str,
        choice: &str,
        primary: Option<&str>,
    ) -> Result<crate::failover::ForkSummary, CoreError> {
        let body = crate::failover::resolve_body(fork_id, choice, primary);
        let id = crate::talk::new_id();
        self.with_base(|base| {
            let (status, out) = self.post_raw_as(base, "/api/failover", &body, Some(&id))?;
            check(status, &out)?;
            let r: crate::failover::ForkReply =
                serde_json::from_slice(&out).map_err(|e| CoreError::Bad(format!("Unexpected reply: {e}")))?;
            Ok(r.fork)
        })
    }

    pub fn cancel_card(&self, machine: &str, sid: &str, ticket: &str) -> Result<(), CoreError> {
        let body = serde_json::json!({"verb":"cancel_card","machine":machine,"sid":sid,"ticket":ticket});
        self.with_base(|base| self.post_json(base, "/api/action", &body).map(|_| ()))
    }

    pub fn model_switch_action(&self, machine: &str, sid: &str, op: &str) -> Result<(), CoreError> {
        let body = serde_json::json!({"op": op, "machine": machine, "sid": sid});
        self.with_base(|base| self.post_json(base, "/api/model_switch", &body).map(|_| ()))
    }
}

pub(crate) fn legacy_version(data: &str) -> Option<u64> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Version {
        v: u64,
    }
    serde_json::from_str::<Version>(data).ok().map(|x| x.v)
}

/// Opens GET /api/stream at `base` and answers a reader of its lines, the headers already read. Done by hand over a
/// plain socket because the socket's own read timeout is what ends a silent stream: a read gives up after `idle`,
/// and dropping the reader closes the connection. (The HTTP client's reads can't be interrupted, so it took a
/// thread per stream that stayed blocked on a dead link for up to eleven minutes.)
fn open_stream(
    base: &str,
    user_agent: &str,
    idle: Duration,
    query: &str,
) -> Result<Box<dyn std::io::BufRead>, CoreError> {
    use std::io::{BufRead, Write};
    use std::net::{TcpStream, ToSocketAddrs};
    let Some(rest) = base.strip_prefix("http://") else {
        return Err(CoreError::Bad("The live stream needs an http:// address.".into()));
    };
    let hostport = rest.split('/').next().unwrap_or(rest);
    // An address always carries its port (normalize_base writes it); one without gets the web's.
    let v6_no_port = hostport.starts_with('[') && hostport.ends_with(']');
    let target = if v6_no_port || !hostport.contains(':') { format!("{hostport}:80") } else { hostport.to_string() };
    let addrs = target.to_socket_addrs().map_err(|_| CoreError::Unreachable)?;
    let mut sock = addrs
        .into_iter()
        .find_map(|a| TcpStream::connect_timeout(&a, Duration::from_secs(6)).ok())
        .ok_or(CoreError::Unreachable)?;
    let io = |_| CoreError::Unreachable;
    sock.set_read_timeout(Some(idle)).map_err(io)?;
    sock.set_write_timeout(Some(Duration::from_secs(6))).map_err(io)?;
    let _ = sock.set_nodelay(true);
    let ask = format!(
        "GET /api/stream{query} HTTP/1.1\r\nHost: {hostport}\r\nUser-Agent: {user_agent}\r\nX-Switchboard: 1\r\n\
         Accept: text/event-stream\r\nConnection: close\r\n\r\n"
    );
    sock.write_all(ask.as_bytes()).map_err(io)?;
    let mut r = std::io::BufReader::new(sock);
    let mut line = String::new();
    r.read_line(&mut line).map_err(io)?;
    // "HTTP/1.1 200 OK"
    let status: u16 = line
        .strip_prefix("HTTP/1.")
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .ok_or(CoreError::Unreachable)?;
    let mut chunked = false;
    loop {
        line.clear();
        if r.read_line(&mut line).map_err(io)? == 0 {
            return Err(CoreError::Unreachable);
        }
        let l = line.trim_end();
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':')
            && k.eq_ignore_ascii_case("transfer-encoding")
            && v.to_ascii_lowercase().contains("chunked")
        {
            chunked = true;
        }
    }
    if status != 200 {
        return Err(CoreError::Bad(format!("The live stream answered {status}.")));
    }
    // The server writes the stream as it is; something in between (a proxy) may send it in chunks.
    Ok(if chunked {
        Box::new(std::io::BufReader::new(Dechunk { inner: r, left: 0, done: false }))
    } else {
        Box::new(r)
    })
}

/// The body of a "Transfer-Encoding: chunked" answer.
struct Dechunk<R> {
    inner: R,
    /// Bytes left of the chunk being read.
    left: usize,
    done: bool,
}

impl<R: std::io::BufRead> std::io::Read for Dechunk<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let bad = || std::io::Error::from(std::io::ErrorKind::InvalidData);
        if self.done || buf.is_empty() {
            return Ok(0);
        }
        if self.left == 0 {
            // "<hex size>[;extension]", after the blank line that ends the chunk before it.
            let mut line = String::new();
            while line.trim().is_empty() {
                line.clear();
                if self.inner.read_line(&mut line)? == 0 {
                    self.done = true;
                    return Ok(0);
                }
            }
            let size = line.trim().split(';').next().unwrap_or("");
            self.left = usize::from_str_radix(size.trim(), 16).map_err(|_| bad())?;
            if self.left == 0 {
                self.done = true;
                return Ok(0);
            }
        }
        let want = buf.len().min(self.left);
        let n = self.inner.read(&mut buf[..want])?;
        if n == 0 {
            self.done = true;
        }
        self.left -= n;
        Ok(n)
    }
}

// A successful HTTP status alone does not tell us whether the message or answer arrived.
fn message_body(machine: &str, sid: &str, text: &str, id: &str) -> serde_json::Value {
    serde_json::json!({"machine": machine, "sid": sid, "text": text, "id": id,
                       "when": "idle", "wake": !id.starts_with("wait-")})
}

fn lookup_ticket(raw: &[u8]) -> Result<String, CoreError> {
    let reply = message_receipt(raw)?;
    reply.job.filter(|_| reply.machine.as_deref() == Some("server")).ok_or(CoreError::Unreachable)
}

fn message_receipt(raw: &[u8]) -> Result<ApiPostReply, CoreError> {
    let reply = chat_receipt(raw)?;
    if reply.job.as_deref().is_some_and(|id| !id.trim().is_empty()) {
        return Ok(reply);
    }
    let answer = serde_json::from_slice::<serde_json::Value>(raw).ok();
    if reply.ok == Some(true) && answer.is_some_and(|v| v["answered"] == true) {
        return Ok(ApiPostReply { job: None, ..reply });
    }
    Err(CoreError::Bad("Not sure it arrived. Check the chat.".into()))
}

fn chat_receipt(raw: &[u8]) -> Result<ApiPostReply, CoreError> {
    let reply = parse_reply(raw)?;
    if reply.ok != Some(true) && reply.job.as_deref().is_none_or(str::is_empty) {
        return Err(CoreError::Bad("Not sure it arrived. Check the chat.".into()));
    }
    Ok(reply)
}

fn list_receipt<T: serde::de::DeserializeOwned>(raw: &[u8], field: &str) -> Result<T, CoreError> {
    let unsure = || CoreError::Bad("Save unconfirmed. Check the waiting list before trying again.".into());
    let data: serde_json::Value = serde_json::from_slice(raw).map_err(|_| unsure())?;
    if data["ok"] != true || !data[field].is_array() {
        return Err(unsure());
    }
    serde_json::from_value(data).map_err(|_| unsure())
}

fn update_later_receipt(raw: &[u8]) -> Result<(), CoreError> {
    if parse_reply(raw)?.ok != Some(true) {
        return Err(CoreError::Bad("Couldn’t confirm Later.".into()));
    }
    Ok(())
}

fn switch_receipt(raw: &[u8]) -> Result<ApiPostReply, CoreError> {
    let reply = parse_reply(raw)?;
    if reply.ok != Some(true) || reply.job.as_deref().is_none_or(|id| id.trim().is_empty()) {
        return Err(CoreError::Bad("Switch unconfirmed. Check the chat before trying again.".into()));
    }
    Ok(reply)
}

fn saved_flag(raw: &[u8], value: impl FnOnce(ApiKeep) -> Option<bool>) -> Result<bool, CoreError> {
    serde_json::from_slice::<ApiKeep>(raw)
        .ok()
        .filter(|r| r.ok != Some(false))
        .and_then(value)
        .ok_or_else(|| CoreError::Bad("Save unconfirmed. Check the chat before trying again.".into()))
}

fn action_note(raw: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(raw).ok()?;
    v["note"].as_str().map(str::trim).filter(|n| !n.is_empty()).map(str::to_string)
}

fn parse_reply(raw: &[u8]) -> Result<ApiPostReply, CoreError> {
    Ok(serde_json::from_slice(raw).unwrap_or_default())
}

/// Turns a non-2xx status or `{ok: false}` into the server's own message.
fn check(status: u16, body: &[u8]) -> Result<(), CoreError> {
    // Most replies are successful. Skip their payload instead of building the whole board for each check.
    #[derive(serde::Deserialize)]
    struct Status {
        ok: Option<bool>,
        #[serde(default, deserialize_with = "crate::api::lenient_opt")]
        need: Option<String>,
        #[serde(default, deserialize_with = "crate::api::lenient_opt")]
        error: Option<String>,
    }
    let reply = serde_json::from_slice::<Status>(body).ok();
    let question = match reply.as_ref().and_then(|r| r.need.as_deref()) {
        Some("busy") => busy_of(body),
        Some("trust") => trust_of(body),
        Some("other_chat") => other_chat_of(body),
        _ => None,
    };
    if let Some(e) = question {
        return Err(e);
    }
    if !(200..300).contains(&status) || reply.as_ref().and_then(|r| r.ok) == Some(false) {
        let message = reply.and_then(|r| r.error).unwrap_or_else(|| {
            format!("The request failed with status {status}. Check your connection and try again.")
        });
        return Err(CoreError::Server { status, message });
    }
    if reply.is_none() {
        return Err(CoreError::Bad("Could not read the reply. Check what changed before trying again.".into()));
    }
    Ok(())
}

/// A need "busy" answer: what is running, for one chat (`busy` is an object) or several (a list).
fn busy_of(body: &[u8]) -> Option<CoreError> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    if v.get("need").and_then(|n| n.as_str()) != Some("busy") {
        return None;
    }
    let busy = match v.get("busy") {
        Some(serde_json::Value::Array(a)) => a.iter().filter_map(|b| serde_json::from_value(b.clone()).ok()).collect(),
        Some(b @ serde_json::Value::Object(_)) => serde_json::from_value(b.clone()).ok().into_iter().collect(),
        _ => Vec::new(),
    };
    let message = v.get("error").and_then(|e| e.as_str()).unwrap_or("This chat still has work running.").to_string();
    Some(CoreError::Busy { message, busy })
}

/// A need "trust" answer (a 409): the folder to ask about, and whether the user once said no to it.
fn trust_of(body: &[u8]) -> Option<CoreError> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    if v.get("need").and_then(|n| n.as_str()) != Some("trust") {
        return None;
    }
    let folder_shown = v.get("folder_shown").and_then(|f| f.as_str()).unwrap_or("").to_string();
    let message = v.get("error").and_then(|e| e.as_str()).map(str::to_string).unwrap_or_else(|| {
        format!("Claude Code needs permission to work in {folder_shown}. Review the folder before allowing access.")
    });
    Some(CoreError::Trust {
        message,
        folder_shown,
        declined: v.get("declined").and_then(|d| d.as_bool()) == Some(true),
        own: v.get("own").and_then(|o| o.as_str()).map(str::to_string),
    })
}

/// A need "other_chat" answer (a 409 of /api/handover): the chat that works in the folder now.
fn other_chat_of(body: &[u8]) -> Option<CoreError> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    if v.get("need").and_then(|n| n.as_str()) != Some("other_chat") {
        return None;
    }
    let other: crate::api::ApiChatRef = serde_json::from_value(v.get("other")?.clone()).ok()?;
    let message = v.get("error").and_then(|e| e.as_str()).unwrap_or("Another chat works in this folder now.").into();
    Some(CoreError::OtherChat { message, key: other.key()? })
}

/// A body reader that counts what has been read (sent).
struct Counted<'a> {
    inner: &'a [u8],
    sent: &'a std::sync::atomic::AtomicU64,
}

impl std::io::Read for Counted<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.sent.fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
        Ok(n)
    }
}

/// Percent-encodes a path segment or query value.
pub fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Whether the server's live `GET /api/prefs` JSON already holds every key/value in a `POST /api/prefs` body (#621).
fn prefs_saved(got: &serde_json::Value, want: &serde_json::Value) -> bool {
    let (Some(gm), Some(wm)) = (got.as_object(), want.as_object()) else {
        return false;
    };
    if wm.is_empty() {
        return false;
    }
    wm.iter().all(|(k, wv)| {
        if k == "notify" {
            let Some(wn) = wv.as_object() else { return false };
            return wn.iter().all(|(nk, nv)| match gm.get("notify") {
                Some(serde_json::Value::Array(items)) => {
                    items
                        .iter()
                        .find(|x| x.get("key").and_then(|v| v.as_str()) == Some(nk.as_str()))
                        .and_then(|x| x.get("on"))
                        == Some(nv)
                }
                Some(serde_json::Value::Object(m)) => m.get(nk) == Some(nv),
                _ => false,
            });
        }
        if let Some(gv) = gm.get(k) {
            return pref_val_eq(gv, wv);
        }
        if let Some(serde_json::Value::Array(opts)) = gm.get("options")
            && let Some(item) = opts.iter().find(|x| x.get("key").and_then(|v| v.as_str()) == Some(k.as_str()))
        {
            return item.get("on") == Some(wv);
        }
        false
    })
}

fn pref_val_eq(got: &serde_json::Value, want: &serde_json::Value) -> bool {
    match (got, want) {
        (serde_json::Value::Object(gm), serde_json::Value::Object(wm)) => {
            wm.iter().all(|(k, wv)| gm.get(k).is_some_and(|gv| pref_val_eq(gv, wv)))
        }
        (serde_json::Value::Number(a), serde_json::Value::Number(b)) => {
            a == b || a.as_f64().zip(b.as_f64()).is_some_and(|(x, y)| (x - y).abs() < 1e-6)
        }
        _ => got == want,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_an_explicit_wait_disables_wake() {
        assert_eq!(super::message_body("m", "s", "hi", "a")["wake"], true);
        assert_eq!(super::message_body("m", "s", "hi", "wait-a")["wake"], false);
    }

    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn a_saved_flag_requires_the_returned_value() {
        assert!(saved_flag(br#"{"ok":true}"#, |r| r.keep).is_err());
        assert!(saved_flag(br#"{"keep":true}"#, |r| r.star).is_err());
        assert_eq!(saved_flag(br#"{"star":false}"#, |r| r.star), Ok(false));
    }

    #[test]
    fn an_unreadable_reply_or_an_unrelated_job_object_cannot_hide_a_failure() {
        assert!(matches!(check(200, b"broken"), Err(CoreError::Bad(_))));
        assert_eq!(
            check(200, br#"{"ok":false,"job":{},"error":"Save failed."}"#),
            Err(CoreError::Server { status: 200, message: "Save failed.".into() })
        );
        assert!(check(200, br#"{"machines":[],"job":{}}"#).is_ok());
    }

    #[test]
    fn successful_rename_keeps_the_helper_update_note() {
        assert_eq!(action_note(br#"{"ok":true,"note":"Update needed."}"#).as_deref(), Some("Update needed."));
        assert_eq!(action_note(br#"{"ok":true}"#), None);
    }

    fn probe(answers: Vec<(&'static str, u64, bool)>) -> Probe {
        Arc::new(move |base: &str| {
            let (_, ms, ok) = answers.iter().find(|(b, _, _)| *b == base).copied().unwrap();
            thread::sleep(Duration::from_millis(ms));
            ok
        })
    }

    fn c(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn changing_waiting_work_and_switching_need_receipts() {
        use crate::later::{ApiDone, ApiSchedules};
        for body in [b"{}".as_slice(), br#"{"ok":true}"#, br#"{"items":[]}"#, br#"{"ok":true,"job":" "}"#] {
            assert!(list_receipt::<ApiDone>(body, "items").is_err());
            assert!(list_receipt::<ApiSchedules>(body, "schedules").is_err());
            assert!(switch_receipt(body).is_err());
        }
        assert!(list_receipt::<ApiDone>(br#"{"ok":true,"items":[]}"#, "items").is_ok());
        assert!(list_receipt::<ApiSchedules>(br#"{"ok":true,"schedules":[]}"#, "schedules").is_ok());
        assert!(switch_receipt(br#"{"ok":true,"job":"j"}"#).is_ok());
    }

    #[test]
    fn later_requires_a_positive_receipt() {
        for body in ["{}", r#"{"job":"1"}"#, r#"{"ok":false}"#] {
            assert!(update_later_receipt(body.as_bytes()).is_err());
        }
        assert!(update_later_receipt(br#"{"ok":true}"#).is_ok());
    }

    #[test]
    fn an_empty_response_never_confirms_a_chat_message() {
        for body in ["", "{}", "not json"] {
            assert!(matches!(chat_receipt(body.as_bytes()), Err(CoreError::Bad(_))));
        }
        assert_eq!(lookup_ticket(br#"{"ok":true,"machine":"server","job":"job1"}"#).unwrap(), "job1");
        assert!(lookup_ticket(br#"{"ok":true,"machine":"other","job":"job1"}"#).is_err());
        assert!(lookup_ticket(br#"{"ok":true,"answered":true}"#).is_err());
        assert!(message_receipt(br#"{"ok":true,"job":""}"#).is_err());
        assert!(message_receipt(br#"{"ok":true,"answered":true}"#).is_ok());
        assert!(chat_receipt(br#"{"ok":true}"#).is_ok());
        assert!(chat_receipt(br#"{"job":"123"}"#).is_ok());
    }

    #[test]
    fn a_busy_answer_says_what_is_running() {
        let one = br#"{"ok":false,"need":"busy","error":"1 subagent is still running. Stop it when they finish, or now.","busy":{"live":true,"subagents":["Audit"],"commands":[],"replying":false,"pending":[],"summary":"1 subagent is still running."}}"#;
        match check(200, one) {
            Err(CoreError::Busy { message, busy }) => {
                assert!(message.starts_with("1 subagent"));
                assert_eq!(busy.len(), 1);
                assert_eq!(busy[0].subagents, vec!["Audit".to_string()]);
                assert!(!busy[0].only_reply());
            }
            other => panic!("{other:?}"),
        }
        let many = br#"{"ok":false,"need":"busy","error":"2 of these chats still have work running.","busy":[{"summary":"Claude is still replying.","replying":true,"title":"A"},{"summary":"x","title":"B"}]}"#;
        match check(200, many) {
            Err(CoreError::Busy { busy, .. }) => {
                assert_eq!(busy.len(), 2);
                assert!(busy[0].only_reply());
                assert_eq!(busy[1].title.as_deref(), Some("B"));
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(check(200, br#"{"ok":false,"error":"no"}"#), Err(CoreError::Server { .. })));
        assert!(check(200, br#"{"ok":true,"job":"s-1"}"#).is_ok());
    }

    #[test]
    fn lan_wins_when_it_answers() {
        let p = probe(vec![("lan", 50, true), ("ts", 5, true)]);
        assert_eq!(first_preferred(&c(&["lan", "ts"]), Duration::from_millis(400), p).as_deref(), Some("lan"));
    }

    #[test]
    fn tailscale_wins_when_lan_hangs() {
        let (release, held) = mpsc::channel::<()>();
        let held = std::sync::Mutex::new(held);
        let (started, ready) = mpsc::channel();
        let p: Probe = Arc::new(move |base| {
            if base == "lan" {
                let _ = held.lock().unwrap().recv_timeout(Duration::from_secs(10));
            } else {
                started.send(Instant::now()).unwrap();
            }
            true
        });
        assert_eq!(first_preferred(&c(&["lan", "ts"]), Duration::from_millis(200), p).as_deref(), Some("ts"));
        release.send(()).unwrap();
        let t = ready.try_recv().unwrap();
        assert!(t.elapsed() < Duration::from_millis(1500), "waited for the hanging LAN probe: {:?}", t.elapsed());
    }

    #[test]
    fn tailscale_wins_when_lan_refuses() {
        let p = probe(vec![("lan", 10, false), ("ts", 60, true)]);
        assert_eq!(first_preferred(&c(&["lan", "ts"]), Duration::from_millis(400), p).as_deref(), Some("ts"));
    }

    #[test]
    fn nothing_answers() {
        let p = probe(vec![("lan", 10, false), ("ts", 30, false)]);
        assert_eq!(first_preferred(&c(&["lan", "ts"]), Duration::from_millis(100), p), None);
    }

    #[test]
    fn a_page_resolves_all_routes_but_never_another_homes_routes() {
        let live = Arc::new(AtomicUsize::new(0));
        let route = live.clone();
        let probe: Probe = Arc::new(move |b| b == ["lan", "ts", "link"][route.load(Ordering::SeqCst)]);
        let resolver = Resolver::new(c(&["lan", "ts", "link"]), Duration::from_secs(60), probe);
        let client = Client::with_resolver(resolver, "test");
        let page = client.for_page();
        client.resolver().set_candidates(c(&["other"]));
        for i in [0, 1, 2, 0] {
            live.store(i, Ordering::SeqCst);
            page.resolver().invalidate();
            assert_eq!(page.resolver().resolve().as_deref(), Some(["lan", "ts", "link"][i]));
        }
        page.resolver().set_candidates(Vec::new());
        assert!(page.resolver().resolve().is_none());
    }

    #[test]
    fn repeated_address_changes_bound_retries_and_do_not_cache_failure() {
        let slot = Arc::new(std::sync::OnceLock::<std::sync::Weak<Resolver>>::new());
        let hook = slot.clone();
        let r = Arc::new(Resolver::new(
            c(&["a"]),
            Duration::from_secs(60),
            Arc::new(move |base| {
                let resolver = hook.get().unwrap().upgrade().unwrap();
                resolver.set_candidates(c(&[if base == "a" { "b" } else { "c" }]));
                true
            }),
        ));
        assert!(slot.set(Arc::downgrade(&r)).is_ok());
        assert_eq!(r.resolve(), None);
        assert_eq!(r.take_outcomes().len(), 2);
        assert_eq!(r.resolve().as_deref(), Some("c"));
    }

    #[test]
    fn a_late_probe_cannot_select_a_removed_address() {
        let gate = Arc::new(std::sync::Barrier::new(2));
        let blocked = gate.clone();
        let r = Arc::new(Resolver::new(
            c(&["old"]),
            Duration::from_secs(60),
            Arc::new(move |base: &str| {
                if base != "old" {
                    return true;
                }
                blocked.wait();
                blocked.wait();
                true
            }),
        ));
        let lookup = r.clone();
        let task = thread::spawn(move || lookup.resolve());
        gate.wait();
        r.set_candidates(c(&["new"]));
        assert_eq!(r.resolve().as_deref(), Some("new"));
        gate.wait();
        assert_eq!(task.join().unwrap().as_deref(), Some("new"));
        assert_eq!(r.current().as_deref(), Some("new"));
    }

    #[test]
    fn resolver_caches_and_invalidates() {
        let calls = Arc::new(AtomicUsize::new(0));
        let k = calls.clone();
        let p: Probe = Arc::new(move |b: &str| {
            k.fetch_add(1, Ordering::SeqCst);
            b == "ts"
        });
        let r = Resolver::new(c(&["lan", "ts"]), Duration::from_secs(60), p);
        assert_eq!(r.resolve().as_deref(), Some("ts"));
        assert_eq!(r.resolve().as_deref(), Some("ts"));
        assert_eq!(calls.load(Ordering::SeqCst), 2, "second resolve should come from the cache");
        r.invalidate();
        assert_eq!(r.resolve().as_deref(), Some("ts"));
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn resolver_looks_on_the_network_only_without_saved_addresses() {
        let looked = Arc::new(AtomicUsize::new(0));
        let l = looked.clone();
        let d: Discover = Arc::new(move || {
            l.fetch_add(1, Ordering::SeqCst);
            vec!["found".to_string()]
        });
        let p: Probe = Arc::new(|b: &str| b == "found" || b == "typed");
        let r = Resolver::new(vec![], Duration::from_secs(60), p).with_discovery(d);
        assert_eq!(r.resolve().as_deref(), Some("found"));
        assert_eq!(looked.load(Ordering::SeqCst), 1);
        r.set_candidates(c(&["typed"]));
        assert_eq!(r.resolve().as_deref(), Some("typed"));
        assert_eq!(looked.load(Ordering::SeqCst), 1, "a saved address is used as is");
        let none = Resolver::new(vec![], Duration::from_secs(60), Arc::new(|_: &str| true));
        assert_eq!(none.resolve(), None, "no address and no search: nothing is tried");
    }

    #[test]
    fn resolver_reports_what_each_probe_found() {
        let p: Probe = Arc::new(|b: &str| b == "ts");
        let r = Resolver::new(c(&["lan", "ts"]), Duration::from_secs(60), p);
        assert_eq!(r.resolve().as_deref(), Some("ts"));
        let mut seen = r.take_outcomes();
        seen.sort();
        assert_eq!(seen, vec![("lan".to_string(), false), ("ts".to_string(), true)]);
        assert!(r.take_outcomes().is_empty(), "each outcome is handed over once");
    }

    #[test]
    fn a_reorder_keeps_the_server_in_use() {
        let calls = Arc::new(AtomicUsize::new(0));
        let k = calls.clone();
        let p: Probe = Arc::new(move |b: &str| {
            k.fetch_add(1, Ordering::SeqCst);
            b == "ts"
        });
        let r = Resolver::new(c(&["lan", "ts"]), Duration::from_secs(60), p);
        r.resolve();
        let n = calls.load(Ordering::SeqCst);
        r.set_candidates(c(&["ts", "lan", "learned"]));
        assert_eq!(r.current().as_deref(), Some("ts"));
        r.resolve();
        assert_eq!(calls.load(Ordering::SeqCst), n, "still in the list: no new look");
        r.set_candidates(c(&["other"]));
        assert_eq!(r.current(), None, "gone from the list: it looks again");
    }

    #[test]
    fn two_lookups_of_the_same_addresses_both_cache() {
        let (entered, calls) = mpsc::channel();
        let wait = Duration::from_secs(10);
        let p: Probe = Arc::new(move |_: &str| {
            let (release, held) = mpsc::channel::<()>();
            entered.send(release).unwrap();
            held.recv_timeout(wait).is_ok()
        });
        let r = Arc::new(Resolver::new(c(&["a"]), Duration::from_secs(60), p));
        let (r1, r2) = (r.clone(), r.clone());
        let first = thread::spawn(move || r1.resolve());
        let release_first = calls.recv_timeout(wait).unwrap();
        let second = thread::spawn(move || r2.resolve());
        let deadline = Instant::now() + wait;
        while r.probing.lock().unwrap().1.strong_count() < 2 {
            assert!(Instant::now() < deadline, "the second lookup never joined the first");
            thread::sleep(Duration::from_millis(1));
        }
        release_first.send(()).unwrap();
        assert_eq!(first.join().unwrap().as_deref(), Some("a"));
        assert_eq!(r.current().as_deref(), Some("a"), "the first one cached, though another had started since");
        assert_eq!(second.join().unwrap().as_deref(), Some("a"));
        assert_eq!(r.current().as_deref(), Some("a"));
        assert_eq!(r.take_outcomes().len(), 1, "overlapping callers share one probe");
    }

    /// A server that reads each request and hangs up without an answer. Counts the requests.
    fn hangs_up() -> (String, Arc<AtomicUsize>) {
        use std::io::{BufRead, Read};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let n = Arc::new(AtomicUsize::new(0));
        let k = n.clone();
        thread::spawn(move || {
            for s in l.incoming() {
                let Ok(s) = s else { continue };
                k.fetch_add(1, Ordering::SeqCst);
                let mut r = std::io::BufReader::new(s);
                let mut len = 0;
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                }
                let _ = r.read_exact(&mut vec![0u8; len]);
            }
        });
        (base, n)
    }

    fn client_at(base: &str) -> Client {
        let r = Resolver::new(vec![base.to_string()], Duration::from_secs(60), Arc::new(|_: &str| true));
        Client::with_resolver(r, "t")
    }

    #[test]
    fn prep_and_schedule_reuse_the_approved_receipt() {
        use std::io::{BufRead, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let client = client_at(&format!("http://{}", listener.local_addr().unwrap()));
        let server = thread::spawn(move || {
            for stream in listener.incoming().take(8) {
                let mut stream = stream.unwrap();
                let mut reader = std::io::BufReader::new(&stream);
                let headers: Vec<_> = reader
                    .by_ref()
                    .lines()
                    .map(|l| l.unwrap().to_ascii_lowercase())
                    .take_while(|l| !l.is_empty())
                    .collect();
                if let Some(size) = headers.iter().find_map(|l| l.strip_prefix("content-length:")) {
                    reader.read_exact(&mut vec![0; size.trim().parse().unwrap()]).unwrap();
                }
                let action = headers[0].starts_with("post /api/action ");
                let expected = if action {
                    "x-request-id: 0123456789abcdef0123456789abcdee"
                } else if headers[0].starts_with("post /api/prep ") {
                    "x-request-id: 0123456789abcdef0123456789abcdef"
                } else if headers[0].starts_with("post /api/later ") {
                    "x-request-id: 0123456789abcdef0000000000000000"
                } else {
                    "x-request-id: fedcba9876543210fedcba9876543210"
                };
                assert!(headers.iter().any(|l| l == expected));
                let reply = if action {
                    r#"{"ok":true,"job":"stop-1"}"#
                } else if headers[0].starts_with("post /api/prep ") {
                    r#"{"ok":true}"#
                } else if headers[0].starts_with("post /api/later ") {
                    r#"{"ok":true,"items":[]}"#
                } else {
                    r#"{"ok":true,"schedules":[]}"#
                };
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
            }
        });
        let req = crate::prep::PrepRunRequest {
            op: "run".into(),
            machine: "desk".into(),
            folder: "app".into(),
            approved: true,
            plan_hash: "a".repeat(64),
            approved_commands: vec![],
            copy_from: None,
        };
        for _ in 0..2 {
            assert!(client.prep_run(&req, "0123456789abcdef0123456789abcdef").unwrap().ok);
            let stop = serde_json::json!({"verb":"stop","machine":"desk","sid":"a","when":"idle"});
            let result = client.desktop_action(&stop, "0123456789abcdef0123456789abcdee").unwrap();
            assert_eq!(result.as_deref(), Some("stop-1"));
            let retry = serde_json::json!({"op":"retry","id":"q-1"});
            client.later_receipt(&retry, Some("0123456789abcdef0000000000000000")).unwrap();
            client.schedules_receipt(&serde_json::json!({"op":"create"}), "fedcba9876543210fedcba9876543210").unwrap();
        }
        server.join().unwrap();
    }

    #[test]
    fn undo_does_not_follow_a_changed_server() {
        let (original, old_calls) = hangs_up();
        let (current, new_calls) = hangs_up();
        let client = client_at(&current);
        let body = serde_json::json!({"op": "restore_label", "machine": "desk", "expected": "New", "label": "Old"});
        assert!(client.machines_edit_at(&original, &body).is_err());
        assert_eq!(old_calls.load(Ordering::SeqCst), 1);
        assert_eq!(new_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn device_rename_at_pinned_base_does_not_follow_a_changed_server() {
        let (original, old_calls) = hangs_up();
        let (current, new_calls) = hangs_up();
        let client = client_at(&current);
        assert!(client.keys_devices_at(&original).is_err());
        assert!(client.rename_phone_at(&original, "dev-1", "Phone").is_err());
        assert_eq!(old_calls.load(Ordering::SeqCst), 2);
        assert_eq!(new_calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_post_that_may_have_arrived_is_not_sent_again() {
        let (base, n) = hangs_up();
        let client = client_at(&base);
        assert!(matches!(client.new_session(&NewRequest::default()), Err(CoreError::Unreachable)));
        assert_eq!(n.load(Ordering::SeqCst), 1, "one new chat, not two");
        assert_eq!(client.summary().err(), Some(CoreError::Unreachable));
        assert_eq!(n.load(Ordering::SeqCst), 3, "a GET is still asked again");
    }

    #[test]
    fn a_lost_library_reply_does_not_repeat_the_change() {
        let (base, n) = hangs_up();
        let body = serde_json::json!({"tool": "example", "version": 2});
        assert_eq!(client_at(&base).library_post("rollback", &body), Err(CoreError::Unreachable));
        assert_eq!(n.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_network_error_reading_a_post_reply_is_too_late_to_retry() {
        let client = client_at("unused");
        let calls = AtomicUsize::new(0);
        let result = client.with_base::<()>(|_| {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(reply_failed(&ureq::Error::Io(std::io::ErrorKind::NetworkUnreachable.into())))
        });
        assert_eq!(result, Err(CoreError::Unreachable));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn set_prefs_rereads_after_lost_reply_and_only_errors_when_not_saved() {
        use std::io::{BufRead, Read, Write};
        // Stand-in server: drops the connection after POST /api/prefs (simulating lost reply), answers GET /api/prefs.
        let run = |live_json: &'static str, drop_get: bool| {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", l.local_addr().unwrap());
            let gets = Arc::new(AtomicUsize::new(0));
            let g = gets.clone();
            thread::spawn(move || {
                for s in l.incoming() {
                    let Ok(mut s) = s else { continue };
                    let mut r = std::io::BufReader::new(s.try_clone().unwrap());
                    let mut first = String::new();
                    if r.read_line(&mut first).unwrap_or(0) == 0 {
                        continue;
                    }
                    let mut len = 0;
                    loop {
                        let mut line = String::new();
                        if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                            break;
                        }
                        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                            len = v.trim().parse().unwrap_or(0);
                        }
                    }
                    let _ = r.read_exact(&mut vec![0u8; len]);
                    if first.starts_with("POST /api/prefs") {
                        continue; // hang up without replying
                    }
                    if first.starts_with("GET /api/prefs") {
                        g.fetch_add(1, Ordering::SeqCst);
                        if !drop_get {
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                live_json.len(),
                                live_json
                            );
                            let _ = s.write_all(resp.as_bytes());
                        }
                    }
                }
            });
            (base, gets)
        };

        // 1) Server saved the setting before reply dropped -> Ok(()), works for plain switches, notify array, options array
        let (base, gets) = run(
            r#"{"antigravity": true, "notify": [{"key": "ask", "on": true}], "options": [{"key": "ai_chat_names", "on": true}]}"#,
            false,
        );
        let client = client_at(&base);
        assert_eq!(client.set_prefs(&serde_json::json!({"antigravity": true})), Ok(()));
        assert_eq!(client.set_prefs(&serde_json::json!({"notify": {"ask": true}})), Ok(()));
        assert_eq!(client.set_prefs(&serde_json::json!({"ai_chat_names": true})), Ok(()));
        assert_eq!(gets.load(Ordering::SeqCst), 3);

        // 2) Server really still has the old value -> error stays
        let (base2, gets2) = run(r#"{"antigravity": false}"#, false);
        assert_eq!(client_at(&base2).set_prefs(&serde_json::json!({"antigravity": true})), Err(CoreError::Unreachable));
        assert_eq!(gets2.load(Ordering::SeqCst), 1);

        // 3) Server cannot be reached at all -> error stays
        let (base3, _) = run("{}", true);
        assert_eq!(client_at(&base3).set_prefs(&serde_json::json!({"antigravity": true})), Err(CoreError::Unreachable));
    }

    #[test]
    fn a_pull_request_that_was_not_opened_says_why_and_is_not_sent_again() {
        use crate::changes::Opened;
        use std::io::{Read, Write};
        let (base, n) = hangs_up();
        let body = serde_json::json!({"title": "Round down"});
        assert!(matches!(client_at(&base).open_pull(&body), Err(CoreError::Unreachable)));
        assert_eq!(n.load(Ordering::SeqCst), 1);
        let answer = |status: &'static str, body: &'static str| {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", l.local_addr().unwrap());
            let t = thread::spawn(move || {
                let (mut s, _) = l.accept().unwrap();
                let mut got = String::new();
                while !got.contains("Round down") {
                    let mut b = [0u8; 4096];
                    let n = s.read(&mut b).unwrap();
                    got.push_str(&String::from_utf8_lossy(&b[..n]));
                }
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                s.write_all((head + body).as_bytes()).unwrap();
            });
            let r = client_at(&base).open_pull(&serde_json::json!({"title": "Round down"}));
            t.join().unwrap();
            r
        };
        let look = r#"{"ok":false,"error":"The branch is at another commit now.","need":"look"}"#;
        assert_eq!(answer("409 Conflict", look), Ok(Opened::Look("The branch is at another commit now.".into())));
        let going = r#"{"ok":false,"error":"That pull request is already being opened."}"#;
        assert!(matches!(answer("409 Conflict", going), Err(CoreError::Server { status: 409, .. })));
        assert!(matches!(answer("200 OK", r#"{"ok":true,"opened":true}"#), Err(CoreError::Bad(_))));
        let done = r#"{"ok":true,"existed":true,"pr":{"number":4,"url":"https://github.com/ada/shop/pull/4"}}"#;
        assert!(matches!(answer("200 OK", done), Ok(Opened::Pr { existed: true, pr }) if pr.number == 4));
    }

    fn gz(b: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(b).unwrap();
        e.finish().unwrap()
    }

    #[test]
    fn a_packed_answer_is_read_like_a_plain_one() {
        use std::io::{Read, Write};
        for packed in [true, false] {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", l.local_addr().unwrap());
            let asked = thread::spawn(move || {
                let (mut s, _) = l.accept().unwrap();
                let mut head = [0u8; 4096];
                let n = s.read(&mut head).unwrap();
                let plain = br#"{"ok":true,"n":7}"#;
                let (body, more) =
                    if packed { (gz(plain), "Content-Encoding: gzip\r\n") } else { (plain.to_vec(), "") };
                let start =
                    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{more}Connection: close\r\n\r\n", body.len());
                s.write_all(start.as_bytes()).unwrap();
                s.write_all(&body).unwrap();
                String::from_utf8_lossy(&head[..n]).to_lowercase()
            });
            let got: serde_json::Value = client_at(&base).get_json("/api/sessions").unwrap();
            assert_eq!(got["n"], 7);
            assert!(asked.join().unwrap().contains("accept-encoding: gzip\r\n"));
        }
    }

    #[test]
    fn a_small_answer_that_unpacks_to_a_huge_one_is_refused() {
        let zeros = gz(&vec![0u8; 3_000_000]);
        assert!(zeros.len() < 20_000);
        assert_eq!(unpack(&zeros, 3_000_000).unwrap().len(), 3_000_000);
        assert_eq!(unpack(&zeros, 2_999_999), Err(CoreError::Bad("The server's answer was too big to read.".into())));
        assert!(matches!(unpack(&zeros[..zeros.len() / 2], 3_000_000), Err(CoreError::Bad(_))), "cut off");
        assert!(matches!(unpack(b"{}", 100), Err(CoreError::Bad(_))));
    }

    #[test]
    fn a_silent_live_stream_is_dropped() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let (closed_tx, closed_rx) = mpsc::channel::<String>();
        thread::spawn(move || {
            let Ok((mut s, _)) = l.accept() else { return };
            let mut asked = [0u8; 4096];
            let n = s.read(&mut asked).unwrap_or(0);
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
            let _ = s.write_all(format!("{head}event: hello\ndata: {{\"v\": 7}}\n\n").as_bytes());
            // Then nothing, and the connection stays open: a link that died without a word. The next read here
            // ends when the other side hangs up.
            let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
            if matches!(s.read(&mut [0u8; 16]), Ok(0)) {
                let _ = closed_tx.send(String::from_utf8_lossy(&asked[..n]).into_owned());
            }
        });
        let client = client_at(&base);
        let mut heard = Vec::new();
        let t = Instant::now();
        let res = client.stream_idle(Duration::from_millis(300), |v| {
            heard.push(v);
            true
        });
        assert_eq!(res, Err(CoreError::Unreachable), "given up, so the caller opens it again");
        assert_eq!(heard, vec![7]);
        assert!(t.elapsed() < Duration::from_secs(3), "waited {:?}", t.elapsed());
        // Giving up hangs up at once: nothing stays behind reading the dead link.
        let asked = closed_rx.recv_timeout(Duration::from_secs(2)).expect("the socket was closed");
        assert!(asked.starts_with("GET /api/stream HTTP/1.1\r\n"), "{asked}");
        assert!(asked.contains(&format!("\r\nHost: {}\r\n", base.trim_start_matches("http://"))), "{asked}");
        assert!(asked.contains("\r\nX-Switchboard: 1\r\n") && asked.ends_with("\r\n\r\n"), "{asked}");
    }

    #[test]
    fn a_live_stream_is_read_to_its_end_plain_or_in_chunks() {
        use std::io::{Read, Write};
        let serve = |body: &'static str, extra: &'static str| {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", l.local_addr().unwrap());
            thread::spawn(move || {
                let Ok((mut s, _)) = l.accept() else { return };
                let _ = s.read(&mut [0u8; 4096]);
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\n{extra}Connection: close\r\n\r\n{body}").as_bytes());
            });
            base
        };
        let hear = |base: &str| {
            let mut heard = Vec::new();
            let res = client_at(base).stream_idle(Duration::from_secs(2), |v| {
                heard.push(v);
                true
            });
            (res, heard)
        };
        let plain = "retry: 2000\nevent: hello\ndata: {\"v\": 3}\n\n: beat\n\nevent: change\ndata: {\"v\": 4}\n\n";
        assert_eq!(hear(&serve(plain, "")), (Ok(()), vec![3, 4]));
        // The same split across chunks, one of them in the middle of a line.
        let chunked = "15\r\nevent: hello\ndata: {\"\r\n8\r\nv\": 3}\n\n\r\nf\r\ndata: {\"v\": 4}\n\r\n0\r\n\r\n";
        assert_eq!(hear(&serve(chunked, "Transfer-Encoding: chunked\r\n")), (Ok(()), vec![3, 4]));
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        thread::spawn(move || {
            let Ok((mut s, _)) = l.accept() else { return };
            let _ = s.read(&mut [0u8; 4096]);
            let _ = s.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 2\r\n\r\n{}");
        });
        assert_eq!(hear(&base).0, Err(CoreError::Bad("The live stream answered 503.".into())));
    }

    /// A server that reads each request and answers `{"ok":true}` only after `wait`. Counts the requests.
    fn answers_late(wait: Duration) -> (String, Arc<AtomicUsize>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let n = Arc::new(AtomicUsize::new(0));
        let k = n.clone();
        thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                k.fetch_add(1, Ordering::SeqCst);
                thread::spawn(move || {
                    let _ = s.read(&mut [0u8; 4096]);
                    thread::sleep(wait);
                    let _ =
                        s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}");
                });
            }
        });
        (base, n)
    }

    /// Yes is the first of the question's two options and no the second. A yes that started nothing says why.
    #[test]
    fn an_answer_about_a_sub_chat_goes_out_as_its_option() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let mut got = String::new();
                let mut buf = [0u8; 4096];
                loop {
                    let n = s.read(&mut buf).unwrap_or(0);
                    got.push_str(&String::from_utf8_lossy(&buf[..n]).split_whitespace().collect::<String>());
                    if n == 0 || !got.starts_with("POST") || got.ends_with('}') {
                        break;
                    }
                }
                let yes = got.contains(r#""pick":[0]"#) && got.contains("/api/answer") && got.contains(r#""id":"q-1""#);
                let body = if yes { r#"{"ok":true,"note":"Tower is off."}"# } else { r#"{"ok":true}"# };
                let len = body.len();
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n{body}");
            }
        });
        let c = client_at(&base);
        assert_eq!(c.answer_start("studio", "s1", "q-1", true), Ok(Some("Tower is off.".into())));
        assert_eq!(c.answer_start("studio", "s1", "q-1", false), Ok(None));
    }

    #[test]
    fn a_slow_answer_is_a_timeout_not_an_unreachable_server() {
        let (base, n) = answers_late(Duration::from_millis(1500));
        let mut client = client_at(&base);
        (client.quick, client.patient) = (Duration::from_millis(300), Duration::from_millis(300));
        assert_eq!(client.resolver.resolve().as_deref(), Some(base.as_str()));
        // A read: asked once, and the server stays the one in use.
        assert_eq!(client.summary().err(), Some(CoreError::Timeout));
        assert_eq!(n.load(Ordering::SeqCst), 1, "a slow answer is not asked for twice");
        assert_eq!(client.resolver.current().as_deref(), Some(base.as_str()), "the address is fine");
        // An action: the same, and it says it may still be going through.
        let e = client.setup_fix("studio", "hooks").unwrap_err();
        assert_eq!(e, CoreError::Timeout);
        assert!(e.to_string().contains("may still be working"), "{e}");
        assert_eq!(n.load(Ordering::SeqCst), 2);
        // What the server has to ask a machine for gets the longer wait.
        client.patient = Duration::from_secs(5);
        assert!(client.setup_fix("studio", "hooks").is_ok(), "waited for the machine's answer");
        assert_eq!(client.summary().err(), Some(CoreError::Timeout), "the board's own polls stay quick");
    }

    #[test]
    fn only_the_servers_own_answers_are_quick() {
        for p in ["/api/sessions", "/api/summary", "/api/prefs", "/api/server", "/api/server/logs?part=hub&lines=5"] {
            assert!(quick_path(p), "{p}");
        }
        for p in [
            "/api/summary/studio/abc",
            "/api/files/studio?folder=",
            "/api/setup_fix",
            "/api/action",
            "/api/new",
            "/api/folders/studio",
            "/api/serverless",
            "/api/server/login",
            "/api/server/restart",
            "/api/server/update",
        ] {
            assert!(!quick_path(p), "{p}");
        }
        assert!(PATIENT > Duration::from_secs(60), "longer than the server's longest wait for a machine");
    }

    #[test]
    fn typed_addresses_become_base_urls() {
        assert_eq!(normalize_base("192.0.2.10").as_deref(), Some("http://192.0.2.10:8130"));
        assert_eq!(normalize_base(" 192.0.2.10:8130/ ").as_deref(), Some("http://192.0.2.10:8130"));
        assert_eq!(normalize_base("studio.local:9000").as_deref(), Some("http://studio.local:9000"));
        assert_eq!(normalize_base("HTTP://studio.local:8130").as_deref(), Some("http://studio.local:8130"));
        // A pasted link: only the host and port are the address.
        assert_eq!(normalize_base("http://studio.local:8130/#board").as_deref(), Some("http://studio.local:8130"));
        assert_eq!(normalize_base("studio.local/api/summary?x=1").as_deref(), Some("http://studio.local:8130"));
        // IPv6, with or without brackets and a port.
        assert_eq!(normalize_base("[fd7a:115c:a1e0::1]:9000").as_deref(), Some("http://[fd7a:115c:a1e0::1]:9000"));
        assert_eq!(normalize_base("http://[::1]/").as_deref(), Some("http://[::1]:8130"));
        assert_eq!(normalize_base("FD7A:115C:A1E0::1").as_deref(), Some("http://[fd7a:115c:a1e0::1]:8130"));
        // The apps have no TLS: an https address is refused with its own words, not saved to fail forever.
        assert_eq!(parse_base("https://sb.example.com"), Err(BadAddress::Https));
        assert_eq!(parse_base("HTTPS://sb.example.com:8443/x"), Err(BadAddress::Https));
        assert!(BadAddress::Https.says().contains("http://"));
        let bad = ["", "   ", "ftp://x", "a b", "host:port", "host:0", "http://", "you@x", "[::1", "[::1]x", "[x]:1"];
        for bad in bad {
            assert_eq!(parse_base(bad), Err(BadAddress::NotOne), "{bad}");
        }
        assert!(is_lan("http://10.0.0.5:8130") && is_lan("http://studio.local:8130"));
        assert!(!is_lan("http://100.64.0.10:8130"));
        assert_eq!(probe_timeout("http://10.0.0.5:8130"), Duration::from_millis(2500));
    }

    #[test]
    fn errors_read_like_the_web_app() {
        assert_eq!(
            check(400, br#"{"ok":false,"error":"Name contains a control"}"#).unwrap_err().to_string(),
            "Name contains a control"
        );
        assert_eq!(
            check(400, br#"{"ok":false,"error":"bad session id"}"#),
            Err(CoreError::Server { status: 400, message: "bad session id".into() })
        );
        assert_eq!(
            check(500, b"oops"),
            Err(CoreError::Server {
                status: 500,
                message: "The request failed with status 500. Check your connection and try again.".into()
            })
        );
        assert_eq!(
            check(200, br#"{"ok":false,"error":"machine is offline"}"#).unwrap_err().to_string(),
            "machine is offline"
        );
        assert_eq!(
            check(400, br#"{"ok":false,"error":"Offline: Work.","offline":["work"]}"#),
            Err(CoreError::Server { status: 400, message: "Offline: Work.".into() })
        );
        assert!(check(200, br#"{"ok":true}"#).is_ok());
        assert_eq!(enc("a b/c"), "a%20b%2Fc");
    }

    #[test]
    fn a_start_sends_tools_only_when_there_are_some() {
        let mut r = NewRequest {
            machine: "studio".into(),
            folder: "x".into(),
            prompt: "hi".into(),
            mode: "normal".into(),
            ..Default::default()
        };
        let plain = serde_json::to_value(&r).unwrap();
        assert!(plain.get("tools").is_none());
        r.tools = Tools::Pick(vec!["web-fetch".into()]);
        assert_eq!(serde_json::to_value(&r).unwrap()["tools"], serde_json::json!(["web-fetch"]));
        r.tools = Tools::Auto;
        assert_eq!(serde_json::to_value(&r).unwrap()["tools"], serde_json::json!("auto"));
        // Pick with nothing picked still says so to a server that knows Auto.
        r.tools = Tools::Pick(vec![]);
        assert_eq!(serde_json::to_value(&r).unwrap()["tools"], serde_json::json!([]));
    }

    #[test]
    fn a_codex_start_sends_its_agent_and_options_only() {
        let mut r =
            NewRequest { machine: "studio".into(), folder: "x".into(), mode: "normal".into(), ..Default::default() };
        let plain = serde_json::to_value(&r).unwrap();
        assert!(plain.get("agent").is_none() && plain.get("codex").is_none());
        r.agent = Some("codex".into());
        r.codex = Some(CodexOptions { model: None, effort: Some("high".into()), ..Default::default() });
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["agent"], "codex");
        assert_eq!(v["codex"], serde_json::json!({"effort": "high"}));
    }

    #[test]
    fn another_chat_in_the_folder_is_named() {
        let body = br#"{"ok": false, "error": "B works there.", "need": "other_chat", "other": {"machine": "studio", "sid": "b2"}}"#;
        match check(409, body) {
            Err(CoreError::OtherChat { message, key }) => {
                assert_eq!((message.as_str(), key.as_str()), ("B works there.", "studio:b2"))
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_folder_claude_was_never_let_into_is_its_own_error() {
        let body =
            br#"{"ok": false, "error": "Claude hasn't worked in ~/Documents/site yet. Allow it to start a chat there.",
            "need": "trust", "folder_shown": "~/Documents/site", "declined": false}"#;
        match check(409, body) {
            Err(CoreError::Trust { message, folder_shown, declined, own }) => {
                assert_eq!(folder_shown, "~/Documents/site");
                assert!(!declined && own.is_none());
                assert!(message.starts_with("Claude hasn't worked in"));
            }
            other => panic!("expected Trust, got {other:?}"),
        }
        let said_no = br#"{"ok": false, "error": "You said no", "need": "trust", "folder_shown": "@Data/work", "declined": true}"#;
        assert!(matches!(check(409, said_no), Err(CoreError::Trust { declined: true, .. })));
        let own = br#"{"ok": false, "error": "x", "need": "trust", "folder_shown": "code/site", "own": "changed"}"#;
        assert!(matches!(check(409, own), Err(CoreError::Trust { own: Some(o), .. }) if o == "changed"));
        // Only the words: still a trust question.
        let bare = br#"{"ok": false, "need": "trust", "folder_shown": "~/x"}"#;
        let e = check(409, bare).unwrap_err();
        assert_eq!(
            e.to_string(),
            "Claude Code needs permission to work in ~/x. Review the folder before allowing access."
        );
        // A plain 409 (an old agent) stays a server error.
        let old =
            br#"{"ok": false, "error": "Update Switchboard on Studio to start chats outside its Claude folder."}"#;
        assert!(matches!(check(409, old), Err(CoreError::Server { status: 409, .. })));
    }

    #[test]
    fn trust_is_sent_only_once_the_user_said_yes() {
        let mut r = NewRequest { machine: "studio".into(), folder: "~/Documents/site".into(), ..Default::default() };
        assert!(serde_json::to_value(&r).unwrap().get("trust").is_none());
        r.trust = true;
        assert_eq!(serde_json::to_value(&r).unwrap()["trust"], serde_json::json!(true));
        let mut c = ContinueRequest {
            machine: "studio".into(),
            sid: "s".into(),
            to: "laptop".into(),
            folder: "~/Documents/site".into(),
            ..Default::default()
        };
        assert!(serde_json::to_value(&c).unwrap().get("trust").is_none());
        assert!(serde_json::to_value(&c).unwrap().get("mode").is_none());
        assert!(serde_json::to_value(&c).unwrap().get("preview").is_none());
        assert!(serde_json::to_value(&c).unwrap().get("carry_work").is_none());
        assert!(serde_json::to_value(&c).unwrap().get("request_id").is_none());
        c.trust = true;
        c.mode = Some("whole".into());
        c.carry_work = true;
        c.allow_ignored = vec!["local.txt".into()];
        assert_eq!(serde_json::to_value(&c).unwrap()["allow_ignored"], serde_json::json!(["local.txt"]));
        c.request_id = Some("move-12345678".into());
        assert_eq!(serde_json::to_value(&c).unwrap()["trust"], serde_json::json!(true));
        assert_eq!(serde_json::to_value(&c).unwrap()["mode"], serde_json::json!("whole"));
        assert_eq!(serde_json::to_value(&c).unwrap()["carry_work"], serde_json::json!(true));
        assert_eq!(serde_json::to_value(&c).unwrap()["request_id"], serde_json::json!("move-12345678"));
    }
}
