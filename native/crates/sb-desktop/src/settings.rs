//! Settings (Cmd+Comma): Appearance (light, system or dark), Terminal (scheme, text size, cursor, blink), Chats
//! (who writes summaries, saved setups, when an idle chat is stopped), Machines (rename, reorder, remove, add one over SSH or with Add a machine) with
//! a page for each machine (its Claude folder, picked by browsing it; its versions; what Auto may count on it for; its
//! MCP servers, each one a click from the library), Library (settings_library.rs), Notifications and the Chrome
//! machine. Most of it lives on the server, so every device agrees; what is kept on this computer alone (the default
//! terminal, the terminal's text size, Stop a chat when its tab closes, this computer's notifications, the server's
//! addresses) says "This computer only".

use crate::ui::ControlName;
use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, prelude::*, px, relative,
};
use gpui_base::input::{InputEvent, InputState, TextareaState};
use sb_core::api::{ApiCapsView, ApiMachineRow, ApiMachines, ApiMcp, ApiPrefs, ApiRootDirs, ApiSetup};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

#[path = "settings_agents.rs"]
pub(crate) mod agents_ui;
#[path = "settings_devices.rs"]
mod devices_ui;
#[path = "settings_library.rs"]
mod library_ui;
#[path = "settings_phones.rs"]
mod phones_ui;
#[path = "settings_server.rs"]
mod server_ui;
#[path = "settings_shared.rs"]
mod shared_ui;
#[path = "settings_subs.rs"]
mod subs_ui;

use crate::settings_context::ContextPage;
use crate::state::{AppState, ListSave};
use crate::term::colors;
use crate::theme::{Mode, NUM, Theme};
use crate::ui;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Appearance,
    Projects,
    Terminal,
    NewSessions,
    /// Compact long chats at: its own page (settings_context.rs).
    Context,
    Machines,
    /// The devices paired with the home computer (settings_devices.rs). In the sidebar only when the server
    /// connects devices with keys.
    Devices,
    Connections,
    Library,
    SharedFiles,
    Notifications,
    Chrome,
    Budget,
    Updates,
    Server,
    Privacy,
}

impl Section {
    /// Its name in the sidebar, and its icon.
    fn nav(self) -> (&'static str, &'static str) {
        match self {
            Section::Projects => ("Projects", "folder"),
            Section::Appearance => ("Appearance", "sun"),
            Section::Terminal => ("Terminal", "term"),
            Section::NewSessions => ("Chats", "send"),
            Section::Context => ("Context window", "mem"),
            Section::Machines => ("Computers", "mac"),
            Section::Connections => ("Connections", "globe"),
            Section::Devices => ("Devices", "key"),
            Section::Library => ("Library", "cube"),
            Section::SharedFiles => ("Shared files", "copy"),
            Section::Notifications => ("Notifications", "bolt"),
            Section::Chrome => ("Chrome", "globe"),
            Section::Budget => ("Budget", "gauge"),
            Section::Updates => ("Updates", "update"),
            Section::Server => ("Server", "tower"),
            Section::Privacy => ("AI and agent settings", "spark"),
        }
    }
}

/// The sidebar, top to bottom: what belongs together sits under one label. Machines is last because a line per
/// machine follows it: the list that grows is the one that scrolls, and no fixed page sits below it, where a
/// short window would hide it under the pinned foot.
const NAV: [(&str, &[Section]); 5] = [
    ("General", &[Section::Appearance, Section::Notifications, Section::Projects]),
    ("Chats", &[Section::NewSessions, Section::Context, Section::Terminal, Section::Budget]),
    ("Agents and tools", &[Section::Library, Section::SharedFiles, Section::Chrome, Section::Privacy]),
    ("Home computer", &[Section::Connections, Section::Devices, Section::Server]),
    ("Computers", &[Section::Machines]),
];

/// The sidebar's width: its longest line, "AI and your Claude setup", fits in the bold it takes when selected.
const NAV_W: f32 = 236.;
// Keep two previews per row on small windows, and four when there is room.
const SEASON_TILE_GAP: f32 = 8.;
fn season_tile_width(scale: f32) -> f32 {
    140. + 64. * (scale - 1.)
}
/// A settings page's text column is never wider than this, however wide the window: lines stay readable.
const PAGE_W: f32 = 760.;
/// The room kept between the selected line and the sidebar's edge when it is scrolled into sight, so it clears
/// the fade there and the line next to it shows.
const NAV_MARGIN: f32 = 26.;

type NavLayout = (usize, usize, i32, u32);

fn nav_layout(index: usize, rows: usize, height: f32, scale: f32) -> NavLayout {
    (index, rows, height as i32, scale.to_bits())
}

fn clear_heading(y: f32, first_bottom: f32, top: f32, max: f32) -> f32 {
    if y < 0. && -y < first_bottom && top >= first_bottom + NAV_MARGIN { -first_bottom.min(max.max(0.)) } else { y }
}

/// Where a scrolled list must sit (its offset: zero at the top, negative further down) for the row from `top` to
/// `bottom` to show with `margin` to spare on both sides. `view` is the height that shows, `max` how far the list
/// can scroll. None when the row already shows that way, or cannot be brought closer.
pub(crate) fn reveal_offset(top: f32, bottom: f32, view: f32, offset: f32, max: f32, margin: f32) -> Option<f32> {
    let max = max.max(0.);
    let want = if top - margin < -offset {
        -(top - margin)
    } else if bottom + margin > view - offset {
        -(bottom + margin - view)
    } else {
        return None;
    };
    let want = want.clamp(-max, 0.);
    ((want - offset).abs() >= 0.5).then_some(want)
}

/// Whether a section has a line in the sidebar. Devices is there when the server in use connects devices with keys,
/// and on the home computer of a server that can turn them on from the app (`Keys::can_turn_on`). With a server
/// from before that, or from another computer while keys are off, Settings is exactly what it was.
fn in_sidebar(s: Section, keys: &sb_core::keys::Keys) -> bool {
    s != Section::Devices || keys.devices_page()
}
/// Pinned to the sidebar's bottom edge, about the app itself. About comes after these: it is its own window
/// (about.rs), also at Switchboard > About Switchboard.
const NAV_FOOT: [Section; 1] = [Section::Updates];

/// Stop idle chats: the waits offered, in hours (0 is never). The wait counts from when the chat's cache went cold.
pub(crate) const IDLE_STOP_CHOICES: [(f64, &str); 5] =
    [(0., "Never"), (0.5, "30 minutes"), (2., "2 hours"), (6., "6 hours"), (24., "1 day")];
const IDLE_STOP_NOTE: &str = "Choose how long finished chats stay open after the cache expires. They can sleep sooner \
    when memory is low.";

/// Stop chats held by a leftover command: the waits offered, in hours (0 is never). The server's default is a day.
pub(crate) const CMD_STOP_CHOICES: [(f64, &str); 5] =
    [(0., "Never"), (6., "6 hours"), (24., "1 day"), (72., "3 days"), (168., "1 week")];
const CMD_STOP_NOTE: &str = "Requires the optional Claude check, which uses your plan. Chats stay open if the command \
    is busy or the check fails.";

const CHAT_STARTS: &str = "Let chats start sub-chats";
const CHAT_STARTS_NOTE: &str = "A chat can send a task to another chat. The task goes to the chosen computer and its \
    agent. The sub-chat uses its own account's plan or API credit. Turning this off still lets you start chats yourself.";

const SUB_NOTIFY: &str = "Notify me about sub-chats too";
const SUB_NOTIFY_NOTE: &str = "Off by default: sub-chats report to their parent chat without phone alerts, desktop notifications or badges. \
     Prompts only you can answer still show quietly on the parent's row.";

const CHAT_NOTIFY: &str = "Messages between chats";
const CHAT_NOTIFY_NOTE: &str = "Off unless you turn it on. Sends an alert each time one chat writes to another.";
const CHAT_NOTIFY_CONFIRM: &str = "Confirm, I want to enable";

const AT_RESET: &str = "Continue my chats after a plan limit resets";
const AT_RESET_NOTE: &str = "After a known plan reset, Switchboard can message chats you started to continue. Your \
    budget still applies and the message uses your account.";

const MODEL_NOTES: &str = "Keep model notes up to date";
const MODEL_NOTES_NOTE: &str = "Your home computer checks GitHub daily for model notes. The request identifies \
    Switchboard and exposes the connection's IP address, but sends no chat text, computer names or model choices. This \
    uses none of your plan.";

/// The choice a saved wait lights up: its own, or none for a wait set elsewhere to something not offered.
pub(crate) fn wait_choice(choices: &[(f64, &str)], hours: f64) -> Option<usize> {
    choices.iter().position(|(h, _)| (*h - hours).abs() < 1e-6)
}

/// A "Click again to ..." button stays armed this long (seconds), then goes back to its first label.
pub(crate) const ARM_FOR: f64 = 4.;
/// The second click counts as the yes only after this long: sooner, it is the tail of a double-click.
const ARM_WAIT: f64 = 0.4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArmClick {
    /// Not armed (or no longer): this click arms it.
    Arm,
    /// Armed a moment ago: ignored.
    Wait,
    /// The confirming click.
    Go,
}

/// What a click does on a button armed at `armed_at` (None: not armed).
pub(crate) fn arm_click(armed_at: Option<f64>, now: f64) -> ArmClick {
    match armed_at.map(|at| now - at) {
        Some(d) if (0.0..ARM_WAIT).contains(&d) => ArmClick::Wait,
        Some(d) if (ARM_WAIT..ARM_FOR).contains(&d) => ArmClick::Go,
        _ => ArmClick::Arm,
    }
}

/// The quiet line under a machine in the list: whether it is online, how it is connected when the server connects
/// devices with keys ("Direct", "Through the relay"), and its versions. With keys off it reads as it always has.
fn machine_note(status: String, path: Option<&str>, versions: Option<String>) -> String {
    let mut parts = vec![status];
    parts.extend(path.map(str::to_string));
    parts.extend(versions);
    parts.join(". ")
}

/// A budget stepper's next values down and up from `x`: the nearest multiples of `step` on either side, so a
/// default like 14.3 goes to 14 or 15 and round numbers can be reached. Never under 1 (or under `x`, when that is
/// already smaller) nor over 100.
fn pct_steps(x: f64, step: f64) -> (f64, f64) {
    let r = |v: f64| (v * 10.).round() / 10.;
    let k = x / step;
    let dn = r(((k - 1e-9).ceil() - 1.) * step).max(1f64.min(x));
    let up = r(((k + 1e-9).floor() + 1.) * step).min(100.);
    (dn.min(x), up.max(x))
}

/// Why a tool's "When to use" line can't be saved (the server takes up to 300 characters), if it can't.
fn when_problem(line: &str) -> Option<String> {
    let n = line.chars().count();
    (n > 300).then(|| format!("When to use is limited to 300 characters. You've entered {n}. Shorten it to save."))
}

/// Opens Settings, or brings it forward.
pub fn open(cx: &mut App) {
    open_at(Section::Appearance, cx)
}

pub fn open_at(section: Section, cx: &mut App) {
    open_with(section, None, None, cx)
}

/// Opens Settings at one machine's page (a machine whose Claude folder nobody has picked yet, or one just added).
pub fn open_machine(name: String, cx: &mut App) {
    open_with(Section::Machines, Some(name), None, cx)
}

/// Opens a machine's page at the row for answering that agent's questions there.
pub fn open_answers(name: String, agent: sb_core::accounts::Agent, cx: &mut App) {
    open_machine(name, cx);
    if let Some(h) = crate::state::app(cx).read(cx).settings_win {
        let _ = h.update(cx, |v, _, cx| {
            if let Ok(v) = v.downcast::<SettingsView>() {
                v.update(cx, |s, cx| {
                    s.answers_reveal = Some(agent);
                    cx.notify();
                });
            }
        });
    }
}

/// A machine that just showed up and has no Claude folder yet: Settings opens at its page and asks. False when the
/// question waits instead, because Devices is showing the pairing that brought the machine (the code, then "is
/// paired"): it is asked when that card goes (settings_devices.rs `FolderWait`).
pub fn ask_root(name: String, cx: &mut App) -> bool {
    let app = crate::state::app(cx);
    // The first snapshot arrives while setup is still guiding the new home.
    // Leave the question unmarked so it can be asked on a later launch.
    if app.read(cx).settings.setup_progress.is_some() {
        return false;
    }
    if let Some(h) = app.read(cx).settings_win {
        let mut held = false;
        let _ = h.update(cx, |v, _, cx| {
            if let Ok(v) = v.downcast::<SettingsView>() {
                held = v.update(cx, |s, _| s.devices_hold_folder(&name));
            }
        });
        if held {
            return false;
        }
    }
    open_machine(name, cx);
    true
}

/// Screenshots: a machine's page, with its folder picker open at `pick` (home-relative).
pub fn open_machine_at(name: String, pick: Option<String>, cx: &mut App) {
    open_with(Section::Machines, Some(name), pick, cx)
}

fn open_with(section: Section, machine: Option<String>, pick: Option<String>, cx: &mut App) {
    let app = crate::state::app(cx);
    if let Some(h) = app.read(cx).settings_win {
        let (m, p) = (machine.clone(), pick.clone());
        if h.update(cx, |v, window, cx| {
            window.activate_window();
            if let Ok(v) = v.downcast::<SettingsView>() {
                v.update(cx, |s, cx| match m {
                    Some(m) => {
                        s.open_machine(m.clone(), cx);
                        if let Some(p) = p {
                            s.browse(m, p, cx);
                        }
                    }
                    None => s.go(section, cx),
                });
            }
        })
        .is_ok()
        {
            return;
        }
    }
    let (w, h) = (900., 680.);
    // Screenshots: SB_SETTINGS_SIZE=720x500 opens the window at another size (its smallest, say).
    #[cfg(feature = "shots")]
    let (w, h) = std::env::var("SB_SETTINGS_SIZE")
        .ok()
        .and_then(|v| v.split_once('x').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))))
        .unwrap_or((w, h));
    let opts = crate::files::options("Settings, Switchboard", w, h, (720., 500.), cx);
    match cx.open_window(opts, move |window, cx| {
        cx.new(|cx| {
            let mut v = SettingsView::new(section, window, cx);
            if let Some(m) = machine {
                v.open_machine(m.clone(), cx);
                if let Some(p) = pick {
                    v.browse(m, p, cx);
                }
            }
            v
        })
    }) {
        Ok(h) => app.update(cx, |s, _| s.settings_win = Some(h.into())),
        Err(e) => log::error!("could not open Settings: {e:#}"),
    }
}

struct MachineChange {
    body: serde_json::Value,
    seq: u64,
    edit: u64,
    added: Option<String>,
}

/// One machine being edited: its name or its folder.
#[derive(Clone, Debug, PartialEq)]
enum Edit {
    Name(String),
    Root(String),
    /// A library tool's "When to use" line.
    When(String),
    /// A limit on chats that chats start, by its key, and one computer's own (settings_subs.rs).
    Limit(&'static str),
    SubMax(String),
}

/// The Claude folder picker: one level of a machine's home folder at a time.
struct Picker {
    machine: String,
    path: String,
    dirs: Option<Result<ApiRootDirs, String>>,
}

#[path = "settings_projects.rs"]
mod project_page;

pub struct SettingsView {
    projects: project_page::Projects,
    app: Entity<AppState>,
    focus: FocusHandle,
    current_page: Option<FocusHandle>,
    nav_stops: HashMap<String, FocusHandle>,
    section: Section,
    /// The machine whose page is open (Machines only).
    machine: Option<String>,
    picker: Option<Picker>,
    caps: HashMap<String, Result<ApiCapsView, String>>,
    mcp: HashMap<String, Result<ApiMcp, String>>,
    extra: Entity<InputState>,
    /// A machine added over SSH: its page opens once the list has it.
    select_after: Option<String>,
    machines: Option<Result<ApiMachines, String>>,
    machine_home: u64,
    changes: Rc<RefCell<VecDeque<MachineChange>>>,
    machine_seq: u64,
    machine_applied: u64,
    edit_seq: u64,
    /// A new order of the computers on its way, shared with the task that sends it: it goes out also when Settings
    /// closes meanwhile.
    order: Option<Rc<RefCell<ListSave>>>,
    edit: Option<Edit>,
    /// Remove asks twice (the second click within a few seconds).
    removing: Option<(String, f64)>,
    /// The computer and agent whose Install or Update shows its command (settings_agents.rs).
    agent_ask: Option<(String, sb_core::accounts::Agent)>,
    /// Turning this agent's chats off waits for a word, because there are some.
    agy_off_ask: Option<sb_core::accounts::Agent>,
    subs_ui: subs_ui::SubsUi,
    adding: bool,
    add_os: &'static str,
    field: Entity<InputState>,
    add_id: Entity<InputState>,
    add_label: Entity<InputState>,
    add_target: Entity<InputState>,
    error: Option<String>,
    download_space: Option<String>,
    checking_space: bool,
    /// "Let chats start other chats" is being saved.
    starts_saving: bool,
    /// "Notify me about sub-chats too" is being saved.
    sub_notify_saving: bool,
    /// "Messages between chats" is being saved.
    chat_notify_saving: bool,
    /// Second confirmation step is open before enabling "Messages between chats".
    chat_notify_confirming: bool,
    reset_saving: bool,
    /// "Keep model notes up to date" is being saved.
    notes_saving: bool,
    scroll: ScrollHandle,
    /// The row for answering this agent's questions is still to be brought into sight.
    answers_reveal: Option<sb_core::accounts::Agent>,
    nav_scroll: ScrollHandle,
    /// The sidebar line last brought into sight (its place in the list, and how long the list was), and how many
    /// more frames to try for it: the list must be laid out once before it can be scrolled to a line.
    nav_reveal: (Option<NavLayout>, u8),
    /// The Claude-folder picker's list of folders.
    dir_scroll: ScrollHandle,
    /// Library: Import and New tool (one open at a time), their fields, open version lists, the Set key command
    /// showing (tool, machine, key), and Delete's first click.
    lib_import: Option<library_ui::Import>,
    lib_new: Option<library_ui::NewTool>,
    lib_name: Entity<InputState>,
    lib_brief: Entity<TextareaState>,
    lib_hist: HashSet<String>,
    lib_key: Option<(String, String, String)>,
    /// Set key on this Mac: the masked field (emptied as soon as Save takes the value) and what went wrong.
    lib_secret: Entity<InputState>,
    lib_key_err: Option<String>,
    lib_deleting: Option<(String, f64)>,
    /// Server addresses: the field for typing one, why what was typed can't be one, and the first click on the X
    /// of the address in use (it asks twice).
    addr: Entity<InputState>,
    /// Devices: the field Change opens for the home computer's relay.
    device_name: Entity<InputState>,
    dev_relay: Entity<InputState>,
    addr_err: Option<String>,
    addr_removing: Option<(String, f64)>,
    /// A second click must still refer to the same saved setup.
    preset_removing: Option<(usize, ApiSetup, f64)>,
    /// The open dropdown (Terminal's default shell), if any.
    drop: ui::Drop,
    /// Settings > Server (settings_server.rs).
    srv: server_ui::Pane,
    /// Settings > Devices (settings_devices.rs).
    #[cfg(unix)]
    removal: crate::removal::Removal,
    #[cfg(not(unix))]
    removal_inventory: Option<crate::removal_inventory::Inventory>,
    #[cfg(not(unix))]
    reviewing_removal: bool,
    dev: devices_ui::Pane,
    phones: phones_ui::Pane,
    shared: shared_ui::Pane,
    _subs: Vec<Subscription>,
}

const QUIET_NOTE: &str = "Pause iPhone alerts using your home computer's time zone. Pending questions wait until quiet \
    hours end, including on your computers when Questions is on.";
const HIDE_NOTE: &str = "Remove names and question text before sending iPhone alerts. Computer alerts still show them.";

// A read can finish without preferences, or succeed on a server missing one field.
fn prefs_notice(failed: bool, loaded: bool) -> Option<&'static str> {
    if loaded {
        Some("The server didn’t report iPhone notification settings.")
    } else if failed {
        Some("Couldn’t load settings from the server.")
    } else {
        None
    }
}

#[test]
fn a_finished_settings_read_never_leaves_a_spinner() {
    assert_eq!(prefs_notice(false, false), None);
    assert!(prefs_notice(true, false).is_some());
    assert!(prefs_notice(false, true).is_some());
}

impl SettingsView {
    pub(crate) fn missing_prefs(app: &Entity<AppState>, t: &Theme, id: &'static str, cx: &App) -> AnyElement {
        let state = app.read(cx);
        let Some(message) = prefs_notice(state.prefs_failed, state.prefs.is_some()) else {
            return ui::loading(t, id, "Loading settings").into_any_element();
        };
        let app = app.clone();
        let retry = state.prefs_failed.then(|| {
            ui::line_btn(t, id, 28.)
                .aria_label("Try again")
                .child("Try again")
                .on_click(move |_, _, cx| {
                    app.update(cx, |st, cx| {
                        st.prefs_failed = false;
                        st.load_prefs(|_, _| {}, cx);
                        cx.notify();
                    })
                })
                .into_any_element()
        });
        ui::setting_row(t, message, None, retry).into_any_element()
    }

    pub fn new(section: Section, window: &mut Window, cx: &mut Context<Self>) -> SettingsView {
        let app = crate::state::app(cx);
        let field = cx.new(|cx| InputState::new(window, cx).placeholder("New value"));
        let add_id = cx.new(|cx| InputState::new(window, cx).placeholder("work"));
        let add_label = cx.new(|cx| InputState::new(window, cx).placeholder("Work"));
        let add_target = cx.new(|cx| InputState::new(window, cx).placeholder("user@192.0.2.10"));
        let extra = cx.new(|cx| InputState::new(window, cx).placeholder("Describe a capability"));
        let lib_name = cx.new(|cx| InputState::new(window, cx).placeholder("my-tool"));
        let lib_brief = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("What it does, what it needs, and how you'd check it works.")
                .auto_grow(3, 8)
        });
        let lib_secret = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Paste the value"));
        let addr = cx.new(|cx| InputState::new(window, cx).placeholder("192.0.2.10:8130"));
        let dev_relay = cx.new(|cx| InputState::new(window, cx).placeholder(sb_core::keys::RELAY_PLACEHOLDER));
        let subs = vec![
            cx.subscribe_in(&addr, window, |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.add_address(window, cx),
                InputEvent::Change => {
                    this.addr_err = None;
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe_in(&dev_relay, window, |this, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::PressEnter { .. } => this.devices_relay_save(cx),
                InputEvent::Change => this.devices_relay_edited(cx),
                _ => {}
            }),
            cx.observe_in(&app, window, |v, app, window, cx| {
                let epoch = app.read(cx).prefs_epoch;
                if epoch != v.machine_home {
                    v.machine_home = epoch;
                    // These rows and their action targets belong to the previous home.
                    v.projects = project_page::Projects::new(window, cx);
                    v.phones = Default::default();
                    v.srv = Default::default();
                    match v.section {
                        Section::Server => v.server_open(cx),
                        Section::Projects => v.load_projects(None, cx),
                        Section::Notifications => v.phones_load(cx),
                        _ => {}
                    }
                    v.changes = Default::default();
                    v.machine = None;
                    v.machines = None;
                    v.picker = None;
                    v.caps.clear();
                    v.mcp.clear();
                    v.order = None;
                    v.removing = None;
                    v.adding = false;
                    v.edit = None;
                    v.edit_seq += 1;
                    v.error = None;
                    v.load(cx);
                }
                if v.section == Section::Server {
                    v.server_recovered(cx);
                }
                cx.notify();
            }),
            cx.on_release(|_, cx| colors::set_preview(None, cx)),
            cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
            cx.subscribe_in(&field, window, |this, _, ev: &InputEvent, _, cx| {
                if let InputEvent::Change = ev {
                    this.edit_seq += 1;
                }
                if let InputEvent::PressEnter { .. } = ev {
                    this.save_edit(cx);
                }
            }),
            cx.subscribe_in(&extra, window, |this, _, ev: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.add_extra(window, cx);
                }
            }),
            // The name's hint turns red as soon as it is not a tool name.
            cx.subscribe(&lib_name, |_, _, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&lib_secret, window, |this, _, ev: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.save_key(window, cx);
                }
            }),
        ];
        let mut v = SettingsView {
            machine_home: app.read(cx).prefs_epoch,
            changes: Default::default(),
            projects: project_page::Projects::new(window, cx),
            app,
            focus: cx.focus_handle(),
            current_page: None,
            nav_stops: HashMap::new(),
            section,
            machine: None,
            picker: None,
            caps: HashMap::new(),
            mcp: HashMap::new(),
            extra,
            select_after: None,
            machines: None,
            machine_seq: 0,
            machine_applied: 0,
            edit_seq: 0,
            order: None,
            edit: None,
            removing: None,
            agent_ask: None,
            agy_off_ask: None,
            subs_ui: subs_ui::SubsUi::new(window),
            addr,
            device_name: cx.new(|cx| InputState::new(window, cx).placeholder("Device name")),
            dev_relay,
            addr_err: None,
            addr_removing: None,
            preset_removing: None,
            adding: false,
            add_os: "mac",
            field,
            add_id,
            add_label,
            add_target,
            error: None,
            download_space: None,
            checking_space: false,
            starts_saving: false,
            sub_notify_saving: false,
            chat_notify_saving: false,
            chat_notify_confirming: false,
            reset_saving: false,
            notes_saving: false,
            scroll: ScrollHandle::new(),
            answers_reveal: None,
            nav_scroll: ScrollHandle::new(),
            nav_reveal: (None, 0),
            dir_scroll: ScrollHandle::new(),
            lib_import: None,
            lib_new: None,
            lib_name,
            lib_brief,
            lib_hist: HashSet::new(),
            lib_key: None,
            lib_secret,
            lib_key_err: None,
            lib_deleting: None,
            drop: Default::default(),
            srv: Default::default(),
            #[cfg(unix)]
            removal: Default::default(),
            #[cfg(not(unix))]
            removal_inventory: None,
            #[cfg(not(unix))]
            reviewing_removal: false,
            dev: Default::default(),
            phones: Default::default(),
            shared: Default::default(),
            _subs: subs,
        };
        v.load(cx);
        if section == Section::Server {
            v.server_open(cx);
        }
        if matches!(section, Section::Devices | Section::Connections) {
            v.devices_open(cx);
        }
        if section == Section::Projects {
            v.load_projects(None, cx);
        }
        if section == Section::Notifications {
            v.phones_load(cx);
        }
        if section == Section::SharedFiles {
            v.shared_load(cx);
        }
        // How each computer is connected, for the Machines list, and whether Devices belongs in the sidebar.
        v.app.update(cx, |s, cx| s.load_keys(cx));
        if matches!(section, Section::Library | Section::Machines) {
            v.app.update(cx, |s, cx| s.load_library(cx));
        }
        window.focus(&v.focus, cx);
        v
    }

    pub fn go(&mut self, s: Section, cx: &mut Context<Self>) {
        // a scheme the pointer rests on is only shown while its row is
        colors::set_preview(None, cx);
        if self.section == Section::Server && s != Section::Server {
            self.server_close();
        }
        if s == Section::Server && self.section != Section::Server {
            self.server_open(cx);
        }
        if matches!(self.section, Section::Devices | Section::Connections) && s != self.section {
            self.devices_close();
        }
        if matches!(s, Section::Devices | Section::Connections) && self.section != s {
            self.devices_open(cx);
        }
        // Computer details use the library to mark tools already imported.
        if s == Section::Library || (s == Section::Machines && self.section != Section::Machines) {
            self.app.update(cx, |s, cx| s.load_library(cx));
        }
        self.section = s;
        if s == Section::Projects {
            self.load_projects(None, cx);
        }
        if s == Section::Notifications {
            self.phones.forget();
            self.phones_load(cx);
        }
        if s == Section::Terminal {
            crate::state::find_shells(cx);
        }
        self.edit_seq += 1;
        self.machine = None;
        self.picker = None;
        self.edit = None;
        self.agy_off_ask = None;
        self.answers_reveal = None;
        self.scroll.scroll_to_item(0);
        if s == Section::SharedFiles {
            self.shared_load(cx);
        }
        cx.notify();
    }

    pub fn open_machine(&mut self, name: String, cx: &mut Context<Self>) {
        let picker = self.picker.take().filter(|p| p.machine == name);
        self.go(Section::Machines, cx);
        self.picker = picker;
        self.error = None;
        self.machine = Some(name.clone());
        self.load_machine(name, cx);
        cx.notify();
    }

    fn row_of(&self, name: &str) -> Option<ApiMachineRow> {
        match &self.machines {
            Some(Ok(m)) => m.machines.iter().find(|x| x.name == name).cloned(),
            _ => None,
        }
    }

    /// What the machine's page shows live: its capabilities and its MCP servers.
    fn load_machine(&mut self, name: String, cx: &mut Context<Self>) {
        let epoch = self.machine_home;
        let core = self.app.read(cx).page_core.clone();
        // Each panel can show its own answer while the other computer read is still in flight.
        let caps_name = name.clone();
        let (c2, n2) = (core.clone(), name.clone());
        cx.spawn(async move |this, cx| {
            let caps = cx.background_executor().spawn(async move { c2.machine_caps(&n2) }).await;
            let _ = this.update(cx, |v, cx| {
                if epoch != v.app.read(cx).prefs_epoch {
                    return;
                }
                v.caps.insert(caps_name, caps.map_err(|e| e.to_string()));
                cx.notify();
            });
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let n3 = name.clone();
            let mcp = cx.background_executor().spawn(async move { core.machine_mcp(&n3) }).await;
            let _ = this.update(cx, |v, cx| {
                if epoch != v.app.read(cx).prefs_epoch {
                    return;
                }
                v.mcp.insert(name, mcp.map_err(|e| e.to_string()));
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the folder picker at `path` (home-relative, '' for the home folder).
    /// Draws once more when an armed button's time is up, so "Click again to ..." goes back to its first label
    /// (the label is worked out when drawn, and nothing else would draw just then).
    pub(crate) fn disarm_later(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs_f64(ARM_FOR + 0.05)).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    fn browse(&mut self, machine: String, path: String, cx: &mut Context<Self>) {
        self.picker = Some(Picker { machine: machine.clone(), path: path.clone(), dirs: None });
        self.dir_scroll.set_offset(gpui::point(px(0.), px(0.)));
        self.edit = None;
        let epoch = self.machine_home;
        let core = self.app.read(cx).page_core.clone();
        cx.spawn(async move |this, cx| {
            let (m2, p2) = (machine.clone(), path.clone());
            let res = cx.background_executor().spawn(async move { core.machine_folders(&m2, &p2) }).await;
            let _ = this.update(cx, |v, cx| {
                if epoch != v.app.read(cx).prefs_epoch {
                    return;
                }
                if let Some(p) = v.picker.as_mut().filter(|p| p.machine == machine && p.path == path) {
                    p.dirs = Some(res.map_err(|e| e.to_string()));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn use_folder(&mut self, machine: String, root: String, cx: &mut Context<Self>) {
        self.picker = None;
        self.send(serde_json::json!({"op": "root", "machine": machine, "root": root}), cx);
    }

    /// Auto for a machine: on or off, a tool left out, or the user's own lines. Shown at once, then saved.
    fn set_caps(&mut self, machine: String, body: serde_json::Value, cx: &mut Context<Self>) {
        // As it was, to put back when the change doesn't go through.
        let before = self.caps.get(&machine).and_then(|c| c.as_ref().ok()).cloned();
        if let Some(Ok(c)) = self.caps.get_mut(&machine) {
            if let Some(on) = body.get("on").and_then(|v| v.as_bool()) {
                c.on = on;
            }
            if let Some(off) = body.get("off").and_then(|v| v.as_array()) {
                c.off = off.iter().filter_map(|x| x.as_str().map(String::from)).collect();
                for t in c.tools.iter_mut().flatten() {
                    t.on = !c.off.contains(&t.key);
                }
            }
            if let Some(extra) = body.get("extra").and_then(|v| v.as_array()) {
                c.extra = extra.iter().filter_map(|x| x.as_str().map(String::from)).collect();
            }
        }
        let seq = self.next_machine_read();
        let mut b = body;
        b["op"] = "caps".into();
        b["machine"] = machine.clone().into();
        let epoch = self.machine_home;
        let core = self.app.read(cx).page_core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.machines_edit(&b) }).await;
            let _ = this.update(cx, |v, cx| {
                if epoch != v.app.read(cx).prefs_epoch {
                    return;
                }
                match res {
                    Ok(m) => {
                        v.take_machines(seq, m);
                        v.error = None;
                        v.load_machine(machine, cx);
                    }
                    // The switch goes back, and the reason shows wherever the page is scrolled to.
                    Err(e) => {
                        if let Some(b) = before {
                            v.caps.insert(machine, Ok(b));
                        }
                        let e = e.to_string();
                        v.error = Some(e.clone());
                        v.app.update(cx, |s, cx| s.toast("Couldn't save this change. Try again.", Some(e), true, cx));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn add_extra(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.machine.clone() else { return };
        let line = self.extra.read(cx).value().trim().to_string();
        let Some(Ok(c)) = self.caps.get(&name) else { return };
        if line.is_empty() || c.extra.iter().any(|x| x.eq_ignore_ascii_case(&line)) {
            return;
        }
        let mut extra = c.extra.clone();
        extra.push(line);
        self.extra.update(cx, |f, cx| f.set_value("", window, cx));
        self.set_caps(name, serde_json::json!({"extra": extra}), cx);
    }

    fn next_machine_read(&mut self) -> u64 {
        self.machine_seq += 1;
        self.machine_seq
    }

    // A list fetched before a successful edit must not undo it on screen.
    fn take_machines(&mut self, seq: u64, list: ApiMachines) {
        if seq > self.machine_applied {
            self.machine_applied = seq;
            self.machines = Some(Ok(list));
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let seq = self.next_machine_read();
        let epoch = self.machine_home;
        let core = self.app.read(cx).page_core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.machines() }).await;
            let _ = this.update(cx, |v, cx| {
                if epoch != v.app.read(cx).prefs_epoch {
                    return;
                }
                // a list on screen stays when reading it again fails
                match res {
                    Ok(list) => v.take_machines(seq, list),
                    Err(e) if !matches!(v.machines, Some(Ok(_))) => v.machines = Some(Err(e.to_string())),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_machine_edit(&mut self, edit: u64) {
        if self.edit_seq == edit {
            self.edit = None;
        }
    }

    fn send(&mut self, body: serde_json::Value, cx: &mut Context<Self>) {
        let change =
            MachineChange { body, seq: self.next_machine_read(), edit: self.edit_seq, added: self.select_after.take() };
        self.error = None;
        let changes = self.changes.clone();
        changes.borrow_mut().push_back(change);
        if changes.borrow().len() > 1 {
            return;
        }
        // Keep the active edit at the front until it settles. Closing Settings leaves the writer running.
        let epoch = self.machine_home;
        let core = self.app.read(cx).page_core.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let Some(body) = changes.borrow().front().map(|c| c.body.clone()) else { break };
                let core = core.clone();
                let res = cx.background_executor().spawn(async move { core.machines_edit(&body) }).await;
                let Some(MachineChange { body, seq, edit, added }) = changes.borrow_mut().pop_front() else { break };
                let _ = this.update(cx, |v, cx| {
                    if epoch != v.app.read(cx).prefs_epoch {
                        return;
                    }
                    match res {
                        Ok(m) => {
                            v.take_machines(seq, m);
                            if matches!(body["op"].as_str(), Some("rename" | "root")) {
                                v.finish_machine_edit(edit);
                            }
                            if let Some(n) = added.filter(|n| edit == v.edit_seq && v.row_of(n).is_some()) {
                                v.adding = false;
                                v.open_machine(n, cx);
                            }
                            v.app.update(cx, |s, cx| s.refresh_in(std::time::Duration::from_millis(300), cx));
                        }
                        Err(e) => v.error = Some(e.to_string()),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn start_edit(&mut self, e: Edit, value: String, window: &mut Window, cx: &mut Context<Self>) {
        let hint = match &e {
            Edit::Name(_) => "Computer name",
            Edit::Root(_) => "Claude folder",
            Edit::When(_) => "When to use this tool",
            Edit::Limit(_) | Edit::SubMax(_) => "Sub-chat limit",
        };
        self.edit_seq += 1;
        self.edit = Some(e);
        self.error = None;
        self.field.update(cx, |f, cx| {
            f.set_placeholder(hint, window, cx);
            f.set_value(value, window, cx);
            f.focus(window, cx);
        });
        cx.notify();
    }

    fn save_edit(&mut self, cx: &mut Context<Self>) {
        let v = self.field.read(cx).value().trim().to_string();
        match self.edit.clone() {
            Some(Edit::Name(n)) => self.send(serde_json::json!({"op": "rename", "machine": n, "label": v}), cx),
            Some(Edit::Root(n)) => self.send(serde_json::json!({"op": "root", "machine": n, "root": v}), cx),
            Some(e @ (Edit::Limit(_) | Edit::SubMax(_))) => self.save_own_number(e, &v, cx),
            Some(Edit::When(tool)) => {
                // The field stays open, with what was typed, until the line is one the server takes and it is
                // on its way.
                let why = when_problem(&v).or_else(|| {
                    let auto =
                        self.app.read(cx).lib().and_then(|l| l.tool(&tool)).and_then(|x| x.auto).unwrap_or(false);
                    let sent = self.app.update(cx, |s, cx| s.lib_auto(&tool, auto, &v, cx));
                    (!sent).then(|| "Still saving your previous change. Try again in a moment.".into())
                });
                match why {
                    Some(e) => self.app.update(cx, |s, cx| s.toast("Waiting to save", Some(e), true, cx)),
                    None => self.edit = None,
                }
                cx.notify();
            }
            None => {}
        }
    }

    /// Settings > Server, Add: what the field holds becomes a saved address, tried along with the others.
    fn add_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.addr.read(cx).value().trim().to_string();
        if typed.is_empty() {
            return;
        }
        match self.app.update(cx, |s, cx| s.use_server(&typed, cx)) {
            Ok(()) => {
                self.addr_err = None;
                self.addr.update(cx, |f, cx| f.set_value("", window, cx));
            }
            Err(e) => self.addr_err = Some(e),
        }
        cx.notify();
    }

    /// Moves a computer one place, from where the last click put it: the answer to that one may not be in yet.
    fn move_machine(&mut self, name: &str, up: bool, cx: &mut Context<Self>) {
        let Some(Ok(m)) = &self.machines else { return };
        let mut names: Vec<String> = match &self.order {
            Some(o) => o.borrow().want.clone(),
            None => m.machines.iter().map(|x| x.name.clone()).collect(),
        };
        let Some(i) = names.iter().position(|n| n == name) else { return };
        let j = if up { i.checked_sub(1) } else { (i + 1 < names.len()).then_some(i + 1) };
        let Some(j) = j else { return };
        names.swap(i, j);
        if let Some(o) = &self.order {
            o.borrow_mut().want = names;
            return;
        }
        let order = Rc::new(RefCell::new(ListSave::new(names.clone())));
        let seq = self.next_machine_read();
        self.order = Some(order.clone());
        self.error = None;
        let epoch = self.machine_home;
        let core = self.app.read(cx).page_core.clone();
        cx.spawn(async move |this, cx| {
            let mut names = names;
            let res = loop {
                let (core, body) = (core.clone(), serde_json::json!({"op": "order", "names": names}));
                let res = cx.background_executor().spawn(async move { core.machines_edit(&body) }).await;
                let next = if res.is_ok() { order.borrow_mut().next() } else { None };
                match next {
                    Some(n) => names = n,
                    None => break res,
                }
            };
            let _ = this.update(cx, |v, cx| {
                if epoch != v.app.read(cx).prefs_epoch {
                    return;
                }
                v.order = None;
                match res {
                    Ok(m) => {
                        v.take_machines(seq, m);
                        v.app.update(cx, |s, cx| s.refresh_in(std::time::Duration::from_millis(300), cx));
                    }
                    Err(e) => {
                        // one of two may be saved: show the order the server has
                        v.error = Some(e.to_string());
                        v.load(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let id = self.add_id.read(cx).value().trim().to_lowercase();
        let label = self.add_label.read(cx).value().trim().to_string();
        let target = self.add_target.read(cx).value().trim().to_string();
        self.select_after = Some(id.clone());
        self.send(serde_json::json!({"op": "add", "name": id, "label": if label.is_empty() { None } else { Some(label) }, "target": target, "os": self.add_os}), cx);
    }

    // ---------- sections ----------

    pub(crate) fn head(t: &Theme, title: &str, sub: &str) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .mb(px(18.))
            .child(
                div().text_size(ui::font(20.)).font_weight(FontWeight::BOLD).text_color(t.ink).child(title.to_string()),
            )
            .child(ui::wrap(sub.to_string()).text_size(ui::font(13.)).line_height(relative(1.45)).text_color(t.dim))
            .into_any_element()
    }

    /// A row on a section's page, ruled under: the shared settings row (ui::setting_row).
    fn row(t: &Theme, label: &str, note: Option<&str>, ctl: AnyElement) -> AnyElement {
        div()
            .py(px(12.))
            .border_b_1()
            .border_color(t.line)
            .child(ui::setting_row(t, label.to_string(), note.map(|n| SharedString::from(n.to_string())), Some(ctl)))
            .into_any_element()
    }

    fn appearance(&self, t: &Theme, width: f32, cx: &Context<Self>) -> AnyElement {
        use crate::theme::{Season, SeasonPref};
        let st = &self.app.read(cx).settings;
        let mode = Mode::parse(st.theme.as_deref());
        let spref = SeasonPref::parse(st.season_theme.as_deref());
        let south = st.south_hemisphere;
        let active = crate::theme::active_season(st, AppState::now());
        let mut seg = ui::seg_box(t).max_w_full().flex_wrap();
        for (i, (m, label, ic)) in
            [(Mode::Light, "Light", "sun"), (Mode::System, "System", "contrast"), (Mode::Dark, "Dark", "moon")]
                .into_iter()
                .enumerate()
        {
            seg = seg.child(
                ui::seg_btn(t, ("st-mode", i), mode == m, false)
                    .aria_label(label)
                    .child(ui::icon(ic, 13., if mode == m { t.ink } else { t.dim }))
                    .child(label)
                    .on_click(cx.listener(move |_, _: &ClickEvent, window, cx| crate::theme::set_mode(m, window, cx))),
            );
        }
        let mut s_seg = ui::seg_box(t).max_w_full().flex_wrap();
        let choices = [
            (SeasonPref::Off, "Off"),
            (SeasonPref::Auto, "Automatic"),
            (SeasonPref::Fixed(Season::Spring), "Spring"),
            (SeasonPref::Fixed(Season::Summer), "Summer"),
            (SeasonPref::Fixed(Season::Autumn), "Autumn"),
            (SeasonPref::Fixed(Season::Winter), "Winter"),
        ];
        for (i, (p, label)) in choices.into_iter().enumerate() {
            s_seg = s_seg.child(
                ui::seg_btn(t, ("st-season", i), spref == p, false).aria_label(label).child(label).on_click(
                    cx.listener(move |_, _: &ClickEvent, window, cx| crate::theme::set_season(p, window, cx)),
                ),
            );
        }
        let mut hemi_seg = ui::seg_box(t).max_w_full().flex_wrap();
        for (i, (is_south, label)) in [(false, "Northern"), (true, "Southern")].into_iter().enumerate() {
            hemi_seg = hemi_seg.child(
                ui::seg_btn(t, ("st-hemi", i), south == is_south, false).aria_label(label).child(label).on_click(
                    cx.listener(move |_, _: &ClickEvent, window, cx| {
                        crate::theme::set_hemisphere(is_south, window, cx)
                    }),
                ),
            );
        }
        let text_scale = ui::text_scale(st.ui_text_scale);
        let mut scale_seg = ui::seg_box(t).max_w_full().flex_wrap();
        for (i, (sc, label)) in
            [(1.0_f32, "100%"), (1.15, "115%"), (1.3, "130%"), (1.5, "150%")].into_iter().enumerate()
        {
            let on = (text_scale - sc).abs() < 0.02;
            scale_seg = scale_seg.child(
                ui::seg_btn(t, ("st-text-scale", i), on, false)
                    .aria_label(format!("Text size {label}"))
                    .child(label)
                    .on_click(cx.listener(move |_, _: &ClickEvent, window, cx| {
                        crate::theme::save_look_here(cx, |s| s.ui_text_scale = (sc > 1.01).then_some(sc));
                        window.set_rem_size(px(16. * sc));
                    })),
            );
        }
        // Four seasons in light and dark, wrapping cleanly at narrow window widths (720-760 px) without overlapping.
        let tile = season_tile_width(text_scale);
        let mut preview = div()
            .w_full()
            .min_w_0()
            .when(width - NAV_W - 64. < tile * 4. + SEASON_TILE_GAP * 3., |d| d.max_w(px(tile * 2. + SEASON_TILE_GAP)))
            .mt(px(10.))
            .flex()
            .flex_wrap()
            .gap(px(SEASON_TILE_GAP));
        for (i, s) in Season::ALL.into_iter().enumerate() {
            let lt = Theme::for_look(false, Some(s));
            let dt = Theme::for_look(true, Some(s));
            let picked = active == Some(s);
            let swatch = |th: Theme, tag: &'static str| {
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(5.))
                    .py(px(4.))
                    .rounded(px(5.))
                    .bg(th.bg)
                    .border_1()
                    .border_color(th.line)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(3.))
                    .text_size(ui::font(11.))
                    .text_color(th.ink)
                    .child(tag)
                    .child(div().flex_none().size(px(7.)).rounded_full().bg(th.accent))
            };
            preview = preview.child(
                ui::focusable_flat(div().id(("st-season-prev", i)), t)
                    .role(gpui::Role::RadioButton)
                    .aria_label(s.label().to_string())
                    .aria_selected(picked)
                    .flex_none()
                    .w(px(tile))
                    .overflow_hidden()
                    .p(px(6.))
                    .rounded(px(ui::R_CARD))
                    .border_1()
                    .border_color(if picked { t.accent } else { t.line })
                    .bg(if picked { t.sel } else { t.bg })
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(ui::font(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.ink)
                                    .child(s.label()),
                            )
                            .when(picked, |d| d.child(ui::icon("check", 12., t.accent))),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .gap(px(6.))
                            .child(swatch(lt, "Light"))
                            .child(swatch(dt, "Dark")),
                    )
                    .on_click(cx.listener(move |_, _: &ClickEvent, window, cx| {
                        crate::theme::set_season(SeasonPref::Fixed(s), window, cx)
                    })),
            );
        }
        div()
            .child(Self::head(
                t,
                "Appearance",
                "Shared across your devices. System follows each device's appearance.",
            ))
            .child(Self::row(
                t,
                "Theme",
                Some(if ui::MAC {
                    "You can also change the theme at the top of the window. Press ⌘⇧L to switch between light and dark."
                } else {
                    "You can also change the theme at the top of the window. Press Ctrl+Shift+L to switch between light and dark."
                }),
                seg.into_any_element(),
            ))
            .child(Self::row(
                t,
                "Text size",
                Some("Scales interface text on macOS, Windows and Linux."),
                scale_seg.into_any_element(),
            ))
            .child(Self::row(
                t,
                "Seasonal themes",
                Some("Off by default. Adds a calm seasonal tint to the app and updates the 3D harbor (snow in winter, blossoms in spring, warm autumn light). Stands still when Reduce motion is on."),
                s_seg.into_any_element(),
            ))
            .when(spref == SeasonPref::Auto, |d| {
                d.child(Self::row(
                    t,
                    "Hemisphere",
                    Some("Used for Automatic seasons from your computer's date only. Switchboard never asks for your location."),
                    hemi_seg.into_any_element(),
                ))
            })
            .child(
                div()
                    .pt(px(8.))
                    .child(ui::lbl("Season preview (light and dark)", t.label))
                    .child(preview),
            )
            .into_any_element()
    }

    fn terminal(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let look = colors::look(cx);
        let hover = t.hover;
        let mut grid = div().flex().flex_wrap().gap(px(10.));
        let mut all: Vec<(String, String, colors::Palette)> =
            colors::scheme::all().iter().map(|s| (s.id.clone(), s.name.clone(), colors::palette_of(s))).collect();
        all.push((colors::MATCH.to_string(), "Match the app".into(), colors::palette(t)));
        for (id, name, pal) in all {
            let on = look.scheme == id;
            let (pick, peek) = (id.clone(), id.clone());
            grid = grid.child(
                ui::focusable_flat(div().id(SharedString::from(format!("st-scheme-{id}"))), t)
                    .role(gpui::Role::RadioButton)
                    .aria_selected(on)
                    .aria_label(name.clone())
                    .w(px(176.))
                    .p(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(7.))
                    .rounded(px(ui::R_CARD))
                    .cursor_pointer()
                    .when(on, |d| d.bg(t.sel).shadow(vec![Theme::ring(t.accent)]))
                    .when(!on, |d| d.hover(move |s| s.bg(hover)))
                    .active(|d| d.opacity(0.8))
                    .child(crate::term::swatch(t, &pal, 160., 44.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(ui::font(13.))
                                    .text_color(if on { t.ink } else { t.ink2 })
                                    .child(name),
                            )
                            .when(on, |d| d.child(ui::icon("check", 13., t.accent))),
                    )
                    .on_hover(cx.listener(move |_, h: &bool, _, cx| colors::set_preview(h.then(|| peek.clone()), cx)))
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        colors::set_preview(None, cx);
                        crate::theme::set_term_colors(&pick, cx);
                    })),
            );
        }
        let size = look.size.unwrap_or(sb_core::term::scheme::SIZE_DEFAULT);
        let step = |id: &'static str, ic: &'static str, up: bool| {
            ui::icon_btn(t, id, ic, 28.)
                .aria_label(if up { "Increase terminal text size" } else { "Decrease terminal text size" })
                .shadow(vec![Theme::ring(t.line2)])
                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                    let next = sb_core::term::scheme::step_size(colors::look(cx).size, up);
                    crate::theme::save_look_here(cx, |s| s.term_size = Some(next));
                }))
        };
        let mut cursors = ui::seg_box(t).max_w_full().flex_wrap();
        for (i, (v, label)) in [("block", "Block"), ("bar", "Bar"), ("underline", "Underline")].into_iter().enumerate()
        {
            cursors = cursors.child(
                ui::seg_btn(t, ("st-cur", i), look.cursor == v, false).aria_label(label).child(label).on_click(
                    cx.listener(move |_, _: &ClickEvent, _, cx| {
                        crate::theme::save_look(cx, |s| s.term_cursor = Some(v.to_string()))
                    }),
                ),
            );
        }
        let blink = look.blink;
        let close_stops = self.app.read(cx).close_stops_on();
        // The shell a new local terminal runs (Cmd+T, the "+" chevron's default).
        let profiles = crate::state::profiles();
        let saved = self.app.read(cx).settings.term_profile.clone();
        let def = sb_core::term::shells::pick_default(&profiles, saved.as_deref()).map(|p| p.id.clone());
        let open = self.drop.is_open("st-shell");
        let cur =
            profiles.iter().find(|p| def.as_deref() == Some(p.id.as_str())).map(|p| p.name.clone()).unwrap_or_default();
        let trigger = ui::dropdown(t, "st-shell", Some("term"), cur, open).on_click(cx.listener(
            |this, _: &ClickEvent, window, cx| {
                this.drop.toggle_from("st-shell", window, cx);
                cx.notify();
            },
        ));
        let menu = open.then(|| {
            let items = profiles
                .iter()
                .map(|p| {
                    let id = p.id.clone();
                    ui::DropItem {
                        label: format!("{}  {}", p.name, p.program).into(),
                        on: def.as_deref() == Some(p.id.as_str()),
                        off: false,
                        pick: Box::new(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.drop.dismiss(window, cx);
                            let id = id.clone();
                            this.app.update(cx, |s, _| {
                                s.settings.term_profile = Some(id);
                                s.save_settings();
                            });
                            cx.notify();
                        })),
                        sub: None,
                        fold: None,
                        about: None,
                        icon: None,
                    }
                })
                .collect();
            ui::drop_menu(
                t,
                "st-shell",
                items,
                None,
                cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                    this.drop.close_out();
                    cx.notify();
                }),
            )
        });
        let shell = div().relative().flex_none().child(trigger).children(menu).into_any_element();
        div()
            .child(Self::head(
                t,
                "Terminal",
                "Choose terminal colors separately from the app. Point to a color scheme to preview it in every open \
                 terminal. Your home computer shares the color scheme, cursor and blink settings with your other \
                 computers. These settings use none of your plan.",
            ))
            .child(grid)
            .child(div().h(px(10.)))
            .child(Self::row(
                t,
                "Default shell",
                Some(&format!(
                    "This computer only. Press {} to open this shell. Choose another shell from the menu beside + or \
                     from the command palette with {}.",
                    ui::term_cap("T"),
                    ui::mod_cap("K")
                )),
                shell,
            ))
            .child(Self::row(
                t,
                "Text size",
                Some(&format!(
                    "This computer only. Press {} or {} in a terminal to change the text size.",
                    ui::mod_cap("+"),
                    ui::mod_cap("-")
                )),
                div()
                    .flex()
                    .items_center()
                    .gap(px(sb_core::chat_states::GAP))
                    .child(step("st-smaller", "zoomout", false))
                    .child(
                        div()
                            .w(px(32.))
                            .flex()
                            .justify_center()
                            .font_family(NUM)
                            .text_size(ui::font(sb_core::chat_states::BODY))
                            .text_color(t.ink)
                            .child(size.to_string()),
                    )
                    .child(step("st-bigger", "zoomin", true))
                    .into_any_element(),
            ))
            .child(Self::row(t, "Cursor", None, cursors.into_any_element()))
            .child(Self::row(
                t,
                "Blink cursor",
                None,
                ui::switch(t, "st-blink", blink, false)
                    .aria_label("Blink cursor")
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        crate::theme::save_look(cx, |s| s.term_blink = Some(!blink))
                    }))
                    .into_any_element(),
            ))
            .child(Self::row(
                t,
                "Stop a chat when its last tab closes",
                Some(
                    "Stop supported background chats after their last tab closes and their reply finishes. Keep \
                     running and chats open elsewhere are excluded.",
                ),
                ui::switch(t, "st-close-stops", close_stops, false)
                    .aria_label("Stop a chat when its last tab closes")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.app.update(cx, |s, cx| {
                            s.settings.close_stops = Some(!close_stops);
                            s.save_settings();
                            cx.notify();
                        })
                    }))
                    .into_any_element(),
            ))
            .into_any_element()
    }

    /// Stop idle chats: how long a finished chat is left alone before the server stops it to free its memory.
    /// Kept on the server, so every computer agrees. Not shown for a server that does not do this.
    fn idle_stop_row(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let (hours, cmd_hours) = {
            let app = self.app.read(cx);
            let p = app.prefs.as_ref()?;
            (p.auto_stop_h?, p.cmd_stop_h)
        };
        let mut seg = ui::seg_box(t).max_w_full().flex_wrap();
        let lit = wait_choice(&IDLE_STOP_CHOICES, hours);
        for (i, (h, label)) in IDLE_STOP_CHOICES.into_iter().enumerate() {
            seg = seg.child(
                ui::seg_btn(t, ("st-idle-stop", i), lit == Some(i), false).aria_label(label).child(label).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.save_field(
                            serde_json::json!({"auto_stop_h": h}),
                            Some(h),
                            |p| Some(&mut p.auto_stop_h),
                            Some("Saved"),
                            cx,
                        )
                    }),
                ),
            );
        }
        let mut rows = vec![Self::crow_under(t, "Put idle chats to sleep", IDLE_STOP_NOTE, seg.into_any_element())];
        // Newer: a server that does not send it does not do it, so it is not shown.
        if let Some(cmd_hours) = cmd_hours {
            let mut seg = ui::seg_box(t).max_w_full().flex_wrap();
            let lit = wait_choice(&CMD_STOP_CHOICES, cmd_hours);
            for (i, (h, label)) in CMD_STOP_CHOICES.into_iter().enumerate() {
                seg = seg.child(
                    ui::seg_btn(t, ("st-cmd-stop", i), lit == Some(i), false).aria_label(label).child(label).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.save_field(
                                serde_json::json!({"cmd_stop_h": h}),
                                Some(h),
                                |p| Some(&mut p.cmd_stop_h),
                                Some("Saved"),
                                cx,
                            )
                        }),
                    ),
                );
            }
            rows.push(Self::crow_under(
                t,
                "Put chats with unused commands to sleep",
                CMD_STOP_NOTE,
                seg.into_any_element(),
            ));
        }
        Some(Self::group(t, "Idle chats", None, rows))
    }

    /// Whether chats may start other chats on their own. Not shown for a server that does not know the setting.
    fn chat_starts_row(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let on = self.app.read(cx).prefs.as_ref()?.chat_starts?;
        let sw = ui::switch(t, "st-chat-starts", on, self.starts_saving)
            .role(gpui::Role::Switch)
            .aria_label(CHAT_STARTS)
            .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_chat_starts(!on, cx)));
        let row = Self::crow(t, CHAT_STARTS, Some(CHAT_STARTS_NOTE.into()), Some(sw.into_any_element()));
        let limits = self.limit_rows(t, cx);
        let sub = (!limits.is_empty()).then_some(subs_ui::MANY);
        let mut rows = vec![row];
        rows.extend(self.never_ask_rows(t, cx));
        rows.extend(limits);
        Some(Self::group(t, "Sub-chats", sub, rows))
    }

    /// "Notify me about sub-chats too" and "Messages between chats" (both off by default).
    /// Hidden when the server does not know either setting.
    fn sub_notify_row(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let prefs = self.app.read(cx).prefs.as_ref()?;
        let mut rows = Vec::new();
        if let Some(on) = prefs.sub_notify {
            let sw = ui::switch(t, "st-sub-notify", on, self.sub_notify_saving)
                .role(gpui::Role::Switch)
                .aria_label(SUB_NOTIFY)
                .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_sub_notify(!on, cx)));
            rows.push(Self::crow(t, SUB_NOTIFY, Some(SUB_NOTIFY_NOTE.into()), Some(sw.into_any_element())));
        }
        if let Some(on) = prefs.chat_notify {
            let sw = ui::switch(t, "st-chat-notify", on, self.chat_notify_saving)
                .role(gpui::Role::Switch)
                .aria_label(CHAT_NOTIFY)
                .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if on {
                        this.set_chat_notify(false, cx);
                    } else {
                        this.request_chat_notify_on(cx);
                    }
                }));
            let mut row = div().flex().flex_col().gap(px(10.)).child(Self::crow(
                t,
                CHAT_NOTIFY,
                Some(CHAT_NOTIFY_NOTE.into()),
                Some(sw.into_any_element()),
            ));
            if self.chat_notify_confirming && !on {
                let confirm = div()
                    .pt(px(8.))
                    .border_t_1()
                    .border_color(t.line)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(sb_core::chat_states::GAP))
                    .child(
                        ui::primary_btn(t, "st-chat-notify-confirm", 30.)
                            .px(px(12.))
                            .text_size(ui::font(12.5))
                            .child(CHAT_NOTIFY_CONFIRM)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.confirm_chat_notify_on(cx))),
                    )
                    .child(
                        ui::ghost(t, "st-chat-notify-cancel", Some("Cancel"), None)
                            .h(crate::ui::font(30.))
                            .px(px(10.))
                            .text_size(ui::font(12.5))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.cancel_chat_notify_confirm(cx))),
                    );
                row = row.child(confirm);
            }
            rows.push(row.into_any_element());
        }
        if rows.is_empty() {
            return None;
        }
        Some(Self::group(t, "Sub-chats", None, rows))
    }

    fn set_sub_notify(&mut self, on: bool, cx: &mut Context<Self>) {
        self.save_switch("sub_notify", on, |v| &mut v.sub_notify_saving, |p| &mut p.sub_notify, cx)
    }

    fn request_chat_notify_on(&mut self, cx: &mut Context<Self>) {
        if self.chat_notify_saving {
            return;
        }
        self.chat_notify_confirming = true;
        cx.notify();
    }

    fn cancel_chat_notify_confirm(&mut self, cx: &mut Context<Self>) {
        self.chat_notify_confirming = false;
        cx.notify();
    }

    fn confirm_chat_notify_on(&mut self, cx: &mut Context<Self>) {
        self.chat_notify_confirming = false;
        self.set_chat_notify(true, cx);
    }

    fn set_chat_notify(&mut self, on: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.chat_notify_saving, true) {
            return;
        }
        self.chat_notify_confirming = false;
        let put = |s: &mut AppState, val: Option<bool>| {
            s.prefs.as_mut().and_then(|p| std::mem::replace(&mut p.chat_notify, val))
        };
        let was = self.app.update(cx, |s, _| put(s, Some(on)));
        let epoch = self.app.read(cx).prefs_epoch;
        let (app, core) = (self.app.clone(), self.app.read(cx).page_core.clone());
        cx.spawn(async move |this, cx| {
            let body = if on {
                serde_json::json!({ "chat_notify": true, "chat_notify_confirm": true })
            } else {
                serde_json::json!({ "chat_notify": false })
            };
            let res = cx.background_executor().spawn(async move { core.set_prefs(&body) }).await;
            app.update(cx, |s, cx| {
                if s.prefs_epoch != epoch {
                    return;
                }
                match res {
                    Ok(()) => s.load_prefs(|_, _| {}, cx),
                    Err(e) => {
                        put(s, was);
                        s.toast("That change wasn't saved", Some(e.to_string()), true, cx);
                    }
                }
                cx.notify();
            });
            let _ = this.update(cx, |v, cx| {
                v.chat_notify_saving = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Whether every chat that stops at a plan limit goes on by itself. Not shown for a server that does not know it.
    fn at_reset_row(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let on = self.app.read(cx).prefs.as_ref()?.continue_at_reset?;
        let sw = ui::switch(t, "st-at-reset", on, self.reset_saving)
            .role(gpui::Role::Switch)
            .aria_label(AT_RESET)
            .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_at_reset(!on, cx)));
        let row = Self::crow(t, AT_RESET, Some(AT_RESET_NOTE.into()), Some(sw.into_any_element()));
        Some(Self::group(t, "When a limit stops a chat", None, vec![row]))
    }

    fn set_at_reset(&mut self, on: bool, cx: &mut Context<Self>) {
        self.save_switch("continue_at_reset", on, |v| &mut v.reset_saving, |p| &mut p.continue_at_reset, cx)
    }

    fn set_chat_starts(&mut self, on: bool, cx: &mut Context<Self>) {
        self.save_switch("chat_starts", on, |v| &mut v.starts_saving, |p| &mut p.chat_starts, cx)
    }

    /// Whether the home computer looks for newer model notes. Not shown for a server that does not know the setting.
    fn model_notes_row(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let on = self.app.read(cx).prefs.as_ref()?.model_notes_updates?;
        let sw = ui::switch(t, "st-model-notes", on, self.notes_saving)
            .role(gpui::Role::Switch)
            .aria_label(MODEL_NOTES)
            .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_model_notes(!on, cx)));
        Some(Self::row(t, MODEL_NOTES, Some(MODEL_NOTES_NOTE), sw.into_any_element()))
    }

    fn set_model_notes(&mut self, on: bool, cx: &mut Context<Self>) {
        self.save_switch("model_notes_updates", on, |v| &mut v.notes_saving, |p| &mut p.model_notes_updates, cx)
    }

    /// Saves a switch of the server's, one save at a time (`saving`). It moves at once, and goes back with the
    /// reason when that fails.
    fn save_switch(
        &mut self,
        key: &'static str,
        on: bool,
        saving: fn(&mut Self) -> &mut bool,
        field: fn(&mut ApiPrefs) -> &mut Option<bool>,
        cx: &mut Context<Self>,
    ) {
        if std::mem::replace(saving(self), true) {
            return;
        }
        let put =
            move |s: &mut AppState, on: Option<bool>| s.prefs.as_mut().and_then(|p| std::mem::replace(field(p), on));
        let was = self.app.update(cx, |s, _| put(s, Some(on)));
        let epoch = self.app.read(cx).prefs_epoch;
        let (app, core) = (self.app.clone(), self.app.read(cx).page_core.clone());
        cx.spawn(async move |this, cx| {
            let body = serde_json::json!({ key: on });
            let res = cx.background_executor().spawn(async move { core.set_prefs(&body) }).await;
            // The window may be closed by now. A failure is still told, on the board.
            app.update(cx, |s, cx| {
                if s.prefs_epoch != epoch {
                    return;
                }
                match res {
                    Ok(()) => s.load_prefs(|_, _| {}, cx),
                    Err(e) => {
                        put(s, was);
                        s.toast("Couldn't save this change. Try again.", Some(e.to_string()), true, cx);
                    }
                }
                cx.notify();
            });
            let _ = this.update(cx, |v, cx| {
                *saving(v) = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// A titled group of rows on a card, like the Mac's own Settings.
    pub(crate) fn group(t: &Theme, title: &str, sub: Option<&str>, rows: Vec<AnyElement>) -> AnyElement {
        let mut card = div().rounded(px(ui::R_CARD)).border_1().border_color(t.line).bg(t.bg).flex().flex_col();
        for (i, r) in rows.into_iter().enumerate() {
            card =
                card.child(div().px(px(14.)).py(px(11.)).when(i > 0, |d| d.border_t_1().border_color(t.line)).child(r));
        }
        div()
            .mt(px(22.))
            .flex()
            .flex_col()
            .gap(px(sb_core::chat_states::GAP))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(ui::font(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink2)
                            .child(title.to_string()),
                    )
                    .children(sub.map(|s| {
                        ui::wrap(s.to_string())
                            .text_size(ui::font(12.5))
                            .line_height(relative(1.45))
                            .text_color(t.faint)
                    })),
            )
            .child(card)
            .into_any_element()
    }

    /// One row on a group's card: the shared settings row (ui::setting_row).
    fn crow(t: &Theme, label: impl Into<SharedString>, note: Option<String>, ctl: Option<AnyElement>) -> AnyElement {
        ui::setting_row(t, label, note.map(SharedString::from), ctl).into_any_element()
    }

    /// A row whose control is a wide run of choices and whose note is a paragraph: the control sits under the
    /// words, always. Side by side, whether it wrapped depended on the note's length, so two such rows in one
    /// group came out different, one with its note squeezed into a narrow column.
    fn crow_under(t: &Theme, label: &'static str, note: impl Into<SharedString>, ctl: AnyElement) -> AnyElement {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(ui::setting_row(t, label, Some(note.into()), None))
            .child(div().flex().max_w_full().child(ctl))
            .into_any_element()
    }

    fn os_name(os: Option<&str>) -> &'static str {
        match os {
            Some("mac") => "macOS",
            Some("windows") => "Windows",
            Some("linux") => "Linux",
            _ => "",
        }
    }

    fn status_line(m: &ApiMachineRow) -> String {
        match (m.online, m.updated) {
            (Some(true), Some(u)) => format!("Online, checked {}", sb_core::fmt::ago(u, AppState::now())),
            (Some(true), None) => "Online".into(),
            (Some(false), _) => "Offline".into(),
            _ => "Status unknown".into(),
        }
    }

    fn versions_line(m: &ApiMachineRow) -> Option<String> {
        let v = m.versions.as_ref()?;
        let mut parts = vec![];
        if let Some(c) = &v.claude {
            parts.push(format!("Claude Code {c}"));
        }
        if let Some(a) = &v.agent {
            parts.push(format!("Helper {a}"));
        }
        (!parts.is_empty()).then(|| parts.join(", "))
    }

    fn text_field(&self, t: &Theme, id: &'static str, focused: bool) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .flex_1()
            .min_w(px(160.))
            .h(crate::ui::font(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .rounded(px(ui::R_CTRL))
            .border_1()
            .border_color(if focused { t.accent } else { t.line2 })
            .bg(t.bg)
            .text_size(ui::font(13.))
            .text_color(t.ink)
            .child(gpui_base::Input::new(&self.field))
    }

    fn edit_row(
        &self,
        t: &Theme,
        ids: (&'static str, &'static str, &'static str),
        focused: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_wrap()
            .gap(px(sb_core::chat_states::GAP))
            .child(self.text_field(t, ids.0, focused))
            .child(
                ui::primary_btn(t, ids.1, 32.)
                    .px(px(12.))
                    .text_size(ui::font(13.))
                    .aria_label("Save")
                    .child("Save")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_edit(cx))),
            )
            .child(
                ui::ghost(t, ids.2, Some("Cancel"), None)
                    .h(crate::ui::font(32.))
                    .px(px(10.))
                    .text_size(ui::font(13.))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.edit = None;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn machines(&self, t: &Theme, window: &Window, cx: &Context<Self>) -> AnyElement {
        if let Some(m) = self.machine.as_deref().and_then(|n| self.row_of(n)) {
            return self.machine_page(t, m, window, cx);
        }
        let mut body = div().child(Self::head(
            t,
            "Computers",
            "Your computers appear in board order. Choose one to manage its agents, folders, tools and capabilities.",
        ));
        let list = match &self.machines {
            None => {
                return body.child(ui::loading(t, "st-m-load", "Loading computers")).into_any_element();
            }
            Some(Err(e)) => {
                return body
                    .child(
                        ui::wrap(format!("Couldn't load computers. {e} Check your home computer and try again."))
                            .text_size(ui::font(13.))
                            .text_color(t.bad),
                    )
                    .into_any_element();
            }
            Some(Ok(m)) => m.machines.clone(),
        };
        let n = list.len();
        let hover = t.hover;
        // How each computer reaches home, from the server's keys report (nothing with keys off).
        let keys = self.app.read(cx).keys.server.clone().unwrap_or_default();
        let mut card = div().rounded(px(ui::R_CARD)).border_1().border_color(t.line).bg(t.bg).flex().flex_col();
        for (i, m) in list.into_iter().enumerate() {
            let os = Self::os_name(m.os.as_deref());
            let open = m.name.clone();
            let (up, down) = (m.name.clone(), m.name.clone());
            let folder = m.root_shown.clone().unwrap_or_else(|| "Home folder".into());
            card = card.child(
                ui::focusable_flat(div().id(SharedString::from(format!("st-m-{}", m.name))), t)
                    .role(gpui::Role::Button)
                    .aria_label(format!("Computer settings for {}", m.name))
                    .px(px(14.))
                    .py(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .active(|d| d.opacity(0.8))
                    .when(i == 0, |d| d.rounded_t(px(ui::R_CARD - 1.)))
                    .when(i + 1 == n, |d| d.rounded_b(px(ui::R_CARD - 1.)))
                    .when(i > 0, |d| d.border_t_1().border_color(t.line))
                    .child(
                        div().flex_none().relative().child(ui::machine_icon(&m.name, 22., t.dim)).child(
                            div()
                                .absolute()
                                .right(px(-2.))
                                .bottom(px(-1.))
                                .size(px(9.))
                                .rounded_full()
                                .border_2()
                                .border_color(t.bg)
                                .bg(match m.online {
                                    Some(true) => t.warm,
                                    Some(false) => t.bad,
                                    None => t.cold,
                                }),
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(sb_core::chat_states::GAP))
                                    .child(
                                        ui::wrap(m.label.clone())
                                            .text_size(ui::font(14.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(t.ink),
                                    )
                                    .child(div().text_size(ui::font(12.5)).text_color(t.faint).child(
                                        if os.is_empty() { m.name.clone() } else { format!("{os}, {}", m.name) },
                                    ))
                                    .when(m.needs_root, |d| d.child(ui::note_tag(t, "folder", "Choose start folder"))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .text_size(ui::font(12.5))
                                    .text_color(t.dim)
                                    .child(ui::icon("folder", 13., t.faint))
                                    .child(ui::wrap(folder).font_family(NUM)),
                            )
                            .child(
                                ui::wrap(machine_note(
                                    Self::status_line(&m),
                                    sb_core::keys::machine_line(&keys, &m.name),
                                    Self::versions_line(&m),
                                ))
                                .text_size(ui::font(12.))
                                .text_color(t.faint),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                ui::icon_btn(t, SharedString::from(format!("st-up-{}", m.name)), "up", 28.)
                                    .aria_label(format!("Move {} up", m.label))
                                    .when(i == 0, |d| d.opacity(0.35))
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.move_machine(&up, true, cx)
                                    })),
                            )
                            .child(
                                ui::icon_btn(t, SharedString::from(format!("st-down-{}", m.name)), "down", 28.)
                                    .aria_label(format!("Move {} down", m.label))
                                    .when(i + 1 == n, |d| d.opacity(0.35))
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.move_machine(&down, false, cx)
                                    })),
                            )
                            .child(div().ml(px(4.)).child(ui::icon("chev", 14., t.faint))),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_machine(open.clone(), cx))),
            );
        }
        body = body.child(card);
        if let Some(e) = &self.error {
            body = body.child(ui::wrap(e.clone()).mt(px(10.)).text_size(ui::font(13.)).text_color(t.bad));
        }
        let field = |inp: &Entity<InputState>, w: f32| {
            div()
                .w(px(w))
                .h(crate::ui::font(32.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(ui::R_CTRL))
                .border_1()
                .border_color(t.line2)
                .bg(t.bg)
                .text_size(ui::font(13.))
                .text_color(t.ink)
                .child(gpui_base::Input::new(inp))
        };
        let labeled = |l: &str, el: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(div().text_size(ui::font(12.)).text_color(t.dim).child(l.to_string()))
                .child(el)
        };
        if self.adding {
            let mut oss = ui::seg_box(t).max_w_full().flex_wrap();
            for (i, (v, l)) in [("mac", "macOS"), ("linux", "Linux"), ("windows", "Windows")].into_iter().enumerate() {
                oss = oss.child(ui::seg_btn(t, ("st-os", i), self.add_os == v, false).aria_label(l).child(l).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.add_os = v;
                        cx.notify();
                    }),
                ));
            }
            body = body.child(
                div()
                    .mt(px(16.))
                    .p(px(16.))
                    .rounded(px(ui::R_CARD))
                    .border_1()
                    .border_color(t.line)
                    .bg(t.bg)
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(ui::font(sb_core::chat_states::BODY))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink)
                            .child("Add a computer over SSH"),
                    )
                    .child(
                        ui::wrap(
                            "Switchboard uses your existing SSH keys. After connecting, choose where new chats start.",
                        )
                        .text_size(ui::font(12.5))
                        .text_color(t.dim),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(12.))
                            .child(labeled("Short ID", field(&self.add_id, 140.).into_any_element()))
                            .child(labeled("Name", field(&self.add_label, 180.).into_any_element()))
                            .child(labeled("Address", field(&self.add_target, 220.).into_any_element())),
                    )
                    .child(labeled("System", oss.into_any_element()))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(sb_core::chat_states::GAP))
                            .child(
                                ui::ghost(t, "st-add-x", Some("Cancel"), None)
                                    .h(crate::ui::font(32.))
                                    .px(px(10.))
                                    .text_size(ui::font(13.))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.edit_seq += 1;
                                        this.adding = false;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                ui::primary_btn(t, "st-add-go", 32.)
                                    .px(px(14.))
                                    .text_size(ui::font(13.))
                                    .aria_label("Add computer")
                                    .child("Add computer")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.add(cx))),
                            ),
                    ),
            );
        } else {
            body = body.child(
                div()
                    .mt(px(16.))
                    .flex()
                    .flex_wrap()
                    .gap(px(sb_core::chat_states::GAP))
                    .child(
                        ui::primary_btn(t, "st-pair", 34.)
                            .px(px(14.))
                            .text_size(ui::font(13.))
                            .child(ui::icon("plus", 14., t.on_accent))
                            .aria_label("Add a computer")
                            .child("Add a computer")
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| crate::files::open_pair(cx))),
                    )
                    .child(
                        ui::line_btn(t, "st-ssh", 34.)
                            .px(px(14.))
                            .text_size(ui::font(13.))
                            .aria_label("Add over SSH")
                            .child("Add over SSH")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.edit_seq += 1;
                                this.adding = true;
                                cx.notify();
                            })),
                    ),
            );
        }
        body.into_any_element()
    }

    /// Where this app finds the server (Settings > Server): the saved addresses, typed and learned, each with
    /// Remove, and a field to type one more.
    fn server_group(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        use gpui::AnimationExt;
        let sub = "This computer tries the last working address first. Remote access needs an address it can reach.";
        let app = self.app.read(cx);
        let saved = &app.settings.saved;
        let in_use = app.core.server().map(|u| sb_core::servers::key(&u));
        let now = crate::state::AppState::now();
        // Type an address: one the server doesn't list by itself (a Tailscale name, before leaving home).
        let add_row = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(sb_core::chat_states::GAP))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.))
                            .h(crate::ui::font(32.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .rounded(px(ui::R_CTRL))
                            .border_1()
                            .border_color(t.line2)
                            .bg(t.panel)
                            .text_size(ui::font(13.))
                            .text_color(t.ink)
                            .overflow_hidden()
                            .child(div().flex_1().min_w_0().child(gpui_base::Input::new(&self.addr))),
                    )
                    .child(
                        ui::line_btn(t, "st-srv-add", 32.)
                            .px(px(12.))
                            .text_size(ui::font(13.))
                            .aria_label("Add address")
                            .child("Add address")
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.add_address(window, cx))),
                    ),
            )
            .children(saved.port_change(self.addr.read(cx).value().trim()).map(|(old, next)| {
                ui::line_btn(t, "st-srv-port", 32.)
                    .px(px(12.))
                    .text_size(ui::font(13.))
                    .child(format!("Replace {old} with {next}"))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        let typed = this.addr.read(cx).value().to_string();
                        let current = this.app.read(cx).settings.saved.port_change(&typed);
                        if current != Some((old.clone(), next.clone())) {
                            return;
                        }
                        this.app.update(cx, |s, cx| {
                            if s.use_server(&next, cx).is_ok() {
                                s.remove_server(&old, cx);
                            }
                        });
                        this.addr.update(cx, |f, cx| f.set_value("", window, cx));
                        cx.notify();
                    }))
            }))
            .child(match &self.addr_err {
                Some(e) => ui::wrap(e.clone()).text_size(ui::font(12.)).text_color(t.bad),
                None => ui::wrap(
                    "If the port changed, enter the address with the new port, like studio.local:8140. Then choose Replace.",
                )
                .text_size(ui::font(12.))
                .text_color(t.faint),
            })
            .into_any_element();
        if saved.servers.is_empty() {
            let row = ui::wrap(
                "No saved addresses yet. Switchboard looks for your home computer on the local network and saves its \
                 addresses when it connects.",
            )
            .text_size(ui::font(13.))
            .text_color(t.faint)
            .into_any_element();
            return Self::group(t, "Server addresses", Some(sub), vec![row, add_row]);
        }
        let mut rows: Vec<AnyElement> = saved
            .servers
            .iter()
            .enumerate()
            .map(|(i, url)| {
                let note = saved.note(url);
                let learned = note.is_some_and(|n| n.learned);
                let mut words = vec![if learned {
                    match note.and_then(|n| n.kind.as_deref()) {
                        Some("lan") => "Local network address".to_string(),
                        Some("bonjour") => "Local network name".to_string(),
                        Some("tailscale") => "Tailscale address".to_string(),
                        Some("magicdns") => "Tailscale name".to_string(),
                        _ => "Learned".to_string(),
                    }
                } else {
                    "Added by you".to_string()
                }];
                let using = in_use.as_deref() == Some(sb_core::servers::key(url).as_str());
                let armed = self.addr_removing.as_ref().filter(|(u, _)| u == url).map(|(_, at)| *at);
                let arming = armed.is_some_and(|at| now - at < ARM_FOR);
                if using && arming {
                    words = vec![
                        "Switchboard is using this address. Select Remove again to delete it from the saved list."
                            .to_string(),
                    ];
                } else if using {
                    words.push(if app.error.is_some() { "trying this address" } else { "in use now" }.into());
                } else if let Some(f) = note.and_then(|n| n.failing_since) {
                    words.push(format!("not answering since {}", sb_core::fmt::ago(f, now)));
                } else if let Some(ok) = note.and_then(|n| n.last_ok) {
                    words.push(format!("last worked {}", sb_core::fmt::ago(ok, now)));
                }
                let shown = url.strip_prefix("http://").unwrap_or(url).to_string();
                let gone = url.clone();
                let ctl = ui::icon_btn(t, SharedString::from(format!("st-srv-x-{i}")), "x", 26.)
                    .aria_label("Remove")
                    .when(arming, |d| d.bg(t.bad.alpha(0.14)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let u = gone.clone();
                        // The one in use asks first: without it the app has to find the server again.
                        if using {
                            let at = this.addr_removing.as_ref().filter(|(x, _)| *x == u).map(|(_, at)| *at);
                            let now = crate::state::AppState::now();
                            match arm_click(at, now) {
                                ArmClick::Go => {}
                                ArmClick::Wait => return,
                                ArmClick::Arm => {
                                    this.addr_removing = Some((u, now));
                                    this.disarm_later(cx);
                                    return cx.notify();
                                }
                            }
                        }
                        this.addr_removing = None;
                        this.app.update(cx, |s, cx| s.remove_server(&u, cx));
                    }))
                    .into_any_element();
                let row = div().child(ui::setting_row(t, shown, Some(SharedString::from(words.join(", "))), Some(ctl)));
                if crate::acct_ui::reduce_motion() {
                    return row.into_any_element();
                }
                row.with_animation(
                    SharedString::from(format!("st-srv-in-{url}")),
                    gpui::Animation::new(ui::FADE).with_easing(gpui::ease_out_quint()),
                    |d, k| d.opacity(k),
                )
                .into_any_element()
            })
            .collect();
        rows.push(add_row);
        Self::group(t, "Server addresses", Some(sub), rows)
    }

    /// One machine: about it, its Claude folder, what Auto may count on it for, its MCP servers, and Remove.
    fn machine_page(&self, t: &Theme, m: ApiMachineRow, window: &Window, cx: &Context<Self>) -> AnyElement {
        let name = m.name.clone();
        let focused = self.field.focus_handle(cx).is_focused(window);
        let os = Self::os_name(m.os.as_deref());
        let back = ui::ghost(t, "st-back", Some("All computers"), Some("back"))
            .h(crate::ui::font(28.))
            .px(px(8.))
            .text_size(ui::font(13.))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.go(Section::Machines, cx)));
        let n1 = name.clone();
        let label = m.label.clone();
        let title = if self.edit == Some(Edit::Name(name.clone())) {
            self.edit_row(t, ("st-name", "st-name-save", "st-name-x"), focused, cx)
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(ui::machine_icon(&name, 30., t.ink2))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            ui::wrap(m.label.clone())
                                .text_size(ui::font(20.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(t.ink),
                        )
                        .child(ui::wrap(Self::status_line(&m)).text_size(ui::font(13.)).text_color(match m.online {
                            Some(true) => t.dim,
                            Some(false) => t.bad,
                            None => t.faint,
                        })),
                )
                .child(
                    ui::line_btn(t, "st-rename", 30.)
                        .px(px(12.))
                        .text_size(ui::font(13.))
                        .aria_label("Rename")
                        .child("Rename")
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.start_edit(Edit::Name(n1.clone()), label.clone(), window, cx)
                        })),
                )
                .into_any_element()
        };
        let mut body = div().flex().flex_col().child(div().mb(px(10.)).ml(px(-8.)).child(back)).child(title);
        if let Some(e) = &self.error {
            body = body.child(ui::wrap(e.clone()).mt(px(12.)).text_size(ui::font(13.)).text_color(t.bad));
        }

        // About
        let how = if m.via.as_deref() == Some("link") {
            "Connected through Switchboard".to_string()
        } else {
            format!("SSH connection to {}", m.target.clone().unwrap_or_default())
        };
        let v = m.versions.clone().unwrap_or_default();
        let unknown = if m.online == Some(true) {
            "Version unavailable. Update the helper on this computer."
        } else {
            "Available when this computer reconnects."
        };
        let mut kinds = div().flex().flex_wrap().gap(px(6.));
        for (value, label) in
            [("auto", "Detect"), ("laptop", "Laptop"), ("desktop", "Desktop"), ("mini", "Mini"), ("server", "Server")]
        {
            let id = name.clone();
            kinds = kinds.child(
                ui::line_btn(t, SharedString::from(format!("form-{value}")), 30.)
                    .aria_label(format!("{label}, {name}"))
                    .child(label)
                    .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                        v.send(serde_json::json!({"op":"form", "machine":id, "form":value}), cx);
                    })),
            );
        }
        let kind = sb_core::model::computer_kind(m.form.as_deref());
        let mut about = vec![];
        if let Some(on) = m.keep_awake {
            let id = name.clone();
            let label = if on { "Turn off" } else { "Turn on" };
            let control = ui::line_btn(t, "keep-awake", 32.).child(label).on_click(cx.listener(
                move |v, _: &ClickEvent, _, cx| {
                    v.send(serde_json::json!({"op":"keep_awake","machine":id,"keep_awake":!on}), cx);
                },
            ));
            let base_note = if m.has("keep_awake") {
                "While a chat works or this computer runs the server, ask the system to stay awake on power. Uses more energy. Stops on battery."
            } else {
                "Support unconfirmed. Update the helper and check the connection. Staying awake uses more energy and stops on battery."
            };
            let note = match m.awake_status_line() {
                Some(status) => format!("{status} {base_note}"),
                None => base_note.to_string(),
            };
            about.push(Self::crow_under(
                t,
                if on { "Keep awake when plugged in: on" } else { "Keep awake when plugged in: off" },
                note,
                control.into_any_element(),
            ));
        }
        about.extend([
            Self::crow(
                t,
                "System",
                None,
                Some(
                    div()
                        .text_size(ui::font(13.))
                        .text_color(t.dim)
                        .child(if os.is_empty() { "Unknown".to_string() } else { os.to_string() })
                        .into_any_element(),
                ),
            ),
            Self::crow(
                t,
                "ID",
                Some("This ID stays the same when you rename the computer.".into()),
                Some(
                    div()
                        .font_family(NUM)
                        .text_size(ui::font(13.))
                        .text_color(t.dim)
                        .child(name.clone())
                        .into_any_element(),
                ),
            ),
            Self::crow(t, "Connection", Some(how), None),
            Self::crow(
                t,
                "Switchboard helper",
                if v.agent.is_none() {
                    Some(unknown.into())
                } else {
                    Some("The helper version on this computer.".into())
                },
                v.agent.clone().map(|c| {
                    div().font_family(NUM).text_size(ui::font(13.)).text_color(t.dim).child(c).into_any_element()
                }),
            ),
        ]);
        if !self.app.read(cx).snap.machine(&name).is_some_and(agents_ui::says_claude) {
            let version = v
                .claude
                .clone()
                .map(|c| div().font_family(NUM).text_size(ui::font(13.)).text_color(t.dim).child(c).into_any_element());
            about.insert(3, Self::crow(t, "Claude Code", v.claude.is_none().then(|| unknown.into()), version));
        }
        let kind = match m.manual_form {
            Some(false) if m.form.is_some() => format!("Detect ({kind})"),
            Some(false) => "Computer".to_string(),
            _ => kind.to_string(),
        };
        about.push(Self::crow(t, "Kind", Some(kind), Some(kinds.into_any_element())));
        body = body.child(Self::group(t, "About this computer", None, about));

        let target = name.clone();
        body = body.child(
            ui::line_btn(t, "computer-setup", 30.)
                .aria_label("Preview shared setup")
                .child("Preview shared setup")
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.shared.setup = Some(target.clone());
                    this.go(Section::SharedFiles, cx);
                })),
        );
        // Install, Update, Sign in
        body = body.children(self.agents_group(t, &name, cx));
        body = body.children(self.subs_group(t, &m, cx));
        // Claude folder
        body = body.child(self.folder_group(t, &m, focused, cx));
        // Beyond it: Anywhere in home
        body = body.child(self.roam_group(t, &m, cx));
        // Remote commands from other computers (#225): off until turned on here
        body = body.children(self.remote_run_group(t, &m, cx));
        // Carry on elsewhere when this computer sleeps (#227): off until turned on here
        body = body.children(self.failover_group(t, &m, cx));
        // Capabilities
        body = body.child(self.caps_group(t, &m, window, cx));
        // MCP servers
        body = body.child(self.mcp_group(t, &m, cx));

        // Remove
        let now = AppState::now();
        let arming = self.removing.as_ref().is_some_and(|(n, at)| *n == name && now - at < ARM_FOR);
        let (n3, n4) = (name.clone(), name.clone());
        body = body.child(Self::group(
            t,
            "Remove",
            None,
            vec![Self::crow(
                t,
                "Remove this computer",
                Some(
                    "Remove this computer from the board. Its chats and files stay on it. You can add it again later."
                        .into(),
                ),
                Some(
                    ui::line_btn(t, "st-rm", 30.)
                        .px(px(12.))
                        .text_size(ui::font(13.))
                        .text_color(t.bad)
                        .when(arming, |d| d.bg(t.bad.alpha(0.12)))
                        .child(if arming { "Confirm removal" } else { "Remove" })
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            let now = AppState::now();
                            let armed = this.removing.as_ref().filter(|(n, _)| *n == n3).map(|(_, at)| *at);
                            match arm_click(armed, now) {
                                ArmClick::Go => {
                                    this.removing = None;
                                    this.machine = None;
                                    this.send(serde_json::json!({"op": "remove", "machine": n4}), cx);
                                }
                                ArmClick::Wait => {}
                                ArmClick::Arm => {
                                    this.removing = Some((n3.clone(), now));
                                    this.disarm_later(cx);
                                    cx.notify();
                                }
                            }
                        }))
                        .into_any_element(),
                ),
            )],
        ));
        body.child(div().h(px(20.))).into_any_element()
    }

    /// "Anywhere in home": chats and Files may use any folder in the machine's home folder, not only its Claude
    /// folder. Claude still asks before it works in a folder it was never let into.
    fn roam_group(&self, t: &Theme, m: &ApiMachineRow, cx: &Context<Self>) -> AnyElement {
        let knows = m.features.iter().any(|f| f == "places");
        let row = match m.roam {
            Some(on) if knows => {
                let name = m.name.clone();
                ui::option_row(
                    t,
                    "Allow home folder access",
                    "Let chats and Files use allowed folders in this computer's home folder. Private locations remain \
                     blocked. Claude Code can still ask for permission in a new folder.",
                    "When off, chats and Files can use the start folder and any places you've added.",
                    ui::switch(t, "st-roam", on, false)
                        .aria_label("Allow home folder access")
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.send(serde_json::json!({"op": "roam", "machine": name, "roam": !on}), cx)
                        }))
                        .into_any_element(),
                )
                .into_any_element()
            }
            _ if m.online == Some(true) => Self::crow(
                t,
                "Allow home folder access",
                Some(format!("Update the helper on {} to allow other folders.", m.label)),
                None,
            ),
            _ => Self::crow(
                t,
                "Allow home folder access",
                Some("Reconnect this computer to check folder access.".into()),
                None,
            ),
        };
        Self::group(t, "Other folders", None, vec![row])
    }

    /// "Allow remote commands" (#225): off by default until a person turns it on for this computer.
    fn remote_run_group(&self, t: &Theme, m: &ApiMachineRow, cx: &Context<Self>) -> Option<AnyElement> {
        if !m.has("remote_run") && m.remote_run != Some(true) {
            let why = ui::wrap("Update Switchboard on this computer to run remote commands here.")
                .text_size(ui::font(13.))
                .text_color(t.dim)
                .into_any_element();
            return Some(Self::group(t, "Remote commands", None, vec![why]));
        }
        let on = m.remote_run?;
        let name = m.name.clone();
        let row = ui::option_row(
            t,
            "Allow remote commands",
            "Let chats on other computers run one command on a copy of a project here. Secrets stay on each computer.",
            "When off, no chat or tool on another computer can run commands here.",
            ui::switch(t, "st-remote-run", on, false)
                .aria_label("Allow remote commands")
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.send(serde_json::json!({"op": "remote_run", "machine": name, "remote_run": !on}), cx)
                }))
                .into_any_element(),
        )
        .into_any_element();
        Some(Self::group(t, "Remote commands", None, vec![row]))
    }

    /// "Carry on when this computer sleeps" (#227): off by default until a person turns it on here.
    fn failover_group(&self, t: &Theme, m: &ApiMachineRow, cx: &Context<Self>) -> Option<AnyElement> {
        let on = self.app.read(cx).snap.failover.is_enabled(&m.name);
        if !m.has("workspace_snap") && !on {
            return None;
        }
        let name = m.name.clone();
        let row = ui::option_row(
            t,
            "Carry on when this computer sleeps",
            "Save after replies for chats on this computer unless you turn it off in chat details. Only chats marked Safe to repeat can move automatically.",
            "Off by default. Both copies stay intact if this computer wakes up, and pushing stays paused until you choose which copy to keep.",
            ui::switch(t, "st-sleep-failover", on, false)
                .aria_label("Carry on when this computer sleeps")
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let core = this.app.read(cx).core.clone();
                    let machine = name.clone();
                    let next = !on;
                    this.error = None;
                    cx.spawn(async move |this, cx| {
                        let res = cx
                            .background_executor()
                            .spawn(async move { core.failover_set_machine(&machine, next) })
                            .await;
                        let _ = this.update(cx, |v, cx| {
                            match res {
                                Ok(()) => {
                                    v.app.update(cx, |s, cx| s.refresh_in(std::time::Duration::from_millis(200), cx));
                                }
                                Err(e) => v.error = Some(e.to_string()),
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                }))
                .into_any_element(),
        )
        .into_any_element();
        let mut rows = vec![row];
        if on {
            let app = self.app.read(cx);
            let chats: Vec<(String, String, String, String, bool)> = app
                .snap
                .sessions()
                .into_iter()
                .filter(|s| s.machine == m.name && !s.stale && s.parent.is_none())
                .map(|s| {
                    let title = if s.title.trim().is_empty() { s.folder.clone() } else { s.title.clone() };
                    let safe = app.snap.failover.is_safe_to_repeat(&s.key);
                    (s.machine.clone(), s.sid.clone(), title, s.folder.clone(), safe)
                })
                .collect();
            if chats.is_empty() {
                rows.push(
                    ui::wrap("No active chats on this computer yet. Mark a chat safe to repeat here once it starts.")
                        .text_size(ui::font(12.))
                        .text_color(t.faint)
                        .into_any_element(),
                );
            } else {
                for (cm, csid, title, folder, safe) in chats {
                    let sub = if folder.is_empty() {
                        "Allow automatic carry-on if this computer sleeps.".to_string()
                    } else {
                        format!("{folder} · Allow automatic carry-on if this computer sleeps.")
                    };
                    let id = SharedString::from(format!("st-sleep-safe-{csid}"));
                    let next = !safe;
                    rows.push(
                        ui::option_row(
                            t,
                            title.clone(),
                            sub,
                            "",
                            ui::switch(t, id, safe, false)
                                .aria_label(format!("Safe to repeat: {title}"))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    let core = this.app.read(cx).core.clone();
                                    let (mname, sid) = (cm.clone(), csid.clone());
                                    this.error = None;
                                    cx.spawn(async move |this, cx| {
                                        let res = cx
                                            .background_executor()
                                            .spawn(async move { core.failover_mark_safe(&mname, &sid, next) })
                                            .await;
                                        let _ = this.update(cx, |v, cx| {
                                            match res {
                                                Ok(()) => {
                                                    v.app.update(cx, |s, cx| {
                                                        s.refresh_in(std::time::Duration::from_millis(200), cx)
                                                    });
                                                }
                                                Err(e) => v.error = Some(e.to_string()),
                                            }
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                }))
                                .into_any_element(),
                        )
                        .into_any_element(),
                    );
                }
            }
        }
        Some(Self::group(t, "Sleep handover", None, rows))
    }

    fn folder_group(&self, t: &Theme, m: &ApiMachineRow, focused: bool, cx: &Context<Self>) -> AnyElement {
        let name = m.name.clone();
        let shown = match &m.root_shown {
            Some(r) => sb_core::fmt::os_path(r, m.os.as_deref() == Some("windows")),
            None => "Home folder".into(),
        };
        let mut rows = vec![];
        if m.needs_root {
            let sug = m.root_suggest.clone().unwrap_or_else(|| "~".into());
            let (n1, s1) = (name.clone(), sug.clone());
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(10.))
                            .child(div().mt(px(1.)).child(ui::icon("info", 15., t.accent)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.))
                                    .child(
                                        ui::wrap("Where should new chats start?")
                                            .text_size(ui::font(13.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.ink),
                                    )
                                    .child(
                                        ui::wrap(format!(
                                            "Chats currently start in the home folder. Suggested start folder is {sug}."
                                        ))
                                        .text_size(ui::font(12.5))
                                        .line_height(relative(1.4))
                                        .text_color(t.dim),
                                    ),
                            ),
                    )
                    .child(
                        div().flex().flex_wrap().gap(px(sb_core::chat_states::GAP)).child(
                            ui::primary_btn(t, "st-root-sug", 30.)
                                .px(px(12.))
                                .text_size(ui::font(13.))
                                .child(format!("Use {sug}"))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.use_folder(n1.clone(), s1.clone(), cx)
                                })),
                        ),
                    )
                    .into_any_element(),
            );
        }
        if self.edit == Some(Edit::Root(name.clone())) {
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(sb_core::chat_states::GAP))
                    .child(
                        ui::wrap(if m.os.as_deref() == Some("windows") {
                            "Enter a folder path, such as C:\\Users\\you\\Work."
                        } else {
                            "Enter a folder path, such as ~/Work."
                        })
                        .text_size(ui::font(12.5))
                        .text_color(t.faint),
                    )
                    .child(self.edit_row(t, ("st-root", "st-root-save", "st-root-x"), focused, cx))
                    .into_any_element(),
            );
        } else if let Some(p) = self.picker.as_ref().filter(|p| p.machine == name) {
            rows.push(self.picker_view(t, p, cx));
        } else {
            let (n2, n3, root) = (name.clone(), name.clone(), m.root.clone().unwrap_or_default());
            let can_browse = m.has("root_dirs");
            rows.push(Self::crow(
                t,
                shown.clone(),
                Some(
                    "New chats and Files start here. Other allowed folders are available when you choose them.".into(),
                ),
                Some(
                    div()
                        .flex()
                        .gap(px(6.))
                        .when(can_browse, |d| {
                            d.child(
                                ui::line_btn(t, "st-root-pick", 30.)
                                    .px(px(12.))
                                    .text_size(ui::font(13.))
                                    .aria_label("Choose")
                                    .child("Choose")
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.browse(n2.clone(), String::new(), cx)
                                    })),
                            )
                        })
                        .child(
                            ui::ghost(t, "st-root-type", Some("Type a path"), None)
                                .h(crate::ui::font(30.))
                                .px(px(8.))
                                .text_size(ui::font(13.))
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                    this.picker = None;
                                    this.start_edit(Edit::Root(n3.clone()), root.clone(), window, cx)
                                })),
                        )
                        .into_any_element(),
                ),
            ));
        }
        Self::group(
            t,
            "Start folder",
            Some("New chats start here unless you choose another allowed folder. Files opens here too."),
            rows,
        )
    }

    fn picker_view(&self, t: &Theme, p: &Picker, cx: &Context<Self>) -> AnyElement {
        let hover = t.hover;
        let machine = p.machine.clone();
        // Breadcrumbs: ~ / Desktop / Claude, each one a step back up.
        let mut crumbs = div().flex().flex_wrap().items_center().gap(px(2.));
        let parts: Vec<&str> = p.path.split('/').filter(|s| !s.is_empty()).collect();
        for i in 0..=parts.len() {
            let to = parts[..i].join("/");
            let label = if i == 0 { "~".to_string() } else { parts[i - 1].to_string() };
            let last = i == parts.len();
            let m2 = machine.clone();
            if i > 0 {
                crumbs = crumbs.child(div().text_size(ui::font(13.)).text_color(t.faint).child("/"));
            }
            crumbs = crumbs.child(
                div()
                    .id(SharedString::from(format!("st-crumb-{m2}:{to}")))
                    .when(!last, |d| {
                        ui::focusable_flat(d, t).role(gpui::Role::Button).aria_label(format!("Go to {label}"))
                    })
                    .px(px(5.))
                    .py(px(2.))
                    .rounded(px(ui::R_CHIP))
                    .font_family(NUM)
                    .text_size(ui::font(13.))
                    .text_color(if last { t.ink } else { t.dim })
                    .when(last, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(label)
                    .when(!last, |d| {
                        d.cursor_pointer().hover(move |s| s.bg(hover)).on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| this.browse(m2.clone(), to.clone(), cx)),
                        )
                    }),
            );
        }
        // Scrolls: a home folder has more folders than fit here, and the ones past the edge must be reachable.
        let mut list = div()
            .id("st-dir-list")
            .flex()
            .flex_col()
            .max_h(px(260.))
            .overflow_y_scroll()
            .track_scroll(&self.dir_scroll);
        match &p.dirs {
            None => list = list.child(ui::loading(t, "st-dirs-load", "Loading folders").py(px(10.))),
            Some(Err(e)) => {
                list = list.child(
                    ui::wrap(format!("Couldn't load folders. {e} Check access or enter a path."))
                        .py(px(10.))
                        .text_size(ui::font(13.))
                        .text_color(t.bad),
                )
            }
            Some(Ok(d)) if d.folders.is_empty() => {
                list = list.child(
                    div()
                        .py(px(10.))
                        .text_size(ui::font(13.))
                        .text_color(t.faint)
                        .child("This folder has no subfolders."),
                )
            }
            Some(Ok(d)) => {
                for f in &d.folders {
                    let (m2, to) = (machine.clone(), f.path.clone());
                    list = list.child(
                        ui::focusable_flat(div().id(SharedString::from(format!("st-dir-{m2}:{to}"))), t)
                            .role(gpui::Role::Button)
                            .aria_label(format!("Open {}", f.name))
                            .flex_none()
                            .min_h(crate::ui::font(32.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(sb_core::chat_states::GAP))
                            .rounded(px(ui::R_ITEM))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .active(|d| d.opacity(0.8))
                            .child(ui::icon("folder", 14., t.dim))
                            .child(
                                ui::wrap(f.name.clone()).flex_1().min_w_0().text_size(ui::font(13.)).text_color(t.ink),
                            )
                            .when(f.kids, |d| d.child(ui::icon("chev", 12., t.faint)))
                            .on_click(
                                cx.listener(move |this, _: &ClickEvent, _, cx| this.browse(m2.clone(), to.clone(), cx)),
                            ),
                    );
                }
                // The machine lists at most this many.
                if d.folders.len() >= 400 {
                    list = list.child(
                        div()
                            .flex_none()
                            .px(px(8.))
                            .py(px(8.))
                            .text_size(ui::font(12.))
                            .text_color(t.faint)
                            .child("Showing 400 folders. Choose Type a path to open another."),
                    );
                }
            }
        }
        let pick = if p.path.is_empty() { "~".to_string() } else { format!("~/{}", p.path) };
        let (m3, pick2) = (machine.clone(), pick.clone());
        div()
            .flex()
            .flex_col()
            .gap(px(sb_core::chat_states::GAP))
            .child(crumbs)
            .child(div().p(px(4.)).rounded(px(ui::R_CTRL)).border_1().border_color(t.line).bg(t.panel).child(list))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(sb_core::chat_states::GAP))
                    .child(
                        ui::wrap("Open a folder, then choose Use this folder.")
                            .flex_1()
                            .min_w(px(180.))
                            .text_size(ui::font(12.5))
                            .text_color(t.faint),
                    )
                    .child(
                        ui::ghost(t, "st-pick-x", Some("Cancel"), None)
                            .h(crate::ui::font(30.))
                            .px(px(10.))
                            .text_size(ui::font(13.))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.picker = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        ui::primary_btn(t, "st-pick-use", 30.)
                            .px(px(12.))
                            .text_size(ui::font(13.))
                            .aria_label("Use this folder")
                            .child("Use this folder")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.use_folder(m3.clone(), pick2.clone(), cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    fn caps_group(&self, t: &Theme, m: &ApiMachineRow, window: &Window, cx: &Context<Self>) -> AnyElement {
        let name = m.name.clone();
        let sub = "Auto uses enabled tools, available memory, repositories and capabilities you add. If Claude chooses \
                   for Auto, these details go to Claude and use your Claude plan.";
        let c = match self.caps.get(&name) {
            None => {
                return Self::group(
                    t,
                    "Capabilities",
                    Some(sub),
                    vec![ui::loading(t, "st-caps-load", "Checking capabilities").into_any_element()],
                );
            }
            Some(Err(e)) => {
                return Self::group(
                    t,
                    "Capabilities",
                    Some(sub),
                    vec![
                        ui::wrap(format!("Couldn't check this computer. {e} Check that it's online and try again."))
                            .text_size(ui::font(13.))
                            .text_color(t.bad)
                            .into_any_element(),
                    ],
                );
            }
            Some(Ok(c)) => c.clone(),
        };
        let mut rows = vec![];
        let n1 = name.clone();
        let on = c.on;
        rows.push(Self::crow(
            t,
            "Let Auto send work here",
            Some(if on {
                c.can
                    .clone()
                    .map(|x| format!("Available to Auto: {x}"))
                    .unwrap_or_else(|| "Auto can choose this computer.".into())
            } else {
                "Auto won't choose this computer.".into()
            }),
            Some(
                ui::switch(t, "st-auto", on, false)
                    .aria_label("Let Auto send work here")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.set_caps(n1.clone(), serde_json::json!({"on": !on}), cx)
                    }))
                    .into_any_element(),
            ),
        ));
        match &c.tools {
            None => rows.push(Self::crow(
                t,
                "Capabilities unknown",
                Some(
                    c.error
                        .clone()
                        .map(|e| format!("This computer didn't respond. {e} Check its connection."))
                        .unwrap_or_else(|| "Waiting for this computer to respond.".into()),
                ),
                None,
            )),
            Some(tools) if tools.is_empty() => rows.push(Self::crow(
                t,
                "No developer tools found",
                Some("Auto can still use its free memory and repositories.".into()),
                None,
            )),
            Some(tools) => {
                for tool in tools {
                    let (n2, key, off) = (name.clone(), tool.key.clone(), c.off.clone());
                    let ton = tool.on;
                    rows.push(Self::crow(
                        t,
                        tool.name.clone(),
                        tool.detail.clone(),
                        Some(
                            ui::switch(t, SharedString::from(format!("st-cap-{}", tool.key)), ton, !on)
                                .aria_label(format!("Use {} for Auto", tool.name))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    let mut off = off.clone();
                                    if ton {
                                        off.push(key.clone());
                                    } else {
                                        off.retain(|k| k != &key);
                                    }
                                    this.set_caps(n2.clone(), serde_json::json!({"off": off}), cx)
                                }))
                                .into_any_element(),
                        ),
                    ));
                }
            }
        }
        // The user's own lines
        let mut own = div().flex().flex_col().gap(px(sb_core::chat_states::GAP)).child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(ui::font(13.5)).text_color(t.ink).child("Other capabilities"))
                .child(
                    ui::wrap(
                        "Describe anything Switchboard missed. Auto uses these descriptions when choosing a computer.",
                    )
                    .text_size(ui::font(12.5))
                    .text_color(t.faint),
                ),
        );
        for (i, line) in c.extra.iter().enumerate() {
            let (n3, rest) = (
                name.clone(),
                c.extra.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, x)| x.clone()).collect::<Vec<_>>(),
            );
            own = own.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(sb_core::chat_states::GAP))
                    .pl(px(10.))
                    .pr(px(4.))
                    .py(px(4.))
                    .rounded(px(ui::R_CTRL))
                    .bg(t.panel)
                    .child(ui::icon("check", 13., t.accent))
                    .child(ui::wrap(line.clone()).flex_1().min_w_0().text_size(ui::font(13.)).text_color(t.ink))
                    .child(
                        ui::icon_btn(t, SharedString::from(format!("st-extra-x-{i}")), "x", 24.)
                            .aria_label(format!("Remove capability {line}"))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.set_caps(n3.clone(), serde_json::json!({"extra": rest.clone()}), cx)
                            })),
                    ),
            );
        }
        let focused = self.extra.focus_handle(cx).is_focused(window);
        own = own.child(
            div()
                .flex()
                .gap(px(sb_core::chat_states::GAP))
                .child(
                    div()
                        .id("st-extra")
                        .flex_1()
                        .h(crate::ui::font(32.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .rounded(px(ui::R_CTRL))
                        .border_1()
                        .border_color(if focused { t.accent } else { t.line2 })
                        .bg(t.bg)
                        .text_size(ui::font(13.))
                        .text_color(t.ink)
                        .child(gpui_base::Input::new(&self.extra)),
                )
                .child(
                    ui::line_btn(t, "st-extra-add", 32.)
                        .px(px(12.))
                        .text_size(ui::font(13.))
                        .aria_label("Add capability")
                        .child("Add capability")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.add_extra(window, cx))),
                ),
        );
        rows.push(own.into_any_element());
        Self::group(t, "Capabilities", Some(sub), rows)
    }

    fn mcp_group(&self, t: &Theme, m: &ApiMachineRow, cx: &Context<Self>) -> AnyElement {
        let sub = "Switchboard reads Claude Code's personal, project and plugin settings. Your home computer receives \
                   server names, commands, filtered arguments and addresses, plus environment variable and header \
                   names. Saved key values stay on this computer. Adding a tool to the Library can also copy its \
                   code. This uses none of your plan.";
        let app = self.app.read(cx);
        let lib = app.lib();
        let rows: Vec<AnyElement> = match self.mcp.get(&m.name) {
            None => vec![ui::loading(t, "st-mcp-load", "Loading MCP servers").into_any_element()],
            Some(Err(e)) => vec![
                ui::wrap(e.clone())
                    .text_size(ui::font(13.))
                    .text_color(if m.online == Some(true) { t.bad } else { t.faint })
                    .into_any_element(),
            ],
            Some(Ok(x)) if x.servers.is_empty() => vec![
                ui::wrap("No MCP servers found in Claude Code's settings.")
                    .text_size(ui::font(13.))
                    .text_color(t.faint)
                    .into_any_element(),
            ],
            Some(Ok(x)) => {
                x.servers
                    .iter()
                    .map(|s| {
                        let mut uses = vec![];
                        if !s.env.is_empty() {
                            uses.push(format!("Environment variables: {}", s.env.join(", ")));
                        }
                        if !s.headers.is_empty() {
                            uses.push(format!("Header names: {}", s.headers.join(", ")));
                        }
                        let info = div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(sb_core::chat_states::GAP))
                                    .child(
                                        ui::wrap(s.name.clone())
                                            .text_size(ui::font(13.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.ink),
                                    )
                                    .child(ui::tag(t, &s.scope_label()))
                                    .children(s.kind.as_deref().map(|k| ui::tag(t, &k.to_uppercase())))
                                    .children(s.status.as_deref().map(|st| {
                                        div().text_size(ui::font(12.)).text_color(t.dim).child(st.to_string())
                                    })),
                            )
                            .child(
                                ui::wrap(s.line())
                                    .font_family(NUM)
                                    .text_size(ui::font(12.))
                                    .line_height(relative(1.4))
                                    .text_color(t.dim),
                            )
                            .when(!uses.is_empty(), |d| {
                                d.child(ui::wrap(uses.join(". ")).text_size(ui::font(12.)).text_color(t.faint))
                            });
                        // Add to library: plugins' servers already come from a plugin, so only the user's own ones.
                        let add = (lib.is_some() && s.scope != "plugin").then(|| {
                            let busy = app.lib_busy.contains(&format!("import:{}/mcp/{}", m.name, s.name));
                            let have = lib.and_then(|l| l.tool(&s.name.to_lowercase())).is_some();
                            let (machine, source) = (m.name.clone(), s.name.clone());
                            ui::line_btn(t, SharedString::from(format!("st-mcp-lib-{}", s.name)), 28.)
                                .px(px(10.))
                                .text_size(ui::font(12.5))
                                .when(busy, |d| d.opacity(0.55))
                                .child(ui::icon("cube", 13., t.dim))
                                .child(if busy {
                                    "Adding"
                                } else if have {
                                    "Update Library tool"
                                } else {
                                    "Add to Library"
                                })
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if !busy {
                                        this.import_one(machine.clone(), "mcp", source.clone(), cx)
                                    }
                                }))
                        });
                        div().flex().items_start().gap(px(12.)).child(info).children(add).into_any_element()
                    })
                    .collect()
            }
        };
        Self::group(t, "MCP servers", Some(sub), rows)
    }

    fn preset_armed(&self, i: usize, setup: &ApiSetup) -> Option<f64> {
        self.preset_removing.as_ref().filter(|(j, p, _)| *j == i && p == setup).map(|(_, _, at)| *at)
    }

    fn remove_preset(&mut self, i: usize, setup: &ApiSetup, cx: &mut Context<Self>) {
        if self.app.read(cx).prefs.as_ref().and_then(|p| p.presets.get(i)) != Some(setup) {
            return;
        }
        let now = AppState::now();
        match arm_click(self.preset_armed(i, setup), now) {
            ArmClick::Go => self.preset_removing = None,
            ArmClick::Wait => return,
            ArmClick::Arm => {
                self.preset_removing = Some((i, setup.clone(), now));
                self.disarm_later(cx);
                return cx.notify();
            }
        }
        let Some(mut rest) = self.app.read(cx).prefs.as_ref().map(|p| p.presets.clone()) else { return };
        rest.remove(i);
        self.save_field(serde_json::json!({"presets": rest}), rest, |p| Some(&mut p.presets), Some("Removed"), cx);
    }

    /// Show the edit right away. If saving fails, roll back just that field unless it changed in the meantime.
    fn save_field<T: Clone + PartialEq + 'static>(
        &self,
        body: serde_json::Value,
        next: T,
        field: impl Fn(&mut ApiPrefs) -> Option<&mut T> + 'static,
        success: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        self.app.update(cx, |s, cx| {
            // The summary model can be chosen before the first preferences reply.
            let previous = s.prefs.as_mut().and_then(&field).map(|slot| std::mem::replace(slot, next.clone()));
            s.call_prefs(
                cx,
                move |core| core.set_prefs(&body),
                move |s, res, cx| {
                    match res {
                        Ok(()) => {
                            if let Some(message) = success {
                                s.toast(message, None, false, cx);
                            }
                            s.load_prefs(|_, _| {}, cx);
                            s.refresh_in(std::time::Duration::from_millis(200), cx);
                        }
                        Err(e) => {
                            if let Some(previous) = previous
                                && let Some(slot) = s.prefs.as_mut().and_then(field)
                                && *slot == next
                            {
                                *slot = previous;
                            }
                            s.toast(e.to_string(), None, true, cx);
                        }
                    }
                    cx.notify();
                },
            );
            cx.notify();
        });
    }

    fn voice_settings(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let settings = &self.app.read(cx).settings;
        let key = crate::voice::shortcut(settings.voice_key.as_deref()).1.to_uppercase();
        let press = settings.voice_press;
        let mut choices = div().flex().flex_wrap().gap(px(4.));
        for (label, manual) in [("Hands-free", false), ("Press each turn", true)] {
            let option = ui::seg_btn(t, label, press == manual, false).aria_label(label).child(label);
            choices = choices.child(option.on_click(cx.listener(move |s, _: &ClickEvent, _, cx| {
                s.app.update(cx, |app, cx| {
                    app.settings.voice_press = manual;
                    app.save_settings();
                    cx.notify();
                });
                cx.notify();
            })));
        }
        for k in ["F6", "F7", "F8"] {
            let option = ui::seg_btn(t, k, key == k, false).aria_label(format!("Talk shortcut {k}")).child(k);
            choices = choices.child(option.on_click(cx.listener(move |s, _: &ClickEvent, _, cx| {
                s.app.update(cx, |app, cx| {
                    app.settings.voice_key = Some(k.into());
                    app.save_settings();
                    cx.notify();
                });
                cx.notify();
            })));
        }
        let helper = self.app.read(cx).settings.voice_helper;
        let toggle = ui::line_btn(t, "voice-helper", 26.)
            .role(gpui::Role::CheckBox)
            .aria_toggled(if helper { gpui::Toggled::True } else { gpui::Toggled::False })
            .aria_label(if helper { "Board helper on" } else { "Board helper off" })
            .child(if helper { "Board helper on" } else { "Board helper off" })
            .on_click(cx.listener(move |s, _: &ClickEvent, _, cx| {
                s.app.update(cx, |app, cx| {
                    app.settings.voice_helper = !helper;
                    app.save_settings();
                    cx.notify();
                });
                cx.notify();
            }));
        Self::group(
            t,
            "Voice calls",
            Some("Hands-free and Press each turn apply to your next call. The shortcut and board helper change now."),
            vec![
                choices.into_any_element(),
                Self::crow(
                    t,
                    "Board helper",
                    Some("When the board needs help, it sends your question, the last exchange, chat titles, states and up to three short replies to Claude Haiku. This uses your Claude plan.".into()),
                    Some(toggle.into_any_element()),
                ),
            ],
        )
    }

    fn new_sessions(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let model = app.prefs.as_ref().map(|p| p.summary_model.as_deref().unwrap_or("opus"));
        let presets = app.prefs.as_ref().map(|p| p.presets.as_slice()).unwrap_or_default();
        let mut seg = ui::seg_box(t).max_w_full().flex_wrap();
        // The server takes these two (server.py SUMMARY_MODELS); each shows while the machines' Claude Code offers it,
        // by the name of the version it points at today ("Opus 5.5").
        let menu = app.model_menu();
        let offered: Vec<(&'static str, String)> = ["opus", "sonnet"]
            .into_iter()
            .filter(|v| {
                app.models.as_ref().is_none_or(|l| l.models.is_empty() || l.models.iter().any(|m| m.id == *v))
                    || model == Some(*v)
            })
            .map(|v| (v, sb_core::actions::model_menu_name(&menu, v)))
            .collect();
        for (i, (v, l)) in offered.into_iter().enumerate() {
            let about = menu.iter().find(|m| m.id == v).and_then(|m| m.about.as_ref());
            let btn = ui::seg_btn(t, ("st-sum", i), model == Some(v), false)
                .aria_label(l.clone())
                .child(l.clone())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.save_field(
                        serde_json::json!({"summary_model": v}),
                        Some(v.to_string()),
                        |p| Some(&mut p.summary_model),
                        Some("Saved"),
                        cx,
                    )
                }));
            seg = seg.child(crate::modelcard::with_card(
                btn,
                ("st-sum-card", i),
                &l,
                sb_core::accounts::Agent::Claude,
                about,
            ));
        }
        let mut setups = vec![];
        if presets.is_empty() {
            setups.push(Self::crow(
                t,
                "No saved setups yet",
                Some("In New chat, save the model, effort, mode and flags you want to use again.".into()),
                None,
            ));
        }
        let now = AppState::now();
        for (i, p) in presets.iter().enumerate() {
            let mut bits = vec![];
            if let Some(m) = &p.model {
                bits.push(sb_core::fmt::model(m));
            }
            if let Some(e) = &p.effort {
                bits.push(format!("{e} effort"));
            }
            if let Some(m) = p.mode.as_deref().filter(|m| *m != "normal") {
                bits.push(m.to_string());
            }
            bits.extend(p.flags.iter().map(|f| f.join(" ")));
            let arming = self.preset_armed(i, p).is_some_and(|at| now - at < ARM_FOR);
            let setup = p.clone();
            setups.push(Self::crow(
                t,
                p.name.clone().unwrap_or_else(|| "Setup".into()),
                Some(if bits.is_empty() { "Defaults".into() } else { bits.join(", ") }),
                Some(
                    ui::ghost(
                        t,
                        SharedString::from(format!("st-preset-x-{i}")),
                        Some(if arming { "Remove saved setup" } else { "Remove" }),
                        None,
                    )
                    .h(crate::ui::font(28.))
                    .px(px(8.))
                    .text_size(ui::font(12.5))
                    .when(arming, |d| d.text_color(t.bad))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.remove_preset(i, &setup, cx)))
                    .into_any_element(),
                ),
            ));
        }
        div()
            .child(Self::head(
                t,
                "Chats",
                "Choose how new chats start, how Switchboard writes summaries and when idle chats go to sleep. You can \
                 also set limits for sub-chats.",
            ))
            .child(Self::group(
                t,
                "Summaries",
                None,
                vec![Self::crow(
                    t,
                    "Summary model",
                    Some(
                        "Switchboard sends a shortened conversation to Claude for a summary. This uses your Claude \
                         plan."
                            .into(),
                    ),
                    Some(seg.into_any_element()),
                )],
            ))
            .child(Self::group(
                t,
                "Saved setups",
                Some(
                    "Choose a saved setup in New chat, or use Defaults or Last used. Your home computer saves these \
                     choices. Saving a setup uses none of your plan.",
                ),
                setups,
            ))
            .child(self.voice_settings(t, cx))
            .children(self.chat_starts_row(t, cx))
            .children(self.idle_stop_row(t, cx))
            .into_any_element()
    }

    /// Quiet hours and hidden text: the home computer keeps them for every device. They change here once it has them, so a
    /// save that failed never looks done. Nothing for a server that doesn't know them.
    fn alert_rows(&self, t: &Theme, p: &sb_core::api::ApiPrefs, cx: &Context<Self>) -> Vec<AnyElement> {
        fn save(v: &mut SettingsView, body: serde_json::Value, cx: &mut Context<SettingsView>) {
            v.app.update(cx, |s, cx| {
                if !s.needs_home(cx) {
                    s.save_prefs(body, None, cx)
                }
            });
        }
        let mut rows = Vec::new();
        if let Some(q) = &p.quiet_hours {
            let on = q.on;
            let sw = ui::switch(t, "st-n-quiet", on, false).aria_label("Quiet hours").on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| save(this, serde_json::json!({"quiet_hours": {"on": !on}}), cx),
            ));
            rows.push(Self::crow(t, "Quiet hours", Some(QUIET_NOTE.into()), Some(sw.into_any_element())));
            if on {
                let time = |id: &'static str,
                            cur: &str,
                            other: &str,
                            pick: fn(&mut Self, String, &mut Context<Self>)| {
                    let items =
                        sb_core::api::ApiQuiet::times(cur, other).into_iter().map(|h| (h.clone(), h, None)).collect();
                    ui::pick_owned(
                        t,
                        cx,
                        id,
                        self.drop.is_open(id),
                        cur.into(),
                        items,
                        cur,
                        false,
                        |v| &mut v.drop,
                        pick,
                    )
                };
                let from = time("st-n-quiet-from", &q.from, &q.to, |v, h, cx| {
                    save(v, serde_json::json!({"quiet_hours": {"from": h}}), cx)
                });
                let to = time("st-n-quiet-to", &q.to, &q.from, |v, h, cx| {
                    save(v, serde_json::json!({"quiet_hours": {"to": h}}), cx)
                });
                let word = |s: &'static str| div().text_size(ui::font(12.5)).text_color(t.dim).child(s);
                let both = div()
                    .flex()
                    .items_center()
                    .gap(px(sb_core::chat_states::GAP))
                    .child(word("From"))
                    .child(from)
                    .child(word("to"))
                    .child(to);
                rows.push(Self::crow(t, "Quiet hours", None, Some(both.into_any_element())));
            }
        }
        if let Some(hide) = p.hide_alert_text {
            let sw =
                ui::switch(t, "st-n-hide", hide, false).aria_label("Hide notification text").on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| save(this, serde_json::json!({"hide_alert_text": !hide}), cx),
                ));
            rows.push(Self::crow(t, "Hide text", Some(HIDE_NOTE.into()), Some(sw.into_any_element())));
        }
        rows
    }

    fn notifications(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let on = self.app.read(cx).notify_on();
        let mac = Self::crow(
            t,
            "Show notifications on this computer",
            Some(
                "See the chat's name, its computer and what it needs. Select a notification to go to the chat. You can \
                 also get results from tasks you started. Turn on Finished chats under iPhone notifications to hear \
                 when a chat finishes after five minutes or more."
                    .into(),
            ),
            Some(
                ui::switch(t, "st-notify", on, false)
                    .aria_label("Show notifications on this computer")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.app.update(cx, |s, cx| {
                            s.settings.notify = Some(!on);
                            s.save_settings();
                            cx.notify();
                        })
                    }))
                    .into_any_element(),
            ),
        );
        let prefs = self.app.read(cx).prefs.clone();
        let mut phone: Vec<AnyElement> = match &prefs {
            None => vec![Self::missing_prefs(&self.app, t, "st-n-kinds", cx)],
            Some(p) if p.notify.is_empty() => vec![Self::crow(
                t,
                "Notification types",
                Some("Update the server on your home computer to choose which notifications you get.".into()),
                None,
            )],
            Some(p) => p
                .notify
                .iter()
                .map(|n| {
                    let (key, on) = (n.key.clone(), n.on);
                    Self::crow(
                        t,
                        n.label.clone(),
                        (!n.explain.is_empty()).then(|| n.explain.clone()),
                        Some(
                            ui::switch(t, SharedString::from(format!("st-n-{}", n.key)), on, false)
                                .aria_label(n.label.clone())
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    let body = sb_core::api::notify_body(&key, !on);
                                    let key = key.clone();
                                    this.save_field(
                                        body,
                                        !on,
                                        move |p| p.notify.iter_mut().find(|n| n.key == key).map(|n| &mut n.on),
                                        None,
                                        cx,
                                    );
                                }))
                                .into_any_element(),
                        ),
                    )
                })
                .collect(),
        };
        phone.extend(prefs.iter().flat_map(|p| self.alert_rows(t, p, cx)));
        div()
            .child(Self::head(
                t,
                "Notifications",
                "Choose which notifications you get on this computer and your iPhone. Some iPhone settings also affect \
                 notifications on your computers.",
            ))
            .child(Self::group(
                t,
                if ui::MAC { "On this Mac" } else { "On this computer" },
                Some("This computer only. Alerts appear while Switchboard is open in the background."),
                vec![
                    mac,
                    Self::crow(
                        t,
                        "Keep alerts on when I close the window",
                        Some("Close minimizes Switchboard. Quit stops alerts.".into()),
                        Some(
                            ui::switch(t, "background-alerts", self.app.read(cx).settings.background_alerts, false)
                                .aria_label("Keep alerts on when I close the window")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.app.update(cx, |s, cx| {
                                        s.settings.background_alerts = !s.settings.background_alerts;
                                        s.save_settings();
                                        cx.notify();
                                    })
                                }))
                                .into_any_element(),
                        ),
                    ),
                ],
            ))
            .children(self.sub_notify_row(t, cx))
            .child(Self::group(
                t,
                "On your iPhone",
                Some(
                    "Your home computer sends these alerts to every iPhone registered for notifications, even when \
                     Switchboard is closed on the phone. They use none of your plan.",
                ),
                phone,
            ))
            .children(self.phones_group(t, cx))
            .child(div().h(px(18.)))
            .child(self.push_block(t, "st-n-push", true, cx))
            .into_any_element()
    }

    /// iPhone notifications: what they are, and while the server has no push key, where it goes (from /api/prefs).
    /// `card`: the shared not-set-up card (the Notifications page); otherwise a row on a group's card.
    fn push_block(&self, t: &Theme, id: &'static str, card: bool, cx: &Context<Self>) -> AnyElement {
        let push = self.app.read(cx).prefs.as_ref().and_then(|p| p.push.clone());
        let Some(push) = push else {
            // The notification types above already show the pending read or retry.
            return if card && self.app.read(cx).prefs.is_none() {
                div().into_any_element()
            } else {
                Self::missing_prefs(&self.app, t, id, cx)
            };
        };
        if push.ready {
            return ui::setting_row(t, "iPhone notifications", Some(push.explain.into()), None).into_any_element();
        }
        let setup = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .text_size(ui::font(12.5))
            .text_color(t.ink2)
            .child("Configuration file on your home computer")
            .child(
                div()
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(ui::R_MIN))
                    .bg(t.panel3)
                    .font_family(NUM)
                    .text_size(ui::font(12.))
                    .child(push.setup.clone().unwrap_or_default()),
            );
        let guide = SharedString::from(format!("{id}-guide"));
        let open_guide = |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            crate::state::open_link(cx, &sb_core::brand::docs("apps/#iphone-notifications"))
        };
        let action = div().flex().flex_col().gap(px(10.)).child(setup).child(div().flex().child(if card {
            ui::setup_btn(t, guide, "Open the setup guide").on_click(open_guide)
        } else {
            ui::link(t, guide, "Open the setup guide").text_size(ui::font(12.5)).on_click(open_guide)
        }));
        if card {
            let title = if push.state.as_deref() == Some("broken") {
                "Couldn't send iPhone notifications"
            } else {
                "Set up iPhone notifications"
            };
            return ui::setup_card(t, "bolt", title, push.explain, Some(action.into_any_element())).into_any_element();
        }
        div()
            .flex()
            .flex_col()
            .gap(px(sb_core::chat_states::GAP))
            .child(ui::setting_row(t, "iPhone notifications", Some(push.explain.into()), None))
            .child(action)
            .into_any_element()
    }

    /// AI and your Claude setup: the opt-in switches, in two groups, as /api/prefs words them (server/options.py).
    fn privacy(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let head = Self::head(
            t,
            "AI and agent settings",
            "These options start off on a new home computer. Each one explains what it shares or changes and whether \
             it uses your plan.",
        );
        let prefs = self.app.read(cx).prefs.clone();
        let Some(prefs) = prefs.filter(|p| !p.options.is_empty()) else {
            let body = if self.app.read(cx).prefs.is_some() {
                ui::setup_card(
                    t,
                    "info",
                    "These settings need a newer server",
                    "Update the server on your home computer to manage these options.",
                    None,
                )
                .into_any_element()
            } else {
                Self::missing_prefs(&self.app, t, "st-pv-load", cx)
            };
            return div().child(head).child(body).into_any_element();
        };
        let group = |kind: &str, title: &str| {
            let mut rows: Vec<AnyElement> = prefs
                .options_of(kind)
                // where long chats are compacted has its own page, with a slider (Context window)
                .filter(|o| o.key != "setup_compact_window")
                .map(|o| {
                    let (key, on) = (o.key.clone(), o.on);
                    let sw = ui::switch(t, SharedString::from(format!("st-opt-{key}")), on, false)
                        .aria_label(o.label.clone())
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            let key = key.clone();
                            this.save_field(
                                sb_core::api::option_body(&key, !on),
                                !on,
                                move |p| p.options.iter_mut().find(|o| o.key == key).map(|o| &mut o.on),
                                Some("Saved"),
                                cx,
                            )
                        }));
                    ui::option_row(t, o.label.clone(), o.explain.clone(), o.off.clone(), sw.into_any_element())
                        .into_any_element()
                })
                .collect();
            if kind == "setup" && prefs.option("setup_compact_window").is_some() {
                let note = "Choose when Claude Code summarizes older messages on the Context window page.";
                rows.push(Self::crow(t, "Context window", Some(note.into()), None));
            }
            (!rows.is_empty()).then(|| Self::group(t, title, None, rows))
        };
        div()
            .child(head)
            .children(group("ai", "Features that use your Claude plan"))
            .children(group("setup", "Agent settings and shared information"))
            .child(Self::group(
                t,
                "iPhone notifications",
                Some(
                    "Manage iPhone alerts in Notifications. That page explains what is sent, who receives it and \
                     which alerts you can turn on.",
                ),
                vec![self.push_block(t, "st-pv-push", false, cx)],
            ))
            .into_any_element()
    }

    /// A percent setting: a switch (off is null) and, when on, a stepper with the number between.
    #[allow(clippy::too_many_arguments)]
    fn pct_ctl(
        &self,
        t: &Theme,
        id: &'static str,
        v: Option<f64>,
        def: f64,
        step: f64,
        mk: fn(Option<f64>) -> serde_json::Value,
        busy: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let name = match id {
            "bud-daily" => "daily budget",
            "bud-five" => "5-hour cap",
            "bud-hdaily" => "daily hard limit",
            "bud-hfive" => "5-hour hard limit",
            _ => "budget",
        };
        let send = move |this: &mut Self, nv: Option<f64>, cx: &mut Context<Self>| {
            this.app.update(cx, |s, cx| s.budget_op(mk(nv), cx))
        };
        let mut row = div().flex().items_center().gap(px(10.));
        if let Some(x) = v {
            let (dn, up) = pct_steps(x, step);
            let btn = |sfx: &str, label: &'static str, off: bool| {
                ui::seg_btn(t, SharedString::from(format!("{id}-{sfx}")), false, off || busy)
                    .aria_label(format!("{} {name}", if sfx == "dn" { "Decrease" } else { "Increase" }))
                    .role(gpui::Role::Button)
                    .px(px(0.))
                    .w(ui::font(28.))
                    .justify_center()
                    .text_size(ui::font(15.))
                    .child(label)
            };
            row = row.child(
                ui::seg_box(t)
                    .child(
                        btn("dn", "\u{2212}", dn >= x)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| send(this, Some(dn), cx))),
                    )
                    .child(
                        div()
                            .w(ui::font(58.))
                            .text_center()
                            .text_size(ui::font(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .font_features(ui::tnum())
                            .text_color(t.ink)
                            .child(pct(x)),
                    )
                    .child(
                        btn("up", "+", up <= x)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| send(this, Some(up), cx))),
                    ),
            );
        } else {
            row = row.child(div().text_size(ui::font(13.)).text_color(t.faint).child("Off"));
        }
        let on = v.is_some();
        row.child(
            ui::switch(t, SharedString::from(format!("{id}-sw")), on, busy)
                .aria_label(format!("Enable {name}"))
                .on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| send(this, if on { None } else { Some(def) }, cx)),
                ),
        )
        .into_any_element()
    }

    /// Budget: a daily share of the week, an optional 5-hour cap, and the hard limit that stops chats.
    fn budget(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let head = Self::head(
            t,
            "Budget",
            "Set warnings and limits for your account's usage. Switchboard uses the usage figures your account reports \
             to your home computer. Changing these settings uses none of your plan. A hard limit can block new \
             messages and ask working background chats to stop.",
        );
        let Some(b) = app.snap.budget.clone() else {
            return div()
                .child(head)
                .child(Self::group(
                    t,
                    "Budget settings need a newer server",
                    None,
                    vec![Self::crow(
                        t,
                        "Budget unavailable",
                        Some("Update the server on your home computer to set a budget.".into()),
                        None,
                    )],
                ))
                .into_any_element();
        };
        let busy = app.budget_busy;
        let (s, st) = (b.settings(), b.status());
        let hard = s.hard();
        let hard_on = hard.on == Some(true);
        // A plan that reports no 5-hour window gives a 5-hour cap nothing to check: say so, or it would never fire
        // without a word.
        let five_help = if app.snap.plan.five_unreported(AppState::now()) {
            "Your account hasn't reported a 5-hour limit. Switchboard can't check this setting until it does."
        } else {
            "Choose a percentage of your 5-hour allowance. This starts off."
        };
        let mut body = div().child(head);

        // Where today stands: lifted (with Undo), or the hard limit reached (with Lift for today).
        if st.lifted() {
            body = body.child(
                div()
                    .mt(px(18.))
                    .p(px(14.))
                    .rounded(px(ui::R_CARD))
                    .border_1()
                    .border_color(t.line)
                    .bg(t.bg)
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(ui::icon("unlock", 16., t.cold))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(ui::font(13.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.ink)
                                    .child("Lifted until midnight"),
                            )
                            .child(
                                ui::wrap(
                                    "New messages can go through until midnight. Your account's own limits still \
                                     apply.",
                                )
                                .text_size(ui::font(12.5))
                                .text_color(t.faint),
                            ),
                    )
                    .child(
                        ui::line_btn(t, "bud-unlift", 30.)
                            .px(px(12.))
                            .text_size(ui::font(13.))
                            .aria_label("Restore hard limit")
                            .child("Restore hard limit")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.app.update(cx, |s, cx| s.budget_op(serde_json::json!({"op": "unlift"}), cx))
                            })),
                    ),
            );
        } else if st.over_hard() {
            let why = if st.hard_reason.as_deref() == Some("five_hour") {
                "You've reached your 5-hour hard limit."
            } else {
                "You've reached today's hard limit."
            };
            body = body.child(
                div()
                    .mt(px(18.))
                    .p(px(14.))
                    .rounded(px(ui::R_CARD))
                    .border_1()
                    .border_color(t.bad.alpha(0.5))
                    .bg(t.bad.alpha(if t.dark { 0.12 } else { 0.07 }))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(ui::icon("lock", 18., t.bad))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(ui::font(sb_core::chat_states::BODY))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.ink)
                                    .child("Hard limit reached"),
                            )
                            .child(
                                ui::wrap(format!(
                                    "{why} New messages are blocked. Check the board for background chats that \
                                     couldn't be stopped."
                                ))
                                .text_size(ui::font(12.5))
                                .line_height(relative(1.4))
                                .text_color(t.dim),
                            ),
                    )
                    .child(
                        ui::primary_btn(t, "bud-lift", 32.)
                            .px(px(14.))
                            .text_size(ui::font(13.))
                            .aria_label("Lift hard limit until midnight")
                            .child("Lift hard limit until midnight")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.app.update(cx, |s, cx| s.budget_op(serde_json::json!({"op": "lift"}), cx))
                            })),
                    ),
            );
        }
        if let Some(sum) = st.summary.clone().filter(|x| !x.is_empty()) {
            body = body.child(
                ui::wrap(sum)
                    .mt(px(14.))
                    .text_size(ui::font(12.5))
                    .line_height(relative(1.45))
                    .text_color(if st.over_budget() { t.cold } else { t.dim }),
            );
        }

        body = body.child(Self::group(
            t,
            "Budget",
            Some("When you're over budget, each chat can warn you once a day."),
            vec![
                Self::crow(
                    t,
                    "Daily budget",
                    Some(
                        "Choose how much of your weekly allowance to use each day. 14.3% spreads it evenly over seven \
                         days."
                            .into(),
                    ),
                    Some(self.pct_ctl(
                        t,
                        "bud-daily",
                        s.daily,
                        14.3,
                        1.0,
                        |v| serde_json::json!({"op": "set", "daily": v}),
                        busy,
                        cx,
                    )),
                ),
                Self::crow(
                    t,
                    "5-hour cap",
                    Some(five_help.into()),
                    Some(self.pct_ctl(
                        t,
                        "bud-five",
                        s.five_hour,
                        50.0,
                        5.0,
                        |v| serde_json::json!({"op": "set", "five_hour": v}),
                        busy,
                        cx,
                    )),
                ),
            ],
        ));
        let mut hard_rows = vec![Self::crow(
            t,
            "Hard limit",
            Some(
                "Block new messages and try to stop working background chats once a day. Some chats may keep running."
                    .into(),
            ),
            Some(
                ui::switch(t, "bud-hard-sw", hard_on, busy)
                    .aria_label("Hard limit")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.app.update(cx, |s, cx| {
                            s.budget_op(serde_json::json!({"op": "set", "hard": {"on": !hard_on}}), cx)
                        })
                    }))
                    .into_any_element(),
            ),
        )];
        if hard_on {
            hard_rows.push(Self::crow(
                t,
                "Daily limit",
                Some("Block new messages when today's usage reaches this percentage of your weekly allowance.".into()),
                Some(self.pct_ctl(
                    t,
                    "bud-hdaily",
                    hard.daily,
                    20.0,
                    1.0,
                    |v| serde_json::json!({"op": "set", "hard": {"daily": v}}),
                    busy,
                    cx,
                )),
            ));
            hard_rows.push(Self::crow(
                t,
                "5-hour limit",
                Some(five_help.into()),
                Some(self.pct_ctl(
                    t,
                    "bud-hfive",
                    hard.five_hour,
                    80.0,
                    5.0,
                    |v| serde_json::json!({"op": "set", "hard": {"five_hour": v}}),
                    busy,
                    cx,
                )),
            ));
        }
        body.child(Self::group(t, "Hard limit", Some("Starts off. Turn it on to enforce the limits below."), hard_rows))
            .children(self.at_reset_row(t, cx))
            .into_any_element()
    }

    /// Claude in Chrome on each machine. There is no machine for all chats: each chat picks its own Chrome machine
    /// (the New sheet's Chrome line, or the chat's detail sheet), and Start fresh and Continue keep it.
    fn chrome(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let mut list = div().flex().flex_col();
        for m in &app.snap.machines {
            let (state, ok) = match &m.chrome {
                Some(c) if c.connected => ("Claude in Chrome is connected", true),
                Some(c) if c.connector => ("The Chrome connector is installed. No connection detected.", true),
                Some(c) if c.installed => {
                    ("Chrome is installed. Switchboard couldn't find the Claude Code connector.", false)
                }
                _ => ("Chrome status unavailable", false),
            };
            list = list.child(
                div()
                    .py(px(10.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(ui::icon("globe", 16., if ok { t.accent } else { t.faint }))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(ui::font(sb_core::chat_states::BODY))
                                    .text_color(t.ink)
                                    .child(m.label.clone()),
                            )
                            .child(div().text_size(ui::font(12.5)).text_color(t.faint).child(state)),
                    ),
            );
        }
        let none = !app.snap.machines.iter().any(|m| m.chrome.as_ref().is_some_and(|c| c.connector));
        let card = none.then(|| {
            div().mb(px(14.)).child(ui::setup_card(
                t,
                "globe",
                "No Chrome connector found",
                "No Chrome connector found. Check that the computer is online or open the setup guide.",
                Some(
                    ui::setup_btn(t, "st-chrome-guide", "Open the guide")
                        .on_click(|_, _, cx| {
                            crate::state::open_link(cx, &sb_core::brand::docs("settings/#chrome-machine"))
                        })
                        .into_any_element(),
                ),
            ))
        });
        div()
            .child(Self::head(
                t,
                "Chrome",
                "Choose which computer a Claude Code chat uses for Chrome in New chat or in the chat's details. \
                 Start fresh and Continue keep that choice. This page only checks Chrome's status. It doesn't read \
                 your browser history, cookies or sign-ins, or use your plan.",
            ))
            .children(card)
            .child(list)
            .into_any_element()
    }
}

impl SettingsView {
    fn check_space(&mut self, clear: bool, cx: &mut Context<Self>) {
        if self.checking_space {
            return;
        }
        self.checking_space = true;
        self.download_space = Some(if clear { "Clearing downloads…" } else { "Checking storage…" }.into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { crate::update::download_space(clear) }).await;
            let _ = this.update(cx, |v, cx| {
                v.checking_space = false;
                v.download_space = Some(result);
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(unix)]
    fn review_app(&mut self, scan: fn() -> Result<crate::removal::Review, String>, cx: &mut Context<Self>) {
        if self.removal.busy || self.removal.plan.is_some() {
            return;
        }
        self.removal.busy = true;
        self.removal.note = "Checking files…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { scan() }).await;
            let _ = this.update(cx, |v, cx| {
                v.removal.busy = false;
                v.removal.note.clear();
                match result {
                    Ok(plan) => v.removal.plan = Some(plan),
                    Err(e) => v.removal.note = e,
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(not(unix))]
    fn review_removal(&mut self, scan: fn() -> crate::removal_inventory::Inventory, cx: &mut Context<Self>) {
        if self.reviewing_removal || self.removal_inventory.is_some() {
            return;
        }
        self.reviewing_removal = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let inventory = cx.background_executor().spawn(async move { scan() }).await;
            let _ = this.update(cx, |view, cx| {
                view.reviewing_removal = false;
                view.removal_inventory = Some(inventory);
                cx.notify();
            });
        })
        .detach();
    }

    /// Updates: whether this build gets them, when it last looked, and Check now. A build without an update key
    /// says updates are off and links to how a build gets them.
    #[cfg(not(unix))]
    fn removal_panel(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let mut panel = div().mt(px(18.)).flex().flex_col().items_start().gap(px(10.)).text_color(t.ink);
        if self.reviewing_removal {
            return panel.child(ui::loading(t, "review-loading", "Checking files")).into_any_element();
        }
        let Some(inventory) = &self.removal_inventory else {
            return panel
                .child(ui::line_btn(t, "review", 32.).aria_label("Review removal").child("Review removal").on_click(
                    cx.listener(|v, _: &ClickEvent, _, cx| {
                        v.review_removal(crate::removal_inventory::Inventory::windows, cx);
                    }),
                ))
                .into_any_element();
        };
        panel = panel.child(ui::wrap(inventory.warning())).child(ui::wrap(
            "To remove Switchboard, open Windows Settings, then Apps, then Installed apps. Choose Uninstall for Switchboard. It removes the app, shortcuts and known cache files. Leave the settings option off to keep your settings and the link to your home computer.",
        )).child(ui::wrap(
            "Your chats and server stay here. The current uninstaller lists other files it will keep. If you have an older uninstaller, move your own files out of these folders first.",
        ));
        for line in &inventory.lines {
            panel = panel.child(ui::wrap(line.clone()).text_size(ui::font(13.)));
        }
        panel
            .child(ui::line_btn(t, "keep", 32.).aria_label("Cancel").child("Cancel").on_click(cx.listener(
                |v, _: &ClickEvent, _, cx| {
                    v.removal_inventory = None;
                    cx.notify();
                },
            )))
            .into_any_element()
    }

    #[cfg(unix)]
    fn check_helper_removal(&mut self, plan: crate::removal::Review, cx: &mut Context<Self>) {
        use crate::removal::{HelperCheck, check_helpers, needs_helpers, remove_helpers};
        let app = self.app.read(cx);
        let core = app.core.clone();
        let home = app.chat_home();
        let local = app.keys.node.as_ref().and_then(|n| n.machine.clone());
        let whole = plan.inventory.verified_server();
        let node = app.node.clone();
        let id = app.keys.node.as_ref().and_then(|n| n.id.clone());
        self.removal.busy = true;
        self.removal.note = "Checking helpers and waiting work…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let saved = plan.clone();
            let machine = local.clone();
            let (prepared, board) = cx
                .background_executor()
                .spawn(async move {
                    let prepared = check_helpers(&saved);
                    let board = if prepared.is_ok() { core.removal_board(machine.as_deref()).ok() } else { None };
                    (prepared, board)
                })
                .await;
            let proceed = this.update(cx, |v, cx| {
                cx.notify();
                let app = v.app.read(cx);
                let r = &mut v.removal;
                let previous = r.confirmation.take();
                r.busy = false;
                let (_, settings) = match &prepared {
                    Ok(pair) => pair,
                    Err(note) => {
                        r.note = note.clone();
                        r.plan = None;
                        return false;
                    }
                };
                let name = local.as_deref();
                let unchecked = !board.as_ref().is_some_and(|(_, complete)| *complete);
                let check = HelperCheck { home, local: local.clone(), settings: settings.clone(), unchecked };
                if (whole && (!crate::removal::local_home(app.core.server(), app.keys.node.as_ref())
                    || app.keys.node.as_ref().and_then(|n| n.id.clone()) != id))
                    || app.chat_home() != check.home
                    || app.keys.node.as_ref().and_then(|n| n.machine.as_deref()) != name
                    || r.plan.as_ref() != Some(&plan)
                    || previous.as_ref().is_some_and(|old| {
                        old.home != check.home || old.local != local || old.settings != check.settings
                    })
                {
                    r.note = "The home or settings changed, so review removal again.".into();
                    r.plan = None;
                } else if (whole && (unchecked || name.is_none()))
                    || !app.delivering.is_empty()
                    || app.jobs.iter().any(|j| !j.state.finished())
                    || app.settings.unsent.iter().any(|message| message.why.is_none())
                    || board.as_ref().is_some_and(|(b, _)| needs_helpers(b, name))
                    || needs_helpers(&app.snap, name)
                {
                    r.note = "Check active chats, waiting work and unsent messages before reviewing removal again.".into();
                    r.plan = None;
                } else if previous.is_none_or(|old| unchecked && !old.unchecked) {
                    r.note = if unchecked {
                        "Couldn’t verify waiting work for this computer at home. Remove helpers using local checks only?"
                    } else {
                        "Check that no other device is starting work here before you confirm."
                    }.into();
                    r.confirmation = Some(check);
                } else {
                    r.busy = true;
                    r.note = if whole { "Removing Switchboard…" } else { "Removing helpers…" }.into();
                    return true;
                }
                false
            });
            if !matches!(proceed, Ok(true)) {
                return;
            }
            let result = cx
                .background_executor()
                .spawn(async move {
                    prepared.and_then(|ready| {
                        if whole {
                            crate::removal::remove_home(plan, ready.1, &*node, id)
                        } else {
                            remove_helpers(&plan, ready)
                        }
                    })
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.removal.busy = false;
                v.removal.plan = None;
                v.removal.note = result.clone().err().unwrap_or_else(|| {
                    "Helper removal finished. Review the remaining files before removing the app.".into()
                });
                cx.notify();
            });
            if whole && result.is_ok() {
                cx.update(crate::view::request_quit);
            }
        })
        .detach();
    }

    #[cfg(unix)]
    fn removal_panel(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let r = &self.removal;
        let mut box_ = div().mt(px(18.)).flex().flex_col().items_start().gap(px(10.)).text_color(t.ink);
        if !r.note.is_empty() {
            box_ = box_.child(ui::wrap(r.note.clone()));
        }
        if r.busy {
            return box_.into_any_element();
        }
        let choose = |id: &'static str, title: &'static str| {
            ui::line_btn(t, id, 32.).aria_label(title).child(title).on_click(cx.listener(
                move |v, _: &ClickEvent, _, cx| {
                    let r = &mut v.removal;
                    if r.busy {
                        return;
                    }
                    if id == "keep" {
                        *r = Default::default();
                        cx.notify();
                        return;
                    }
                    v.review_app(crate::removal::review, cx);
                },
            ))
        };
        let Some(plan) = &r.plan else {
            return box_.child(choose("review", "Review app removal")).into_any_element();
        };
        let app = self.app.read(cx);
        let whole = plan.inventory.verified_server();
        let offer_home =
            whole && plan.helpers.is_some() && crate::removal::local_home(app.core.server(), app.keys.node.as_ref());
        box_ = box_
            .child(ui::wrap(if offer_home {
                "Removing only the app leaves the server and helper running. Both choices keep settings and history."
            } else {
                "The app and listed items go to Trash. Your server, chats, settings, keys and sign-ins stay."
            }))
            .child(ui::wrap(plan.inventory.warning()));
        for item in &plan.files.remove {
            box_ = box_.child(ui::wrap(format!("Move {} to Trash", item.path.display())).text_size(ui::font(13.)));
        }
        for (path, _) in &plan.extras {
            box_ = box_.child(ui::wrap(format!("Move {} to Trash", path.display())).text_size(ui::font(13.)));
        }
        let mut details = div().flex().flex_col().gap(px(sb_core::chat_states::GAP));
        if !plan.inventory.lines.is_empty() || !plan.files.keep.is_empty() {
            details = details.child("Removing only the app keeps these files and folders");
        }
        for line in &plan.inventory.lines {
            details = details.child(ui::wrap(line.clone()).text_size(ui::font(13.)));
        }
        for item in &plan.files.keep {
            let line = format!("{}\n{}", item.what.label(), item.path.display());
            details = details.child(ui::wrap(line).text_size(ui::font(13.)));
        }
        for (index, folder) in crate::removal::kept_folders(plan).into_iter().enumerate() {
            let title = format!("Open {}", folder.display());
            details = details.child(
                ui::line_btn(t, SharedString::from(format!("kept-folder-{index}")), 32.)
                    .aria_label(title.clone())
                    .child(title)
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        if !cfg!(any(test, feature = "shots")) {
                            let folder = folder.clone();
                            cx.spawn(async move |_, cx| {
                                let dir = cx
                                    .background_executor()
                                    .spawn(async move { folder.is_dir().then_some(folder) })
                                    .await;
                                if let Some(dir) = dir {
                                    cx.update(|cx| cx.open_with_system(&dir));
                                }
                            })
                            .detach();
                        }
                    })),
            );
        }
        if let Some(parts) = &plan.helpers
            && (!whole || offer_home)
        {
            let confirmation = r.confirmation.clone();
            let confirm = confirmation.is_some();
            let label = match &r.confirmation {
                Some(_) if whole => "Confirm removal and quit",
                None if whole && cfg!(target_os = "macos") => "Remove Switchboard from this Mac",
                None if whole => "Remove Switchboard from this computer",
                Some(check) if check.unchecked => "Remove after local checks only",
                Some(_) => "Confirm helper removal",
                None => "Remove matching helpers",
            };
            let reviewed = plan.clone();
            box_ = box_
                .child(ui::wrap(if whole {
                    "Remove the app, home server, downloads, hub and helper. Keep settings, history and chats."
                } else {
                    "Optional step before moving the app to the Trash"
                }))
                .when(!whole, |d| d.child(ui::wrap(parts.description())))
                .child(ui::line_btn(t, "remove-helpers", 34.).aria_label(label).child(label).on_click(cx.listener(
                    move |v, _: &ClickEvent, _, cx| {
                        let r = &mut v.removal;
                        if r.busy || r.plan.as_ref() != Some(&reviewed) || r.confirmation != confirmation {
                            return;
                        }
                        v.check_helper_removal(reviewed.clone(), cx);
                    },
                )));
            if confirm {
                return box_.child(choose("keep", "Cancel")).into_any_element();
            }
        }
        let plan = plan.clone();
        box_.child(choose("keep", "Cancel"))
            .child(
                ui::primary_btn(t, "remove-now", 34.)
                    .aria_label("Remove only the app")
                    .child("Remove only the app")
                    .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                        if v.removal.busy || v.removal.confirmation.is_some() || v.removal.plan.as_ref() != Some(&plan)
                        {
                            return;
                        }
                        v.removal.busy = true;
                        v.removal.note = "Moving the listed items to Trash…".into();
                        cx.notify();
                        let plan = plan.clone();
                        cx.spawn(async move |this, cx| {
                            let result = cx.background_executor().spawn(async move { crate::removal::run(plan) }).await;
                            let removed = result.is_ok();
                            let _ = this.update(cx, |v, cx| {
                                v.removal.busy = false;
                                v.removal.plan = None;
                                match result {
                                    Ok(()) => {
                                        v.removal.note = "App removed. Quit to finish.".into();
                                    }
                                    Err(e) => v.removal.note = e,
                                }
                                cx.notify();
                            });
                            // The person confirmed both actions even if Settings has closed.
                            if removed {
                                cx.update(crate::view::request_quit);
                            }
                        })
                        .detach();
                    })),
            )
            .child(details)
            .into_any_element()
    }

    fn updates(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let off = sb_core::update::off_reason().is_some();
        let ctl = if off {
            ui::ghost(t, "st-upd-how", Some("How updates work"), None)
                .h(crate::ui::font(32.))
                .px(px(10.))
                .text_size(ui::font(13.))
                .on_click(|_, _, cx| {
                    crate::state::open_link(cx, &sb_core::brand::docs("updates/#builds-without-updates"))
                })
                .into_any_element()
        } else {
            ui::ghost(t, "st-upd-check", Some(if app.update_busy { "Checking" } else { "Check now" }), None)
                .h(crate::ui::font(32.))
                .px(px(10.))
                .text_size(ui::font(13.))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.app.update(cx, |s, cx| s.look_for_update(cx))))
                .into_any_element()
        };
        // A version that was put back because it didn't start is not offered again until asked for.
        let ctl = if !off && app.rolled_back.is_some() && app.update.is_none() {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    ui::line_btn(t, "st-upd-retry", 32.)
                        .px(px(12.))
                        .text_size(ui::font(13.))
                        .aria_label("Offer this version again")
                        .child("Offer this version again")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.app.update(cx, |s, cx| s.retry_rolled_back(cx))
                        })),
                )
                .child(ctl)
                .into_any_element()
        } else {
            ctl
        };
        div()
            .child(Self::head(
                t,
                "Updates",
                &format!("Switchboard {}. Updating keeps your saved settings and setup choices.", sb_core::version()),
            ))
            .child(Self::row(t, "New versions", Some(&crate::update::status_line(app)), ctl))
            .child(Self::row(
                t,
                "App storage",
                self.download_space.as_deref(),
                div()
                    .flex()
                    .child(ui::ghost(t, "cache-size", Some("Check size"), None).on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            this.check_space(false, cx);
                        },
                    )))
                    .child(ui::ghost(t, "cache-clear", Some("Clear downloads"), None).on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            this.check_space(true, cx);
                        },
                    )))
                    .into_any_element(),
            ))
            .children(self.model_notes_row(t, cx))
            .child(ui::wrap("Remove Switchboard from this computer").font_weight(FontWeight::SEMIBOLD))
            .child(self.removal_panel(t, cx))
            .into_any_element()
    }
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(16. * ui::text_scale(self.app.read(cx).settings.ui_text_scale)));
        let body = self.body(window, cx);
        crate::frame::framed(window, &Theme::get(cx), "Settings", body)
    }
}

impl SettingsView {
    /// One line of the sidebar: an icon and a name, washed when it is the page shown. A keyboard stop.
    fn nav_item(t: &Theme, id: &str, label: &'static str, ic: &str, on: bool) -> gpui::Stateful<gpui::Div> {
        let hover = t.hover;
        ui::focusable_flat(div().id(SharedString::from(id.to_string())), t)
            .role(gpui::Role::Tab)
            .control_name(label)
            .aria_selected(on)
            .flex_none()
            .min_h(crate::ui::font(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(ui::R_CTRL))
            .cursor_pointer()
            .text_size(ui::font(13.5))
            .when(on, |d| d.bg(t.sel).text_color(t.ink).font_weight(FontWeight::SEMIBOLD))
            .when(!on, |d| d.text_color(t.ink2).hover(move |st| st.bg(hover)))
            .active(|d| d.opacity(0.8))
            .child(if ic == "mac" {
                ui::machine_icon("", 15., if on { t.ink } else { t.dim })
            } else {
                ui::icon(ic, 15., if on { t.ink } else { t.dim })
            })
            .child(ui::wrap(label).min_w_0().flex_1())
    }

    /// A section's line in the sidebar.
    fn nav_row(&self, t: &Theme, s: Section, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (label, ic) = s.nav();
        let on = self.section == s && (s != Section::Machines || self.machine.is_none());
        Self::nav_item(t, &format!("st-nav-{label}"), label, ic, on)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.go(s, cx)))
    }

    fn body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = Theme::get(cx);
        let hover = t.hover;
        // Screenshots: SB_SHOT_SCROLL=<px> shows a page further down (a machine's Capabilities and MCP servers, or the
        // Machines list's server addresses).
        #[cfg(feature = "shots")]
        if let Some(y) = std::env::var("SB_SHOT_SCROLL").ok().and_then(|v| v.parse::<f32>().ok()) {
            let list = (self.section == Section::Machines && self.machine.is_none() && self.machines.is_some())
                || self.section == Section::Server
                || self.section == Section::NewSessions;
            if list || self.machine.as_ref().is_some_and(|m| self.caps.contains_key(m) && self.mcp.contains_key(m)) {
                self.scroll.set_offset(gpui::point(px(0.), px(-y)));
            }
        }
        let mut nav = div()
            .id("st-nav")
            .role(gpui::Role::TabList)
            .aria_label("Settings pages")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.nav_scroll)
            .pt(px(14.))
            .pb(px(10.))
            .px(px(10.))
            .flex()
            .flex_col()
            .gap(px(2.));
        // Which of the list's lines is the page shown, counted as the list is built (`rows` lines so far).
        let (mut rows, mut shown) = (0usize, None);
        // Track by identity. Computers can appear or move while Tab is walking the sidebar.
        let mut previous = std::mem::take(&mut self.nav_stops);
        let mut stops = HashMap::new();
        let mut active = None;
        let mut focused = None;
        let mut stop = |id: String, selected: bool, index: Option<usize>| {
            let f = previous.remove(&id).unwrap_or_else(|| cx.focus_handle().tab_index(0).tab_stop(true));
            if selected {
                active = Some(f.clone());
            }
            if f.is_focused(window) {
                focused = index;
            }
            stops.insert(id, f.clone());
            f
        };
        for (i, (group, sections)) in NAV.into_iter().enumerate() {
            if !sections.iter().any(|s| in_sidebar(*s, &self.app.read(cx).keys)) {
                continue;
            }
            rows += 1;
            nav = nav.child(
                div()
                    .flex_none()
                    .h(crate::ui::font(24.))
                    .when(i > 0, |d| d.mt(px(12.)))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .text_size(ui::font(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.faint)
                    .child(group),
            );
            for &s in sections {
                if !in_sidebar(s, &self.app.read(cx).keys) {
                    continue;
                }
                if self.section == s && (s != Section::Machines || self.machine.is_none()) {
                    shown = Some(rows);
                }
                rows += 1;
                let f = stop(s.nav().0.into(), shown == Some(rows - 1), Some(rows - 1));
                nav = nav.child(self.nav_row(&t, s, cx).track_focus(&f));
                // Under Machines, each machine: its own page.
                if s == Section::Machines
                    && let Some(Ok(ms)) = &self.machines
                {
                    for m in &ms.machines {
                        let mon = self.section == Section::Machines && self.machine.as_deref() == Some(m.name.as_str());
                        let name = m.name.clone();
                        if mon {
                            shown = Some(rows);
                        }
                        rows += 1;
                        nav = nav.child(
                            ui::focusable_flat(div().id(SharedString::from(format!("st-nav-m-{}", m.name))), &t)
                                .track_focus(&stop(format!("computer-{name}"), mon, Some(rows - 1)))
                                .flex_none()
                                .role(gpui::Role::Tab)
                                .aria_selected(mon)
                                .control_name(format!(
                                    "{}, {}",
                                    m.label,
                                    match m.online {
                                        Some(true) => "online",
                                        Some(false) => "offline",
                                        None => "status unknown",
                                    }
                                ))
                                .min_h(crate::ui::font(30.))
                                .py(px(5.))
                                .pl(px(30.))
                                .pr(px(10.))
                                .flex()
                                .items_center()
                                .gap(px(sb_core::chat_states::GAP))
                                .rounded(px(ui::R_CTRL))
                                .cursor_pointer()
                                .text_size(ui::font(13.))
                                .when(mon, |d| d.bg(t.sel).text_color(t.ink).font_weight(FontWeight::SEMIBOLD))
                                .when(!mon, |d| d.text_color(t.dim).hover(move |st| st.bg(hover)))
                                .active(|d| d.opacity(0.8))
                                .child(div().flex_none().size(px(7.)).rounded_full().bg(match m.online {
                                    Some(true) => t.warm,
                                    Some(false) => t.bad,
                                    None => t.cold,
                                }))
                                .child(ui::wrap(m.label.clone()).flex_1().min_w_0())
                                .when(m.needs_root, |d| d.child(ui::icon("info", 13., t.accent)))
                                .on_click(
                                    cx.listener(move |this, _: &ClickEvent, _, cx| this.open_machine(name.clone(), cx)),
                                ),
                        );
                    }
                }
            }
        }
        // The app itself, at the bottom edge whatever the window's height: the list above scrolls, this stays.
        let mut foot =
            div().flex_none().px(px(10.)).py(px(8.)).flex().flex_col().gap(px(2.)).border_t_1().border_color(t.line);
        for s in NAV_FOOT {
            let f = stop(s.nav().0.into(), s == self.section, None);
            foot = foot.child(self.nav_row(&t, s, cx).track_focus(&f));
        }
        self.current_page = active;
        self.nav_stops = stops;
        let foot = foot.child(
            Self::nav_item(&t, "st-nav-about", "About", "info", false)
                .on_click(|_: &ClickEvent, _, cx| cx.defer(crate::about::open)),
        );
        // The page shown is brought into sight in the list when it changes (or the list does: the machines come a
        // moment after the window), never while the list is only being scrolled. It can be placed once the list
        // has been laid out with these lines, so until then another frame is asked for.
        let view = self.nav_scroll.bounds();
        if let Some(ix) = focused.or(shown) {
            let scale = ui::text_scale(self.app.read(cx).settings.ui_text_scale);
            let key = Some(nav_layout(ix, rows, f32::from(view.size.height), scale));
            if self.nav_reveal.0 != key {
                self.nav_reveal = (key, 8);
                // Bounds still describe the previous text size or list until layout.
                window.request_animation_frame();
            } else if self.nav_reveal.1 > 0 {
                let row = self
                    .nav_scroll
                    .bounds_for_item(ix)
                    .filter(|_| view.size.height > px(0.) && self.nav_scroll.children_count() == rows);
                match row {
                    Some(b) => {
                        let off = self.nav_scroll.offset();
                        let top = f32::from(b.top() - view.top());
                        let height = f32::from(view.size.height);
                        let mut bottom = f32::from(b.bottom() - view.top());
                        // Reveal whole computer rows with the overview, keeping the selected row visible.
                        if shown == Some(ix) && self.section == Section::Machines && self.machine.is_none() {
                            for next in ix + 1..rows {
                                let Some(row) = self.nav_scroll.bounds_for_item(next) else { break };
                                let end = f32::from(row.bottom() - view.top());
                                if end - top + NAV_MARGIN * 2. > height {
                                    break;
                                }
                                bottom = end;
                            }
                        }
                        if let Some(y) = reveal_offset(
                            top,
                            bottom,
                            height,
                            f32::from(off.y),
                            f32::from(self.nav_scroll.max_offset().y),
                            NAV_MARGIN,
                        ) {
                            // A small scroll can leave half the first heading under the fade.
                            let first =
                                self.nav_scroll.bounds_for_item(0).map_or(0., |b| f32::from(b.bottom() - view.top()));
                            let y = clear_heading(y, first, top, f32::from(self.nav_scroll.max_offset().y));
                            self.nav_scroll.set_offset(gpui::point(off.x, px(y)));
                        }
                        self.nav_reveal.1 = 0;
                    }
                    None => {
                        self.nav_reveal.1 -= 1;
                        window.request_animation_frame();
                    }
                }
            }
        }
        // More lines above or below than show: the list fades out at that edge, so a cut line reads as "scroll"
        // and never as the end of the list. Known from the frame before, so the first frame asks for a second.
        if view.size.height <= px(0.) {
            window.request_animation_frame();
        }
        let off = f32::from(self.nav_scroll.offset().y);
        let max = f32::from(self.nav_scroll.max_offset().y);
        let fade = |top: bool| {
            let (from, to) = if top { (t.bg, t.bg.opacity(0.)) } else { (t.bg.opacity(0.), t.bg) };
            div()
                .absolute()
                .left_0()
                .right_0()
                .h(px(22.))
                .when(top, |d| d.top_0())
                .when(!top, |d| d.bottom_0())
                .bg(gpui::linear_gradient(180., gpui::linear_color_stop(from, 0.), gpui::linear_color_stop(to, 1.)))
        };
        let nav = div()
            .flex_none()
            .w(px(NAV_W))
            .h_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .border_r_1()
            .border_color(t.line)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(nav)
                    .when(off < -1., |d| d.child(fade(true)))
                    .when(max > 1. && off > -max + 1., |d| d.child(fade(false)))
                    .child(ui::scrollbar(&self.nav_scroll)),
            )
            .child(foot);
        let body = match self.section {
            Section::Projects => self.project_page(&t, cx),
            Section::Appearance => self.appearance(&t, f32::from(window.viewport_size().width), cx),
            Section::Terminal => self.terminal(&t, cx),
            Section::NewSessions => self.new_sessions(&t, cx),
            Section::Context => {
                let app = self.app.clone();
                let page = window.use_keyed_state("st-context", cx, |window, cx| ContextPage::new(app, window, cx));
                page.into_any_element()
            }
            Section::Machines => self.machines(&t, window, cx),
            Section::Connections => self.connections(&t, cx),
            Section::Devices => self.devices(&t, cx),
            Section::Library => self.library(&t, window, cx),
            Section::SharedFiles => self.shared_files_page(&t, cx),
            Section::Notifications => self.notifications(&t, cx),
            Section::Chrome => self.chrome(&t, cx),
            Section::Budget => self.budget(&t, cx),
            Section::Updates => self.updates(&t, cx),
            Section::Server => div()
                .child(self.server(&t, cx))
                .child(div().h(px(18.)))
                .child(self.server_group(&t, cx))
                .into_any_element(),
            Section::Privacy => self.privacy(&t, cx),
        };
        div()
            .id("settings")
            .key_context("Settings")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &crate::view::Escape, window, cx| {
                if this.drop.any_open() {
                    this.drop.dismiss(window, cx);
                    cx.notify();
                } else if let Some(f) = &this.current_page {
                    window.focus(f, cx);
                } else {
                    window.focus(&this.focus, cx);
                }
            }))
            .on_action(|_: &crate::view::FocusNext, window, cx| window.focus_next(cx))
            .on_action(|_: &crate::view::FocusPrev, window, cx| window.focus_prev(cx))
            .size_full()
            .flex()
            .bg(t.panel)
            .font_family(crate::theme::UI)
            .text_color(t.ink)
            .child(nav)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(
                        div()
                            .id("st-body")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .px(px(32.))
                            .py(px(26.))
                            .child(div().max_w(px(PAGE_W)).child(body)),
                    )
                    .child(ui::scrollbar(&self.scroll)),
            )
    }
}

/// "14.3%", "20%".
fn pct(x: f64) -> String {
    if (x - x.round()).abs() < 0.05 { format!("{}%", x.round() as i64) } else { format!("{x:.1}%") }
}

#[cfg(test)]
mod tests {
    #[test]
    fn stop_idle_chats_offers_five_waits_from_never_to_a_day() {
        let c = super::IDLE_STOP_CHOICES;
        assert_eq!(c.map(|(h, _)| h), [0., 0.5, 2., 6., 24.]);
        assert_eq!(c.map(|(_, l)| l), ["Never", "30 minutes", "2 hours", "6 hours", "1 day"]);
        // the note says the new rule in plain words
        let n = super::IDLE_STOP_NOTE;
        assert!(n.contains("cache expires") && n.contains("memory is low"));
        assert!(n.len() <= 200, "two lines at most, not a wall of text");
        assert!(!n.contains('\u{2014}') && !n.contains('\u{2013}'), "no dashes");
    }

    #[test]
    fn quiet_hours_are_read_and_offer_only_times_the_server_takes() {
        use sb_core::api::{ApiPrefs, ApiQuiet};
        let read = |v| serde_json::from_value::<ApiPrefs>(v).unwrap();
        let p = read(
            serde_json::json!({"quiet_hours": {"on": true, "from": "22:15", "to": "07:00"}, "hide_alert_text": true}),
        );
        let q = p.quiet_hours.unwrap();
        assert_eq!((q.on, p.hide_alert_text), (true, Some(true)));
        let from = ApiQuiet::times(&q.from, &q.to);
        assert!(from.contains(&"22:15".into()), "a time set on a phone stays one of them");
        assert!(!from.contains(&"07:00".into()), "a start that is the end is refused");
        assert_eq!((from.len(), ApiQuiet::times(&q.to, &q.from).len()), (24, 24));
        let old = read(serde_json::json!({}));
        assert_eq!((old.quiet_hours, old.hide_alert_text), (None, None), "an older server: no rows");
    }

    #[test]
    fn stop_chats_held_by_a_leftover_command_offers_never_to_a_week() {
        let c = super::CMD_STOP_CHOICES;
        assert_eq!(c.map(|(h, _)| h), [0., 6., 24., 72., 168.]);
        assert_eq!(c.map(|(_, l)| l), ["Never", "6 hours", "1 day", "3 days", "1 week"]);
        // the server's default (a day) is one of them, and lit
        assert_eq!(super::wait_choice(&c, 24.0), Some(2));
        assert_eq!(super::wait_choice(&c, 0.0), Some(0));
        // a wait set elsewhere to something else lights none, and a click then sets one
        assert_eq!(super::wait_choice(&c, 48.0), None);
        assert_eq!(super::wait_choice(&super::IDLE_STOP_CHOICES, 0.5), Some(1));
        let n = super::CMD_STOP_NOTE;
        assert!(!n.contains('\u{2014}') && !n.contains('\u{2013}'), "no dashes");
        assert!(super::CMD_STOP_NOTE.contains("optional Claude check"));
        assert!(super::CMD_STOP_NOTE.len() <= 210, "two lines at most");
    }

    use super::*;

    #[test]
    fn every_section_is_in_the_sidebar_once() {
        let all = [
            Section::Projects,
            Section::SharedFiles,
            Section::Appearance,
            Section::Terminal,
            Section::NewSessions,
            Section::Context,
            Section::Machines,
            Section::Devices,
            Section::Connections,
            Section::Library,
            Section::Notifications,
            Section::Chrome,
            Section::Budget,
            Section::Updates,
            Section::Server,
            Section::Privacy,
        ];
        let shown: Vec<Section> = NAV.iter().flat_map(|(_, s)| s.iter().copied()).chain(NAV_FOOT).collect();
        for s in all {
            assert_eq!(shown.iter().filter(|x| **x == s).count(), 1, "{s:?}");
            assert!(!s.nav().0.is_empty());
        }
        assert_eq!(shown.len(), all.len());
        assert!(NAV.iter().all(|(name, s)| !name.is_empty() && !s.is_empty()));
    }

    #[test]
    fn the_machines_come_last_so_no_page_sits_under_a_list_that_grows() {
        let (name, last) = NAV[NAV.len() - 1];
        assert_eq!((name, last), ("Computers", &[Section::Machines][..]));
    }

    #[test]
    fn changing_only_text_size_reveals_the_selected_row_again() {
        let layout = |scale| nav_layout(12, 18, 500., scale);
        assert_ne!(layout(1.), layout(1.25));
        assert_ne!(layout(1.25), layout(1.5));
        assert_eq!(layout(1.5), layout(1.5));
    }

    #[test]
    fn a_small_reveal_clears_the_first_heading_when_there_is_room() {
        assert_eq!(clear_heading(-18., 38., 460., 200.), -38.);
        assert_eq!(clear_heading(-18., 50., 460., 200.), -50.);
        assert_eq!(clear_heading(-18., 50., 460., 30.), -30.);
        assert_eq!(clear_heading(-18., 50., 56., 200.), -18.);
    }

    #[test]
    fn the_selected_line_is_scrolled_into_sight_with_room_to_spare() {
        // A list 700 tall in a view of 500: it can scroll 200.
        let (view, max, m) = (500., 200., 26.);
        // In plain sight: left alone, wherever the list is.
        assert_eq!(reveal_offset(100., 132., view, 0., max, m), None);
        assert_eq!(reveal_offset(300., 332., view, -150., max, m), None);
        // Under the bottom edge (the audit's Server line under the pinned foot): up until it clears it by the margin.
        assert_eq!(reveal_offset(480., 512., view, 0., max, m), Some(-38.));
        // Showing, but closer to the edge than the margin: nudged.
        assert_eq!(reveal_offset(460., 492., view, 0., max, m), Some(-18.));
        // The last line: as far as the list goes, no further.
        assert_eq!(reveal_offset(658., 690., view, 0., max, m), Some(-200.));
        assert_eq!(reveal_offset(658., 690., view, -200., max, m), None, "already at the end");
        // Above the top edge after scrolling down: back down to it. The first line: to the very top.
        assert_eq!(reveal_offset(100., 132., view, -200., max, m), Some(-74.));
        assert_eq!(reveal_offset(14., 46., view, -200., max, m), Some(0.));
        // A list that fits never moves.
        assert_eq!(reveal_offset(480., 512., 600., 0., 0., m), None);
        assert_eq!(reveal_offset(580., 612., 600., 0., -3., m), None);
    }

    #[test]
    fn devices_is_in_the_sidebar_only_when_the_server_connects_with_keys() {
        use sb_core::keys::{Keys, Mode, Readiness};
        let shown = |k: &Keys| -> Vec<Section> {
            NAV.iter().flat_map(|(_, s)| s.iter().copied()).chain(NAV_FOOT).filter(|s| in_sidebar(*s, k)).collect()
        };
        // A server from before keys, and one with keys off: the sidebar as it always was.
        let before = shown(&Keys::default());
        assert!(!before.contains(&Section::Devices));
        assert_eq!(before.len(), 15);
        let off = Keys { server: Some(Readiness { keys: Mode::Off, ..Default::default() }), node: None };
        assert_eq!(shown(&off), before);
        // Keys off on a server that can turn them on: only the app on the home computer itself gets the page.
        let off_at = |here| Keys {
            server: Some(Readiness { keys: Mode::Off, switch: true, here, ..Default::default() }),
            node: None,
        };
        assert_eq!(shown(&off_at(false)), before);
        assert!(shown(&off_at(true)).contains(&Section::Devices));
        for mode in [Mode::Both, Mode::Only] {
            let on = Keys { server: Some(Readiness { keys: mode, ..Default::default() }), node: None };
            let with = shown(&on);
            assert_eq!(with.len(), before.len() + 1);
            let at = with.iter().position(|s| *s == Section::Devices).unwrap();
            assert_eq!(with[at + 1], Section::Server, "with Server, under Home computer");
        }
    }

    #[test]
    fn a_machines_line_says_how_it_is_connected_only_with_keys() {
        let v = Some("Node 0.8.22".to_string());
        assert_eq!(machine_note("Online".into(), None, v.clone()), "Online. Node 0.8.22", "as it always read");
        assert_eq!(machine_note("Online".into(), None, None), "Online");
        assert_eq!(machine_note("Online".into(), Some("Direct"), v), "Online. Direct. Node 0.8.22");
        assert_eq!(machine_note("Online".into(), Some("Through the relay"), None), "Online. Through the relay");
    }

    #[test]
    fn a_click_again_button_wants_a_real_second_click() {
        assert_eq!(arm_click(None, 100.), ArmClick::Arm);
        assert_eq!(arm_click(Some(100.), 100.1), ArmClick::Wait, "the second half of a double-click");
        assert_eq!(arm_click(Some(100.), 100.5), ArmClick::Go);
        assert_eq!(arm_click(Some(100.), 103.9), ArmClick::Go);
        assert_eq!(arm_click(Some(100.), 104.1), ArmClick::Arm, "it went back to its first label: this arms again");
        assert_eq!(arm_click(Some(100.), 99.), ArmClick::Arm, "the clock moved back");
    }

    #[test]
    fn budget_steps_land_on_round_numbers() {
        assert_eq!(pct_steps(14.3, 1.), (14., 15.));
        assert_eq!(pct_steps(14., 1.), (13., 15.));
        assert_eq!(pct_steps(50., 5.), (45., 55.));
        assert_eq!(pct_steps(52.5, 5.), (50., 55.));
        assert_eq!(pct_steps(100., 5.), (95., 100.));
        assert_eq!(pct_steps(99.5, 1.), (99., 100.));
        assert_eq!(pct_steps(1., 1.), (1., 2.), "not under 1");
        assert_eq!(pct_steps(3., 5.), (1., 5.));
        assert_eq!(pct_steps(0.5, 1.), (0.5, 1.), "a smaller value set elsewhere only goes up");
    }

    #[test]
    fn when_to_use_fits_what_the_server_takes() {
        assert_eq!(when_problem(&"x".repeat(300)), None);
        assert!(when_problem(&"\u{e9}".repeat(301)).unwrap().contains("entered 301."));
    }
}

#[cfg(test)]
mod view_tests {
    use super::*;
    use gpui::TestAppContext;

    pub(super) fn settings(section: Section, cx: &mut TestAppContext) -> gpui::WindowHandle<SettingsView> {
        cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| SettingsView::new(section, window, cx));
        cx.run_until_parked();
        w
    }

    #[gpui::test]
    fn tab_reads_settings_pages_in_sidebar_order(cx: &mut TestAppContext) {
        cx.update(crate::view::bind_keys);
        let w = settings(Section::Appearance, cx);
        let pages = w
            .update(cx, |v, _, cx| {
                let app = v.app.read(cx);
                NAV.iter()
                    .flat_map(|(_, pages)| pages.iter().copied())
                    .filter(|s| in_sidebar(*s, &app.keys))
                    .collect::<Vec<_>>()
            })
            .unwrap();
        for page in pages {
            cx.simulate_keystrokes(w.into(), "tab");
            assert_eq!(ui::probe_name(|| cx.simulate_keystrokes(w.into(), "f12")), page.nav().0);
        }
        cx.simulate_keystrokes(w.into(), "escape");
        assert_eq!(ui::probe_name(|| cx.simulate_keystrokes(w.into(), "f12")), "Appearance");
    }

    #[cfg(unix)]
    #[gpui::test]
    fn app_removal_review_is_async_and_reports_a_failed_scan(cx: &mut TestAppContext) {
        let w = settings(Section::Updates, cx);
        w.update(cx, |v, _, cx| {
            v.review_app(|| Err("Unavailable".into()), cx);
            v.review_app(|| panic!("duplicate scan"), cx);
            assert!(v.removal.busy && v.removal.plan.is_none());
        })
        .unwrap();
        cx.run_until_parked();
        w.update(cx, |v, _, _| assert!(!v.removal.busy && v.removal.note == "Unavailable")).unwrap();
    }

    #[cfg(not(unix))]
    #[gpui::test]
    fn removal_review_waits_for_one_scan(cx: &mut TestAppContext) {
        let w = settings(Section::Updates, cx);
        w.update(cx, |v, _, cx| {
            v.review_removal(crate::removal_inventory::Inventory::default, cx);
            v.review_removal(|| panic!("duplicate scan"), cx);
            assert!(v.reviewing_removal && v.removal_inventory.is_none());
        })
        .unwrap();
        cx.run_until_parked();
        w.update(cx, |v, _, _| assert!(!v.reviewing_removal && v.removal_inventory.is_some())).unwrap();
    }

    #[gpui::test]
    fn a_failed_switch_does_not_roll_back_the_next_home(cx: &mut TestAppContext) {
        let w = settings(Section::NewSessions, cx);
        w.update(cx, |v, _, cx| {
            v.app.update(cx, |s, _| {
                s.paired_home(Some("first"));
                s.chat_routes(Vec::new());
                s.prefs = Some(ApiPrefs { sub_notify: Some(false), ..Default::default() });
            });
            v.set_sub_notify(true, cx);
            v.app.update(cx, |s, _| {
                s.paired_home(Some("second"));
                s.prefs = Some(ApiPrefs { sub_notify: Some(true), ..Default::default() });
            });
        })
        .unwrap();
        cx.run_until_parked();
        w.update(cx, |v, _, cx| {
            assert!(!v.sub_notify_saving);
            assert!(v.app.read(cx).sub_notify_on());
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_changed_setup_in_the_same_row_needs_its_own_confirmation(cx: &mut TestAppContext) {
        let w = settings(Section::NewSessions, cx);
        w.update(cx, |v, _, cx| {
            let a = ApiSetup { name: Some("A".into()), ..Default::default() };
            let b = ApiSetup { name: Some("B".into()), ..Default::default() };
            v.preset_removing = Some((0, a.clone(), AppState::now() - 1.));
            v.app.update(cx, |s, _| {
                s.prefs = Some(ApiPrefs { presets: vec![b.clone()], ..Default::default() });
            });
            v.remove_preset(0, &a, cx);
            v.remove_preset(0, &b, cx);
            assert!(v.preset_armed(0, &b).is_some());
            assert_eq!(v.app.read(cx).prefs.as_ref().unwrap().presets, [b]);
        })
        .unwrap();
    }

    #[gpui::test]
    fn summary_choice_before_preferences_load_still_reports_a_failed_save(cx: &mut TestAppContext) {
        let w = settings(Section::NewSessions, cx);
        w.update(cx, |v, _, cx| {
            v.app.update(cx, |s, _| {
                s.prefs = None;
                s.toasts.clear();
            });
            v.save_field(
                serde_json::json!({"summary_model": "sonnet"}),
                Some("sonnet".to_string()),
                |p| Some(&mut p.summary_model),
                Some("Saved"),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
        w.update(cx, |v, _, cx| {
            let app = v.app.read(cx);
            assert!(app.prefs.is_none());
            assert!(app.toasts.iter().any(|t| t.bad));
        })
        .unwrap();
    }

    #[gpui::test]
    fn failed_edits_put_back_only_fields_that_still_show_the_edit(cx: &mut TestAppContext) {
        let w = settings(Section::NewSessions, cx);
        w.update(cx, |v, _, cx| {
            v.app.update(cx, |s, _| {
                s.prefs = Some(ApiPrefs { auto_stop_h: Some(2.), cmd_stop_h: Some(24.), ..Default::default() });
            });
            v.save_field(serde_json::json!({"auto_stop_h": 6}), Some(6.), |p| Some(&mut p.auto_stop_h), None, cx);
            v.save_field(serde_json::json!({"cmd_stop_h": 6}), Some(6.), |p| Some(&mut p.cmd_stop_h), None, cx);
            v.app.update(cx, |s, _| {
                let p = s.prefs.as_mut().unwrap();
                assert_eq!((p.auto_stop_h, p.cmd_stop_h), (Some(6.), Some(6.)));
                p.cmd_stop_h = Some(72.);
            });
        })
        .unwrap();
        cx.run_until_parked();
        w.update(cx, |v, _, cx| {
            let p = v.app.read(cx).prefs.as_ref().unwrap();
            assert_eq!((p.auto_stop_h, p.cmd_stop_h), (Some(2.), Some(72.)));
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_setup_returns_if_removing_it_fails(cx: &mut TestAppContext) {
        let w = settings(Section::NewSessions, cx);
        let a = ApiSetup { name: Some("A".into()), ..Default::default() };
        w.update(cx, |v, _, cx| {
            v.preset_removing = Some((0, a.clone(), AppState::now() - 1.));
            v.app.update(cx, |s, _| {
                s.prefs = Some(ApiPrefs { presets: vec![a.clone()], ..Default::default() });
            });
            v.remove_preset(0, &a, cx);
            assert!(v.app.read(cx).prefs.as_ref().unwrap().presets.is_empty());
        })
        .unwrap();
        cx.run_until_parked();
        w.update(cx, |v, _, cx| assert_eq!(v.app.read(cx).prefs.as_ref().unwrap().presets, [a])).unwrap();
    }

    #[gpui::test]
    fn settings_reads_the_library_only_where_needed(cx: &mut TestAppContext) {
        let w = settings(Section::Appearance, cx);
        w.update(cx, |v, _, cx| {
            assert_eq!(v.app.read(cx).lib_seq, 0);
            v.go(Section::Machines, cx);
            assert_eq!(v.app.read(cx).lib_seq, 1);
            v.go(Section::Machines, cx);
            assert_eq!(v.app.read(cx).lib_seq, 1);
            v.go(Section::Library, cx);
            assert_eq!(v.app.read(cx).lib_seq, 2);
        })
        .unwrap();
    }

    #[gpui::test]
    fn rapid_renames_leave_in_the_order_saved(cx: &mut TestAppContext) {
        let w = settings(Section::Machines, cx);
        w.update(cx, |v, window, cx| {
            for label in ["First", "Second"] {
                v.start_edit(Edit::Name("studio".into()), label.into(), window, cx);
                v.save_edit(cx);
            }
            let changes = v.changes.borrow();
            assert_eq!(changes[0].body["label"], "First");
            assert_eq!(changes[1].body["label"], "Second");
        })
        .unwrap();
        cx.run_until_parked();
        w.update(cx, |v, _, _| assert!(v.changes.borrow().is_empty())).unwrap();
    }

    #[gpui::test]
    fn machine_edits_belong_to_the_home_that_opened_them(cx: &mut TestAppContext) {
        let w = settings(Section::Machines, cx);
        w.update(cx, |v, window, cx| {
            v.machine = Some("studio".into());
            v.start_edit(Edit::Name("studio".into()), "Draft".into(), window, cx);
            v.app.update(cx, |s, cx| {
                s.prefs_epoch += 1;
                cx.notify();
            });
        })
        .unwrap();
        cx.run_until_parked();
        w.update(cx, |v, _, _| assert!(v.machine.is_none() && v.edit.is_none())).unwrap();
    }

    #[gpui::test]
    fn a_late_machine_list_cannot_replace_an_edit(cx: &mut TestAppContext) {
        let w = settings(Section::Machines, cx);
        w.update(cx, |v, window, cx| {
            v.start_edit(Edit::Name("studio".into()), "First".into(), window, cx);
            let edit = v.edit_seq;
            let old = v.next_machine_read();
            let save = v.next_machine_read();
            let row = ApiMachineRow { name: "studio".into(), ..Default::default() };
            v.start_edit(Edit::Root("studio".into()), "Draft".into(), window, cx);
            v.take_machines(save, ApiMachines { machines: vec![row], ..Default::default() });
            v.finish_machine_edit(edit);
            assert_eq!(v.edit, Some(Edit::Root("studio".into())));
            v.take_machines(old, ApiMachines::default());
            assert!(v.row_of("studio").is_some());
        })
        .unwrap();
    }

    #[gpui::test]
    fn two_quick_clicks_move_a_computer_two_places(cx: &mut TestAppContext) {
        let w = settings(Section::Machines, cx);
        w.update(cx, |v, _, cx| {
            let row = |n: &str| ApiMachineRow { name: n.into(), ..Default::default() };
            let list = ApiMachines { machines: vec![row("studio"), row("laptop"), row("tower")], ..Default::default() };
            v.machines = Some(Ok(list));
            // the answer to the first is not in at the second
            v.move_machine("studio", false, cx);
            v.move_machine("studio", false, cx);
            let order = v.order.clone().unwrap();
            assert_eq!(order.borrow().want, ["laptop", "tower", "studio"]);
            assert_eq!(order.borrow_mut().next().unwrap(), ["laptop", "tower", "studio"], "it goes out next");
        })
        .unwrap();
        // there is no server in a test, so it fails: said, and the list is as it was
        cx.run_until_parked();
        w.update(cx, |v, _, _| {
            assert!(v.error.is_some() && v.order.is_none());
            let Some(Ok(m)) = &v.machines else { panic!("the list is gone") };
            assert_eq!(m.machines[0].name, "studio");
        })
        .unwrap();
    }

    #[gpui::test]
    fn the_switch_for_chats_that_start_chats_goes_back_when_it_is_not_saved(cx: &mut TestAppContext) {
        let w = settings(Section::NewSessions, cx);
        w.update(cx, |v, _, cx| {
            let t = Theme::get(cx);
            for (sent, shown) in
                [("{}", false), (r#"{"chat_starts": false}"#, true), (r#"{"chat_starts": true}"#, true)]
            {
                v.app.update(cx, |s, _| s.prefs = serde_json::from_str(sent).ok());
                assert_eq!(v.chat_starts_row(&t, cx).is_some(), shown, "{sent}");
            }
            let on = |v: &SettingsView, cx: &gpui::App| v.app.read(cx).prefs.as_ref().unwrap().chat_starts;
            v.set_chat_starts(false, cx);
            assert_eq!(on(v, cx), Some(false), "it moves at once");
            v.set_chat_starts(true, cx);
            assert_eq!(on(v, cx), Some(false), "one save at a time");
        })
        .unwrap();
        // there is no server in a test: nothing can be saved
        cx.run_until_parked();
        w.update(cx, |v, _, cx| {
            let s = v.app.read(cx);
            assert_eq!(s.prefs.as_ref().unwrap().chat_starts, Some(true));
            assert!(s.toasts.iter().any(|t| t.title.contains("Couldn't save")));
            assert!(!v.starts_saving);
        })
        .unwrap();
    }

    #[gpui::test]
    fn the_switch_for_sub_chat_notifications_goes_back_when_it_is_not_saved(cx: &mut TestAppContext) {
        let w = settings(Section::Notifications, cx);
        w.update(cx, |v, _, cx| {
            let t = Theme::get(cx);
            for (sent, shown) in [("{}", false), (r#"{"sub_notify": false}"#, true), (r#"{"sub_notify": true}"#, true)]
            {
                v.app.update(cx, |s, _| s.prefs = serde_json::from_str(sent).ok());
                assert_eq!(v.sub_notify_row(&t, cx).is_some(), shown, "{sent}");
            }
            v.app.update(cx, |s, _| s.prefs = serde_json::from_str(r#"{"sub_notify": false}"#).ok());
            v.set_sub_notify(true, cx);
            assert_eq!(v.app.read(cx).prefs.as_ref().unwrap().sub_notify, Some(true), "it moves at once");
            assert!(v.sub_notify_saving);
        })
        .unwrap();
        cx.run_until_parked();
        w.update(cx, |v, _, cx| {
            assert_eq!(v.app.read(cx).prefs.as_ref().unwrap().sub_notify, Some(false));
            assert!(!v.sub_notify_saving);
        })
        .unwrap();
    }

    #[gpui::test]
    fn messages_between_chats_requires_two_step_confirmation_before_saving(cx: &mut TestAppContext) {
        let w = settings(Section::Notifications, cx);
        w.update(cx, |v, _, cx| {
            let t = Theme::get(cx);
            for (sent, shown) in
                [("{}", false), (r#"{"chat_notify": false}"#, true), (r#"{"chat_notify": true}"#, true)]
            {
                v.app.update(cx, |s, _| s.prefs = serde_json::from_str(sent).ok());
                assert_eq!(v.sub_notify_row(&t, cx).is_some(), shown, "{sent}");
            }
            v.app.update(cx, |s, _| s.prefs = serde_json::from_str(r#"{"chat_notify": false}"#).ok());
            // Step 1: clicking the switch opens confirmation without saving or flipping the pref
            v.request_chat_notify_on(cx);
            assert!(v.chat_notify_confirming);
            assert!(!v.chat_notify_saving, "nothing is saved before Confirm");
            assert_eq!(v.app.read(cx).prefs.as_ref().unwrap().chat_notify, Some(false));
            // Cancel closes the second step without saving
            v.cancel_chat_notify_confirm(cx);
            assert!(!v.chat_notify_confirming);
            assert!(!v.chat_notify_saving);
            assert_eq!(v.app.read(cx).prefs.as_ref().unwrap().chat_notify, Some(false));
            // Step 2: Confirm starts saving with chat_notify_confirm
            v.request_chat_notify_on(cx);
            v.confirm_chat_notify_on(cx);
            assert!(!v.chat_notify_confirming);
            assert!(v.chat_notify_saving);
            assert_eq!(v.app.read(cx).prefs.as_ref().unwrap().chat_notify, Some(true));
        })
        .unwrap();
        // No server in test: save fails and rolls back cleanly
        cx.run_until_parked();
        w.update(cx, |v, _, cx| {
            assert_eq!(v.app.read(cx).prefs.as_ref().unwrap().chat_notify, Some(false));
            assert!(!v.chat_notify_saving);
        })
        .unwrap();
    }

    #[gpui::test]
    fn the_switch_for_chats_at_a_limit_goes_back_when_it_is_not_saved(cx: &mut TestAppContext) {
        let w = settings(Section::Budget, cx);
        w.update(cx, |v, _, cx| {
            let t = Theme::get(cx);
            for (sent, shown) in [("{}", false), (r#"{"continue_at_reset": false}"#, true)] {
                v.app.update(cx, |s, _| s.prefs = serde_json::from_str(sent).ok());
                assert_eq!(v.at_reset_row(&t, cx).is_some(), shown, "{sent}");
            }
            v.set_at_reset(true, cx);
            assert_eq!(v.app.read(cx).prefs.as_ref().unwrap().continue_at_reset, Some(true), "it moves at once");
        })
        .unwrap();
        // there is no server in a test: nothing can be saved
        cx.run_until_parked();
        w.update(cx, |v, _, cx| {
            assert_eq!(v.app.read(cx).prefs.as_ref().unwrap().continue_at_reset, Some(false));
            assert!(!v.reset_saving);
        })
        .unwrap();
    }

    #[gpui::test]
    fn the_switch_for_model_notes_goes_back_when_it_is_not_saved(cx: &mut TestAppContext) {
        let w = settings(Section::Updates, cx);
        w.update(cx, |v, _, cx| {
            let t = Theme::get(cx);
            for (sent, shown) in
                [("{}", false), (r#"{"model_notes_updates": false}"#, true), (r#"{"model_notes_updates": true}"#, true)]
            {
                v.app.update(cx, |s, _| s.prefs = serde_json::from_str(sent).ok());
                assert_eq!(v.model_notes_row(&t, cx).is_some(), shown, "{sent}");
            }
            v.set_model_notes(false, cx);
            assert_eq!(v.app.read(cx).prefs.as_ref().unwrap().model_notes_updates, Some(false), "it moves at once");
            assert!(v.notes_saving && !v.starts_saving, "only this switch waits");
        })
        .unwrap();
        // there is no server in a test: nothing can be saved
        cx.run_until_parked();
        w.update(cx, |v, _, cx| {
            let s = v.app.read(cx);
            assert_eq!(s.prefs.as_ref().unwrap().model_notes_updates, Some(true));
            assert!(s.toasts.iter().any(|t| t.title.contains("Couldn't save")));
            assert!(!v.notes_saving);
        })
        .unwrap();
    }

    #[test]
    fn season_preview_tiles_fit_at_each_text_size() {
        for scale in [1., 1.25, 1.5] {
            let tile = season_tile_width(scale);
            assert!(tile * 2. + SEASON_TILE_GAP <= 720. - NAV_W - 64.);
            assert!((tile - 14. - 6.) / 2. - 12. - 10. >= 32. * scale);
        }
        assert!(season_tile_width(1.) * 4. + SEASON_TILE_GAP * 3. <= 900. - NAV_W - 64.);
    }

    #[gpui::test]
    fn a_scheme_only_pointed_at_goes_with_the_page_and_the_window(cx: &mut TestAppContext) {
        let w = settings(Section::Terminal, cx);
        let shown =
            |cx: &mut TestAppContext| cx.update(|cx| cx.try_global::<colors::Preview>().and_then(|p| p.0.clone()));
        let point = |cx: &mut TestAppContext| cx.update(|cx| colors::set_preview(Some("light".into()), cx));
        point(cx);
        w.update(cx, |v, _, cx| v.go(Section::Appearance, cx)).unwrap();
        assert_eq!(shown(cx), None, "another page");
        point(cx);
        w.update(cx, |_, window, _| window.remove_window()).unwrap();
        cx.run_until_parked();
        assert_eq!(shown(cx), None, "the window closed");
    }
}
