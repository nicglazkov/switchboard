//! App-wide state shared by every window: the snapshot (from the disk cache first, then live), the 10 s refresh,
//! actions and the jobs they start, toasts, settings and needs-you notifications. Network calls run on the
//! background executor; the UI thread only ever swaps in finished results.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AppContext, Context, Entity, EventEmitter, Global, SharedString, SystemNotification};
use sb_core::accounts::Agent;
use sb_core::actions::{self, ActionId};
use sb_core::api::{ApiJob, ApiPrefs, ApiThreadChat};
use sb_core::asleep::Way;
use sb_core::durable;
use sb_core::setup::{self, Op, Reply};
use sb_core::talk::{self, Outcome};
use sb_core::{
    BusyInfo, ContinueRequest, Core, CoreConfig, CoreError, Job, JobKind, JobState, Lamp, NewRequest, Snapshot, cache,
    fmt, names,
};
use serde::{Deserialize, Serialize};

#[path = "work.rs"]
mod work;
pub(crate) use work::Work;

const REFRESH: Duration = Duration::from_secs(10);
/// While the home computer is away there is no live stream (the helper answers in its place, and a stream is
/// one of the things it cannot give), so the board is asked for this often instead.
const REFRESH_AWAY: Duration = Duration::from_secs(5);
const TOAST_SECS: f64 = 3.8;
/// While the usage panel is open its numbers are read again this often (seconds).
const USAGE_EVERY: f64 = 120.0;
/// How often the accounts list is read again (seconds); a minute while the Accounts window or the chip's panel is open.
const ACCOUNTS_EVERY: f64 = 300.0;
const ACCOUNTS_OPEN_EVERY: f64 = 60.0;

/// Adding an account or signing one in: the agent's own login runs in a terminal tab, and this waits for it.
#[derive(Clone, Debug, PartialEq)]
pub struct SignIn {
    pub account: String,
    pub machine: String,
    pub name: String,
    pub agent: Agent,
    /// Codex's sign-in method ("chatgpt" or "device"); None for Claude Code.
    pub method: Option<&'static str>,
    pub state: SignInState,
    /// Which try this is: a login tab or a poll from an earlier try leaves this one alone.
    pub attempt: u64,
    /// Its tab is gone or its login ended: one last look says how it went, and a new try need not wait for that.
    pub over: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SignInState {
    /// The login is open in a tab; the account is checked every few seconds.
    Waiting,
    Done,
    Failed(String),
}

/// Why a sign-in that did open came to nothing.
pub const UNFINISHED: &str = "Sign-in didn't finish. Check the terminal and try again.";

/// What a computer said when it was asked about its default account. The list leaves that account out where it's the
/// only one, so this is the only place its sign-in shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Told {
    Asking,
    /// It didn't answer, or it doesn't know.
    Unsure,
    Is(sb_core::accounts::State),
}

/// Whether `open_link` may open this URL. Links come from the server too (a chat's link, "What's new"), and the
/// app trusts whoever answers. Only web, mail and the system settings panes open; `file:`, custom app handlers and
/// the rest are refused.
pub fn link_allowed(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once(':') else { return false };
    match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" => rest.starts_with("//") && rest.len() > 2,
        "mailto" | "x-apple.systempreferences" | "ms-settings" => !rest.is_empty(),
        _ => false,
    }
}

/// Opens a link: a Claude Code session in the Claude desktop app when it is installed, anything else in the browser.
/// `shots` builds (driven tests) only log it, so a test never opens a tab or the Claude app.
pub fn open_link(cx: &mut App, url: &str) {
    if !link_allowed(url) {
        eprintln!("sb: refused to open a link with a scheme the app doesn't open: {url:.80}");
        return;
    }
    let url = &crate::claude_app::link_for(url);
    #[cfg(feature = "shots")]
    {
        let _ = cx;
        eprintln!("sb-open {url}");
    }
    #[cfg(not(feature = "shots"))]
    cx.open_url(url);
}

/// Puts text on the clipboard. `shots` builds only log it, so a test never replaces what you copied.
pub fn copy_text(cx: &mut App, text: String) {
    #[cfg(feature = "shots")]
    {
        let _ = cx;
        eprintln!("sb-copy {text}");
    }
    #[cfg(not(feature = "shots"))]
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
}
const HIDE_SECS: f64 = 30.0;
/// The open tabs go to the server at least this often, even unchanged (it forgets an app silent for 30 days).
const TABS_RESEND: f64 = 86400.0;
/// What is typed is written down once nothing was typed for this long.
const TYPED_PAUSE: Duration = Duration::from_millis(700);
/// Text that may have been deleted counts as a draft for this long.
const MAYBE_DRAFT_S: f64 = 86400.0;
/// The server takes no more than this many chats with something typed.
const DRAFTS_MAX: usize = 200;

/// A chat to start again, by itself: the board may not have it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asleep {
    pub machine: String,
    pub sid: String,
    pub title: String,
    pub label: String,
    pub agent: Option<String>,
}

/// The open tabs, and the chats with something typed and not sent. The second goes along also when it's empty: it
/// tells the server that this app names them.
type TabsSaid = (Vec<String>, Vec<String>);

/// The open tabs need sending: never sent this run, changed since, or last sent a day ago.
fn tabs_due(sent: Option<&(TabsSaid, f64)>, tabs: &TabsSaid, now: f64) -> bool {
    sent.is_none_or(|(said, at)| said != tabs || now - at >= TABS_RESEND)
}

/// Why the settings in use are not simply what settings.json held. Each carries the name the file as it was
/// found has now, beside settings.json (None when it could not even be opened, and was left alone).
#[derive(Debug, Clone, PartialEq)]
enum SettingsTrouble {
    /// Some settings did not read (a newer or older app wrote them another way): the rest are in use.
    Partial(Option<String>),
    /// The file was damaged (emptied or cut short, as a power cut leaves it): its last good copy is in use.
    Recovered(Option<String>),
    /// Damaged, with no good copy: the defaults are in use, and are not written down until a setting is changed.
    Lost(Option<String>),
}

impl SettingsTrouble {
    /// The toast's two lines.
    fn words(&self) -> (&'static str, String) {
        let kept = |k: &Option<String>| match k {
            Some(name) => format!(" The old file is saved next to it as {name}."),
            None => String::new(),
        };
        match self {
            SettingsTrouble::Partial(k) => {
                ("Some settings couldn't be read", format!("The rest were kept.{}", kept(k)))
            }
            SettingsTrouble::Recovered(k) => {
                ("The settings file was damaged", format!("Your settings are back from the last good copy.{}", kept(k)))
            }
            SettingsTrouble::Lost(k) => {
                ("The settings couldn't be read", format!("Switchboard is using its defaults.{}", kept(k)))
            }
        }
    }
}

/// settings.json as a store (sb-core durable.rs). Its copy always matches the last save, so a server or a tab
/// that was removed never comes back from the copy.
const SETTINGS_BAK: durable::Bak = durable::Bak::Fresh;

fn settings_store(path: &std::path::Path) -> durable::Store {
    durable::Store::new(path).bak(SETTINGS_BAK)
}

/// Reads the settings file.
///
/// - One that is damaged (zeros, cut short, not an object) is put aside as settings.json.bad-<time> and the last
///   good copy is used. With no copy the defaults are used, and `save_settings_quietly` does not write them down.
/// - One that is whole but has settings that no longer read keeps every setting that does, and the file as it
///   was is copied to settings.json.bad-<time> first, so the next save cannot lose what was in it.
fn load_settings(path: &std::path::Path) -> (Settings, Option<SettingsTrouble>) {
    let partial = std::cell::Cell::new(false);
    let store = settings_store(path);
    let (settings, status) = store.load(|raw| {
        partial.set(false);
        if let Ok(s) = serde_json::from_slice::<Settings>(raw) {
            return Some(s);
        }
        let Ok(serde_json::Value::Object(all)) = serde_json::from_slice::<serde_json::Value>(raw) else { return None };
        let mut kept = serde_json::Map::new();
        for (k, v) in all {
            let one = serde_json::Value::Object([(k.clone(), v.clone())].into_iter().collect());
            if serde_json::from_value::<Settings>(one).is_ok() {
                kept.insert(k, v);
            }
        }
        partial.set(true);
        Some(serde_json::from_value(serde_json::Value::Object(kept)).unwrap_or_default())
    });
    let trouble = match status {
        durable::Status::Recovered => Some(SettingsTrouble::Recovered(store.kept())),
        durable::Status::Broken => Some(SettingsTrouble::Lost(store.kept())),
        durable::Status::Ok if partial.get() => {
            let copy = durable::keep_copy(path);
            if copy.is_none() {
                log::warn!("could not keep a copy of the settings that did not read");
            }
            Some(SettingsTrouble::Partial(copy))
        }
        _ => None,
    };
    let mut settings = settings.unwrap_or_else(|| Settings { group_by_project: true, ..Settings::default() });
    // Older versions recorded the inactive Claude controls even for an ACP start.
    if !settings.last_acp_request
        && let Some((_, _, agent, account, model, effort)) = &mut settings.last_chat
        && sb_core::accounts::Agent::known(Some(agent)).is_some_and(|a| a.is_acp())
    {
        *account = None;
        model.clear();
        effort.clear();
    }
    (settings, trouble)
}

/// Writes the settings. `asked`: the user changed something, which also starts a settings file that was lost
/// over again; without it, a save the app makes by itself is refused while the file is lost (durable.rs), so
/// the defaults are not written down as if they had been chosen.
///
/// The writing is done in the background (save.rs), so the window never waits for the disk.
fn write_settings(path: &std::path::Path, settings: &Settings, asked: bool) {
    match serde_json::to_vec_pretty(settings) {
        Ok(b) => crate::save::save(crate::save::Write {
            path: path.to_path_buf(),
            bytes: Some(b),
            bak: SETTINGS_BAK,
            force: asked,
        }),
        Err(e) => log::warn!("could not save settings: {e}"),
    }
}

/// The chat a notification's tag stands for: a needs-you one is the chat's key, a job's ("job:<id>") the chat the
/// job made, else the one it came from. None when that chat is not in the list any more.
fn tag_chat(tag: &str, jobs: &[Job], known: impl Fn(&str) -> bool) -> Option<String> {
    let key = match tag.strip_prefix("job:") {
        Some(id) => {
            let j = jobs.iter().find(|j| j.id == id)?;
            match (&j.new_machine, &j.new_sid) {
                (Some(m), Some(s)) if known(&format!("{m}:{s}")) => format!("{m}:{s}"),
                _ => j.key.clone()?,
            }
        }
        None => tag.to_string(),
    };
    known(&key).then_some(key)
}

/// What `busy` calls a change to the queue: the item's id, or the chat's key for one that isn't in it yet.
pub fn later_busy(id: &str) -> String {
    format!("later:{id}")
}

/// A refresh that left before a change made here showed has the old value of what changed.
fn overtaken(edits_then: u64, edits_now: u64) -> bool {
    edits_then != edits_now
}

/// What closing a chat's tab does to the chat, from the saved setting: it stops only when that was turned on. Left
/// alone, a closed tab detaches and the chat keeps running, so looking in on a background chat never ends it.
fn tab_close_stops(setting: Option<bool>) -> bool {
    setting == Some(true)
}

/// How long a stop the person asked for here counts as theirs (a stop waiting for a reply to end can take a while).
const USER_STOP_S: f64 = 30.0 * 60.0;

fn stop_is_recent(at: f64, now: f64) -> bool {
    now - at < USER_STOP_S && now >= at - 60.0
}

/// The stops of chat `key` that closing its tab queued and that have not started yet.
fn stops_from_close(jobs: &[Job], from_close: &HashSet<String>, key: &str) -> Vec<String> {
    jobs.iter().filter(|j| from_close.contains(&j.id) && j.stop_waits_for(key)).map(|j| j.id.clone()).collect()
}

/// What a click that brings back a chat that is not on the board does.
#[derive(Debug, PartialEq)]
pub enum BringBack {
    /// Nothing is on its way: send the resume.
    Send,
    /// A resume was sent and the server has not answered yet: this click does nothing.
    Sent,
    /// The resume is running as this job: show its tab, send nothing.
    Job(String),
}

/// One resume and one tab per chat while it is being brought back, however often it is clicked. `busy`: the
/// actions in flight ("key:verb"). `jobs`: the ones followed.
pub fn bring_back(busy: &HashSet<String>, jobs: &[Job], key: &str) -> BringBack {
    let running = |j: &&Job| j.kind == JobKind::Resume && j.key.as_deref() == Some(key) && !j.state.finished();
    match jobs.iter().rev().find(running) {
        Some(j) => BringBack::Job(j.id.clone()),
        None if busy.contains(&format!("{key}:resume")) => BringBack::Sent,
        None => BringBack::Send,
    }
}

/// Follows a new job, unless one with its id is followed already. Says whether it was added.
fn add_job(jobs: &mut Vec<Job>, job: Job) -> bool {
    if jobs.iter().any(|j| j.id == job.id) {
        return false;
    }
    jobs.push(job);
    true
}

fn first_job_poll(kind: JobKind) -> Duration {
    match kind {
        JobKind::Switch | JobKind::Continue | JobKind::Relaunch => Duration::from_millis(350),
        _ => Duration::from_millis(1200),
    }
}

/// A relaunch left the queue (it waited for the chat's reply to end): only now is the old chat going away, so only
/// now does its terminal let go of it.
fn relaunch_started(kind: JobKind, was: JobState, now: JobState) -> bool {
    kind == JobKind::Relaunch && was == JobState::Queued && matches!(now, JobState::Running | JobState::Done)
}

/// When a finished job's new chat is looked for on the board, counted from the job's end: 1.5, 3, 6, 12 and 20 s.
/// The snapshot that has it may be late (a slow machine, a poll that left before the chat was listed).
const JOB_READY_WAITS: [Duration; 5] = [
    Duration::from_millis(1500),
    Duration::from_millis(1500),
    Duration::from_secs(3),
    Duration::from_secs(6),
    Duration::from_secs(8),
];

/// A list the server takes whole, with a change on its way. One request is out at a time: a change made meanwhile
/// builds on what was asked for, not on the last answer, and goes out once that one is saved.
#[derive(Debug, Clone, PartialEq)]
pub struct ListSave {
    pub want: Vec<String>,
    sent: Vec<String>,
}

impl ListSave {
    pub fn new(list: Vec<String>) -> ListSave {
        ListSave { sent: list.clone(), want: list }
    }

    /// What was sent is saved: the list to send next, when it changed since.
    pub fn next(&mut self) -> Option<Vec<String>> {
        (self.sent != self.want).then(|| {
            self.sent = self.want.clone();
            self.sent.clone()
        })
    }
}

/// An account's tied folders on one computer, from a change until the accounts list shows it.
struct TieSave {
    list: ListSave,
    /// When the server saved the last of it.
    saved: Option<f64>,
}

/// The accounts list is read again right after a change, and the board's own copy with the next poll. A list that
/// still says something else after this long was changed by someone else.
const TIES_SHOW: f64 = 20.;

/// When the board is told about the new chat, given when a snapshot first had it (both counted from the job's
/// end). None: it never showed up in time, and the board stays where it is.
#[cfg(test)]
fn job_ready_at(seen: Option<Duration>) -> Option<Duration> {
    let seen = seen?;
    let mut at = Duration::ZERO;
    JOB_READY_WAITS.iter().find_map(|w| {
        at += *w;
        (at >= seen).then_some(at)
    })
}

/// The chats a snapshot lists, by key.
fn chat_keys(snap: &Snapshot) -> HashSet<String> {
    snap.machines.iter().flat_map(|m| m.sessions.iter().map(|s| s.key.clone())).collect()
}

pub struct Shared(pub Entity<AppState>);
impl Global for Shared {}

pub fn app(cx: &App) -> Entity<AppState> {
    cx.global::<Shared>().0.clone()
}

/// The shells on this computer, for local terminal tabs, as far as they are found (`find_shells`).
pub fn profiles() -> Arc<[sb_core::term::shells::Profile]> {
    if cfg!(test) {
        return sb_core::term::shells::profiles();
    }
    sb_core::term::shells::cached_profiles().unwrap_or_default()
}

/// Looks for the shells on a thread of its own, and draws the windows again when the list changed. At launch, and
/// when a list of them opens, so one installed since shows up.
pub fn find_shells(cx: &mut App) {
    if cfg!(test) {
        return; // (a test's windows are not woken from a real thread)
    }
    let (tx, rx) = smol::channel::unbounded();
    std::thread::spawn(move || {
        sb_core::term::shells::find_all(|| {
            let _ = tx.try_send(());
        })
    });
    cx.spawn(async move |cx| {
        while rx.recv().await.is_ok() {
            cx.update(|cx| cx.refresh_windows());
        }
    })
    .detach();
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) schedule_receipts:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, ScheduleReceipt>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) outstanding: Vec<Work>,
    // Home, pending job (None when ready to restore), submitted New chat form.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) start_drafts: Vec<(String, Option<String>, crate::sheet::Draft)>,
    #[serde(default)]
    pub background_alerts: bool,
    #[serde(default)]
    pub deferred_build: Option<String>,
    #[serde(default)]
    pub pending_queue: Option<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub other_queues: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub other_starts: std::collections::BTreeMap<String, talk::UnsureStart>,
    /// Local view choice, indexed by the full chat key. Absence opens Terminal.
    #[serde(default)]
    pub chat_views: std::collections::BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_progress: Option<crate::serversetup::Progress>,
    /// Only a successful local setup can mark its loopback address as installer-managed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_port: Option<u16>,
    #[serde(default)]
    pub home_removed: bool,
    #[serde(default)]
    pub last_chat: Option<(String, String, String, Option<String>, String, String)>,
    #[serde(default)]
    pub last_acp_request: bool,
    /// Setup notices ignored from the Notices tray ("machine:id"): gone until the problem changes.
    #[serde(default)]
    pub setup_seen: Vec<String>,
    /// Setup notices closed with their X: out of the corner, still in the Notices tray.
    #[serde(default)]
    pub setup_parked: Vec<String>,
    /// The question or note about the optional settings was closed here without an answer: it waits in the tray.
    #[serde(default)]
    pub optional_closed: bool,
    /// The Notices tray: toasts and job cards that left the corner, newest first.
    #[serde(default)]
    pub notices: Vec<Notice>,
    /// Messages to chats without a terminal, and the start of one, that nobody can call sent or refused yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unsent: Vec<talk::Unsent>,
    // Saved is one configured home with many routes. The first home owns the
    // empty scope. Learning its paired id must not rename any open page.
    #[serde(default)]
    pub chat_scope: String,
    #[serde(default)]
    pub draft_origin: Option<String>,
    #[serde(default)]
    pub last_chat_home: Option<String>,
    #[serde(default)]
    pub paired_scopes: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub removed_scopes: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub other_routes: std::collections::BTreeMap<String, sb_core::servers::Saved>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsure_start: Option<talk::UnsureStart>,
    /// "dark" | "light" | absent (follow the system).
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub local_copies: std::collections::BTreeSet<(String, String, String)>,
    /// Seasonal themes (#506): absent/"off" (default), "auto", "spring", "summer", "autumn", or "winter".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub season_theme: Option<String>,
    /// Flips Automatic seasonal themes by 6 months for the southern hemisphere without asking for location.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub south_hemisphere: bool,
    /// Cross-platform UI text scale (#209): 1.0 (default) to 1.5, applied via window rem size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_text_scale: Option<f32>,
    /// The terminal's color scheme id, "match", or absent (the default dark scheme). Synced through /api/prefs; this is
    /// the offline cache.
    #[serde(default)]
    pub term_colors: Option<String>,
    /// The terminal's text size in points (absent: the default), cursor style (block, bar, underline) and blink.
    #[serde(default)]
    pub term_size: Option<u16>,
    #[serde(default)]
    pub term_cursor: Option<String>,
    #[serde(default)]
    pub term_blink: Option<bool>,
    /// The shell Cmd+T opens, by profile id (sb_core::term::shells). Absent: the first one found.
    #[serde(default)]
    pub term_profile: Option<String>,
    /// The first tab shows the harbor instead of the board.
    #[serde(default)]
    pub harbor: bool,
    /// Group board lanes by project across computers instead of by computer (#228).
    #[serde(default = "projects_first")]
    pub group_by_project: bool,
    /// Folded lanes, by machine name.
    #[serde(default)]
    pub shut: Vec<String>,
    /// Needs-you notifications (on unless turned off).
    #[serde(default)]
    pub notify: Option<bool>,
    /// Closing a chat's tab also stops the chat (off unless turned on: the chat keeps running in the background).
    #[serde(default)]
    pub close_stops: Option<bool>,
    /// Machines Settings has already asked about their Claude folder (it asks once per machine).
    #[serde(default)]
    pub root_asked: Vec<String>,
    /// Chats whose sub-chats are folded on the board (their keys, the latest last).
    #[serde(default)]
    pub folded_subs: Vec<String>,
    /// Chats whose sub-chats stay unfolded, also once they're all done.
    #[serde(default)]
    pub open_subs: Vec<String>,
    /// Where the board window was and how big, so it reopens the same way.
    #[serde(default)]
    pub window: Option<SavedWindow>,
    /// The details panel's width, as its drag handle left it (absent: the default for the window's width).
    #[serde(default)]
    pub inspector_w: Option<f32>,
    #[serde(default)]
    pub voice_key: Option<String>,
    /// Keep the microphone off between spoken turns until Talk is pressed.
    #[serde(default)]
    pub voice_press: bool,
    #[serde(default)]
    pub voice_helper: bool,
    /// The board window's terminal tabs (chat keys, in order) and which one showed (0: the board), reopened on launch.
    #[serde(default)]
    pub tabs: Vec<String>,
    #[serde(default)]
    pub tab: usize,
    /// Chats with something typed in their terminal and not sent (chat keys, never the text). Kept here because the
    /// text is still in the terminal after this app is closed and opened again.
    #[serde(default)]
    pub drafts: Vec<String>,
    /// Those whose text may have been deleted since, and when that was: a draft for one more day.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub drafts_maybe: HashMap<String, f64>,
    /// Tab groups folded on this Mac (group ids). Groups themselves are shared through the server; folding is not.
    #[serde(default)]
    pub folded_groups: Vec<String>,
    /// The computer that runs Switchboard: its addresses ("http://192.0.2.10:8130"), typed and learned from the
    /// server, as `servers` with `server_notes` beside it (sb_core::servers). Empty until one answers or the user
    /// types one; until then the app looks on the local network.
    #[serde(flatten)]
    pub saved: sb_core::servers::Saved,
}

fn notes_key(chat: &str, folder: &str, project: &str) -> String {
    format!("{chat}\0{folder}\0{project}")
}

fn verified_replacement(old: Option<u16>, candidate: Option<u16>, answers: impl FnOnce(u16) -> bool) -> Option<u16> {
    let port = candidate?;
    (port != 0 && old? != port && answers(port)).then_some(port)
}

fn projects_first() -> bool {
    true
}

impl Settings {
    pub(crate) fn move_installed_server(&mut self, port: u16) -> bool {
        let Some(old) = self.installed_port.filter(|p| *p != port) else { return false };
        let was = format!("http://localhost:{old}");
        let now = format!("http://localhost:{port}");
        let Some(index) = self.saved.servers.iter().position(|u| u == &was) else { return false };
        if self.saved.server_hidden.iter().any(|url| sb_core::servers::key(url) == now) {
            // The replacement was explicitly removed. The abandoned listener
            // can now belong to another program, so retire it too.
            self.saved.remove(&was);
            self.installed_port = None;
            return true;
        }
        if self.saved.servers.contains(&now) {
            self.saved.servers.remove(index);
        } else {
            self.saved.servers[index] = now.clone();
        }
        if let Some(progress) = &mut self.setup_progress {
            progress.move_local(&was, &now);
        }
        if let Some(note) = self.saved.server_notes.remove(&was) {
            self.saved.server_notes.entry(now).or_insert(note);
        }
        self.installed_port = Some(port);
        true
    }
}

/// The board window's last frame in screen points, and whether it was zoomed to fill the screen.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct SavedWindow {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    #[serde(default)]
    pub maximized: bool,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub id: u64,
    pub title: String,
    pub sub: Option<String>,
    pub bad: bool,
    pub until: f64,
    /// It did what was asked (a check), rather than a word of information.
    pub ok: bool,
    /// A button on it.
    pub act: Option<NoticeAct>,
}

/// What a toast's (or a notice's) button does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum NoticeAct {
    /// Resume the chat it just stopped.
    Resume { machine: String, sid: String, title: Option<String> },
    /// Open the terminal of the chat a job started ("machine:sid"). `page`: it has a chat page in place of one.
    Terminal {
        key: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        page: bool,
    },
    /// Open a link (a saved handoff).
    Link { url: String },
    /// Open the harbor again. Only on a toast: it's never saved, because an older app couldn't read its settings then.
    Harbor,
}

impl NoticeAct {
    pub fn label(&self) -> &'static str {
        match self {
            NoticeAct::Resume { .. } => "Resume",
            NoticeAct::Terminal { page: true, .. } => "Open chat",
            NoticeAct::Terminal { .. } => "Open terminal",
            NoticeAct::Link { .. } => "Open",
            NoticeAct::Harbor => "Try again",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tone {
    Ok,
    Info,
    Bad,
}

/// A toast or job card that left the corner (closed, or its time ran out): kept in the Notices tray until Ignore.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Notice {
    pub id: u64,
    pub at: f64,
    pub title: String,
    #[serde(default)]
    pub sub: Option<String>,
    pub tone: Tone,
    #[serde(default)]
    pub act: Option<NoticeAct>,
    /// Not looked at in the tray yet.
    #[serde(default)]
    pub new: bool,
}

/// How many notices the tray keeps (the oldest go first).
const NOTICES_KEEP: usize = 80;

/// Whether a toast's title says something was done (it gets a check).
fn toast_ok(title: &str) -> bool {
    const DONE: [&str; 16] = [
        "Stopped",
        "Fixed",
        "Copied",
        "Saved",
        "Sent",
        "Kept",
        "Dismissed",
        "Renamed",
        "Moved",
        "Resumed",
        "Started",
        "Done",
        "Updated",
        "Added",
        "Removed",
        "Starred",
    ];
    DONE.iter().any(|w| title.starts_with(w))
}

/// Something a window should do: select a chat (a job finished, a notification was clicked), or a job a terminal tab
/// waits on ended (Resume and open, New session with "Open its terminal").
#[derive(Debug, Clone)]
pub enum AppEvent {
    Select(String),
    /// The list of a chat's sub-chats, asked for from its own page: the board shows it.
    Subs(String),
    /// The text in this chat's box changed: every tab that has the chat shows the same.
    Typed(String),
    /// "Try again" after the harbor went away.
    Harbor,
    /// Run setup again, from Settings: the board window opens it.
    Setup,
    /// A job's new chat is on the board (the job began at `started`). A window idle on the board selects it; nothing
    /// comes forward and nothing being typed is cut off.
    JobReady {
        key: String,
        started: f64,
    },
    /// v2, from the session browser: open a chat's terminal in the board window (`resume` when it is stopped).
    OpenTerm {
        key: String,
        resume: bool,
    },
    /// Open the confirmation sheet to switch a chat stopped at a plan limit to another account (#167).
    OpenLimitSwitch {
        key: String,
    },
    /// Start fresh clicked in a chat's terminal: the window asks first (its confirm), then `fresh_in_tab`.
    AskFresh {
        key: String,
    },
    /// Start fresh from a chat's terminal: that tab follows the job and opens the new chat when it is ready.
    FreshHere {
        key: String,
        job: String,
    },
    /// v2, from the session browser: a chat resumed by id; its terminal follows the job.
    OpenJobTerm {
        job: String,
        machine: String,
        label: String,
        title: String,
    },
    /// From the Accounts window: an account's sign-in or sign-out runs in a terminal tab of the board window.
    OpenLogin {
        ticket: sb_core::term::TermTicket,
        title: String,
        account: String,
        /// The sign-in try it belongs to (0 for a sign-out).
        attempt: u64,
        /// The window Install & sign in asked for it (agents_win.rs) and shows it: no tab opens.
        far: bool,
    },
    /// From History: an Antigravity or OpenCode chat the board no longer has. Its page opens all the same.
    OpenTalk {
        agent: Agent,
        machine: String,
        sid: String,
        label: String,
        title: String,
    },
    /// A sleeping chat the board doesn't have (from History, or the chat a summary was made of): its conversation,
    /// and the question whether to start it.
    OpenAsleep(Asleep),
    /// v2, from Files: a new session in that folder.
    NewIn {
        machine: String,
        folder: String,
    },
    JobDone {
        id: String,
        machine: Option<String>,
        sid: Option<String>,
        bg: Option<String>,
    },
    JobFailed {
        id: String,
        error: String,
    },
    /// The synced look changed (from the server, or Settings): every window applies it.
    Appearance,
    /// Open the flags drawer for this chat in the board window (from a terminal in its own window).
    Flags(String),
    /// From Files: open the chat's terminal and paste this (a file's path there) into it.
    PasteInto {
        key: String,
        text: String,
    },
    /// v2, the flags drawer: a relaunch was sent. It may wait for the chat's reply to end, so its terminal stays.
    Relaunching {
        key: String,
    },
    /// The relaunch left the queue: the chat's terminal follows the job now.
    RelaunchStarted {
        key: String,
        job: String,
    },
    ModelRefused {
        uncertain: bool,
        key: String,
        error: String,
    },
    /// The chat is open in a terminal Switchboard does not own. Run this there instead.
    RelaunchCmd {
        key: String,
        command: String,
        error: String,
    },
}

/// The account name of an installer's tab: no account has a colon in its id.
const SETUP_TAB: &str = "setup:";

/// The account name of such a tab, and of an agent's own sign-in. (Antigravity's was there first, without the colon.)
pub fn setup_account(agent: Agent) -> String {
    match agent {
        Agent::Antigravity => talk::ANTIGRAVITY.into(),
        a => format!("{SETUP_TAB}{}", a.key()),
    }
}

/// The agent whose Install, Update or own sign-in a tab with this `account` runs. None: an account's sign-in.
fn setup_agent(account: &str) -> Option<Agent> {
    let agent = account.strip_prefix(SETUP_TAB).or((account == talk::ANTIGRAVITY).then_some(account))?;
    Some(Agent::parse(Some(agent)))
}

/// What such a tab runs, by its `attempt`. None: the agent's own sign-in.
fn setup_op(attempt: u64) -> Option<Op> {
    match attempt {
        2 => Some(Op::Install),
        3 => Some(Op::Update),
        _ => None,
    }
}

/// Such a tab runs an installer, not a sign-in.
pub fn is_setup(account: &str, attempt: u64) -> bool {
    setup_agent(account).is_some() && setup_op(attempt).is_some()
}

/// How long a sign-in may take, in seconds. With the browser on another computer it's as long as a code lasts.
fn sign_in_time(method: Option<&str>) -> f64 {
    if method == Some("device") { 900. } else { 300. }
}

fn setup_key(machine: &str, agent: Agent) -> String {
    format!("{machine}:{}", agent.key())
}

/// Why a tab's Try again opened no new tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub why: String,
    /// There is still something to try. False: it turned out to be done already.
    pub again: bool,
}

/// An update that waits for the person's word, because chats of that agent run there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupAsk {
    pub machine: String,
    pub agent: Agent,
    pub op: Op,
    /// The server's words.
    pub why: String,
}

/// v2: a chat's thread as the inspector's History shows it, fetched when the chat is shown and again after a minute
/// or when its count of earlier chats changes.
#[derive(Debug, Clone, Default)]
pub struct ThreadView {
    entry: Arc<()>,
    pub at: f64,
    pub history: u32,
    /// Oldest first, the chat itself included (`this`).
    pub chats: Vec<ApiThreadChat>,
    pub loading: bool,
    pub failed: Option<String>,
}

const THREAD_CACHE: usize = 128;

fn trim_threads(threads: &mut HashMap<String, ThreadView>, current: &str) {
    if threads.len() <= THREAD_CACHE {
        return;
    }
    // Keep outstanding requests. Each one trims again when its answer arrives.
    let oldest = threads
        .iter()
        .filter(|(k, t)| k.as_str() != current && !t.loading)
        .min_by(|(_, a), (_, b)| a.at.total_cmp(&b.at))
        .map(|(k, _)| k.clone());
    if let Some(key) = oldest {
        threads.remove(&key);
    }
}

impl ThreadView {
    fn finish_read(&mut self, entry: &Arc<()>) -> bool {
        if !Arc::ptr_eq(entry, &self.entry) {
            return false;
        }
        self.loading = false;
        true
    }

    /// The chat this one carries on from now, if any.
    pub fn parent(&self) -> Option<&ApiThreadChat> {
        let me = self.chats.iter().position(|c| c.this == Some(true))?;
        me.checked_sub(1).and_then(|i| self.chats.get(i))
    }
}

/// The question shown when the server answers need "busy": what is running, and what to send again once the user
/// picks "when they finish" (the default) or "now".
pub struct BusyAsk {
    /// "Stop it", "Start fresh", "Close it", "Move it", "Stop".
    pub what: &'static str,
    pub message: String,
    pub busy: Vec<BusyInfo>,
    pub retry: BusyRetry,
}

pub enum BusyRetry {
    Act {
        id: ActionId,
        key: String,
    },
    Continue {
        key: String,
        to: String,
        mode: Option<String>,
        carry_work: bool,
        allow_ignored: Vec<String>,
        request_id: String,
    },
    /// v2, the flags drawer: relaunch with this body (the plan's {model, effort, flags}).
    Relaunch {
        key: String,
        body: serde_json::Value,
    },
}

/// The question shown when the server answers need "trust": Claude was never let into the folder a chat would move
/// to. Yes sends the same request again with `trust: true`.
pub struct TrustAsk {
    /// The folder as people read it ("~/Documents/site").
    pub shown: String,
    /// The user once said no to it in Claude's own prompt.
    pub declined: bool,
    /// The machine it is on, by its label.
    pub on: String,
    pub retry: TrustRetry,
}

pub enum TrustRetry {
    Continue {
        key: String,
        to: String,
        when: Option<&'static str>,
        mode: Option<String>,
        carry_work: bool,
        allow_ignored: Vec<String>,
        request_id: String,
    },
}

/// Choice dialog before moving a chat to another computer: "Send a summary" vs "Send the whole chat",
/// plus optional uncommitted work transfer into a new worktree (#966, #179).
pub struct MoveAsk {
    pub key: String,
    pub to: String,
    pub src_label: String,
    pub dst_label: String,
    pub title: String,
    pub preview: Option<Result<sb_core::handover::Preview, String>>,
    pub mode: String,
    pub carry_work: bool,
    pub allow_ignored: Vec<String>,
    pub request_id: String,
}

impl MoveAsk {
    fn accepts(&self, id: &str) -> bool {
        self.request_id == id && self.preview.is_none()
    }

    /// True only once preview has arrived and allows sending (or preview failed and fallback summary is offered).
    /// Shared by both the button and the Enter key so Enter never submits before preview finishes.
    pub fn can_send(&self) -> bool {
        self.preview.as_ref().is_some_and(|r| match r {
            Ok(p) => p.can_send(),
            Err(_) => true,
        })
    }
}

impl BusyAsk {
    pub fn only_reply(&self) -> bool {
        self.busy.len() == 1 && self.busy[0].only_reply()
    }
}

#[derive(Default)]
pub(crate) struct ReviewWait {
    pending: usize,
    lost: bool,
}

impl ReviewWait {
    pub fn start(&mut self) {
        self.pending += 1;
    }

    pub fn finish(&mut self, failed: bool) -> bool {
        self.pending = self.pending.saturating_sub(1);
        self.lost |= failed;
        self.needs_refresh()
    }

    pub fn waiting(&self) -> bool {
        self.pending > 0 || self.lost
    }

    fn needs_refresh(&self) -> bool {
        self.pending == 0 && self.lost
    }

    fn full_refresh(snapshot: &Snapshot) -> bool {
        snapshot.away.is_none()
    }

    pub(crate) fn refreshed(&mut self, started_after_loss: bool, succeeded: bool) -> bool {
        if started_after_loss && succeeded && self.needs_refresh() {
            self.lost = false;
            return true;
        }
        false
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ScheduleReceipt {
    pub body: serde_json::Value,
    pub draft: serde_json::Value,
    pub id: String,
    pub at: f64,
    #[serde(skip)]
    warned: bool,
}

impl ScheduleReceipt {
    pub fn current(&self, now: f64) -> bool {
        (0.0..840.0).contains(&(now - self.at))
    }
}

type RetryIds = HashMap<String, (serde_json::Value, String, std::time::Instant)>;

pub struct AppState {
    pub core: Arc<Core>,
    pub(crate) page_core: Arc<Core>,
    inactive_pages: HashMap<String, std::sync::Weak<Core>>,
    pub snap: Snapshot,
    /// True once live data arrived in this run (before that, the board shows the saved snapshot).
    pub live: bool,
    pub(crate) review_wait: HashMap<String, ReviewWait>,
    /// The chats of the snapshot before the one on screen: a chat missing from one snapshot only (a row can drop
    /// out for a poll) is not treated as gone.
    pub before: HashSet<String>,
    /// When the data on screen was fetched (epoch seconds, 0 when there is none).
    pub synced: f64,
    /// The last refresh failed with this.
    pub error: Option<String>,
    pub home_start: Option<bool>,
    /// Dismissed here, hidden until the server agrees (or 30 s pass).
    pub hidden: HashMap<String, f64>,
    pub jobs: Vec<Job>,
    pub toasts: Vec<Toast>,
    /// The toast under the pointer: it stays while it is read.
    pub toast_hover: Option<u64>,
    pub settings: Settings,
    /// Actions in flight, "key:verb", so their buttons can say so.
    pub busy: HashSet<String>,
    retry_ids: RetryIds,
    queue_retries: HashMap<String, RetryIds>,
    /// Answers to the server's questions about sub-chats, by the question's id (startask.rs), the ones with every rule
    /// showing, and the ones folded over their chat's page.
    pub start_sent: HashMap<String, sb_core::startask::Sent>,
    pub start_all: HashSet<String>,
    /// The questions of that kind that are open: their buttons stay dead for a moment after that changed.
    pub start_quiet: crate::ui::Quiet<Vec<String>>,
    pub start_shut: HashSet<String>,
    /// The chats at a limit and what waits for them: the same for the button on their card.
    pub limit_quiet: crate::ui::Quiet<Vec<String>>,
    /// The items of the queue whose last change the server took.
    pub later_took: HashSet<String>,
    /// Schedules whose create/update the server just accepted ("new" or schedule id).
    pub schedules_took: HashSet<String>,
    pub created_schedule: Option<String>,
    /// What chats ask themselves, and the answers given here (requests.rs).
    pub requests: crate::requests::Requests,
    /// Chats whose Start fresh was clicked in their own terminal: that tab opens the new chat when it is ready.
    pub fresh_here: HashSet<String>,
    /// Chats opened again while the stop from closing their tab was still on its way: the stop is called off once
    /// the server answers with its job.
    stop_off: HashSet<String>,
    /// Stops sent because a chat's tab closed: by key while the request is out, then by job id while the job waits.
    /// Only these are called off when the chat opens again.
    close_stop: HashSet<String>,
    close_jobs: HashSet<String>,
    /// Chats the person stopped from this app (Stop, Dismiss, Hand off and stop): key -> when.
    /// A terminal tab whose chat ends then says so as it always did, where one Switchboard stopped by itself
    /// becomes a stopped tab without a word (term/park.rs).
    user_stops: std::collections::HashMap<String, f64>,
    /// Stars changed here and not yet seen in a refresh: key -> (on, when). A refresh that left before the change
    /// would otherwise flip the star back for a moment.
    pub star_want: std::collections::HashMap<String, (bool, f64)>,
    /// One write per chat at a time. Keep the latest tap while it runs.
    star_pending: std::collections::HashMap<String, bool>,
    /// Tab groups changed here and not yet seen in a refresh: the groups to show, and when. Laid over each refresh
    /// until it agrees (or 15 s pass), so a poll that left before the change cannot undo it on screen.
    pub groups_want: Option<(Vec<sb_core::groups::Group>, f64)>,
    /// Group changes sent and not yet answered (only the last answer replaces what shows).
    pub groups_pending: u32,
    /// A budget change is on its way to the server.
    pub budget_busy: bool,
    /// The groups the last refresh brought, what a failed change goes back to.
    pub groups_server: Vec<sb_core::groups::Group>,
    /// A group made here before the server named it: its stand-in id -> the server's id, and changes to it that
    /// wait for that answer.
    pub group_ids: HashMap<String, String>,
    pub group_waiting: Vec<sb_core::groups::Op>,
    /// The saved tabs the server last took and when (None: not yet this run), and whether a send is out. A chat open
    /// in a tab is never offered for stopping, even while this app is closed.
    tabs_sent: Option<(TabsSaid, f64)>,
    tabs_sending: bool,
    /// A relaunch, stop, move or fresh start that would cut off a chat's own work: asked before anything happens.
    pub busy_ask: Option<BusyAsk>,
    /// A move to a folder Claude was never let into: asked before it is sent again.
    pub trust_ask: Option<TrustAsk>,
    /// Summary vs whole-chat choice before moving a chat to another computer (#966).
    pub move_ask: Option<MoveAsk>,
    /// v2: the New sheet's memory (last used, presets) and the flags the server passes; fetched when the sheet opens.
    pub prefs: Option<ApiPrefs>,
    pub prefs_failed: bool,
    /// The models the machines' Claude Code takes (GET /api/models), read with the prefs; None from an older server.
    pub models: Option<sb_core::api::ApiModels>,
    /// v2: the session browser's window, while it is open.
    pub browser_win: Option<gpui::AnyWindowHandle>,
    pub files_win: Option<gpui::AnyWindowHandle>,
    pub pair_win: Option<gpui::AnyWindowHandle>,
    pub settings_win: Option<gpui::AnyWindowHandle>,
    pub about_win: Option<gpui::AnyWindowHandle>,
    pub accounts_win: Option<gpui::AnyWindowHandle>,
    /// The window Install & sign in.
    pub agents_win: Option<gpui::AnyWindowHandle>,
    /// GET /api/accounts as last read (the signed-in states), why the last read failed, and when it was read.
    pub accounts_list: Option<sb_core::accounts::ApiAccounts>,
    pub accounts_err: Option<String>,
    pub accounts_loading: bool,
    accounts_at: f64,
    account_checks: usize,
    detail_read: u64,
    detail_pending: usize,
    /// Asked to read the accounts again while a read was under way: read them again when it ends.
    accounts_again: bool,
    /// The chip's panel or the Accounts window was drawn at this time (they keep the list current while open).
    pub accounts_shown: std::cell::Cell<f64>,
    /// One account's usage report (GET /api/usage?account=), for the Accounts window's details.
    pub acct_usage: HashMap<String, sb_core::api::ApiUsage>,
    /// Each other account's budget, read when its details open (the default account's is `snap.budget`).
    pub acct_budget: HashMap<String, sb_core::api::ApiBudget>,
    /// Each computer's answer about its default account.
    pub told: HashMap<String, Told>,
    /// The last sign-in of each account on each computer.
    pub sign_ins: Vec<SignIn>,
    /// The last sign-in try's number.
    sign_in_tries: u64,
    /// How many account changes are on their way, and the last one's error.
    pub acct_busy: u32,
    /// Changes to tied folders on their way, by (computer, account).
    ties: HashMap<(String, String), TieSave>,
    pub acct_err: Option<String>,
    /// The usage panel's numbers (GET /api/usage), read each time the Week chip's panel opens; whether a read is
    /// under way, and why the last one failed.
    pub usage: Option<sb_core::api::ApiUsage>,
    usage_seq: u64,
    pub usage_loading: bool,
    pub usage_error: Option<String>,
    /// Refresh on the usage panel: a machine's Claude Code is being asked for the account's usage right now.
    pub usage_asking: bool,
    /// When the panel's numbers were last read, and when the panel was last drawn (so they stay current while it
    /// is open, without the panel having to say when it closes).
    pub usage_loaded: f64,
    pub usage_shown: std::cell::Cell<f64>,
    /// v2: threads by chat key, for History and "This continues...".
    pub threads: HashMap<String, ThreadView>,
    needs: Option<HashSet<String>>,
    /// The server's alerts, as told on this computer (alerts.rs), and whether questions were among them last time.
    alerts: crate::alerts::Alerts,
    asks_from: bool,
    /// The waiting spell each chat was last notified for (when it last did something): a chat that flickers out of
    /// "needs you" and back, or is held again with nothing new, is not notified twice.
    notified: HashMap<String, (i64, Option<String>)>,
    inflight: bool,
    listening: Option<gpui::Task<()>>,
    last_delta: Option<std::time::Instant>,
    pending_delta: Option<(String, Snapshot)>,
    /// The address typed on the empty board whose first try has not come back yet (`use_server`).
    pub trying: Option<String>,
    again: bool,
    /// Bumped by each change made here that the snapshot shows at once (a rename, Keep running, the budget): a
    /// refresh that was already on its way has the old value, so it is read again instead.
    edits: u64,
    /// Tests: what was asked of the queue.
    #[cfg(test)]
    pub(crate) later_sent: Vec<serde_json::Value>,
    /// Tests: what was asked of the activity feed.
    #[cfg(test)]
    pub(crate) activity_sent: Vec<serde_json::Value>,
    seq: u64,
    settings_path: Option<PathBuf>,
    pub(crate) typed: crate::typed::Typed,
    /// The pause in typing after which it is written down.
    typed_wait: gpui::Task<()>,
    /// The chats whose text is on its way into a terminal (`typed_hold`).
    typed_held: HashMap<String, std::rc::Weak<()>>,
    /// A live worker owns this saved message. Reopening a tab must not offer to resend it yet.
    pub delivering: HashSet<String>,
    pub chat_uploads: HashMap<String, talk::Attachments>,
    /// The minute last drawn, so ages like "14m" move on without a redraw every second.
    minute: i64,
    /// The last `tick` found something that counts in seconds: one more redraw when it stops.
    counted: bool,
    waiting_tick: f64,
    /// When /api/prefs was last read (the synced look is checked every half minute).
    prefs_at: f64,
    pub(crate) prefs_epoch: u64,
    /// The question or note about the optional settings (optional.rs).
    pub optional: crate::optional::Optional,
    /// Changes to the look made here, and how many of them the server has: while it is behind (the server could
    /// not be reached), its copy is not taken over this one.
    look_edits: u64,
    look_sent: u64,
    /// A new version that didn't start and was put back (its number, "" when not known), until Try it again.
    pub rolled_back: Option<String>,
    /// A newer build on the download page, the download under way, when it was last looked for (None: not since
    /// launch, which was at `update_started`) and whether a look is under way.
    pub update: Option<sb_core::update::Offer>,
    pub upd: crate::update::Upd,
    pub update_at: Option<f64>,
    /// Why the last look failed, until a look works again.
    pub update_err: Option<String>,
    /// How many looks have failed since one worked: the next one comes sooner than a day.
    pub update_fails: u32,
    pub update_started: f64,
    pub update_busy: bool,
    pub pending_at: Option<f64>,
    pub home_offer: Option<&'static str>,
    pub pending_seq: u64,
    pub pending_warning: Option<String>,
    pub updating_helper: bool,
    pub pending_updates: Vec<sb_core::update::ComputerUpdate>,
    /// Jobs whose new chat has a page (Antigravity, OpenCode), and what is under way for an agent by computer.
    talk_jobs: HashMap<String, Agent>,
    pub(crate) agy_busy: HashSet<String>,
    /// The Install, Update and own sign-in tabs that are open now (`setup_key`): one for each agent on a computer.
    setup_tabs: HashSet<String>,
    /// Whose chats couldn't be turned on or off, and why.
    pub acp_chats_err: Option<(Agent, String)>,
    /// What became of the last press for an agent there, by `setup_key`, for the tab that tries again.
    setup_said: HashMap<String, Refused>,
    setup_asked: HashMap<String, SetupAsk>,
    /// The version there when its Install or Update opened, by `setup_key`.
    pub(crate) setup_from: HashMap<String, Option<String>>,
    /// What was sent for Install and Update.
    #[cfg(test)]
    pub test_setup: Vec<serde_json::Value>,
    /// Answers a sign-in in place of a server.
    #[cfg(test)]
    pub test_ticket: Option<fn(&serde_json::Value) -> sb_core::term::TermTicket>,
    /// The tool library (Settings > Library, the New sheet's Tools, a chat's Tools), once asked for.
    pub library: Option<Result<sb_core::api::ApiLibrary, String>>,
    /// Bumped per read of the library, and the newest read shown: an older read that comes back later is dropped.
    pub lib_seq: u64,
    pub lib_shown: u64,
    pub lib_machine: Option<String>,
    /// Library changes in flight, by what they change ("connect:tool@machine", "default:tool", "attach:key").
    pub lib_busy: HashSet<String>,
    /// Keys saved on this Mac from Settings ("tool/NAME", names only), shown as set until the server's next look agrees.
    pub lib_keys_here: HashSet<String>,
    /// How devices connect (sb_core::keys): the server's report and the node on this computer. Empty with a server
    /// and a node from before keys, and then nothing of keys shows anywhere in the app.
    pub keys: sb_core::keys::Keys,
    /// The node's control API on this computer.
    pub node: Arc<dyn sb_core::keys::NodeControl>,
    /// When the node was last asked, when the server's report was, and whether an ask is out.
    keys_at: f64,
    keys_server_at: f64,
    keys_loading: bool,
}

/// The server's keys report is read again this often while connected (seconds), and the node on this computer this
/// often while the board has no server to show (that is when its answer changes what the screen offers).
const KEYS_EVERY: f64 = 60.0;
const NODE_EVERY: f64 = 5.0;

/// What a look at keys leaves in place: the node's answer always replaces the old one (no answer is "no node"); the
/// server's report replaces the old one only when the server was asked and answered, so a hiccup hides nothing.
fn keys_after(
    was: &sb_core::keys::Keys,
    server: Option<Result<Option<sb_core::keys::Readiness>, CoreError>>,
    node: Option<sb_core::keys::NodeStatus>,
) -> sb_core::keys::Keys {
    let server = match server {
        Some(Ok(r)) => r,
        Some(Err(_)) | None => was.server.clone(),
    };
    sb_core::keys::Keys { server, node }
}

impl EventEmitter<AppEvent> for AppState {}

/// Hidden workers can change even when every visible board row stayed the same.
pub struct BoardFetched;
impl EventEmitter<BoardFetched> for AppState {}

/// The card's id for a row: "machine/sid", or "machine/pid:123" for a leftover process.
/// From Settings: the board window opens setup again.
pub fn open_setup_in_board(cx: &mut App) {
    app(cx).update(cx, |_, cx| cx.emit(AppEvent::Setup));
}

/// From a terminal in a window of its own: the board window opens the flags drawer.
pub fn open_flags_in_board(key: String, cx: &mut App) {
    app(cx).update(cx, |_, cx| cx.emit(AppEvent::Flags(key)));
}

fn remember_os(snap: &Snapshot) {
    crate::ui::set_machine_os(
        snap.machines
            .iter()
            .map(|m| {
                (
                    m.name.clone(),
                    m.os.clone().unwrap_or_default(),
                    sb_core::model::computer_icon(m.form.as_deref(), m.os.as_deref()),
                )
            })
            .collect(),
    );
}

/// What a view needs before a test can build it: the look, the text fields, and an AppState that talks to nobody.
#[cfg(test)]
pub fn init_for_test(cx: &mut App) -> Entity<AppState> {
    gpui_base::init(cx);
    crate::theme::Theme::dark().install(cx);
    AppState::init(cx)
}

/// A core whose server is a stand-in on this computer: `answer` gives the reply to a path.
#[cfg(test)]
pub fn core_for_test(answer: fn(&str) -> &'static str) -> Arc<Core> {
    use std::io::{BufRead, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let mut r = std::io::BufReader::new(s);
            let (mut first, mut line) = (String::new(), String::new());
            let _ = r.read_line(&mut first);
            let mut left = 0usize;
            while r.read_line(&mut line).is_ok_and(|n| n > 2) {
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    left = n.trim().parse().unwrap_or(0);
                }
                line.clear();
            }
            // Closing with a body unread resets the connection, and the answer is lost.
            let _ = std::io::Read::read_exact(&mut r, &mut vec![0; left]);
            // (the app asks for this first, and takes it for a server by these counts)
            let body = match first.split(' ').nth(1).unwrap_or_default() {
                "/api/summary" => r#"{"sessions":0,"running":0,"cold":0,"online":0,"machines":0}"#,
                path => answer(path),
            };
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = r.get_mut().write_all((head + body).as_bytes());
        }
    });
    let none = std::env::temp_dir().join("sb-desktop-tests-none").display().to_string();
    Arc::new(Core::new(sb_core::CoreConfig { servers: vec![base], cache_dir: Some(none), user_agent: None }))
}

impl AppState {
    /// Builds the state from the disk cache (no network), installs it as a global and starts the refresh and tick loops.
    pub fn init(cx: &mut App) -> Entity<AppState> {
        let settings_path = match std::env::var_os("SB_SETTINGS") {
            Some(p) => Some(std::path::PathBuf::from(p)),
            None if cfg!(test) => None,
            None => cache::settings_dir().map(|d| d.join("settings.json")),
        };
        let (mut settings, settings_trouble) = settings_path.as_deref().map(load_settings).unwrap_or_default();
        let mut cache_dir = std::env::var("SWITCHBOARD_CACHE").ok().filter(|s| !s.is_empty());
        if cfg!(test) {
            // never this computer's own cache: a folder that isn't there
            cache_dir = Some(std::env::temp_dir().join("sb-desktop-tests-none").display().to_string());
        }
        // Where the server is: SWITCHBOARD_URL, else the saved addresses (the last one that worked first), else
        // nothing (Core looks on the local network, and the board asks for an address if that finds none).
        let mut servers: Vec<String> = std::env::var("SWITCHBOARD_URL")
            .ok()
            .map(|v| {
                v.split(',').map(|s| s.trim().trim_end_matches('/').to_string()).filter(|s| !s.is_empty()).collect()
            })
            .unwrap_or_default();
        if servers.is_empty() {
            // An upgrade from a build that had the address built in saved no list: seed it from the server that
            // answered last time and the addresses it listed, so this start connects at once, at home or away.
            let dir = cache_dir.as_deref().map(PathBuf::from).or_else(cache::default_dir);
            if let Some(dir) = dir
                && !settings.home_removed
                && settings.saved.migrate_from_cache(&dir, Self::now())
                && let Some(p) = &settings_path
            {
                write_settings(p, &settings, false);
            }
            servers = settings.saved.connect_order();
        }
        let core = Arc::new(Core::new(CoreConfig { servers, cache_dir, user_agent: None }));
        // With nothing saved, the empty board runs the search itself and lets the user pick (firstrun.rs).
        core.set_discovery(false);
        let (snap, synced) = match core.cached_snapshot().filter(|_| !settings.home_removed) {
            Some(s) => {
                let at = s.fetched_at;
                (s, at)
            }
            None => (Snapshot::empty(), 0.0),
        };
        remember_os(&snap);
        let entity = cx.new(|cx| {
            let mut s = AppState {
                page_core: Arc::new(core.for_page()),
                inactive_pages: HashMap::new(),
                core,
                snap,
                live: false,
                review_wait: Default::default(),
                before: HashSet::new(),
                synced,
                error: None,
                home_start: None,
                hidden: HashMap::new(),
                jobs: Vec::new(),
                toasts: Vec::new(),
                toast_hover: None,
                settings,
                busy: HashSet::new(),
                retry_ids: HashMap::new(),
                queue_retries: HashMap::new(),
                start_sent: HashMap::new(),
                start_all: HashSet::new(),
                start_quiet: Default::default(),
                start_shut: HashSet::new(),
                limit_quiet: Default::default(),
                later_took: HashSet::new(),
                schedules_took: HashSet::new(),
                created_schedule: None,
                requests: Default::default(),
                fresh_here: HashSet::new(),
                stop_off: HashSet::new(),
                close_stop: HashSet::new(),
                close_jobs: HashSet::new(),
                user_stops: Default::default(),
                star_pending: Default::default(),
                star_want: Default::default(),
                groups_want: None,
                groups_pending: 0,
                budget_busy: false,
                groups_server: Vec::new(),
                group_ids: HashMap::new(),
                group_waiting: Vec::new(),
                tabs_sent: None,
                tabs_sending: false,
                busy_ask: None,
                trust_ask: None,
                move_ask: None,
                prefs: None,
                prefs_failed: false,
                models: None,
                browser_win: None,
                files_win: None,
                pair_win: None,
                settings_win: None,
                about_win: None,
                accounts_win: None,
                agents_win: None,
                accounts_list: None,
                accounts_err: None,
                accounts_loading: false,
                accounts_at: 0.0,
                account_checks: 0,
                detail_read: 0,
                detail_pending: 0,
                accounts_again: false,
                accounts_shown: std::cell::Cell::new(0.0),
                acct_usage: HashMap::new(),
                acct_budget: HashMap::new(),
                told: HashMap::new(),
                sign_ins: vec![],
                sign_in_tries: 0,
                acct_busy: 0,
                ties: HashMap::new(),
                acct_err: None,
                usage: None,
                usage_seq: 0,
                usage_loading: false,
                usage_error: None,
                usage_asking: false,
                usage_loaded: 0.0,
                usage_shown: std::cell::Cell::new(0.0),
                threads: HashMap::new(),
                needs: None,
                notified: HashMap::new(),
                alerts: Default::default(),
                asks_from: false,
                inflight: false,
                listening: None,
                last_delta: None,
                pending_delta: None,
                trying: None,
                again: false,
                edits: 0,
                #[cfg(test)]
                later_sent: Vec::new(),
                #[cfg(test)]
                activity_sent: Vec::new(),
                seq: 0,
                typed: crate::typed::Typed::load(settings_path.as_deref().map(crate::typed::path), AppState::now()),
                typed_wait: gpui::Task::ready(()),
                typed_held: HashMap::new(),
                delivering: HashSet::new(),
                chat_uploads: HashMap::new(),
                settings_path,
                minute: 0,
                counted: false,
                waiting_tick: 0.,
                prefs_at: 0.0,
                prefs_epoch: 0,
                optional: Default::default(),
                look_edits: 0,
                look_sent: 0,
                rolled_back: None,
                update: None,
                upd: Default::default(),
                update_at: None,
                update_err: None,
                update_fails: 0,
                update_started: AppState::now(),
                update_busy: false,
                pending_at: None,
                home_offer: None,
                pending_seq: 0,
                pending_warning: None,
                updating_helper: false,
                pending_updates: Vec::new(),
                talk_jobs: HashMap::new(),
                agy_busy: HashSet::new(),
                setup_tabs: HashSet::new(),
                acp_chats_err: None,
                setup_said: HashMap::new(),
                setup_asked: HashMap::new(),
                setup_from: HashMap::new(),
                #[cfg(test)]
                test_setup: vec![],
                #[cfg(test)]
                test_ticket: None,
                library: None,
                lib_seq: 0,
                lib_shown: 0,
                lib_machine: None,
                lib_busy: HashSet::new(),
                lib_keys_here: HashSet::new(),
                keys: Default::default(),
                node: Arc::new(sb_core::keys::HttpNode::local()),
                keys_at: 0.0,
                keys_server_at: 0.0,
                keys_loading: false,
            };
            s.restore_messages();
            if let Some(trouble) = settings_trouble {
                let (title, sub) = trouble.words();
                s.toast(title, Some(sub), true, cx);
            }
            // Tests build views on this state: nothing of it may reach a server or the link program.
            if cfg!(test) {
                return s;
            }
            s.refresh(cx);
            s.load_prefs(|_, _| {}, cx);
            s.load_library(cx);
            if cfg!(target_os = "macos") {
                // Setup also needs the local name when the server is unreachable.
                cx.spawn(async move |this, cx| {
                    let name =
                        cx.background_executor().spawn(async { crate::library::this_mac().map(str::to_owned) }).await;
                    let _ = this.update(cx, |app, cx| {
                        if app.lib_machine.is_none() {
                            app.lib_machine = name;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            s.load_keys(cx);
            s.update_hooks(cx);
            cx.spawn(async move |this, cx| {
                let mut away = false;
                loop {
                    cx.background_executor().timer(if away { REFRESH_AWAY } else { REFRESH }).await;
                    let Ok(now) = this.update(cx, |s, cx| {
                        // A quiet changes stream sends a fresh board every 30 seconds.
                        let quiet = s.last_delta.is_none_or(|t| t.elapsed() > Duration::from_secs(40));
                        if away
                            || s.error.is_some()
                            || quiet
                            || s.review_wait.get(&s.chat_home()).is_some_and(ReviewWait::needs_refresh)
                        {
                            s.refresh(cx);
                        }
                        s.away().is_some()
                    }) else {
                        break;
                    };
                    away = now;
                }
            })
            .detach();
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    if this.update(cx, |s, cx| s.tick(cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
            s
        });
        cx.set_global(Shared(entity.clone()));
        entity
    }

    pub fn now() -> f64 {
        fmt::now_epoch()
    }

    /// The link to the server is up: live data came in this run and the last refresh worked.
    pub fn link_up(&self) -> bool {
        self.live && self.error.is_none()
    }

    /// The home computer is away and the board is what the other computers say about their own chats: what
    /// the helper on this computer said about it (sb-link standin.rs).
    pub fn away(&self) -> Option<&sb_core::api::ApiAway> {
        self.snap.away.as_ref()
    }

    /// The one sentence for everything that is greyed out while the home computer is away.
    pub fn away_reason(&self) -> Option<SharedString> {
        self.away().map(|a| SharedString::from(a.reason().to_string()))
    }

    /// For something that needs the home computer: true, with the reason said, while it is away.
    pub fn needs_home(&mut self, cx: &mut Context<Self>) -> bool {
        if self.away().is_none() {
            return false;
        }
        self.toast(sb_core::api::AWAY_REASON, None, false, cx);
        true
    }

    /// A chat's live state as every view shows it (sb_core::live). `last_out`: a terminal's own last output.
    pub fn live_of(&self, s: &sb_core::Session, now: f64, last_out: Option<f64>) -> sb_core::live::Live {
        sb_core::live::live(s, now, self.link_up(), last_out)
    }

    // ---------- data ----------

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.inflight {
            self.again = true;
            return;
        }
        self.inflight = true;
        let core = self.core.clone();
        let home = self.chat_home();
        // After restarting or returning to a home, follow the original receipt. Never resubmit it.
        for (jid, machine) in self.pending_starts() {
            self.start_job(&jid, JobKind::Start, None, &machine, &machine, None, None, cx);
        }
        // A read already on the wire when the answer was lost may still show the old group.
        let after_loss = self.review_wait.get(&home).is_some_and(ReviewWait::needs_refresh);
        let edits = self.edits;
        let trying = self.trying.clone();
        let installed = self.settings.installed_port.filter(|port| {
            std::env::var_os("SWITCHBOARD_URL").is_none()
                && self.settings.saved.servers.contains(&format!("http://localhost:{port}"))
        });
        cx.spawn(async move |this, cx| {
            let (res, moved) = cx
                .background_executor()
                .spawn(async move {
                    // Check on first refresh too. A stale port can still answer HTTP.
                    let candidate = if installed.is_some()
                        && sb_core::hostsetup::server_installed(sb_core::hostsetup::Os::this())
                    {
                        sb_core::ports::installed_server_port()
                    } else {
                        None
                    };
                    let moved = verified_replacement(installed, candidate, |port| {
                        sb_core::net::installed_summary(port).is_some()
                    });
                    let res = if moved.is_some() { Err(CoreError::Unreachable) } else { core.refresh_live() };
                    (res, moved)
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.inflight = false;
                if s.chat_home() != home {
                    return s.refresh(cx);
                }
                if let Some(port) = moved
                    && s.follow_installed_port(installed, port)
                {
                    s.pending_delta = None;
                    return s.refresh(cx);
                }
                if s.listening.is_none() {
                    s.listen(cx);
                }
                // a refresh that left after the address was typed has tried it
                if trying.is_some() && s.trying == trying {
                    s.trying = None;
                }
                let pending = s.pending_delta.take();
                let stale = overtaken(edits, s.edits);
                if s.review_wait.get_mut(&home).is_some_and(|wait| {
                    wait.refreshed(after_loss, !stale && res.as_ref().is_ok_and(ReviewWait::full_refresh))
                }) {
                    // Even an unchanged board must unlock the review controls.
                    cx.notify();
                }
                if stale {
                    s.again = true;
                } else if let Some((base, snap)) = pending
                    && s.core.server().as_ref() == Some(&base)
                    && res.as_ref().ok().is_none_or(|full| snap.server_now >= full.server_now)
                {
                    s.take(Ok(snap), cx);
                } else {
                    s.take(res, cx);
                }
                if std::mem::take(&mut s.again) {
                    s.refresh(cx);
                }
            });
        })
        .detach();
    }

    /// Keep the ten second poll for older servers and broken streams.
    fn listen(&mut self, cx: &mut Context<Self>) {
        let (tx, rx) = smol::channel::bounded(1);
        let core = self.core.clone();
        let spawned = std::thread::Builder::new().name("sb-live".into()).spawn(move || {
            let mut wait = 2u64;
            loop {
                let began = std::time::Instant::now();
                let res = core.board_stream(|v, board| tx.send_blocking((v, board)).is_ok());
                if tx.is_closed() {
                    break;
                }
                if let Err(e) = res {
                    log::info!("live stream: {e}");
                }
                // A stream that ran a while ended on its own (the server closes it every ten minutes): back at once.
                wait = if began.elapsed() > Duration::from_secs(30) { 1 } else { (wait * 2).min(30) };
                std::thread::sleep(Duration::from_secs(wait));
            }
        });
        if let Err(e) = spawned {
            log::warn!("no live stream: {e}");
            return;
        }
        let timing = std::env::var_os("SB_TIMING").is_some();
        self.listening = Some(cx.spawn(async move |this, cx| {
            while let Ok((v, board)) = rx.recv().await {
                if timing {
                    eprintln!("sb-timing live v={v} epoch={:.3}", fmt::now_epoch());
                }
                let gone = this
                    .update(cx, |s, cx| {
                        if let Some((base, snap)) = board {
                            if s.core.server().as_ref() != Some(&base) {
                                s.refresh(cx);
                            } else {
                                s.last_delta = Some(std::time::Instant::now());
                                if s.inflight {
                                    // Keep only the latest, without starting a chain of full reads.
                                    s.pending_delta = Some((base, snap));
                                } else {
                                    s.take(Ok(snap), cx);
                                }
                            }
                        } else if v == 0 || s.snap.v != Some(v) {
                            s.last_delta = None;
                            s.refresh(cx);
                        }
                    })
                    .is_err();
                if gone {
                    break;
                }
            }
        }));
    }

    /// Refreshes after `delay` (after an action, so the board catches up without waiting for the next poll).
    pub fn refresh_in(&mut self, delay: Duration, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |s, cx| s.refresh(cx));
        })
        .detach();
    }

    fn take(&mut self, res: Result<Snapshot, CoreError>, cx: &mut Context<Self>) {
        let now = Self::now();
        match res {
            Ok(snap) => {
                // Nothing new: keep the frame on screen (the tick still moves ages and countdowns along).
                let same = self.live && self.error.is_none() && self.snap.same_board(&snap);
                let new_machine = self.snap.machines.len() != snap.machines.len()
                    || snap.machines.iter().any(|m| !self.snap.machines.iter().any(|o| o.name == m.name));
                // a chat that left one snapshot ago is now gone for good: the windows hear of it, same board or not
                let before = chat_keys(&self.snap);
                let settled = before != self.before;
                self.before = before;
                self.snap = snap;
                self.settle_sign_ins();
                self.settle_starts();
                self.settle_limits();
                self.settle_requests(cx);
                self.apply_stars(now);
                self.groups_server = self.snap.groups.clone();
                self.apply_groups(now);
                remember_os(&self.snap);
                if new_machine {
                    self.ask_roots(cx);
                }
                self.live = true;
                self.send_tabs(cx);
                // The accounts and the default account's plan name, for the header chip: read once at the start
                // (only what the server already has, no machine is asked).
                if self.accounts_at == 0.0 {
                    self.load_accounts(cx);
                }
                if self.usage.is_none() && self.usage_loaded == 0.0 {
                    self.reload_usage(cx);
                }
                if now - self.prefs_at > 30.0 {
                    self.prefs_at = now;
                    self.load_prefs(|_, _| {}, cx);
                }
                self.take_optional(cx);
                self.check_update(cx);
                self.synced = now;
                if self.home_start == Some(false) {
                    self.home_start = None;
                }
                self.error = None;
                if now - self.keys_server_at > KEYS_EVERY {
                    self.load_keys(cx);
                }
                self.keep_server();
                let snap = &self.snap;
                let hidden = self.hidden.len();
                self.hidden.retain(|k, t| {
                    now - *t < HIDE_SECS && (snap.session(k).is_some() || snap.replaced_row(k).is_some())
                });
                if !snap.master_jobs.is_empty() {
                    cx.emit(BoardFetched);
                }
                if same && hidden == self.hidden.len() && !settled {
                    return;
                }
                self.notify_alerts(cx);
                self.notify_needs(cx);
            }
            Err(e) => {
                log::info!("refresh failed: {e}");
                self.error = Some(e.to_string());
            }
        }
        cx.notify();
    }

    /// After a good refresh: the addresses the server listed join the saved list, the one in use is noted as working
    /// (one found on the local network is saved, so the next start goes straight to it), and probes that got no
    /// answer are noted as failing (sb_core::servers). With SWITCHBOARD_URL set the run names its own server: the
    /// list then only learns when the run has its own settings file too (SB_SETTINGS), and is not used.
    fn keep_server(&mut self) {
        let env = std::env::var_os("SWITCHBOARD_URL").is_some();
        if env && std::env::var_os("SB_SETTINGS").is_none() {
            return;
        }
        let now = Self::now();
        let saved = &mut self.settings.saved;
        let mut changed = saved.learn(&self.snap.addresses, now);
        for (url, ok) in self.core.take_probe_outcomes() {
            changed |= if ok { saved.answered(&url) } else { saved.failed(&url, now) };
        }
        if !env && let Some(base) = self.core.server() {
            changed |= saved.worked(&base, now);
        }
        changed |= saved.prune(now);
        if changed {
            self.save_settings_quietly();
            self.use_saved_order();
        }
    }

    fn follow_installed_port(&mut self, expected: Option<u16>, port: u16) -> bool {
        if self.settings.installed_port != expected || !self.settings.move_installed_server(port) {
            return false;
        }
        self.chat_routes(self.settings.saved.connect_order());
        self.save_settings_quietly();
        true
    }

    /// Hands the saved list to Core in the order to try it (the last one that worked first). The server in use stays
    /// in use while it is still on the list.
    fn use_saved_order(&self) {
        if std::env::var_os("SWITCHBOARD_URL").is_some() {
            return;
        }
        let order = self.settings.saved.connect_order();
        self.chat_routes(order);
    }

    pub(crate) fn chat_routes(&self, order: Vec<String>) {
        if order != self.page_core.servers() {
            self.page_core.set_servers(order.clone());
        }
        if order != self.core.servers() {
            self.core.set_servers(order);
        }
    }

    /// Settings > Machines: the user's Remove on a saved address.
    pub fn remove_server(&mut self, url: &str, cx: &mut Context<Self>) {
        if self.settings.saved.remove(url) {
            let scope = self.chat_home();
            self.settings.removed_scopes.insert(sb_core::servers::key(url), scope);
            if self
                .settings
                .installed_port
                .is_some_and(|p| !self.settings.saved.servers.contains(&format!("http://localhost:{p}")))
            {
                self.settings.installed_port = None;
            }
            self.save_settings();
            self.use_saved_order();
            cx.notify();
        }
    }

    #[cfg(any(windows_kit, test))]
    pub(crate) fn removed_home(&mut self, cx: &mut Context<Self>) {
        // All current routes point to the same home. Keep their scope for
        // restoring drafts if this home is set up again.
        let scope = self.chat_home();
        for url in std::mem::take(&mut self.settings.saved.servers) {
            self.settings.removed_scopes.insert(sb_core::servers::key(&url), scope.clone());
        }
        self.settings.saved.server_notes.clear();
        self.settings.setup_progress = None;
        self.settings.installed_port = None;
        self.settings.home_removed = true;
        self.keys = Default::default();
        self.error = None;
        self.switch_scope(talk::new_id());
        self.save_settings();
        cx.emit(AppEvent::Setup);
        cx.notify();
    }

    fn add_route(&mut self, base: &str) {
        let removed = std::mem::take(&mut self.settings.home_removed);
        // Adding a route is not a home switch. Replacing an emptied,
        // unpaired entry is the desktop's explicit change of configuration.
        if self.settings.saved.servers.is_empty()
            && !self.settings.paired_scopes.values().any(|v| v == &self.settings.chat_scope)
            && (removed || self.settings.removed_scopes.values().any(|v| v == &self.settings.chat_scope))
        {
            let scope =
                self.settings.removed_scopes.get(&sb_core::servers::key(base)).cloned().unwrap_or_else(talk::new_id);
            self.switch_scope(scope);
        }
        self.settings.saved.add_typed(base);
    }

    /// The address the user typed on the board's first-run screen: saved and tried at once. Err says why it is not
    /// an address.
    pub fn use_server(&mut self, typed: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let base = sb_core::net::parse_base(typed).map_err(|e| e.says().to_string())?;
        self.add_route(&base);
        self.save_settings();
        self.chat_routes(self.settings.saved.connect_order());
        self.error = None;
        self.trying = Some(base);
        self.refresh(cx);
        cx.notify();
        Ok(())
    }

    /// Asks how devices connect: the node on this computer, and the server's report once the server answers. A
    /// server or a node from before keys answers neither, `keys` stays empty, and nothing of keys shows.
    pub fn load_keys(&mut self, cx: &mut Context<Self>) {
        if self.keys_loading {
            return;
        }
        self.keys_loading = true;
        let home = self.chat_home();
        let paired = self.settings.paired_scopes.len();
        let now = Self::now();
        self.keys_at = now;
        let ask_server = self.link_up() || self.live;
        if ask_server {
            self.keys_server_at = now;
        }
        let (core, node) = (self.core.clone(), self.node.clone());
        cx.spawn(async move |this, cx| {
            let (server, node) = cx
                .background_executor()
                .spawn(async move { (ask_server.then(|| core.keys_readiness()), node.status().ok()) })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.keys_loading = false;
                if home != s.chat_home() || paired != s.settings.paired_scopes.len() {
                    return s.load_keys(cx);
                }
                if let Some(n) = node.as_ref().filter(|n| n.keys) {
                    let id = match n.role {
                        sb_core::keys::Role::Home => n.id.as_deref(),
                        _ => n.home.as_ref().map(|h| h.id.as_str()),
                    };
                    s.paired_home(id);
                    if s.chat_home() != home {
                        if n.role == sb_core::keys::Role::Member {
                            let here = sb_core::keys::home_here(n).unwrap_or_else(|| sb_core::keys::HOME_HERE.into());
                            let _ = s.use_server(&here, cx);
                        } else {
                            s.refresh(cx);
                        }
                    }
                }
                let keys = keys_after(&s.keys, server, node);
                if keys != s.keys {
                    s.keys = keys;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The first run, or a machine just added: when a machine's Claude folder was never picked, Settings opens at it
    /// and asks (once per machine).
    fn ask_roots(&mut self, cx: &mut Context<Self>) {
        let core = self.core.clone();
        cx.spawn(async move |this, cx| {
            let Ok(list) = cx.background_executor().spawn(async move { core.machines() }).await else { return };
            let _ = this.update(cx, |s, cx| {
                let Some(m) = list
                    .machines
                    .iter()
                    .find(|m| m.needs_root && m.online == Some(true) && !s.settings.root_asked.contains(&m.name))
                else {
                    return;
                };
                let name = m.name.clone();
                // Asked once per machine: marked when Settings really opens at it. While Devices shows the pairing
                // that brought the machine, the question waits for that card and is marked then.
                cx.defer(move |cx| {
                    if crate::settings::ask_root(name.clone(), cx) {
                        app(cx).update(cx, |s, _| s.root_was_asked(&name));
                    }
                });
            });
        })
        .detach();
    }

    /// A machine's Claude folder was asked for: it is not asked again.
    pub fn root_was_asked(&mut self, machine: &str) {
        if !self.settings.root_asked.iter().any(|m| m == machine) {
            self.settings.root_asked.push(machine.to_string());
            self.save_settings();
        }
    }

    /// Once a second: drops expired toasts and jobs, and redraws only when something on screen counts in seconds
    /// (a warm chat's countdown, a running job, a stale "Updated" time) or a minute has passed.
    fn tick(&mut self, cx: &mut Context<Self>) {
        let now = Self::now();
        let (nt, nj) = (self.toasts.len(), self.jobs.len());
        if let Some(t) = self.toast_hover.and_then(|h| self.toasts.iter_mut().find(|t| t.id == h)) {
            t.until = t.until.max(now + 1.5);
        }
        // What leaves the corner by itself goes to the Notices tray, where it can be looked at again.
        let gone: Vec<_> = self.toasts.extract_if(.., |t| t.until <= now).collect();
        // A finished job stays on screen for 9 s, one called off for 5, an error until it is clicked away (or a minute).
        let done: Vec<_> = self
            .jobs
            .extract_if(.., |j| match (j.state, j.ended) {
                (JobState::Done, Some(e)) => now - e >= 9.0,
                (JobState::Error, Some(e)) if j.cancelled => now - e >= 5.0,
                (JobState::Error, Some(e)) => now - e >= 60.0,
                _ => false,
            })
            .collect();
        if !gone.is_empty() || !done.is_empty() {
            for t in gone {
                self.park_toast(t);
            }
            for j in &done {
                self.park_job(j);
            }
            self.save_settings_quietly();
        }
        let minute = (now / 60.0).floor() as i64;
        let visible =
            cx.windows().into_iter().any(|w| w.update(cx, |_, window, _| crate::wake::drawing(window)).unwrap_or(true));
        let counts = visible && self.counts_seconds(now);
        let counting = (std::mem::replace(&mut self.counted, counts) || counts) && visible;
        let previous = std::mem::replace(&mut self.waiting_tick, now);
        let waiting_changed = visible && self.waiting_changed(previous, now);
        if waiting_changed || counting || minute != self.minute || nt != self.toasts.len() || nj != self.jobs.len() {
            self.minute = minute;
            cx.notify();
        }
        // No server to show: whether this computer's node can join a home, or why it can't reach it, is what the
        // empty board offers, so its answer is kept fresh.
        if self.snap.machines.is_empty() && now - self.keys_at >= NODE_EVERY {
            self.load_keys(cx);
        }
        // The usage panel is open (it was drawn within the last minute and a half): keep its numbers current.
        if now - self.usage_shown.get() < 90.0 && now - self.usage_loaded >= USAGE_EVERY {
            self.load_usage(cx);
        }
        let open = now - self.accounts_shown.get() < 5.0;
        if self.live && now - self.accounts_at >= if open { ACCOUNTS_OPEN_EVERY } else { ACCOUNTS_EVERY } {
            self.load_accounts(cx);
        }
    }

    /// Something on the board counts in seconds, so `tick` redraws it once a second.
    pub fn counts_seconds(&self, now: f64) -> bool {
        !self.jobs.is_empty()
            || (self.synced > 0.0 && (15.0..90.0).contains(&(now - self.synced)))
            || self
                .snap
                .machines
                .iter()
                .flat_map(|m| &m.sessions)
                .any(|s| !self.is_hidden(&s.key) && s.lamp(now) == Lamp::Warm)
    }

    pub fn is_hidden(&self, key: &str) -> bool {
        self.hidden.contains_key(key)
    }

    pub fn hidden_set(&self) -> HashSet<String> {
        self.hidden.keys().cloned().collect()
    }

    /// Idle two days or more, not hidden.
    pub fn older(&self) -> Vec<&sb_core::Session> {
        self.snap.sessions().into_iter().filter(|s| s.stale && !self.is_hidden(&s.key)).collect()
    }

    pub fn replaced(&self) -> Vec<&sb_core::Replaced> {
        self.snap.replaced().into_iter().filter(|r| !self.is_hidden(&r.key)).collect()
    }

    /// The running job that came from `key`, if any.
    pub fn job_for(&self, key: &str) -> Option<&Job> {
        self.jobs.iter().find(|j| j.key.as_deref() == Some(key) && !j.state.finished())
    }

    // ---------- settings ----------

    fn pending_starts(&self) -> Vec<(String, String)> {
        self.settings
            .start_drafts
            .iter()
            .filter_map(|(home, id, draft)| {
                let id = id.as_ref()?;
                (*home == self.settings.chat_scope && !self.jobs.iter().any(|j| j.id == *id))
                    .then(|| (id.clone(), draft.machine.clone()))
            })
            .collect()
    }

    pub(crate) fn track_start_draft(&mut self, id: &str, result: &Result<Option<String>, CoreError>) {
        if let Ok(Some(jid)) = result
            && let Some(w) = self.settings.outstanding.iter().find(|w| w.id == id && w.action == "Start")
            && let Some(d) = w.draft.as_ref().filter(|d| !d.msg.trim().is_empty())
            && !self.settings.start_drafts.iter().any(|(h, j, _)| *h == w.home && j.as_ref() == Some(jid))
        {
            self.settings.start_drafts.push((w.home.clone(), Some(jid.clone()), d.clone()));
        }
    }

    pub(crate) fn new_chat_draft(&mut self) -> Option<crate::sheet::Draft> {
        let path = self.draft_path()?;
        if let Some(current) = crate::sheet::Draft::load(&path, Self::now()) {
            return Some(current);
        }
        let home = self.chat_home();
        let i = self.settings.start_drafts.iter().position(|(h, j, _)| *h == home && j.is_none())?;
        let (_, _, draft) = self.settings.start_drafts.remove(i);
        draft.save(&path);
        self.save_settings();
        Some(draft)
    }

    /// Where the New session draft is kept: beside the settings.
    pub fn draft_path(&self) -> Option<PathBuf> {
        let dir = self.settings_path.as_deref()?.parent()?;
        let scope = &self.settings.chat_scope;
        if self.settings.draft_origin.as_ref().is_none_or(|origin| origin == scope) {
            return Some(dir.join("new-draft.json"));
        }
        let suffix: String = scope.bytes().map(|byte| format!("{byte:02x}")).collect();
        Some(dir.join(format!("new-draft-{suffix}.json")))
    }

    /// Saves the settings after something the user did.
    pub fn save_settings(&self) {
        if let Some(p) = &self.settings_path {
            write_settings(p, &self.settings, true);
        }
    }

    pub fn track_settings(&self) -> Option<crate::save::Receipt> {
        self.track_settings_at(self.settings_path.as_deref(), cfg!(test))
    }

    fn track_settings_at(&self, path: Option<&std::path::Path>, test_only: bool) -> Option<crate::save::Receipt> {
        if path.is_none() && !test_only {
            return Some(crate::save::Receipt::failed());
        }
        path.map(|p| {
            let Ok(bytes) = serde_json::to_vec_pretty(&self.settings) else {
                return crate::save::Receipt::failed();
            };
            crate::save::tracked(crate::save::Write {
                path: p.to_path_buf(),
                bytes: Some(bytes),
                bak: SETTINGS_BAK,
                force: true,
            })
        })
    }

    /// Saves the settings after something the app noted by itself (the server that answered, a notice that
    /// timed out). While a damaged settings file has no good copy this writes nothing: see `write_settings`.
    fn save_settings_quietly(&self) {
        if let Some(p) = &self.settings_path {
            write_settings(p, &self.settings, false);
        }
    }

    pub fn is_shut(&self, machine: &str) -> bool {
        self.settings.shut.iter().any(|m| m == machine)
    }

    pub fn set_shut(&mut self, machine: &str, shut: bool, cx: &mut Context<Self>) {
        self.settings.shut.retain(|m| m != machine);
        if shut {
            self.settings.shut.push(machine.to_string());
        }
        self.save_settings();
        cx.notify();
    }

    /// Switches board grouping between projects and computers (#228).
    pub fn set_group_by_project(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.settings.group_by_project != on {
            self.settings.group_by_project = on;
            self.save_settings();
            cx.notify();
        }
    }

    pub fn notify_on(&self) -> bool {
        self.settings.notify != Some(false)
    }

    /// Whether notifications and badges include sub-chats (off by default).
    pub fn sub_notify_on(&self) -> bool {
        self.prefs.as_ref().and_then(|p| p.sub_notify).unwrap_or(self.snap.sub_notify)
    }

    /// Per-provider "Never ask me before using <provider>" (on by default when the server knows it).
    pub fn never_ask_for(&self, agent: sb_core::accounts::Agent) -> Option<bool> {
        self.prefs.as_ref()?.never_ask_for(agent.key())
    }

    /// Saves one provider's "Never ask me before using <provider>" choice to the server.
    pub fn set_never_ask(&mut self, agent: sb_core::accounts::Agent, on: bool, cx: &mut Context<Self>) {
        if self.needs_home(cx) {
            return;
        }
        if let Some(p) = &mut self.prefs {
            p.set_never_ask(agent.key(), on);
        }
        self.save_prefs(serde_json::json!({"never_ask": {agent.key(): on}}), None, cx);
        cx.notify();
    }

    /// Closing a chat's tab also stops the chat: only when the person turned it on (Settings > Terminal).
    pub fn close_stops_on(&self) -> bool {
        tab_close_stops(self.settings.close_stops)
    }

    // ---------- toasts ----------

    pub fn toast(&mut self, title: impl Into<String>, sub: Option<String>, bad: bool, cx: &mut Context<Self>) {
        self.toast_with(title, sub, bad, None, cx)
    }

    /// A toast with a button. It stays long enough to read (about 15 characters a second), longer for an error or a
    /// button, and while the pointer is on it. The same message again refreshes the one on screen.
    pub fn toast_with(
        &mut self,
        title: impl Into<String>,
        sub: Option<String>,
        bad: bool,
        act: Option<NoticeAct>,
        cx: &mut Context<Self>,
    ) {
        let title = title.into();
        let now = Self::now();
        let chars = title.chars().count() + sub.as_ref().map_or(0, |s| s.chars().count());
        let mut secs = (2.5 + chars as f64 / 15.0).clamp(TOAST_SECS, 9.0);
        if bad {
            secs = secs.max(8.0);
        }
        if act.is_some() {
            secs += 3.0;
        }
        if let Some(t) =
            self.toasts.iter_mut().find(|t| t.title == title && t.sub == sub && t.bad == bad && t.act == act)
        {
            t.until = now + secs;
            cx.notify();
            return;
        }
        self.seq += 1;
        let ok = !bad && toast_ok(&title);
        self.toasts.push(Toast { id: self.seq, title, sub, bad, until: now + secs, ok, act });
        if self.toasts.len() > 3 {
            let n = self.toasts.len() - 3;
            let gone: Vec<Toast> = self.toasts.drain(..n).collect();
            for t in gone {
                self.park_toast(t);
            }
            self.save_settings_quietly();
        }
        cx.notify();
    }

    /// Closes a toast (its X, or a click on it): out of the corner, into the Notices tray.
    pub fn drop_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(t) = self.take_toast(id) {
            self.park_toast(t);
            self.save_settings();
        }
        cx.notify();
    }

    fn take_toast(&mut self, id: u64) -> Option<Toast> {
        if self.toast_hover == Some(id) {
            self.toast_hover = None;
        }
        let i = self.toasts.iter().position(|t| t.id == id)?;
        Some(self.toasts.remove(i))
    }

    // ---------- the Notices tray ----------

    fn notice_id(&mut self) -> u64 {
        self.seq += 1;
        (Self::now() * 1000.0) as u64 * 100 + self.seq % 100
    }

    fn park(&mut self, n: Notice) {
        self.settings.notices.insert(0, n);
        self.settings.notices.truncate(NOTICES_KEEP);
    }

    fn park_toast(&mut self, t: Toast) {
        let tone = if t.bad {
            Tone::Bad
        } else if t.ok {
            Tone::Ok
        } else {
            Tone::Info
        };
        let act = t.act.filter(|a| !matches!(a, NoticeAct::Harbor));
        let id = self.notice_id();
        self.park(Notice { id, at: Self::now(), title: t.title, sub: t.sub, tone, act, new: true });
    }

    fn park_job(&mut self, j: &Job) {
        let now = Self::now();
        let done = j.state == JobState::Done;
        let tone = if j.cancelled {
            Tone::Info
        } else if done {
            Tone::Ok
        } else {
            Tone::Bad
        };
        let act = if !done {
            None
        } else if j.kind == JobKind::Stop {
            j.key.as_deref().and_then(|k| k.split_once(':')).map(|(m, s)| NoticeAct::Resume {
                machine: m.into(),
                sid: s.into(),
                title: j.from.clone(),
            })
        } else if let (Some(m), Some(s), false) = (&j.new_machine, &j.new_sid, j.kind == JobKind::Handoff) {
            Some(NoticeAct::Terminal { key: format!("{m}:{s}"), page: self.talk_job(&j.id).is_some() })
        } else {
            j.url.clone().map(|url| NoticeAct::Link { url })
        };
        let id = self.notice_id();
        self.park(Notice {
            id,
            at: j.ended.unwrap_or(now),
            title: j.headline(),
            sub: Some(j.detail(now)),
            tone,
            act,
            new: true,
        });
    }

    /// Setup problems closed with their X that are still there and not ignored.
    pub fn setup_parked(&self) -> Vec<(String, String, sb_core::api::ApiSetupIssue)> {
        self.snap
            .machines
            .iter()
            .filter(|m| m.online == Some(true))
            .flat_map(|m| m.setup.iter().map(move |i| (m.name.clone(), m.label.clone(), i.clone())))
            .filter(|(m, _, i)| {
                let k = format!("{m}:{}", i.id);
                self.settings.setup_parked.contains(&k) && !self.settings.setup_seen.contains(&k)
            })
            .collect()
    }

    /// (everything in the tray + synced activity, not looked at yet).
    pub fn tray_count(&self) -> (usize, usize) {
        let parked = self.setup_parked().len();
        let optional = usize::from(self.optional_waits());
        let local =
            self.settings.notices.len() + parked + optional + self.snap.alerts.as_deref().unwrap_or_default().len();
        let local_new = self.settings.notices.iter().filter(|n| n.new).count();
        (local + self.snap.activity.items.len(), local_new + self.snap.activity.unread)
    }

    fn current_alert(&self, home: &str, alert: &sb_core::api::ApiAlert) -> bool {
        let rows = self.snap.alerts.as_deref().unwrap_or_default();
        !alert.id.is_empty()
            && self.chat_home() == home
            && rows.contains(alert)
            && rows.iter().filter(|row| row.id == alert.id).count() == 1
    }

    pub fn dismiss_alert(&mut self, home: String, alert: sb_core::api::ApiAlert, cx: &mut Context<Self>) {
        let Some(base) = self.core.server().filter(|_| self.current_alert(&home, &alert)) else {
            self.toast("Check the latest alerts and try again.", None, true, cx);
            self.refresh(cx);
            return;
        };
        self.call(
            cx,
            move |core| core.dismiss_alert_at(&base, &alert.id),
            move |s, result, cx| {
                if s.chat_home() != home {
                    return;
                }
                if result.is_err() {
                    s.toast("Couldn’t confirm dismissal.", Some("Check the list again.".into()), true, cx);
                }
                s.refresh(cx);
            },
        );
    }

    /// Updates synced read/unread state on the server (#171). Quiet: never fires notifications.
    fn activity_reply(&mut self, edits: u64, feed: sb_core::activity::ActivityFeed) {
        if self.edits == edits {
            self.snap.activity = feed;
            self.edits += 1;
        }
    }

    pub fn activity_op(&mut self, body: serde_json::Value, cx: &mut Context<Self>) {
        #[cfg(test)]
        self.activity_sent.push(body.clone());
        match body["op"].as_str() {
            Some("read") | Some("unread") => {
                if let Some(id) = body["id"].as_str() {
                    let want = body["op"].as_str() == Some("read");
                    if let Some(it) = self.snap.activity.items.iter_mut().find(|i| i.id == id) {
                        it.read = want;
                        self.snap.activity.recount();
                    }
                }
            }
            Some("read_all") => {
                for it in &mut self.snap.activity.items {
                    it.read = true;
                }
                self.snap.activity.recount();
            }
            Some("clear") => {
                self.snap.activity.items.clear();
                self.snap.activity.unread = 0;
            }
            _ => {}
        }
        self.edits += 1;
        cx.notify();
        let edits = self.edits;
        self.call_prefs(
            cx,
            move |core| core.activity_op(&body),
            move |st, res, cx| {
                match res {
                    Ok(feed) => st.activity_reply(edits, feed),
                    Err(e) => st.toast("Couldn't update activity", Some(e.to_string()), true, cx),
                }
                st.refresh(cx);
                cx.notify();
            },
        );
    }

    /// The tray was opened: nothing in it is new any more.
    pub fn tray_seen(&mut self, cx: &mut Context<Self>) {
        if self.settings.notices.iter().any(|n| n.new) {
            for n in &mut self.settings.notices {
                n.new = false;
            }
            self.save_settings();
            cx.notify();
        }
    }

    /// Ignore, confirmed: gone from the tray for good.
    pub fn ignore_notice(&mut self, id: u64, cx: &mut Context<Self>) {
        self.settings.notices.retain(|n| n.id != id);
        self.save_settings();
        cx.notify();
    }

    /// Clear all, confirmed: every notice and parked setup problem is ignored.
    pub fn clear_tray(&mut self, cx: &mut Context<Self>) {
        self.settings.notices.clear();
        for (m, _, i) in self.setup_parked() {
            self.settings.setup_seen.push(format!("{m}:{}", i.id));
        }
        self.settings.setup_parked.clear();
        self.save_settings();
        cx.notify();
    }

    /// A notice's button: it does what it says, and the notice has done its job.
    pub fn notice_act(&mut self, id: u64, cx: &mut Context<Self>) -> Option<NoticeAct> {
        let i = self.settings.notices.iter().position(|n| n.id == id)?;
        let act = self.settings.notices[i].act.clone()?;
        self.settings.notices.remove(i);
        self.save_settings();
        match &act {
            NoticeAct::Resume { machine, sid, title } => self.resume_chat(machine, sid, title.clone(), cx),
            NoticeAct::Link { url } => open_link(cx, url),
            NoticeAct::Terminal { .. } | NoticeAct::Harbor => {} // the window opens it
        }
        cx.notify();
        Some(act)
    }

    pub fn hover_toast(&mut self, id: u64, on: bool) {
        if on {
            self.toast_hover = Some(id);
        } else if self.toast_hover == Some(id) {
            self.toast_hover = None;
        }
    }

    /// A toast's button: done, so it does not go to the tray.
    pub fn toast_act(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(act) = self.take_toast(id).and_then(|t| t.act) else { return };
        match act {
            NoticeAct::Resume { machine, sid, title } => self.resume_chat(&machine, &sid, title, cx),
            NoticeAct::Link { url } => open_link(cx, &url),
            NoticeAct::Terminal { key, .. } => cx.emit(AppEvent::Select(key)),
            NoticeAct::Harbor => cx.emit(AppEvent::Harbor),
        }
        cx.notify();
    }

    /// Closes a finished job card. `park`: it goes to the Notices tray (its X); not when its button was used.
    pub fn drop_job(&mut self, id: &str, park: bool, cx: &mut Context<Self>) {
        if let Some(i) = self.jobs.iter().position(|j| j.id == id && j.state.finished()) {
            let j = self.jobs.remove(i);
            if park {
                self.park_job(&j);
                self.save_settings();
            }
        }
        cx.notify();
    }

    /// Setup problems not yet closed: (machine, its label, the problem).
    pub fn setup_open(&self) -> Vec<(String, String, sb_core::api::ApiSetupIssue)> {
        self.snap
            .machines
            .iter()
            .filter(|m| m.online == Some(true))
            .flat_map(|m| m.setup.iter().map(move |i| (m.name.clone(), m.label.clone(), i.clone())))
            .filter(|(m, _, i)| {
                let k = format!("{m}:{}", i.id);
                !self.settings.setup_seen.contains(&k) && !self.settings.setup_parked.contains(&k)
            })
            .collect()
    }

    /// A setup notice's X: out of the corner, into the Notices tray.
    pub fn park_setup(&mut self, machine: &str, id: &str, cx: &mut Context<Self>) {
        let key = format!("{machine}:{id}");
        if !self.settings.setup_parked.contains(&key) {
            self.settings.setup_parked.push(key);
            if self.settings.setup_parked.len() > 200 {
                self.settings.setup_parked.drain(..50);
            }
            self.save_settings();
        }
        cx.notify();
    }

    /// Ignored (from the tray) or fixed: gone until the problem changes.
    pub fn close_setup(&mut self, machine: &str, id: &str, cx: &mut Context<Self>) {
        let key = format!("{machine}:{id}");
        if !self.settings.setup_seen.contains(&key) {
            self.settings.setup_seen.push(key);
            if self.settings.setup_seen.len() > 200 {
                self.settings.setup_seen.drain(..50);
            }
            self.save_settings();
        }
        cx.notify();
    }

    pub fn fix_setup(&mut self, machine: &str, id: &str, fix: &str, cx: &mut Context<Self>) {
        let (core, m, f, id) = (self.core.clone(), machine.to_string(), fix.to_string(), id.to_string());
        self.busy.insert(format!("setup:{m}:{id}"));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let m2 = m.clone();
            let res = cx.background_executor().spawn(async move { core.setup_fix(&m2, &f) }).await;
            let _ = this.update(cx, |s, cx| {
                s.busy.remove(&format!("setup:{m}:{id}"));
                match res {
                    Ok(()) => {
                        s.close_setup(&m, &id, cx);
                        s.toast("Fixed. New chats there get those tools", None, false, cx);
                    }
                    Err(e) => s.toast(
                        "Couldn't repair the tools on this computer.",
                        Some(format!("{e} Check the connection and try again.")),
                        true,
                        cx,
                    ),
                }
            });
        })
        .detach();
    }

    /// Stops the chat at `key` because its tab closed (`working`: once its reply is done). Only a stop sent this way
    /// is called off when the chat opens again; one asked for on the board stays.
    pub fn stop_on_close(&mut self, key: &str, working: bool, cx: &mut Context<Self>) {
        let Some(busy) = ActionId::Stop.verb().map(|v| format!("{key}:{v}")) else { return };
        if self.busy.contains(&busy) {
            return; // a stop is on its way already
        }
        self.close_stop.insert(key.to_string());
        self.act_when(ActionId::Stop, key, working.then_some("idle"), cx);
        if !self.busy.contains(&busy) {
            self.close_stop.remove(key); // not sent (the chat left the list)
        }
    }

    /// The person stopped the chat at `key` from this app within the last while.
    pub fn stopped_here(&self, key: &str) -> bool {
        self.user_stops.get(key).is_some_and(|at| stop_is_recent(*at, Self::now()))
    }

    /// The chat at `key` is open again: a stop still waiting for its reply to end, from closing its tab, is called
    /// off, so it does not end the chat just reopened.
    pub fn call_off_stops(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.close_stop.contains(key) {
            self.stop_off.insert(key.to_string());
        }
        for id in stops_from_close(&self.jobs, &self.close_jobs, key) {
            self.cancel_job(&id, cx);
        }
    }

    /// Calls off a job still waiting for its chat's work to end (Cancel, Keep running). Nothing has changed yet, so
    /// its card says so at once and goes away by itself.
    pub fn cancel_job(&mut self, id: &str, cx: &mut Context<Self>) {
        let busy = format!("job-off:{id}");
        if !self.busy.insert(busy.clone()) {
            return;
        }
        cx.notify();
        let (core, id, epoch) = (self.page_core.clone(), id.to_string(), self.prefs_epoch);
        cx.spawn(async move |this, cx| {
            let jid = id.clone();
            let res = cx.background_executor().spawn(async move { core.cancel_job(&jid) }).await;
            let _ = this.update(cx, |s, cx| {
                if epoch != s.prefs_epoch {
                    return;
                }
                s.busy.remove(&busy);
                match res {
                    Ok(()) => {
                        if let Some(j) = s.jobs.iter_mut().find(|j| j.id == id) {
                            j.call_off(Self::now());
                        }
                        s.refresh_in(Duration::from_millis(400), cx);
                    }
                    Err(e) => s.toast(
                        "Couldn't cancel the task.",
                        Some(format!("{e} Check its status before trying again.")),
                        true,
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// "Stop now" or "Start now" on a job still waiting for its chat's work: called off, then done at once, which
    /// cuts the work off.
    pub fn job_now(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(j) = self.jobs.iter().find(|j| j.id == id) else { return };
        let act = match j.kind {
            JobKind::Stop => ActionId::Stop,
            JobKind::Fresh => ActionId::Fresh,
            _ => return,
        };
        let Some(key) = j.key.clone() else { return };
        let busy = format!("job-off:{id}");
        if !self.busy.insert(busy.clone()) {
            return;
        }
        cx.notify();
        let (core, id, epoch) = (self.page_core.clone(), id.to_string(), self.prefs_epoch);
        cx.spawn(async move |this, cx| {
            let jid = id.clone();
            let res = cx.background_executor().spawn(async move { core.cancel_job(&jid) }).await;
            let _ = this.update(cx, |s, cx| {
                if epoch != s.prefs_epoch {
                    return;
                }
                s.busy.remove(&busy);
                match res {
                    Ok(()) => {
                        s.jobs.retain(|j| j.id != id);
                        s.act_when(act, &key, Some("now"), cx);
                    }
                    Err(e) => s.toast(
                        "Couldn't cancel the task.",
                        Some(format!("{e} Check its status before trying again.")),
                        true,
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---------- notifications ----------

    fn alert_rows(snap: &Snapshot) -> HashMap<&str, &sb_core::Session> {
        let mut rows = HashMap::new();
        for chat in snap.machines.iter().flat_map(|m| &m.sessions) {
            rows.entry(chat.key.as_str()).or_insert(chat);
        }
        rows
    }

    fn watching(cx: &mut Context<Self>) -> bool {
        cx.active_window().is_some_and(|handle| {
            handle
                .update(cx, |_, window, _| Self::in_front(window.is_window_active(), window.visibility().is_visible()))
                .unwrap_or(true)
        })
    }

    fn in_front(active: bool, visible: bool) -> bool {
        active && visible
    }

    fn notification_text(&self, text: &str, hidden: &str) -> String {
        if self.prefs.as_ref().is_none_or(|p| p.hide_alert_text == Some(true)) {
            hidden.to_owned()
        } else {
            text.to_owned()
        }
    }

    /// Post new alerts once and withdraw them when answered or dismissed on any device.
    fn notify_alerts(&mut self, cx: &mut Context<Self>) {
        // With its switch for questions off, the server leaves them out. That switch is about the phones: this computer has its
        // own, so the app then goes on seeing questions for itself.
        let asks = self.prefs.as_ref().is_some_and(|p| p.notify.iter().any(|n| n.key == "ask" && n.on));
        let from = self.snap.alerts.is_some() && asks;
        // A change of who decides hands over what was told, so nothing is told twice and nothing is left out.
        let mut own = None;
        if from != self.asks_from {
            if from {
                own = self.needs.take();
                // Held messages stay local. A handoff is not their first board.
                if let Some(previous) = &mut own {
                    let now = Self::now();
                    let mut held = HashSet::new();
                    for s in self.snap.machines.iter().flat_map(|m| &m.sessions) {
                        if s.lamp(now) == sb_core::Lamp::Held && previous.remove(&s.key) {
                            held.insert(s.key.clone());
                        }
                    }
                    self.needs = Some(held);
                }
            } else {
                let heard = self.alerts.heard();
                self.notified.retain(|key, _| !heard.contains(key));
                self.needs.get_or_insert_default().extend(heard);
            }
        }
        self.asks_from = from;
        let Some(list) = &self.snap.alerts else { return };
        let now = Self::now();
        let sub_notify = self.sub_notify_on();
        let waits = self
            .snap
            .machines
            .iter()
            .flat_map(|m| &m.sessions)
            .filter(|s| s.needs_you(now) && (sub_notify || s.parent.is_none()))
            .map(|s| s.key.clone())
            .collect();
        let step = self.alerts.step(list, from, own, &waits);
        for tag in &step.gone {
            cx.dismiss_system_notification(tag);
        }
        if step.new.is_empty() || !self.notify_on() || Self::watching(cx) {
            return;
        }
        let rows = Self::alert_rows(&self.snap);
        for a in &step.new {
            let key = a.key();
            // Only a current row can tell us whether this was a message between chats.
            let Some(chat) = rows.get(key.as_str()) else {
                self.alerts.defer_alert(a);
                continue;
            };
            if !crate::alerts::for_person(&a.kind, chat.is_sent(), chat.needs_you(now))
                || self.is_hidden(&key)
                || (!sub_notify && chat.parent.is_some())
            {
                continue;
            }
            self.alerts.posted(a);
            cx.show_system_notification(SystemNotification {
                tag: a.key().into(),
                title: self.notification_text(&a.title, "Switchboard").into(),
                body: self.notification_text(&format!("{} · {}", a.text, a.on), "Check the board.").into(),
                actions: vec![],
            });
        }
    }

    /// The app's own way: for an older server, while the home computer is away, and while the server leaves questions out.
    /// Else it only watches for held messages, which are never among the server's alerts.
    ///
    /// Posts a notification when a chat starts needing you, and takes it back when it stops. Never on the first
    /// load (that would replay everything), never while a Switchboard window is in front, and once per waiting
    /// spell: a chat that drops out of "needs you" for a poll and comes back has nothing new to say.
    fn notify_needs(&mut self, cx: &mut Context<Self>) {
        let now = Self::now();
        let sub_notify = self.sub_notify_on();
        let current: HashSet<String> = self
            .snap
            .machines
            .iter()
            .flat_map(|m| &m.sessions)
            // Parked chats (waiting more than a day) neither count nor notify.
            // Sub-chats do not notify unless "Notify me about sub-chats too" is on.
            .filter(|s| !self.is_hidden(&s.key) && s.needs_you(now) && (sub_notify || s.parent.is_none()))
            .filter(|s| !self.asks_from || s.lamp(now) == sb_core::Lamp::Held)
            .map(|s| s.key.clone())
            .collect();
        // Keep a spell through a brief change of status, but forget it when the chat disappears.
        let by_key =
            if current.is_empty() && self.notified.is_empty() { HashMap::new() } else { Self::alert_rows(&self.snap) };
        let spell = |s: &sb_core::Session| {
            let ask = s.ask.as_ref().filter(|a| !a.at.is_empty()).map(|a| a.at.clone());
            (s.active.round() as i64, ask)
        };
        let Some(before) = self.needs.replace(current.clone()) else {
            // The first load is not news: what waits now counts as told.
            self.notified =
                current.iter().filter_map(|k| by_key.get(k.as_str()).map(|s| (k.clone(), spell(s)))).collect();
            return;
        };
        for gone in before.difference(&current) {
            cx.dismiss_system_notification(gone);
        }
        self.notified.retain(|k, _| by_key.contains_key(k.as_str()));
        let mut new = Vec::new();
        for key in &current {
            let Some(s) = by_key.get(key.as_str()).copied() else { continue };
            let next = spell(s);
            let changed = match (self.notified.get(key), &next.1) {
                (Some((_, Some(old))), Some(at)) => old != at,
                (previous, _) => !before.contains(key) && previous.is_none_or(|old| old.0 != next.0),
            };
            if changed {
                new.push(key.clone());
            }
            if changed || next.1.is_some() || !self.notified.contains_key(key) {
                self.notified.insert(key.clone(), next);
            }
        }
        if new.is_empty() || !self.notify_on() || Self::watching(cx) {
            return;
        }
        for key in &new {
            let Some(s) = by_key.get(key.as_str()).copied() else { continue };
            // A sent task says so first: it is not a chat the person started, and they may not know its name.
            let location = if sb_core::board::hide_computers(&self.snap) {
                String::new()
            } else {
                format!(" on {}", s.machine_label)
            };
            let (title, body) = if s.is_sent() {
                ("A sub-chat needs you".to_string(), format!("{}{location}", s.topic))
            } else {
                (s.topic.clone(), format!("{}{location}", s.phrase(now)))
            };
            cx.show_system_notification(SystemNotification {
                tag: key.clone().into(),
                title: self.notification_text(&title, "Switchboard").into(),
                body: self.notification_text(&body, "A chat needs you.").into(),
                actions: vec![],
            });
        }
    }

    /// Selects a chat in every window: a key, or a notification's tag. One for a chat that is gone leaves the
    /// selection as it is.
    pub fn select(&mut self, key: String, cx: &mut Context<Self>) {
        let snap = &self.snap;
        let known = |k: &str| snap.session(k).is_some() || snap.replaced_row(k).is_some();
        if let Some(key) = tag_chat(&key, &self.jobs, known) {
            cx.emit(AppEvent::Select(key));
        }
    }

    // ---------- actions ----------

    /// Tells the server which chats this app has open in tabs (the saved list, so it holds while the app is closed),
    /// when that changed since it last took it, and once a day anyway: the server forgets an app it has not heard
    /// from in 30 days. A failed send goes again on the next refresh.
    fn send_tabs(&mut self, cx: &mut Context<Self>) {
        self.drop_drafts();
        self.typed.tidy(Self::now());
        let tabs = (self.settings.tabs.clone(), self.settings.drafts.clone());
        let now = Self::now();
        if self.tabs_sending || !tabs_due(self.tabs_sent.as_ref(), &tabs, now) {
            return;
        }
        self.tabs_sending = true;
        let sent = tabs.clone();
        self.call(
            cx,
            move |core| core.report_tabs(crate::library::this_mac().unwrap_or("desktop"), &tabs.0, &tabs.1),
            move |st, res, _| {
                st.tabs_sending = false;
                match res {
                    Ok(()) => st.tabs_sent = Some((sent, now)),
                    Err(e) => log::info!("sending tabs failed: {e}"),
                }
            },
        );
    }

    /// Runs `work` against the core off the UI thread, then `done` back on it.
    pub(crate) fn call<R: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Core) -> Result<R, CoreError> + Send + 'static,
        done: impl FnOnce(&mut AppState, Result<R, CoreError>, &mut Context<AppState>) + 'static,
    ) {
        let core = self.core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { work(&core) }).await;
            let _ = this.update(cx, |s, cx| done(s, res, cx));
        })
        .detach();
    }

    /// Open in Claude (Enter): the chat's link, or a word on why there is none.
    pub fn open(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(s) = self.snap.session(key) {
            match &s.url {
                Some(u) => open_link(cx, u),
                None => {
                    let sub = if s.alive && !s.background() {
                        format!("It's open in the terminal on {}.", s.machine_label)
                    } else if s.is_acp() {
                        return cx.emit(AppEvent::OpenTerm { key: key.to_string(), resume: false });
                    } else if s.is_codex() {
                        format!("Codex chats have none. Open its terminal to use it on {}.", s.machine_label)
                    } else if let (true, Some(id)) = (s.alive, &s.bg_id) {
                        format!(
                            "It runs in the background on {}. Run claude attach {id} there to watch it.",
                            s.machine_label
                        )
                    } else {
                        "Open it to get one.".to_string()
                    };
                    let title = format!("No Claude link for {}", s.topic);
                    self.toast(title, Some(sub), false, cx);
                }
            }
        } else if let Some(r) = self.snap.replaced_row(key)
            && let Some(u) = &r.url
        {
            open_link(cx, u);
        }
    }

    /// Every action except Continue (needs a machine), Newer (a selection) and Start fresh's confirm (the window asks).
    pub fn act(&mut self, id: ActionId, key: &str, cx: &mut Context<Self>) {
        self.act_when(id, key, None, cx)
    }

    /// The user's answer to a need "busy": "idle" (queued until the work ends), "now", or None (cancel).
    pub fn answer_busy(&mut self, when: Option<&'static str>, cx: &mut Context<Self>) {
        let Some(ask) = self.busy_ask.take() else { return };
        cx.notify();
        let Some(w) = when else {
            if let BusyRetry::Relaunch { key, .. } = ask.retry {
                cx.emit(AppEvent::ModelRefused { key, error: "Change cancelled.".into(), uncertain: false });
            }
            return;
        };
        match ask.retry {
            BusyRetry::Act { id, key } => self.act_when(id, &key, Some(w), cx),
            BusyRetry::Continue { key, to, mode, carry_work, allow_ignored, request_id } => {
                self.continue_when(&key, &to, Some(w), mode, carry_work, allow_ignored, request_id, cx)
            }
            BusyRetry::Relaunch { key, body } => self.relaunch(&key, body, Some(w), cx),
        }
    }

    fn ask_busy(
        &mut self,
        what: &'static str,
        message: String,
        busy: Vec<BusyInfo>,
        retry: BusyRetry,
        cx: &mut Context<Self>,
    ) {
        self.busy_ask = Some(BusyAsk { what, message, busy, retry });
        cx.notify();
    }

    pub fn act_when(&mut self, id: ActionId, key: &str, when: Option<&'static str>, cx: &mut Context<Self>) {
        let now = Self::now();
        match id {
            ActionId::Open => return self.open(key, cx),
            ActionId::ArchiveInClaude => {
                if let Some(u) = self.snap.replaced_row(key).and_then(|r| r.url.clone()) {
                    open_link(cx, &u);
                }
                return;
            }
            ActionId::Attach => {
                if let Some(id) = self.snap.session(key).and_then(|s| s.bg_id.clone()) {
                    copy_text(cx, format!("claude attach {id}"));
                    self.toast("Copied. Run it in a terminal on that computer.", None, false, cx);
                }
                return;
            }
            ActionId::Newer | ActionId::Continue | ActionId::Link | ActionId::Rename => return,
            ActionId::Keep => return self.keep(key, cx),
            ActionId::Adopt => return self.adopt(key, cx),
            ActionId::Unlink => return self.unlink(key, false, cx),
            ActionId::Split => return self.unlink(key, true, cx),
            _ => {}
        }
        if id == ActionId::Stop && self.snap.session(key).is_some_and(|s| s.is_acp()) {
            return self.stop_answer(key, cx);
        }
        let Some(verb) = id.verb() else { return };
        // The row can be a current chat or a replaced one (Resume as is, Dismiss).
        let (machine, sid, title, label, bg_alive) = if let Some(s) = self.snap.session(key) {
            (s.machine.clone(), s.sid.clone(), s.title.clone(), s.machine_label.clone(), s.background() && s.alive)
        } else if let Some(r) = self.snap.replaced_row(key) {
            (r.machine.clone(), r.sid.clone(), r.title.clone(), r.machine_label.clone(), r.background() && r.alive)
        } else {
            return;
        };
        let busy = format!("{key}:{}", if id == ActionId::Fork { "fork" } else { verb });
        if !self.busy.insert(busy.clone()) {
            return;
        }
        cx.notify();
        let close = if id == ActionId::Handoff { Some(bg_alive) } else { None };
        if matches!(id, ActionId::Stop | ActionId::Dismiss | ActionId::Handoff | ActionId::Fresh) {
            self.user_stops.retain(|_, at| stop_is_recent(*at, now));
            self.user_stops.insert(key.to_string(), now);
        }
        if id == ActionId::Dismiss {
            self.hidden.insert(key.to_string(), now);
        }
        let key = key.to_string();
        let work = (id == ActionId::Stop).then(|| {
            let mut body = serde_json::json!({"verb":"stop","machine":machine,"sid":sid});
            if let Some(w) = when {
                body["when"] = w.into();
            }
            let token = self.work_id("Stop", &body, talk::new_id());
            self.remember_work("Stop", title.clone(), body.clone(), &token);
            (token, body)
        });
        let epoch = self.prefs_epoch;
        let stop = work.clone();
        let (m2, s2, v2) = (machine.clone(), sid.clone(), verb.to_string());
        let page = self.page_core.clone();
        // Dispatch Stop before even encoding the settings snapshot.
        let action = cx.background_executor().spawn(async move {
            if let Some((token, body)) = stop {
                return page.desktop_action(&body, &token);
            }
            if id == ActionId::Fork { page.fork(&m2, &s2, when) } else { page.act_when(&m2, &v2, &s2, close, when) }
        });
        if work.is_some() {
            self.save_settings();
        }
        cx.spawn(async move |this, cx| {
            let res = action.await;
            let _ = this.update(cx, |st, cx| {
                if let Some((work, _)) = work {
                    st.settle_work(&work, matches!(talk::outcome(&res), Outcome::Unsure), cx);
                }
                if epoch != st.prefs_epoch {
                    return;
                }
                st.busy.remove(&busy);
                let off = id == ActionId::Stop && st.stop_off.remove(&key);
                let closing = id == ActionId::Stop && st.close_stop.remove(&key);
                match res {
                    Err(CoreError::Busy { message, busy }) => {
                        if id == ActionId::Dismiss {
                            st.hidden.remove(&key);
                        }
                        let what = match id {
                            ActionId::Stop => "Stop it",
                            ActionId::Fresh => "Start fresh",
                            ActionId::Handoff => "Close it",
                            _ => "Go ahead",
                        };
                        st.ask_busy(what, message, busy, BusyRetry::Act { id, key }, cx);
                    }
                    // Queued until its work ends: a card follows it, with Stop now and Keep running.
                    Ok(Some(jid)) if id == ActionId::Stop => {
                        st.start_job(&jid, JobKind::Stop, Some(key), &label, &label, Some(title), None, cx);
                        if off {
                            st.cancel_job(&jid, cx);
                        } else if closing {
                            st.close_jobs.insert(jid);
                        }
                    }
                    Ok(job) if id.is_job() => {
                        let (topic, tag) = names::split(&title);
                        let (kind, name) = match id {
                            ActionId::Fresh => {
                                (JobKind::Fresh, Some(names::fresh(&topic, names::fresh_n(tag.as_deref()))))
                            }
                            ActionId::Resume => (JobKind::Resume, Some(names::resumed(&topic))),
                            ActionId::Fork => (JobKind::Fork, Some(names::forked(&topic))),
                            _ => (JobKind::Handoff, None),
                        };
                        match job {
                            Some(jid) => {
                                if id == ActionId::Fresh && st.fresh_here.remove(&key) {
                                    cx.emit(AppEvent::FreshHere { key: key.clone(), job: jid.clone() });
                                }
                                st.start_job(&jid, kind, Some(key), &label, &label, Some(title), name, cx)
                            }
                            None => st.toast(format!("{} was sent", kind.label()), None, false, cx),
                        }
                    }
                    Ok(_) => {
                        let msg = match id {
                            ActionId::Pass => format!("Send it again on {label}. It goes through this time."),
                            ActionId::Stop => format!("Stopped {}", names::split(&title).0),
                            _ => "Dismissed".into(),
                        };
                        let sub = match id {
                            ActionId::Dismiss => Some("It comes back when Claude replies there again.".to_string()),
                            ActionId::Stop => Some(format!("On {label}. Its memory is free again.")),
                            _ => None,
                        };
                        let act = (id == ActionId::Stop).then(|| NoticeAct::Resume {
                            machine: machine.clone(),
                            sid: sid.clone(),
                            title: Some(title.clone()),
                        });
                        st.toast_with(msg, sub, false, act, cx);
                        st.refresh_in(Duration::from_millis(600), cx);
                    }
                    Err(e) => {
                        if id == ActionId::Dismiss {
                            st.hidden.remove(&key);
                        }
                        st.toast(e.to_string(), None, true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---------- Antigravity (#95), OpenCode (#715) and GitHub Copilot (#716) ----------

    /// Stop in such a chat: its answer ends and the chat goes on.
    fn stop_answer(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some((machine, sid)) = self.snap.session(key).map(|s| (s.machine.clone(), s.sid.clone())) else { return };
        let busy = format!("{key}:stop");
        if !self.busy.insert(busy.clone()) {
            return;
        }
        cx.notify();
        let epoch = self.prefs_epoch;
        let page = self.page_core.clone();
        let label = machine.clone();
        let action = cx.background_executor().spawn(async move { page.interrupt(&machine, &sid) });
        let work = self.work_notice("Stop reply", label, cx);
        cx.spawn(async move |this, cx| {
            let res = action.await;
            let _ = this.update(cx, |st, cx| {
                st.settle_work(&work, matches!(talk::outcome(&res), Outcome::Unsure), cx);
                if epoch != st.prefs_epoch {
                    return;
                }
                st.busy.remove(&busy);
                match talk::outcome(&res) {
                    Outcome::Done => {}
                    Outcome::Refused(why) => st.toast(why, None, true, cx),
                    Outcome::Unsure => st.toast(
                        "Switchboard couldn't confirm that the chat stopped. Check the chat before trying again.",
                        None,
                        true,
                        cx,
                    ),
                }
                st.refresh_in(Duration::from_millis(600), cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The agent of the chat that job `id` starts, when it has a page in place of a terminal.
    pub fn talk_job(&self, id: &str) -> Option<Agent> {
        self.talk_jobs.get(id).copied()
    }

    pub(crate) fn restore_messages(&mut self) {
        // Always migrate to the original settings entry. If only one file
        // reached disk before a crash, repeating this cannot reassign it.
        let mut changed = false;
        for u in &mut self.settings.unsent {
            if !u.chat.contains('\0') {
                u.chat.insert(0, '\0');
                changed = true;
            }
        }
        let now = Self::now();
        self.typed.adopt_legacy();
        self.typed.reconcile(&self.settings.unsent, now);
        self.typed.flush(now);
        if changed {
            self.save_settings_quietly();
        }
    }

    pub fn chat_home(&self) -> String {
        self.settings.chat_scope.clone()
    }

    fn switch_scope(&mut self, scope: String) {
        if self.settings.chat_scope == scope {
            return;
        }
        self.inactive_pages.retain(|_, v| v.strong_count() > 0);
        self.inactive_pages.insert(self.chat_home(), Arc::downgrade(&self.page_core));
        let previous = std::mem::replace(&mut self.settings.chat_scope, scope);
        let settings = &mut self.settings;
        if let Some(start) = settings.unsure_start.take() {
            settings.other_starts.insert(previous.clone(), start);
        }
        if let Some(id) = settings.pending_queue.take() {
            settings.other_queues.insert(previous.clone(), id);
        }
        settings.unsure_start = settings.other_starts.remove(&settings.chat_scope);
        settings.pending_queue = settings.other_queues.remove(&settings.chat_scope);
        self.settings.draft_origin.get_or_insert(previous.clone());
        let drafts = &self.settings.start_drafts;
        self.jobs.retain(|job| !drafts.iter().any(|(h, id, _)| h == &previous && id.as_ref() == Some(&job.id)));
        // Chat keys can be identical on two homes. Retire pending action state
        // with the page that owns it, including a Stop waiting for a job ID.
        self.busy.retain(|key| {
            ![":stop", ":relaunch", ":dismiss", ":fork", ":handoff", ":fresh", ":resume", ":pass"]
                .iter()
                .any(|suffix| key.ends_with(*suffix))
        });
        self.busy_ask = None;
        self.trust_ask = None;
        self.move_ask = None;
        self.stop_off.clear();
        self.close_stop.clear();
        self.busy.retain(|k| !k.starts_with("job-off:"));
        self.user_stops.clear();
        self.hidden.clear();
        self.fresh_here.clear();
        self.busy.retain(|k| !k.starts_with("later:") && !k.starts_with("schedule:"));
        self.later_took.clear();
        self.schedules_took.clear();
        self.created_schedule = None;
        // An unanswered schedule creation must keep its request ID if the
        // person leaves this home and comes back to the same form.
        self.retry_ids.retain(|key, _| key.starts_with("later:") || key.starts_with("schedule:"));
        if !self.retry_ids.is_empty() {
            self.queue_retries.insert(previous.clone(), std::mem::take(&mut self.retry_ids));
        }
        self.retry_ids = self.queue_retries.remove(&self.settings.chat_scope).unwrap_or_default();
        self.settings.last_chat_home.get_or_insert(previous.clone());
        let routes = self.settings.other_routes.remove(&self.settings.chat_scope).unwrap_or_default();
        self.settings.other_routes.insert(previous, std::mem::replace(&mut self.settings.saved, routes));
        // Retire the old pages' resolver before any new routes are added.
        self.page_core.set_servers(Vec::new());
        self.listening = None;
        self.core.set_servers(Vec::new());
        self.page_core = self
            .inactive_pages
            .remove(&self.settings.chat_scope)
            .and_then(|old| old.upgrade())
            .unwrap_or_else(|| Arc::new(self.core.for_page()));
        self.chat_routes(self.settings.saved.connect_order());
        self.pending_delta = None;
        self.star_pending.clear();
        self.star_want.clear();
        self.usage_seq += 1;
        self.usage_loading = false;
        self.usage_asking = false;
        self.usage_loaded = 0.;
        self.usage = None;
        self.usage_error = None;
        self.accounts_list = None;
        self.accounts_err = None;
        self.accounts_at = 0.;
        self.accounts_loading = false;
        self.accounts_again = false;
        self.account_checks = 0;
        self.detail_pending = 0;
        self.acct_usage.clear();
        self.acct_budget.clear();
        self.told.clear();
        self.sign_ins.clear();
        self.ties.clear();
        self.acct_err = None;
        self.acct_busy = 0;
        self.prefs_epoch += 1;
        self.home_start = None;
        self.prefs = None;
        self.prefs_at = 0.;
        self.prefs_failed = false;
        self.models = None;
        self.look_sent = self.look_edits;
        self.acp_chats_err = None;
        self.agy_busy.clear();
        self.setup_said.clear();
        self.setup_asked.clear();
        self.setup_from.clear();
        self.snap = Snapshot::empty();
        self.threads.clear();
        self.alerts = Default::default();
        self.asks_from = false;
        self.needs = None;
        self.notified.clear();
        self.live = false;
        self.requests = Default::default();
        self.pending_seq += 1;
        self.pending_at = None;
        self.pending_warning = None;
        self.home_offer = None;
        self.pending_updates.clear();
        self.optional = Default::default();
        self.settings.optional_closed = false;
    }

    pub(crate) fn paired_home(&mut self, id: Option<&str>) {
        let Some(id) = id.filter(|s| !s.is_empty()) else { return };
        let scope = self.chat_home();
        if let Some(known) = self.settings.paired_scopes.get(id) {
            if known == &scope {
                return;
            }
            self.switch_scope(known.clone());
        } else {
            if self.settings.paired_scopes.values().any(|v| v == &scope) {
                self.switch_scope(talk::new_id());
            }
            self.settings.paired_scopes.insert(id.to_owned(), self.chat_home());
        }
        self.save_settings_quietly();
    }

    pub(crate) fn notes_key(&self, chat: &str) -> Option<String> {
        let s = self.snap.session(chat)?;
        let computer = self.snap.machine(&s.machine)?;
        if !self.live || computer.online != Some(true) {
            return None;
        }
        Some(notes_key(&self.storage_key(chat), &s.folder, &s.project))
    }

    pub fn storage_key(&self, chat: &str) -> String {
        format!("{}\0{chat}", self.chat_home())
    }

    /// What was typed in the box of `chat` and not sent (typed.rs).
    pub fn typed(&self, chat: &str) -> Option<&str> {
        self.typed.get(&self.storage_key(chat))
    }

    pub fn typed_put(&mut self, chat: &str, text: &str, cx: &mut Context<Self>) {
        self.typed.put(&self.storage_key(chat), text, Self::now());
        self.typed_changed(chat, cx);
    }

    pub fn keep_in_chat(&mut self, chat: &str) {
        self.typed.keep_in_chat(&self.storage_key(chat));
    }

    pub fn in_chat(&self, chat: &str) -> bool {
        self.typed.in_chat(&self.storage_key(chat))
    }

    /// The hub has all of the text from the message box.
    pub fn typed_taken(&mut self, chat: &str, text: &str, cx: &mut Context<Self>) {
        self.typed.taken(&self.storage_key(chat), text, Self::now());
        self.typed_changed(chat, cx);
    }

    fn typed_changed(&mut self, chat: &str, cx: &mut Context<Self>) {
        cx.emit(AppEvent::Typed(chat.to_string()));
        self.typed_wait = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPED_PAUSE).await;
            let _ = this.update(cx, |s, _| s.typed_flush());
        });
    }

    #[cfg(test)]
    pub fn typed_at(&mut self, file: PathBuf) {
        self.typed = crate::typed::Typed::load(Some(file), Self::now());
    }

    /// Writes down what was typed, without waiting for the pause.
    pub fn typed_flush(&mut self) {
        self.typed.flush(Self::now());
    }

    pub fn typed_carry(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        self.typed.carry(&self.storage_key(from), &self.storage_key(to), Self::now());
        cx.emit(AppEvent::Typed(from.to_string()));
        cx.emit(AppEvent::Typed(to.to_string()));
    }

    /// The right to put the text of `chat` into its terminal, for as long as the answer is kept: with the chat in two
    /// tabs it goes in once. None while another tab has it.
    pub fn typed_hold(&mut self, chat: &str) -> Option<Rc<()>> {
        let chat = self.storage_key(chat);
        if self.typed_held.get(&chat).is_some_and(|h| h.strong_count() > 0) {
            return None;
        }
        self.typed_held.retain(|_, h| h.strong_count() > 0);
        let hold = Rc::new(());
        self.typed_held.insert(chat, Rc::downgrade(&hold));
        Some(hold)
    }

    /// The messages to `chat` that are not settled, oldest first.
    pub fn unsent(&self, chat: &str) -> Vec<talk::Unsent> {
        let key = self.storage_key(chat);
        self.settings
            .unsent
            .iter()
            .filter(|u| u.chat == key)
            .map(|u| {
                let mut u = u.clone();
                u.chat = chat.to_owned();
                u
            })
            .collect()
    }

    /// A message goes out: kept with its id until its end is known.
    pub fn unsent_put(&mut self, chat: String, s: &talk::Sending) -> Option<crate::save::Receipt> {
        if self.settings.unsent.iter().all(|u| u.id != s.id) {
            let (id, text) = (s.id.clone(), s.text.clone());
            let chat = self.storage_key(&chat);
            self.settings.unsent.push(talk::Unsent { chat, id, text, at: Self::now(), from: None, why: None });
        }
        // A retry can still be in memory after the first write failed.
        self.track_settings()
    }

    /// Where the chat ended before message `id` was typed into its terminal: known again after the page or the app closes.
    pub fn unsent_from(&mut self, id: &str, from: u64) {
        if let Some(u) = self.settings.unsent.iter_mut().find(|u| u.id == id) {
            u.from = Some(from);
            self.save_settings();
        }
    }

    /// How message `id` ended. A no waits here until the chat's page has said it.
    pub fn unsent_is(&mut self, id: &str, how: &talk::Outcome, cx: &mut Context<Self>) {
        if self.delivering.remove(id) {
            cx.notify();
        }
        match how {
            talk::Outcome::Done => return self.unsent_drop(&[id.to_string()], cx),
            talk::Outcome::Unsure => return,
            talk::Outcome::Refused(why) => {
                let Some(u) = self.settings.unsent.iter_mut().find(|u| u.id == id) else { return };
                u.why = Some(why.clone());
            }
        }
        self.save_settings();
        cx.notify();
    }

    pub fn unsent_drop(&mut self, ids: &[String], cx: &mut Context<Self>) {
        let n = self.settings.unsent.len();
        self.settings.unsent.retain(|u| !ids.contains(&u.id));
        if self.settings.unsent.len() != n {
            self.save_settings();
            cx.notify();
        }
    }

    /// Such a start goes out: its id is known again if the same is asked while nobody knows its end.
    pub fn agy_start_out(&mut self, (id, body): (String, String)) -> Option<crate::save::Receipt> {
        // (counted from the first time it went out)
        if self.settings.unsure_start.as_ref().is_none_or(|u| u.id != id) {
            self.settings.unsure_start = Some(talk::UnsureStart { body, id, at: Self::now() });
        }
        self.track_settings()
    }

    /// The server's answer to a start: what to say when it wasn't a yes.
    pub fn agy_start_said(&mut self, id: &str, res: &Result<Option<String>, CoreError>) -> Option<String> {
        let said = match talk::outcome(res) {
            talk::Outcome::Unsure => return Some(talk::MAYBE_STARTED.into()),
            talk::Outcome::Done => None,
            talk::Outcome::Refused(why) => Some(why),
        };
        let before = self.settings.other_starts.len();
        self.settings.other_starts.retain(|_, u| u.id != id);
        if self.settings.unsure_start.take_if(|u| u.id == id).is_some() || before != self.settings.other_starts.len() {
            self.save_settings();
        }
        said
    }

    /// An agent's sign-in or installer is on its way to a terminal tab.
    pub fn setup_opening(&self, machine: &str, agent: Agent) -> bool {
        self.agy_busy.contains(&format!("{machine}:{}:run", agent.key()))
    }

    /// An agent's installer, or its own sign-in, is open in a tab there.
    pub fn setup_tab(&self, machine: &str, agent: Agent) -> bool {
        self.setup_tabs.contains(&setup_key(machine, agent))
    }

    /// Such a tab opened. Any other sign-in tab is told by its own try (`sign_ins`).
    pub fn login_opened(&mut self, machine: &str, account: &str) {
        if let Some(agent) = setup_agent(account) {
            self.setup_tabs.insert(setup_key(machine, agent));
        }
    }

    /// This agent's own sign-in or installer is open there, or about to be.
    pub fn acp_signing(&self, machine: &str, agent: Agent) -> bool {
        self.setup_opening(machine, agent) || self.setup_tab(machine, agent)
    }

    /// Why this agent's last Install or Update didn't start there, if it didn't.
    pub fn setup_why(&self, machine: &str, agent: Agent) -> Option<&str> {
        self.setup_said.get(&setup_key(machine, agent)).filter(|r| r.again).map(|r| r.why.as_str())
    }

    /// The question that keeps this agent's update waiting there.
    pub fn setup_asks(&self, machine: &str, agent: Agent) -> Option<&SetupAsk> {
        self.setup_asked.get(&setup_key(machine, agent))
    }

    pub fn setup_drop_ask(&mut self, machine: &str, agent: Agent, cx: &mut Context<Self>) {
        self.setup_asked.remove(&setup_key(machine, agent));
        cx.notify();
    }

    /// The question a tab of `account` (an Install or Update, by `attempt`) can answer.
    pub fn setup_asks_tab(&self, machine: &str, account: &str, attempt: u64) -> Option<&SetupAsk> {
        let (agent, op) = (setup_agent(account)?, setup_op(attempt)?);
        self.setup_asks(machine, agent).filter(|a| a.op == op)
    }

    fn setup_version(&self, machine: &str, agent: Agent) -> Option<String> {
        let m = self.snap.machine(machine)?;
        if agent.is_acp() {
            return m.acp(agent)?.version.clone();
        }
        m.agent_setup.as_ref()?.get(agent.key())?.version.clone()
    }

    fn setup_refused(&mut self, key: String, why: String) {
        self.setup_said.insert(key, Refused { why, again: true });
    }

    /// Try again on an Install or Update whose link dropped: that computer says first which version it has now, for
    /// the update may have run to its end. Only when it hasn't, or can't tell, does it start over.
    fn setup_again(&mut self, machine: String, agent: Agent, op: Op, far: bool, cx: &mut Context<Self>) {
        let key = setup_key(&machine, agent);
        let busy = format!("{key}:run");
        if !self.agy_busy.insert(busy.clone()) {
            return;
        }
        self.setup_said.remove(&key);
        self.setup_asked.remove(&key);
        cx.notify();
        let body = setup::look(&machine, agent);
        self.call_prefs(
            cx,
            move |page| page.account_op(&body),
            move |st, res, cx| {
                st.agy_busy.remove(&busy);
                match res {
                    Ok(r) => st.setup_looked(machine, agent, op, r.setup_version(agent), far, cx),
                    Err(e) => st.setup_refused(key, e.to_string()),
                }
                cx.notify();
            },
        );
    }

    /// `now`: the version that computer found, None when it can't tell.
    pub fn setup_looked(
        &mut self,
        machine: String,
        agent: Agent,
        op: Op,
        now: Option<String>,
        far: bool,
        cx: &mut Context<Self>,
    ) {
        let key = setup_key(&machine, agent);
        let before = self.setup_from.get(&key).cloned().flatten();
        let done = match (&before, &now) {
            (Some(b), Some(n)) => b != n,
            (None, Some(_)) => op == Op::Install,
            _ => false,
        };
        let Some(v) = now.filter(|_| done) else { return self.setup_run_for(machine, agent, op, false, far, cx) };
        let label = self.snap.machine(&machine).map_or(machine.clone(), |m| m.label.clone());
        let why = format!("{} on {label} is version {v} now. You can close this tab.", agent.name());
        self.setup_said.insert(key, Refused { why, again: false });
        self.refresh(cx);
    }

    /// Install or Update of an agent on a computer, in a terminal tab. Only ever from a press, once at a time for
    /// each agent there. `anyway`: the person read that its chats run there and goes on.
    pub fn setup_run(&mut self, machine: String, agent: Agent, op: Op, anyway: bool, cx: &mut Context<Self>) {
        self.setup_run_for(machine, agent, op, anyway, false, cx)
    }

    /// `far`: for the window Install & sign in, which shows what comes of it itself. Every answer carries the mark
    /// of its own request, so two that are on their way at once can't be mixed up.
    fn setup_run_for(
        &mut self,
        machine: String,
        agent: Agent,
        op: Op,
        anyway: bool,
        far: bool,
        cx: &mut Context<Self>,
    ) {
        let key = setup_key(&machine, agent);
        let busy = format!("{key}:run");
        if self.setup_tabs.contains(&key) || !self.agy_busy.insert(busy.clone()) {
            return;
        }
        self.setup_said.remove(&key);
        self.setup_asked.remove(&key);
        cx.notify();
        let from = self.setup_version(&machine, agent);
        let body = setup::body(&machine, agent, op, anyway);
        #[cfg(test)]
        self.test_setup.push(body.clone());
        self.call_prefs(
            cx,
            move |core| core.agent_setup(&body),
            move |st, res, cx| {
                st.agy_busy.remove(&busy);
                match res {
                    Ok(Reply::Ticket(ticket)) => {
                        st.setup_from.insert(key, from);
                        let account = setup_account(agent);
                        cx.emit(AppEvent::OpenLogin {
                            ticket,
                            title: format!("{} {}", op.label(), agent.name()),
                            far,
                            account,
                            attempt: if op == Op::Install { 2 } else { 3 },
                        })
                    }
                    Ok(Reply::Running(why)) => st.setup_question(SetupAsk { machine, agent, op, why }),
                    Err(e) => {
                        st.setup_refused(key, e.to_string());
                        if !far {
                            st.toast(e.to_string(), None, true, cx);
                        }
                    }
                }
                cx.notify();
            },
        );
    }

    /// Install or Update for the window Install & sign in. `again`: the last try's link dropped, so that computer
    /// says first which version it has. False when it's open already, somewhere else.
    pub fn far_run(
        &mut self,
        machine: &str,
        agent: Agent,
        op: Op,
        anyway: bool,
        again: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.setup_tab(machine, agent) || self.setup_opening(machine, agent) {
            return false;
        }
        if again {
            self.setup_again(machine.to_string(), agent, op, true, cx);
        } else {
            self.setup_run_for(machine.to_string(), agent, op, anyway, true, cx);
        }
        true
    }

    /// A sign-in for the window Install & sign in: its page opens in the browser here. False when one is open
    /// already, somewhere else.
    pub fn far_sign_in(&mut self, machine: &str, a: &sb_core::accounts::Account, cx: &mut Context<Self>) -> bool {
        let acp = a.agent.is_acp();
        if if acp { self.acp_signing(machine, a.agent) } else { self.sign_in_waiting(machine, &a.id) } {
            return false;
        }
        if acp {
            self.acp_sign_in(machine.to_string(), a.agent, true, cx);
        } else {
            self.start_sign_in_for(machine.to_string(), a, Some("device"), true, cx);
        }
        true
    }

    /// The question shows in Settings, and in the tab that tries again.
    pub fn setup_question(&mut self, ask: SetupAsk) {
        let key = setup_key(&ask.machine, ask.agent);
        self.setup_refused(key.clone(), ask.why.clone());
        self.setup_asked.insert(key, ask);
    }

    pub fn setup_checking(&self, machine: &str, agent: Agent) -> bool {
        self.agy_busy.contains(&format!("{}:check", setup_key(machine, agent)))
    }

    /// An agent's own sign-in, or its maker's installer, in a terminal tab. Only ever from a press. When it ends
    /// nothing is asked by itself: a look at the sign-in can bring up a question on that computer.
    pub fn acp_open(&mut self, machine: String, agent: Agent, run: talk::AgyRun, cx: &mut Context<Self>) {
        match run {
            talk::AgyRun::Install => self.setup_run(machine, agent, Op::Install, false, cx),
            talk::AgyRun::Update => self.setup_run(machine, agent, Op::Update, false, cx),
            talk::AgyRun::SignIn => self.acp_sign_in(machine, agent, false, cx),
        }
    }

    fn acp_sign_in(&mut self, machine: String, agent: Agent, far: bool, cx: &mut Context<Self>) {
        if self.setup_tab(&machine, agent) {
            return; // (one tab for it)
        }
        let key = setup_key(&machine, agent);
        let busy = format!("{key}:run");
        if !self.agy_busy.insert(busy.clone()) {
            return;
        }
        self.setup_said.remove(&key);
        cx.notify();
        let body = setup::login(&machine, agent);
        #[cfg(test)]
        self.test_setup.push(body.clone());
        self.call_prefs(
            cx,
            move |core| core.account_login(&body),
            move |st, res, cx| {
                st.agy_busy.remove(&busy);
                match res {
                    Ok(ticket) => cx.emit(AppEvent::OpenLogin {
                        ticket,
                        title: format!("Sign in, {}", agent.name()),
                        account: setup_account(agent),
                        attempt: 1,
                        far,
                    }),
                    Err(e) => {
                        st.setup_refused(key, e.to_string());
                        if !far {
                            st.toast(e.to_string(), None, true, cx);
                        }
                    }
                }
                cx.notify();
            },
        );
    }

    /// Check again: that computer looks at this agent now. Only ever from a press.
    pub fn setup_check(&mut self, machine: String, agent: Agent, cx: &mut Context<Self>) {
        let busy = format!("{}:check", setup_key(&machine, agent));
        if !self.agy_busy.insert(busy.clone()) {
            return;
        }
        cx.notify();
        let body = setup::look(&machine, agent);
        self.call_prefs(
            cx,
            move |page| page.account_op(&body),
            move |st, res, cx| {
                st.agy_busy.remove(&busy);
                if let Err(e) = res {
                    st.toast(e.to_string(), None, true, cx);
                }
                st.refresh(cx);
                cx.notify();
            },
        );
    }

    // ---------- v2: prefs, rename ----------

    /// Resume a chat by its id: the board's own action when it is on the board, else a resume job from here.
    pub fn resume_chat(&mut self, machine: &str, sid: &str, title: Option<String>, cx: &mut Context<Self>) {
        let key = format!("{machine}:{sid}");
        if self.snap.session(&key).is_some() || self.snap.replaced_row(&key).is_some() {
            return self.act(ActionId::Resume, &key, cx);
        }
        if bring_back(&self.busy, &self.jobs, &key) != BringBack::Send {
            return; // on its way already
        }
        let busy = format!("{key}:resume");
        self.busy.insert(busy.clone());
        cx.notify();
        let label = self.snap.label_of(machine).unwrap_or_else(|| machine.to_string());
        let (m, s) = (machine.to_string(), sid.to_string());
        self.call(
            cx,
            move |core| core.act(&m, "resume", &s, None),
            move |st, res, cx| {
                st.busy.remove(&busy);
                match res {
                    Ok(Some(jid)) => {
                        let name = title.as_deref().map(|t| names::resumed(&names::split(t).0));
                        st.start_job(&jid, JobKind::Resume, Some(key), &label, &label, title, name, cx)
                    }
                    Ok(None) => st.toast(format!("Resuming on {label}"), None, false, cx),
                    Err(e) => st.toast(e.to_string(), None, true, cx),
                }
                cx.notify();
            },
        );
    }

    /// Start fresh clicked in the chat's own terminal: the window shows the same confirm as the details first.
    pub fn ask_fresh_in_tab(&mut self, key: &str, cx: &mut Context<Self>) {
        cx.emit(AppEvent::AskFresh { key: key.to_string() });
    }

    /// Start fresh from the chat's own terminal, once confirmed: the same Start fresh as the board's, and the tab
    /// then follows the job into the new chat.
    pub fn fresh_in_tab(&mut self, key: &str, cx: &mut Context<Self>) {
        self.fresh_here.insert(key.to_string());
        self.act(ActionId::Fresh, key, cx);
    }

    /// v2, History: Start fresh from any chat, on the board or not (a handoff, then a new chat from it).
    pub fn fresh_chat(&mut self, machine: &str, sid: &str, title: Option<String>, cx: &mut Context<Self>) {
        let key = format!("{machine}:{sid}");
        if self.snap.session(&key).is_some() {
            return self.act(ActionId::Fresh, &key, cx);
        }
        let busy = format!("{key}:fresh");
        if !self.busy.insert(busy.clone()) {
            return;
        }
        cx.notify();
        let label = self.snap.label_of(machine).unwrap_or_else(|| machine.to_string());
        let (m, s) = (machine.to_string(), sid.to_string());
        let epoch = self.prefs_epoch;
        let page = self.page_core.clone();
        self.call(
            cx,
            move |_| page.act(&m, "fresh", &s, None),
            move |st, res, cx| {
                if epoch != st.prefs_epoch {
                    return;
                }
                st.busy.remove(&busy);
                match res {
                    Ok(Some(jid)) => {
                        let topic = title.as_deref().map(|t| names::split(t).0.to_string());
                        st.start_job(&jid, JobKind::Fresh, Some(key), &label, &label, title, topic, cx)
                    }
                    Ok(None) => st.toast(format!("Starting fresh on {label}"), None, false, cx),
                    Err(CoreError::Busy { message, busy }) => {
                        st.ask_busy("Start fresh", message, busy, BusyRetry::Act { id: ActionId::Fresh, key }, cx)
                    }
                    Err(e) => st.toast(e.to_string(), None, true, cx),
                }
                cx.notify();
            },
        );
    }

    /// Compacts a History thread into one fresh chat, after the user saw the cost (POST /api/compact, confirm).
    pub fn compact_thread(
        &mut self,
        machine: &str,
        sid: &str,
        title: Option<String>,
        label: String,
        cx: &mut Context<Self>,
    ) {
        let key = format!("{machine}:{sid}");
        let busy = format!("{key}:compact");
        if !self.busy.insert(busy.clone()) {
            return;
        }
        cx.notify();
        let (m, s) = (machine.to_string(), sid.to_string());
        self.call(
            cx,
            move |core| core.compact(&m, &s, true),
            move |st, res, cx| {
                st.busy.remove(&busy);
                match res {
                    Ok(r) => match r.job {
                        Some(jid) => {
                            let topic = title.as_deref().map(|t| names::split(t).0.to_string());
                            st.start_job(&jid, JobKind::Compact, Some(key), &label, &label, title, topic, cx)
                        }
                        None => st.toast("Couldn't start the summary. Wait a moment and try again.", None, true, cx),
                    },
                    Err(e) => st.toast(e.to_string(), None, true, cx),
                }
                cx.notify();
            },
        );
    }

    /// Fetches the New sheet's prefs; `done` hears them (or the copy from before, when the server cannot be reached).
    /// Reads the usage panel's numbers. The last ones stay on screen while it reads, so reopening never flashes empty.
    pub fn load_usage(&mut self, cx: &mut Context<Self>) {
        self.read_usage(true, cx);
    }

    fn read_usage(&mut self, check_age: bool, cx: &mut Context<Self>) {
        if self.usage_loading || self.usage_asking {
            return;
        }
        self.usage_loading = true;
        self.usage_loaded = Self::now();
        let seq = self.usage_seq;
        cx.notify();
        self.call_prefs(cx, |core| core.usage(), move |st, res, cx| st.usage_read(seq, check_age, res, cx));
    }

    fn usage_read(
        &mut self,
        seq: u64,
        check_age: bool,
        res: Result<sb_core::api::ApiUsage, CoreError>,
        cx: &mut Context<Self>,
    ) {
        if seq != self.usage_seq {
            return;
        }
        self.usage_loading = false;
        match res {
            Ok(u) => {
                let age = if self.usage.is_none() { 120.0 } else { 300.0 };
                let ask = check_age && sb_core::usage::wants_refresh(Some(&u), Self::now(), age);
                self.usage = Some(u);
                self.usage_error = None;
                if ask {
                    self.refresh_usage(cx);
                }
            }
            Err(e) => self.usage_error = Some(e.to_string()),
        }
        cx.notify();
    }

    /// Every account, as the chip, its panel, the Accounts window and the switcher show them.
    pub fn accounts(&self) -> Vec<sb_core::accounts::Account> {
        let src = sb_core::accounts::Sources {
            machines: &self.snap.machines,
            listed: self.accounts_list.as_ref(),
            plan: &self.snap.plan,
            default_usage: self.usage.as_ref().and_then(|u| u.account.as_ref()),
        };
        sb_core::accounts::build(&src, Self::now())
    }

    /// Every account for the top-right usage chip and its panel: Claude, Codex, Silk Compute, plus any enabled
    /// Antigravity, OpenCode and GitHub Copilot rows installed on the computers.
    pub fn usage_groups(&self) -> Vec<sb_core::accounts::UsageGroup> {
        let enabled = |agent: sb_core::accounts::Agent| {
            self.acp_chats(agent).unwrap_or_else(|| self.snap.machines.iter().any(|m| m.acp(agent).is_some()))
        };
        let src = sb_core::accounts::Sources {
            machines: &self.snap.machines,
            listed: self.accounts_list.as_ref(),
            plan: &self.snap.plan,
            default_usage: self.usage.as_ref().and_then(|u| u.account.as_ref()),
        };
        sb_core::accounts::usage_groups(&src, enabled, Self::now())
    }

    /// What a chat of the board runs on: whose icon it shows.
    pub fn runs(&self, s: &sb_core::Session) -> sb_core::accounts::Runs {
        let rows = self.snap.machine(&s.machine).map(|m| m.accounts.as_slice()).unwrap_or_default();
        sb_core::accounts::chat_runs(s.agent.as_deref(), s.account.as_deref(), rows)
    }

    /// The same for a chat a newer one replaced.
    pub fn replaced_runs(&self, r: &sb_core::Replaced) -> sb_core::accounts::Runs {
        let rows = self.snap.machine(&r.machine).map(|m| m.accounts.as_slice()).unwrap_or_default();
        sb_core::accounts::chat_runs(r.agent.as_deref(), r.account.as_deref(), rows)
    }

    /// The accounts with what each computer said itself about its default one: for Accounts and setup, which ask the
    /// computers when they open. Not for the top bar: it never asks, so it would go on saying what was true once.
    pub fn accounts_told(&self) -> Vec<sb_core::accounts::Account> {
        let mut all = self.accounts();
        let listed = |m: &str| self.accounts_list.as_ref()?.machines.iter().find(|l| l.machine == m)?.can;
        let said = |m: &sb_core::Machine| {
            let s = self.told_state(&m.name);
            let s = s.or_else(|| (listed(&m.name) == Some(true)).then_some(sb_core::accounts::State::Unknown))?;
            Some((m.name.clone(), m.label.clone(), s))
        };
        sb_core::accounts::fill_told(&mut all, self.snap.machines.iter().filter_map(said).collect());
        all
    }

    /// How a computer's default account is, as that computer said.
    pub fn told_state(&self, machine: &str) -> Option<sb_core::accounts::State> {
        match self.told.get(machine) {
            Some(Told::Is(s)) => Some(s.clone()),
            _ => None,
        }
    }

    /// Reads GET /api/accounts (what the server learned on its last poll; nothing is asked of the machines).
    pub fn load_accounts(&mut self, cx: &mut Context<Self>) {
        if self.accounts_loading {
            return;
        }
        self.accounts_loading = true;
        self.accounts_at = Self::now();
        cx.notify();
        self.call_prefs(
            cx,
            |core| core.accounts(),
            |st, res, cx| {
                st.accounts_loading = false;
                match res {
                    Ok(a) => {
                        st.accounts_list = Some(a);
                        st.settle_sign_ins();
                        st.accounts_err = None;
                    }
                    // An older server has no accounts: the machines' own rows (or the default alone) stand.
                    Err(sb_core::CoreError::Server { status: 404, .. }) => st.accounts_err = None,
                    Err(e) => {
                        log::info!("accounts: {e}");
                        st.accounts_err = Some(e.to_string());
                    }
                }
                // A change landed while this read was out, so what it changed may be missing here: read again.
                if std::mem::take(&mut st.accounts_again) {
                    st.load_accounts(cx);
                }
                cx.notify();
            },
        );
    }

    /// Reads the accounts now, after an account change: a read already under way is followed by one more, so the
    /// change shows without waiting for the next minute's read.
    pub fn reload_accounts(&mut self, cx: &mut Context<Self>) {
        if self.accounts_loading {
            self.accounts_again = true;
        } else {
            self.load_accounts(cx);
        }
    }

    pub fn checking_accounts(&self) -> bool {
        self.account_checks > 0
            || self.accounts_loading
            || self.detail_pending > 0
            || self.usage_asking
            || self.usage_loading
    }

    pub fn recheck_accounts(&mut self, selected: Option<String>, cx: &mut Context<Self>) {
        self.refresh_accounts(cx);
        if let Some(id) = selected {
            if id == sb_core::accounts::DEFAULT_ID {
                self.refresh(cx);
                if !self.usage_asking {
                    self.usage_seq += 1;
                    self.usage_loading = false;
                    self.reload_usage(cx);
                }
            } else {
                self.load_acct_usage(id, cx);
            }
        }
    }

    /// Asks every machine whether each account is signed in now (op status, refresh).
    pub fn refresh_accounts(&mut self, cx: &mut Context<Self>) {
        let machines: Vec<String> =
            self.snap.machines.iter().filter(|m| !m.is_offline()).map(|m| m.name.clone()).collect();
        if machines.is_empty() {
            self.reload_accounts(cx);
        }
        for m in machines {
            self.ask_accounts(m, cx);
        }
    }

    /// Asks one computer for its accounts, whether or not it shows as offline.
    pub fn ask_accounts(&mut self, m: String, cx: &mut Context<Self>) {
        let body = serde_json::json!({"op": "status", "machine": m, "refresh": true});
        self.told
            .entry(m.clone())
            .and_modify(|t| {
                if *t == Told::Unsure {
                    *t = Told::Asking
                }
            })
            .or_insert(Told::Asking);
        self.account_checks += 1;
        cx.notify();
        self.call_prefs(
            cx,
            move |page| page.account_op(&body),
            move |st, res, cx| {
                st.account_checks -= 1;
                st.heard_accounts(&m, res.as_ref().ok());
                st.reload_accounts(cx);
                cx.notify();
            },
        );
    }

    /// A computer answered op status with its accounts, or didn't. What it said before stays when it doesn't know now.
    pub fn heard_accounts(&mut self, machine: &str, said: Option<&sb_core::accounts::ApiAccountReply>) {
        use sb_core::accounts::State;
        let row = said.and_then(|r| r.accounts.iter().find(|a| a.default == Some(true)));
        match row.map(sb_core::accounts::state_of) {
            Some(s) if s != State::Unknown => {
                self.told.insert(machine.to_string(), Told::Is(s));
                self.settle_sign_ins();
            }
            _ if matches!(self.told.get(machine), Some(Told::Is(_))) => {}
            _ => {
                self.told.insert(machine.to_string(), Told::Unsure);
            }
        }
    }

    /// Ties `folder` to the account on `machine`.
    pub fn tie_folder(&mut self, a: &sb_core::accounts::Account, machine: &str, folder: &str, cx: &mut Context<Self>) {
        let op = self.with_ties(a).tie_op(machine, folder);
        self.set_ties(&a.id, vec![op], cx);
    }

    /// Unties `folder` on each computer that has it.
    pub fn untie_folder(&mut self, a: &sb_core::accounts::Account, folder: &str, cx: &mut Context<Self>) {
        let ops = self.with_ties(a).untie_ops(folder);
        self.set_ties(&a.id, ops, cx);
    }

    /// The account with its tied folders as last asked for, where a change is on its way or not listed yet.
    fn with_ties(&mut self, a: &sb_core::accounts::Account) -> sb_core::accounts::Account {
        let mut a = a.clone();
        let sorted = |v: &[String]| {
            let mut v = v.to_vec();
            v.sort();
            v
        };
        for m in &mut a.machines {
            let k = (m.machine.clone(), a.id.clone());
            let Some(s) = self.ties.get(&k) else { continue };
            let shown = sorted(&s.list.want) == sorted(&m.folders);
            if s.saved.is_some_and(|at| shown || Self::now() - at > TIES_SHOW) {
                self.ties.remove(&k);
            } else {
                m.folders = s.list.want.clone();
            }
        }
        a
    }

    /// Sends each computer its own tied folders (op set): a folder is a path on one computer, so one computer's
    /// list never goes to another.
    fn set_ties(&mut self, account: &str, ops: Vec<(String, Vec<String>)>, cx: &mut Context<Self>) {
        for (m, folders) in ops {
            let k = (m, account.to_string());
            match self.ties.get_mut(&k).filter(|s| s.saved.is_none()) {
                Some(s) => s.list.want = folders,
                None => {
                    self.ties.insert(k.clone(), TieSave { list: ListSave::new(folders.clone()), saved: None });
                    self.send_ties(k, folders, cx);
                }
            }
        }
    }

    fn send_ties(&mut self, k: (String, String), folders: Vec<String>, cx: &mut Context<Self>) {
        let body = serde_json::json!({"op": "set", "machine": k.0, "account": k.1, "folders": folders});
        let me = cx.entity().downgrade();
        let epoch = self.prefs_epoch;
        self.account_op(body, cx, move |res, cx| {
            let _ = me.update(cx, |s, cx| {
                if s.prefs_epoch == epoch {
                    s.ties_answered(k, res.is_ok(), cx);
                }
            });
        });
    }

    /// The server's answer to a change of tied folders. After a failure (`acct_err` says why) the list is the
    /// server's again, and what waited behind it is not sent.
    fn ties_answered(&mut self, k: (String, String), ok: bool, cx: &mut Context<Self>) {
        let Some(s) = self.ties.get_mut(&k) else { return };
        if !ok {
            self.ties.remove(&k);
        } else if let Some(folders) = s.list.next() {
            self.send_ties(k, folders, cx);
        } else {
            s.saved = Some(Self::now());
        }
    }

    /// POST /api/accounts with `body`; `done` hears the answer.
    pub fn account_op(
        &mut self,
        body: serde_json::Value,
        cx: &mut Context<Self>,
        done: impl FnOnce(Result<sb_core::accounts::ApiAccountReply, CoreError>, &mut App) + 'static,
    ) {
        self.acct_busy += 1;
        self.acct_err = None;
        cx.notify();
        let work = self.work_notice("Account change", body["machine"].as_str().unwrap_or("Accounts").to_owned(), cx);
        let epoch = self.prefs_epoch;
        let page = self.page_core.clone();
        self.call(
            cx,
            move |_| page.account_op(&body),
            move |st, res, cx| {
                st.settle_work(&work, matches!(talk::outcome(&res), Outcome::Unsure), cx);
                if st.prefs_epoch == epoch {
                    st.acct_busy = st.acct_busy.saturating_sub(1);
                    if let Err(e) = &res {
                        st.acct_err = Some(e.to_string());
                    }
                    st.reload_accounts(cx);
                    cx.notify();
                }
                // Deferred, and run outside any AppState update: `done` updates the Accounts window, which reads
                // and updates AppState itself (selecting a row loads its usage). Running it inside `me.update` made
                // that a nested update, which panics ("already being updated") when an account is added.
                cx.defer(move |cx| done(res, cx));
            },
        );
    }

    /// One account's usage, for its details (the default account's is `usage`).
    pub fn load_acct_usage(&mut self, id: String, cx: &mut Context<Self>) {
        self.detail_read += 1;
        let read = self.detail_read;
        self.detail_pending = 0;
        if id == sb_core::accounts::DEFAULT_ID {
            return self.reload_usage(cx);
        }
        self.detail_pending = 2;
        cx.notify();
        self.call_prefs(
            cx,
            {
                let id = id.clone();
                move |core| core.account_usage(&id)
            },
            {
                let id = id.clone();
                move |st, res, cx| {
                    if st.detail_read != read {
                        return;
                    }
                    st.detail_pending -= 1;
                    cx.notify();
                    if let Ok(u) = res {
                        st.acct_usage.insert(id, u);
                    }
                }
            },
        );
        self.call_prefs(
            cx,
            {
                let id = id.clone();
                move |core| core.account_budget(&id)
            },
            move |st, res, cx| {
                if st.detail_read != read {
                    return;
                }
                st.detail_pending -= 1;
                cx.notify();
                if let Ok(b) = res {
                    st.acct_budget.insert(id, b);
                }
            },
        );
    }

    /// Sign in (or Add account's last step): the agent's own login opens in a terminal tab of the board window, and
    /// the account is checked every few seconds until it says it's signed in. Five minutes without that is a
    /// failure, with Try again.
    pub fn start_sign_in(
        &mut self,
        machine: String,
        a: &sb_core::accounts::Account,
        method: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        self.start_sign_in_for(machine, a, method, false, cx)
    }

    fn start_sign_in_for(
        &mut self,
        machine: String,
        a: &sb_core::accounts::Account,
        method: Option<&'static str>,
        far: bool,
        cx: &mut Context<Self>,
    ) {
        let (account, name, agent) = (a.id.clone(), a.name.clone(), a.agent);
        // One try at a time for an account on a computer: a second click while it waits would open a second tab and
        // poll. The same account on another computer is a sign-in of its own.
        if self.sign_in_waiting(&machine, &account) {
            return;
        }
        self.sign_ins.retain(|s| s.machine != machine || s.account != account);
        self.sign_in_tries += 1;
        let attempt = self.sign_in_tries;
        self.sign_ins.push(SignIn {
            account: account.clone(),
            machine: machine.clone(),
            name: name.clone(),
            agent,
            method,
            state: SignInState::Waiting,
            attempt,
            over: false,
        });
        cx.notify();
        let mut body = serde_json::json!({"op": "login", "machine": machine, "account": account});
        if let Some(m) = method {
            body["method"] = m.into();
        }
        #[cfg(test)]
        self.test_setup.push(body.clone());
        #[cfg(test)]
        let ticket = self.test_ticket;
        let title = format!("Sign in, {name}");
        self.call_prefs(
            cx,
            move |core| {
                #[cfg(test)]
                if let Some(t) = ticket {
                    return Ok(t(&body));
                }
                core.account_login(&body)
            },
            move |st, res, cx| {
                match res {
                    Ok(ticket) => {
                        cx.emit(AppEvent::OpenLogin { ticket, title, account: account.clone(), attempt, far });
                        st.poll_sign_in(attempt, Self::now(), cx);
                    }
                    Err(e) => {
                        if let Some(si) = st.sign_in_try(attempt) {
                            si.state = SignInState::Failed(e.to_string());
                        }
                    }
                }
                cx.notify();
            },
        );
    }

    /// A sign-in is open on this computer, for any account.
    pub fn sign_in_open(&self, machine: &str) -> bool {
        self.sign_ins.iter().any(|s| s.machine == machine && s.state == SignInState::Waiting && !s.over)
    }

    /// The last try at signing this account in on this computer.
    pub fn sign_in_of(&self, machine: &str, account: &str) -> Option<&SignIn> {
        self.sign_ins.iter().find(|s| s.machine == machine && s.account == account)
    }

    fn sign_in_try(&mut self, attempt: u64) -> Option<&mut SignIn> {
        self.sign_ins.iter_mut().find(|s| s.attempt == attempt)
    }

    /// A sign-in for this account is waiting for its login to finish on this computer.
    pub fn sign_in_waiting(&self, machine: &str, account: &str) -> bool {
        self.sign_in_of(machine, account).is_some_and(|s| s.state == SignInState::Waiting && !s.over)
    }

    /// Asks the sign-in's machine again (op status, refresh) every 5 seconds while that try waits.
    fn poll_sign_in(&mut self, attempt: u64, began: f64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let go = this
                    .update(cx, |st, cx| {
                        let Some(si) = st.sign_in_try(attempt).cloned() else { return false };
                        if si.state != SignInState::Waiting {
                            return false;
                        }
                        if Self::now() - began > sign_in_time(si.method) {
                            st.sign_in_failed(attempt, cx);
                            return false;
                        }
                        st.check_sign_in(si.machine, si.account, attempt, false, cx);
                        true
                    })
                    .unwrap_or(false);
                if !go {
                    break;
                }
            }
        })
        .detach();
    }

    /// One look at whether the sign-in's account is signed in now. Only try `attempt` hears the answer (0: none,
    /// the account is only read again). `last`: that try's login has ended, so no is a failure.
    fn check_sign_in(&mut self, machine: String, account: String, attempt: u64, last: bool, cx: &mut Context<Self>) {
        let body = serde_json::json!({"op": "status", "machine": machine, "refresh": true});
        let asked = machine;
        self.call_prefs(
            cx,
            move |page| page.account_op(&body),
            move |st, res, cx| {
                st.heard_accounts(&asked, res.as_ref().ok());
                let signed = res
                    .as_ref()
                    .ok()
                    .and_then(|r| r.accounts.iter().find(|a| a.id == account))
                    .is_some_and(|a| a.signed_in == Some(true) && a.method.as_deref() != Some("none"));
                if let Some(si) = st.sign_in_try(attempt).filter(|s| s.state == SignInState::Waiting) {
                    if signed {
                        si.state = SignInState::Done;
                    } else if last {
                        st.sign_in_failed(attempt, cx);
                    }
                }
                st.reload_accounts(cx);
                cx.notify();
            },
        );
    }

    /// A sign-in that failed, on an account that is signed in there now: its reason is old news and never comes back.
    pub(crate) fn settle_sign_ins(&mut self) {
        let failed = |s: &SignIn| matches!(s.state, SignInState::Failed(_));
        if !self.sign_ins.iter().any(failed) {
            return;
        }
        let all = self.accounts_told();
        for s in self.sign_ins.iter_mut().filter(|s| failed(s)) {
            let on = all.iter().filter(|a| a.id == s.account).flat_map(|a| &a.machines);
            if on.filter(|m| m.machine == s.machine).any(|m| m.state == sb_core::accounts::State::SignedIn) {
                s.state = SignInState::Done;
            }
        }
    }

    fn sign_in_failed(&mut self, attempt: u64, cx: &mut Context<Self>) {
        if let Some(si) = self.sign_in_try(attempt) {
            si.state = SignInState::Failed(UNFINISHED.into());
            cx.notify();
        }
    }

    /// A sign-in or sign-out tab ended: the account is read again now. Only the try that opened the tab can fail
    /// by it; a tab from an earlier try (or a sign-out, attempt 0) leaves a newer one waiting.
    pub fn login_closed(&mut self, machine: &str, account: &str, attempt: u64, cx: &mut Context<Self>) {
        if let Some(agent) = setup_agent(account) {
            self.setup_tabs.remove(&setup_key(machine, agent));
            if !agent.is_acp() {
                self.check_sign_in(machine.to_string(), String::new(), 0, false, cx); // (its accounts can work now)
            }
            return self.refresh(cx); // (never a status call for the others: see `acp_open`)
        }
        if let Some(si) = self.sign_in_try(attempt) {
            si.over = true;
        }
        self.check_sign_in(machine.to_string(), account.to_string(), attempt, true, cx);
    }

    /// Try again on a sign-in or sign-out tab whose link dropped: the same thing from the start, in a new tab.
    /// `attempt` is that tab's (0: a sign-out). False when another try for it is already waiting.
    pub fn login_again(&mut self, machine: String, account: &str, attempt: u64, cx: &mut Context<Self>) -> bool {
        use sb_core::accounts::Account;
        if let Some(agent) = setup_agent(account) {
            if self.setup_opening(&machine, agent) || self.setup_tab(&machine, agent) {
                return false;
            }
            match setup_op(attempt) {
                Some(op) => self.setup_again(machine, agent, op, false, cx),
                None => self.acp_open(machine, agent, talk::AgyRun::SignIn, cx),
            }
            return true;
        }
        let si = self.sign_in_of(&machine, account).cloned();
        let a = self.accounts().into_iter().find(|a| a.id == account).unwrap_or_else(|| {
            let mut a: Account = crate::accounts::blank(account);
            if let Some(si) = &si {
                (a.name, a.agent) = (si.name.clone(), si.agent);
            }
            a
        });
        if attempt == 0 {
            self.sign_out(machine, &a, cx);
            return true;
        }
        if self.sign_in_waiting(&machine, account) {
            return false;
        }
        let method = si.and_then(|s| s.method).or((a.agent == Agent::Codex).then_some("chatgpt"));
        self.start_sign_in(machine, &a, method, cx);
        true
    }

    /// Why the last sign-in (or, with `attempt` 0, sign-out) of this account wouldn't start, if it wouldn't.
    pub fn login_refused(&self, machine: &str, account: &str, attempt: u64) -> Option<Refused> {
        if let Some(agent) = setup_agent(account) {
            return self.setup_said.get(&setup_key(machine, agent)).cloned();
        }
        let why = if attempt == 0 { self.acct_err.clone() } else { self.sign_in_error(machine, account) };
        why.map(|why| Refused { why, again: true })
    }

    /// Why the last sign-in of this account on this computer came to nothing.
    pub fn sign_in_error(&self, machine: &str, account: &str) -> Option<String> {
        match self.sign_in_of(machine, account).map(|s| &s.state) {
            Some(SignInState::Failed(why)) => Some(why.clone()),
            _ => None,
        }
    }

    /// Whether the sign-in whose program just ended took. None: nobody knows yet, or it wasn't a sign-in.
    pub fn sign_in_took(&self, machine: &str, account: &str, attempt: u64) -> Option<bool> {
        if account == talk::ANTIGRAVITY {
            let a = self.snap.machine(machine)?.antigravity.as_ref()?;
            // (the list may be older than the sign-in, so its "signed out" says nothing)
            return (a.signed_in == Some(true)).then_some(true);
        }
        match self.sign_ins.iter().find(|s| s.attempt == attempt)?.state {
            SignInState::Waiting => None,
            SignInState::Done => Some(true),
            SignInState::Failed(_) => Some(false),
        }
    }

    /// Sign out: the agent's own logout runs in a terminal tab; the account is read again when it ends.
    pub fn sign_out(&mut self, machine: String, a: &sb_core::accounts::Account, cx: &mut Context<Self>) {
        let body = serde_json::json!({"op": "logout", "machine": machine, "account": a.id});
        let (title, account) = (format!("Sign out, {}", a.name), a.id.clone());
        self.acct_err = None;
        self.call(
            cx,
            move |core| core.account_login(&body),
            move |st, res, cx| {
                match res {
                    Ok(ticket) => cx.emit(AppEvent::OpenLogin { ticket, title, account, attempt: 0, far: false }),
                    Err(e) => st.acct_err = Some(e.to_string()),
                }
                cx.notify();
            },
        );
    }

    /// Refresh on the usage panel: asks one machine's Claude Code for the account's usage now and shows the answer.
    /// One at a time; the server answers with a report under a minute old as it is, so clicking again costs nothing.
    pub fn refresh_usage(&mut self, cx: &mut Context<Self>) {
        if self.usage_asking {
            return;
        }
        // Invalidate any panel read, even if it finishes after the refresh.
        self.usage_seq += 1;
        let seq = self.usage_seq;
        self.usage_loading = false;
        // An older server has no such route: read what it has again instead.
        if self.usage.as_ref().is_some_and(|u| u.account_support.is_none()) {
            return self.reload_usage(cx);
        }
        self.usage_asking = true;
        self.usage_loaded = Self::now();
        cx.notify();
        self.call_prefs(
            cx,
            |core| core.usage_refresh(),
            move |st, res, cx| {
                if seq != st.usage_seq {
                    return;
                }
                st.usage_asking = false;
                st.refresh_accounts(cx);
                st.refresh(cx);
                match res {
                    Ok(u) => {
                        st.usage = Some(u);
                        st.usage_error = None;
                    }
                    Err(e) => {
                        log::info!("usage refresh: {e}");
                        st.usage_error = Some(e.to_string());
                    }
                }
                cx.notify();
            },
        );
    }

    /// Reads /api/usage again without asking any machine.
    fn reload_usage(&mut self, cx: &mut Context<Self>) {
        self.read_usage(false, cx);
    }

    /// The model menu: Default, what the server says the machines take, and older versions; or the built-in list.
    pub fn model_menu(&self) -> Vec<sb_core::actions::ModelChoice> {
        sb_core::actions::model_menu(self.models.as_ref())
    }

    // A page keeps its own routes. The epoch also discards late replies after switching away and back.
    pub(crate) fn call_prefs<R: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Core) -> Result<R, CoreError> + Send + 'static,
        done: impl FnOnce(&mut AppState, Result<R, CoreError>, &mut Context<AppState>) + 'static,
    ) {
        let epoch = self.prefs_epoch;
        let page = self.page_core.clone();
        self.call(
            cx,
            move |_| work(&page),
            move |st, res, cx| {
                if st.prefs_epoch == epoch {
                    done(st, res, cx);
                }
            },
        );
    }

    pub fn load_prefs(
        &mut self,
        done: impl FnOnce(&mut AppState, &mut Context<AppState>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let edits = self.look_edits;
        self.call_prefs(
            cx,
            |core| core.prefs().map(|p| (p, core.models())),
            move |st, res, cx| {
                match res {
                    Ok((p, models)) => {
                        if models.is_some() {
                            st.models = models;
                        }
                        st.prefs_at = Self::now();
                        match look_step(edits, st.look_edits, st.look_sent) {
                            LookStep::Take => {
                                if p.appearance.as_ref().is_some_and(|a| st.take_appearance(a)) {
                                    cx.emit(AppEvent::Appearance);
                                    cx.refresh_windows();
                                }
                            }
                            // The server is reachable again: it gets the look chosen while it was not.
                            LookStep::Send => st.sync_appearance(cx),
                            LookStep::Keep => {}
                        }
                        st.prefs = Some(p);
                        st.prefs_failed = false;
                    }
                    Err(e) => {
                        st.prefs_failed = st.prefs.is_none();
                        log::info!("prefs: {e}");
                    }
                }
                done(st, cx);
                cx.notify();
            },
        );
    }

    // A freshly installed first home has only defaults. Treat the existing
    // desktop choices as offline edits until the normal sync acknowledges them.
    pub(crate) fn first_home_appearance(&mut self) {
        self.look_edits += 1;
    }

    /// The look as /api/prefs carries it, from the local settings. The terminal's text size is not part of it:
    /// each computer keeps its own (screens differ), and the server keeps whatever size it had for older apps.
    pub fn appearance_body(&self) -> serde_json::Value {
        let st = &self.settings;
        serde_json::json!({"appearance": {
            "theme": st.theme.clone().unwrap_or_else(|| "system".into()),
            "term": {
                "scheme": sb_core::term::scheme::normalize(st.term_colors.as_deref()),
                "cursor": st.term_cursor.clone().unwrap_or_else(|| "block".into()),
                "blink": st.term_blink.unwrap_or(true),
            },
        }})
    }

    /// Sends the look to the server, so every device agrees (the local settings stay as the offline cache).
    pub fn sync_appearance(&mut self, cx: &mut Context<Self>) {
        let body = self.appearance_body();
        self.look_edits += 1;
        let n = self.look_edits;
        self.call_prefs(
            cx,
            move |core| core.set_prefs(&body),
            move |st, res, _| match res {
                Ok(_) => st.look_sent = st.look_sent.max(n),
                // Kept here and sent again at the next read of the server's (load_prefs).
                Err(e) => log::info!("appearance not synced yet: {e}"),
            },
        );
    }

    /// Takes the server's look when it differs from the cache. True when anything changed.
    pub fn take_appearance(&mut self, a: &sb_core::term::scheme::Appearance) -> bool {
        let before = (
            self.settings.theme.clone(),
            self.settings.term_colors.clone(),
            self.settings.term_cursor.clone(),
            self.settings.term_blink,
        );
        // A shots run picks its theme with SB_THEME; the server's never overrides it there.
        if let Some(th) = a.theme.as_deref().filter(|_| std::env::var_os("SB_THEME").is_none()) {
            self.settings.theme = match th {
                "light" | "dark" => Some(th.to_string()),
                _ => None,
            };
        }
        if let Some(t) = &a.term {
            // Not t.size: the text size is this computer's own.
            self.settings.term_colors = Some(sb_core::term::scheme::normalize(Some(&t.scheme)));
            self.settings.term_cursor = Some(t.cursor.clone());
            self.settings.term_blink = Some(t.blink);
        }
        let after = (
            self.settings.theme.clone(),
            self.settings.term_colors.clone(),
            self.settings.term_cursor.clone(),
            self.settings.term_blink,
        );
        if before != after {
            self.save_settings_quietly();
            true
        } else {
            false
        }
    }

    /// Saves a change to the prefs (the Chrome machine, the presets), then loads them again.
    pub fn save_prefs(&mut self, body: serde_json::Value, ok: Option<String>, cx: &mut Context<Self>) {
        self.call_prefs(
            cx,
            move |core| core.set_prefs(&body),
            move |st, res, cx| {
                match res {
                    Ok(()) => {
                        if let Some(t) = ok {
                            st.toast(t, None, false, cx);
                        }
                        st.load_prefs(|_, _| {}, cx);
                        st.refresh_in(Duration::from_millis(200), cx);
                    }
                    Err(e) => st.toast(e.to_string(), None, true, cx),
                }
                cx.notify();
            },
        );
    }

    /// Show all chats, as the server last said (or as it was just set here): None until the prefs are read, and
    /// from a server that does not hide the chats Claude started.
    pub fn show_all_chats(&self) -> Option<bool> {
        self.prefs.as_ref().and_then(|p| p.show_all_chats)
    }

    /// Show all chats on or off (the board's check box, and its row in Settings). The box changes at once; the
    /// server saves it for every device, and the board is read again with or without the chats Claude started.
    /// A save that fails puts the box back.
    pub fn set_show_all_chats(&mut self, on: bool, ok: Option<String>, cx: &mut Context<Self>) {
        let was = self.show_all_chats();
        let body = show_all_step(&mut self.prefs, on);
        cx.notify();
        self.call_prefs(
            cx,
            move |core| core.set_prefs(&body),
            move |st, res, cx| {
                match res {
                    Ok(()) => {
                        if let Some(t) = ok {
                            st.toast(t, None, false, cx);
                        }
                        st.load_prefs(|_, _| {}, cx);
                        st.refresh_in(Duration::from_millis(200), cx);
                    }
                    Err(e) => {
                        if let (Some(p), Some(was)) = (st.prefs.as_mut(), was) {
                            p.show_all_chats = Some(was);
                        }
                        st.toast(e.to_string(), None, true, cx);
                    }
                }
                cx.notify();
            },
        );
    }

    /// This agent's chats (Agent::ACP), on or off for every computer. None: the prefs aren't read yet, or
    /// the server has no such setting.
    pub fn acp_chats(&self, agent: Agent) -> Option<bool> {
        let p = self.prefs.as_ref()?;
        match agent {
            Agent::Antigravity => p.antigravity,
            Agent::OpenCode => p.opencode,
            Agent::Copilot => p.copilot,
            _ => None,
        }
    }

    /// Turns them on or off. The switch moves at once; a save that fails puts it back and says why.
    pub fn set_acp_chats(&mut self, agent: Agent, on: bool, cx: &mut Context<Self>) {
        let busy = format!("chats:{}:save", agent.key());
        if self.acp_chats(agent).is_none() || !self.agy_busy.insert(busy.clone()) {
            return;
        }
        self.acp_chats_err = None;
        let was = self.acp_chats(agent);
        let put = move |st: &mut Self, v| {
            if let Some(p) = st.prefs.as_mut() {
                match agent {
                    Agent::OpenCode => p.opencode = v,
                    Agent::Copilot => p.copilot = v,
                    _ => p.antigravity = v,
                }
            }
        };
        put(self, Some(on));
        cx.notify();
        self.call_prefs(
            cx,
            move |core| core.set_prefs(&serde_json::json!({ agent.key(): on })),
            move |st, res, cx| {
                st.agy_busy.remove(&busy);
                match res {
                    Ok(()) => {
                        st.load_prefs(|_, _| {}, cx);
                        st.refresh_in(Duration::from_millis(200), cx);
                    }
                    Err(e) => {
                        put(st, was);
                        st.acp_chats_err = Some((agent, e.to_string()));
                    }
                }
                cx.notify();
            },
        );
    }

    /// This agent's chats listed, how many of them are in the middle of an answer, how many wait for
    /// yours, and whether messages wait in any of them.
    pub fn acp_chat_count(&self, agent: Agent) -> (usize, usize, usize, bool) {
        use sb_core::model::Activity::{Held, Needs, Quiet};
        let all = self.snap.machines.iter().flat_map(|m| &m.sessions).filter(|s| s.acp() == Some(agent));
        all.fold((0, 0, 0, false), |(n, at, asks, waits), s| {
            let waits = waits || s.queued > 0;
            match s.activity {
                Quiet | Held => (n + 1, at, asks, waits),
                Needs => (n + 1, at, asks + 1, waits),
                _ => (n + 1, at + 1, asks, waits),
            }
        })
    }

    /// One chat's own Chrome machine (None clears it). Only that chat: there is no Chrome machine for all.
    pub fn set_chat_chrome(
        &mut self,
        machine: String,
        sid: String,
        chrome: Option<String>,
        ok: String,
        cx: &mut Context<Self>,
    ) {
        self.call(
            cx,
            move |core| core.set_chrome(&machine, &sid, chrome.as_deref()),
            move |st, res, cx| {
                match res {
                    Ok(()) => {
                        st.toast(ok, None, false, cx);
                        st.refresh_in(Duration::from_millis(200), cx);
                    }
                    Err(e) => st.toast(e.to_string(), None, true, cx),
                }
                cx.notify();
            },
        );
    }

    /// Renames a chat everywhere (and in a stopped chat's transcript); `done` hears whether it worked.
    /// An empty name clears it: the chat goes back to its automatic name. A new name shows at once everywhere.
    pub fn rename(
        &mut self,
        machine: String,
        sid: String,
        name: String,
        done: impl FnOnce(bool, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        if !name.is_empty() && self.snap.retitle(&format!("{machine}:{sid}"), &name) {
            self.edits += 1;
            cx.notify();
        }
        let (key, shown) = (format!("{machine}:{sid}"), name.clone());
        let body = serde_json::json!({"verb":"rename","machine":machine,"sid":sid,"name":name});
        let work = self.work_id("Rename", &body, talk::new_id());
        self.remember_work("Rename", format!("{machine} · {shown}"), body.clone(), &work);
        let sent = work.clone();
        let receipt = self.track_settings();
        let home = self.chat_home();
        cx.notify();
        let page = self.page_core.clone();
        self.call(
            cx,
            move |_| {
                let core = &page;
                crate::save::before_send(receipt)?;
                core.desktop_action(&body, &sent)
            },
            move |st, res, cx| {
                st.settle_work(&work, matches!(talk::outcome(&res), Outcome::Unsure), cx);
                if home != st.chat_home() {
                    cx.defer(move |cx| done(false, cx));
                    return;
                }
                match res {
                    Ok(note) => {
                        if let Some(note) = note {
                            st.toast(note, None, true, cx);
                        }
                        // Shown again, over a refresh that came back meanwhile with the old name.
                        if !shown.is_empty() {
                            st.snap.retitle(&key, &shown);
                        }
                        st.edits += 1;
                        st.refresh_in(Duration::from_millis(600), cx);
                        cx.defer(move |cx| done(true, cx))
                    }
                    Err(e) => {
                        st.toast(e.to_string(), None, true, cx);
                        st.refresh_in(Duration::from_millis(200), cx); // the name shown goes back to what it is
                        cx.defer(move |cx| done(false, cx))
                    }
                }
                cx.notify();
            },
        );
    }

    /// Star or unstar a chat. Shown at once (its tab moves to the starred group), then the server is told; a
    /// failure puts it back.
    pub fn star(&mut self, key: &str, on: bool, cx: &mut Context<Self>) {
        let Some(s) = self.snap.session(key) else { return };
        let (machine, sid, before) = (s.machine.clone(), s.sid.clone(), s.star);
        let first = self.star_pending.insert(key.to_string(), on).is_none();
        self.star_want.insert(key.to_string(), (on, Self::now()));
        self.apply_stars(Self::now());
        cx.notify();
        if first {
            self.write_star(key.to_string(), (machine, sid), on, before, cx);
        }
    }

    fn write_star(&mut self, key: String, target: (String, String), on: bool, before: bool, cx: &mut Context<Self>) {
        let (machine, sid) = target.clone();
        self.call_prefs(
            cx,
            move |core| core.star(&machine, &sid, on),
            move |st, res, cx| {
                let Some(want) = st.star_pending.get(&key).copied() else { return };
                if want != on {
                    st.write_star(key, target, want, res.unwrap_or(before), cx);
                    return;
                }
                st.star_pending.remove(&key);
                let stored = res.unwrap_or_else(|e| {
                    st.toast(e.to_string(), None, true, cx);
                    before
                });
                st.star_want.insert(key, (stored, Self::now()));
                st.apply_stars(Self::now());
                st.refresh_in(Duration::from_millis(400), cx);
                cx.notify();
            },
        );
    }

    /// A tab group change: shown at once, then sent; the server's answer replaces it, and a failure goes back to
    /// what the last refresh said, with a notice. A change to a group made here that the server has not named yet
    /// waits for that answer. Returns the stand-in id a create gets until the server names the group.
    /// Changes the usage budget (Settings > Budget). The answer stands in the snapshot at once, before the next poll.
    pub fn budget_op(&mut self, body: serde_json::Value, cx: &mut Context<Self>) {
        self.budget_busy = true;
        cx.notify();
        self.call(
            cx,
            move |core| core.budget_op(&body),
            |st, res, cx| {
                st.budget_busy = false;
                match res {
                    Ok(b) => {
                        st.snap.budget = Some(b);
                        st.edits += 1;
                    }
                    Err(e) => st.toast(
                        "Couldn't save the budget change.",
                        Some(format!("{e} Check the current budget before trying again.")),
                        true,
                        cx,
                    ),
                }
                cx.notify();
            },
        );
    }

    /// Notes which chats stand at a limit, so that a button that has just come up takes no press.
    pub fn settle_limits(&mut self) {
        let of = |s: &sb_core::Session| format!("{} {}", s.key, self.snap.later_of(s).map_or("", |i| i.id.as_str()));
        let mut now: Vec<String> = self.snap.sessions().into_iter().filter(|s| s.at_limit.is_some()).map(of).collect();
        now.sort();
        self.limit_quiet.see(now);
    }

    /// Changes what waits to start (sb_core::later). One press at a time for each item.
    pub fn later_op(&mut self, body: serde_json::Value, cx: &mut Context<Self>) {
        let word = |k: &str| body[k].as_str().unwrap_or_default().to_string();
        let new = word("op") == "continue";
        let busy = later_busy(&if new { format!("{}:{}", word("machine"), word("sid")) } else { word("id") });
        if !self.busy.insert(busy.clone()) {
            return;
        }
        #[cfg(test)]
        self.later_sent.push(body.clone());
        let id = word("id");
        let receipt = if word("op") == "retry" {
            let attempt = self.snap.later.iter().find(|item| item.id == id).and_then(|item| item.over);
            let Some(token) = self.retry_id(&busy, serde_json::json!([body, attempt])) else {
                self.busy.remove(&busy);
                self.toast("The previous retry may have arrived. Check the task first.", None, true, cx);
                self.refresh(cx);
                cx.notify();
                return;
            };
            Some(token)
        } else {
            None
        };
        let token = receipt.clone();
        self.later_took.remove(&id);
        cx.notify();
        self.call_prefs(
            cx,
            move |core| match token {
                Some(token) => core.later_receipt(&body, &token),
                None => core.later_op(&body),
            },
            move |st, res, cx| {
                st.busy.remove(&busy);
                if let Some(token) = receipt
                    && !matches!(talk::outcome(&res), talk::Outcome::Unsure)
                {
                    st.finish_retry(&busy, &token);
                }
                match res {
                    Ok(items) => {
                        st.snap.later = items;
                        st.later_took.insert(id);
                        st.settle_limits();
                        st.edits += 1;
                    }
                    Err(e) => st.toast(
                        "Couldn't update the scheduled task.",
                        Some(format!("{e} Check the task and try again.")),
                        true,
                        cx,
                    ),
                }
                st.refresh(cx);
                cx.notify();
            },
        );
    }

    /// Creates, updates, pauses, runs, or deletes a schedule (server/schedules.py, #165).
    pub fn schedules_op(&mut self, body: serde_json::Value, cx: &mut Context<Self>) {
        self.submit_schedule(body, None, cx);
    }

    pub(crate) fn submit_schedule(
        &mut self,
        body: serde_json::Value,
        draft: Option<serde_json::Value>,
        cx: &mut Context<Self>,
    ) {
        let key = body["id"].as_str().unwrap_or("new").to_string();
        let busy = format!("schedule:{key}");
        if !self.busy.insert(busy.clone()) {
            return;
        }
        self.schedules_took.remove(&key);
        let home = self.chat_home();
        let now = Self::now();
        let mut retry = false;
        let id = if draft.is_none() {
            self.retry_id(&busy, body.clone())
        } else if let Some(old) = self.settings.schedule_receipts.get_mut(&home).and_then(|rows| rows.get_mut(&key)) {
            if old.body == body && old.current(now) {
                retry = true;
                Some(old.id.clone())
            } else if old.warned {
                Some(talk::new_id())
            } else {
                // Keep the original draft on disk until a new request replaces it.
                old.warned = true;
                None
            }
        } else {
            Some(talk::new_id())
        };
        let Some(id) = id else {
            self.busy.remove(&busy);
            self.toast("The previous change may have arrived. Check the schedule before retrying.", None, true, cx);
            self.refresh(cx);
            cx.notify();
            return;
        };
        // An unchanged retry already has its durable receipt. Keep its first timestamp.
        let write = draft.filter(|_| !retry).and_then(|draft| {
            let row = ScheduleReceipt { body: body.clone(), draft, id: id.clone(), at: now, warned: false };
            self.settings.schedule_receipts.entry(home.clone()).or_default().insert(key.clone(), row);
            self.track_settings()
        });
        let receipt = id.clone();
        #[cfg(test)]
        self.later_sent.push(body.clone());
        cx.notify();
        self.call_prefs(
            cx,
            move |core| {
                crate::save::before_send(write)?;
                core.schedules_receipt(&body, &id)
            },
            move |st, res, cx| {
                st.busy.remove(&busy);
                if !matches!(talk::outcome(&res), talk::Outcome::Unsure) {
                    st.finish_retry(&busy, &receipt);
                    if let Some(rows) = st.settings.schedule_receipts.get_mut(&home)
                        && rows.get(&key).is_some_and(|row| row.id == receipt)
                    {
                        rows.remove(&key);
                        st.save_settings();
                    }
                }
                match res {
                    Ok(receipt) => {
                        if key == "new" {
                            st.created_schedule = receipt.schedule.map(|s| s.id).filter(|id| !id.is_empty());
                        }
                        st.snap.schedules = receipt.schedules;
                        st.schedules_took.insert(key);
                        st.edits += 1;
                    }
                    Err(e) => st.toast("Couldn't update schedule", Some(e.to_string()), true, cx),
                }
                st.refresh(cx);
                cx.notify();
            },
        );
    }

    pub fn group_op(&mut self, op: sb_core::groups::Op, cx: &mut Context<Self>) -> String {
        use sb_core::groups::Op;
        let now = Self::now();
        let op = self.real_group_ids(op);
        let mut gs = self.snap.groups.clone();
        self.seq += 1;
        let temp = format!("new-{}", self.seq);
        op.apply(&mut gs, &temp);
        self.groups_want = Some((gs.clone(), now));
        self.snap.regroup(gs);
        cx.notify();
        let names = |o: &Op| match o {
            Op::Update { id, .. } | Op::Delete { id } | Op::Add { id, .. } | Op::Move { id, .. } => Some(id.clone()),
            _ => None,
        };
        if names(&op).is_some_and(|id| id.starts_with("new-")) {
            self.group_waiting.push(op);
            return temp;
        }
        self.groups_pending += 1;
        let created = matches!(op, Op::Create { .. }).then(|| temp.clone());
        let sent = op.clone();
        self.call(
            cx,
            move |core| core.group_op(&sent),
            move |st, res, cx| {
                st.groups_pending = st.groups_pending.saturating_sub(1);
                match res {
                    Ok((server, new_id)) => {
                        if let Some(temp) = created {
                            let waiting = std::mem::take(&mut st.group_waiting);
                            let (mine, rest): (Vec<Op>, Vec<Op>) =
                                waiting.into_iter().partition(|o| names(o).as_deref() == Some(temp.as_str()));
                            st.group_waiting = rest;
                            if let Some(real) = new_id {
                                st.group_ids.insert(temp, real);
                                for o in mine {
                                    st.group_op(o, cx);
                                }
                            }
                        }
                        if st.groups_pending == 0 {
                            st.groups_want = Some((server, Self::now()));
                            st.apply_groups(Self::now());
                        }
                        st.refresh_in(Duration::from_millis(400), cx);
                    }
                    Err(e) => {
                        st.groups_want = None;
                        if let Some(temp) = created {
                            st.group_waiting.retain(|o| names(o).as_ref() != Some(&temp));
                        }
                        let back = st.groups_server.clone();
                        st.snap.regroup(back);
                        st.toast("Couldn't save the tab group.", Some(format!("{e} Try again.")), true, cx);
                        st.refresh_in(Duration::from_millis(200), cx);
                    }
                }
                cx.notify();
            },
        );
        temp
    }

    /// A stand-in id the server has since named, swapped for the server's id.
    fn real_group_ids(&self, op: sb_core::groups::Op) -> sb_core::groups::Op {
        use sb_core::groups::Op;
        let real = |id: String| self.group_ids.get(&id).cloned().unwrap_or(id);
        match op {
            Op::Update { id, name, color } => Op::Update { id: real(id), name, color },
            Op::Delete { id } => Op::Delete { id: real(id) },
            Op::Add { id, thread, index } => Op::Add { id: real(id), thread, index },
            Op::Move { id, index } => Op::Move { id: real(id), index },
            o => o,
        }
    }

    /// The server's id for a group, when `id` is a stand-in it has named since.
    pub fn group_id(&self, id: &str) -> String {
        self.group_ids.get(id).cloned().unwrap_or_else(|| id.to_string())
    }

    /// Lays the groups changed here over the snapshot until a refresh agrees (or 15 s pass).
    fn apply_groups(&mut self, now: f64) {
        let Some((want, at)) = &self.groups_want else { return };
        let settled = self.groups_pending == 0 && ((self.snap.groups == *want && now - *at > 1.0) || now - *at > 15.0);
        if settled {
            self.groups_want = None;
            return;
        }
        let want = want.clone();
        self.snap.regroup(want);
    }

    /// Lays the stars changed here over the snapshot until a refresh agrees (or 15 s pass).
    fn apply_stars(&mut self, now: f64) {
        let snap = &mut self.snap;
        let pending = &self.star_pending;
        self.star_want.retain(|key, (on, at)| {
            let Some((m, sid)) = key.split_once(':') else { return false };
            let Some(s) = snap
                .machines
                .iter_mut()
                .find(|x| x.name == m)
                .and_then(|x| x.sessions.iter_mut().find(|x| x.sid == sid))
            else {
                return pending.contains_key(key) || now - *at < 15.0;
            };
            if let Some(want) = pending.get(key) {
                s.star = *want;
                return true;
            }
            if s.star == *on && now - *at > 1.0 {
                return false;
            }
            s.star = *on;
            now - *at < 15.0
        });
    }

    /// "Move to my chats": a task a chat sent becomes the person's own, at once here and for good on the server.
    pub fn adopt(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(s) = self.snap.session(key) else { return };
        let (machine, sid) = (s.machine.clone(), s.sid.clone());
        let busy = format!("{key}:adopt");
        if !self.busy.insert(busy.clone()) {
            return;
        }
        cx.notify();
        let key = key.to_string();
        self.call(
            cx,
            move |core| core.adopt(&machine, &sid, true),
            move |st, res, cx| {
                st.busy.remove(&busy);
                match res {
                    Ok(()) => {
                        if let Some((m, sid)) = key.split_once(':')
                            && let Some(s) = st
                                .snap
                                .machines
                                .iter_mut()
                                .find(|x| x.name == m)
                                .and_then(|x| x.sessions.iter_mut().find(|x| x.sid == sid))
                        {
                            s.sent = None;
                        }
                        st.edits += 1;
                        st.toast("Moved to your chats.", None, false, cx);
                        st.refresh_in(Duration::from_millis(400), cx);
                    }
                    Err(e) => st.toast(e.to_string(), None, true, cx),
                }
                cx.notify();
            },
        );
    }

    pub fn keep(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(s) = self.snap.session(key) else { return };
        let (machine, sid, on) = (s.machine.clone(), s.sid.clone(), !s.keep);
        let busy = format!("{key}:keep");
        if !self.busy.insert(busy.clone()) {
            return;
        }
        cx.notify();
        let key = key.to_string();
        self.call(
            cx,
            move |core| core.keep(&machine, &sid, on),
            move |st, res, cx| {
                st.busy.remove(&busy);
                match res {
                    Ok(kept) => {
                        // Say it at once; the next refresh agrees.
                        if let Some((m, sid)) = key.split_once(':')
                            && let Some(s) = st
                                .snap
                                .machines
                                .iter_mut()
                                .find(|x| x.name == m)
                                .and_then(|x| x.sessions.iter_mut().find(|x| x.sid == sid))
                        {
                            s.keep = kept;
                        }
                        st.edits += 1;
                        let msg = if kept {
                            "Switchboard will keep it running."
                        } else {
                            "Switchboard may stop it again when it sits idle."
                        };
                        st.toast(msg, None, false, cx);
                        st.refresh_in(Duration::from_millis(400), cx);
                    }
                    Err(e) => st.toast(e.to_string(), None, true, cx),
                }
                cx.notify();
            },
        );
    }

    /// The thread of a chat with earlier chats, loaded when it is missing, a minute old, or its count changed.
    pub fn needs_thread(&self, key: &str) -> bool {
        let Some(s) = self.snap.session(key) else { return false };
        match self.threads.get(key) {
            _ if s.history == 0 => false,
            Some(t) => !t.loading && (t.history != s.history || Self::now() - t.at >= 60.0),
            None => true,
        }
    }

    pub fn want_thread(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.needs_thread(key) {
            return;
        }
        let Some(s) = self.snap.session(key) else { return };
        let (machine, sid, history) = (s.machine.clone(), s.sid.clone(), s.history);
        let e = self.threads.entry(key.to_string()).or_default();
        e.loading = true;
        e.history = history;
        let entry = e.entry.clone();
        let key = key.to_string();
        let home = self.chat_home();
        self.call(
            cx,
            move |core| core.thread(&machine, &sid),
            move |st, res, cx| {
                if st.settings.chat_scope != home {
                    return;
                }
                let Some(e) = st.threads.get_mut(&key) else { return };
                if !e.finish_read(&entry) {
                    return;
                }
                e.at = Self::now();
                match res {
                    Ok(t) => {
                        e.chats = t.chats;
                        e.failed = None;
                    }
                    Err(err) => e.failed = Some(err.to_string()),
                }
                trim_threads(&mut st.threads, &key);
                cx.notify();
            },
        );
    }

    /// "This continues...": the chat at `key` carries on from the older chat (to_machine, to_sid).
    /// `done` hears whether it worked (the picker stays open on an error).
    pub fn link(
        &mut self,
        key: &str,
        to_machine: String,
        to_sid: String,
        to_title: String,
        done: impl FnOnce(Result<(), String>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(s) = self.snap.session(key) else {
            let msg = "This chat is no longer on the board. Look for it in History.";
            return cx.defer(move |cx| done(Err(msg.into()), cx));
        };
        let (machine, sid) = (s.machine.clone(), s.sid.clone());
        let busy = format!("{key}:link");
        self.busy.insert(busy.clone());
        cx.notify();
        self.call(
            cx,
            move |core| core.link(&machine, &sid, &to_machine, &to_sid),
            move |st, res, cx| {
                st.busy.remove(&busy);
                match res {
                    Ok(_) => {
                        st.threads.clear();
                        st.toast(format!("Linked. It now continues {to_title}."), None, false, cx);
                        st.refresh(cx);
                        cx.defer(move |cx| done(Ok(()), cx));
                    }
                    Err(e) => {
                        st.toast(e.to_string(), None, true, cx);
                        cx.defer(move |cx| done(Err(e.to_string()), cx));
                    }
                }
                cx.notify();
            },
        );
    }

    /// "Not the same topic". On a current chat it starts its own history; on a replaced one (`older`) the chats that
    /// carry on from it go their own way, and it is back on the list.
    pub fn unlink(&mut self, key: &str, older: bool, cx: &mut Context<Self>) {
        let (machine, sid) = if let Some(s) = self.snap.session(key) {
            (s.machine.clone(), s.sid.clone())
        } else if let Some(r) = self.snap.replaced_row(key) {
            (r.machine.clone(), r.sid.clone())
        } else {
            return;
        };
        let busy = format!("{key}:unlink");
        if !self.busy.insert(busy.clone()) {
            return;
        }
        cx.notify();
        self.call(
            cx,
            move |core| core.unlink(&machine, &sid, older),
            move |st, res, cx| {
                st.busy.remove(&busy);
                match res {
                    Ok(_) => {
                        st.threads.clear();
                        let msg = if older {
                            "Split off. It's back on the list as a chat of its own."
                        } else {
                            "Split off. This chat starts its own history now."
                        };
                        st.toast(msg, None, false, cx);
                        st.refresh(cx);
                    }
                    Err(e) => st.toast(e.to_string(), None, true, cx),
                }
                cx.notify();
            },
        );
    }

    /// Continue on another machine: opens the Summary vs Whole chat chooser and previews context size first.
    pub fn continue_on(&mut self, key: &str, to: &str, cx: &mut Context<Self>) {
        let Some(s) = self.snap.session(key) else { return };
        if !self.snap.features.iter().any(|f| f == sb_core::handover::MOVE_WHOLE) {
            self.toast("Update Switchboard on your home computer before moving a chat.", None, true, cx);
            return;
        }
        let preview_id = sb_core::talk::new_id();
        let dst_label = self.snap.label_of(to).unwrap_or_else(|| to.to_string());
        self.move_ask = Some(MoveAsk {
            key: key.to_string(),
            to: to.to_string(),
            src_label: s.machine_label.clone(),
            dst_label,
            title: s.title.clone(),
            preview: None,
            mode: "summary".to_string(),
            carry_work: false,
            allow_ignored: Vec::new(),
            request_id: preview_id.clone(),
        });
        let req = ContinueRequest {
            machine: s.machine.clone(),
            sid: s.sid.clone(),
            to: to.to_string(),
            folder: String::new(),
            create: false,
            when: None,
            trust: false,
            mode: None,
            preview: true,
            carry_work: false,
            allow_ignored: Vec::new(),
            request_id: None,
        };
        let key_s = key.to_string();
        let to_s = to.to_string();
        cx.notify();
        self.call(
            cx,
            move |core| core.continue_preview(&req),
            move |st, res, cx| {
                if let Some(ask) = &mut st.move_ask
                    && ask.key == key_s
                    && ask.to == to_s
                    && ask.accepts(&preview_id)
                {
                    match res {
                        Ok(p) => {
                            ask.mode = p.default_mode();
                            ask.preview = Some(Ok(p));
                        }
                        Err(e) => ask.preview = Some(Err(e.to_string())),
                    }
                    cx.notify();
                }
            },
        );
    }

    pub fn pick_move_mode(&mut self, mode: String, cx: &mut Context<Self>) {
        if let Some(ask) = &mut self.move_ask {
            ask.mode = mode;
            cx.notify();
        }
    }

    pub fn toggle_move_work(&mut self, cx: &mut Context<Self>) {
        if let Some(ask) = &mut self.move_ask {
            let allowed = ask.preview.as_ref().is_some_and(|r| {
                r.as_ref().ok().and_then(|p| p.work.as_ref()).is_some_and(|w| w.supported && w.can_carry)
            });
            if allowed {
                ask.carry_work = !ask.carry_work;
                ask.allow_ignored.clear();
                if ask.carry_work
                    && let Some(Ok(p)) = &ask.preview
                    && let Some(work) = &p.work
                {
                    ask.allow_ignored.clone_from(&work.included_ignored);
                }
                cx.notify();
            }
        }
    }

    pub fn toggle_ignored(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(ask) = &mut self.move_ask else { return };
        let Some(work) = ask.preview.as_ref().and_then(|p| p.as_ref().ok()).and_then(|p| p.work.as_ref()) else {
            return;
        };
        if path.ends_with('/') || !ask.carry_work || !work.can_carry || !work.ignored_files.iter().any(|p| p == path) {
            return;
        }
        if let Some(i) = ask.allow_ignored.iter().position(|p| p == path) {
            ask.allow_ignored.remove(i);
        } else if ask.allow_ignored.len() < 100 {
            ask.allow_ignored.push(path.to_owned());
        }
        cx.notify();
    }

    pub fn cancel_move(&mut self, cx: &mut Context<Self>) {
        self.move_ask = None;
        cx.notify();
    }

    pub fn confirm_move(&mut self, cx: &mut Context<Self>) {
        let Some(ask) = self.move_ask.take() else { return };
        if !ask.can_send() {
            self.move_ask = Some(ask);
            return;
        }
        let mode = Some(ask.mode);
        self.continue_with(&ask.key, &ask.to, None, false, mode, ask.carry_work, ask.allow_ignored, ask.request_id, cx);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn continue_when(
        &mut self,
        key: &str,
        to: &str,
        when: Option<&'static str>,
        mode: Option<String>,
        carry_work: bool,
        allow_ignored: Vec<String>,
        request_id: String,
        cx: &mut Context<Self>,
    ) {
        self.continue_with(key, to, when, false, mode, carry_work, allow_ignored, request_id, cx)
    }

    /// The user's answer to a need "trust": yes sends the move again with `trust: true`; no (None) drops it.
    pub fn answer_trust(&mut self, yes: bool, cx: &mut Context<Self>) {
        let Some(ask) = self.trust_ask.take() else { return };
        cx.notify();
        if !yes {
            return;
        }
        match ask.retry {
            TrustRetry::Continue { key, to, when, mode, carry_work, allow_ignored, request_id } => {
                self.continue_with(&key, &to, when, true, mode, carry_work, allow_ignored, request_id, cx)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn continue_with(
        &mut self,
        key: &str,
        to: &str,
        when: Option<&'static str>,
        trust: bool,
        mode: Option<String>,
        carry_work: bool,
        allow_ignored: Vec<String>,
        request_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(s) = self.snap.session(key) else { return };
        let busy = format!("{key}:continue");
        if !self.busy.insert(busy.clone()) {
            return;
        }
        let mut req = ContinueRequest {
            machine: s.machine.clone(),
            sid: s.sid.clone(),
            to: to.to_string(),
            folder: String::new(),
            create: false,
            when: when.map(str::to_string),
            trust,
            mode: mode.clone(),
            preview: false,
            carry_work,
            allow_ignored: allow_ignored.clone(),
            request_id: None,
        };
        let to_s = to.to_string();
        let src = s.machine_label.clone();
        let dst = self.snap.label_of(to).unwrap_or_else(|| to.to_string());
        let title = s.title.clone();
        let topic = s.topic.clone();
        let key = key.to_string();
        let body = serde_json::json!(req);
        let request_id = self.work_id("Move", &body, request_id);
        req.request_id = Some(request_id.clone());
        self.remember_work("Move", format!("{topic} to {dst}"), body, &request_id);
        let receipt = self.track_settings();
        let home = self.chat_home();
        cx.notify();
        let page = self.page_core.clone();
        self.call(
            cx,
            move |_| {
                let core = &page;
                crate::save::before_send(receipt)?;
                core.continue_on(req)
            },
            move |st, res, cx| {
                st.busy.remove(&busy);
                st.settle_work(&request_id, matches!(talk::outcome(&res), Outcome::Unsure), cx);
                if home != st.chat_home() {
                    return;
                }
                match res {
                    Ok(Some(jid)) => {
                        let name = names::from_machine(&topic, &src);
                        st.start_job(&jid, JobKind::Continue, Some(key), &dst, &src, Some(title), Some(name), cx);
                    }
                    Ok(None) => st.toast("Sent", None, false, cx),
                    Err(CoreError::Busy { message, busy }) => st.ask_busy(
                        "Move it",
                        message,
                        busy,
                        BusyRetry::Continue { key, to: to_s, mode, carry_work, allow_ignored, request_id },
                        cx,
                    ),
                    Err(CoreError::Trust { folder_shown, declined, .. }) => {
                        st.trust_ask = Some(TrustAsk {
                            shown: folder_shown,
                            declined,
                            on: dst,
                            retry: TrustRetry::Continue {
                                key,
                                to: to_s,
                                when,
                                mode,
                                carry_work,
                                allow_ignored,
                                request_id,
                            },
                        });
                    }
                    Err(e) => st.toast(e.to_string(), None, true, cx),
                }
                cx.notify();
            },
        );
    }

    pub(crate) fn finish_retry(&mut self, key: &str, id: &str) {
        if self.retry_ids.get(key).is_some_and(|entry| entry.1 == id) {
            self.retry_ids.remove(key);
        }
    }

    pub(crate) fn retry_id(&mut self, key: &str, choice: serde_json::Value) -> Option<String> {
        let saved = self
            .retry_ids
            .entry(key.to_string())
            .or_insert_with(|| (choice.clone(), talk::new_id(), std::time::Instant::now()));
        if saved.0 != choice || saved.2.elapsed().as_secs() >= 14 * 60 {
            self.retry_ids.remove(key);
            return None;
        }
        Some(saved.1.clone())
    }

    /// v2: restarts a chat with new launch flags, after the same "busy" ask as stop and move when its own work is
    /// still running. Followed as a job; a terminal open on it reconnects when it is done.
    pub fn relaunch(&mut self, key: &str, body: serde_json::Value, when: Option<&'static str>, cx: &mut Context<Self>) {
        let Some(s) = self.snap.session(key) else { return };
        let busy = format!("{key}:relaunch");
        if !self.busy.insert(busy.clone()) {
            return;
        }
        let (m, sid, label, title) = (s.machine.clone(), s.sid.clone(), s.machine_label.clone(), s.title.clone());
        let key = key.to_string();
        let mut b2 = body.clone();
        let choice = serde_json::json!([body, when]);
        let Some(id) = self.retry_id(&key, choice) else {
            self.busy.remove(&busy);
            let error = "The earlier change may have arrived. Check the chat before trying again.".to_string();
            cx.emit(AppEvent::ModelRefused { key, error: error.clone(), uncertain: true });
            self.toast(error, None, true, cx);
            return;
        };
        let saved = if body["edit"]["model"].is_array() {
            serde_json::json!({"machine":m,"sid":sid,"change":body,"when":when})
        } else {
            serde_json::Value::Null
        };
        let id = self.work_id("Restart", &saved, id);
        self.remember_work("Restart", title.clone(), saved, &id);
        let receipt = self.track_settings();
        let epoch = self.prefs_epoch;
        b2["_request_id"] = id.clone().into();
        cx.notify();
        let page = self.page_core.clone();
        self.call(
            cx,
            move |_| {
                let core = &page;
                crate::save::before_send(receipt)?;
                core.relaunch(&m, &sid, &b2, when)
            },
            move |st, res, cx| {
                let settled = match &res {
                    Ok(r) => r.job.is_some() || r.need.as_deref() == Some("terminal"),
                    Err(e) => !matches!(talk::outcome::<()>(&Err(e.clone())), talk::Outcome::Unsure),
                };
                st.settle_work(&id, !settled, cx);
                if epoch != st.prefs_epoch {
                    return;
                }
                st.busy.remove(&busy);
                if settled {
                    st.retry_ids.remove(&key);
                }
                match res {
                    Ok(r) if r.need.as_deref() == Some("terminal") => cx.emit(AppEvent::RelaunchCmd {
                        key,
                        command: r.command.unwrap_or_default(),
                        error: r.error.unwrap_or_else(|| "Run this in the chat's own terminal.".into()),
                    }),
                    Ok(r) => match r.job {
                        Some(jid) => {
                            st.start_job(
                                &jid,
                                JobKind::Relaunch,
                                Some(key.clone()),
                                &label,
                                &label,
                                Some(title),
                                None,
                                cx,
                            );
                            cx.emit(AppEvent::Relaunching { key });
                        }
                        None => {
                            let error = r.error.unwrap_or_else(|| "Check the terminal before trying again.".into());
                            cx.emit(AppEvent::ModelRefused { key, error: error.clone(), uncertain: true });
                            st.toast(error, None, true, cx);
                        }
                    },
                    Err(CoreError::Busy { message, busy }) => {
                        st.ask_busy("Relaunch it", message, busy, BusyRetry::Relaunch { key, body }, cx)
                    }
                    Err(e) => {
                        cx.emit(AppEvent::ModelRefused {
                            key,
                            error: e.to_string(),
                            uncertain: matches!(talk::outcome::<()>(&Err(e.clone())), talk::Outcome::Unsure),
                        });
                        st.toast(e.to_string(), None, true, cx);
                    }
                }
                cx.notify();
            },
        );
    }

    /// The same chat on another model of its provider, for the agents that `relaunch` can't give one (Codex and
    /// Antigravity). The server waits for the reply going on now.
    pub fn other_model(
        &mut self,
        key: &str,
        req: sb_core::handover::HandoverRequest,
        id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(s) = self.snap.session(key) else { return };
        let busy = format!("{key}:relaunch");
        if !self.busy.insert(busy.clone()) {
            return;
        }
        let (label, title, key) = (s.machine_label.clone(), s.title.clone(), key.to_string());
        let body = serde_json::json!(req);
        let id = self.work_id("Change model", &body, id);
        self.remember_work("Change model", title.clone(), body, &id);
        let sent = id.clone();
        let receipt = self.track_settings();
        let epoch = self.prefs_epoch;
        cx.notify();
        let page = self.page_core.clone();
        self.call(
            cx,
            move |_| {
                let core = &page;
                crate::save::before_send(receipt)?;
                core.handover(&req, &sent)
            },
            move |st, res, cx| {
                st.settle_work(&id, matches!(res, Ok(None)) || matches!(talk::outcome(&res), Outcome::Unsure), cx);
                if epoch != st.prefs_epoch {
                    return;
                }
                st.busy.remove(&busy);
                match res {
                    Ok(Some(job)) => {
                        st.start_job(&job, JobKind::Relaunch, Some(key.clone()), &label, &label, Some(title), None, cx);
                        cx.emit(AppEvent::Relaunching { key });
                    }
                    Ok(None) => {
                        let error = "No change was confirmed. Check the chat before trying again.".to_string();
                        cx.emit(AppEvent::ModelRefused { key, error: error.clone(), uncertain: true });
                        st.toast(error, None, true, cx);
                    }
                    Err(e) => {
                        cx.emit(AppEvent::ModelRefused {
                            key,
                            error: e.to_string(),
                            uncertain: matches!(talk::outcome::<()>(&Err(e.clone())), talk::Outcome::Unsure),
                        });
                        st.toast(e.to_string(), None, true, cx);
                    }
                }
                cx.notify();
            },
        );
    }

    /// Hands a chat to another provider's model. `done` hears what came of it, also when the page that asked is gone.
    pub fn hand_over(
        &mut self,
        req: sb_core::handover::HandoverRequest,
        once: String,
        done: impl FnOnce(Result<Option<String>, CoreError>, Entity<AppState>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let me = cx.entity();
        let body = serde_json::json!(req);
        let id = self.work_id("Hand over", &body, once);
        let label = format!("{} on {}", req.agent, req.machine);
        self.remember_work("Hand over", label, body, &id);
        let receipt = self.track_settings();
        let sent = id.clone();
        let home = self.chat_home();
        cx.notify();
        let page = self.page_core.clone();
        self.call(
            cx,
            move |_| {
                crate::save::before_send(receipt)?;
                page.handover(&req, &sent)
            },
            move |st, res, cx| {
                st.settle_work(&id, matches!(res, Ok(None)) || matches!(talk::outcome(&res), Outcome::Unsure), cx);
                if home == st.chat_home() {
                    cx.defer(move |cx| done(res, me, cx));
                }
            },
        );
    }

    /// A chat goes on with another provider's model: the job is followed, and the new chat opens in a tab
    /// (`show`: unless the person went on to something else by then).
    #[allow(clippy::too_many_arguments)]
    pub fn handed_over(
        &mut self,
        job: String,
        key: String,
        machine: String,
        label: String,
        title: String,
        talks: Option<Agent>,
        show: bool,
        cx: &mut Context<Self>,
    ) {
        if self.jobs.iter().any(|j| j.id == job) {
            return;
        }
        if let Some(agent) = talks {
            self.talk_jobs.insert(job.clone(), agent);
        }
        self.start_job(&job, JobKind::Switch, Some(key), &label, &label, Some(title.clone()), Some(title.clone()), cx);
        if show {
            cx.emit(AppEvent::OpenJobTerm { job, machine, label, title });
        }
    }

    /// New session. `done` hears whether the server took it (the sheet stays open on an error), and the job's id.
    /// `once`: the id this start goes out under, so the server starts it once however often it is sent.
    pub fn start_new(
        &mut self,
        req: NewRequest,
        label: String,
        name: String,
        once: (String, Vec<crate::save::Receipt>),
        done: impl FnOnce(Result<Option<String>, CoreError>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let talks = Agent::known(req.agent.as_deref()).filter(|a| a.is_acp());
        let kind = if req.machine == "auto" { JobKind::Auto } else { JobKind::Start };
        let page = self.page_core.clone();
        let home = self.chat_home();
        let body = serde_json::json!(req);
        let id = self.work_id("Start", &body, once.0);
        self.remember_work("Start", format!("{name} on {label}"), body, &id);
        let receipt = self.track_settings();
        let sent = id.clone();
        cx.notify();
        self.call(
            cx,
            move |_| {
                crate::save::before_send(once.1.into_iter().chain(receipt))?;
                page.start_once(req, &sent)
            },
            move |st, res, cx| {
                st.track_start_draft(&id, &res);
                st.settle_work(&id, matches!(talk::outcome(&res), Outcome::Unsure), cx);
                if st.chat_home() != home {
                    cx.defer(move |cx| done(res, cx));
                    return;
                }
                match res {
                    Ok(Some(jid)) => {
                        if let Some(agent) = talks {
                            st.talk_jobs.insert(jid.clone(), agent);
                        }
                        st.start_job(&jid, kind, None, &label, &label, None, Some(name), cx);
                        cx.defer(move |cx| done(Ok(Some(jid)), cx));
                    }
                    Ok(None) => {
                        st.toast(format!("Sent to {label}"), None, false, cx);
                        cx.defer(move |cx| done(Ok(None), cx));
                    }
                    // The sheet shows the error under the message (or asks, for a folder Claude was never let
                    // into), so nothing typed is lost.
                    Err(e) => cx.defer(move |cx| done(Err(e), cx)),
                }
            },
        );
    }

    /// Starts a sleeping chat for its tab, as it is or from a summary: `done` hears the job's id, or None when the
    /// chat is up already. The tab follows the job. `told`: the server knows /api/wake; an older one gets the action
    /// that does the same. The chat need not be on the board (History).
    pub fn start_asleep(
        &mut self,
        chat: Asleep,
        way: Way,
        told: bool,
        done: impl FnOnce(Result<Option<String>, String>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Asleep { machine, sid, title, label, .. } = chat;
        let key = format!("{machine}:{sid}");
        let (topic, tag) = names::split(&title);
        let (verb, kind, name) = match way {
            Way::Whole => ("resume", JobKind::Resume, names::resumed(&topic)),
            Way::Summary => ("fresh", JobKind::Fresh, names::fresh(&topic, names::fresh_n(tag.as_deref()))),
        };
        let busy = format!("{key}:{verb}");
        let receipt = format!("wake:{key}");
        if !self.busy.insert(busy.clone()) {
            cx.defer(move |cx| done(Err("This chat is already starting.".into()), cx));
            return;
        }
        let Some(id) = self.retry_id(&receipt, serde_json::json!([verb, told])) else {
            self.busy.remove(&busy);
            cx.defer(move |cx| done(Err("The chat may have started. Check the board before trying again.".into()), cx));
            return;
        };
        cx.notify();
        self.call(
            cx,
            move |core| core.start_asleep_as(&machine, &sid, way, told, &id),
            move |st, res, cx| {
                st.busy.remove(&busy);
                if !matches!(talk::outcome(&res), talk::Outcome::Unsure) {
                    st.retry_ids.remove(&receipt);
                }
                if let Ok(Some(jid)) = &res {
                    st.start_job(jid, kind, Some(key), &label, &label, Some(title), Some(name), cx);
                }
                cx.defer(move |cx| done(res.map_err(|e| e.to_string()), cx));
                cx.notify();
            },
        );
    }

    /// Something is typed in this chat's terminal and not sent, or no longer: the server is told, and a chat with a
    /// draft isn't put to sleep.
    ///
    /// `maybe`: the text may be gone (Escape twice, Ctrl+U), which nobody can tell from here. It counts for a day.
    pub fn draft(&mut self, key: &str, on: bool, maybe: bool, cx: &mut Context<Self>) {
        let drafts = &mut self.settings.drafts;
        let has = drafts.iter().any(|k| k == key);
        let doubt = self.settings.drafts_maybe.contains_key(key);
        if has == on && doubt == (on && maybe) || !has && maybe {
            return; // (the last: its day is over)
        }
        if on && maybe {
            self.settings.drafts_maybe.insert(key.to_string(), Self::now());
        } else {
            self.settings.drafts_maybe.remove(key);
        }
        if has == on {
            return self.save_settings_quietly();
        }
        if on {
            drafts.push(key.to_string());
            let over = drafts.len().saturating_sub(DRAFTS_MAX);
            for old in drafts.drain(..over) {
                self.settings.drafts_maybe.remove(&old);
            }
        } else {
            drafts.retain(|k| k != key);
        }
        self.save_settings_quietly();
        self.send_tabs(cx);
    }

    /// What was typed in a terminal goes with it once its chat has stopped.
    fn drop_drafts(&mut self) {
        let (snap, now) = (&self.snap, Self::now());
        let maybe = &self.settings.drafts_maybe;
        let gone = |k: &String| {
            let off = snap.machine(k.split(':').next().unwrap_or_default()).is_none_or(|m| m.is_offline());
            let stopped = self.live && !off && snap.session(k).is_some_and(|s| !s.alive);
            stopped || maybe.get(k).is_some_and(|at| now - at >= MAYBE_DRAFT_S)
        };
        if self.settings.drafts.iter().any(gone) {
            let kept: Vec<String> = self.settings.drafts.iter().filter(|k| !gone(k)).cloned().collect();
            self.settings.drafts_maybe.retain(|k, _| kept.contains(k));
            self.settings.drafts = kept;
            self.save_settings_quietly();
        }
    }

    // ---------- jobs ----------

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_job(
        &mut self,
        id: &str,
        kind: JobKind,
        key: Option<String>,
        label: &str,
        src: &str,
        from: Option<String>,
        name: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if !add_job(&mut self.jobs, Job::new(id, kind, key, label, src, from, name, Self::now())) {
            return; // the server took the same action twice (a double click) and gave back the job it has
        }
        self.poll_job(id.to_string(), first_job_poll(kind), cx);
        self.refresh_in(Duration::from_millis(1200), cx);
        cx.notify();
    }

    fn poll_job(&mut self, id: String, first: Duration, cx: &mut Context<Self>) {
        let core = self.core.clone();
        cx.spawn(async move |this, cx| {
            let mut delay = first;
            loop {
                cx.background_executor().timer(delay).await;
                let (c, i) = (core.clone(), id.clone());
                let res = cx.background_executor().spawn(async move { c.poll_job(&i) }).await;
                match this.update(cx, |s, cx| s.take_job(&id, res, cx)) {
                    Ok(Some(d)) if delay == Duration::from_millis(350) && d == Duration::from_millis(1500) => {
                        delay = Duration::from_millis(850);
                    }
                    Ok(Some(d)) => delay = d,
                    _ => break,
                }
            }
        })
        .detach();
    }

    /// One poll reply. Returns when to look again, or None when the job is over.
    fn take_job(&mut self, id: &str, res: Result<ApiJob, CoreError>, cx: &mut Context<Self>) -> Option<Duration> {
        let now = Self::now();
        let job = self.jobs.iter_mut().find(|j| j.id == id)?;
        // A poll sent before cancellation can still report the job as queued.
        if job.state.finished() {
            return None;
        }
        let was = job.state;
        let refused = matches!(&res, Ok(j) if j.maybe_sent == Some(false));
        match res {
            Ok(j) => {
                job.update(&j, now);
                if let (Some(why), true) = (&job.error, self.talk_jobs.contains_key(id)) {
                    job.error = Some(talk::start_failed(why, j.maybe_sent == Some(true)));
                }
            }
            // The job carries on at the server; look again.
            Err(CoreError::Unreachable | CoreError::Timeout) => return Some(Duration::from_secs(3)),
            Err(CoreError::Server { status: 404, .. }) => {
                job.fail("Switchboard lost track of this one. Check the list in a minute.", now)
            }
            Err(e) => job.fail(&e.to_string(), now),
        }
        let finished = job.state.finished();
        if finished
            && let Some(i) = self
                .settings
                .start_drafts
                .iter()
                .position(|(home, jid, _)| *home == self.settings.chat_scope && jid.as_deref() == Some(id))
        {
            if job.state == JobState::Error {
                // An expired receipt cannot say whether the message arrived. Warn before another send.
                self.settings.start_drafts[i].1 = None;
                self.settings.start_drafts[i].2.uncertain = !refused;
            } else {
                self.settings.start_drafts.remove(i);
            }
            let app = cx.entity();
            cx.defer(move |cx| app.read(cx).save_settings());
        }
        let note =
            (finished && !was.finished() && !job.cancelled).then(|| (job.id.clone(), job.headline(), job.detail(now)));
        if relaunch_started(job.kind, was, job.state)
            && let Some(key) = job.key.clone()
        {
            cx.emit(AppEvent::RelaunchStarted { key, job: job.id.clone() });
        }
        if finished && !was.finished() {
            let ev = if job.state == JobState::Done {
                AppEvent::JobDone {
                    id: job.id.clone(),
                    machine: job.new_machine.clone(),
                    sid: job.new_sid.clone(),
                    bg: job.new_bg.clone(),
                }
            } else {
                AppEvent::JobFailed {
                    id: job.id.clone(),
                    error: job.error.clone().unwrap_or_else(|| "Something went wrong.".into()),
                }
            };
            cx.emit(ev);
        }
        let job = self.jobs.iter().find(|j| j.id == id)?;
        let started = job.started;
        let select = if job.state == JobState::Done && !was.finished() {
            match (&job.new_machine, &job.new_sid) {
                (Some(m), Some(s)) => Some(format!("{m}:{s}")),
                _ => None,
            }
        } else {
            None
        };
        if finished && !was.finished() {
            self.refresh(cx);
            if let Some(k) = select {
                // Offer it to the windows once the refresh has it (they select it only when idle on the board).
                self.refresh_in(Duration::from_millis(900), cx);
                // The snapshot with it may be late: look again a few times, asking for a new one each time.
                let key = k.clone();
                cx.spawn(async move |this, cx| {
                    for wait in JOB_READY_WAITS {
                        cx.background_executor().timer(wait).await;
                        let found = this.update(cx, |s, cx| {
                            let found = s.snap.session(&key).is_some();
                            if found {
                                cx.emit(AppEvent::JobReady { key: key.clone(), started });
                            } else {
                                s.refresh(cx);
                            }
                            found
                        });
                        if !matches!(found, Ok(false)) {
                            break;
                        }
                    }
                })
                .detach();
            }
        }
        // Not watching: the finished job is a notification ("Switchboard tells you when it is done").
        if let Some((jid, head, body)) = note
            && self.notify_on()
            && !Self::watching(cx)
        {
            cx.show_system_notification(SystemNotification {
                tag: format!("job:{jid}").into(),
                title: self.notification_text(&head, "Switchboard").into(),
                body: self.notification_text(&body, "Check the task on the board.").into(),
                actions: vec![],
            });
        }
        cx.notify();
        if finished { None } else { Some(Duration::from_millis(1500)) }
    }

    // ---------- helpers for views ----------

    pub fn fresh_confirm(&self, key: &str) -> Option<actions::Confirm> {
        self.snap.session(key).map(actions::fresh_confirm)
    }
}

/// What a read of the server's look does with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LookStep {
    /// Take the server's.
    Take,
    /// The server never got this computer's last change: send it, and keep it.
    Send,
    /// The look changed here while the read was on its way, so what came back may be the older one: leave it.
    Keep,
}

/// `at_start` is the count of look changes when the read began, `now` the count when it came back, `sent` how
/// many of them the server has.
fn look_step(at_start: u64, now: u64, sent: u64) -> LookStep {
    if sent < now {
        LookStep::Send
    } else if now != at_start {
        LookStep::Keep
    } else {
        LookStep::Take
    }
}

/// Show all chats, set here: the copy of the prefs this app holds changes at once (when it has one), and the
/// POST /api/prefs body that saves it is returned: `{"show_all_chats": true|false}`, nothing else.
fn show_all_step(prefs: &mut Option<ApiPrefs>, on: bool) -> serde_json::Value {
    if let Some(p) = prefs.as_mut() {
        p.show_all_chats = Some(on);
    }
    serde_json::json!({ "show_all_chats": on })
}

#[cfg(test)]
mod tests {
    #[test]
    fn notes_follow_the_home_and_folder_even_when_chat_keys_match() {
        let key = super::notes_key("first\0m:s", "a/project", "project");
        assert_ne!(key, super::notes_key("second\0m:s", "a/project", "project"));
        assert_ne!(key, super::notes_key("first\0m:s", "b/project", "project"));
    }

    #[test]
    fn only_a_new_port_answering_as_switchboard_is_followed() {
        use super::verified_replacement;
        assert_eq!(verified_replacement(Some(8130), Some(8130), |_| panic!()), None);
        assert_eq!(verified_replacement(None, Some(8140), |_| panic!()), None);
        assert_eq!(verified_replacement(Some(8130), Some(8140), |_| false), None);
        assert_eq!(verified_replacement(Some(8130), Some(8140), |port| port == 8140), Some(8140));
    }

    #[test]
    fn a_hidden_replacement_does_not_leave_the_abandoned_port_active() {
        let mut s = super::Settings::default();
        s.saved.add_typed("http://localhost:8130");
        s.saved.add_typed("http://localhost:8140");
        s.saved.remove("http://localhost:8140");
        s.installed_port = Some(8130);
        assert!(s.move_installed_server(8140));
        assert!(s.saved.connect_order().is_empty());
        assert_eq!(s.installed_port, None);
    }

    #[test]
    fn only_local_setup_follows_the_installer_to_a_new_port() {
        let mut s = super::Settings::default();
        s.saved.add_typed("http://localhost:8130");
        s.saved.add_typed("http://192.0.2.10:8130");
        s.saved.worked("http://localhost:8130", 30.);
        assert!(!s.move_installed_server(8140));
        s.installed_port = Some(8130);
        assert!(s.move_installed_server(8140));
        assert_eq!(s.saved.connect_order(), ["http://localhost:8140", "http://192.0.2.10:8130"]);
        assert!(!s.move_installed_server(8140));
        s.saved.remove("http://localhost:8140");
        assert!(!s.move_installed_server(8141));
    }

    #[gpui::test]
    fn first_home_sends_the_existing_look_before_taking_defaults(cx: &mut gpui::TestAppContext) {
        let app = cx.update(super::init_for_test);
        app.update(cx, |a, _| {
            a.settings.theme = Some("dark".into());
            a.settings.term_blink = Some(false);
            let before = a.look_edits;
            a.first_home_appearance();
            for read in [before, a.look_edits] {
                assert!(matches!(super::look_step(read, a.look_edits, a.look_sent), super::LookStep::Send));
            }
            let body = a.appearance_body();
            assert_eq!(body["appearance"]["theme"], "dark");
            assert_eq!(body["appearance"]["term"]["blink"], false);
        });
    }

    #[gpui::test]
    fn a_running_app_follows_only_its_own_install_and_keeps_the_draft(cx: &mut gpui::TestAppContext) {
        let app = cx.update(super::init_for_test);
        app.update(cx, |a, cx| {
            a.settings.installed_port = Some(8130);
            a.settings.saved.add_typed("http://localhost:8130");
            a.typed_put("chat", "draft", cx);
            let page = a.page_core.clone();
            assert!(a.follow_installed_port(Some(8130), 8140));
            assert_eq!(page.servers(), ["http://localhost:8140"]);
            assert_eq!(a.typed("chat"), Some("draft"));
            assert!(!a.follow_installed_port(Some(8130), 8150));
            assert!(!a.follow_installed_port(Some(8140), 8140));
        });
    }

    #[gpui::test]
    fn new_chat_drafts_follow_home_not_route(cx: &mut gpui::TestAppContext) {
        let app = cx.update(super::init_for_test);
        app.update(cx, |a, _| {
            a.settings_path = Some(crate::testdir::path("draft-scope").join("settings.json"));
            let first = a.chat_home();
            let path = a.draft_path().unwrap();
            assert!(path.ends_with("new-draft.json"));
            a.settings.pending_queue = Some("schedule".into());
            a.settings.unsure_start =
                Some(sb_core::talk::UnsureStart { body: "{}".into(), id: "start".into(), at: 1. });
            a.switch_scope("other".into());
            assert!(a.settings.pending_queue.is_none());
            assert!(a.settings.unsure_start.is_none());
            assert_ne!(a.draft_path().unwrap(), path);
            assert_eq!(a.settings.last_chat_home.as_ref(), Some(&first));
            a.switch_scope(first);
            assert_eq!(a.settings.pending_queue.as_deref(), Some("schedule"));
            assert_eq!(a.settings.unsure_start.as_ref().unwrap().id, "start");
            assert_eq!(a.draft_path().unwrap(), path);
        });
    }

    #[gpui::test]
    fn removed_home_returns_to_join_without_losing_drafts(cx: &mut gpui::TestAppContext) {
        let app = cx.update(super::init_for_test);
        app.update(cx, |a, cx| {
            let old = a.chat_home();
            let addr = "http://localhost:21567";
            a.add_route(addr);
            a.settings.installed_port = Some(21567);
            a.chat_routes(a.settings.saved.connect_order());
            a.removed_home(cx);
            assert!(a.core.needs_server() && a.snap.machines.is_empty());
            assert!(a.settings.installed_port.is_none() && a.settings.home_removed);
            assert_ne!(old, a.chat_home());
            a.add_route(addr);
            assert_eq!(old, a.chat_home());
            assert!(!a.settings.home_removed);
        });
    }

    #[gpui::test]
    fn a_home_switch_retires_preferences_even_after_switching_back(cx: &mut gpui::TestAppContext) {
        let app = cx.update(super::init_for_test);
        app.update(cx, |a, cx| {
            let first = a.chat_home();
            a.prefs = Some(super::ApiPrefs::default());
            a.prefs_at = 12.;
            a.agy_busy.insert("chats:copilot:save".into());
            a.look_edits = 1;
            a.call_prefs(cx, |_| Ok(()), |_, _, _| panic!("reply from the previous visit"));
            a.asks_from = true;
            a.needs = Some(Default::default());
            a.notified.insert("work:one".into(), (1, None));
            a.star_pending.insert("studio:a".into(), true);
            a.star_want.insert("studio:a".into(), (true, 0.));
            a.usage = Some(Default::default());
            a.usage_asking = true;
            let retry = super::BusyRetry::Act { id: super::ActionId::Stop, key: "studio:a".into() };
            a.ask_busy("Stop it", "Working".into(), Vec::new(), retry, cx);
            a.busy.insert("later:q".into());
            a.busy.insert("schedule:new".into());
            a.later_took.insert("q".into());
            a.schedules_took.insert("new".into());
            a.created_schedule = Some("q".into());
            a.busy.insert("studio:a:stop".into());
            a.busy.insert("studio:a:relaunch".into());
            a.stop_off.insert("studio:a".into());
            a.close_stop.insert("studio:a".into());
            a.switch_scope("another".into());
            assert!(a.busy_ask.is_none());
            assert!(!a.busy.contains("studio:a:stop"));
            assert!(!a.busy.contains("studio:a:relaunch"));
            assert!(!a.busy.contains("later:q") && !a.busy.contains("schedule:new"));
            assert!(a.later_took.is_empty() && a.schedules_took.is_empty() && a.created_schedule.is_none());
            assert!(a.stop_off.is_empty() && a.close_stop.is_empty());
            assert!(a.star_pending.is_empty() && a.star_want.is_empty());
            assert!(a.usage.is_none() && !a.usage_asking);
            assert!(!a.asks_from && a.needs.is_none() && a.notified.is_empty());
            assert!(a.prefs.is_none());
            assert_eq!(a.prefs_at, 0.);
            assert!(!a.agy_busy.contains("chats:copilot:save"));
            assert_eq!(a.look_edits, a.look_sent);
            a.switch_scope(first);
            a.call_prefs(cx, |_| Ok(()), |s, _, _| s.prefs_at = 42.);
        });
        cx.run_until_parked();
        app.update(cx, |s, _| assert_eq!(s.prefs_at, 42.));
    }

    #[gpui::test]
    fn replacing_the_unpaired_entry_is_different_from_adding_a_route(cx: &mut gpui::TestAppContext) {
        let app = cx.update(super::init_for_test);
        app.update(cx, |a, cx| {
            let (lan, tail, other) = ("http://192.0.2.1:8130", "http://100.64.0.1:8130", "http://192.0.2.2:8130");
            a.add_route(lan);
            a.typed_put("chat", "draft", cx);
            a.add_route(tail);
            a.remove_server(lan, cx);
            assert_eq!(a.typed("chat"), Some("draft"));
            a.remove_server(tail, cx);
            a.add_route(other);
            assert!(a.typed("chat").is_none());
            a.remove_server(other, cx);
            a.add_route(lan);
            assert_eq!(a.typed("chat"), Some("draft"));
        });
    }

    #[gpui::test]
    fn terminal_holds_keep_only_live_chats(cx: &mut gpui::TestAppContext) {
        let app = cx.update(super::init_for_test);
        app.update(cx, |a, _| {
            let first = a.typed_hold("a").unwrap();
            drop(a.typed_hold("b").unwrap());
            let _third = a.typed_hold("c").unwrap();
            assert_eq!(a.typed_held.len(), 2);
            assert!(a.typed_hold("a").is_none());
            a.paired_home(Some("first"));
            assert!(a.typed_hold("a").is_none());
            a.paired_home(Some("second"));
            assert!(a.typed_hold("a").is_some());
            a.paired_home(Some("first"));
            assert!(a.typed_hold("a").is_none());
            drop(first);
            assert!(a.typed_hold("a").is_some());
        });
    }

    #[gpui::test]
    fn a_chat_message_waits_for_its_saved_id(cx: &mut gpui::TestAppContext) {
        let app = cx.update(super::init_for_test);
        let dir = crate::testdir::path("chat-save");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let message = sb_core::talk::Page::default().send("hello").unwrap();
        let receipt = app.update(cx, |a, _| {
            a.settings_path = Some(path.clone());
            a.unsent_put("a".into(), &message).unwrap()
        });
        crate::save::before_send([receipt]).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains(&message.id));
        // A regular file as the parent makes this write fail even for a privileged test runner.
        let next = sb_core::talk::Page::default().send("another").unwrap();
        let failed = app.update(cx, |a, _| {
            a.settings_path = Some(path.join("settings.json"));
            a.unsent_put("b".into(), &next).unwrap()
        });
        let result = crate::save::before_send([failed]);
        assert!(matches!(sb_core::talk::outcome(&result), sb_core::talk::Outcome::Refused(_)));
        let retry = app.update(cx, |a, _| a.unsent_put("b".into(), &next));
        assert!(crate::save::before_send(retry).is_err());
        let missing = app.update(cx, |a, _| a.track_settings_at(None, false));
        assert!(crate::save::before_send(missing).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[gpui::test]
    fn dropping_an_old_draft_removes_its_expiry(cx: &mut gpui::TestAppContext) {
        let app = cx.update(super::init_for_test);
        app.update(cx, |a, cx| {
            a.settings.drafts = (0..super::DRAFTS_MAX).map(|n| format!("m:{n}")).collect();
            a.settings.drafts_maybe.insert("m:0".into(), super::AppState::now());
            a.draft("m:new", true, false, cx);
            assert!(a.settings.drafts_maybe.is_empty());
            assert_eq!(a.settings.drafts.len(), super::DRAFTS_MAX);
        });
    }

    #[gpui::test]
    fn text_that_may_be_deleted_is_a_draft_for_a_day(cx: &mut gpui::TestAppContext) {
        let app = cx.update(super::init_for_test);
        app.update(cx, |a, cx| {
            a.draft("studio:a", true, false, cx);
            a.draft("studio:b", true, false, cx);
            a.draft("studio:a", true, true, cx);
            a.drop_drafts();
            assert_eq!(a.settings.drafts, ["studio:a", "studio:b"]);
            *a.settings.drafts_maybe.get_mut("studio:a").unwrap() -= super::MAYBE_DRAFT_S;
            a.drop_drafts();
            assert_eq!(a.settings.drafts, ["studio:b"]);
            // an arrow key in that box doesn't start another day, and typing does make it a draft again
            a.draft("studio:a", true, true, cx);
            assert_eq!(a.settings.drafts, ["studio:b"]);
            a.draft("studio:a", true, false, cx);
            assert!(a.settings.drafts.len() == 2 && a.settings.drafts_maybe.is_empty());
        });
    }

    #[test]
    fn only_web_mail_and_settings_links_open() {
        for ok in [
            "https://claude.ai/code/x",
            "http://10.0.0.10:8131/app/",
            "mailto:someone@example.com",
            "x-apple.systempreferences:com.apple.Energy-Saver-Settings.extension",
            "ms-settings:powersleep",
            "HTTPS://example.com",
        ] {
            assert!(super::link_allowed(ok), "{ok}");
        }
        for bad in [
            "file:///Applications/Calculator.app",
            "javascript:alert(1)",
            "vscode://file/etc/passwd",
            "smb://evil/share",
            "https:",
            "https:evil",
            "/etc/passwd",
            "",
        ] {
            assert!(!super::link_allowed(bad), "{bad}");
        }
    }

    use super::{JOB_READY_WAITS, LookStep, job_ready_at, look_step};
    use std::time::Duration;

    #[test]
    fn show_all_chats_changes_here_at_once_and_posts_only_itself() {
        use super::show_all_step;
        use sb_core::api::ApiPrefs;
        // As GET /api/prefs sends it; other settings ride along untouched.
        let mut prefs: Option<ApiPrefs> =
            Some(serde_json::from_str(r#"{"show_all_chats": false, "auto_stop_h": 6}"#).unwrap());
        assert_eq!(prefs.as_ref().unwrap().show_all_chats, Some(false));
        let body = show_all_step(&mut prefs, true);
        assert_eq!(body, serde_json::json!({"show_all_chats": true}));
        assert_eq!(prefs.as_ref().unwrap().show_all_chats, Some(true), "the box is checked before the server answers");
        assert_eq!(prefs.as_ref().unwrap().auto_stop_h, Some(6.0));
        assert_eq!(show_all_step(&mut prefs, false).to_string(), r#"{"show_all_chats":false}"#);
        assert_eq!(prefs.as_ref().unwrap().show_all_chats, Some(false));
        // The prefs are not read yet: the POST still goes, and there is nothing here to change.
        let mut none: Option<ApiPrefs> = None;
        assert_eq!(show_all_step(&mut none, true), serde_json::json!({"show_all_chats": true}));
        assert!(none.is_none());
    }

    #[test]
    fn a_chat_row_says_who_started_it_and_an_older_servers_does_not() {
        let raw: sb_core::api::ApiSessions = serde_json::from_str(
            r#"{"prefs": {"show_all_chats": true}, "machines": [{"name": "studio", "online": true, "sessions": [
                {"sid": "a", "title": "Mine", "started_by": "you"},
                {"sid": "b", "title": "Its", "started_by": "claude"},
                {"sid": "c", "title": "Old"},
                {"sid": "d", "title": "Odd", "started_by": 3}]}]}"#,
        )
        .unwrap();
        let rows = &raw.machines[0].sessions;
        let by: Vec<Option<&str>> = rows.iter().map(|s| s.started_by.as_deref()).collect();
        assert_eq!(by, [Some("you"), Some("claude"), None, None], "an odd value keeps its row, unmarked");
        let snap = sb_core::model::normalize(&raw, 1_791_782_300.0);
        let marked: Vec<&str> = snap.sessions().iter().filter(|s| s.by_claude).map(|s| s.sid.as_str()).collect();
        assert_eq!(marked, ["b"]);
    }

    #[test]
    fn a_chat_is_brought_back_once_however_often_it_is_clicked() {
        use super::{BringBack, bring_back};
        use sb_core::{Job, JobKind, JobState};
        use std::collections::HashSet;
        let key = "studio:abc";
        let mut busy: HashSet<String> = HashSet::new();
        let mut jobs: Vec<Job> = Vec::new();
        assert_eq!(bring_back(&busy, &jobs, key), BringBack::Send);
        // the first click's resume is out: the second click of a double click, or a third, sends nothing
        busy.insert(format!("{key}:resume"));
        assert_eq!(bring_back(&busy, &jobs, key), BringBack::Sent);
        assert_eq!(bring_back(&busy, &jobs, "studio:other"), BringBack::Send, "another chat is its own");
        // the server answered with the job: a later click shows that job's tab
        busy.clear();
        jobs.push(Job::new("j1", JobKind::Resume, Some(key.into()), "Studio", "Studio", None, None, 0.));
        assert_eq!(bring_back(&busy, &jobs, key), BringBack::Job("j1".into()));
        jobs[0].state = JobState::Running;
        assert_eq!(bring_back(&busy, &jobs, key), BringBack::Job("j1".into()));
        // another kind of job from the same chat is not a resume of it
        let fresh = vec![Job::new("j2", JobKind::Fresh, Some(key.into()), "Studio", "Studio", None, None, 0.)];
        assert_eq!(bring_back(&busy, &fresh, key), BringBack::Send);
        // once it is over (done or failed), a click may bring it back again
        jobs[0].state = JobState::Error;
        assert_eq!(bring_back(&busy, &jobs, key), BringBack::Send);
    }

    #[test]
    fn a_look_at_keys_keeps_the_servers_report_through_a_hiccup() {
        use sb_core::keys::{Keys, Mode, NodeStatus, Readiness};
        let both = Readiness { keys: Mode::Both, ..Default::default() };
        let node = NodeStatus { keys: true, ..Default::default() };
        let was = Keys { server: Some(both.clone()), node: Some(node.clone()) };
        // A server and a node from before keys: nothing, and so nothing of keys anywhere.
        let none = super::keys_after(&Keys::default(), Some(Ok(None)), None);
        assert!(none.hidden() && none == Keys::default());
        // The server was not asked (not connected yet), or did not answer: its last report stays.
        assert_eq!(super::keys_after(&was, None, Some(node.clone())).server, Some(both.clone()));
        let err = sb_core::CoreError::Bad("no answer".into());
        assert_eq!(super::keys_after(&was, Some(Err(err)), Some(node.clone())).server, Some(both));
        // It answered that it has no keys (an older server was put back): the report goes.
        assert_eq!(super::keys_after(&was, Some(Ok(None)), Some(node)).server, None);
        // The node's answer is always the latest one: a node that stopped answering is no node.
        assert_eq!(super::keys_after(&was, None, None).node, None);
    }

    #[test]
    fn a_finished_jobs_new_chat_is_found_when_its_snapshot_is_late() {
        let s = Duration::from_secs_f32;
        assert_eq!(job_ready_at(Some(s(0.9))), Some(s(1.5)), "there at the first look, as before");
        assert_eq!(job_ready_at(Some(s(2.0))), Some(s(3.0)), "late: the next look has it");
        assert_eq!(job_ready_at(Some(s(11.0))), Some(s(12.0)));
        assert_eq!(job_ready_at(Some(s(19.0))), Some(s(20.0)));
        assert_eq!(job_ready_at(Some(s(25.0))), None, "it does not wait for ever");
        assert_eq!(job_ready_at(None), None);
        assert_eq!(JOB_READY_WAITS.iter().sum::<Duration>(), s(20.0));
    }

    #[test]
    fn a_look_the_server_never_got_is_not_overwritten_by_its_older_one() {
        assert_eq!(look_step(0, 0, 0), LookStep::Take, "nothing changed here: the server's wins");
        assert_eq!(look_step(3, 3, 3), LookStep::Take);
        assert_eq!(look_step(3, 3, 2), LookStep::Send, "the last change never reached the server");
        assert_eq!(look_step(2, 3, 2), LookStep::Send, "changed during the read, not sent yet");
        assert_eq!(look_step(2, 3, 3), LookStep::Keep, "changed and sent during the read");
    }

    /// The 2026-10-12 crash: a callback that hears back from the server (`done`, given `&mut App`) ran while AppState
    /// was still being updated, and the New session sheet's callback updated AppState again. GPUI panics ("cannot
    /// update AppState while it is already being updated") inside a main-thread callout, and the app dies. Every
    /// such callback now runs deferred, after AppState is released.
    #[test]
    fn callbacks_run_after_app_state_is_released() {
        let src = include_str!("state.rs").replace("\r\n", "\n");
        let body = &src[..src.find("#[cfg(test)]\nmod tests").unwrap()];
        let lines: Vec<&str> = body.lines().map(str::trim).collect();
        // A call rustfmt wrapped onto its own line counts when the line before opens the deferred closure.
        let deferred = |i: usize| i > 0 && lines[i - 1].ends_with("cx.defer(move |cx| {");
        let bad: Vec<&str> = lines
            .iter()
            .enumerate()
            .filter(|(_, l)| l.contains("done(") && !l.starts_with("//") && !l.contains("done: impl"))
            .filter(|&(i, l)| {
                !l.contains("cx.defer(move |cx| done(")
                    && !deferred(i)
                    && *l != "done(st, cx);"
                    // Only `call` itself runs `done` inside the update, by design. Anywhere else (the 0.9.16 crash:
                    // account_op deferred, then ran `done` inside `me.update`) a view's callback could update AppState
                    // again and panic.
                    && *l != "let _ = this.update(cx, |s, cx| done(s, res, cx));"
                    // `call_prefs` passes on what `call` gave it. Its callers only change AppState.
                    && !(*l == "done(st, res, cx);" && i > 0 && lines[i - 1] == "if st.prefs_epoch == epoch {")
            })
            .map(|(_, l)| *l)
            .collect();
        assert!(bad.is_empty(), "call these through cx.defer: {bad:#?}");
    }

    #[test]
    fn unchanged_tabs_still_go_once_a_day() {
        let tabs = (vec!["studio:a".to_string()], Vec::new());
        assert!(super::tabs_due(None, &tabs, 1000.0), "the first refresh sends them");
        let sent = (tabs.clone(), 1000.0);
        assert!(!super::tabs_due(Some(&sent), &tabs, 1000.0 + 3600.0), "unchanged within the day: not again");
        assert!(super::tabs_due(Some(&sent), &tabs, 1000.0 + 86400.0), "a day later: again");
        assert!(super::tabs_due(Some(&sent), &(vec!["studio:b".to_string()], Vec::new()), 1001.0), "changed: at once");
        let draft = (tabs.0.clone(), tabs.0.clone());
        assert!(super::tabs_due(Some(&sent), &draft, 1001.0), "something typed: at once");
    }

    fn job(id: &str, kind: super::JobKind, key: Option<&str>) -> super::Job {
        super::Job::new(id, kind, key.map(str::to_string), "Studio", "Studio", None, None, 1000.0)
    }

    #[gpui::test]
    fn a_late_cancel_cannot_remove_a_new_homes_job_or_start_it_now(cx: &mut gpui::TestAppContext) {
        let app = cx.update(super::init_for_test);
        app.update(cx, |a, cx| {
            a.page_core = super::core_for_test(|_| r#"{"ok":true}"#);
            a.jobs.push(job("j", super::JobKind::Stop, Some("studio:a")));
            a.job_now("j", cx);
            assert!(a.busy.contains("job-off:j"));
            a.switch_scope("another".into());
            assert!(!a.busy.contains("job-off:j"));
            a.jobs = vec![job("j", super::JobKind::Stop, Some("studio:a"))];
            a.busy.insert("job-off:j".into());
        });
        cx.run_until_parked();
        app.read_with(cx, |a, _| {
            assert!(a.busy.contains("job-off:j"));
            assert_eq!(a.jobs.len(), 1);
        });
    }

    #[gpui::test]
    fn a_late_poll_cannot_revive_a_cancelled_job(cx: &mut gpui::TestAppContext) {
        let app = cx.update(super::init_for_test);
        app.update(cx, |a, cx| {
            let mut j = job("stop", super::JobKind::Stop, Some("studio:a"));
            j.call_off(super::AppState::now());
            a.jobs.push(j);
            let queued = super::ApiJob { state: Some("queued".into()), ..Default::default() };
            assert_eq!(a.take_job("stop", Ok(queued), cx), None);
            assert_eq!(a.jobs[0].state, super::JobState::Error);
            assert_eq!(a.take_job("stop", Err(super::CoreError::Timeout), cx), None);
        });
    }

    #[gpui::test]
    fn expired_start_restores_with_warning_and_stops_polling(cx: &mut gpui::TestAppContext) {
        let app = cx.update(super::init_for_test);
        app.update(cx, |a, cx| {
            a.settings_path = Some(crate::testdir::path("expired-start").join("settings.json"));
            let draft = crate::sheet::Draft { msg: "keep me".into(), ..Default::default() };
            a.settings.start_drafts.push((a.chat_home(), Some("job".into()), draft));
            a.jobs.push(job("job", super::JobKind::Start, None));
            let expired = super::CoreError::Server { status: 404, message: "not found".into() };
            assert_eq!(a.take_job("job", Err(expired), cx), None);
            a.drop_job("job", false, cx);
            assert!(a.pending_starts().is_empty());
            assert!(a.new_chat_draft().unwrap().uncertain);
        });
    }

    #[gpui::test]
    fn pending_start_follows_its_home_and_job_once(cx: &mut gpui::TestAppContext) {
        let app = cx.update(super::init_for_test);
        app.update(cx, |a, _| {
            let home = a.chat_home();
            a.remember_work("Start", "Chat".into(), serde_json::json!({}), "request");
            a.settings.outstanding[0].draft = Some(crate::sheet::Draft { msg: "hello".into(), ..Default::default() });
            for _ in 0..2 {
                a.track_start_draft("request", &Ok(Some("job".into())));
            }
            assert_eq!(a.pending_starts().len(), 1);
            a.jobs.push(job("job", super::JobKind::Start, None));
            assert!(a.pending_starts().is_empty());
            a.switch_scope("other".into());
            assert!(a.pending_starts().is_empty());
            a.switch_scope(home);
            assert_eq!(a.pending_starts()[0].0, "job");
        });
    }

    #[gpui::test]
    fn refused_start_restores_its_form_after_a_newer_draft(cx: &mut gpui::TestAppContext) {
        let app = cx.update(super::init_for_test);
        app.update(cx, |a, cx| {
            a.settings_path = Some(crate::testdir::path("refused-start").join("settings.json"));
            let draft = crate::sheet::Draft { msg: "first".into(), ..Default::default() };
            a.settings.start_drafts.push((a.chat_home(), Some("start".into()), draft));
            a.jobs.push(job("start", super::JobKind::Start, None));
            let path = a.draft_path().unwrap();
            crate::sheet::Draft { msg: "second".into(), ..Default::default() }.save(&path);
            let failed = super::ApiJob {
                state: Some("error".into()),
                error: Some("Needs permission".into()),
                maybe_sent: Some(false),
                ..Default::default()
            };
            a.take_job("start", Ok(failed), cx);
            assert_eq!(a.new_chat_draft().unwrap().msg, "second");
            crate::sheet::Draft::default().save(&path);
            assert_eq!(a.new_chat_draft().unwrap().msg, "first");
            assert!(a.settings.start_drafts.is_empty());
        });
    }

    #[gpui::test]
    fn matching_toasts_keep_separate_resume_buttons(cx: &mut gpui::TestAppContext) {
        let app = cx.update(super::init_for_test);
        app.update(cx, |a, cx| {
            for sid in ["a", "b", "a"] {
                let act = super::NoticeAct::Resume { machine: "m".into(), sid: sid.into(), title: None };
                a.toast_with("Stopped chat", None, false, Some(act), cx);
            }
            assert_eq!(a.toasts.len(), 2);
            assert_ne!(a.toasts[0].act, a.toasts[1].act);
        });
    }

    #[gpui::test]
    fn a_failed_group_create_only_drops_its_own_waiting_edits(cx: &mut gpui::TestAppContext) {
        use sb_core::groups::{GroupColor, Op};
        let app = cx.update(super::init_for_test);
        app.update(cx, |a, cx| {
            // Make the create fail even when the test runner has a server configured.
            a.core.set_servers(Vec::new());
            a.core.set_discovery(false);
            let id =
                a.group_op(Op::Create { name: "A".into(), color: GroupColor::Blue, members: vec!["a".into()] }, cx);
            a.group_op(Op::Delete { id }, cx);
            a.group_op(Op::Delete { id: "new-other".into() }, cx);
            assert_eq!(a.group_waiting.len(), 2);
        });
        cx.run_until_parked();
        app.update(cx, |a, _| {
            assert!(matches!(a.group_waiting.as_slice(), [Op::Delete { id }] if id == "new-other"));
        });
    }

    #[test]
    fn switches_check_the_ticket_early() {
        use super::{JobKind, first_job_poll};
        for kind in [JobKind::Switch, JobKind::Continue, JobKind::Relaunch] {
            assert_eq!(first_job_poll(kind).as_millis(), 350);
        }
        assert_eq!(first_job_poll(JobKind::Handoff).as_millis(), 1200);
    }

    #[test]
    fn the_same_job_twice_is_followed_once() {
        use super::{JobKind, JobState};
        let mut jobs = Vec::new();
        assert!(super::add_job(&mut jobs, job("j1", JobKind::Resume, Some("studio:a"))));
        assert!(!super::add_job(&mut jobs, job("j1", JobKind::Resume, Some("studio:a"))), "a double click");
        assert_eq!(jobs.len(), 1);
        let done = sb_core::api::ApiJob { state: Some("done".into()), ..Default::default() };
        jobs[0].update(&done, 1010.0);
        assert!(jobs.iter().all(|j| j.state == JobState::Done), "no card is left running");
    }

    #[test]
    fn a_relaunch_lets_go_of_its_terminal_only_once_it_runs() {
        use super::{JobKind, JobState, relaunch_started};
        assert!(!relaunch_started(JobKind::Relaunch, JobState::Queued, JobState::Queued), "waiting for the reply");
        assert!(relaunch_started(JobKind::Relaunch, JobState::Queued, JobState::Running));
        assert!(relaunch_started(JobKind::Relaunch, JobState::Queued, JobState::Done), "done before the next look");
        assert!(!relaunch_started(JobKind::Relaunch, JobState::Queued, JobState::Error), "cancelled: it stays live");
        assert!(!relaunch_started(JobKind::Relaunch, JobState::Running, JobState::Done), "said once");
        assert!(!relaunch_started(JobKind::Resume, JobState::Queued, JobState::Running));
    }

    #[test]
    fn old_acp_defaults_do_not_reuse_another_agents_fields() {
        let dir = crate::testdir::path("sb-last-acp");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("settings.json");
        for current in [false, true] {
            let raw = serde_json::json!({
                "last_chat": ["work", "docs", "antigravity", "other", "chosen", "low"],
                "last_acp_request": current
            });
            std::fs::write(&p, raw.to_string()).unwrap();
            let (_, folder, _, account, model, effort) = super::load_settings(&p).0.last_chat.unwrap();
            assert_eq!(folder, "docs");
            assert_eq!(account.is_some(), current);
            assert_eq!(model, if current { "chosen" } else { "" });
            assert_eq!(effort, if current { "low" } else { "" });
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn settings_that_do_not_parse_are_kept_aside() {
        use super::SettingsTrouble;
        let dir = crate::testdir::path("sb-settings");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("settings.json");
        let text = r#"{"theme": "dark", "tabs": "not a list", "servers": ["http://192.0.2.10:8130"]}"#;
        std::fs::write(&p, text).unwrap();
        let (s, bad) = super::load_settings(&p);
        let Some(SettingsTrouble::Partial(Some(copy))) = bad else { panic!("{bad:?}") };
        assert_eq!(s.theme.as_deref(), Some("dark"), "what still reads is kept");
        assert!(s.tabs.is_empty());
        assert_eq!(s.saved.servers, vec!["http://192.0.2.10:8130".to_string()]);
        assert!(copy.starts_with("settings.json.bad-"), "{copy}");
        assert_eq!(std::fs::read_to_string(dir.join(&copy)).unwrap(), text, "the file as it was");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), text, "and it stays where it is until the next save");
        let (title, sub) = SettingsTrouble::Partial(Some(copy.clone())).words();
        assert_eq!(title, "Some settings couldn't be read");
        assert_eq!(sub, format!("The rest were kept. The old file is saved next to it as {copy}."));
        std::fs::write(&p, r#"{"theme": "light"}"#).unwrap();
        let (s, bad) = super::load_settings(&p);
        assert_eq!(bad, None);
        assert_eq!(s.theme.as_deref(), Some("light"));
        assert_eq!(super::load_settings(&dir.join("missing.json")).1, None, "no file yet is not a problem");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn synced_appearance_does_not_replace_lost_settings(cx: &mut gpui::TestAppContext) {
        let app = cx.update(super::init_for_test);
        let dir = crate::testdir::path("appearance-lost");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("settings.json");
        std::fs::write(&p, b"{").unwrap();
        let (settings, trouble) = super::load_settings(&p);
        assert!(matches!(trouble, Some(super::SettingsTrouble::Lost(_))));
        app.update(cx, |a, _| {
            a.settings_path = Some(p.clone());
            a.settings = settings;
            let look = sb_core::term::scheme::Appearance { term: Some(Default::default()), ..Default::default() };
            assert!(a.take_appearance(&look));
        });
        crate::save::wait(Duration::from_secs(20));
        assert!(!p.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn projects_first_respects_existing_grouping() {
        let old: super::Settings = serde_json::from_str("{}").unwrap();
        assert!(old.group_by_project);
        let chosen: super::Settings = serde_json::from_str(r#"{"group_by_project":false}"#).unwrap();
        assert!(!chosen.group_by_project);
    }

    #[test]
    fn a_settings_file_of_zeros_goes_back_to_the_last_save() {
        use super::{Settings, SettingsTrouble, load_settings};
        let write_settings = |p: &std::path::Path, s: &Settings, asked: bool| {
            super::write_settings(p, s, asked);
            crate::save::wait(std::time::Duration::from_secs(20));
        };
        let dir = crate::testdir::path("sb-settings-zeros");
        let p = dir.join("settings.json");
        let mut s = Settings { theme: Some("dark".into()), ..Settings::default() };
        s.shut = vec!["studio".into(), "tower".into()];
        write_settings(&p, &s, true);
        s.shut = vec!["studio".into()];
        write_settings(&p, &s, false);
        // as a power cut leaves it
        std::fs::write(&p, [0u8; 439]).unwrap();
        let (got, trouble) = load_settings(&p);
        let Some(SettingsTrouble::Recovered(Some(kept))) = trouble else { panic!("{trouble:?}") };
        assert_eq!(std::fs::read(dir.join(&kept)).unwrap(), [0u8; 439]);
        assert_eq!(got.theme.as_deref(), Some("dark"));
        assert_eq!(got.shut, ["studio"], "what was taken out before the last save does not come back");
        assert_eq!(load_settings(&p).1, None, "the file is whole again");

        // with no copy: the defaults, which nothing the app does by itself writes down
        std::fs::write(&p, r#"{"theme": "da"#).unwrap();
        std::fs::remove_file(dir.join("settings.json.bak")).unwrap();
        let (got, trouble) = load_settings(&p);
        assert!(matches!(trouble, Some(SettingsTrouble::Lost(Some(_)))), "{trouble:?}");
        assert_eq!(got.theme, None);
        write_settings(&p, &got, false);
        assert!(!p.exists(), "the defaults are not saved as if they had been chosen");
        assert!(matches!(load_settings(&p).1, Some(SettingsTrouble::Lost(_))), "and it is still known to be lost");
        // until the user changes a setting
        write_settings(&p, &Settings { theme: Some("light".into()), ..Settings::default() }, true);
        let (got, trouble) = load_settings(&p);
        assert_eq!((got.theme.as_deref(), trouble), (Some("light"), None));
        write_settings(&p, &got, false);
        assert!(p.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn closing_a_tab_stops_its_chat_only_when_asked_to() {
        use super::tab_close_stops;
        assert!(!tab_close_stops(None), "never set: the chat keeps running");
        assert!(!tab_close_stops(Some(false)));
        assert!(tab_close_stops(Some(true)));
        let s: super::Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.close_stops, None, "settings saved by an older version");
    }

    #[test]
    fn opening_a_chat_calls_off_only_the_stop_from_closing_its_tab() {
        use super::{JobKind, stops_from_close};
        let jobs = vec![job("j1", JobKind::Stop, Some("studio:a")), job("j2", JobKind::Stop, Some("studio:a"))];
        let from_close: std::collections::HashSet<String> = ["j1".to_string()].into();
        assert_eq!(stops_from_close(&jobs, &from_close, "studio:a"), vec!["j1".to_string()]);
        assert!(stops_from_close(&jobs, &Default::default(), "studio:a").is_empty(), "one from the board stays");
        assert!(stops_from_close(&jobs, &from_close, "studio:b").is_empty());
    }

    #[test]
    fn a_refresh_that_left_before_a_rename_is_read_again() {
        assert!(!super::overtaken(3, 3));
        assert!(super::overtaken(3, 4), "renamed while it was on its way: it has the old name");
    }

    #[test]
    fn a_notification_for_a_chat_that_is_gone_selects_nothing() {
        use super::{JobKind, tag_chat};
        let known = |k: &str| k == "studio:a" || k == "studio:b";
        let mut jobs = vec![job("j1", JobKind::Resume, Some("studio:a")), job("j2", JobKind::Stop, Some("studio:z"))];
        assert_eq!(tag_chat("studio:a", &jobs, known).as_deref(), Some("studio:a"));
        assert_eq!(tag_chat("studio:gone", &jobs, known), None);
        assert_eq!(tag_chat("job:j1", &jobs, known).as_deref(), Some("studio:a"), "the chat it came from");
        jobs[0].new_machine = Some("studio".into());
        jobs[0].new_sid = Some("b".into());
        assert_eq!(tag_chat("job:j1", &jobs, known).as_deref(), Some("studio:b"), "the chat it made");
        assert_eq!(tag_chat("job:j2", &jobs, known), None, "its chat was removed");
        assert_eq!(tag_chat("job:j9", &jobs, known), None);
    }
}

#[cfg(test)]
mod list_tests {
    use super::*;
    use gpui::TestAppContext;
    use sb_core::accounts::{Account, OnMachine, State};

    fn work(folders: &[&str]) -> Account {
        let mut a = crate::accounts::blank("work");
        let folders = folders.iter().map(|f| f.to_string()).collect();
        a.machines =
            vec![OnMachine { machine: "studio".into(), label: "Studio".into(), state: State::SignedIn, folders }];
        a
    }

    fn key() -> (String, String) {
        ("studio".into(), "work".into())
    }

    #[gpui::test]
    fn two_folders_untied_quickly_are_both_untied(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, cx| {
            // the answer to the first is not in, so the list still shows both
            let a = work(&["/a", "/b", "/c"]);
            s.untie_folder(&a, "/a", cx);
            s.untie_folder(&a, "/b", cx);
            assert_eq!(s.ties[&key()].list, ListSave { want: vec!["/c".into()], sent: vec!["/b".into(), "/c".into()] });
            s.ties_answered(key(), true, cx);
            assert_eq!(s.ties[&key()].list, ListSave::new(vec!["/c".into()]), "the second goes out now");
            s.ties_answered(key(), true, cx);

            // saved, and the list on screen is still the old one
            s.tie_folder(&a, "studio", "/d", cx);
            assert_eq!(s.ties[&key()].list.want, ["/c", "/d"]);
            s.ties_answered(key(), true, cx);

            // shown: from here on the list counts again
            assert_eq!(s.with_ties(&work(&["/d", "/c"])).folders_on("studio"), ["/d", "/c"]);
            assert!(s.ties.is_empty());
        });
    }

    #[gpui::test]
    fn a_change_to_tied_folders_that_fails_puts_the_list_back(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        let a = work(&["/a", "/b"]);
        app.update(cx, |s, cx| {
            s.untie_folder(&a, "/a", cx);
            s.untie_folder(&a, "/b", cx);
        });
        // there is no server in a test, so it fails
        cx.run_until_parked();
        app.update(cx, |s, _| {
            assert!(s.acct_err.is_some());
            assert_eq!(s.with_ties(&a).folders_on("studio"), ["/a", "/b"]);
        });
    }

    /// A board with one chat that waits, and what the server says is news about it.
    fn waiting(alerts: serde_json::Value) -> Snapshot {
        let raw = serde_json::json!({"alerts": alerts, "machines": [{"name": "studio", "label": "Studio", "online": true,
            "sessions": [{"sid": "a", "title": "One", "kind": "background", "status": "waiting", "activity": "needs",
                "active": AppState::now() - 60.}]}]});
        sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), AppState::now())
    }

    #[gpui::test]
    fn setup_requests_and_questions_end_at_a_home_change(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, cx| {
            s.setup_again("studio".into(), Agent::Codex, Op::Install, true, cx);
            s.setup_check("studio".into(), Agent::Codex, cx);
            s.setup_question(SetupAsk {
                machine: "desk".into(),
                agent: Agent::Codex,
                op: Op::Update,
                why: "Still running".into(),
            });
            assert!(s.setup_opening("studio", Agent::Codex));
            s.switch_scope("another".into());
            assert!(s.agy_busy.is_empty() && s.setup_asked.is_empty());
        });
        cx.run_until_parked();
        app.read_with(cx, |s, _| assert!(s.setup_said.is_empty() && s.test_setup.is_empty()));
    }

    #[gpui::test]
    fn old_account_change_cannot_hold_or_unlock_the_new_home(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, cx| {
            s.account_op(serde_json::json!({"op":"list"}), cx, |_, _| {});
            assert_eq!(s.acct_busy, 1);
            s.switch_scope("another".into());
            assert_eq!(s.acct_busy, 0);
            s.acct_busy = 1;
        });
        cx.run_until_parked();
        app.read_with(cx, |s, _| assert_eq!(s.acct_busy, 1));
    }

    #[gpui::test]
    fn check_again_reads_both_details_and_retires_old_reads(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, cx| {
            s.accounts_list = Some(Default::default());
            s.acct_usage.insert("work".into(), Default::default());
            s.acct_budget.insert("work".into(), Default::default());
            s.recheck_accounts(Some("work".into()), cx);
            assert!(s.checking_accounts() && s.accounts_loading);
            assert_eq!(s.detail_pending, 2);
            let first = s.detail_read;
            s.recheck_accounts(Some("work".into()), cx);
            assert_ne!(first, s.detail_read);
            assert_eq!(s.detail_pending, 2);
            s.switch_scope("another".into());
            assert!(!s.checking_accounts());
            assert!(s.accounts_list.is_none() && s.acct_budget.is_empty() && s.acct_usage.is_empty());
            assert_eq!(s.accounts_at, 0.);
            s.recheck_accounts(Some(sb_core::accounts::DEFAULT_ID.into()), cx);
            assert!(s.usage_loading);
        });
    }

    #[gpui::test]
    fn refresh_supersedes_panel_data_and_errors(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, cx| {
            s.load_usage(cx);
            let read = s.usage_seq;
            s.refresh_usage(cx);
            let fresh = sb_core::api::ApiUsage { now: Some(20.), ..Default::default() };
            s.usage = Some(fresh.clone());
            s.usage_asking = false;
            s.usage_read(read, false, Ok(Default::default()), cx);
            s.usage_read(read, false, Err(CoreError::Timeout), cx);
            assert_eq!(s.usage, Some(fresh));
            assert!(s.usage_error.is_none() && !s.usage_loading);
        });
    }

    #[gpui::test]
    fn quick_unstar_survives_a_late_board_while_saving(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, cx| {
            s.snap = waiting(serde_json::Value::Null);
            s.star("studio:a", true, cx);
            s.star("studio:a", false, cx);
            assert_eq!(s.star_pending.get("studio:a"), Some(&false));
            s.apply_stars(AppState::now() + 2.);
            s.snap.machines[0].sessions[0].star = true;
            s.apply_stars(AppState::now() + 3.);
            assert!(!s.snap.session("studio:a").unwrap().star);
        });
    }

    #[test]
    fn a_stand_in_cannot_confirm_a_lost_permission_answer() {
        let mut board = waiting(serde_json::Value::Null);
        assert!(ReviewWait::full_refresh(&board));
        board.away = Some(Default::default());
        assert!(!ReviewWait::full_refresh(&board));
    }

    #[gpui::test]
    fn dismissal_requires_the_same_home_and_one_unchanged_alert(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, _| {
            let old = sb_core::api::ApiAlert { id: "first".into(), ..Default::default() };
            s.snap.alerts = Some(vec![old.clone()]);
            assert!(s.current_alert(&s.chat_home(), &old));
            assert!(!s.current_alert("another home", &old));
            s.snap.alerts = Some(vec![old.clone(), old.clone()]);
            assert!(!s.current_alert(&s.chat_home(), &old));
            s.snap.alerts = Some(vec![sb_core::api::ApiAlert { id: "second".into(), ..old.clone() }]);
            assert!(!s.current_alert(&s.chat_home(), &old));
        });
    }

    #[gpui::test]
    fn countdown_finds_the_last_visible_warm_chat_and_stops_at_expiry(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, _| {
            s.snap = waiting(serde_json::Value::Null);
            s.synced = 0.;
            let rows = &mut s.snap.machines[0].sessions;
            let mut warm = rows[0].clone();
            warm.key = "studio:last".into();
            warm.activity = sb_core::model::Activity::Quiet;
            warm.cache = sb_core::model::Cache::Warm;
            warm.cache_until = 101.;
            rows.resize(99, rows[0].clone());
            rows.push(warm);
            assert!(s.counts_seconds(100.));
            assert!(!s.counts_seconds(101.));
            s.hidden.insert("studio:last".into(), 100.);
            assert!(!s.counts_seconds(100.));
        });
    }

    #[gpui::test]
    fn expiry_keeps_the_hovered_toast_and_parks_the_others_once(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, cx| {
            s.snap = waiting(serde_json::Value::Null);
            s.live = false;
            s.settings_path = None;
            s.settings.notices.clear();
            s.toasts.clear();
            for title in ["first", "hovered", "last"] {
                s.toast(title, None, false, cx);
                s.toasts.last_mut().unwrap().until = 0.;
            }
            s.toast_hover = Some(s.toasts[1].id);
            s.tick(cx);
            s.tick(cx);
            assert_eq!(s.toasts.len(), 1);
            assert_eq!(s.toasts[0].title, "hovered");
            let titles: Vec<_> = s.settings.notices.iter().map(|n| n.title.as_str()).collect();
            assert_eq!(titles, ["last", "first"]);
        });
    }

    #[gpui::test]
    fn consecutive_questions_have_distinct_spells(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, cx| {
            s.snap = waiting(serde_json::Value::Null);
            for stamp in ["one", "two", "two"] {
                let mut ask = sb_core::ask::Ask::open(None);
                ask.at = stamp.into();
                s.snap.machines[0].sessions[0].ask = Some(ask);
                s.notify_needs(cx);
                assert_eq!(s.notified["studio:a"].1.as_deref(), Some(stamp));
            }
        });
    }

    #[gpui::test]
    fn waiting_spells_follow_a_large_board_through_reordering_and_removal(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, cx| {
            s.snap = waiting(serde_json::Value::Null);
            let row = s.snap.machines[0].sessions[0].clone();
            s.snap.machines[0].sessions = (0..1000)
                .map(|i| {
                    let mut chat = row.clone();
                    chat.sid = i.to_string();
                    chat.key = format!("studio:{i}");
                    chat
                })
                .collect();
            s.notify_needs(cx);
            assert_eq!(s.notified.len(), 1000);
            s.snap.machines[0].sessions.reverse();
            s.snap.machines[0].sessions.truncate(500);
            s.notify_needs(cx);
            assert_eq!(s.notified.len(), 500);
            assert!(s.notified.contains_key("studio:999"));
            assert!(!s.notified.contains_key("studio:0"));
        });
    }

    #[gpui::test]
    fn only_the_same_relaunch_can_reuse_the_receipt(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, _| {
            let id = s.retry_id("a", serde_json::json!("one")).unwrap();
            assert_eq!(s.retry_id("a", serde_json::json!("one")).unwrap(), id);
            assert!(s.retry_id("a", serde_json::json!("two")).is_none());
            assert_ne!(s.retry_id("a", serde_json::json!("two")).unwrap(), id);
            let choice = serde_json::json!(["fresh", true]);
            let queue = later_busy("q-1");
            let first = serde_json::json!([{"op":"retry","id":"q-1"}, 10]);
            let token = s.retry_id(&queue, first.clone()).unwrap();
            assert_eq!(s.retry_id(&queue, first).unwrap(), token);
            assert!(s.retry_id(&queue, serde_json::json!([{"op":"retry","id":"q-1"}, 11])).is_none());
            let prep = s.retry_id("prep:desk", choice.clone()).unwrap();
            s.finish_retry("prep:desk", "stale");
            assert_eq!(s.retry_id("prep:desk", choice.clone()).unwrap(), prep);
            s.finish_retry("prep:desk", &prep);
            assert_ne!(s.retry_id("prep:desk", choice.clone()).unwrap(), prep);
            let home = s.chat_home();
            let saved = s.retry_id("schedule:new", choice.clone()).unwrap();
            s.switch_scope("Work".into());
            assert_ne!(s.retry_id("schedule:new", choice.clone()).unwrap(), saved);
            s.switch_scope(home);
            assert_eq!(s.retry_id("schedule:new", choice.clone()).unwrap(), saved);
            let wake = s.retry_id("wake:a", choice.clone()).unwrap();
            assert_eq!(s.retry_id("wake:a", choice.clone()).unwrap(), wake);
            s.retry_ids.get_mut("wake:a").unwrap().2 -= std::time::Duration::from_secs(900);
            assert!(s.retry_id("wake:a", choice).is_none());
        });
    }

    #[test]
    fn clearing_history_rejects_a_late_read_of_the_same_key() {
        let mut cache = HashMap::new();
        let old = cache.entry("chat").or_insert_with(ThreadView::default).entry.clone();
        cache.clear();
        let next = cache.entry("chat").or_default();
        next.loading = true;
        assert!(!next.finish_read(&old));
        assert!(next.loading);
        let fresh = next.entry.clone();
        assert!(next.finish_read(&fresh));
        assert!(!next.loading);
    }

    #[test]
    fn history_keeps_the_current_chat_and_pending_reads() {
        let mut cache = HashMap::new();
        for i in 0..200 {
            let key = i.to_string();
            cache.insert(key.clone(), ThreadView { at: i as f64, loading: i == 0, ..Default::default() });
            trim_threads(&mut cache, &key);
        }
        assert_eq!(cache.len(), THREAD_CACHE);
        assert!(cache.contains_key("0") && cache.contains_key("199"));
        assert!(!cache.contains_key("1"));
    }

    #[test]
    fn a_minimized_window_cannot_silence_alerts() {
        assert!(!AppState::in_front(true, false));
        assert!(!AppState::in_front(false, true));
        assert!(AppState::in_front(true, true));
    }

    #[test]
    fn closing_to_the_tray_is_opt_in_and_preserves_muting() {
        let mut settings = Settings::default();
        assert!(!settings.background_alerts);
        settings.notify = Some(false);
        settings.background_alerts = true;
        let saved = serde_json::to_vec(&settings).unwrap();
        let restored: Settings = serde_json::from_slice(&saved).unwrap();
        assert!(restored.background_alerts);
        assert_eq!(restored.notify, Some(false));
    }

    #[gpui::test]
    fn hidden_notifications_never_use_chat_text(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, _| {
            for hide in [true, false] {
                s.prefs = Some(sb_core::api::ApiPrefs { hide_alert_text: Some(hide), ..Default::default() });
                assert_eq!(s.notification_text("draft", "hidden"), if hide { "hidden" } else { "draft" });
            }
        });
    }

    #[gpui::test]
    fn a_new_hold_is_news_on_the_first_server_list_after_local_checks(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, cx| {
            s.needs = Some(Default::default());
            s.snap = waiting(serde_json::json!([]));
            s.snap.machines[0].sessions[0].activity = sb_core::model::Activity::Held;
            s.prefs = Some(
                serde_json::from_value(serde_json::json!({
                    "notify": [{"key": "ask", "label": "Questions", "on": true}]
                }))
                .unwrap(),
            );
            s.notify_alerts(cx);
            assert!(s.asks_from);
            assert!(s.needs.as_ref().is_some_and(|previous| previous.is_empty()));
            s.notify_needs(cx);
            assert!(s.notified.contains_key("studio:a"));
        });
    }

    #[gpui::test]
    fn questions_come_from_the_server_only_while_it_lists_them(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, cx| {
            let mut look = |s: &mut AppState, alerts, asks: Option<bool>| {
                s.snap = waiting(alerts);
                s.prefs = asks.map(|on| {
                    serde_json::from_value(
                        serde_json::json!({"notify": [{"key": "ask", "label": "Questions", "on": on}]}),
                    )
                    .unwrap()
                });
                s.notify_alerts(cx);
                s.notify_needs(cx);
                (s.asks_from, s.needs.as_ref().map_or(0, |n| n.len()))
            };
            let list = serde_json::json!([{"id": "1", "machine": "studio", "sid": "a", "where": "Studio"}]);
            assert_eq!(look(s, serde_json::Value::Null, Some(true)), (false, 1), "an older server");
            assert_eq!(look(s, list.clone(), None), (false, 1), "nobody knows yet what the server lists");
            assert_eq!(
                look(s, serde_json::json!([]), Some(false)),
                (false, 1),
                "the phones' switch for questions is off"
            );
            assert_eq!(look(s, list, Some(true)), (true, 0), "the server's list, and no second one beside it");
            assert_eq!(look(s, serde_json::Value::Null, Some(true)), (false, 1), "the home computer is away");
            assert_eq!(look(s, serde_json::json!([]), Some(true)), (true, 0), "back, and not listed yet");
            assert!(s.alerts.heard().contains("studio:a"));
        });
    }

    #[gpui::test]
    fn late_activity_reply_cannot_undo_a_newer_read(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, cx| {
            let feed = |read| {
                serde_json::from_value(serde_json::json!({
                    "unread": if read { 0 } else { 1 },
                    "items":[{"id":"a","kind":"ask","title":"Test","text":"Run?","tone":"info",
                        "machine":"m","sid":"s","read":read}]
                }))
                .unwrap()
            };
            s.snap.activity = feed(true);
            s.activity_op(serde_json::json!({"op":"unread","id":"a"}), cx);
            let earlier = s.edits;
            s.activity_op(serde_json::json!({"op":"read","id":"a"}), cx);
            s.activity_reply(earlier, feed(false));
            assert_eq!(s.snap.activity.unread, 0);
            assert_eq!(s.snap.activity.items[0].chat_key().as_deref(), Some("m:s"));
            s.activity_reply(s.edits, feed(false));
            assert_eq!(s.snap.activity.unread, 1);
        });
    }

    #[gpui::test]
    fn losing_and_recovering_home_updates_the_last_seen_notice(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, _| {
            for last in [Some(990.), Some(500.), None, Some(1200.)] {
                s.snap.away = Some(sb_core::api::ApiAway {
                    home: Some(sb_core::api::ApiAwayHome { last_seen: last, ..Default::default() }),
                    ..Default::default()
                });
                let words = s.away().unwrap().home_status(1000.);
                assert!(words.contains("asleep"));
                assert_eq!(words.contains("Last seen"), last.is_some_and(|n| n <= 1000.));
                assert!(s.away_reason().is_some());
                s.snap.away = None;
                assert!(s.away_reason().is_none());
            }
        });
    }

    #[gpui::test]
    fn sub_chats_do_not_notify_on_desktop_unless_sub_notify_is_on(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, cx| {
            let mk = |sub_notify: Option<bool>| {
                let raw = serde_json::json!({
                    "prefs": {"sub_notify": sub_notify},
                    "machines": [{"name": "studio", "label": "Studio", "online": true, "sessions": [
                        {"sid": "p1", "title": "Parent", "kind": "background", "status": "idle", "activity": "quiet",
                         "active": AppState::now() - 60.},
                        {"sid": "c1", "title": "Sub", "kind": "background", "status": "waiting", "activity": "needs",
                         "active": AppState::now() - 60., "parent": {"machine": "studio", "sid": "p1"}}
                    ]}]
                });
                sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), AppState::now())
            };
            s.snap = mk(None);
            s.prefs = None;
            s.notify_needs(cx);
            assert_eq!(s.needs.as_ref().map_or(0, |n| n.len()), 0, "sub-chat ignored by default");
            s.live = true;
            assert_eq!(crate::status_item::waiting(s, AppState::now()).count(), 0);
            s.snap = mk(Some(false));
            s.prefs = Some(serde_json::from_str(r#"{"sub_notify": false}"#).unwrap());
            s.notify_needs(cx);
            assert_eq!(s.needs.as_ref().map_or(0, |n| n.len()), 0, "still ignored when off");
            s.snap = mk(Some(true));
            s.prefs = Some(serde_json::from_str(r#"{"sub_notify": true}"#).unwrap());
            s.notify_needs(cx);
            assert_eq!(s.needs.as_ref().map_or(0, |n| n.len()), 1, "notifies when turned on");
            assert_eq!(crate::status_item::waiting(s, AppState::now()).collect::<Vec<_>>(), ["studio:c1"]);
            for chat in &mut s.snap.machines[0].sessions {
                chat.stale = true;
            }
            assert_eq!(crate::status_item::waiting(s, AppState::now()).collect::<Vec<_>>(), ["studio:c1"]);
            s.notify_needs(cx);
            assert!(s.needs.as_ref().unwrap().contains("studio:c1"));
            s.live = false;
            assert_eq!(crate::status_item::waiting(s, AppState::now()).count(), 0);
        });
    }

    #[gpui::test]
    fn old_server_never_receives_a_move_preview(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, cx| {
            s.snap = waiting(serde_json::json!([]));
            s.continue_on("studio:a", "laptop", cx);
            assert!(s.move_ask.is_none());
            assert!(s.busy.is_empty());
        });
    }

    #[gpui::test]
    fn enter_cannot_submit_move_before_preview_finishes(cx: &mut TestAppContext) {
        let app = cx.update(init_for_test);
        app.update(cx, |s, cx| {
            let ask = MoveAsk {
                key: "studio:a".into(),
                to: "laptop".into(),
                src_label: "Studio".into(),
                dst_label: "Laptop".into(),
                title: "Lights".into(),
                preview: None,
                mode: "summary".into(),
                carry_work: false,
                allow_ignored: Vec::new(),
                request_id: "move-req-1234".into(),
            };
            assert!(!ask.accepts("earlier-dialog"));
            assert!(ask.accepts("move-req-1234"));
            assert!(!ask.can_send(), "pending preview must block send");
            s.move_ask = Some(ask);
            s.toggle_move_work(cx);
            assert!(!s.move_ask.as_ref().unwrap().carry_work, "cannot toggle carry_work before preview allows it");
            s.confirm_move(cx);
            assert!(s.move_ask.is_some(), "confirm_move (Enter) must not submit before preview finishes");
            let blocked: sb_core::handover::Preview = serde_json::from_value(serde_json::json!({
                "ok": true,
                "choices": [
                    {"mode": "summary", "title": "Send a summary", "detail": "x", "available": false, "reason": "Offline"},
                    {"mode": "whole", "title": "Send the whole chat", "detail": "x", "available": false, "reason": "Offline"}
                ]
            })).unwrap();
            s.move_ask.as_mut().unwrap().preview = Some(Ok(blocked));
            assert!(!s.move_ask.as_ref().unwrap().can_send());
            s.confirm_move(cx);
            assert!(s.move_ask.is_some(), "blocked preview must keep dialog open");
            let ready: sb_core::handover::Preview = serde_json::from_value(serde_json::json!({
                "ok": true,
                "choices": [
                    {"mode": "summary", "title": "Send a summary", "detail": "x", "available": true},
                    {"mode": "whole", "title": "Send the whole chat", "detail": "x", "available": true}
                ],
                "work": {"supported": true, "can_carry": true, "dirty": true, "included_ignored": ["auto.cache"], "ignored_files": ["local.cache"], "counts": {"staged": 1, "unstaged": 1, "untracked": 0}}
            })).unwrap();
            s.move_ask.as_mut().unwrap().preview = Some(Ok(ready));
            assert!(s.move_ask.as_ref().unwrap().can_send());
            s.toggle_move_work(cx);
            assert!(s.move_ask.as_ref().unwrap().carry_work, "carry_work toggles on when preview allows it");
            s.toggle_ignored("other", cx);
            s.toggle_ignored("local.cache", cx);
            assert_eq!(s.move_ask.as_ref().unwrap().allow_ignored, ["auto.cache", "local.cache"]);
            s.toggle_move_work(cx);
            assert!(s.move_ask.as_ref().unwrap().allow_ignored.is_empty());
            assert!(!s.move_ask.as_ref().unwrap().carry_work);
            s.move_ask.as_mut().unwrap().preview = Some(Err("older server".into()));
            assert!(s.move_ask.as_ref().unwrap().can_send());
        });
    }
}

// Ask the OS whether this literal address can be a local source. No DNS,
// packets or running server needed, even when the saved address is on the LAN.
fn home_address(addr: &str, local: &str, owns: impl FnOnce(std::net::IpAddr) -> bool) -> bool {
    if addr == local {
        return true;
    }
    let Some(port) = local.strip_prefix("http://localhost:") else { return false };
    let Some(host) = addr.strip_prefix("http://").and_then(|a| a.strip_suffix(&format!(":{port}"))) else {
        return false;
    };
    let host = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    let Ok(ip) = host.parse::<std::net::IpAddr>() else { return false };
    let ip = ip.to_canonical();
    !ip.is_unspecified() && !ip.is_multicast() && ip != std::net::Ipv4Addr::BROADCAST && (ip.is_loopback() || owns(ip))
}

fn owns_address(ip: std::net::IpAddr) -> bool {
    std::net::UdpSocket::bind((ip, 0)).is_ok()
}

pub(crate) fn installed_home(addr: &str) -> bool {
    use sb_core::hostsetup::{Os, app_dir, local_url};
    let Some(base) = std::env::var_os(if cfg!(windows) { "LOCALAPPDATA" } else { "HOME" }) else { return false };
    app_dir(Os::this(), base.as_ref()).join("server/server.py").is_file()
        && home_address(addr, &local_url(), owns_address)
}

#[test]
fn clean_home_address() {
    let local = "http://localhost:21213";
    let here = |addr| home_address(addr, local, |ip| ip.to_string() == "192.0.2.10");
    assert!(here("http://192.0.2.10:21213"));
    assert!(here("http://[::1]:21213"));
    assert!(here("http://127.0.0.1:21213"));
    assert!(!here("http://192.0.2.11:21213"));
    assert!(!here("http://192.0.2.10:21214"));
    assert!(!here("http://other:21213"));
    assert!(!home_address("http://0.0.0.0:21213", local, |_| true));
}

fn home_control(
    os: sb_core::hostsetup::Os,
    base: &std::path::Path,
    addr: &str,
    local: &str,
) -> Option<std::path::PathBuf> {
    use sb_core::hostsetup::{Os, app_dir, has_command};
    if !home_address(addr, local, owns_address)
        || !base.is_absolute()
        || !app_dir(os, base).join("server/server.py").is_file()
    {
        return None;
    }
    match os {
        Os::Windows => Some(base.join("Switchboard/switchboard.ps1")).filter(|p| p.is_file()),
        Os::Mac if has_command(base) => Some(base.join(".local/bin/switchboard")),
        _ => None,
    }
}

/// Looks again for a while: just after a restart a server can need longer than the command that starts it.
fn answers(within: std::time::Duration, mut look: impl FnMut() -> bool) -> bool {
    let end = std::time::Instant::now() + within;
    loop {
        if look() {
            return true;
        }
        if std::time::Instant::now() >= end {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

#[test]
fn a_slow_home_server_gets_time_to_answer() {
    use std::time::Duration;
    let mut looks = 0;
    assert!(answers(Duration::from_secs(20), || {
        looks += 1;
        looks == 3
    }));
    assert_eq!(looks, 3);
    assert!(!answers(Duration::ZERO, || false));
}

/// The app reads what the start command prints until it ends. A started program that kept that output open would
/// leave the button on Starting… for good, so the real command runs here with a program that goes on.
#[cfg(target_os = "macos")]
#[test]
fn starting_a_home_does_not_wait_for_what_it_started() {
    use std::os::unix::fs::PermissionsExt;
    let home = std::env::temp_dir().join(format!("home-start-{}", std::process::id()));
    let bin = home.join(".local/bin");
    std::fs::create_dir_all(home.join(".local/share/switchboard/app")).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    let write = |name: &str, text: &str| {
        std::fs::write(bin.join(name), text).unwrap();
        std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    write("switchboard", include_str!("../../../../scripts/install/switchboard"));
    write("switchboard-hub", "#!/bin/sh\necho up\nexec sleep 60\n");
    let started = std::time::Instant::now();
    let out = sb_core::quiet::command(bin.join("switchboard"))
        .arg("start")
        .env("HOME", &home)
        .envs([("SWITCHBOARD_PORT", "1"), ("SWITCHBOARD_DOWNLOADS_PORT", "1"), ("SWITCHBOARD_HUB_PORT", "1")])
        .env("SWITCHBOARD_HUB_URL", "http://127.0.0.1:1")
        .output()
        .unwrap();
    let took = started.elapsed();
    let pid = std::fs::read_to_string(home.join(".local/share/switchboard/run/hub.pid")).unwrap();
    let ended = sb_core::quiet::command("kill").arg(pid.trim()).status().unwrap();
    std::fs::remove_dir_all(&home).unwrap();
    assert!(out.status.success());
    assert!(ended.success(), "the program was still running");
    assert!(took < std::time::Duration::from_secs(45), "{took:?}");
}

impl AppState {
    pub fn local_control(&self) -> Option<std::path::PathBuf> {
        use sb_core::hostsetup::{Os, local_url};
        let base = std::env::var_os(if cfg!(windows) { "LOCALAPPDATA" } else { "HOME" })?;
        // A failed probe clears the current address. The saved order still identifies this home.
        let addr = self.core.server().or_else(|| self.core.servers().into_iter().next())?;
        home_control(Os::this(), base.as_ref(), &addr, &local_url())
    }

    pub fn start_home(&mut self, cx: &mut Context<Self>) {
        if self.home_start == Some(true) {
            return;
        }
        let Some(path) = self.local_control() else { return };
        self.home_start = Some(true);
        cx.notify();
        let epoch = self.prefs_epoch;
        cx.spawn(async move |this, cx| {
            let ok = cx
                .background_executor()
                .spawn(async move {
                    let mut cmd = if cfg!(windows) {
                        let mut ps = sb_core::quiet::command("powershell.exe");
                        ps.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]).arg(path);
                        ps
                    } else {
                        sb_core::quiet::command(path)
                    };
                    // (what it starts writes to its own log, so the output ends with the command)
                    cmd.arg("start").output().is_ok_and(|o| o.status.success())
                        && answers(std::time::Duration::from_secs(20), || {
                            sb_core::net::installed_summary(sb_core::ports::here()[0]).is_some()
                        })
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if epoch == s.prefs_epoch {
                    s.home_start = if ok { None } else { Some(false) };
                    s.refresh(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[test]
fn home_control_requires_matching_install_and_port() {
    use sb_core::hostsetup::Os;
    let base = std::env::temp_dir().join(format!("home-control-{}", std::process::id()));
    std::fs::create_dir(&base).unwrap();
    let local = "http://localhost:21213";
    for os in [Os::Windows, Os::Mac] {
        let server = sb_core::hostsetup::app_dir(os, &base).join("server/server.py");
        std::fs::create_dir_all(server.parent().unwrap()).unwrap();
        std::fs::write(server, "").unwrap();
        assert!(home_control(os, &base, local, local).is_none());
        let file = base.join(if os == Os::Windows { "Switchboard/switchboard.ps1" } else { ".local/bin/switchboard" });
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "#!/bin/sh").unwrap();
        assert_eq!(home_control(os, &base, local, local), Some(file));
        assert!(home_control(os, &base, "http://localhost:21214", local).is_none());
        assert!(home_control(os, &base, "http://elsewhere:21213", local).is_none());
    }
    std::fs::remove_dir_all(base).unwrap();
}
