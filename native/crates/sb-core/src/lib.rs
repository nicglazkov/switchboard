//! Switchboard core: everything the apps share and nothing that draws.
//!
//! - `ask`: what a waiting chat needs, shaped by kind, and the reply each answer becomes.
//! - `api`: the server's wire format. `model`: the normalized board (sessions, machines, plan) and its rules
//!   (lamp, phrase, explain, chips). `names`, `fmt`: words and numbers, as the web app prints them.
//! - `board`: the Swimlanes grid. `actions`: what you can do with a chat. `jobs`: following server jobs.
//! - `links`: claude.ai session links as the Claude desktop app's own links.
//! - `net`: HTTP with the fallback across saved addresses. `discover`: finding the server on the local network
//!   when none is saved; `firstrun` is the empty board's search and `hostsetup` the guided setup that makes this
//!   computer the server. `cache`: the on-disk snapshot and folder trees. `durable`: files that survive a power
//!   cut, and what is done with one that cannot be read.
//! - `keys`: paired devices, pairing codes, joining a home, and the node's control API on this computer.
//! - `quiet`: starting another program without a window.
//! - `term`: terminals: the /api/term ticket, the WebSocket to the hub, and the bytes each key sends.
//! - `Core`: a small facade over all of it with owned inputs and outputs, no generics and no callbacks, so
//!   UniFFI can wrap it for SwiftUI and Compose later (see native/STACK.md).

pub mod accounts;
pub mod actions;
pub mod activity;
pub mod api;
pub mod ask;
pub mod asleep;
pub mod board;
mod board_stream;
pub mod brand;
pub mod cache;
pub mod changes;
pub mod chat_states;
pub mod compact;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod desktop_file;
pub mod discover;
pub mod durable;
pub mod failover;
pub mod far;
pub mod find;
pub mod firstrun;
pub mod flags;
pub mod fmt;
pub mod groups;
pub mod handover;
pub mod harbor;
pub mod hostsetup;
pub mod jobs;
pub mod keys;
pub mod later;
pub mod limit_switch;
pub mod links;
pub mod linuxname;
pub mod live;
pub mod master;
pub mod model;
pub mod names;
pub mod net;
pub mod places;
pub mod ports;
pub mod prep;
pub mod project_notes;
pub mod quiet;
pub mod request;
pub mod said;
pub mod search;
pub mod servers;
pub mod setup;
pub mod shared_files;
pub mod startask;
pub mod talk;
pub mod term;
pub mod todo;
pub mod update;
pub mod usage;

use std::path::PathBuf;
use std::sync::Mutex;

pub use actions::{Action, ActionId};
pub use board::{Board, Column, Tally};
pub use jobs::{Job, JobKind, JobState};
pub use model::{
    Activity, Cache, Chip, Kind, Lamp, Machine, MachineLamp, Mem, Plan, Reaped, Replaced, Session, Snapshot, TextRun,
    Tone,
};
pub use net::{BusyInfo, ContinueRequest, CoreError, NewRequest};
pub use term::{Need, TermError, TermRequest, TermTicket};

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// One folder level for the picker.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FolderLevel {
    /// The machine's Claude folder (absolute path) when known.
    pub root: Option<String>,
    pub folders: Vec<api::ApiFolder>,
}

/// What the picker shows first for a machine, from the cache when there is one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FolderStart {
    pub root: Option<String>,
    pub recent: Vec<api::ApiFolder>,
    pub top: Option<Vec<api::ApiFolder>>,
}

#[derive(Debug, Clone, Default)]
pub struct CoreConfig {
    /// Server base URLs in order of preference. Empty: look for the server on the local network.
    pub servers: Vec<String>,
    /// Override the cache dir (tests, or a second profile).
    pub cache_dir: Option<String>,
    pub user_agent: Option<String>,
}

/// The facade. Every call blocks; call it off the UI thread.
pub struct Core {
    client: net::Client,
    resume: Mutex<Option<(String, board_stream::Board)>>,
    ua: String,
    dir: Option<PathBuf>,
    folders: Mutex<cache::FolderCache>,
    folder_writer: Mutex<()>,
    /// When the snapshot was last saved, and from which server.
    saved: Mutex<Option<(f64, String)>>,
}

/// How often a refresh rewrites the saved snapshot. The board changes about once a second while chats work, and the
/// snapshot only paints the first frame of the next start, so a minute old is plenty.
pub const SAVE_EVERY: f64 = 60.0;

fn removal_complete(raw: &api::ApiSessions, bytes: &[u8], local: Option<&str>) -> bool {
    let Some(name) = local else { return false };
    let Ok(doc) = serde_json::from_slice::<serde_json::Value>(bytes) else { return false };
    let Some(machine) = raw.machines.iter().find(|m| m.name == name) else { return false };
    doc["away"].is_null()
        && machine.online == Some(true)
        && machine.slow != Some(true)
        && machine.error.is_none()
        && doc["later"].as_array().is_some_and(|a| a.len() == raw.later.len())
        && raw.later.iter().all(|i| {
            matches!(i.state.as_str(), "waiting" | "starting" | "unclear" | "started" | "failed" | "cancelled")
        })
        && doc["machines"].as_array().is_some_and(|rows| {
            rows.len() == raw.machines.len()
                && rows.iter().any(|row| {
                    row["name"] == name && row["sessions"].as_array().is_some_and(|a| a.len() == machine.sessions.len())
                })
        })
}

#[test]
fn removal_needs_a_readable_home_queue() {
    let check = |later: &str| {
        let text = format!(r#"{{"machines":[{{"name":"one","online":true,"sessions":[]}}]{later}}}"#);
        let raw = serde_json::from_str(&text).unwrap();
        removal_complete(&raw, text.as_bytes(), Some("one"))
    };
    assert!(check(r#","later":[]"#));
    assert!(!check(""));
    assert!(!check(r#","later":[null]"#));
    assert!(!check(r#","later":[{}]"#));
}

// Serialize writers before taking the snapshot so a slower old save cannot win.
// The picker only needs the data lock, even while the disk is syncing.
fn save_folders(folders: &Mutex<cache::FolderCache>, writer: &Mutex<()>, save: impl FnOnce(&cache::FolderCache)) {
    let _writer = writer.lock().unwrap_or_else(|e| e.into_inner());
    let snapshot = folders.lock().unwrap_or_else(|e| e.into_inner()).clone();
    save(&snapshot);
}

#[test]
fn saving_folders_leaves_the_picker_free() {
    let folders = Mutex::new(cache::FolderCache::default());
    let writer = Mutex::new(());
    save_folders(&folders, &writer, |snapshot| {
        assert!(writer.try_lock().is_err());
        folders.try_lock().unwrap().machines.entry("new".into()).or_default();
        assert!(snapshot.machines.is_empty());
    });
    save_folders(&folders, &writer, |snapshot| {
        assert!(snapshot.machines.contains_key("new"));
    });
    assert!(writer.try_lock().is_ok());
}

impl Core {
    pub fn new(config: CoreConfig) -> Core {
        let ua = config.user_agent.unwrap_or_else(|| format!("SwitchboardDesktop/{}", version()));
        let dir = config.cache_dir.map(PathBuf::from).or_else(cache::default_dir);
        let folders = dir.as_deref().map(cache::FolderCache::load).unwrap_or_default();
        Core {
            resume: Mutex::new(None),
            client: net::Client::new(config.servers, &ua),
            ua,
            dir,
            folders: Mutex::new(folders),
            folder_writer: Mutex::new(()),
            saved: Mutex::new(None),
        }
    }

    /// Independent routing for one home, including all its known addresses.
    pub fn for_page(&self) -> Core {
        let client = self.client.for_page();
        Core {
            client,
            resume: Mutex::new(None),
            ua: self.ua.clone(),
            dir: None,
            folders: Mutex::default(),
            folder_writer: Mutex::new(()),
            saved: Mutex::new(None),
        }
    }

    pub fn cache_dir(&self) -> Option<String> {
        self.dir.as_ref().map(|d| d.display().to_string())
    }

    /// The snapshot saved by the last good refresh, if it is less than a day old. Paints the first frame.
    pub fn cached_snapshot(&self) -> Option<Snapshot> {
        let dir = self.dir.as_ref()?;
        let (raw, at, _) = cache::load_sessions(dir, fmt::now_epoch())?;
        Some(model::normalize(&raw, at))
    }

    /// Fetches the board, saves it for the next start and returns it normalized.
    pub fn refresh(&self) -> Result<Snapshot, CoreError> {
        let (raw, bytes, base) = self.client.sessions()?;
        Ok(self.snapshot(&raw, &bytes, base))
    }

    /// A normal board can skip an unreadable row. Removal must distinguish that from an empty queue.
    pub fn removal_board(&self, local: Option<&str>) -> Result<(Snapshot, bool), CoreError> {
        let (raw, bytes, _) = self.client.sessions()?;
        let complete = removal_complete(&raw, &bytes, local);
        Ok((model::normalize(&raw, fmt::now_epoch()), complete))
    }

    /// Seed the live connection with the same bytes the server indexed for this address.
    pub fn refresh_live(&self) -> Result<Snapshot, CoreError> {
        let (raw, bytes, base) = self.client.sessions_at("/api/sessions?changes=1")?;
        let board = board_stream::Board::new(bytes);
        let snap = self.snapshot(&raw, &board.bytes, base.clone());
        *self.resume.lock().unwrap_or_else(|e| e.into_inner()) = Some((base, board));
        Ok(snap)
    }

    fn snapshot(&self, raw: &api::ApiSessions, bytes: &[u8], base: String) -> Snapshot {
        let Some(dir) = &self.dir else { return model::normalize(raw, fmt::now_epoch()) };
        // A manual refresh and the live stream can both be ready to save the same board.
        let mut saved = self.saved.lock().unwrap_or_else(|e| e.into_inner());
        let now = fmt::now_epoch();
        if saved.as_ref().is_none_or(|(at, b)| b != &base || now - *at >= SAVE_EVERY || now < *at) {
            match cache::save_sessions(dir, bytes, now, &base) {
                Ok(()) => *saved = Some((now, base)),
                Err(e) => log::warn!("could not save the snapshot: {e}"),
            }
        }
        drop(saved);
        model::normalize(raw, now)
    }

    /// The server in use ("http://192.0.2.10:8130"), once one has answered.
    pub fn server(&self) -> Option<String> {
        self.client.base()
    }

    /// The saved server addresses, in order of preference (empty: it looks on the local network).
    pub fn servers(&self) -> Vec<String> {
        self.client.resolver().candidates()
    }

    /// Replaces the saved addresses (the user typed one); the next call looks again.
    pub fn set_servers(&self, servers: Vec<String>) {
        self.client.resolver().set_candidates(servers);
    }

    /// What the probes found since the last call, (address, answered): how the saved list learns which addresses fail
    /// (servers.rs).
    pub fn take_probe_outcomes(&self) -> Vec<(String, bool)> {
        self.client.resolver().take_outcomes()
    }

    /// Whether a lookup with nothing saved searches the local network itself (on by default). The desktop app turns it
    /// off and runs its own search on the empty board (firstrun.rs), so the user picks when several servers answer.
    pub fn set_discovery(&self, on: bool) {
        self.client.resolver().set_discovery(on);
    }

    /// The user agent this app sends.
    pub fn user_agent(&self) -> String {
        self.ua.clone()
    }

    /// How devices connect to the server in use, and what is left before its network port can close. None from a
    /// server from before keys.
    pub fn keys_readiness(&self) -> Result<Option<keys::Readiness>, CoreError> {
        self.client.keys_readiness()
    }

    /// The devices paired with the home computer.
    pub fn keys_devices(&self) -> Result<Vec<keys::Device>, CoreError> {
        self.client.keys_devices()
    }

    pub fn keys_devices_at(&self, base: &str) -> Result<Vec<keys::Device>, CoreError> {
        self.client.keys_devices_at(base)
    }

    /// ... and what the home computer says about the list as a whole.
    pub fn keys_devices_and_notes(&self) -> Result<(Vec<keys::Device>, keys::ListNotes), CoreError> {
        self.client.keys_devices_and_notes()
    }

    pub fn keys_devices_and_notes_with_base(&self) -> Result<(Vec<keys::Device>, keys::ListNotes, String), CoreError> {
        self.client.keys_devices_and_notes_with_base()
    }

    /// The phones that get notifications and aren't paired.
    pub fn unpaired_phones(&self) -> Result<Vec<keys::PushPhone>, CoreError> {
        self.client.unpaired_phones()
    }

    /// Its notifications, or its widget updates, stop until its app signs up again.
    pub fn remove_phone(&self, id: &str) -> Result<(), CoreError> {
        self.client.remove_phone(id)
    }

    pub fn rename_phone(&self, id: &str, name: &str) -> Result<(), CoreError> {
        self.client.rename_phone(id, name)
    }

    pub fn rename_phone_at(&self, base: &str, id: &str, name: &str) -> Result<(), CoreError> {
        self.client.rename_phone_at(base, id, name)
    }

    pub fn setup_devices_at(&self, base: &str) -> Result<Vec<crate::keys::Device>, CoreError> {
        self.client.setup_devices_at(base)
    }

    pub fn remove_device_at(&self, base: &str, id: &str) -> Result<(), CoreError> {
        self.client.remove_device_at(base, id)
    }

    pub fn keys_remove_device(&self, id: &str) -> Result<(), CoreError> {
        self.client.keys_remove_device(id)
    }

    pub fn keys_home_stay(&self, pair: &str) -> Result<(), CoreError> {
        self.client.keys_home_stay(pair)
    }

    /// Sets how devices connect to the server: "both" turns keys on, "only" closes the network port, "off" turns
    /// keys off. The server's 409 comes back as the inner Err, in its own words.
    pub fn keys_set_mode(&self, mode: &str) -> Result<Result<bool, keys::ModeRefusal>, CoreError> {
        self.client.keys_set_mode(mode)
    }

    /// A code and a link that pair one device with the home computer.
    pub fn pair_device(&self) -> Result<keys::PairOffer, CoreError> {
        self.client.pair_device()
    }

    /// No address is saved and none was found on the local network: the app has to ask for one.
    pub fn needs_server(&self) -> bool {
        self.servers().is_empty() && self.server().is_none()
    }

    /// What the folder picker can show at once for `machine`, from the cache.
    pub fn cached_folders(&self, machine: &str) -> FolderStart {
        let folders = self.folders.lock().unwrap_or_else(|e| e.into_inner());
        let Some(f) = folders.machine(machine) else { return FolderStart::default() };
        FolderStart { root: f.root.clone(), recent: f.recent.clone(), top: f.tree.get("").cloned() }
    }

    pub fn cached_level(&self, machine: &str, parent: &str) -> Option<Vec<api::ApiFolder>> {
        self.folders.lock().ok()?.level(machine, parent).cloned()
    }

    /// One level of the folder tree ("" is the top), fetched and cached.
    pub fn folder_level(&self, machine: &str, parent: &str) -> Result<FolderLevel, CoreError> {
        let r = self.client.folders(machine, Some(parent))?;
        self.remember(machine, Some(parent), &r);
        let folders =
            if r.parent.is_some() { r.folders } else { self.cached_level(machine, parent).unwrap_or_default() };
        Ok(FolderLevel { root: r.root, folders })
    }

    /// The flat list with recents; updates the cached recents and root.
    pub fn folder_recents(&self, machine: &str) -> Result<FolderStart, CoreError> {
        let r = self.client.folders(machine, None)?;
        self.remember(machine, None, &r);
        Ok(self.cached_folders(machine))
    }

    fn remember(&self, machine: &str, parent: Option<&str>, r: &api::ApiFolders) {
        if let Ok(mut f) = self.folders.lock() {
            f.take(machine, parent, r, fmt::now_epoch());
        }
        if let Some(dir) = &self.dir {
            save_folders(&self.folders, &self.folder_writer, |snapshot| {
                let _ = snapshot.save(dir);
            });
        }
    }

    /// POST /api/action. Returns the job id for fresh, resume and handoff.
    pub fn act(&self, machine: &str, verb: &str, sid: &str, close: Option<bool>) -> Result<Option<String>, CoreError> {
        self.act_when(machine, verb, sid, close, None)
    }

    /// The same, after the user answered a need "busy": `when` "idle" (queued until the chat's work ends) or "now".
    pub fn act_when(
        &self,
        machine: &str,
        verb: &str,
        sid: &str,
        close: Option<bool>,
        when: Option<&str>,
    ) -> Result<Option<String>, CoreError> {
        Ok(self.client.action(machine, verb, sid, close, when)?.job)
    }

    /// Fork: a copy of the chat with the same history; returns the job.
    pub fn fork(&self, machine: &str, sid: &str, when: Option<&str>) -> Result<Option<String>, CoreError> {
        Ok(self.client.fork(machine, sid, when)?.job)
    }

    /// v2: Keep running on or off; returns what the server stored.
    pub fn keep(&self, machine: &str, sid: &str, on: bool) -> Result<bool, CoreError> {
        self.client.keep(machine, sid, on)
    }

    /// A task a chat sent becomes one of the person's own chats (`on` false: a sent task again).
    pub fn adopt(&self, machine: &str, sid: &str, on: bool) -> Result<(), CoreError> {
        self.client.adopt(machine, sid, on)
    }

    /// Star (favorite) on or off; returns what the server stored.
    pub fn star(&self, machine: &str, sid: &str, on: bool) -> Result<bool, CoreError> {
        self.client.star(machine, sid, Some(on))
    }

    /// A tab group change (POST /api/groups). Returns every group as the server now has them, and the server's id
    /// for a group a create made.
    pub fn group_op(&self, op: &groups::Op) -> Result<(Vec<groups::Group>, Option<String>), CoreError> {
        let r = self.client.groups(&op.body())?;
        Ok((groups::from_api(&r.groups), r.group.map(|g| g.id).filter(|id| !id.is_empty())))
    }

    /// v2: "This continues...": (machine, sid) carries on from the older chat `to`.
    pub fn link(&self, machine: &str, sid: &str, to_machine: &str, to_sid: &str) -> Result<api::ApiThread, CoreError> {
        self.client.link(machine, sid, to_machine, to_sid)
    }

    /// v2: "Not the same topic". `older` on a replaced chat: what carries on from it splits off.
    pub fn unlink(&self, machine: &str, sid: &str, older: bool) -> Result<api::ApiThread, CoreError> {
        self.client.unlink(machine, sid, older)
    }

    /// v2: the chat's thread, oldest first.
    pub fn thread(&self, machine: &str, sid: &str) -> Result<api::ApiThread, CoreError> {
        self.client.thread(machine, sid)
    }

    /// v2: older chats to link to, matching `q`, its own folder first.
    pub fn chats(&self, q: &str, exclude_machine: &str, exclude_sid: &str) -> Result<Vec<api::ApiChatPick>, CoreError> {
        Ok(self.client.chats(q, Some((exclude_machine, exclude_sid)))?.chats)
    }

    /// v2: where Auto would run a task. `rules`: the instant preview (no Claude call).
    pub fn route(
        &self,
        prompt: &str,
        folder: &str,
        rules: bool,
        chrome: bool,
        chrome_machine: Option<&str>,
    ) -> Result<api::ApiRoute, CoreError> {
        self.client.route(prompt, folder, rules, chrome, chrome_machine)
    }

    /// Where Auto would run a task for a specific agent and optional account.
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
    ) -> Result<api::ApiRoute, CoreError> {
        self.client.route_for(prompt, folder, rules, chrome, chrome_machine, agent, account)
    }

    /// GET /api/shared_files (#222): list the person's instruction, rule and saved agent files across computers.
    pub fn shared_files(&self) -> Result<shared_files::ApiSharedFiles, CoreError> {
        self.client.shared_files()
    }

    /// POST /api/shared_files/mode (#222): set per-file mode ("only_here" or "shared").
    pub fn shared_file_mode(&self, id: &str, mode: &str, source: Option<&str>) -> Result<(), CoreError> {
        self.client.shared_file_mode(id, mode, source)
    }

    /// POST /api/shared_files/diff (#222): preview unified diffs across online computers before writing.
    pub fn shared_file_diff(&self, id: &str, source: &str) -> Result<shared_files::ApiSharedDiff, CoreError> {
        self.client.shared_file_diff(id, source)
    }

    pub fn shared_diff_for(
        &self,
        id: &str,
        source: &str,
        target: &str,
    ) -> Result<shared_files::ApiSharedDiff, CoreError> {
        self.client.shared_diff_for(id, source, Some(target))
    }

    /// POST /api/shared_files/apply (#222): write a shared file to other online computers with backup.
    pub fn shared_file_apply(
        &self,
        id: &str,
        source: &str,
        source_sha256: &str,
        expected: &std::collections::HashMap<String, Option<String>>,
    ) -> Result<shared_files::ApiSharedApply, CoreError> {
        self.client.shared_file_apply(id, source, source_sha256, expected)
    }

    /// POST /api/shared_files/undo (#222): restore the last backup for a shared file.
    pub fn shared_file_undo(&self, id: &str, batch: &str) -> Result<shared_files::ApiSharedUndo, CoreError> {
        self.client.shared_file_undo(id, batch)
    }

    pub fn review_note(&self, body: &serde_json::Value) -> Result<(), CoreError> {
        self.client.review_note(body)
    }

    /// GET /api/project_notes (#223): read-only notes kept on other computers for a chat's project.
    pub fn project_notes(&self, machine: &str, sid: &str) -> Result<project_notes::ApiProjectNotes, CoreError> {
        self.client.project_notes(machine, sid)
    }

    /// One chat's own Chrome machine (None clears it).
    pub fn set_chrome(&self, machine: &str, sid: &str, chrome_machine: Option<&str>) -> Result<(), CoreError> {
        self.client.set_chrome(machine, sid, chrome_machine)
    }

    /// The chats this app has open in tabs ("machine:sid"), for `device`, and the chats where something is typed and not
    /// sent, which aren't put to sleep. Only which chats, never the text; an empty list says this app names them.
    pub fn report_tabs(&self, device: &str, tabs: &[String], drafts: &[String]) -> Result<(), CoreError> {
        self.client.tabs(&serde_json::json!({"device": device, "tabs": tabs, "drafts": drafts})).map(|_| ())
    }

    /// What a sleeping chat offers. Nothing starts.
    pub fn ask_wake(&self, machine: &str, sid: &str) -> Result<asleep::ApiWake, CoreError> {
        self.client.wake(machine, sid, None)
    }

    /// Starts a sleeping chat: the job, or None when it is up already.
    pub fn start_asleep(&self, machine: &str, sid: &str, way: asleep::Way) -> Result<Option<String>, CoreError> {
        self.start_asleep_as(machine, sid, way, true, &talk::new_id())
    }

    pub fn start_asleep_as(
        &self,
        machine: &str,
        sid: &str,
        way: asleep::Way,
        told: bool,
        id: &str,
    ) -> Result<Option<String>, CoreError> {
        if !told {
            let verb = if matches!(way, asleep::Way::Summary) { "fresh" } else { "resume" };
            return self.client.wake_legacy(machine, sid, verb, id)?.job.map(Some).ok_or_else(|| {
                CoreError::Bad("Check the board before starting this chat again. The server returned no job ID.".into())
            });
        }
        let r = self.client.wake_as(machine, sid, Some(way.how()), Some(id))?;
        match r.job {
            None if r.asleep != Some(false) => Err(CoreError::Bad(
                "The server started the task but didn't return its ID. Check the board before starting it again."
                    .into(),
            )),
            job => Ok(job),
        }
    }

    /// v2: sends a file to `machine` (where the chat runs); answers with the path there.
    pub fn upload(
        &self,
        machine: &str,
        name: &str,
        data: &[u8],
        sent: &std::sync::atomic::AtomicU64,
    ) -> Result<api::ApiUpload, CoreError> {
        self.client.upload(machine, name, data, sent)
    }

    pub fn upload_once(
        &self,
        machine: &str,
        name: &str,
        data: &[u8],
        sent: &std::sync::atomic::AtomicU64,
        id: &str,
    ) -> Result<api::ApiUpload, CoreError> {
        self.client.upload_once(machine, name, data, sent, id)
    }

    pub fn desktop_action(&self, body: &serde_json::Value, id: &str) -> Result<Option<String>, CoreError> {
        self.client.desktop_action(body, id)
    }

    /// v2: a newer build of this app on the download page, if there is one. Always None in a build with updates off
    /// (update::off_reason). The list comes from the build's feed URL when it has one, else from the server.
    pub fn update_offer(&self, bad_build: Option<&str>) -> Result<Option<update::Offer>, CoreError> {
        let (Some(key), Some(mine)) = (update::key(), update::this_build()) else { return Ok(None) };
        let app = match update::feed_url() {
            Some(feed) => update::fetch_feed(feed, &format!("SwitchboardDesktop/{}", version()))?,
            None => self.client.app_latest()?,
        };
        update::offer(&app, &key, update::platform(), mine, bad_build)
    }

    /// Settings > Server: the server's version, parts and last update (404 from a server before 0.8.11).
    pub fn server_info(&self) -> Result<api::ApiServer, CoreError> {
        self.client.server_info()
    }

    /// Settings > Server: the newest lines of the server's, the hub's or the downloads' log.
    pub fn server_logs(&self, part: &str, lines: u32) -> Result<String, CoreError> {
        self.client.server_logs(part, lines)
    }

    pub fn server_login(&self, on: bool) -> Result<(), CoreError> {
        self.client.server_login(on)
    }

    pub fn server_restart(&self) -> Result<(), CoreError> {
        self.client.server_restart()
    }

    pub fn server_update(&self, version: &str, sha256: &str) -> Result<(), CoreError> {
        self.client.server_update(version, sha256)
    }

    /// A newer server kit in the signed list (where this app's own updates come from), for a server at `server_ver`.
    /// None in a build without the update key, which can't tell a genuine list.
    pub fn server_offer(&self, server_ver: &str) -> Result<Option<update::ServerOffer>, CoreError> {
        let Some(key) = update::key() else { return Ok(None) };
        let app = match update::feed_url() {
            Some(feed) => update::fetch_feed(feed, &format!("SwitchboardDesktop/{}", version()))?,
            None => self.client.app_latest()?,
        };
        update::server_offer(&app, &key, server_ver)
    }

    /// v2, Settings: the machines as configured.
    pub fn machines(&self) -> Result<api::ApiMachines, CoreError> {
        self.client.machines()
    }

    /// v2, Settings: rename, reorder, set the folder, remove or add a machine.
    pub fn machines_edit(&self, body: &serde_json::Value) -> Result<api::ApiMachines, CoreError> {
        self.client.machines_edit(body)
    }

    /// Undo belongs to the home selected during setup, even if discovery changes mid-request.
    pub fn machines_edit_at(&self, base: &str, body: &serde_json::Value) -> Result<api::ApiMachines, CoreError> {
        self.client.machines_edit_at(base, body)
    }

    /// v2, Settings: one level of folders under a machine's home folder, to pick its Claude folder from.
    pub fn machine_folders(&self, name: &str, path: &str) -> Result<api::ApiRootDirs, CoreError> {
        self.client.machine_folders(name, path)
    }

    /// v2, Settings: a machine's MCP servers, read only and with nothing secret.
    pub fn machine_mcp(&self, name: &str) -> Result<api::ApiMcp, CoreError> {
        self.client.machine_mcp(name)
    }

    /// v2, Settings: what a machine can do, with the user's switches and lines.
    pub fn machine_caps(&self, name: &str) -> Result<api::ApiCapsView, CoreError> {
        self.client.machine_caps(name)
    }

    /// v2: what a chat runs with, for the flags drawer.
    pub fn flags_view(&self, machine: &str, sid: &str) -> Result<api::ApiFlagsView, CoreError> {
        self.client.flags_view(machine, sid)
    }

    /// v2: the changes from what it runs with to `want`, and how each applies.
    pub fn flags_plan(
        &self,
        machine: &str,
        sid: &str,
        want: &serde_json::Value,
    ) -> Result<api::ApiFlagsPlan, CoreError> {
        self.client.flags_plan(machine, sid, want)
    }

    /// v2: restarts the chat with these flags (`body` from the plan); `when` after a need "busy" ("idle" or "now").
    pub fn relaunch(
        &self,
        machine: &str,
        sid: &str,
        body: &serde_json::Value,
        when: Option<&str>,
    ) -> Result<api::ApiRelaunch, CoreError> {
        let mut b = serde_json::json!({"machine": machine, "sid": sid});
        if let Some(id) = body.get("_request_id") {
            b["_request_id"] = id.clone();
        }
        // {"edit": {...}}: only what changes (POST /api/action relaunch, the server keeps the rest of its flags)
        if let Some(edit) = body.get("edit").filter(|e| e.is_object()) {
            b["verb"] = serde_json::json!("relaunch");
            b["flags"] = edit.clone();
            if let Some(w) = when {
                b["when"] = serde_json::json!(w);
            }
            return self.client.relaunch_at("/api/action", &b);
        }
        if let Some(o) = body.as_object() {
            for k in ["model", "effort", "flags", "computer"] {
                if let Some(v) = o.get(k) {
                    b[k] = v.clone();
                }
            }
        }
        if let Some(w) = when {
            b["when"] = serde_json::json!(w);
        }
        self.client.relaunch(&b)
    }

    /// The usage panel: this week by day, the 5-hour window and week, and past weeks (GET /api/usage).
    pub fn usage(&self) -> Result<api::ApiUsage, CoreError> {
        self.client.usage()
    }

    /// Every account on every machine (GET /api/accounts).
    pub fn accounts(&self) -> Result<accounts::ApiAccounts, CoreError> {
        self.client.accounts()
    }

    /// An account change: {op: add|set|remove|key|login|logout|status, machine, ...} (POST /api/accounts).
    pub fn account_op(&self, body: &serde_json::Value) -> Result<accounts::ApiAccountReply, CoreError> {
        self.client.account_op(body)
    }

    /// An account's sign-in or sign-out terminal (POST /api/accounts op login or logout).
    pub fn account_login(&self, body: &serde_json::Value) -> Result<term::TermTicket, CoreError> {
        self.client.account_login(body)
    }

    /// Install or Update of an agent on a computer (POST /api/accounts op install or update).
    pub fn agent_setup(&self, body: &serde_json::Value) -> Result<setup::Reply, CoreError> {
        self.client.agent_setup(body)
    }

    /// One account's budget (GET /api/budget?account=).
    pub fn account_budget(&self, account: &str) -> Result<api::ApiBudget, CoreError> {
        self.client.account_budget(account)
    }

    /// One account's usage (GET /api/usage?account=).
    pub fn account_usage(&self, account: &str) -> Result<api::ApiUsage, CoreError> {
        self.client.account_usage(account)
    }

    /// Refresh on the usage panel: the account's usage asked for now (POST /api/usage/refresh).
    pub fn usage_refresh(&self) -> Result<api::ApiUsage, CoreError> {
        self.client.usage_refresh()
    }

    pub fn master_job(
        &self,
        home: &str,
        id: &str,
        op: &str,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value, CoreError> {
        self.client.master_job(home, id, op, body)
    }

    /// Changes the usage budget: {op: "set", ...}, {op: "lift"} or {op: "unlift"}.
    pub fn budget_op(&self, body: &serde_json::Value) -> Result<api::ApiBudget, CoreError> {
        self.client.budget_op(body)
    }

    /// Changes what waits to start: {op: "continue", machine, sid}, or {op, id} with cancel, retry, clear or move. The
    /// list after it.
    pub fn later_op(&self, body: &serde_json::Value) -> Result<Vec<later::Item>, CoreError> {
        self.client.later_op(body)
    }

    pub fn later_receipt(&self, body: &serde_json::Value, id: &str) -> Result<Vec<later::Item>, CoreError> {
        self.client.later_receipt(body, Some(id))
    }

    pub fn schedules_op(&self, body: &serde_json::Value) -> Result<Vec<later::Schedule>, CoreError> {
        self.client.schedules_op(body)
    }

    pub fn schedules_receipt(&self, body: &serde_json::Value, id: &str) -> Result<later::ApiSchedules, CoreError> {
        self.client.schedules_receipt(body, id)
    }

    pub fn schedule_item(&self, id: &str) -> Result<later::Schedule, CoreError> {
        self.client.schedule_item(id)
    }

    /// Updates cross-device activity history: {op: "read"|"unread"|"read_all"|"clear"|"keep", ...}.
    pub fn activity_op(&self, body: &serde_json::Value) -> Result<activity::ActivityFeed, CoreError> {
        self.client.activity_op(body)
    }

    /// One item of the queue with its whole text.
    pub fn sent_work(&self) -> Result<later::DispatchList, CoreError> {
        self.client.sent_work()
    }

    pub fn stop_sent_work(&self, id: &str) -> Result<later::Dispatch, CoreError> {
        self.client.stop_sent_work(id)
    }

    pub fn later_item(&self, id: &str) -> Result<later::Item, CoreError> {
        self.client.later_item(id)
    }

    /// Library: every tool, the defaults, and each machine's state.
    pub fn library(&self) -> Result<api::ApiLibrary, CoreError> {
        self.client.library()
    }

    /// Library: the skills and MCP servers `machine` could add to the library.
    pub fn library_sources(&self, machine: &str) -> Result<api::ApiLibrarySources, CoreError> {
        self.client.library_sources(machine)
    }

    /// Library: packs a skill or MCP server (`kind` "skill" or "mcp") on `machine` and stores it as a tool's next
    /// version. `tool` None: named after the source.
    pub fn library_import(
        &self,
        machine: &str,
        kind: &str,
        source: &str,
        tool: Option<&str>,
        description: Option<&str>,
    ) -> Result<api::ApiToolStored, CoreError> {
        let mut b = serde_json::json!({"machine": machine, "kind": kind, "source": source});
        if let Some(t) = tool.filter(|t| !t.is_empty()) {
            b["tool"] = serde_json::json!(t);
        }
        if let Some(d) = description.filter(|d| !d.is_empty()) {
            b["description"] = serde_json::json!(d);
        }
        self.client.library_import(&b)
    }

    /// Library: puts the tool's latest version on `machine` (on) or takes it off.
    pub fn library_connect(&self, tool: &str, machine: &str, on: bool) -> Result<(), CoreError> {
        self.client.library_post("connect", &serde_json::json!({"tool": tool, "machine": machine, "on": on}))
    }

    /// Library: on for every new chat, or not.
    pub fn library_defaults(&self, tool: &str, on: bool) -> Result<(), CoreError> {
        self.client.library_post("defaults", &serde_json::json!({"tool": tool, "on": on}))
    }

    /// Library: makes an older version the latest again (and pushes it to connected machines).
    /// Puts a tool in Auto or takes it out, with its "When to use" line: POST /api/library/update.
    pub fn library_auto(&self, tool: &str, auto: bool, when: &str) -> Result<(), CoreError> {
        self.client.library_post("update", &serde_json::json!({"tool": tool, "auto": auto, "when": when}))
    }

    pub fn library_rollback(&self, tool: &str, version: u32) -> Result<(), CoreError> {
        self.client.library_post("rollback", &serde_json::json!({"tool": tool, "version": version}))
    }

    /// Library: removes the tool from every machine, the defaults and every chat, and deletes it.
    pub fn library_delete(&self, tool: &str) -> Result<(), CoreError> {
        self.client.library_post("delete", &serde_json::json!({"tool": tool}))
    }

    /// Library: starts a chat on `machine` that builds `tool` from `brief` and publishes it. Returns the job.
    pub fn library_new(&self, machine: &str, tool: &str, brief: &str) -> Result<Option<String>, CoreError> {
        Ok(self.client.library_new(&serde_json::json!({"machine": machine, "tool": tool, "brief": brief}))?.job)
    }

    /// Library: sets a chat's tool list. Restarts nothing; follow with `relaunch` for a running chat.
    pub fn library_attach(&self, machine: &str, sid: &str, tools: &[String]) -> Result<(), CoreError> {
        self.client.library_post("attach", &serde_json::json!({"machine": machine, "sid": sid, "tools": tools}))
    }

    pub fn prefs(&self) -> Result<api::ApiPrefs, CoreError> {
        self.client.prefs()
    }

    pub fn options(&self) -> Result<api::ApiSetupOptions, CoreError> {
        self.client.options()
    }

    pub fn answer_options(&self, keep: bool) -> Result<(), CoreError> {
        self.client.answer_options(keep)
    }

    pub fn seen_options(&self) -> Result<(), CoreError> {
        self.client.seen_options()
    }

    /// The optional settings of the server at `base` (hostsetup::Choices).
    pub fn setup_options(&self, base: &str) -> Result<api::ApiSetupOptions, CoreError> {
        self.client.setup_options(base)
    }

    pub fn save_setup_options(&self, base: &str, body: &serde_json::Value) -> Result<api::ApiSetupOptions, CoreError> {
        self.client.save_setup_options(base, body)
    }

    /// The model picker's list from the server; None when it has none (an older server, or offline).
    pub fn models(&self) -> Option<api::ApiModels> {
        self.client.models().ok().filter(|m| !m.models.is_empty())
    }

    /// An account's own models (GET /api/models?account=), or None when the server has none for it.
    pub fn models_of(&self, account: &str) -> Option<api::ApiModels> {
        self.client.models_of(account).ok().filter(|m| !m.models.is_empty())
    }

    pub fn models_of_on(&self, account: &str, machine: &str) -> Option<api::ApiModels> {
        self.client.models_of_on(account, machine).ok().filter(|m| !m.models.is_empty())
    }

    /// What an agent on `machine` lists (GET /api/models?agent=), or None when the server has none for it.
    pub fn models_for(&self, agent: &str, machine: &str) -> Option<api::ApiModels> {
        self.client.models_for(agent, machine).ok().filter(|m| !m.models.is_empty())
    }

    pub fn spoken(&self, base: &str, body: &serde_json::Value, rid: &str) -> Result<serde_json::Value, CoreError> {
        self.client.spoken(base, body, rid)
    }

    pub fn spoken_job(&self, base: &str, id: &str) -> Result<api::ApiJob, CoreError> {
        self.client.spoken_job(base, id)
    }

    pub fn spoken_stop(&self, base: &str, machine: &str, sid: &str) -> Result<(), CoreError> {
        self.client.spoken_stop(base, machine, sid)
    }

    pub fn spoken_feed(
        &self,
        base: &str,
        machine: &str,
        sid: &str,
        after: Option<u64>,
    ) -> Result<talk::ApiTranscript, CoreError> {
        self.client.spoken_feed(base, machine, sid, after)
    }

    pub fn voice(&self, body: &serde_json::Value) -> Option<serde_json::Value> {
        self.client.voice(body)
    }

    pub fn handover_preview(&self, req: &handover::HandoverRequest) -> Result<handover::Preview, CoreError> {
        self.client.handover_preview(req)
    }

    pub fn handover(&self, req: &handover::HandoverRequest, id: &str) -> Result<Option<String>, CoreError> {
        Ok(self.client.handover(req, id)?.job)
    }

    /// Other accounts a chat at a limit can switch to, with limits, reset times, and cost notes (#167).
    pub fn limit_switch_options(&self, machine: &str, sid: &str) -> Result<limit_switch::Options, CoreError> {
        self.client.limit_switch_options(machine, sid)
    }

    /// Preview of switching a chat at a limit to another account (carries, lost, token estimate).
    pub fn limit_switch_preview(&self, body: &serde_json::Value) -> Result<handover::Preview, CoreError> {
        self.client.limit_switch_preview(body)
    }

    /// Executes an explicitly confirmed account switch at a limit.
    pub fn limit_switch_confirm(
        &self,
        req: &limit_switch::ConfirmRequest,
        id: &str,
    ) -> Result<Option<String>, CoreError> {
        Ok(self.client.limit_switch_confirm(req, id)?.job)
    }

    /// What a chat's agent still needs from the person.
    pub fn todo(&self, machine: &str, sid: &str) -> Result<todo::ApiList, CoreError> {
        self.client.todo(machine, sid)
    }

    pub fn evidence(&self, base: &str, body: &serde_json::Value) -> Result<serde_json::Value, CoreError> {
        self.client.evidence(base, body)
    }

    /// A chat's changed files, and the branch it's on.
    pub fn changes(&self, machine: &str, sid: &str, scope: &str) -> Result<changes::Changes, CoreError> {
        self.client.changes(machine, sid, scope)
    }

    /// What changed in one file of the list.
    pub fn change_file(
        &self,
        machine: &str,
        sid: &str,
        file: &changes::File,
        scope: &str,
    ) -> Result<changes::Diff, CoreError> {
        self.client.change_file(machine, sid, file, scope)
    }

    /// The pull request of a chat's branch.
    pub fn pull(&self, machine: &str, sid: &str, fresh: bool) -> Result<changes::Pull, CoreError> {
        self.client.pull(machine, sid, fresh)
    }

    /// Opens a pull request, for the person's own press.
    pub fn review_answer(&self, row: &crate::api::PermissionReview, choice: &str) -> Result<(), CoreError> {
        self.client.review_answer(row, choice)
    }

    pub fn dismiss_alert_at(&self, base: &str, id: &str) -> Result<(), CoreError> {
        self.client.dismiss_alert_at(base, id)
    }

    pub fn watch_pull(&self, body: &serde_json::Value) -> Result<(), CoreError> {
        self.client.watch_pull(body)
    }

    pub fn open_pull(&self, body: &serde_json::Value) -> Result<changes::Opened, CoreError> {
        self.client.open_pull(body)
    }

    pub fn todo_act(
        &self,
        machine: &str,
        sid: &str,
        id: &str,
        act: &todo::Act,
        rev: &serde_json::Value,
    ) -> Result<todo::ApiDone, CoreError> {
        self.client.todo_act(&act.body(machine, sid, id, rev))
    }

    /// Tells the agent what was ticked and answered, without waiting for the next message.
    pub fn todo_send(&self, machine: &str, sid: &str) -> Result<todo::ApiSent, CoreError> {
        self.client.todo_send(machine, sid)
    }

    pub fn set_prefs(&self, body: &serde_json::Value) -> Result<(), CoreError> {
        self.client.set_prefs(body)
    }

    /// Turns one opt-in switch (server/options.py) on or off: POST /api/prefs {"<key>": true|false}.
    pub fn set_option(&self, key: &str, on: bool) -> Result<(), CoreError> {
        self.client.set_prefs(&api::option_body(key, on))
    }

    pub fn search_said(&self, q: &said::Query, before: Option<&str>) -> Result<said::Found, CoreError> {
        self.client.search_said(q, before)
    }

    pub fn transcript_from(
        &self,
        machine: &str,
        sid: &str,
        what: &str,
        o: u64,
    ) -> Result<talk::ApiTranscript, CoreError> {
        self.client.transcript_from(machine, sid, what, o)
    }

    pub fn browse(&self, query: &str) -> Result<api::ApiBrowse, CoreError> {
        self.client.browse(query)
    }

    pub fn files(&self, machine: &str, folder: &str, name: Option<&str>) -> Result<api::ApiFiles, CoreError> {
        self.client.files(machine, folder, name)
    }

    /// Where the browser and New can go on a machine (GET /api/places).
    pub fn places(&self, machine: &str) -> Result<api::ApiPlaces, CoreError> {
        self.client.places(machine)
    }

    /// Before New: may Claude work in that folder yet (GET /api/folder_check).
    pub fn folder_check(&self, machine: &str, folder: &str) -> Result<api::ApiFolderCheck, CoreError> {
        self.client.folder_check(machine, folder)
    }

    /// Opens Files and Folders in System Settings on that Mac's screen.
    pub fn privacy_settings(&self, machine: &str) -> Result<bool, CoreError> {
        self.client.privacy_settings(machine)
    }

    /// "Anywhere in home" on or off for a machine: POST /api/machines {op: roam}.
    pub fn set_roam(&self, machine: &str, roam: bool) -> Result<api::ApiMachines, CoreError> {
        self.client.machines_edit(&serde_json::json!({"op": "roam", "machine": machine, "roam": roam}))
    }

    /// Turns one kind of iPhone notification on or off: POST /api/prefs {notify: {<key>: bool}}.
    pub fn set_notify(&self, key: &str, on: bool) -> Result<(), CoreError> {
        self.client.set_prefs(&api::notify_body(key, on))
    }

    pub fn pair(&self) -> Result<api::ApiPair, CoreError> {
        self.client.pair()
    }

    pub fn pending_updates(&self) -> Result<update::PendingList, CoreError> {
        self.client.pending_updates()
    }

    pub fn defer_update(&self, item: &update::ComputerUpdate) -> Result<(), CoreError> {
        self.client.defer_update(item)
    }

    pub fn subagents(&self, machine: &str, sid: &str) -> Result<talk::Subagents, CoreError> {
        self.client.subagents(machine, sid)
    }

    pub fn subagent_text(
        &self,
        machine: &str,
        sid: &str,
        id: &str,
        before: Option<u64>,
    ) -> Result<talk::ApiTranscript, CoreError> {
        self.client.subagent_text(machine, sid, id, before)
    }

    /// A chat's messages: what was written after `after`, what is before `before`, or (neither) the newest.
    pub fn transcript(
        &self,
        machine: &str,
        sid: &str,
        after: Option<u64>,
        before: Option<u64>,
    ) -> Result<talk::ApiTranscript, CoreError> {
        self.client.transcript(machine, sid, after, before)
    }

    /// The same, only what holds this text. `more`: ask on from `start`.
    pub fn find_in_chat(
        &self,
        machine: &str,
        sid: &str,
        text: &str,
        after: Option<u64>,
        before: Option<u64>,
    ) -> Result<talk::ApiTranscript, CoreError> {
        self.client.find_in_chat(machine, sid, text, after, before)
    }

    /// What a chat asks, in full.
    pub fn requests(&self, machine: &str, sid: &str) -> Result<talk::ApiRequests, CoreError> {
        self.client.requests(machine, sid)
    }

    pub fn answer(&self, machine: &str, sid: &str, id: &str, choice: talk::Choice) -> Result<(), CoreError> {
        self.client.answer(machine, sid, id, choice)
    }

    /// The person's answer to one of a chat's own requests (request.rs). The same answer twice goes in once.
    pub fn answer_request(&self, machine: &str, sid: &str, id: &str, reply: &request::Reply) -> Result<(), CoreError> {
        self.client.answer_request(machine, sid, id, reply)
    }

    /// Yes or no to a question the server asks about a sub-chat (startask.rs). Some: why nothing started after a yes.
    pub fn answer_start(&self, machine: &str, sid: &str, id: &str, yes: bool) -> Result<Option<String>, CoreError> {
        self.client.answer_start(machine, sid, id, yes)
    }

    /// Take back an active "Don't start" sub-chat decision (#655).
    pub fn clear_sub_decline(&self, machine: &str, sid: &str, id: &str) -> Result<(), CoreError> {
        self.client.clear_sub_decline(machine, sid, id)
    }

    /// A message to a chat; the job that takes it there. The same `id` is one message, however often it is sent.
    pub fn message(&self, machine: &str, sid: &str, text: &str, id: &str) -> Result<Option<String>, CoreError> {
        Ok(self.client.message(machine, sid, text, id)?.job)
    }

    /// Ends the answer a chat is writing. The chat goes on.
    pub fn interrupt(&self, machine: &str, sid: &str) -> Result<(), CoreError> {
        self.client.interrupt(machine, sid)
    }

    pub fn chat_summary(&self, machine: &str, sid: &str) -> Result<api::ApiChatSummary, CoreError> {
        self.client.chat_summary(machine, sid)
    }

    pub fn compact(&self, machine: &str, sid: &str, confirm: bool) -> Result<api::ApiCompact, CoreError> {
        self.client.compact(machine, sid, confirm)
    }

    pub fn handoff_text(&self, machine: &str, sid: &str) -> Result<String, CoreError> {
        self.client.handoff_text(machine, sid)
    }

    pub fn rename(&self, machine: &str, sid: &str, name: &str) -> Result<Option<String>, CoreError> {
        self.client.rename(machine, sid, name)
    }

    /// v2: the live stream (see `net::Client::stream`). Blocks; run it on its own thread.
    pub fn stream(&self, seen: impl FnMut(u64) -> bool) -> Result<(), CoreError> {
        self.client.stream(seen)
    }

    /// A complete snapshot, a legacy version hint, or zero to request a full read.
    /// The connection keeps its own chain when a manual read runs alongside it.
    pub fn board_stream(&self, mut seen: impl FnMut(u64, Option<(String, Snapshot)>) -> bool) -> Result<(), CoreError> {
        let home = self.client.resolver().resolve().ok_or(CoreError::Unreachable)?;
        let saved = self.resume.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut board = saved.filter(|(base, _)| base == &home).map(|(_, board)| board).unwrap_or_default();
        let since = board.id.clone();
        self.client.board_data(&since, |base, data| {
            if base != home || self.server().as_deref() != Some(base) {
                seen(0, None);
                return false;
            }
            if let Some(v) = net::legacy_version(data) {
                return seen(v, None);
            }
            let Some((next, raw)) = board.apply(data) else {
                *self.resume.lock().unwrap_or_else(|e| e.into_inner()) = None;
                seen(0, None);
                return false;
            };
            board = next;
            let snap = self.snapshot(&raw, &board.bytes, home.clone());
            *self.resume.lock().unwrap_or_else(|e| e.into_inner()) = Some((home.clone(), board.clone()));
            seen(raw.v.unwrap_or_default(), Some((home.clone(), snap)))
        })
    }

    pub fn projects(&self, body: Option<&serde_json::Value>) -> Result<serde_json::Value, CoreError> {
        self.client.projects(body)
    }

    pub fn queue_start(&self, req: &NewRequest, when: serde_json::Value, id: &str) -> Result<(), CoreError> {
        self.client.queue_start(req, when, id)
    }

    pub fn start_new(&self, req: NewRequest) -> Result<Option<String>, CoreError> {
        Ok(self.client.new_session(&req)?.job)
    }

    /// `start_new` with the request's own id: sent again with the same one, the server starts nothing twice.
    pub fn start_once(&self, req: NewRequest, id: &str) -> Result<Option<String>, CoreError> {
        Ok(self.client.new_session_once(&req, id)?.job)
    }

    pub fn continue_on(&self, req: ContinueRequest) -> Result<Option<String>, CoreError> {
        Ok(self.client.continue_session(&req)?.job)
    }

    pub fn continue_preview(&self, req: &ContinueRequest) -> Result<handover::Preview, CoreError> {
        self.client.continue_preview(req)
    }

    pub fn prep_plan(&self, machine: &str, folder: &str, project: Option<&str>) -> Result<prep::PrepPlan, CoreError> {
        self.client.prep_plan(machine, folder, project)
    }

    pub fn prep_hint(&self, machine: &str, folder: &str) -> Option<String> {
        self.client.prep_hint(machine, folder)
    }

    pub fn prep_run(&self, req: &prep::PrepRunRequest, id: &str) -> Result<prep::PrepRunResult, CoreError> {
        self.client.prep_run(req, id)
    }

    pub fn failover_set_machine(&self, machine: &str, enabled: bool) -> Result<(), CoreError> {
        self.client.failover_set_machine(machine, enabled)
    }

    pub fn release_push_guard(&self, machine: &str, sid: &str) -> Result<(), CoreError> {
        self.client.release_push_guard(machine, sid)
    }

    pub fn failover_saves(&self, machine: &str, sid: &str, enabled: bool) -> Result<(), CoreError> {
        self.client.failover_saves(machine, sid, enabled)
    }

    pub fn failover_mark_safe(&self, machine: &str, sid: &str, safe: bool) -> Result<(), CoreError> {
        self.client.failover_mark_safe(machine, sid, safe)
    }

    pub fn failover_carry_on(
        &self,
        machine: &str,
        sid: &str,
        to: Option<&str>,
    ) -> Result<failover::ForkSummary, CoreError> {
        self.client.failover_carry_on(machine, sid, to)
    }

    pub fn failover_resolve(&self, fork_id: &str, choice: &str) -> Result<failover::ForkSummary, CoreError> {
        self.client.failover_resolve(fork_id, choice)
    }

    pub fn failover_resolve_primary(
        &self,
        fork_id: &str,
        choice: &str,
        primary: Option<&str>,
    ) -> Result<failover::ForkSummary, CoreError> {
        self.client.failover_resolve_primary(fork_id, choice, primary)
    }

    pub fn cancel_card(&self, machine: &str, sid: &str, ticket: &str) -> Result<(), CoreError> {
        self.client.cancel_card(machine, sid, ticket)
    }

    pub fn model_switch_action(&self, machine: &str, sid: &str, op: &str) -> Result<(), CoreError> {
        self.client.model_switch_action(machine, sid, op)
    }

    pub fn poll_job(&self, id: &str) -> Result<api::ApiJob, CoreError> {
        self.client.job(id)
    }

    pub fn cancel_job(&self, id: &str) -> Result<(), CoreError> {
        self.client.cancel_job(id)
    }

    pub fn setup_fix(&self, machine: &str, fix: &str) -> Result<(), CoreError> {
        self.client.setup_fix(machine, fix)
    }

    /// POST /api/term: a one-use ticket for the chat's terminal, or why there is none (`TermError::Need`).
    pub fn term_ticket(&self, req: &TermRequest) -> Result<TermTicket, TermError> {
        let (status, body, base) = self.client.term(req)?;
        term::parse_ticket(status, &body, &base, req)
    }

    /// Opens a ticket's WebSocket at the given size. A ticket works once, within a minute. `history`: the hub's
    /// first snapshot brings the scrollback (false when this view kept its own, coming back after a drop).
    /// `private`: a tab opened to sign in, sign out, install or update, which is never recorded.
    pub fn term_connect(
        &self,
        ticket: &TermTicket,
        cols: u16,
        rows: u16,
        history: bool,
        private: bool,
    ) -> term::ws::Conn {
        term::ws::connect(term::ws_url(&ticket.ws, cols, rows, history), self.ua.clone(), private)
    }
}

#[cfg(test)]
#[path = "../../../testdir.rs"]
mod testdir;

pub fn evidence_png(encoded: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    if encoded.len() > 960_000 {
        return None;
    }
    let data = base64::engine::general_purpose::STANDARD.decode(encoded).ok()?;
    let w = u32::from_be_bytes(data.get(16..20)?.try_into().ok()?);
    let h = u32::from_be_bytes(data.get(20..24)?.try_into().ok()?);
    (data.starts_with(b"\x89PNG\r\n\x1a\n") && w <= 4096 && h <= 4096 && w * h <= 9_000_000).then_some(data)
}

/// Evidence stays on the chosen server. A changed ticket stops the transfer.
impl Core {
    pub fn evidence_movie(&self, base: &str, mut body: serde_json::Value, size: usize) -> Option<Vec<u8>> {
        use base64::Engine;
        if !(16..=20 * 1024 * 1024).contains(&size) {
            return None;
        }
        body["op"] = "clip-read".into();
        let mut data = Vec::with_capacity(size);
        while data.len() < size {
            body["ref"] = data.len().to_string().into();
            let result = self.evidence(base, &body).ok()?;
            let chunk = result["chunk"].as_str()?;
            if chunk.is_empty() || chunk.len() > 1_048_576 {
                return None;
            }
            let part = base64::engine::general_purpose::STANDARD.decode(chunk).ok()?;
            if part.is_empty() || part.len() > size - data.len() {
                return None;
            }
            data.extend_from_slice(&part);
        }
        Some(data)
    }
}
