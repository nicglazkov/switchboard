//! Keys in the helper: this computer's endpoint, and what it carries.
//!
//! Nothing here runs unless it is turned on. What turns it on, read again every few seconds:
//!
//! - **home**: the server's settings on this computer (`server.json`) say `"keys": "both"` or `"only"`. The
//!   helper then takes tunnels from paired devices and passes them to the server and the hub on this computer,
//!   pairs new devices, and asks the computers the hub already lists to switch to keys.
//! - **member**: `node.json` names a home computer (`home`), which pairing or home's request wrote. The helper
//!   then keeps a tunnel to home, opens two ports on this computer that lead to home's server and hub, and
//!   carries its own hub link through the tunnel.
//! - neither: off. No key is made, no port is opened, nothing is dialled. Home wins when both are true.
//!
//! One process at a time may use this computer's key: it holds `keys.lock` (next to node.json) while it does.
//! One that waits for it holds `keys-next.lock`, and goes on holding that until it has reached home with the key.
//! That is how a helper an update replaced, which on Windows keeps running, knows how the new one is doing: it lets
//! go of the key when the new one waits for it, and leaves once the new one has reached home (`step_aside`). A new
//! one that can't start keys, or reaches nobody, gives the key back (`give_back`).

use crate::link::log;
use crate::own::{self, Surface};
use crate::{HomeConfig, NodeConfig};
use sb_core::durable::{Bak, Store};
use sb_link::code::{PairInput, PairLink, ShortCode, valid_relay};
use sb_link::control::{
    DeviceRow, ForwardRow, HomeRow, PairNew, RelayRow, RosterRow, Status, UpdateRow, resolve_relay,
};
use sb_link::endpoint::{Clocks, LinkEndpoint, Nobody, Options, OwnIncoming, PairIncoming, Peer, Tunnel};
use sb_link::identity::{DeviceId, DeviceKey, Found};
use sb_link::paired::{Device, Kind, Paired, Via};
use sb_link::pairing::{self, About, Binding, Grant, Offers, PairError, Request, Secret, Select, Welcome};
use sb_link::reach::Others;
use sb_link::roster::{
    self, Blocks, Body, Claim, Envelope, Restore, Roster, RosterCache, RosterDevice, RosterError, RosterGate,
};
use sb_link::standin::{self, StandIn};
use sb_link::tunnel::{Target, Targets};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// The relay this build offers for explicit selection. Empty: unavailable.
pub const BUILT_IN_RELAY: &str = match option_env!("SB_RELAY_DEFAULT") {
    Some(r) => r,
    None => "",
};

/// `s` with a capital in front and a full stop behind it.
fn sentence(s: &str) -> String {
    let mut c = s.chars();
    let first = c.next().map(|f| f.to_uppercase().to_string()).unwrap_or_default();
    format!("{first}{}{}", c.as_str(), if s.ends_with('.') { "" } else { "." })
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// This computer's clock, for everything the lists of devices are dated and judged by. A test can set it wrong.
#[derive(Clone, Default)]
struct Clock(#[cfg(test)] Arc<std::sync::atomic::AtomicI64>);

impl Clock {
    fn now(&self) -> u64 {
        #[cfg(test)]
        return unix_now().saturating_add_signed(self.0.load(Ordering::SeqCst));
        #[cfg(not(test))]
        unix_now()
    }
}

/// The files keys use.
#[derive(Debug, Clone)]
pub struct Places {
    /// node.json.
    pub config: PathBuf,
    /// This computer's key: device.key next to node.json.
    pub key: PathBuf,
    /// Held by the one process that is using the key: keys.lock next to node.json.
    pub lock: PathBuf,
    /// Held by a process that waits for the key, until it works there: keys-next.lock next to node.json.
    pub next: PathBuf,
    /// Home's list of paired devices.
    pub paired: PathBuf,
    /// The server's settings, read for "keys" and never written.
    pub server_json: PathBuf,
    /// The home computer's signed list of devices, as this computer last took it (home: as it last signed it):
    /// roster.json next to node.json.
    pub roster: PathBuf,
    /// The devices this computer refuses although the list names them: blocked.json next to node.json.
    pub blocked: PathBuf,
    /// The port this computer listens on for the others (port.rs): node-port.json next to node.json.
    pub port: PathBuf,
    /// Home: the two numbers the list is signed with, roster-state.json next to the paired list.
    pub roster_state: PathBuf,
}

impl Places {
    pub fn new(config: &Path, home: &Path, env: &dyn Fn(&str) -> Option<String>) -> Places {
        // The paired list: a variable for one file, else the folder the server was given, else the user's
        // folder. The list's two numbers live beside it; the signed list and the blocks live beside node.json,
        // so every one of them follows the same folder rules.
        let paired = env("SWITCHBOARD_PAIRED")
            .or_else(|| env("SWITCHBOARD_STATE_DIR").map(|d| format!("{d}/paired.json")))
            .map(PathBuf::from)
            .unwrap_or_else(|| sb_link::paired::paired_path(home));
        Places {
            config: config.to_path_buf(),
            key: config.with_file_name("device.key"),
            lock: config.with_file_name("keys.lock"),
            next: config.with_file_name("keys-next.lock"),
            roster: config.with_file_name("roster.json"),
            blocked: config.with_file_name("blocked.json"),
            port: config.with_file_name("node-port.json"),
            roster_state: paired.with_file_name("roster-state.json"),
            paired,
            server_json: env("SWITCHBOARD_SERVER_JSON")
                .map(PathBuf::from)
                .unwrap_or_else(|| sb_hub::config::config_dir(home, env).join("server.json")),
        }
    }
}

/// The line home's log gets when a device is removed.
pub(crate) fn removed_line(device: Option<&sb_link::paired::Device>, id: &DeviceId) -> String {
    let name = device.map(|d| d.name.trim()).filter(|n| !n.is_empty()).unwrap_or("a device");
    let machine = device.and_then(|d| d.machine.as_deref()).map(|m| format!(", the computer {m}")).unwrap_or_default();
    format!("keys: removed {name} ({}){machine}: it is refused from now on", id.short())
}

/// What came of removing a device: all of it, or the hub still has to forget the computer's token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removed {
    Done,
    Waiting,
}

/// What `status` says about a removal the hub has not heard of yet.
pub fn removing_line(name: &str) -> String {
    format!(
        "{name} is removed and its key no longer works, but the hub hasn't forgotten it yet. This finishes by \
         itself when the hub answers."
    )
}

/// The addresses keys use, all on this computer.
#[derive(Debug, Clone)]
pub struct Ports {
    /// The control API.
    pub control: SocketAddr,
    /// Home: where a tunnel's "api" and "hub" streams go. `api_target` and `hub` are what they are without a
    /// ports.json: `server_now` and `hub_now` say where the two are.
    pub api_target: SocketAddr,
    pub hub_target: SocketAddr,
    /// Member: the ports that lead to home's server and hub. None: not opened.
    pub api_forward: Option<SocketAddr>,
    pub hub_forward: Option<SocketAddr>,
    /// Home: the hub's own address, for the routes it answers this computer only.
    pub hub: SocketAddr,
    /// One UDP address for the endpoint instead of every interface.
    pub bind: Option<SocketAddr>,
    /// Home: the folder with the ports.json that says which ports the server and the hub have, each unless the
    /// environment gave its address. It is read each time, so a home computer that changes its ports keeps its devices.
    /// The port the devices call is another matter, and stays (node-port.json, port.rs).
    pub server_in: Option<PathBuf>,
    pub hub_in: Option<PathBuf>,
    /// Member: how long the home computer may be out of reach before this computer's two ports answer
    /// without it.
    pub away_after: Duration,
}

fn local(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

/// An address on this computer, from "127.0.0.1:8137" or "http://127.0.0.1:8137".
fn loopback_addr(name: &str, v: &str) -> Result<SocketAddr, String> {
    let t = v.trim().trim_start_matches("http://").trim_end_matches('/');
    let a: SocketAddr = t.parse().map_err(|_| format!("{name}: {v} isn't an address like 127.0.0.1:8137"))?;
    if !a.ip().to_canonical().is_loopback() {
        return Err(format!("{name}: {v} isn't on this computer (use 127.0.0.1 and a port)"));
    }
    Ok(a)
}

impl Ports {
    pub fn new(env: &dyn Fn(&str) -> Option<String>) -> Result<Ports, String> {
        let at = |name: &str, default: u16| match env(name) {
            Some(v) => loopback_addr(name, &v),
            None => Ok(local(default)),
        };
        let forward = |name: &str, default: u16| match env(name) {
            Some(v) if v.trim() == "off" => Ok(None),
            Some(v) => loopback_addr(name, &v).map(Some),
            None => Ok(Some(local(default))),
        };
        let kept = |name: &str| env(name).is_none().then(|| sb_hub::config::config_dir(&crate::home(), env));
        let ports = Ports {
            server_in: kept("SWITCHBOARD_NODE_API_TARGET"),
            hub_in: kept("SWITCHBOARD_NODE_HUB"),
            control: at("SWITCHBOARD_NODE_CONTROL", sb_link::control::PORT)?,
            api_target: at("SWITCHBOARD_NODE_API_TARGET", 8130)?,
            hub_target: at("SWITCHBOARD_NODE_HUB_TARGET", sb_hub::config::TUNNEL_PORT)?,
            api_forward: forward("SWITCHBOARD_NODE_API_FORWARD", 8130)?,
            hub_forward: forward("SWITCHBOARD_NODE_HUB_FORWARD", 8132)?,
            hub: at("SWITCHBOARD_NODE_HUB", sb_hub::config::PORT)?,
            bind: match env("SWITCHBOARD_NODE_BIND") {
                Some(v) => Some(v.trim().parse().map_err(|_| format!("SWITCHBOARD_NODE_BIND: {v} isn't an address"))?),
                None => None,
            },
            away_after: match env("SWITCHBOARD_NODE_AWAY_AFTER") {
                Some(v) => Duration::from_secs(
                    v.trim()
                        .parse::<u64>()
                        .ok()
                        .filter(|s| (1..=3600).contains(s))
                        .ok_or_else(|| format!("SWITCHBOARD_NODE_AWAY_AFTER: {v} isn't a number of seconds"))?,
                ),
                None => standin::AWAY_AFTER,
            },
        };
        // What comes out of a tunnel goes to the hub's tunnel listener, which has none of the routes the hub
        // keeps for this computer. Never to the hub's main port.
        if ports.hub_target == ports.hub_now() || ports.hub_target.port() == sb_hub::config::PORT {
            return Err(format!(
                "SWITCHBOARD_NODE_HUB_TARGET: {} is the hub's own port. Tunnels go to its tunnel listener ({}).",
                ports.hub_target,
                sb_hub::config::TUNNEL_PORT
            ));
        }
        Ok(ports)
    }

    /// Home: the server's address.
    pub fn server_now(&self) -> SocketAddr {
        self.server_in.as_deref().and_then(sb_core::ports::kept).map_or(self.api_target, |p| local(p[0]))
    }

    /// Home: the hub's.
    pub fn hub_now(&self) -> SocketAddr {
        self.hub_in.as_deref().and_then(sb_core::ports::kept).map_or(self.hub, |p| local(p[2]))
    }
}

/// "keys" in the server's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Both,
    Only,
}

/// "keys" from the server's settings, read exactly as the hub reads it (sb-hub config.rs `read_keys`): no file is
/// `Off`; a file that does not read falls back to its copy; and with no good copy, or a value nobody knows, it
/// is `Only`.
pub fn read_mode(path: &Path) -> Mode {
    match sb_hub::config::read_keys(path).keys {
        sb_hub::config::Keys::Off => Mode::Off,
        sb_hub::config::Keys::Both => Mode::Both,
        sb_hub::config::Keys::Only => Mode::Only,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Role {
    Off,
    Home,
    Member(HomeConfig),
}

/// The rule: the server's settings on this computer turn keys on, so this is home; else a home named in
/// node.json makes this a member; else keys are off.
pub fn role_of(mode: Mode, cfg: Option<&NodeConfig>) -> Role {
    if mode != Mode::Off {
        return Role::Home;
    }
    match cfg.and_then(|c| c.home.clone()) {
        Some(h) => Role::Member(h),
        None => Role::Off,
    }
}

/// True when an error is a Mac refusing this program the local network: connections to addresses on the LAN
/// then fail with "No route to host" although the network is fine.
pub fn local_network_off(os: &str, error: &str) -> bool {
    os == "macos" && (error.contains("No route to host") || error.contains("os error 65"))
}

/// Why something was turned down: `kind` is one word for a program to act on, `text` is for the person and may
/// change. It reads as its text wherever a string is wanted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub kind: &'static str,
    pub text: String,
}

impl Refusal {
    pub fn new(kind: &'static str, text: impl Into<String>) -> Refusal {
        Refusal { kind, text: text.into() }
    }
}

impl std::ops::Deref for Refusal {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

const SAME_KEY: &str = "Another computer is using this computer's key (a copied disk or a restored backup). Remove \
                        this computer at the home computer and pair it again.";

/// The line about this computer's key being in use twice, when it is worth saying. The relay's word for it
/// (`same_id`) also turns up while a computer the home computer removed keeps trying to come back, and there the
/// one thing to say is that it was removed: pairing it again is what settles both.
fn same_key_line(same_id: bool, refused_by_home: bool) -> Option<&'static str> {
    (same_id && !refused_by_home).then_some(SAME_KEY)
}

/// Why a code or link from another home computer is turned down: this computer has a home, and nobody said to
/// replace it. One sentence for the command line and for the app, which has a button for it.
fn other_home(old: &HomeConfig) -> Refusal {
    let name = if old.name.trim().is_empty() { old.id.short() } else { old.name.trim().to_string() };
    Refusal::new(
        "other_home",
        format!(
            "This computer is paired with the home computer {name} already, so nothing was changed. To pair it \
             with another home computer instead, run the same command again with --replace at the end, or choose \
             Replace in the app."
        ),
    )
}

pub(crate) const PAIRED_UNREAD: &str = "The list of paired devices can't be read, so every device is refused.";

const LOCAL_NETWORK: &str = "This Mac isn't letting switchboard-node use the local network. Turn it on in System \
                             Settings, Privacy & Security, Local Network.";

/// The two numbers home signs its list of devices with. `seq` rises whenever who is on the list changes;
/// `epoch` when the home computer moves or is restored, or goes above another one that it outranks.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct Counters {
    v: u32,
    epoch: u64,
    seq: u64,
    /// With `epoch`, what this home computer's claim is made of (sb-link roster.rs `Claim`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    restore: Option<Restore>,
    #[serde(default)]
    turn: u64,
    /// When this home computer was brought back from a backup. For seven days after that, phones from a list of one of
    /// `lines` are added by themselves (home.rs `adopt`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    restored: Option<u64>,
    /// What this home computer takes changes from: the home its backup was made on, and the one before that if it
    /// was brought back from a backup too. Like `restored`, it stays when the home computer moves.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    lines: Vec<Lineage>,
    /// What versions before `lines` have: the newest list taken that way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    adopted: Option<roster::Stamp>,
    /// The last list of another home computer that this one took changes from or went above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    above: Option<roster::Stamp>,
    /// The other homes that a person put this one above (`home_stay`), the last ones. A device that still follows one
    /// of them is answered with the list signed here (`home_shown`), however often that one has signed its own again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    over: Vec<Claim>,
    /// Since this home computer was brought back from a backup nobody has said that they looked at its list of devices
    /// (`home_checked`). It goes along when the home computer moves.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    check: bool,
}

/// A home computer up to the moment a backup of it was made, and what is known of it since.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Lineage {
    /// The newest list of it that was taken.
    seen: roster::Stamp,
    /// The devices that came with the backup or from a later list, each with the time it was paired: what a list
    /// may take away. A device paired since is not among them, whatever the clock says.
    known: Vec<(DeviceId, u64)>,
}

/// So many homes that this one was put above are remembered.
const OVER_MAX: usize = 8;

/// So many homes before this one are remembered.
const LINES_MAX: usize = 4;

impl Lineage {
    /// Whether that home computer signed a list. Another restore, a trial for example, knows nothing of what was
    /// paired or removed here, and has another `restore`. Versions before that field raise the epoch only: a list
    /// that may be from one of them doesn't count.
    fn signed(&self, list: &roster::Stamp) -> bool {
        list.restore == self.seen.restore && (list.restore.is_some() || list.turn != 0 || list.epoch <= self.seen.epoch)
    }
}

impl Counters {
    /// What a version before `lines` noted, as one of them.
    fn upgrade(&mut self, paired: &Paired) -> Result<(), String> {
        if let (Some(seen), Some(at)) = (self.adopted, self.restored)
            && self.lines.is_empty()
        {
            let known = paired.read_list()?.iter().filter(|d| d.paired <= at).map(|d| (d.id, d.paired)).collect();
            self.lines.push(Lineage { seen, known });
        }
        self.adopted = None;
        Ok(())
    }

    fn claim(&self) -> Claim {
        // (one that an older version brought back has only the time)
        let restore = self.restore.or(self.restored.map(|at| Restore { at, id: 0 }));
        Claim { restore, epoch: self.epoch, turn: self.turn }
    }
}

/// Takes a list of devices the home computer signed, if it is newer than the one held: the blocks it outdates
/// end, and devices it no longer names are cut off at once. One that is newer and dated ahead of the clock here isn't
/// taken, but the devices it no longer names are blocked here until one that is as new can be.
fn take_roster(
    cache: &RosterCache,
    blocks: &Blocks,
    ep: Option<&LinkEndpoint>,
    envelope: &Envelope,
    now: u64,
) -> Result<bool, RosterError> {
    let took = cache.offer(envelope, now);
    if let Some(t) = cache.trouble() {
        log(format!("keys: {t}"));
    }
    if took == Err(RosterError::Ahead)
        && let (Some(held), Ok(ahead)) = (cache.get(), roster::verify(envelope, &cache.home(), None))
    {
        let (names, trouble) = blocks.block_missing(&held, &ahead, now);
        for name in &names {
            log(format!(
                "keys: {name} is blocked on this computer. A newer list of devices doesn't name it, and that list is \
                 dated ahead of the clock here, so the rest of it waits."
            ));
        }
        if let Some(e) = trouble {
            log(format!("keys: the devices blocked here could not be saved ({e})"));
        }
        if !names.is_empty() {
            ep.map(|ep| ep.sweep());
        }
    }
    if took? {
        if let Some(r) = cache.get() {
            blocks.prune(r.decided());
            log(format!(
                "keys: took the home computer's list of devices (number {}, {} on it)",
                r.body.seq,
                r.body.devices.len()
            ));
        }
        match ep.map(|ep| ep.sweep()).unwrap_or(0) {
            0 => {}
            1 => log("keys: a device that is no longer on the list was cut off"),
            n => log(format!("keys: {n} devices that are no longer on the list were cut off")),
        }
        return Ok(true);
    }
    Ok(false)
}

/// What a computer's answer to `node.roster` says about its helper. Some(true): it knows what a list of devices
/// is (it took this one, or said in its own words why not). Some(false): its helper is too old to: the request
/// went on to its script, which knows no such verb and says so without a `kind`. None: nothing either way.
fn took_of(answer: &Value) -> Option<bool> {
    if answer["ok"] == true && answer["have"].is_object() {
        return Some(true);
    }
    if answer["is_home"] == true {
        return None;
    }
    match (answer["ok"].as_bool(), answer["kind"].as_str()) {
        (Some(false), Some(_)) => Some(true),
        (Some(false), None) => Some(false),
        _ => None,
    }
}

/// The home computer's own surface holds the list it signed, and takes none from anybody. It does look at what
/// it is shown: a list its own key signed with another claim means another computer answers as this home
/// (home.rs `home_sees`).
struct HomeLists(Arc<RosterCache>, std::sync::Weak<Shared>);

impl own::Lists for HomeLists {
    fn held(&self) -> Option<Arc<Roster>> {
        self.0.get()
    }
    fn offer(&self, envelope: &Envelope) -> Result<bool, RosterError> {
        match self.1.upgrade() {
            Some(s) => s.home_sees(envelope),
            None => Err(RosterError::NotSaved),
        }
    }
}

struct MemberLists {
    cache: Arc<RosterCache>,
    blocks: Arc<Blocks>,
    ep: Arc<LinkEndpoint>,
    clock: Clock,
}

impl own::Lists for MemberLists {
    fn held(&self) -> Option<Arc<Roster>> {
        self.cache.get()
    }
    fn offer(&self, envelope: &Envelope) -> Result<bool, RosterError> {
        take_roster(&self.cache, &self.blocks, Some(&self.ep), envelope, self.clock.now())
    }
}

struct HomeSide {
    paired: Arc<Paired>,
    offers: Arc<Offers>,
    name: String,
    /// Signs the list of devices.
    key: DeviceKey,
    /// The list as it was last signed, on disk as roster.json.
    held: Arc<RosterCache>,
    /// Held while the list is signed, so two changes never sign with one number.
    signing: tokio::sync::Mutex<()>,
    /// Since when the last list has been dated ahead of the clock here.
    ahead: Mutex<Option<std::time::Instant>>,
    /// When this home computer last looked for one that replaced it (home.rs `look_around`).
    looked: tokio::sync::Mutex<Option<std::time::Instant>>,
    /// The linked computers the list was sent to since this helper started: whether each took it (false: its
    /// helper is too old to know what a list is). The next list says so of each (`RosterDevice::own`), which is
    /// how it outlives this process and reaches the other computers.
    took: Mutex<HashMap<String, bool>>,
    /// The computers the hub lists that were asked to switch to keys, and what came of it.
    asked: Mutex<HashMap<String, Asked>>,
    /// Held while the hub is told to forget a computer, and while a new token is made for one, so a late
    /// "forget it" never takes the new token away.
    tokens: Arc<tokio::sync::Mutex<()>>,
    /// The computers on the list, as this home computer reaches them to ask which list they hold (home.rs).
    witness: Arc<Others>,
    /// Wakes the periodic publish loop early when a connected peer's address is not yet on the list.
    publish_wake: tokio::sync::Notify,
    #[cfg(test)]
    first_walk_done: AtomicBool,
}

/// How long a home computer keeps its key lock, links and codes when its endpoint restart fails momentarily
/// (for example, while a fixed UDP port is still freeing).
const KEPT_HOLD: Duration = Duration::from_secs(30);

/// What a home computer goes on with when only its endpoint is made again.
#[derive(Clone)]
struct Kept {
    /// Whose it is, and the settings it ran with: used for nothing else.
    id: DeviceId,
    print: String,
    paired: Arc<Paired>,
    offers: Arc<Offers>,
    tokens: Arc<tokio::sync::Mutex<()>>,
    since: std::time::Instant,
}

impl Kept {
    fn of(rt: &Runtime) -> Option<Kept> {
        let h = rt.home.as_ref()?;
        let (paired, offers, tokens) = (h.paired.clone(), h.offers.clone(), h.tokens.clone());
        Some(Kept { id: rt.id, print: rt.print.clone(), paired, offers, tokens, since: std::time::Instant::now() })
    }
}

/// Ends the short codes, and with them the endpoints that wait for them (`answer_code`).
fn end_codes(offers: &Offers) {
    for c in offers.codes(unix_now()) {
        offers.revoke(&Secret::from(c));
    }
}

/// What came of asking a linked computer to switch to keys.
struct Asked {
    /// The version its helper had then: another one is asked again.
    version: String,
    /// "paired", "needs update" or "can't".
    state: &'static str,
    /// What stands in the way, and what to do about it.
    why: Option<String>,
    /// When to ask the same version again, for what can pass by itself.
    again: Option<std::time::Instant>,
}

/// How long after a computer said no for a reason that can pass it is asked again.
const ASK_AGAIN: Duration = Duration::from_secs(600);

/// What a computer's no to `node.keys` means, from its "kind": what to tell the person, and whether it can pass
/// by itself. None for a helper too old to know the question, which answers without a kind.
fn why_not(name: &str, a: &Value) -> Option<(String, bool)> {
    let said = a["error"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(300).collect::<String>();
    Some(match a["kind"].as_str()? {
        "other_home" => (
            format!(
                "{name} is paired with another home computer, so it doesn't use keys with this one. To move it here, \
                 pair it again with a code from this computer."
            ),
            true,
        ),
        "key_in_use" => (
            format!(
                "{name} can't use keys yet: another switchboard-node there is using its key. Quit that one, or \
                 restart {name}. It's tried again by itself."
            ),
            true,
        ),
        "files" => (
            format!(
                "{name} can't use keys yet: {said} Check that its disk isn't full and that Switchboard may write to \
                 its settings folder. It's tried again by itself."
            ),
            true,
        ),
        _ => (format!("{name} can't use keys: {said}"), false),
    })
}

/// A computer that is not home, as the stand-in sees it (sb-link standin.rs): how the home computer and the
/// other computers are reached from here.
struct Reach {
    id: DeviceId,
    machine: String,
    home: Arc<Tunnel>,
    cache: Arc<RosterCache>,
    surface: Arc<Surface>,
    after: Duration,
    /// A connection to each other computer that was asked for its chats, kept while the home computer is away,
    /// and the comparing of lists that goes with it (sb-link reach.rs, which a phone uses too).
    others: Others,
}

impl standin::Backend for Reach {
    fn removed(&self) -> bool {
        self.home.status().refused
    }

    fn home_up(&self) -> bool {
        self.home.status().connected
    }

    fn open_home(&self, target: Target) -> standin::Fut<'_, std::io::Result<standin::Io>> {
        Box::pin(async move { Ok(Box::new(sb_link::reach::open_to(&self.home, target).await?) as standin::Io) })
    }

    fn roster(&self) -> Option<Arc<Roster>> {
        self.cache.get()
    }

    fn open_own(&self, device: &RosterDevice) -> standin::Fut<'_, std::io::Result<standin::Io>> {
        let device = device.clone();
        Box::pin(async move {
            if device.id == self.id {
                // this computer's own chats: asked here, with no network in between
                return Ok(Box::new(self.surface.open_local()) as standin::Io);
            }
            Ok(Box::new(self.others.open(&device).await?) as standin::Io)
        })
    }

    fn event(&self, body: &Value) {
        // a hook's or the status line's word about a chat on this computer
        if body["event"] == "ping" && body["machine"].as_str().is_none_or(|m| m == self.machine) {
            self.surface.ping(body);
        }
    }

    fn away_changed(&self, away: bool) {
        if away {
            log(format!(
                "keys: the home computer has not answered for {} seconds. Until it does, programs here are shown \
                 this computer's own chats and what the other computers say about theirs.",
                self.after.as_secs().max(1)
            ));
        } else {
            log("keys: offline service ended");
            self.others.drop_all();
        }
    }
}

struct MemberSide {
    home: HomeConfig,
    tunnel: Arc<Tunnel>,
    forwards: Arc<Mutex<Vec<ForwardRow>>>,
    reach: Arc<Reach>,
    standin: Arc<StandIn>,
    /// The home computer's list of devices: who may reach this computer's own chats.
    cache: Arc<RosterCache>,
    blocks: Arc<Blocks>,
}

/// Keys, running.
pub struct Runtime {
    id: DeviceId,
    ep: Arc<LinkEndpoint>,
    relay: (Option<String>, &'static str),
    /// The port its devices know, while another program has it.
    port_in_use: Option<u16>,
    /// What it was started from: when this no longer matches the files, it is stopped and started again.
    print: String,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    /// From here on it writes nothing that belongs to the home computer.
    stopped: AtomicBool,
    /// Held by each pairing from where it may change the list of devices until its answer is out or taken back.
    pairing: Arc<tokio::sync::RwLock<()>>,
    home: Option<HomeSide>,
    member: Option<MemberSide>,
}

impl Runtime {
    fn spawn(&self, f: impl Future<Output = ()> + Send + 'static) {
        self.tasks.lock().unwrap_or_else(|e| e.into_inner()).push(tokio::spawn(f));
    }

    async fn stop(&self) {
        for t in self.tasks.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            t.abort();
        }
        if let Some(m) = &self.member {
            m.reach.others.drop_all();
            m.tunnel.close();
        }
        if let Some(h) = &self.home {
            h.witness.drop_all();
        }
        self.ep.close().await;
    }
}

/// Everything about keys in this process.
pub struct Shared {
    pub places: Places,
    pub ports: Ports,
    clock: Clock,
    env_relay: Option<String>,
    built_in: String,
    clocks: Clocks,
    runtime: RwLock<Option<Arc<Runtime>>>,
    /// Held while keys are started, stopped or paired, so those never overlap.
    busy: tokio::sync::Mutex<()>,
    // A short code has its own endpoint, independent of runtime restarts.
    code_endpoints: Mutex<Vec<std::sync::Weak<LinkEndpoint>>>,
    /// Set by `shutdown`: nothing here starts again after it.
    over: std::sync::atomic::AtomicBool,
    reload: tokio::sync::Notify,
    lock: Mutex<Option<crate::link::Held>>,
    /// When this process took keys.lock.
    since: Mutex<Option<std::time::Instant>>,
    /// keys-next.lock, while this process waits for keys.lock, and after that until keys work here.
    next: Mutex<Option<crate::link::Held>>,
    /// Set after `give_back`: until then the key is left to the process this one had it from.
    rests: Mutex<Option<std::time::Instant>>,
    /// Whether a home move that was left half done is still to be looked for: once each time this process gets
    /// the key.
    look_for_move: std::sync::atomic::AtomicBool,
    /// Whether an update replaced this process's program (Windows, where it keeps running): set by `run`.
    superseded: std::sync::OnceLock<Box<dyn Fn() -> bool + Send + Sync>>,
    /// While the new one has the key, or is about to.
    let_go: Mutex<Option<LetGo>>,
    /// Set once a new one failed: when this process lets go of the key again.
    lets_go_again: Mutex<Option<std::time::Instant>>,
    /// Told when the new one has the key for good: this process has nothing left to do.
    leave: tokio::sync::Notify,
    control: Mutex<Option<JoinHandle<()>>>,
    /// The last reason the control port could not be opened, so it is logged once.
    control_said: Mutex<Option<String>>,
    /// Why keys could not start, when they could not.
    trouble: Mutex<Option<String>>,
    /// Set while a home computer's endpoint is made again, and only as long as this process has the key.
    kept: Mutex<Option<Kept>>,
    /// When an endpoint here last ended by itself.
    last_end: Mutex<Option<std::time::Instant>>,
    /// Where the next endpoint runs, so that a test can end it.
    #[cfg(test)]
    on: Mutex<Option<tokio::runtime::Handle>>,
    /// Moving the home computer, keeping a copy of it, bringing it back (home.rs).
    pub kit: home::Kit,
}

/// How a helper that an update replaced sees the new one: when it let go of the key, whether the new one took it, and
/// since when that one has worked.
#[derive(Clone, Copy)]
struct LetGo {
    at: std::time::Instant,
    taken: bool,
    works: Option<std::time::Instant>,
}

/// How the key goes from a helper that an update replaced to the new one. The old one waits TAKES_IT for it to be
/// taken, and leaves when the new one has worked for WORKS_FOR. A new one that has not reached home after REACHES_IN
/// gives the key back and leaves it alone for RESTS, and the old one keeps it for TRIES_AGAIN.
#[cfg(not(test))]
mod handover {
    use std::time::Duration;
    pub const TAKES_IT: Duration = Duration::from_secs(60);
    pub const WORKS_FOR: Duration = Duration::from_secs(15);
    pub const REACHES_IN: Duration = Duration::from_secs(60);
    pub const RESTS: Duration = Duration::from_secs(30);
    pub const TRIES_AGAIN: Duration = Duration::from_secs(600);
}
#[cfg(test)]
mod handover {
    use std::time::Duration;
    pub const TAKES_IT: Duration = Duration::from_millis(1500);
    pub const WORKS_FOR: Duration = Duration::from_millis(400);
    // (opening the endpoint counts too, and a Windows that turns its WMI question down takes 5 seconds to say so)
    pub const REACHES_IN: Duration = Duration::from_secs(10);
    pub const RESTS: Duration = Duration::from_millis(600);
    pub const TRIES_AGAIN: Duration = Duration::from_secs(1);
}
use handover::*;

/// What is in a lock, whatever became of the thread that had it.
fn inside<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// How often a port to the home computer that another program has is tried again.
const PORT_AGAIN: Duration = if cfg!(test) { Duration::from_millis(250) } else { Duration::from_secs(5) };

/// How often a computer that is not home asks the home computer for its list of devices.
fn pull_due(generation: u64, attempted: u64, elapsed: Option<Duration>, every: Duration) -> bool {
    generation != attempted || elapsed.is_none_or(|age| age >= every)
}

const PULL_EVERY: Duration = Duration::from_secs(60);

/// Opens a port to the home computer that another program had, once that one lets go of it, and serves it.
async fn open_later(addr: SocketAddr, target: Target, standin: Arc<StandIn>, forwards: Arc<Mutex<Vec<ForwardRow>>>) {
    let listener = loop {
        tokio::time::sleep(PORT_AGAIN).await;
        if let Ok(l) = tokio::net::TcpListener::bind(addr).await {
            break l;
        }
    };
    if let (Target::Hub, Ok(at)) = (target, listener.local_addr()) {
        standin.set_hub_port(at.port());
    }
    let row = ForwardRow { target: target.name().into(), addr: addr.to_string(), ok: true, error: None };
    for f in forwards.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().filter(|f| f.target == row.target) {
        *f = row.clone();
    }
    log(format!("keys: {addr} on this computer is free again and leads to the home computer"));
    standin.serve(listener, target).await;
}

/// How long the clock has to say that the last list was dated ahead before home dates it again.
#[cfg(not(test))]
const REDATE_AFTER: Duration = Duration::from_secs(600);
#[cfg(test)]
const REDATE_AFTER: Duration = Duration::from_secs(2);

/// How often home asks the hub again to forget a computer that was removed.
const FORGET_EVERY: Duration = if cfg!(test) { Duration::from_millis(250) } else { Duration::from_secs(5) };

fn print_of(role: &Role, relay: &Option<String>) -> String {
    match role {
        Role::Off => "off".into(),
        Role::Home => format!("home {relay:?}"),
        Role::Member(h) => format!("member {} {relay:?}", h.id),
    }
}

impl Shared {
    /// With nothing to pack the home computer's state with, and no server to stop or start: `with_kit` gives
    /// it those (so a test never runs this computer's real ones).
    pub fn new(places: Places, ports: Ports, env_relay: Option<String>, built_in: &str) -> Arc<Shared> {
        let kit = home::Kit::none(&places);
        Arc::new(Shared {
            kit,
            places,
            ports,
            env_relay: env_relay.filter(|s| !s.trim().is_empty()),
            built_in: built_in.trim().to_string(),
            clock: Clock::default(),
            clocks: Clocks::default(),
            runtime: RwLock::new(None),
            busy: tokio::sync::Mutex::new(()),
            code_endpoints: Mutex::default(),
            over: std::sync::atomic::AtomicBool::new(false),
            reload: tokio::sync::Notify::new(),
            lock: Mutex::new(None),
            next: Mutex::new(None),
            superseded: std::sync::OnceLock::new(),
            let_go: Mutex::new(None),
            lets_go_again: Mutex::new(None),
            since: Mutex::new(None),
            rests: Mutex::new(None),
            look_for_move: std::sync::atomic::AtomicBool::new(true),
            leave: tokio::sync::Notify::new(),
            control: Mutex::new(None),
            control_said: Mutex::new(None),
            trouble: Mutex::new(None),
            kept: Mutex::new(None),
            last_end: Mutex::new(None),
            #[cfg(test)]
            on: Mutex::new(None),
        })
    }

    /// From this process's environment.
    pub fn here(config: &Path) -> Result<Arc<Shared>, String> {
        let env = |k: &str| crate::env(k);
        let places = Places::new(config, &crate::home(), &env);
        let kit = home::Kit::new(&places, &env);
        Ok(Shared::new(places, Ports::new(&env)?, env("SWITCHBOARD_RELAY"), BUILT_IN_RELAY).with_kit(kit))
    }

    pub fn with_kit(self: Arc<Shared>, kit: home::Kit) -> Arc<Shared> {
        let mut s = Arc::try_unwrap(self).ok().expect("not shared yet");
        s.kit = kit;
        Arc::new(s)
    }

    #[cfg(test)]
    pub fn with_clocks(self: Arc<Shared>, clocks: Clocks) -> Arc<Shared> {
        let mut s = Arc::try_unwrap(self).ok().expect("not shared yet");
        s.clocks = clocks;
        Arc::new(s)
    }

    fn runtime(&self) -> Option<Arc<Runtime>> {
        self.runtime.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(crate) fn config(&self) -> Option<NodeConfig> {
        crate::load_raw(&self.places.config)
    }

    pub fn role(&self) -> Role {
        role_of(self.mode(), self.config().as_ref())
    }

    /// The tunnel to home, on a computer that is not home and has keys on: the hub link goes through it.
    pub fn tunnel(&self) -> Option<Arc<Tunnel>> {
        self.runtime().and_then(|r| r.member.as_ref().map(|m| m.tunnel.clone()))
    }

    fn relay_for(&self, cfg: Option<&NodeConfig>, home: Option<&HomeConfig>) -> (Option<String>, &'static str) {
        // A bundled relay is an option, never permission to contact it.
        match cfg.and_then(|c| c.relay.as_deref()) {
            Some("tailscale") => return (None, "tailscale"),
            Some("same_network") => return (None, "same_network"),
            _ => {}
        }
        resolve_relay(
            self.env_relay.as_deref(),
            cfg.and_then(|c| c.relay.as_deref()),
            home.and_then(|h| h.relay.as_deref()),
            "",
        )
    }

    /// Takes keys.lock. False when another process on this computer has it.
    fn take_lock(&self) -> bool {
        let mut held = inside(&self.lock);
        if held.is_some() {
            return true;
        }
        if let Some(dir) = self.places.lock.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        *held = crate::link::Held::take_if_free(&self.places.lock);
        if held.is_some() {
            *inside(&self.since) = Some(std::time::Instant::now());
        }
        held.is_some()
    }

    /// Says to the process that has the key that this one waits for it, for as long as it does.
    fn wait_in_line(&self) {
        let mut next = inside(&self.next);
        if next.is_none() {
            *next = crate::link::Held::take(&self.places.next);
        }
    }

    /// For a helper that waited for the key and has it: says so once it has reached home with it (a home computer has
    /// nobody to reach), and gives the key back when that takes too long.
    async fn prove(&self, rt: &Runtime) {
        if inside(&self.next).is_none() {
            return;
        }
        if rt.member.as_ref().is_none_or(|m| m.tunnel.status().connected) {
            *inside(&self.next) = None;
        } else if !self.kit.frozen() && inside(&self.since).is_some_and(|t| t.elapsed() >= REACHES_IN) {
            self.give_back("it couldn't reach the home computer".into()).await;
        }
    }

    /// Lets go of the key again, for the process this one had it from.
    async fn give_back(&self, why: String) {
        log(format!("keys: this switchboard-node leaves the key to the one it replaced for now: {why}"));
        self.set_trouble(Some(why));
        *inside(&self.rests) = Some(std::time::Instant::now() + RESTS);
        self.let_go_of_key().await;
    }

    /// Stops keys here and frees the key and the ports for another process.
    async fn let_go_of_key(&self) {
        self.stop().await;
        if let Some(c) = inside(&self.control).take() {
            c.abort();
        }
        self.drop_lock();
    }

    /// Once each time this process gets the key: a home move that was left half done is finished or called off.
    /// Only the process with the key does that.
    fn finish_moves(self: &Arc<Shared>) {
        if self.look_for_move.swap(false, std::sync::atomic::Ordering::SeqCst) && self.kit.unfinished() {
            tokio::spawn(self.clone().recover());
        }
    }

    fn has_key(&self) -> bool {
        inside(&self.lock).is_some()
    }

    /// Whether this process has the key for good: nobody waits to take it back (`prove`).
    #[cfg(windows)]
    pub fn key_is_ours(&self) -> bool {
        self.has_key() && inside(&self.next).is_none()
    }

    /// Gives the key to the helper an update put in this one's place. `superseded` says whether this process's
    /// program was replaced.
    pub fn hand_over_when(&self, superseded: impl Fn() -> bool + Send + Sync + 'static) {
        let _ = self.superseded.set(Box::new(superseded));
    }

    /// Returns once the new helper has the key for good.
    pub async fn replaced(&self) {
        self.leave.notified().await
    }

    /// For a helper whose program an update replaced: lets go of the key once the new one is there and waits for
    /// it, and tells `replaced` once the new one has worked with it for a while. When the new one does not take it,
    /// gives it back or ends, this one goes on as before, and waits longer until it lets go again. True while it is
    /// out of the way.
    async fn step_aside(&self) -> bool {
        let now = std::time::Instant::now();
        let let_go = *inside(&self.let_go);
        let Some(mut g) = let_go else {
            if !self.has_key()
                || self.kit.frozen()
                || inside(&self.lets_go_again).is_some_and(|t| now < t)
                || !self.superseded.get().is_some_and(|f| f())
                || !(self.places.next.exists() && crate::link::held_elsewhere(&self.places.next))
                // (it could not take the key back)
                || !matches!(DeviceKey::load(&self.places.key), Ok(Some(_)))
            {
                return false;
            }
            log("keys: an update replaced this switchboard-node and the new one is running: it gets the key");
            self.let_go_of_key().await;
            *inside(&self.let_go) = Some(LetGo { at: now, taken: false, works: None });
            return true;
        };
        if self.held_elsewhere() {
            g.taken = true;
            // (the new one lets go of keys-next.lock when it has reached home)
            let works = !crate::link::held_elsewhere(&self.places.next);
            g.works = works.then(|| g.works.unwrap_or(now));
            *inside(&self.let_go) = Some(g);
            if g.works.is_some_and(|t| now - t >= WORKS_FOR) {
                self.leave.notify_one();
            }
            return true;
        }
        if (!g.taken && now - g.at < TAKES_IT) || !self.take_lock() {
            return true;
        }
        log("keys: the new switchboard-node didn't get keys working, so this one goes on");
        *inside(&self.lets_go_again) = Some(now + TRIES_AGAIN);
        *inside(&self.let_go) = None;
        false
    }

    fn drop_lock(&self) {
        self.forget_kept(); // (another process may change the list of devices from here on)
        *inside(&self.lock) = None;
        self.look_for_move.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Whether another process on this computer is using the key right now.
    pub fn held_elsewhere(&self) -> bool {
        self.lock.lock().unwrap_or_else(|e| e.into_inner()).is_none()
            && self.places.lock.exists()
            && crate::link::held_elsewhere(&self.places.lock)
    }

    fn set_trouble(&self, why: Option<String>) {
        let mut t = self.trouble.lock().unwrap_or_else(|e| e.into_inner());
        if *t != why
            && let Some(w) = &why
        {
            log(format!("keys: {w}"));
        }
        *t = why;
    }

    fn forget_kept(&self) {
        if let Some(k) = inside(&self.kept).take() {
            end_codes(&k.offers);
        }
    }

    async fn stop(&self) {
        self.forget_kept();
        let codes = std::mem::take(&mut *inside(&self.code_endpoints));
        for code in codes {
            if let Some(ep) = code.upgrade() {
                ep.close().await;
            }
        }
        if let Some(h) = self.runtime().as_ref().and_then(|rt| rt.home.as_ref()) {
            end_codes(&h.offers);
        }
        self.stop_runtime().await;
    }

    /// Stops what runs, and returns once no pairing of it can change the list of devices any more. Its short codes go
    /// on.
    async fn stop_runtime(&self) {
        let old = self.runtime.write().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(rt) = old {
            rt.stopped.store(true, Ordering::SeqCst);
            // (a list that is being signed right now is on the disk before anything else is done with the files)
            drop(self.kit.claiming.lock().unwrap_or_else(|e| e.into_inner()));
            rt.stop().await;
            drop(rt.pairing.write().await);
        }
    }

    /// Keeps keys matching the files: looks every `every`, and at once when something here changed them.
    pub async fn supervise(self: Arc<Shared>, every: Duration) {
        loop {
            self.tick().await;
            tokio::select! {
                _ = tokio::time::sleep(every) => {}
                _ = self.reload.notified() => {}
            }
        }
    }

    /// One look at the files: starts, restarts or stops keys to match them.
    pub async fn tick(self: &Arc<Shared>) {
        let _busy = self.busy.lock().await;
        if self.over.load(Ordering::SeqCst) {
            return; // (what was still waiting to look, such as the start as the new home computer)
        }
        if self.kit.held_back() {
            return; // an answer is on its way to the computer that asked this one to take over
        }
        if self.step_aside().await {
            return;
        }
        // (a stop half way through taking over as the home computer is finished first)
        // (only by the helper that has the key: another one may be in the middle of it)
        let settled = match self.kit.arriving() && !self.held_elsewhere() {
            true => match self.kit.changing(Duration::ZERO).await {
                Ok(_files) => self.settle_locked().await,
                Err(_) => Ok(false),
            },
            false => Ok(false),
        };
        match settled {
            Ok(true) => {
                // (whoever was to start the server after this was stopped as well)
                let me = self.clone();
                tokio::spawn(async move {
                    drop(me.busy.lock().await);
                    me.start_parts().await;
                });
            }
            Ok(false) => {}
            Err(e) => log(format!("keys: taking over as the home computer is not finished yet: {e}")),
        }
        self.kit.look();
        self.kit.note_again();
        // (while another helper has the key, what it left half done is its own to finish)
        if !self.held_elsewhere() && self.kit.first_look() {
            self.kit.tidy();
            self.finish_stop();
        }
        let cfg = self.config();
        let role = role_of(self.mode(), cfg.as_ref());
        let home = match &role {
            Role::Member(h) => Some(h),
            _ => None,
        };
        let relay = self.relay_for(cfg.as_ref(), home);
        let print = format!("{} {}", print_of(&role, &relay.0), relay.1);
        let mut was_on = false;
        if let Some(rt) = self.runtime() {
            let ended = rt.ep.ended();
            if rt.print == print && !ended {
                self.upkeep(&rt, cfg.as_ref());
                self.start_control().await; // (its port can have been taken when this one started)
                return self.prove(&rt).await;
            }
            if role != Role::Off {
                let why = if ended { "the connection's endpoint stopped by itself" } else { "the settings changed" };
                log(format!("keys: {why}, starting again"));
            }
            if ended && rt.print == print {
                self.stop_runtime().await;
                *inside(&self.kept) = Kept::of(&rt);
            } else {
                self.stop().await;
            }
            was_on = true;
        }
        if role == Role::Off {
            // Off: no key, no endpoint, no forwarders. The control port alone stays, so the app on this computer
            // can hear that keys are off and can join a home computer (`join`, which turns this into a member).
            if was_on {
                log("keys: off");
            }
            self.forget_kept();
            if !self.kit.unfinished() {
                self.drop_lock();
                *inside(&self.next) = None;
            } else if self.take_lock() {
                // (between two home computers: the key stays with the process that finishes the move)
                *inside(&self.next) = None;
                self.finish_moves();
            } else {
                self.wait_in_line();
            }
            self.set_trouble(None);
            self.start_control().await;
            return;
        }
        if inside(&self.rests).is_some_and(|t| std::time::Instant::now() < t) {
            return;
        }
        if !self.take_lock() {
            self.forget_kept();
            *inside(&self.rests) = None;
            if inside(&self.lets_go_again).is_some() {
                // (the new one has it after all: this one doesn't get in line behind it)
                *inside(&self.let_go) = Some(LetGo { at: std::time::Instant::now(), taken: true, works: None });
                return;
            }
            self.wait_in_line();
            return self.set_trouble(Some(
                "another switchboard-node on this computer is already using this computer's key, so this one \
                 leaves keys alone"
                    .into(),
            ));
        }
        if inside(&self.rests).take().is_some() {
            *inside(&self.next) = None; // (nobody took it back)
        }
        self.finish_moves();
        self.start_control().await;
        match self.start(&role, relay, print).await {
            Ok(rt) => {
                *self.runtime.write().unwrap_or_else(|e| e.into_inner()) = Some(rt.clone());
                if rt.home.is_some() {
                    *inside(&self.kept) = None; // (it is in use again)
                }
                self.forget_kept();
                self.set_trouble(None);
                self.look_when_ended(&rt);
                self.prove(&rt).await;
            }
            Err(e) if inside(&self.next).is_some() => self.give_back(e).await,
            Err(e) => {
                // (one that took over a moment ago, or whose endpoint just ended, keeps the key briefly:
                // the port it answered on can take a moment to come free)
                let keep = self.kit.unfinished()
                    || self.kit.takes_over_now()
                    || inside(&self.kept).as_ref().is_some_and(|k| k.since.elapsed() < KEPT_HOLD);
                if !keep {
                    self.drop_lock();
                }
                self.set_trouble(Some(e));
            }
        }
    }

    /// Looks at once when the endpoint of `rt` ends by itself, and a little later when the last one did so a moment ago:
    /// one that ends each time is not made again without a pause.
    fn look_when_ended(self: &Arc<Shared>, rt: &Runtime) {
        let (me, mut ending) = (Arc::downgrade(self), rt.ep.ending());
        tokio::spawn(async move {
            if ending.wait_for(|ended| *ended).await.is_err() {
                return; // (closed here, for another reason)
            }
            let Some(me) = me.upgrade() else { return };
            let last = inside(&me.last_end).replace(std::time::Instant::now());
            if last.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
            me.tick().await;
        });
    }

    async fn start_control(self: &Arc<Shared>) {
        if self.control.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            return;
        }
        match tokio::net::TcpListener::bind(self.ports.control).await {
            Ok(l) => {
                let shared = self.clone();
                let task = tokio::spawn(async move {
                    if let Err(e) = crate::control::serve(shared, l).await {
                        log(format!("keys: the control port stopped ({e})"));
                    }
                });
                *self.control.lock().unwrap_or_else(|e| e.into_inner()) = Some(task);
                *self.control_said.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            Err(e) => {
                // (said once, not at every look: another helper on this computer may simply hold the port)
                let why = e.to_string();
                let mut said = self.control_said.lock().unwrap_or_else(|e| e.into_inner());
                if said.as_deref() != Some(why.as_str()) {
                    log(format!(
                        "keys: cannot listen on {} ({why}), so the app cannot ask this helper about keys",
                        self.ports.control
                    ));
                    *said = Some(why);
                }
            }
        }
    }

    fn key(&self) -> Result<(DeviceKey, Found), String> {
        match DeviceKey::load_or_create(&self.places.key) {
            Ok((key, found)) => {
                match &found {
                    Found::Made => log(format!("keys: made this computer's key ({})", key.id().short())),
                    Found::Recovered { kept } => log(format!(
                        "keys: this computer's key could not be read: its copy is in use, and the file as it was \
                         is kept as {kept:?}"
                    )),
                    Found::Loaded => {}
                }
                Ok((key, found))
            }
            Err(e) => Err(format!("this computer's key can't be read or made at {} ({e})", self.places.key.display())),
        }
    }

    fn options(&self, relay: &Option<String>, tunnel: bool, pair: bool) -> Options {
        Options {
            relay: relay.clone(),
            bind: self.ports.bind,
            ports: (0, 0),
            relay_only: false,
            tunnel,
            pair,
            clocks: self.clocks.clone(),
            #[cfg(test)]
            on: inside(&self.on).take(),
            #[cfg(not(test))]
            on: None,
        }
    }

    /// The endpoint the others reach this computer at, on the port it had before (port.rs). Some: that one is in use.
    async fn listen(
        &self,
        key: &DeviceKey,
        opts: Options,
        gate: Arc<dyn sb_link::endpoint::Gate>,
    ) -> std::io::Result<(Arc<LinkEndpoint>, Option<u16>)> {
        if opts.bind.is_some() {
            // (the port this computer had a moment ago can still be in use, as in port.rs)
            let end = std::time::Instant::now() + port::LET_GO_IN;
            loop {
                match LinkEndpoint::bind(key, opts.clone(), gate.clone()).await {
                    Err(_) if std::time::Instant::now() < end => tokio::time::sleep(Duration::from_millis(100)).await,
                    r => return Ok((r?, None)),
                }
            }
        }
        port::take(&self.places.port, port::LET_GO_IN, |ports| {
            let (opts, gate) = (Options { ports, ..opts.clone() }, gate.clone());
            async move {
                let ep = LinkEndpoint::bind(key, opts, gate).await?;
                let ports = ep.ports();
                Ok((ep, ports))
            }
        })
        .await
    }

    async fn start(
        self: &Arc<Shared>,
        role: &Role,
        relay: (Option<String>, &'static str),
        print: String,
    ) -> Result<Arc<Runtime>, String> {
        if let Some(r) = &relay.0
            && !valid_relay(r)
        {
            return Err(format!("the relay address {r} isn't one (it should look like https://relay.example.com)"));
        }
        let (key, _) = self.key()?;
        let id = key.id();
        let bound = |e: std::io::Error| format!("the endpoint couldn't start ({e})");
        match role {
            Role::Off => Err("keys are off".into()),
            Role::Home => {
                let kept = inside(&self.kept).clone().filter(|k| k.id == id && k.print == print);
                let Kept { paired, offers, tokens, .. } = kept.unwrap_or_else(|| {
                    self.forget_kept();
                    let paired = Paired::load(&self.places.paired);
                    if let Some(t) = paired.trouble() {
                        log(format!("keys: {t}"));
                    }
                    let (paired, offers) = (Arc::new(paired), Arc::new(Offers::new()));
                    Kept {
                        id,
                        print: print.clone(),
                        paired,
                        offers,
                        tokens: Arc::default(),
                        since: std::time::Instant::now(),
                    }
                });
                let (ep, port_in_use) =
                    self.listen(&key, self.options(&relay.0, true, true), paired.clone()).await.map_err(bound)?;
                {
                    let me = Arc::downgrade(self);
                    ep.on_shown(Arc::new(move |list: Vec<u8>| me.upgrade().and_then(|s| s.home_shown(&list))));
                }
                // (a list another home computer signed, from when this computer was not home, is not this
                // one's: the first list signed here replaces it)
                let held = Arc::new(RosterCache::load(&self.places.roster, id));
                let _ = held.trouble();
                // (then the computer that was home stepped down a moment ago: nobody has to be asked)
                let just_arrived = self.kit.just_arrived();
                let home = HomeSide {
                    paired,
                    offers,
                    name: crate::hostname_label(),
                    key: DeviceKey::from_bytes(*key.secret_bytes()),
                    held: held.clone(),
                    signing: tokio::sync::Mutex::new(()),
                    ahead: Mutex::default(),
                    looked: tokio::sync::Mutex::new(just_arrived.then(std::time::Instant::now)),
                    took: Mutex::default(),
                    asked: Mutex::default(),
                    tokens,
                    witness: {
                        let me = Arc::downgrade(self);
                        let take: sb_link::reach::Take = Arc::new(move |envelope: &Envelope| match me.upgrade() {
                            Some(s) => match s.home_sees(envelope) {
                                Err(RosterError::NotUsed) => Ok(false), // (that computer answered, as any other)
                                r => r,
                            },
                            None => Ok(false),
                        });
                        Arc::new(Others::new(ep.clone(), held.clone(), take, Arc::new(|_| {})))
                    },
                    publish_wake: tokio::sync::Notify::new(),
                    #[cfg(test)]
                    first_walk_done: AtomicBool::new(false),
                };
                let machine = self.config().map(|c| c.machine).unwrap_or_default();
                let lists = Arc::new(HomeLists(held.clone(), Arc::downgrade(self)));
                let surface = Surface::new(id, true, self.places.config.clone(), &machine, lists);
                surface.set_holds(Arc::new(home::Holder(Arc::downgrade(self))));
                let rt = Arc::new(Runtime {
                    id,
                    ep: ep.clone(),
                    relay,
                    port_in_use,
                    print,
                    tasks: Mutex::default(),
                    stopped: AtomicBool::new(false),
                    pairing: Arc::default(),
                    home: Some(home),
                    member: None,
                });
                let ports = self.ports.clone();
                let targets = Arc::new(move || Targets { api: Some(ports.server_now()), hub: Some(ports.hub_target) });
                let (tx, mut rx) = mpsc::channel::<PairIncoming>(8);
                let (owns, own_streams) = mpsc::channel::<OwnIncoming>(64);
                // A home that was moved or restored before first asks whether it was replaced, and only then lets
                // anybody in. A computer that is off doesn't hold that up for long.
                let most = match (just_arrived, self.in_doubt(&rt)) {
                    (true, _) => 0,
                    (false, true) => 10,
                    (false, false) if self.epoch_now(&rt) > 1 => 3,
                    _ => 0,
                };
                let (first_look, mut first) = tokio::sync::watch::channel(false);
                rt.spawn(async move {
                    if most > 0 {
                        let _ = tokio::time::timeout(Duration::from_secs(most), first.wait_for(|done| *done)).await;
                    }
                    ep.serve_where(targets, tx, Some(owns)).await
                });
                rt.spawn(own::serve(surface, own_streams));
                let (me, r) = (self.clone(), rt.clone());
                rt.spawn(async move {
                    while let Some(inc) = rx.recv().await {
                        tokio::spawn(me.clone().host_one(r.clone(), inc, None));
                    }
                });
                let (me, r) = (self.clone(), rt.clone());
                rt.spawn(async move {
                    me.publish(&r).await;
                    let (mut round, mut heard) = (0u64, false);
                    loop {
                        // Has another computer taken this one's place? Asked at the start, again every few
                        // seconds until one computer has answered (a minute at most, then once a minute), and
                        // every ten minutes after that.
                        if !heard || round.is_multiple_of(10) {
                            let fresh = Duration::from_secs(if round == 0 { 60 } else { 0 });
                            heard = me.look_around(&r, fresh).await && !me.in_doubt(&r) && me.other_claim(&r).is_none();
                            first_look.send_replace(true);
                        }
                        if round == 0 {
                            let pause = if cfg!(test) { Duration::from_millis(500) } else { Duration::from_secs(3) };
                            tokio::time::sleep(pause).await; // (the computers link again first)
                        }
                        round = round.wrapping_add(1);
                        me.walk(&r).await;
                        // (signs again only when something changed, or the last one is six hours old)
                        me.publish(&r).await;
                        #[cfg(test)]
                        r.home.as_ref().unwrap().first_walk_done.store(true, Ordering::Release);
                        let wait = if !heard && round <= 12 { 5 } else { 60 };
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_secs(wait)) => {}
                            _ = r.home.as_ref().unwrap().publish_wake.notified() => {}
                        }
                    }
                });
                // A removal the hub has not heard of yet is finished as soon as the hub answers.
                let (me, r) = (self.clone(), rt.clone());
                rt.spawn(async move {
                    loop {
                        me.finish_removals(&r).await;
                        tokio::time::sleep(FORGET_EVERY).await;
                    }
                });
                log(format!(
                    "keys: on, this is the home computer ({}), relay {}",
                    id.short(),
                    rt.relay.0.as_deref().unwrap_or("none")
                ));
                Ok(rt)
            }
            Role::Member(home) => {
                // The devices on the home computer's list may reach this computer's own chats (own.rs), and
                // nothing else here: `api` and `hub` lead nowhere on a computer that is not home.
                let cache = Arc::new(RosterCache::load(&self.places.roster, home.id));
                if let Some(t) = cache.trouble() {
                    log(format!("keys: {t}"));
                }
                let blocks = Arc::new(Blocks::load(&self.places.blocked));
                let gate = Arc::new(RosterGate::new(cache.clone(), blocks.clone()).with_clock({
                    let clock = self.clock.clone();
                    move || clock.now()
                }));
                let (ep, port_in_use) =
                    self.listen(&key, self.options(&relay.0, true, false), gate).await.map_err(bound)?;
                let peer = Peer { id: home.id, relay: relay.0.clone(), addrs: home.addrs.clone() };
                let tunnel = Tunnel::new(ep.clone(), peer);
                let mut tasks = vec![tokio::spawn(tunnel.clone().run())];
                let machine = self.config().map(|c| c.machine).unwrap_or_default();
                let lists = Arc::new(MemberLists {
                    cache: cache.clone(),
                    blocks: blocks.clone(),
                    ep: ep.clone(),
                    clock: self.clock.clone(),
                });
                let surface = Surface::new(id, false, self.places.config.clone(), &machine, lists);
                surface.set_moves(Arc::new(home::Taker { shared: Arc::downgrade(self), home: home.id }));
                let (pairs, _nobody_pairs_here) = mpsc::channel::<PairIncoming>(1);
                let (owns, own_streams) = mpsc::channel::<OwnIncoming>(64);
                let serving = ep.clone();
                tasks.push(tokio::spawn(async move {
                    serving.serve_with(Targets { api: None, hub: None }, pairs, Some(owns)).await
                }));
                tasks.push(tokio::spawn(own::serve(surface.clone(), own_streams)));
                // The two ports that lead to the home computer, and stand in for it while it is away
                // (sb-link standin.rs).
                let take: sb_link::reach::Take = {
                    let (cache, blocks, ep, clock) = (cache.clone(), blocks.clone(), ep.clone(), self.clock.clone());
                    Arc::new(move |e: &Envelope| take_roster(&cache, &blocks, Some(&ep), e, clock.now()))
                };
                let reach = Arc::new(Reach {
                    id,
                    machine,
                    home: tunnel.clone(),
                    cache: cache.clone(),
                    surface: surface.clone(),
                    after: self.ports.away_after,
                    others: Others::new(ep.clone(), cache.clone(), take, Arc::new(|s| log(format!("keys: {s}")))),
                });
                let opts = standin::Options { away_after: self.ports.away_after, ..standin::Options::default() };
                let standin = StandIn::new(reach.clone(), opts);
                standin.set_hub_port(self.ports.hub_forward.map_or(8132, |a| a.port()));
                tasks.push(tokio::spawn(standin.clone().run()));
                let forwards = Arc::new(Mutex::new(vec![]));
                for (addr, target) in [(self.ports.api_forward, Target::Api), (self.ports.hub_forward, Target::Hub)] {
                    let Some(addr) = addr else { continue };
                    let mut row =
                        ForwardRow { target: target.name().into(), addr: addr.to_string(), ok: true, error: None };
                    // (loopback only: the port is this computer's door to home, and it is not for the network)
                    let bound = if addr.ip().to_canonical().is_loopback() {
                        tokio::net::TcpListener::bind(addr).await
                    } else {
                        Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not an address on this computer"))
                    };
                    match bound {
                        Ok(listener) => {
                            if let (Target::Hub, Ok(at)) = (target, listener.local_addr()) {
                                standin.set_hub_port(at.port());
                            }
                            tasks.push(tokio::spawn(standin.clone().serve(listener, target)));
                        }
                        Err(e) => {
                            log(format!(
                                "keys: {addr} on this computer is in use ({e}), so programs here cannot reach the \
                                 home computer's {} through it. Everything else keeps running.",
                                if target == Target::Api { "server" } else { "hub" }
                            ));
                            (row.ok, row.error) = (false, Some(e.to_string()));
                            if addr.ip().to_canonical().is_loopback() {
                                tasks.push(tokio::spawn(open_later(addr, target, standin.clone(), forwards.clone())));
                            }
                        }
                    }
                    forwards.lock().unwrap_or_else(|e| e.into_inner()).push(row);
                }
                log(format!(
                    "keys: on, connecting to the home computer {} ({}), relay {}",
                    home.name,
                    home.id.short(),
                    relay.0.as_deref().unwrap_or("none")
                ));
                let rt = Arc::new(Runtime {
                    id,
                    ep,
                    relay,
                    port_in_use,
                    print,
                    tasks: Mutex::new(tasks),
                    stopped: AtomicBool::new(false),
                    pairing: Arc::default(),
                    home: None,
                    member: Some(MemberSide {
                        home: home.clone(),
                        tunnel: tunnel.clone(),
                        forwards,
                        reach,
                        standin,
                        cache,
                        blocks,
                    }),
                });
                // The home computer before this one may be running again: it is told, as often as a home looks itself.
                let (me, r) = (self.clone(), rt.clone());
                rt.spawn(async move {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    loop {
                        me.tell_homes_before(&r).await;
                        tokio::time::sleep(Duration::from_secs(600)).await;
                    }
                });
                // The list is asked for each time the home computer is reached, and once a minute after that.
                let (me, r) = (self.clone(), rt.clone());
                rt.spawn(async move {
                    let (mut last_gen, mut pull_ok, mut last) = (0u64, true, None::<std::time::Instant>);
                    let mut shown = None::<std::time::Instant>;
                    let mut shown_wait = PULL_EVERY;
                    loop {
                        let status = tunnel.status();
                        let up = status.connected;
                        // A home computer that refuses this device is shown the list this device holds: it
                        // may be one brought back from a backup made before this device was paired.
                        if status.refused
                            && shown.is_none_or(|t| t.elapsed() >= shown_wait)
                            && let Some(m) = &r.member
                        {
                            shown = Some(std::time::Instant::now());
                            // (one that did not get through is tried again soon)
                            shown_wait = match m.reach.others.show(&tunnel.peer()).await {
                                Ok(_) => PULL_EVERY,
                                Err(_) => Duration::from_secs(5),
                            };
                        }
                        // (a list the home computer has not confirmed, or a failed initial pull, is retried soon)
                        let owed = r.member.as_ref().is_some_and(|m| m.reach.others.unshown());
                        let every = if !pull_ok {
                            Duration::from_secs(2)
                        } else if owed {
                            Duration::from_secs(5)
                        } else {
                            PULL_EVERY
                        };
                        if up && pull_due(status.conn_id, last_gen, last.map(|t| t.elapsed()), every) {
                            last_gen = status.conn_id;
                            pull_ok = me.pull(&r).await.is_ok();
                            me.drop_kept(&tunnel, &r.member.as_ref().map_or(r.id, |m| m.home.id)).await;
                            last = Some(std::time::Instant::now());
                        }
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                });
                Ok(rt)
            }
        }
    }

    /// Now and then, while running: remembers where home was last reached, so the next start can go straight
    /// there, and wakes the home's publish loop when a connected computer's address isn't on the list yet.
    fn upkeep(&self, rt: &Runtime, cfg: Option<&NodeConfig>) {
        if let Some(h) = &rt.home {
            let held = h.held.get();
            let missing = rt.ep.peers().into_iter().any(|p| {
                p.remote.is_some_and(|at| {
                    held.as_ref().and_then(|r| r.device(&p.id)).is_some_and(|d| d.addrs.first() != Some(&at))
                })
            });
            if missing {
                h.publish_wake.notify_one();
            }
            return;
        }
        let (Some(m), Some(cfg)) = (&rt.member, cfg) else { return };
        let Some(home) = &cfg.home else { return };
        let Some(at) = m.tunnel.status().remote else {
            // Not reached where it was: the home computer may have moved to one of the other computers, so the
            // places those were last reached are tried as well (its id is the same wherever it is).
            if !m.tunnel.status().connected {
                let mut addrs = home.addrs.clone();
                // (a home whose port is in use calls its computers from another one: `ask_witnesses`)
                if let Some(a) = rt.ep.called_from(&home.id).filter(|a| !addrs.contains(a)) {
                    addrs.insert(0, a);
                }
                if let Some(r) = m.cache.get() {
                    for a in r
                        .body
                        .devices
                        .iter()
                        .filter(|d| d.kind == Kind::Computer && d.id != rt.id)
                        .flat_map(|d| &d.addrs)
                    {
                        if !addrs.contains(a) && addrs.len() < 16 {
                            addrs.push(*a);
                        }
                    }
                }
                m.tunnel.set_addrs(addrs);
            }
            return;
        };
        if home.addrs.first() != Some(&at) {
            let mut addrs = vec![at];
            addrs.extend(home.addrs.iter().filter(|a| **a != at).take(3));
            m.tunnel.set_addrs(addrs.clone());
            let mut next = cfg.clone();
            next.home = Some(HomeConfig { addrs, ..home.clone() });
            let _ = crate::save_to(&self.places.config, &next);
        }
    }

    // ---- home: pairing ---------------------------------------------------------------------------------------

    fn home_of(rt: &Runtime) -> Result<&HomeSide, String> {
        rt.home.as_ref().ok_or_else(|| "Only the home computer does that.".to_string())
    }

    /// A new short code and link, good for ten minutes.
    pub async fn pair_new(self: &Arc<Shared>) -> Result<PairNew, Refusal> {
        let _busy = self.busy.lock().await;
        if self.kit.frozen() {
            return Err(Refusal::new("moving", home::MOVING));
        }
        let rt = self.runtime().ok_or_else(|| self.idle())?;
        let home = Shared::home_of(&rt).map_err(|e| Refusal::new("not_home", e))?;
        // A home computer that was replaced while it was off or asleep must not take a new device.
        self.look_around(&rt, Duration::from_secs(60)).await;
        if self.kit.stood_down().is_some() {
            return Err(self.idle());
        }
        if self.in_doubt(&rt) {
            return Err(Refusal::new("unsure", home::UNSURE));
        }
        if self.other_claim(&rt).is_some() {
            return Err(Refusal::new("unsure", home::CLAIMED));
        }
        let now = unix_now();
        let (secret, expires) = home.offers.mint_link(now);
        let link = PairLink {
            home: rt.id,
            relay: rt.relay.0.clone(),
            secret,
            name: sb_core::keys::invitation_label(rt.ep.addrs()),
        }
        .to_string();
        let mut code = None;
        if rt.relay.0.is_some() {
            let (c, until) = home.offers.mint_code(now);
            match self.clone().meet(rt.clone(), c.clone(), until).await {
                Ok(()) => code = Some(c.to_string()),
                Err(e) => {
                    home.offers.revoke(&Secret::from(c));
                    log(format!("keys: no short code this time ({e})"));
                }
            }
        }
        Ok(PairNew { ok: true, code, link, expires })
    }

    /// The place a short code leads to: an endpoint whose key comes from the code, at the relay, until the code
    /// is used or runs out.
    async fn meet(self: Arc<Shared>, rt: Arc<Runtime>, code: ShortCode, until: u64) -> Result<(), String> {
        let c = code.clone();
        let secret = tokio::task::spawn_blocking(move || c.rendezvous_key()).await.map_err(|e| e.to_string())?;
        let key = DeviceKey::from_bytes(secret);
        let opts = self.options(&rt.relay.0, false, true);
        let ep = LinkEndpoint::bind(&key, opts.clone(), Arc::new(Nobody)).await.map_err(|e| e.to_string())?;
        if !ep.relay_ready(Duration::from_secs(8)).await {
            ep.close().await;
            return Err("the relay didn't answer".into());
        }
        if let Some(home) = &rt.home {
            self.record_code_endpoint(&ep);
            self.answer_code(ep, key, opts, home.offers.clone(), code, until);
        }
        Ok(())
    }

    fn record_code_endpoint(&self, ep: &Arc<LinkEndpoint>) {
        let mut codes = inside(&self.code_endpoints);
        codes.retain(|c| c.strong_count() > 0);
        codes.push(Arc::downgrade(ep));
    }

    /// Pairs whoever comes to `ep` with the code, for as long as the code is good. It doesn't belong to one `Runtime`:
    /// the code goes on when the home computer's own endpoint is made again, rebuilds its own endpoint if a network
    /// change ends it, and ends with `end_codes`.
    fn answer_code(
        self: Arc<Shared>,
        ep: Arc<LinkEndpoint>,
        key: DeviceKey,
        mut opts: Options,
        offers: Arc<Offers>,
        code: ShortCode,
        until: u64,
    ) {
        opts.on = None;
        tokio::spawn(async move {
            let live = || unix_now() < until && offers.codes(unix_now()).contains(&code);
            let mut last_end: Option<std::time::Instant> = None;
            let mut current = Some(ep);
            while let Some(ep) = current.take() {
                let (tx, mut rx) = mpsc::channel::<PairIncoming>(4);
                let serving = ep.clone();
                let serve = tokio::spawn(async move { serving.serve(Targets { api: None, hub: None }, tx).await });
                let mut ending = ep.ending();
                let mut ended = false;
                while live() {
                    let inc = tokio::select! {
                        inc = rx.recv() => match inc {
                            Some(inc) => inc,
                            None => {
                                ended = ep.ended();
                                break;
                            }
                        },
                        ok = ending.wait_for(|e| *e) => {
                            ended = ok.is_ok();
                            break;
                        }
                        _ = tokio::time::sleep(Duration::from_secs(2)) => continue,
                    };
                    // (none while the endpoint is made again)
                    let ours = |rt: &Arc<Runtime>| rt.home.as_ref().is_some_and(|h| Arc::ptr_eq(&h.offers, &offers));
                    let rt = loop {
                        match self.runtime().filter(ours) {
                            None if live() => tokio::time::sleep(Duration::from_millis(50)).await,
                            rt => break rt,
                        }
                    };
                    let Some(rt) = rt else { break };
                    self.clone().host_one(rt, inc, Some(code.clone())).await;
                }
                serve.abort();
                let _ = serve.await;
                ep.close().await;
                drop(ep);
                if !ended || !live() {
                    break;
                }
                if last_end.replace(std::time::Instant::now()).is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
                log("keys: a short code's endpoint stopped by itself, starting it again");
                while live() {
                    if let Ok(next) = LinkEndpoint::bind(&key, opts.clone(), Arc::new(Nobody)).await {
                        if opts.relay.is_some() && !next.relay_ready(Duration::from_secs(8)).await {
                            next.close().await;
                        } else {
                            self.record_code_endpoint(&next);
                            current = Some(next);
                            break;
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        });
    }

    /// One device's pairing exchange.
    async fn host_one(self: Arc<Shared>, rt: Arc<Runtime>, mut inc: PairIncoming, code: Option<ShortCode>) {
        let Some(home) = &rt.home else { return };
        let channel = inc.channel;
        let binding = Binding { host: inc.host.0, joiner: inc.joiner.0, channel: &channel };
        let about = pairing::Home { id: rt.id, name: home.name.clone(), relay: rt.relay.0.clone() };
        let select = match &code {
            Some(c) => Select::Code(c),
            None => Select::Link,
        };
        let (me, minting) = (self.clone(), rt.clone());
        let turn = Mutex::new(None);
        let held = &turn;
        let previous = Mutex::new(None);
        let prior = &previous;
        let mint = |req: Request| async move {
            let now = minting.pairing.clone().write_owned().await;
            *inside(prior) = home.paired.get(&req.id);
            *inside(held) = Some(now);
            me.mint(&minting, req).await
        };
        let joiner = inc.joiner;
        match pairing::host(&mut inc.stream, &home.offers, select, &binding, &about, unix_now(), mint).await {
            Ok(j) => {
                log(format!("keys: paired {} ({})", j.about.name, j.id.short()));
                *inside(&turn) = None;
                self.publish_while_up(&rt).await;
            }
            Err(PairError::Undelivered { error, .. }) => {
                // it was added and never heard so: take it out again, here and at the hub
                let before = inside(&previous).take();
                if let Err(e) = home.paired.undo_join(&joiner, before) {
                    log(format!("keys: the pairing rollback could not be saved ({e}). Retrying."));
                }
                rt.ep.cut(&joiner);
                self.finish_removals(&rt).await;
                log(format!("keys: the pairing answer never arrived ({error})"));
            }
            Err(e) => log(format!("keys: a pairing attempt failed: {e}")),
        }
        *inside(&turn) = None;
        // (whatever still holds an endpoint that ended keeps its port from the next one)
        let mut ending = rt.ep.ending();
        drop(rt);
        tokio::select! {
            _ = ending.wait_for(|ended| *ended), if code.is_none() => {}
            _ = inc.finish() => {}
        }
    }

    /// `publish`, given up when the endpoint ends: the next one does it at its start.
    async fn publish_while_up(&self, rt: &Runtime) {
        let mut ending = rt.ep.ending();
        tokio::select! {
            _ = ending.wait_for(|ended| *ended) => {}
            _ = self.publish(rt) => {}
        }
    }

    async fn hub(&self, method: &str, path: &str, body: Option<&Value>, secs: u64) -> Result<(u16, Value), String> {
        crate::http_json(&self.ports.hub_now().to_string(), method, path, body, Duration::from_secs(secs)).await
    }

    /// Adds a device that proved it holds a code or link: a computer also gets a name and a token at the hub,
    /// made the way Add a machine makes them, so the hub needs to know nothing new.
    async fn mint(&self, rt: &Runtime, req: Request) -> Result<Grant, String> {
        if self.kit.frozen() {
            return Err(home::MOVING.into());
        }
        let home = Shared::home_of(rt)?;
        // (the answer couldn't get back, or this home's list is no longer `rt`'s to change)
        let over = || match rt.stopped.load(Ordering::SeqCst) || rt.ep.ended() {
            true => Err("the home computer is starting its connection again, so try again in a moment".to_string()),
            false => Ok(()),
        };
        over()?;
        if self.kit.stood_down().is_some() {
            return Err(self.idle().text);
        }
        if self.in_doubt(rt) {
            return Err(home::UNSURE.into());
        }
        if self.other_claim(rt).is_some() {
            return Err(home::CLAIMED.into()); // (the code was made before anybody told this home)
        }
        let before = home.paired.get(&req.id);
        // The pairing form can still have the factory name after a rename in Devices.
        let label = before
            .as_ref()
            .filter(|d| d.kind == req.about.kind && !d.name.trim().is_empty())
            .map_or(&req.about.name, |d| &d.name);
        let mut grant = Grant::default();
        if req.about.kind == Kind::Computer {
            // (a computer that was removed and now has a new code: its old token goes first)
            self.finish_removals(rt).await;
            let _one = home.tokens.lock().await;
            let removing = home.paired.removing();
            // a computer that pairs again keeps its name: its old link is taken away first
            let known = before.as_ref().and_then(|d| d.machine.clone());
            if let Some(m) = &known {
                let _ = self.hub("POST", &format!("/internal/unpair/{m}"), Some(&json!({})), 20).await;
            }
            let base = known.unwrap_or_else(|| crate::name_from(&req.about.name));
            let mut made = None;
            for n in 1..=9u32 {
                let name = if n == 1 { base.clone() } else { format!("{}{n}", &base[..base.len().min(31)]) };
                if removing.iter().any(|r| r.machine == name) {
                    continue; // the hub is still to forget the computer that had this name
                }
                let (status, v) = self.hub("POST", "/internal/pair", Some(&json!({})), 20).await?;
                let Some(code) = v["code"].as_str().filter(|_| status == 200) else {
                    return Err(format!("the hub on the home computer answered {status}"));
                };
                let body = json!({"code": code, "name": name, "label": label, "os": req.about.os});
                let (status, v) = self.hub("POST", "/pair", Some(&body), 20).await?;
                match (status, v["machine"].as_str(), v["token"].as_str()) {
                    (200, Some(m), Some(t)) => {
                        made = Some((m.to_string(), t.to_string()));
                        break;
                    }
                    (409, ..) => continue, // that name is another computer's: try the next
                    _ => {
                        let why = v["error"].as_str().map(str::to_string);
                        return Err(why.unwrap_or_else(|| format!("the hub on the home computer answered {status}")));
                    }
                }
            }
            let (machine, token) = made.ok_or("every name for this computer is taken at the hub")?;
            home.asked.lock().unwrap_or_else(|e| e.into_inner()).remove(&machine);
            grant = Grant { machine: Some(machine), token: Some(token) };
        }
        let device = Device {
            id: req.id,
            name: label.clone(),
            kind: req.about.kind,
            machine: grant.machine.clone(),
            paired: unix_now(),
            via: req.via,
        };
        let couldnt = |e| format!("the list of paired devices couldn't be saved ({e})");
        if let Err(why) = over().and_then(|()| home.paired.add(device).map_err(couldnt)) {
            if let Some(m) = &grant.machine {
                let _ = self.hub("POST", &format!("/internal/unpair/{m}"), Some(&json!({})), 20).await;
            }
            return Err(why);
        }
        Ok(grant)
    }

    // ---- home: the list ---------------------------------------------------------------------------------------

    pub fn devices(&self) -> Result<Vec<DeviceRow>, String> {
        let rt = self.running()?;
        let home = Shared::home_of(&rt)?;
        // never an empty list for one that cannot be read: the server forgets the phones that are not on it
        let listed = home
            .paired
            .read_list()
            .map_err(|why| format!("The list of paired devices can't be read ({why}), so every device is refused."))?;
        let peers = rt.ep.peers();
        let held = home.held.get();
        let took = home.took.lock().unwrap_or_else(|e| e.into_inner()).clone();
        Ok(listed
            .into_iter()
            .map(|d| {
                let peer = peers.iter().find(|p| p.id == d.id);
                DeviceRow {
                    ver: held.as_ref().and_then(|r| r.device(&d.id)).and_then(|k| k.ver.clone()),
                    // (what the last list says stands until this helper has asked for itself, so a home
                    // computer that just started still says who answers while it is away)
                    answers_away: d
                        .machine
                        .as_ref()
                        .and_then(|m| took.get(m).copied())
                        .or_else(|| held.as_ref().and_then(|r| r.device(&d.id)).and_then(|k| k.own)),
                    // A connection that is up now was seen now, however long ago it last opened a stream.
                    last_seen: if peer.is_some() { Some(unix_now()) } else { rt.ep.last_seen(&d.id) },
                    path: peer.and_then(|p| p.path).map(|p| p.name().to_string()),
                    rtt_ms: peer.and_then(|p| p.rtt_ms),
                    ..DeviceRow::of(d)
                }
            })
            .collect())
    }

    /// Forgets a device: it is refused from now on, what it had open is closed, and a computer's link at the
    /// hub is taken away with it. None when no such device was paired. A hub that is down hears of it later
    /// (`finish_removals`): the removal is on disk by then, and `Removed::Waiting` says part of it is still to
    /// come.
    pub async fn remove(self: &Arc<Shared>, id: &DeviceId) -> Result<Option<Removed>, String> {
        if self.kit.frozen() {
            return Err(home::MOVING.into());
        }
        let rt = self.running()?;
        let home = Shared::home_of(&rt)?;
        let device = home.paired.get(id);
        let was = home.paired.expel(id).map_err(|e| format!("The list of paired devices couldn't be saved ({e})."))?;
        rt.ep.cut(id);
        rt.ep.sweep();
        if was {
            log(removed_line(device.as_ref(), id));
            // the other computers hear it now: the list is signed without it and sent to each of them
            let (me, r) = (self.clone(), rt.clone());
            tokio::spawn(async move { me.publish_while_up(&r).await });
        }
        if !was {
            return Ok(None);
        }
        let Some(m) = device.and_then(|d| d.machine) else { return Ok(Some(Removed::Done)) };
        for (m, why) in self.finish_removals(&rt).await {
            log(format!("keys: removed {m}, but the hub has not forgotten it yet ({why}): asking again until it has"));
        }
        let waiting = home.paired.removing().iter().any(|r| r.machine == m);
        Ok(Some(if waiting { Removed::Waiting } else { Removed::Done }))
    }

    /// Renames a paired device on disk and publishes an updated signed roster so offline copies stay in sync (#525).
    pub async fn rename(self: &Arc<Shared>, id: &DeviceId, name: &str) -> Result<bool, String> {
        if self.kit.frozen() {
            return Err(home::MOVING.into());
        }
        let rt = self.running()?;
        let home = Shared::home_of(&rt)?;
        let changed = home.paired.rename(id, name).map_err(|e| {
            if e.kind() == std::io::ErrorKind::InvalidInput {
                "Use a name with 1 to 64 characters.".into()
            } else {
                format!("The list of paired devices couldn't be saved ({e}).")
            }
        })?;
        if changed {
            let (me, r) = (self.clone(), rt.clone());
            tokio::spawn(async move { me.publish_while_up(&r).await });
        }
        Ok(changed)
    }

    /// Asks the hub to forget each computer that was removed and that it may still know. Until it has, the
    /// computer's token opens the hub, so this is asked again every few seconds, and after a restart. The ones
    /// still to do, each with why.
    async fn finish_removals(&self, rt: &Runtime) -> Vec<(String, String)> {
        let Some(home) = &rt.home else { return vec![] };
        if let Err(e) = home.paired.retry_rollback() {
            log(format!("keys: the pairing rollback still needs saving ({e}). Retrying."));
        }
        if home.paired.removing().is_empty() {
            return vec![];
        }
        let _one = home.tokens.lock().await;
        let mut left = vec![];
        for r in home.paired.removing() {
            let m = r.machine;
            let why = match self.hub("POST", &format!("/internal/unpair/{m}"), Some(&json!({})), 5).await {
                Ok((200 | 404, _)) => match home.paired.forgotten(&m) {
                    Ok(()) => {
                        // (a computer that gets this name with a new code is a new one)
                        home.asked.lock().unwrap_or_else(|e| e.into_inner()).remove(&m);
                        continue;
                    }
                    Err(e) => format!("the list of paired devices couldn't be saved: {e}"),
                },
                Ok((s, _)) => format!("it answered {s}"),
                Err(e) => e,
            };
            left.push((m, why));
        }
        left
    }

    /// The computers that were removed and that the hub has not forgotten yet, by the names people know.
    pub fn removing(&self) -> Vec<String> {
        let Some(rt) = self.runtime() else { return vec![] };
        let named = |r: sb_link::paired::Removing| if r.name.is_empty() { r.machine } else { r.name };
        rt.home.as_ref().map(|h| h.paired.removing().into_iter().map(named).collect()).unwrap_or_default()
    }

    // ---- home: the signed list of devices ---------------------------------------------------------------------

    /// Signs the list of devices again when it changed, or when the last one is `RESIGN_EVERY` old, and sends
    /// it to every linked computer. A change in who is on it raises `seq`; anything else moves `at` only.
    ///
    /// A last list that is dated well ahead of the clock here was signed while the clock was ahead (or the clock is
    /// behind now, which looks the same from here). The next change is dated by the clock and wins by its number. With
    /// no change, that is done once the clock has said so for REDATE_AFTER: a computer that starts with a wrong clock
    /// has it put right within minutes.
    pub async fn publish(&self, rt: &Runtime) {
        let Some(home) = &rt.home else { return };
        let signed = {
            let _one = home.signing.lock().await;
            let nodes = match self.hub("GET", "/internal/nodes", None, 20).await {
                Ok((200, v)) => v["nodes"].as_array().cloned().unwrap_or_default(),
                _ => vec![],
            };
            let last = home.held.get();
            let peers = rt.ep.peers();
            let here = |a: &SocketAddr| !a.ip().is_unspecified() && (self.kit.one_machine() || !a.ip().is_loopback());
            let machine = self.config().map(|c| c.machine).filter(|m| !m.is_empty());
            // This computer is named as the server names it: the label the hub has for its machine. When the
            // hub does not say just now, the name on the last list stands, so the list is not signed again for
            // a hub that was slow to answer; the host name is for a home computer that runs no chats.
            let label = machine
                .as_deref()
                .and_then(|m| nodes.iter().find(|n| n["name"] == m))
                .and_then(|n| n["label"].as_str())
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .or_else(|| last.as_ref().and_then(|l| l.device(&rt.id)).map(|d| d.name.clone()))
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| home.name.clone());
            let took = home.took.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let mut devices = vec![RosterDevice {
                id: rt.id,
                name: label.clone(),
                kind: Kind::Computer,
                machine,
                ver: Some(crate::VERSION.to_string()),
                own: Some(true),
                addrs: rt.ep.addrs().into_iter().filter(here).take(roster::MAX_ADDRS).collect(),
            }];
            let Ok(paired) = home.paired.read_list() else { return };
            for d in paired {
                // (what was known and cannot be asked just now is kept: a computer that is off has a version too)
                let known = last.as_ref().and_then(|l| l.device(&d.id));
                let node = d.machine.as_deref().and_then(|m| nodes.iter().find(|n| n["name"] == m));
                let ver = node
                    .and_then(|n| n["version"].as_str())
                    .filter(|v| !v.is_empty())
                    .map(str::to_string)
                    .or_else(|| known.and_then(|k| k.ver.clone()));
                let mut addrs: Vec<SocketAddr> =
                    peers.iter().find(|p| p.id == d.id).and_then(|p| p.remote).into_iter().collect();
                for a in known.map(|k| k.addrs.as_slice()).unwrap_or(&[]) {
                    if !addrs.contains(a) && addrs.len() < roster::MAX_ADDRS {
                        addrs.push(*a);
                    }
                }
                // (what this helper found out since it started, else what the last list said)
                let own = match (&d.kind, &d.machine) {
                    (Kind::Computer, Some(m)) => took.get(m).copied().or_else(|| known.and_then(|k| k.own)),
                    _ => None,
                };
                devices.push(RosterDevice {
                    id: d.id,
                    name: d.name,
                    kind: d.kind,
                    machine: d.machine,
                    ver,
                    own,
                    addrs,
                });
            }
            // (a claim only ever rises, and stays as it is once this computer has stepped back)
            let _claim = self.kit.claiming.lock().unwrap_or_else(|e| e.into_inner());
            if self.kit.stood_down().is_some() {
                return;
            }
            // (nor does one that was stopped while it asked the hub: what is on the disk is another one's by now)
            if rt.stopped.load(Ordering::SeqCst) {
                return;
            }
            let store = Store::new(&self.places.roster_state).private().bak(Bak::Fresh);
            let mut c = store.load_json::<Counters>().0.unwrap_or_default();
            let mut claim = c.claim();
            if let Some(l) = &last
                && (l.stamp().claim(), l.body.seq) > (claim, c.seq)
            {
                (claim, c.seq) = (l.stamp().claim(), l.body.seq);
            }
            (c.v, c.restore, c.epoch, c.turn) = (1, claim.restore, claim.epoch.max(1), claim.turn);
            let now = self.clock.now();
            let ahead = last.as_ref().is_some_and(|l| l.body.at > now.saturating_add(roster::AHEAD_MAX));
            let redate = {
                let mut since = inside(&home.ahead);
                *since = since.filter(|_| ahead).or(ahead.then(std::time::Instant::now));
                since.is_some_and(|t| t.elapsed() >= REDATE_AFTER)
            };
            let after = now.max(last.as_ref().map_or(0, |l| l.body.at.saturating_add(1)));
            let body = |seq: u64, since: Option<u64>, at: u64, devices: Vec<RosterDevice>| Body {
                home: rt.id,
                home_name: label.clone(),
                restore: c.restore,
                epoch: c.epoch,
                turn: c.turn,
                seq,
                since,
                at,
                relay: rt.relay.0.clone(),
                devices,
            };
            let no = |e: RosterError| log(format!("keys: the list of devices could not be signed ({e})"));
            // Signed once to see it as the others will (names tidied), and compared with the last one.
            let draft =
                match roster::sign(&home.key, body(c.seq, last.as_ref().and_then(|l| l.body.since), after, devices)) {
                    Ok(r) => r,
                    Err(e) => return no(e),
                };
            let who = |b: &Body| {
                let devices: Vec<_> =
                    b.devices.iter().map(|d| (d.id, d.name.clone(), d.kind, d.machine.clone())).collect();
                (b.home_name.clone(), b.relay.clone(), devices)
            };
            let vers = |b: &Body| b.devices.iter().map(|d| (d.ver.clone(), d.own)).collect::<Vec<_>>();
            // (a home that was moved or restored signs again at once: its claim is how the others know it)
            let same =
                last.as_ref().is_some_and(|l| l.stamp().claim() == c.claim() && who(&l.body) == who(&draft.body));
            // (an address nobody was told yet: without it two computers on one network would not find each
            // other when there is no relay)
            let news = |l: &Roster| {
                draft.body.devices.iter().any(|d| {
                    let had = l.device(&d.id).map(|k| k.addrs.as_slice()).unwrap_or(&[]);
                    // A peer can move back to a known address. Upkeep waits for it to be first.
                    address_news(had, &d.addrs, d.id != rt.id)
                })
            };
            if let Some(l) = &last
                && same
                && !redate
                && vers(&l.body) == vers(&draft.body)
                && !news(l)
                && now < l.body.at + roster::RESIGN_EVERY
            {
                return;
            }
            let signed = if same && !redate {
                draft
            } else {
                // the number is on disk before any list carries it, so it is never given out twice
                c.seq += 1;
                if let Err(e) = store.put_json(&c, true) {
                    return log(format!(
                        "keys: {} could not be saved ({e}), so the list of devices was not signed",
                        self.places.roster_state.display()
                    ));
                }
                // (dated again only: what was decided about the devices is as old as before)
                let since = last.as_ref().filter(|_| same).map(|l| l.decided_at());
                let at = if ahead { now } else { after };
                match roster::sign(&home.key, body(c.seq, since, at, draft.body.devices)) {
                    Ok(r) => r,
                    Err(e) => return no(e),
                }
            };
            if let Err(e) = home.held.offer_own(&signed.envelope, signed.body.at) {
                return no(e);
            }
            if let Some(t) = home.held.trouble() {
                log(format!("keys: {t}"));
            }
            if ahead && signed.body.at == now {
                log("keys: the last list of devices was dated ahead of this computer's clock, so it was signed again");
            }
            if !same {
                log(format!(
                    "keys: signed the list of devices (number {}, {} on it)",
                    signed.body.seq,
                    signed.body.devices.len()
                ));
            }
            signed
        };
        let ask = json!({"verb": "node.roster", "roster": signed.envelope});
        for d in signed.body.devices.iter().filter(|d| d.id != rt.id) {
            let Some(m) = &d.machine else { continue };
            let took = match self.hub("POST", &format!("/internal/rpc/{m}?timeout=10"), Some(&ask), 15).await {
                Ok((200, a)) => took_of(&a),
                // not linked just now: it asks for the list itself the next time it connects
                _ => None,
            };
            if let Some(took) = took {
                home.took.lock().unwrap_or_else(|e| e.into_inner()).insert(m.clone(), took);
            }
        }
    }

    /// One look at whether the list needs signing, now (the supervisor's own runs once a minute).
    #[cfg(test)]
    pub async fn publish_now(&self) {
        if let Some(rt) = self.runtime() {
            self.publish(&rt).await;
        }
    }

    /// The list of devices this computer holds: the one it signed (home) or the one it took.
    pub fn roster(&self) -> Option<Arc<Roster>> {
        let rt = self.runtime()?;
        match (&rt.home, &rt.member) {
            (Some(h), _) => h.held.get(),
            (_, Some(m)) => m.cache.get(),
            _ => None,
        }
    }

    // ---- any other computer: the list of devices -------------------------------------------------------------

    /// Asks the home computer for its list of devices, over the tunnel. Ok(true): a newer one was taken.
    async fn pull(&self, rt: &Runtime) -> Result<bool, String> {
        let m = rt.member.as_ref().ok_or("this is the home computer")?;
        m.reach.others.pull(&m.tunnel).await
    }

    #[cfg(test)]
    pub async fn pull_now(&self) -> Result<bool, String> {
        match self.runtime() {
            Some(rt) => self.pull(&rt).await,
            None => Err("not running".into()),
        }
    }

    /// A computer's answer to home's `node.roster`, which reached it over the hub link: the list is taken if it
    /// is newer than the one held. Answered by this helper itself; the helper script never sees it.
    pub fn node_roster(&self, req: &Value) -> Value {
        let refuse = |kind: &str, why: String| json!({"ok": false, "error": why, "kind": kind});
        let Ok(envelope) = serde_json::from_value::<Envelope>(req["roster"].clone()) else {
            return refuse("bad_request", "That isn't a list of devices.".into());
        };
        let rt = self.runtime();
        if rt.as_ref().is_some_and(|r| r.home.is_some()) || self.mode() != Mode::Off {
            return json!({"ok": false, "is_home": true, "error": "This is the home computer."});
        }
        let done = match rt.as_ref().and_then(|r| r.member.as_ref().map(|m| (r, m))) {
            Some((r, m)) => {
                let took = take_roster(&m.cache, &m.blocks, Some(&r.ep), &envelope, self.clock.now());
                took.map(|t| (t, m.cache.stamp()))
            }
            // keys are not running here just now: the list is kept for when they are
            None => match self.config().and_then(|c| c.home) {
                Some(h) => {
                    let cache = RosterCache::load(&self.places.roster, h.id);
                    let blocks = Blocks::load(&self.places.blocked);
                    take_roster(&cache, &blocks, None, &envelope, self.clock.now()).map(|t| (t, cache.stamp()))
                }
                None => return refuse("not_here", "This computer isn't paired with a home computer.".into()),
            },
        };
        match done {
            Ok((took, have)) => json!({"ok": true, "took": took, "have": have}),
            Err(e) => refuse("bad_request", format!("That list of devices wasn't taken: {e}.")),
        }
    }

    // ---- any other computer: devices it does not answer ---------------------------------------------------

    fn member_of(rt: &Runtime) -> Result<&MemberSide, String> {
        rt.member.as_ref().ok_or_else(|| {
            "The home computer doesn't block devices. Remove one instead: switchboard-node forget <name>".to_string()
        })
    }

    /// The home computer's list of devices as this computer holds it, with the ones it blocks marked.
    pub fn roster_rows(&self) -> Result<Value, String> {
        let rt = self.running()?;
        let Some(r) = self.roster() else {
            return Ok(json!({"ok": true, "roster": null, "devices": []}));
        };
        let blocked = |id: &DeviceId| rt.member.as_ref().is_some_and(|m| m.blocks.blocks(id, r.decided()));
        let devices: Vec<Value> = r
            .body
            .devices
            .iter()
            .map(|d| {
                json!({
                    "id": d.id.to_string(), "name": d.name, "kind": d.kind, "machine": d.machine, "ver": d.ver,
                    "home": d.id == r.body.home, "this": d.id == rt.id, "blocked": blocked(&d.id),
                })
            })
            .collect();
        Ok(json!({
            "ok": true,
            "roster": {"epoch": r.body.epoch, "seq": r.body.seq, "at": r.body.at, "expires": r.expires()},
            "devices": devices,
        }))
    }

    /// Stops answering a device here, although the home computer's list names it, and cuts it off now. It
    /// lasts until the home computer's list changes. Ok: the device's name.
    pub fn block(&self, id: &DeviceId) -> Result<String, String> {
        let rt = self.running()?;
        let m = Shared::member_of(&rt)?;
        let r = m.cache.get().ok_or("This computer holds no list of devices yet.")?;
        let device = r.device(id).ok_or("That device isn't on the home computer's list.")?;
        if *id == r.body.home {
            return Err("The home computer can't be blocked.".into());
        }
        if *id == rt.id {
            return Err("That's this computer.".into());
        }
        m.blocks
            .block(*id, &device.name, r.decided(), unix_now())
            .map_err(|e| format!("{} couldn't be saved ({e}).", self.places.blocked.display()))?;
        rt.ep.cut(id);
        rt.ep.sweep();
        log(format!(
            "keys: {} ({}) is blocked on this computer until the home computer's list of devices changes",
            device.name,
            id.short()
        ));
        Ok(device.name.clone())
    }

    /// Ok(true): the device was blocked here and no longer is.
    pub fn unblock(&self, id: &DeviceId) -> Result<bool, String> {
        let rt = self.running()?;
        let m = Shared::member_of(&rt)?;
        let was =
            m.blocks.unblock(id).map_err(|e| format!("{} couldn't be saved ({e}).", self.places.blocked.display()))?;
        if was {
            log(format!("keys: {} is no longer blocked on this computer", id.short()));
        }
        Ok(was)
    }

    // ---- home: the computers that were here before keys ------------------------------------------------------

    /// Asks each computer the hub lists as online, and that is not paired yet, to switch to keys. A helper that
    /// knows how makes its key, notes where home is and answers with its id, and is paired on the spot (it
    /// already holds a token for the hub, which is how the question reached it). An older helper answers with
    /// an error: it needs an update. One that knows the question and says no says why (`why_not`). Each is asked
    /// once per version, and again after a while when what is in the way can pass.
    ///
    /// A computer that was removed is never asked: until the hub has forgotten its token it is still in
    /// `removing`, and after that only a new code links it. (Who is paired is read before the hub's list, so a
    /// computer removed in between is still seen as paired this time.)
    pub async fn walk(&self, rt: &Runtime) {
        let Some(home) = &rt.home else { return };
        let Ok(paired) = home.paired.read_list() else { return };
        let removing = home.paired.removing();
        let Ok((200, v)) = self.hub("GET", "/internal/nodes", None, 20).await else { return };
        for n in v["nodes"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
            let (Some(name), true) = (n["name"].as_str(), n["online"].as_bool().unwrap_or(false)) else { continue };
            let version = n["version"].as_str().unwrap_or("").to_string();
            if paired.iter().any(|d| d.machine.as_deref() == Some(name))
                || removing.iter().any(|r| r.machine == name)
                || home.paired.removing().iter().any(|r| r.machine == name)
                || home.asked.lock().unwrap_or_else(|e| e.into_inner()).get(name).is_some_and(|a| {
                    a.state != "paired" && a.version == version && a.again.is_none_or(|t| std::time::Instant::now() < t)
                })
            {
                continue;
            }
            let ask = json!({"verb": "node.keys", "home": {
                "id": rt.id.to_string(), "name": home.name, "relay": rt.relay.0, "addrs": rt.ep.addrs(),
            }});
            let Ok((status, a)) = self.hub("POST", &format!("/internal/rpc/{name}?timeout=30"), Some(&ask), 45).await
            else {
                continue;
            };
            if status != 200 || a["is_home"] == true {
                continue; // the question did not get there, or it is this computer: nothing to note
            }
            let id = a["id"].as_str().and_then(|s| s.parse::<DeviceId>().ok()).filter(|id| id.is_key() && *id != rt.id);
            let (state, why, passes) = match (a["ok"].as_bool(), id) {
                (Some(true), Some(id)) => {
                    let label = n["label"].as_str().filter(|l| !l.is_empty()).unwrap_or(name);
                    let device = Device {
                        id,
                        name: label.to_string(),
                        kind: Kind::Computer,
                        machine: Some(name.to_string()),
                        paired: unix_now(),
                        via: Via::Upgrade,
                    };
                    match home.paired.add_from_walk(device) {
                        Ok(()) => {
                            log(format!("keys: {name} switched to keys ({})", id.short()));
                            ("paired", None, false)
                        }
                        Err(e) => {
                            log(format!("keys: {name} could not be added to the paired list ({e})"));
                            continue;
                        }
                    }
                }
                _ => match why_not(name, &a) {
                    None => ("needs update", Some(format!("{name} needs an update before it can use keys.")), false),
                    Some((why, passes)) => ("can't", Some(why), passes),
                },
            };
            let again = passes.then(|| std::time::Instant::now() + ASK_AGAIN);
            let mut asked = home.asked.lock().unwrap_or_else(|e| e.into_inner());
            let was = asked.insert(name.to_string(), Asked { version, state, why: why.clone(), again });
            if let Some(w) = why
                && was.and_then(|a| a.why).as_ref() != Some(&w)
            {
                log(format!("keys: {w}"));
            }
        }
    }

    /// One walk, now (the supervisor's own runs once a minute).
    #[cfg(test)]
    pub async fn walk_now(&self) {
        if let Some(rt) = self.runtime() {
            self.walk(&rt).await;
        }
    }

    /// A computer's answer to home's `node.keys`, which reached it over the hub link it already has: makes
    /// this computer's key, notes where home is, and says who this computer is.
    ///
    /// A no carries a "kind", which is how home tells it from a helper that does not know the question:
    /// `bad_request`, `other_home`, `key_in_use` (by another helper here) or `files` (the settings or the key can't
    /// be read or saved).
    pub fn node_keys(&self, req: &Value) -> Value {
        let refuse = |kind: &str, why: &str| json!({"ok": false, "kind": kind, "error": why});
        if self.mode() != Mode::Off {
            return json!({"ok": false, "is_home": true, "error": "This is the home computer."});
        }
        let h = &req["home"];
        let Some(id) = h["id"].as_str().and_then(|s| s.parse::<DeviceId>().ok()).filter(DeviceId::is_key) else {
            return refuse("bad_request", "The home computer didn't say who it is.");
        };
        let relay = h["relay"].as_str().filter(|r| !r.is_empty()).map(str::to_string);
        if relay.as_deref().is_some_and(|r| !valid_relay(r)) {
            return refuse("bad_request", "The relay address isn't one.");
        }
        let addrs: Vec<SocketAddr> = h["addrs"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str()?.parse().ok()).take(8).collect())
            .unwrap_or_default();
        let Some(mut cfg) = self.config() else { return refuse("files", "Its settings can't be read.") };
        if cfg.home.as_ref().is_some_and(|old| old.id != id) {
            return refuse(
                "other_home",
                "This computer is paired with another home computer. Pair it again to move it.",
            );
        }
        if self.held_elsewhere() {
            return refuse("key_in_use", "Another switchboard-node on this computer is using its key.");
        }
        let (key, _) = match self.key() {
            Ok(k) => k,
            Err(e) => return refuse("files", &sentence(&e)),
        };
        let name: String = h["name"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(64).collect();
        cfg.home = Some(HomeConfig { id, relay, name, addrs });
        if let Err(e) = crate::save_to(&self.places.config, &cfg) {
            return refuse("files", &format!("Its settings couldn't be saved ({e})."));
        }
        self.reload.notify_one();
        json!({"ok": true, "id": key.id().to_string(), "name": crate::hostname_label(), "os": crate::os_name(),
               "version": crate::VERSION})
    }

    // ---- any other computer: joining -------------------------------------------------------------------------

    // A broken connection can lose the welcome after home has added this device.
    fn pairing_declined(error: &PairError) -> bool {
        matches!(
            error,
            PairError::WrongCode
                | PairError::Gone
                | PairError::Busy
                | PairError::Refused(_)
                | PairError::OtherHome
                | PairError::Version(_)
        )
    }

    /// Pairs this computer with a home computer, from a short code or a link, and writes what it learned to
    /// node.json. `addrs` are addresses to try for home when the link names no relay.
    ///
    /// A computer that is paired with one home computer is not moved to another unless `replace` says so: a code
    /// or link from a different home is turned down with kind `other_home`, and nothing is changed here or
    /// there (as `pair <hub> <code>` will not write over a link to another hub). Pairing again with the same
    /// home needs no such word.
    pub async fn join(
        &self,
        typed: &str,
        name: Option<String>,
        addrs: Vec<SocketAddr>,
        replace: bool,
    ) -> Result<Welcome, Refusal> {
        let input = PairInput::parse(typed)
            .map_err(|e| Refusal::new("bad_input", format!("That isn't a pairing code or link ({e}).")))?;
        let _busy = self.busy.lock().await;
        // A link says which home computer it is from: one from another home is turned down before anything
        // here is stopped. (A code does not say; the home computer it leads to turns this computer down.)
        if let (PairInput::Link(link), Some(old), false) = (&input, self.config().and_then(|c| c.home), replace)
            && old.id != link.home
            && self.mode() == Mode::Off
        {
            return Err(other_home(&old));
        }
        let mut discard_key = false;
        let r = self.join_with(input, name, addrs, replace, &mut discard_key).await;
        if r.is_err() && discard_key {
            // a key made only for a pairing that did not happen is nobody's: the next try makes another
            let name = self.places.key.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let _ = std::fs::remove_file(&self.places.key);
            let _ = std::fs::remove_file(self.places.key.with_file_name(format!("{name}.bak")));
        }
        self.reload.notify_one(); // keys were stopped for this: start them again, paired or not
        r
    }

    async fn join_with(
        &self,
        input: PairInput,
        name: Option<String>,
        addrs: Vec<SocketAddr>,
        replace: bool,
        discard_key: &mut bool,
    ) -> Result<Welcome, Refusal> {
        let no = |kind: &'static str, text: &str| Err(Refusal::new(kind, text));
        if self.mode() != Mode::Off {
            return no("is_home", "This is the home computer. Other computers pair with it, not the other way round.");
        }
        if self.kit.unfinished() {
            return no(
                "moving",
                "A move of the home computer was started on this computer and didn't finish. Finish it first: \
                 switchboard-node home move --resume",
            );
        }
        let mut cfg = self.config().unwrap_or_default();
        let old = cfg.home.clone();
        self.stop().await; // one endpoint with this key at a time
        if !self.take_lock() {
            return no(
                "key_in_use",
                "Another switchboard-node on this computer is using its key. Stop it and try again.",
            );
        }
        // (a computer that stood down as the home computer still holds that key: it never pairs with it)
        self.drop_home_key();
        let (key, found) = self.key().map_err(|e| Refusal::new("key", e))?;
        *discard_key = found == Found::Made;
        // (a computer that was paired before knows its home's relay: pairing again by code goes through that)
        let own = self.relay_for(Some(&cfg), cfg.home.as_ref()).0;
        let (peer, secret) = match input {
            PairInput::Link(link) => {
                let relay = if cfg.relay.is_some() || self.env_relay.is_some() { own } else { link.relay.clone() };
                let routes =
                    if addrs.is_empty() { sb_core::keys::invitation_addresses(&link.name) } else { addrs.clone() };
                (Peer { id: link.home, relay, addrs: routes }, Secret::from(&link))
            }
            PairInput::Code(code) => {
                let Some(relay) = own else {
                    return no(
                        "no_relay",
                        "A short code finds the home computer through a relay, and none is set here. Use the link \
                         instead, or set the relay first: switchboard-node relay <url>",
                    );
                };
                let c = code.clone();
                let id = tokio::task::spawn_blocking(move || c.rendezvous_id())
                    .await
                    .map_err(|e| Refusal::new("internal", e.to_string()))?;
                (Peer { id, relay: Some(relay), addrs: vec![] }, Secret::from(code))
            }
        };
        if peer.relay.is_none() && peer.addrs.is_empty() {
            return no(
                "link_no_relay",
                "That link names no relay, so this computer needs the home computer's address: add --addr <ip:port> \
                 (the home computer's status shows it).",
            );
        }
        // (a program started a moment ago holds a copy of the old endpoint's socket until it runs, so the port can
        // stay taken for some milliseconds after that endpoint closed)
        let mut tries = 0;
        let ep = loop {
            match LinkEndpoint::bind(&key, self.options(&peer.relay, false, false), Arc::new(Nobody)).await {
                Ok(ep) => break ep,
                Err(_) if tries < 10 => {
                    tries += 1;
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                Err(e) => return no("endpoint", &format!("The endpoint couldn't start ({e}).")),
            }
        };
        let about = About {
            name: name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| {
                let h = crate::hostname_label();
                if h.is_empty() { "computer".into() } else { h }
            }),
            kind: Kind::Computer,
            os: crate::os_name().into(),
            stays_with: old.as_ref().filter(|_| !replace).map(|o| o.id),
        };
        let result = async {
            let mut out = ep.pair_dial(&peer).await.map_err(|e| {
                if local_network_off(std::env::consts::OS, &e.to_string()) {
                    Refusal::new("local_network", LOCAL_NETWORK)
                } else if addrs.is_empty() && !peer.addrs.is_empty() {
                    Refusal::new("link_no_relay", "Couldn’t reach home. Enter its current IP address and port.")
                } else {
                    Refusal::new("unreachable", format!("Can't reach the home computer ({e})."))
                }
            })?;
            let channel = out.channel;
            let binding = Binding { host: out.host.0, joiner: out.joiner.0, channel: &channel };
            let result = pairing::join(&mut out.stream, &secret, &binding, &about).await;
            *discard_key &= result.as_ref().is_err_and(Self::pairing_declined);
            let r = result.map_err(|e| match (&e, &old) {
                (PairError::OtherHome, Some(old)) => other_home(old),
                _ => Refusal::new(e.kind(), e.message()),
            });
            let remote = out.remote();
            out.finish();
            r.map(|welcome| (welcome, remote))
        }
        .await;
        ep.close().await;
        drop(ep);
        let (welcome, remote) = result?;
        let addrs = if addrs.is_empty() { remote.into_iter().collect() } else { addrs };
        let moved = old.as_ref().is_some_and(|o| o.id != welcome.home_id);
        if let (true, false, Some(old)) = (moved, replace, &old) {
            // (only a home computer too old to look at `stays_with` gets this far: nothing is saved here, and
            // it lists this computer until somebody removes it there)
            return Err(other_home(old));
        }
        cfg.home = Some(HomeConfig {
            id: welcome.home_id,
            relay: welcome.relay.clone().or(peer.relay),
            name: welcome.home_name.clone(),
            addrs,
        });
        if let (Some(m), Some(t)) = (&welcome.machine, &welcome.token) {
            (cfg.machine, cfg.token) = (m.clone(), t.clone());
        }
        crate::save_to(&self.places.config, &cfg).map_err(|e| {
            Refusal::new(
                "save",
                format!("Paired, but the settings couldn't be saved ({e}). Pair again with a new code."),
            )
        })?;
        if moved {
            // The old home computer's list of devices, and what was blocked under it, are not the new one's.
            for file in [&self.places.roster, &self.places.blocked] {
                let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let _ = std::fs::remove_file(file);
                let _ = std::fs::remove_file(file.with_file_name(format!("{name}.bak")));
            }
            log(format!(
                "keys: this computer left the home computer {} and is paired with {} now",
                old.as_ref().map(|o| o.id.short()).unwrap_or_default(),
                welcome.home_id.short()
            ));
        }
        Ok(welcome)
    }

    fn offered_relay(&self) -> Option<&str> {
        let url = self.built_in.as_str();
        (url.starts_with("https://") && sb_link::endpoint::can_use_relay(url)).then_some(url)
    }

    pub fn connection(&self) -> Value {
        let cfg = self.config();
        let (url, source) = self.relay_for(cfg.as_ref(), cfg.as_ref().and_then(|c| c.home.as_ref()));
        let method = match url.as_deref() {
            Some(u) if Some(u) == self.offered_relay() => "switchboard",
            Some(_) => "custom",
            None if source == "tailscale" => "tailscale",
            None => "same_network",
        };
        json!({"ok": true, "method": method, "url": url, "source": source,
               "available": self.offered_relay().is_some(),
               "active": self.runtime().is_some_and(|rt| rt.relay.0 == url)})
    }

    pub async fn change_connection(&self, url: Option<&str>) -> Result<(), String> {
        let _busy = self.busy.lock().await;
        let before = self.config();
        let old = self.relay_for(before.as_ref(), before.as_ref().and_then(|c| c.home.as_ref()));
        // A device with only the old rendezvous has no way to learn a
        // replacement. Keep the working route until it can reach us directly.
        let next = match url {
            Some("switchboard") => self.offered_relay(),
            Some("tailscale" | "same_network") => None,
            other => other,
        };
        if matches!(self.role(), Role::Home)
            && old.0.is_some()
            && old.0.as_deref() != next
            && self.devices()?.iter().any(|d| d.path.as_deref() != Some("direct"))
        {
            return Err("Connect every paired device directly first. Bring it onto the same network or use Tailscale. The relay hasn’t changed.".into());
        }
        if matches!(self.role(), Role::Member(_)) && old.0.as_deref() != next {
            let confirmed = self.roster().is_some_and(|r| r.body.relay.as_deref() == next);
            let direct = self.tunnel().is_some_and(|t| t.status().path.is_some_and(|p| p.name() == "direct"));
            if !confirmed || !direct {
                return Err("Connect directly to home first. Choose the same connection there, then try again.".into());
            }
        }
        self.set_relay(url)?;
        let new = self.relay_for(self.config().as_ref(), None);
        if old != new || self.runtime().is_some_and(|rt| rt.relay != new) {
            self.stop().await;
        }
        self.reload.notify_one();
        Ok(())
    }

    /// Explicit direct choices must override even the relay remembered at pairing.
    pub fn set_relay(&self, url: Option<&str>) -> Result<(), String> {
        if self.env_relay.is_some() {
            return Err("Remove SWITCHBOARD_RELAY from the helper's startup settings first.".into());
        }
        let value = match url {
            None | Some("same_network") => "same_network",
            Some("tailscale") => "tailscale",
            Some("switchboard") => self.offered_relay().ok_or_else(|| {
                "Switchboard relay isn't available yet. Use Tailscale or connect on the same network.".to_string()
            })?,
            Some(u) if sb_link::endpoint::can_use_relay(u) => u,
            _ => return Err("Enter a relay address such as https://relay.example.com.".into()),
        };
        let mut cfg = match self.config() {
            Some(c) => c,
            None if !self.places.config.exists() => NodeConfig::default(),
            None => return Err("Couldn't read the helper settings. Check node.json and try again.".into()),
        };
        cfg.relay = Some(value.to_string());
        crate::save_to(&self.places.config, &cfg).map_err(|e| format!("The settings couldn't be saved ({e})."))?;
        self.reload.notify_one();
        Ok(())
    }

    // ---- status ------------------------------------------------------------------------------------------------

    /// Why nothing is running here: keys are off, or they are on and could not start.
    pub fn idle(&self) -> Refusal {
        if let Some(note) = self.kit.stood_down() {
            return Refusal::new("stood_down", home::stood_down_line(&note));
        }
        if self.role() == Role::Off {
            return Refusal::new("off", "Keys are off on this computer.");
        }
        let why = self.trouble.lock().unwrap_or_else(|e| e.into_inner()).clone();
        match why {
            Some(w) => Refusal::new("not_running", format!("Keys aren't running on this computer: {w}.")),
            None => Refusal::new("not_running", "Keys aren't running on this computer yet."),
        }
    }

    fn running(&self) -> Result<Arc<Runtime>, String> {
        self.runtime().ok_or_else(|| self.idle().text)
    }

    pub fn status(&self) -> Result<Status, String> {
        let rt = self.running()?;
        let cfg = self.config();
        let state = rt.ep.relay();
        let relay = RelayRow {
            url: rt.relay.0.clone(),
            source: rt.relay.1.to_string(),
            connected: state.connected,
            error: state.error,
            same_id: state.same_id,
        };
        let os = std::env::consts::OS;
        let mut problems = vec![];
        match (&relay.url, relay.connected, &relay.error) {
            (None, ..) if rt.home.is_some() => problems.push(
                "No relay is set, so other computers reach this one only where they can connect to it directly \
                 (the same network or a tailnet)."
                    .to_string(),
            ),
            (Some(_), false, Some(e)) if local_network_off(os, e) => problems.push(LOCAL_NETWORK.to_string()),
            (Some(u), false, Some(e)) => problems.push(format!("Can't reach the relay at {u} ({e}).")),
            _ => {}
        }
        problems.extend(rt.port_in_use.map(|p| port::taken_line(p, rt.ep.ports().0)));
        let refused = rt.member.as_ref().is_some_and(|m| m.tunnel.status().refused);
        problems.extend(same_key_line(relay.same_id, refused).map(str::to_string));
        let mut home = None;
        let mut away = None;
        let mut forwarders = vec![];
        if let Some(m) = &rt.member {
            if self.roster().is_some_and(|r| r.body.relay != relay.url) {
                problems.push("Home changed its relay. Check Settings > Connections on both computers.".into());
            }
            let s = m.tunnel.status();
            if !s.connected {
                match &s.error {
                    _ if s.refused => problems.push(
                        "The home computer no longer lists this computer. Pair it again: switchboard-node pair \
                         <code or link>"
                            .into(),
                    ),
                    Some(e) if local_network_off(os, e) => {
                        if !problems.iter().any(|p| p == LOCAL_NETWORK) {
                            problems.push(LOCAL_NETWORK.to_string());
                        }
                    }
                    Some(e) => problems.push(format!("Can't reach the home computer ({e}).")),
                    None => {}
                }
            }
            forwarders = m.forwards.lock().unwrap_or_else(|e| e.into_inner()).clone();
            for f in forwarders.iter().filter(|f| !f.ok) {
                problems.push(format!(
                    "{} on this computer is in use by another program, so programs here can't reach the home \
                     computer's {} through it.",
                    f.addr,
                    if f.target == "api" { "server" } else { "hub" }
                ));
            }
            away = m.standin.away();
            if m.blocks.unread() {
                problems.push(
                    "The list of devices blocked here can't be read, so this computer won't answer any device.".into(),
                );
            }
            if m.cache.get().is_some_and(|r| r.stale(self.clock.now())) {
                problems.push(
                    "The home computer's list of devices is more than 7 days old, so this computer won't answer any device until it reaches the home computer again."
                        .into(),
                );
            }
            home = Some(HomeRow {
                id: m.home.id,
                // What the home computer calls itself now, from the newest list it signed. The name written
                // down at pairing is for before any list arrives: it goes stale when the home is renamed, or
                // moved to another computer with its key.
                name: m
                    .cache
                    .get()
                    .map(|r| r.body.home_name.clone())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| m.home.name.clone()),
                connected: s.connected,
                path: s.path.map(|p| p.name().to_string()),
                rtt_ms: s.rtt_ms,
                error: s.error,
                refused: s.refused,
            });
        }
        let mut devices = 0;
        let mut updates = vec![];
        if let Some(h) = &rt.home {
            match h.paired.read_list() {
                Ok(list) => devices = list.len(),
                Err(_) => problems.push(PAIRED_UNREAD.into()),
            }
            problems.extend(self.other_claim(&rt).map(|_| home::CLAIMED.to_string()));
            problems.extend(self.to_check().then(|| home::CHECK.to_string()));
            problems.extend(self.removing().iter().map(|n| removing_line(n)));
            let asked = h.asked.lock().unwrap_or_else(|e| e.into_inner());
            updates = asked
                .iter()
                .map(|(m, a)| UpdateRow { machine: m.clone(), state: a.state.into(), why: a.why.clone() })
                .collect();
            updates.sort_by(|a, b| a.machine.cmp(&b.machine));
            problems.extend(updates.iter().filter_map(|u| u.why.clone()));
        }
        Ok(Status {
            ok: true,
            version: crate::VERSION.to_string(),
            role: if rt.home.is_some() { "home" } else { "member" }.to_string(),
            id: rt.id,
            name: crate::hostname_label(),
            machine: cfg.map(|c| c.machine).filter(|m| !m.is_empty()),
            relay,
            home,
            forwarders,
            server: rt.home.is_some().then(|| self.ports.server_now().to_string()),
            devices,
            updates,
            addrs: if rt.home.is_some() { rt.ep.addrs().iter().map(|a| a.to_string()).collect() } else { vec![] },
            roster: self.roster().map(|r| RosterRow {
                epoch: r.body.epoch,
                seq: r.body.seq,
                at: r.body.at,
                expires: r.expires(),
            }),
            away,
            problems,
        })
    }

    /// The addresses other computers can try for this one, for a link that names no relay.
    #[cfg(test)]
    pub fn addrs(&self) -> Vec<SocketAddr> {
        self.runtime().map(|r| r.ep.addrs()).unwrap_or_default()
    }

    /// Stops everything (the process is ending).
    pub async fn shutdown(&self) {
        let _busy = self.busy.lock().await;
        self.over.store(true, Ordering::SeqCst);
        self.stop().await;
        if let Some(c) = self.control.lock().unwrap_or_else(|e| e.into_inner()).take() {
            c.abort();
        }
        self.drop_lock();
        *inside(&self.next) = None;
    }
}

#[path = "home.rs"]
pub mod home;

#[path = "port.rs"]
mod port;

fn address_news(had: &[SocketAddr], now: &[SocketAddr], peer: bool) -> bool {
    (peer && now.first() != had.first()) || now.iter().any(|a| !had.contains(a))
}

#[cfg(test)]
#[path = "keys_tests.rs"]
mod tests;
