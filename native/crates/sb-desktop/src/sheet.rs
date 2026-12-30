//! The New session sheet: machine, mode, model, the first message and the folder (the machine's Claude folder by
//! default, a few recent ones, then the whole tree one level at a time, or a new folder inside the one picked).
//! Folder lists paint from the disk cache at once and refresh in the background.
//! v2: Auto, first in the machine row when a machine shares what it can do: Claude picks the machine (and the folder,
//! unless one is typed). While the message is typed, the rules preview the pick.

use crate::ui::ControlName;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, Focusable, FontWeight, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, canvas, div, prelude::*, px, relative,
};
use gpui_base::input::{InputEvent, InputState, TextareaState};
use sb_core::actions::ULTRA_MODEL;
use sb_core::actions::{MODES, ULTRA_NOTE, ultra_warn, valid_folder_name};
use sb_core::api::{ApiFolder, ApiFolderCheck, ApiPrefs, ApiSetup};
use sb_core::flags::{self, DIRS_MAX, Opts, PERMS};
use sb_core::{CoreError, NewRequest, fmt, names, places};

use crate::files::{FilesEvent, FilesView};
use crate::nav::{Closed, Nav};
use crate::state::AppState;
use crate::theme::{NUM, Theme};
use crate::ui;

#[path = "agymodel.rs"]
mod agymodel;
#[path = "agysheet.rs"]
mod agysheet;
#[path = "sheetmore.rs"]
mod sheetmore;
#[path = "sheetquick.rs"]
mod sheetquick;
#[path = "startfields.rs"]
mod startfields;
#[path = "switcher.rs"]
mod switcher;
use sheetmore::{INDENT, LABEL_W, More};
pub use sheetquick::ASK as QUICK_ASK;

type ResetReview = (&'static str, String, f64);
type TrustTarget = (String, String, String, bool, String, Option<ResetReview>);

fn reset_matches(shown: &Option<ResetReview>, timing: &str, account: &str, at: f64) -> bool {
    matches!(shown, Some((window, id, time)) if *window == timing && id == account && *time == at)
}

/// The first message box: its line height (13.5 px text at 1.5), padding, the rows it starts with, and the length at
/// which it shows how much is in it.
const MSG_LINE: f32 = 20.25;
const MSG_PAD: f32 = 22.;
const MSG_MIN_ROWS: usize = 3;
const EMPTY_ASK: &str = "First message (optional)";
const MSG_COUNT_FROM: usize = 1000;

/// What is typed in the New session sheet, kept on disk as it changes so a crash or a close never loses it. It comes
/// back the next time the sheet opens, until it starts or the person clears it.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Draft {
    #[serde(default)]
    pub uncertain: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uploads: Vec<String>,
    #[serde(default)]
    pub msg: String,
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub setup: ApiSetup,
    #[serde(default)]
    pub choice: Option<DraftChoice>,
    #[serde(default)]
    pub saved: f64,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DraftChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    extra: Option<startfields::Extra>,
    account: Option<String>,
    codex_bare: bool,
    codex_model: String,
    codex_effort: String,
    acp: Option<(String, String, String)>,
}

impl Draft {
    pub(crate) fn is_current(&self, path: &std::path::Path) -> bool {
        // (the time may come back from the file a hair different, and a draft that was sent must not stay)
        let same = |d: Draft| (d.saved - self.saved).abs() < 1e-3 && Draft { saved: self.saved, ..d } == *self;
        Self::load(path, AppState::now()).is_some_and(same)
    }

    fn clear_if_current(&self, path: &std::path::Path) {
        if self.is_current(path) {
            Self::default().save(path);
        }
    }

    pub fn load(path: &std::path::Path, _now: f64) -> Option<Draft> {
        let d: Draft = crate::save::read_json(path)?;
        (!d.msg.trim().is_empty()).then_some(d)
    }

    /// Writes it, or removes the file when there is no message to keep. In the background (save.rs), so typing never
    /// waits for the disk.
    pub fn save(&self, path: &std::path::Path) {
        if let Some(w) = self.write(path) {
            crate::save::save(w);
        }
    }

    fn tracked(&self, path: &std::path::Path) -> crate::save::Receipt {
        self.write(path).map(crate::save::tracked).unwrap_or_else(crate::save::Receipt::failed)
    }

    fn write(&self, path: &std::path::Path) -> Option<crate::save::Write> {
        let bytes = if self.msg.trim().is_empty() {
            None
        } else {
            match serde_json::to_vec_pretty(self) {
                Ok(b) => Some(b),
                Err(e) => {
                    log::warn!("could not keep the New session draft: {e}");
                    return None;
                }
            }
        };
        Some(crate::save::Write { path: path.to_path_buf(), bytes, bak: sb_core::durable::Bak::None, force: false })
    }
}

/// The machine name the server takes for Auto.
pub const AUTO_MACHINE: &str = "auto";

/// A folder Auto may be pointed at: up to six names joined by "/", like the web app's AUTO_FOLDER_RE.
pub fn valid_auto_folder(v: &str) -> bool {
    let parts: Vec<&str> = v.split('/').collect();
    !v.is_empty()
        && parts.len() <= 6
        && parts.iter().all(|p| {
            (1..=64).contains(&p.len())
                && p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ' ' | '-'))
        })
}

/// 52340 as "52,340".
fn thousands(n: usize) -> String {
    let d = n.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "Has Xcode 26." as the middle of a sentence: "has Xcode 26".
fn lc_first(t: &str) -> String {
    let t = t.trim().trim_end_matches('.');
    let mut ch = t.chars();
    match (ch.next(), ch.next()) {
        (Some(a), Some(b)) if a.is_ascii_uppercase() && b.is_ascii_lowercase() => {
            format!("{}{}", a.to_ascii_lowercase(), &t[1..])
        }
        _ => t.to_string(),
    }
}

/// The rules' preview of where Auto would run it.
#[derive(Clone)]
enum Preview {
    Pick { label: String, why: String, others: Vec<String>, typed: bool },
    Off(String),
}

pub enum SheetEvent {
    Close,
    /// The server took it and "Open its terminal" is on: the window opens a tab that waits for the job.
    Started {
        job: String,
        machine: String,
        label: String,
        title: String,
    },
    /// Only from the harbor's box (sheetquick.rs): show it as the whole sheet, and why it couldn't start.
    More,
    Failed(String),
}

// A blank editor opens an empty chat. Otherwise indentation belongs to the message.
fn first_message(text: String) -> String {
    if text.trim().is_empty() { String::new() } else { text }
}

pub struct NewSheet {
    app: Entity<AppState>,
    /// The open dropdown (effort or permissions), if any.
    drop: ui::Drop,
    machine: String,
    mode: &'static str,
    model: String,
    /// The account picked in the switcher; None follows the folder's tie, else the default account.
    account: Option<String>,
    /// Antigravity or OpenCode is picked (agysheet.rs), and its last start when nobody knows if it arrived.
    extra: Option<startfields::Extra>,
    agy: Option<sb_core::accounts::Agent>,
    /// Codex was picked, and no computer has an account of it yet.
    codex_bare: bool,
    agy_pick: agymodel::AgyPick,
    /// A Codex chat's model and effort ("" is Codex's own default), kept apart from Claude's.
    codex_model: String,
    codex_effort: String,
    /// Models from the selected computer. Auto has no computer until it chooses one.
    local_models: Option<sb_core::api::ApiModels>,
    codex_list: Option<(String, sb_core::api::ApiModels)>,
    /// The folder picked ("" is the machine's Claude folder).
    folder: String,
    msg: Entity<TextareaState>,
    /// Characters in the first message, counted as it changes (the count shows once it is long).
    msg_len: usize,
    /// The rows the box grows to before it scrolls (set from the window height), or the rows dragged to by hand.
    msg_rows: (usize, usize),
    msg_fixed: Option<usize>,
    /// Dragging the box's handle: where the drag started and the rows then. The box's drawn height, for that start.
    msg_drag: Option<(f32, usize)>,
    msg_h: Rc<Cell<f32>>,
    /// The account switcher trigger's bottom edge and window height, so its menu stays under it and scrolls inside.
    switch_bottom: Rc<Cell<f32>>,
    switch_win_h: Rc<Cell<f32>>,
    acct_scroll: ScrollHandle,
    model_scroll: ScrollHandle,
    scroll_acct: Cell<bool>,
    scroll_model: Cell<bool>,
    /// The middle of the sheet (everything between the title and the buttons) scrolls when it does not fit.
    body_scroll: ScrollHandle,
    /// The draft as last queued for writing.
    draft_path: Option<std::path::PathBuf>,
    draft_saved: Draft,
    pub(crate) home: String,
    uploads: Vec<String>,
    upload_bytes: HashMap<String, (String, Vec<u8>)>,
    retired_paths: Vec<String>,
    fleet_inputs: [Entity<InputState>; 2],
    fleet_pages: [usize; 2],
    #[cfg(test)]
    painted_machines: Vec<usize>,
    newf: Entity<InputState>,
    newf_ph: String,
    root: Option<String>,
    recent: Vec<ApiFolder>,
    /// Folder levels by parent ("" is the top).
    tree: HashMap<String, Vec<ApiFolder>>,
    open: HashSet<String>,
    failed: HashSet<String>,
    sending: bool,
    timing: &'static str,
    shown_reset: Option<ResetReview>,
    at_time: Entity<InputState>,
    /// Open the new chat's terminal once it is running (on unless turned off here).
    open_term: bool,
    /// Why the last Start failed, until the message changes.
    error: Option<String>,
    /// v2, Auto: the preview shown, the question it answers ("message\nfolder"), and the question asked last.
    prev: Option<Preview>,
    prev_q: Option<String>,
    prev_want: Option<String>,
    prev_seq: u64,
    /// The folder field was last set up for Auto (true) or a machine (false); it is cleared when that changes.
    newf_auto: bool,
    /// v2: the options (Claude in Chrome, permissions, effort, extra folders, Other flags).
    opt: Opts,
    other: Entity<InputState>,
    /// Text for the Other field, set on the next frame (setting it needs the window).
    pending_other: Option<String>,
    /// The options were changed here, so the setup used last no longer fills them in.
    touched: bool,
    restored_effort: bool,
    prefs: Option<ApiPrefs>,
    /// The folder panel adds extra folders (--add-dir) instead of picking the one to work in.
    adding: bool,
    /// The Chrome line lists the machines this chat's Chrome work can go to.
    chrome_set: bool,
    /// This chat's own Chrome machine (Auto sends it there; Start fresh and Continue keep it). Never saved for all.
    chrome_machine: Option<String>,
    /// Saving the setup as a preset: the name field is showing.
    naming: bool,
    preset: Entity<InputState>,
    scroll: ScrollHandle,
    /// Library tools picked for this chat, beyond the ones on for every new chat.
    tools: Vec<String>,
    /// Pick (the checklist) instead of Auto, on a server that knows Auto.
    tools_pick: bool,
    /// The machine's places, and going through them (home, Documents, iCloud Drive, added places). None for Auto
    /// or a machine whose Switchboard is too old for places.
    nav: Option<Entity<Nav>>,
    nav_sub: Option<Subscription>,
    /// The picker shows the browser (a place's folders) instead of the Claude folder's tree.
    browsing: bool,
    /// Whether Claude may work in the picked folder yet, asked once it is picked (outside the Claude folder only).
    check: Option<ApiFolderCheck>,
    check_seq: u64,
    prep_hint: Option<(String, String)>,
    /// The trust question over the sheet: the folder as shown, whether it was once declined, and what its own settings
    /// have to do with it (CoreError::Trust).
    trust_ask: Option<(String, bool, Option<String>, TrustTarget)>,
    ends: [gpui::FocusHandle; 2],
    trust_buttons: [gpui::FocusHandle; 2],
    /// Choose... over the sheet: a Finder-like folder chooser on this machine, and whether it adds an extra folder
    /// (--add-dir) instead of picking the one to work in.
    chooser: Option<(Entity<FilesView>, bool, Subscription)>,
    /// More options (name, computer use, worktree, agent, fast mode, style, instructions, tools) and Codex's own.
    more: More,
    /// Drawn as the harbor's box (sheetquick.rs), and whether its last start got no answer, so it may have happened.
    queued_files: Option<sheetquick::QueuedFiles>,
    upload_batches: usize,
    file_error: Option<String>,
    quick: bool,
    unsure: bool,
    _subs: Vec<Subscription>,
}

impl EventEmitter<SheetEvent> for NewSheet {}

impl NewSheet {
    pub fn new(
        app: Entity<AppState>,
        machine: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> NewSheet {
        let msg = cx.new(|cx| TextareaState::new(window, cx).placeholder(EMPTY_ASK).auto_grow(MSG_MIN_ROWS, 8));
        let newf = cx.new(|cx| InputState::new(window, cx).placeholder("New folder"));
        let other = cx.new(|cx| InputState::new(window, cx).placeholder("--fallback-model sonnet"));
        let preset = cx.new(|cx| InputState::new(window, cx).placeholder("Name this setup"));
        let fleet_inputs = ["Find a computer", "Find a Chrome computer"]
            .map(|ph| cx.new(|cx| InputState::new(window, cx).placeholder(ph)));
        let mut subs = vec![
            cx.subscribe(&other, |this, input, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    let v = input.read(cx).value().to_string();
                    if v != this.opt.other {
                        this.opt.other = v;
                        this.touched = true;
                        cx.notify();
                    }
                }
            }),
            cx.subscribe(&msg, |this, input, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    this.msg_len = input.read(cx).text().len_chars();
                    this.keep_draft(cx);
                    this.error = None;
                    this.unsure = false;
                    this.preview(cx);
                    cx.notify();
                }
            }),
            cx.subscribe(&newf, |this, _, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    this.preview(cx);
                    cx.notify();
                }
            }),
        ];
        for (slot, input) in fleet_inputs.iter().enumerate() {
            subs.push(cx.subscribe(input, move |this, _, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    this.fleet_pages[slot] = 0;
                    cx.notify();
                }
            }));
        }
        let (more, more_subs) = More::new(window, cx);
        let draft = app.update(cx, |s, _| s.new_chat_draft());
        let snap = &app.read(cx).snap;
        let online = |n: &str| snap.machine(n).is_some_and(|m| !m.is_offline());
        let draft_path = app.read(cx).draft_path();
        let machine = machine
            .filter(|m| online(m) && draft.as_ref().is_none_or(|d| d.uploads.is_empty() || d.machine == *m))
            // A draft being written keeps its machine; a fresh sheet starts on Auto when Auto can pick.
            .or_else(|| {
                draft.as_ref().filter(|d| !d.msg.trim().is_empty()).map(|d| d.machine.clone()).filter(|m| !m.is_empty())
            })
            .or_else(|| (snap.machines.len() == 1).then(|| snap.machines[0].name.clone()))
            .or_else(|| snap.auto_ready().then(|| AUTO_MACHINE.to_string()))
            .or_else(|| snap.machines.iter().find(|m| !m.is_offline()).map(|m| m.name.clone()))
            .or_else(|| snap.machines.first().map(|m| m.name.clone()))
            .unwrap_or_default();
        if snap.machine(&machine).is_some_and(|m| {
            !m.is_offline()
                && m.agent_setup.as_ref().and_then(|a| a.get("claude")).is_some_and(|a| a.version.is_some())
                && !m.accounts.iter().any(|a| a.id == sb_core::accounts::DEFAULT_ID)
        }) && !app.read(cx).checking_accounts()
        {
            app.update(cx, |a, cx| a.ask_accounts(machine.clone(), cx));
        }
        let mut s = NewSheet {
            home: app.read(cx).chat_home(),
            uploads: Vec::new(),
            upload_bytes: HashMap::new(),
            retired_paths: Vec::new(),
            app,
            drop: ui::Drop::default(),
            machine: String::new(),
            mode: "normal",
            model: String::new(),
            account: None,
            codex_model: String::new(),
            codex_effort: String::new(),
            local_models: None,
            codex_list: None,
            folder: String::new(),
            msg,
            msg_len: 0,
            msg_rows: (MSG_MIN_ROWS, 8),
            msg_fixed: None,
            msg_drag: None,
            msg_h: Rc::new(Cell::new(0.)),
            switch_bottom: Rc::new(Cell::new(0.)),
            switch_win_h: Rc::new(Cell::new(0.)),
            acct_scroll: ScrollHandle::new(),
            model_scroll: ScrollHandle::new(),
            scroll_acct: Cell::new(false),
            scroll_model: Cell::new(false),
            body_scroll: ScrollHandle::new(),
            draft_path: None,
            draft_saved: Draft::default(),
            fleet_inputs,
            fleet_pages: [0; 2],
            #[cfg(test)]
            painted_machines: Vec::new(),
            newf,
            newf_ph: String::new(),
            root: None,
            recent: Vec::new(),
            tree: HashMap::new(),
            open: HashSet::new(),
            failed: HashSet::new(),
            sending: false,
            timing: "now",
            shown_reset: None,
            at_time: cx.new(|cx| InputState::new(window, cx).placeholder("YYYY-MM-DD HH:MM")),
            open_term: true,
            error: None,
            prev: None,
            prev_q: None,
            prev_want: None,
            prev_seq: 0,
            newf_auto: false,
            opt: Opts::default(),
            other,
            pending_other: None,
            touched: false,
            restored_effort: false,
            prefs: None,
            adding: false,
            chrome_set: false,
            chrome_machine: None,
            naming: false,
            preset,
            scroll: ScrollHandle::new(),
            tools: Vec::new(),
            tools_pick: false,
            nav: None,
            nav_sub: None,
            browsing: false,
            check: None,
            check_seq: 0,
            prep_hint: None,
            trust_ask: None,
            ends: std::array::from_fn(|_| cx.focus_handle().tab_index(0).tab_stop(true)),
            trust_buttons: [cx.focus_handle(), cx.focus_handle()],
            chooser: None,
            extra: None,
            agy: None,
            codex_bare: false,
            agy_pick: Default::default(),
            more,
            queued_files: None,
            upload_batches: 0,
            file_error: None,
            quick: false,
            unsure: false,
            _subs: subs.into_iter().chain(more_subs).collect(),
        };
        s.set_machine(machine, cx);
        let cached = s.app.read(cx).prefs.clone();
        s.take_prefs(cached, cx);
        s.draft_path = draft_path;
        // Closed (or replaced by another panel) before the last change was written: write it now.
        let rel = cx.on_release(|s: &mut NewSheet, cx| s.save_on_close(cx));
        s._subs.push(rel);
        if let Some(d) = draft {
            // The message always comes back; the options and the folder with it, unless another machine was asked for.
            s.msg.update(cx, |m, cx| m.set_value(d.msg.clone(), window, cx));
            s.msg_len = d.msg.chars().count();
            s.uploads = d.uploads.clone();
            s.apply_setup(&d.setup, cx);
            if d.machine == s.machine {
                s.restore_folder(d.folder.clone(), window, cx);
            }
            if let Some(mut choice) = d.choice.clone() {
                if d.machine != s.machine
                    && let Some(extra) = &mut choice.extra
                {
                    extra.choices.clear();
                }
                s.restore_choice(choice);
                if !s.is_auto()
                    && !s.agy_on(cx)
                    && let Some(a) = s.codex_account(cx)
                {
                    s.load_codex_list(&a, cx);
                }
            } else if let Some(agent) = s.agy_doubt(&d.msg, cx) {
                s.agy = Some(agent);
                s.agy_pick_back(cx);
            }
            s.preview(cx);
            if d.uncertain {
                s.unsure = true;
                s.error = Some(sb_core::talk::MAYBE_STARTED.into());
            }
            s.draft_saved = d;
        }
        s.app.update(cx, |st, cx| st.load_library(cx));
        let me = cx.entity().downgrade();
        s.app.update(cx, |st, cx| {
            st.load_prefs(
                move |st, cx| {
                    let p = st.prefs.clone();
                    cx.defer(move |cx| {
                        let _ = me.update(cx, |s, cx| s.take_prefs(p, cx));
                    });
                },
                cx,
            )
        });
        s
    }

    /// The prefs arrived: the setup used last fills in the options until they are changed here.
    fn take_prefs(&mut self, p: Option<ApiPrefs>, cx: &mut Context<Self>) {
        let Some(p) = p else { return };
        if let (false, Some(last)) = (self.touched, &p.last) {
            let mut opt = Opts::from_last(last);
            // The last local start already chose effort together with its model.
            if self.restored_effort {
                opt.effort = self.opt.effort.clone();
            }
            self.opt = opt;
            self.pending_other = Some(self.opt.other.clone());
            self.more.fill = true;
        }
        self.prefs = Some(p);
        self.preview(cx);
        cx.notify();
    }

    /// A setup (last used or a preset) picked from the chips: mode, model and every option.
    fn apply_setup(&mut self, s: &ApiSetup, cx: &mut Context<Self>) {
        let mode = s.mode.as_deref().unwrap_or("normal");
        if let Some(m) = MODES.iter().find(|m| m.0 == mode) {
            self.mode = m.0;
        }
        let model = s.model.as_deref().unwrap_or("");
        self.model = model.to_string();
        self.opt = Opts::from_setup(s);
        self.pending_other = Some(self.opt.other.clone());
        self.more.fill = true;
        self.touched = true;
        self.preview(cx);
        cx.notify();
    }

    fn current_setup(&self, name: Option<String>) -> ApiSetup {
        flags::setup(&self.opt, &self.model, self.mode, name)
    }

    fn save_preset(&mut self, cx: &mut Context<Self>) {
        let name = self.preset.read(cx).value().trim().to_string();
        if let Some(why) = names::name_wrong(&name) {
            self.app.update(cx, |s, cx| s.toast(why, None, true, cx));
            return;
        }
        let mut list: Vec<ApiSetup> = self.prefs.as_ref().map(|p| p.presets.clone()).unwrap_or_default();
        list.retain(|p| p.name.as_deref() != Some(name.as_str()));
        list.push(self.current_setup(Some(name.clone())));
        self.naming = false;
        let body = serde_json::json!({ "presets": list });
        self.app.update(cx, |s, cx| s.save_prefs(body, Some(format!("Saved the {name} setup")), cx));
        if let Some(p) = &mut self.prefs {
            p.presets = list;
        }
        cx.notify();
    }

    fn toggle_dir(&mut self, f: String, cx: &mut Context<Self>) {
        if f.is_empty() {
            return;
        }
        if let Some(i) = self.opt.dirs.iter().position(|d| *d == f) {
            self.opt.dirs.remove(i);
        } else if self.opt.dirs.len() >= DIRS_MAX {
            self.app.update(cx, |s, cx| s.toast(format!("Up to {DIRS_MAX} extra folders."), None, true, cx));
            return;
        } else {
            self.opt.dirs.push(f);
        }
        self.touched = true;
        cx.notify();
    }

    fn other_error(&self, codex: bool) -> Option<String> {
        if codex || self.opt.other.trim().is_empty() {
            return None;
        }
        let (takes, aliases) = match &self.prefs {
            Some(p) => (p.takes.clone(), p.aliases.clone()),
            None => Default::default(),
        };
        flags::check_other(&self.opt, &self.model, self.mode, &takes, &aliases)
    }

    pub fn focus_message(&self, window: &mut Window, cx: &mut App) {
        self.msg.update(cx, |m, cx| m.focus(window, cx));
    }

    pub fn set_mode(&mut self, mode: &'static str, cx: &mut Context<Self>) {
        self.mode = mode;
        cx.notify();
    }

    /// A screenshot state (SB_SHOT=model): the model menu open, with its older versions or not.
    pub fn shot_model_menu(&mut self, more: bool, cx: &mut Context<Self>) {
        let id = if self.all_accounts(cx).is_empty() { "nw-model" } else { "nw-acct" };
        self.drop.toggle(id);
        self.drop.more = more;
        cx.notify();
    }

    fn catalog<'a>(&'a self, cx: &'a App) -> Option<&'a sb_core::api::ApiModels> {
        if self.is_auto() { self.app.read(cx).models.as_ref() } else { self.local_models.as_ref() }
    }

    /// The effort menu for the picked model: what the server says it takes, Default first, Max and UltraCode apart
    /// (they are modes here). The stand-in list before the server has said.
    pub(super) fn effort_menu(&self, cx: &App) -> Vec<(String, String)> {
        let model = if self.locked() { ULTRA_MODEL } else { self.model.as_str() };
        sb_core::actions::effort_choices(self.catalog(cx), model, &[], true)
    }

    fn locked(&self) -> bool {
        self.mode == "ultracode"
    }

    fn is_auto(&self) -> bool {
        self.machine == AUTO_MACHINE
    }

    /// Auto: Claude picks the machine.
    pub fn pick_auto(&mut self, cx: &mut Context<Self>) {
        self.set_machine(AUTO_MACHINE.to_string(), cx);
    }

    fn restore_folder(&mut self, folder: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_auto() {
            self.newf_auto = true;
            self.newf.update(cx, |n, cx| n.set_value(folder, window, cx));
        } else {
            self.pick_folder(folder, cx);
        }
    }

    fn draft_choice(&self) -> DraftChoice {
        DraftChoice {
            extra: self.extra.clone(),
            account: self.account.clone(),
            codex_bare: self.codex_bare,
            codex_model: self.codex_model.clone(),
            codex_effort: self.codex_effort.clone(),
            acp: self.agy.map(|agent| {
                let (model, effort) = self.agy_pick.saved();
                (agent.key().to_owned(), model, effort)
            }),
        }
    }

    fn restore_choice(&mut self, choice: DraftChoice) {
        self.extra = choice.extra;
        self.account = choice.account;
        self.codex_bare = choice.codex_bare;
        self.codex_model = choice.codex_model;
        self.codex_effort = choice.codex_effort;
        self.agy = None;
        if let Some((key, model, effort)) = choice.acp
            && let Some(agent) = sb_core::accounts::Agent::known(Some(&key)).filter(|a| a.is_acp())
        {
            self.agy = Some(agent);
            self.agy_pick.restore(agent, model, effort);
        }
    }

    fn draft(&self, cx: &App) -> Draft {
        let msg = self.message_text(cx);
        Draft {
            uncertain: self.draft_saved.uncertain && self.draft_saved.msg == msg,
            uploads: self.uploads.iter().filter(|p| sheetquick::has_path(&msg, p)).cloned().collect(),
            msg,
            machine: self.machine.clone(),
            folder: if self.is_auto() { self.newf.read(cx).value().to_string() } else { self.folder.clone() },
            setup: self.current_setup(None),
            choice: Some(self.draft_choice()),
            saved: 0.,
        }
    }

    fn keep_draft(&mut self, cx: &mut Context<Self>) {
        if self.draft_path.is_none() || self.sending {
            return;
        }
        let mut d = self.draft(cx);
        d.saved = self.draft_saved.saved;
        if self.draft_saved == d
            || (d.msg == self.draft_saved.msg
                && !d.msg.is_empty()
                && self.draft_path.as_deref().is_some_and(|path| !self.draft_saved.is_current(path)))
        {
            return;
        }
        self.draft_saved = Draft { saved: AppState::now(), ..d };
        // The save queue coalesces writes without delaying the last keystroke.
        if let Some(path) = &self.draft_path {
            self.draft_saved.save(path);
        }
    }

    fn save_on_close(&self, cx: &App) {
        let Some(path) = &self.draft_path else { return };
        // Another window may already have sent or replaced the saved text.
        let mut edited = self.draft(cx);
        let choice_changed = !self.sending
            && edited.msg == self.draft_saved.msg
            && !edited.msg.trim().is_empty()
            && edited.choice != self.draft_saved.choice
            && self.draft_saved.is_current(path);
        if choice_changed || (edited.msg != self.draft_saved.msg && (!self.sending || !edited.msg.trim().is_empty())) {
            edited.saved = AppState::now();
            edited.save(path);
        }
    }

    fn drop_draft(&mut self) {
        self.draft_saved = Draft::default();
        self.draft_path = None;
    }

    /// Claude in Chrome on, and its machine list open (screenshot builds).
    pub fn shot_chrome(&mut self, list: bool, cx: &mut Context<Self>) {
        self.opt.chrome = true;
        self.chrome_set = list;
        self.preview(cx);
        cx.notify();
    }

    /// Fills the first message (screenshot builds). "@long" is a dozen lines and "@huge" about 50,000 characters,
    /// with a long unbroken line in each.
    pub fn set_message(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let para = "Look through the sync client and add retries with backoff where a request can fail. Keep the public API the same and add tests for each case.";
        let path = "/Users/you/Claude/atlas/src/sync/very/deeply/nested/module/path/that/never/breaks/client_retry_backoff_handler.ts";
        let text = match text {
            "@long" => (0..12)
                .map(|i| if i == 3 { path.to_string() } else { format!("{}. {para}", i + 1) })
                .collect::<Vec<_>>()
                .join("\n"),
            "@huge" => {
                let mut s = format!("{path}{path}\n");
                while s.len() < 50_000 {
                    s.push_str(para);
                    s.push('\n');
                }
                s
            }
            t => t.to_string(),
        };
        self.msg.update(cx, |m, cx| m.set_value(text.clone(), window, cx));
        self.msg_len = text.chars().count();
        self.preview(cx);
    }

    /// The agent currently selected in the sheet.
    pub(super) fn selected_agent(&self, cx: &App) -> sb_core::accounts::Agent {
        if let Some(a) = self.acp(cx) {
            a
        } else if self.on_codex(cx) {
            sb_core::accounts::Agent::Codex
        } else {
            sb_core::accounts::Agent::Claude
        }
    }

    /// Auto has at least one online computer ready for the selected agent.
    pub(super) fn auto_ready(&self, cx: &App) -> bool {
        let agent = self.selected_agent(cx);
        let acct = match agent {
            sb_core::accounts::Agent::Codex => self.codex_account(cx).map(|a| a.id),
            sb_core::accounts::Agent::Claude => self.account_to_send(cx),
            _ => None,
        };
        self.app.read(cx).snap.auto_ready_for(agent, acct.as_deref())
    }

    /// The rules' pick for what is typed: the first one at once, later ones 600 ms after the last key.
    pub(super) fn preview(&mut self, cx: &mut Context<Self>) {
        if !self.is_auto() || self.home != self.app.read(cx).chat_home() {
            return;
        }
        let msg = self.message_text(cx);
        let folder = self.target(cx).map(|t| t.0).unwrap_or_default();
        let agent = self.selected_agent(cx);
        let agent_key = agent.key().to_string();
        let acct = match agent {
            sb_core::accounts::Agent::Codex => self.codex_account(cx).map(|a| a.id),
            sb_core::accounts::Agent::Claude => self.account_to_send(cx),
            _ => None,
        };
        let chrome = agent == sb_core::accounts::Agent::Claude && self.opt.chrome;
        let cm = if chrome { self.chrome_machine.clone() } else { None };
        let q = format!(
            "{msg}\n{folder}\n{chrome}\n{}\n{agent_key}\n{}",
            cm.as_deref().unwrap_or(""),
            acct.as_deref().unwrap_or("")
        );
        if self.prev_q.as_deref() == Some(q.as_str()) {
            if self.prev_want.take().is_some() {
                self.prev_seq += 1;
            }
            return;
        }
        if self.prev_want.as_deref() == Some(q.as_str()) {
            return;
        }
        let wait = if self.prev.is_some() || self.prev_want.is_some() { 600 } else { 0 };
        self.prev_want = Some(q.clone());
        self.prev_seq += 1;
        let seq = self.prev_seq;
        let core = self.app.read(cx).page_core.clone();
        cx.spawn(async move |this, cx| {
            if wait > 0 {
                cx.background_executor().timer(Duration::from_millis(wait)).await;
            }
            if this.update(cx, |s, _| s.prev_seq != seq).unwrap_or(true) {
                return;
            }
            let typed = !msg.trim().is_empty();
            let res = cx
                .background_executor()
                .spawn(async move {
                    core.route_for(&msg, &folder, true, chrome, cm.as_deref(), Some(&agent_key), acct.as_deref())
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                // kept also while another computer is picked, for when Auto is picked again
                if s.prev_seq != seq {
                    return;
                }
                s.prev_q = Some(q);
                s.prev_want = None;
                s.prev = Some(match res {
                    Ok(r) => Preview::Pick {
                        label: r.label.or(r.machine).unwrap_or_else(|| "a computer".into()),
                        why: r.why.unwrap_or_default(),
                        others: r.alternatives.into_iter().map(|a| format!("{}: {}", a.label, a.why)).collect(),
                        typed,
                    },
                    Err(e) => Preview::Off(e.to_string()),
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn prep_warning(&self, cx: &App, selected: Option<&sb_core::accounts::Account>) -> Option<String> {
        use sb_core::accounts::{State, state_of};
        let app = self.app.read(cx);
        let machine = app.snap.machine(&self.machine)?;
        if machine.online != Some(true) || self.is_auto() {
            return None;
        }
        let mut lines = Vec::new();
        if let Some((home, line)) = &self.prep_hint
            && !self.adding
            && *home == app.chat_home()
        {
            lines.push(line.clone());
        }
        if let Some(account) = selected
            && account.agent == self.selected_agent(cx)
            && let Some(row) = machine.accounts.iter().find(|r| r.id == account.id)
        {
            let state = state_of(row);
            if matches!(state, State::NoKey | State::KeyRejected | State::SignedOut) {
                lines.push(format!("{}, {}, {}: {}", machine.label, account.agent.name(), row.id, state.word()));
            }
        }
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    /// From Files: start in that folder.
    pub fn preset_folder(&mut self, folder: String, cx: &mut Context<Self>) {
        // A folder outside the Claude folder opens the browser there, so its neighbours are one click away.
        if places::is_outside(&folder)
            && let Some(nav) = &self.nav
        {
            self.browsing = true;
            nav.update(cx, |n, cx| n.go(folder.clone(), cx));
        }
        self.pick_folder(folder, cx);
        self.preview(cx);
        cx.notify();
    }

    /// The folder to start in. One outside the Claude folder is checked at once: whether Claude may work there
    /// yet, so the sheet can say so before Start.
    fn pick_folder(&mut self, folder: String, cx: &mut Context<Self>) {
        if folder == self.folder && (self.check.is_some() || !places::is_outside(&folder)) {
            return;
        }
        self.folder = folder.clone();
        self.check = None;
        self.check_seq += 1;
        self.prep_hint = None;
        cx.notify();
        if !folder.is_empty()
            && !self.is_auto()
            && self
                .app
                .read(cx)
                .snap
                .machine(&self.machine)
                .is_some_and(|m| m.online == Some(true) && m.features.iter().any(|f| f == "prep_names"))
        {
            let (core, home) = (self.app.read(cx).page_core.clone(), self.app.read(cx).chat_home());
            let (target, path, ticket) = (self.machine.clone(), folder.clone(), self.check_seq);
            cx.spawn(async move |this, cx| {
                let hint = cx.background_executor().spawn(async move { core.prep_hint(&target, &path) }).await;
                let _ = this.update(cx, |sheet, cx| {
                    if sheet.check_seq == ticket && sheet.app.read(cx).chat_home() == home {
                        sheet.prep_hint = hint.map(|line| (home, line));
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        if !places::is_outside(&folder) || self.is_auto() {
            return;
        }
        let (core, m, seq) = (self.app.read(cx).page_core.clone(), self.machine.clone(), self.check_seq);
        cx.spawn(async move |this, cx| {
            let f = folder.clone();
            let res = cx.background_executor().spawn(async move { core.folder_check(&m, &f) }).await;
            let _ = this.update(cx, |s, cx| {
                if s.check_seq != seq {
                    return;
                }
                match res {
                    Ok(c) => s.check = Some(c),
                    Err(e) => log::info!("folder check for {folder}: {e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Choose...: the folder chooser over the sheet, open at the folder picked (or, adding, at the Claude folder).
    pub fn open_chooser(&mut self, adding: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_auto() || self.machine.is_empty() {
            return;
        }
        let recent: Vec<String> = self
            .recent
            .iter()
            .filter(|f| f.recent.is_some_and(|r| r > 0.0) && !f.folder.is_empty())
            .map(|f| f.folder.clone())
            .collect();
        let (title, ok) =
            if adding { ("Add a folder Claude may also use", "Add") } else { ("Choose a folder", "Choose") };
        let start = if adding { String::new() } else { self.folder.clone() };
        let (app, machine) = (self.app.clone(), self.machine.clone());
        let mut parts = FilesView::choose_parts(title, ok, recent);
        parts.root_ok = !adding;
        let from = window.focused(cx);
        let view = cx.new(|cx| FilesView::chooser(app, machine, start, parts, window, cx));
        let sub = cx.subscribe_in(&view, window, move |this, _, ev: &FilesEvent, window, cx| {
            let adding = this.chooser.as_ref().is_some_and(|c| c.1);
            if let FilesEvent::Chosen(f) = ev {
                if adding {
                    if !this.opt.dirs.contains(f) {
                        this.toggle_dir(f.clone(), cx);
                    }
                } else {
                    this.pick_folder(f.clone(), cx);
                    this.preview(cx);
                }
            }
            this.chooser = None;
            if let Some(f) = &from {
                window.focus(f, cx);
            } else {
                this.focus_message(window, cx);
            }
            cx.notify();
        });
        self.chooser = Some((view, adding, sub));
        cx.notify();
    }

    /// The machine can list its folders for Choose... (any Switchboard with Files; places need a newer one).
    fn can_browse(&self, cx: &App) -> bool {
        !self.is_auto() && self.app.read(cx).snap.machine(&self.machine).is_some_and(crate::files::files_ok)
    }

    /// The chooser over the sheet.
    fn chooser_overlay(&self, t: &Theme) -> Option<AnyElement> {
        let (view, _, _) = self.chooser.as_ref()?;
        Some(
            div()
                .absolute()
                .inset_0()
                .rounded(px(ui::R_SHEET))
                .bg(t.scrim)
                .occlude()
                .p(px(10.))
                .flex()
                .child(
                    div()
                        .flex_1()
                        .rounded(px(ui::R_CARD))
                        .border_1()
                        .border_color(t.line)
                        .overflow_hidden()
                        .shadow_lg()
                        .child(view.clone()),
                )
                .into_any_element(),
        )
    }

    /// The Folder column on a machine that can browse: the folder picked, large, with its full path; Choose...
    /// for the chooser; and the few folders used lately, one click each.
    fn folder_card(&self, t: &Theme, well: gpui::Hsla, path: String, cx: &Context<Self>) -> gpui::Div {
        let claude = self.nav.as_ref().map(|n| n.read(cx).claude_name()).unwrap_or_else(|| "Claude folder".into());
        let name = if self.folder.is_empty() { claude.clone() } else { places::name_of(&self.folder, &claude) };
        let ic = if self.folder.is_empty() { "spark" } else { "folder" };
        let (hover, sel) = (t.hover, t.sel);
        let mut rows = div().flex().flex_col().gap(px(1.));
        let recent = self.recent.iter().filter(|f| f.recent.is_some_and(|r| r > 0.0) && !f.folder.is_empty()).take(5);
        let mut any = false;
        for f in recent {
            any = true;
            let on = self.folder == f.folder;
            let pick = f.folder.clone();
            let parent = places::parent(&f.folder).map(|p| places::shown(&p, &claude)).unwrap_or_default();
            rows = rows.child(
                ui::focusable_flat(div().id(SharedString::from(format!("nw-rec-{}:{pick}", self.machine))), t)
                    .role(gpui::Role::RadioButton)
                    .aria_label(format!("Recent folder {}", f.folder))
                    .aria_selected(on)
                    .h(crate::ui::font(30.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .rounded(px(ui::R_CTRL))
                    .when(on, |d| d.bg(sel))
                    .when(!on, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
                    .child(ui::icon("folder", 14., t.accent))
                    .child(ui::line(places::name_of(&f.folder, &claude)).text_size(ui::font(13.)).text_color(t.ink))
                    .child(ui::line(parent).flex_1().min_w_0().text_size(ui::font(11.5)).text_color(t.faint))
                    .when_some(f.recent.filter(|r| *r > 0.0), |d, r| {
                        d.child(
                            div()
                                .flex_none()
                                .text_size(ui::font(11.))
                                .text_color(t.faint)
                                .child(fmt::sago(r, AppState::now())),
                        )
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.pick_folder(pick.clone(), cx);
                        this.preview(cx);
                    })),
            );
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .rounded(px(ui::R_CARD))
            .border_1()
            .border_color(t.line)
            .bg(well)
            .overflow_hidden()
            .child(
                div()
                    .flex_none()
                    .px(px(14.))
                    .pt(px(14.))
                    .pb(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_none()
                            .size(px(40.))
                            .rounded(px(10.))
                            .bg(t.accent.alpha(if t.dark { 0.16 } else { 0.1 }))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(ui::icon(ic, 20., t.accent)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                ui::line(name)
                                    .text_size(ui::font(sb_core::chat_states::BODY))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.ink),
                            )
                            .child(ui::wrap(path).font_family(NUM).text_size(ui::font(11.)).text_color(t.dim)),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(14.))
                    .pb(px(12.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.))
                    .border_b_1()
                    .border_color(t.rule)
                    .child(
                        ui::line_btn(t, "nw-choose", 30.)
                            .px(px(12.))
                            .text_size(ui::font(12.5))
                            .child(ui::icon("folder", 13., t.dim))
                            .child("Choose\u{2026}")
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, window, cx| this.open_chooser(false, window, cx)),
                            ),
                    )
                    .when(!self.folder.is_empty(), |d| {
                        d.child(Self::link(t, "nw-claude", "Use the Claude folder").max_w_full().on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                this.pick_folder(String::new(), cx);
                                this.preview(cx);
                            },
                        )))
                    }),
            )
            .child(
                div()
                    .id("nw-recent")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(6.))
                    .pt(px(8.))
                    .pb(px(6.))
                    .when(any, |d| d.child(div().px(px(8.)).pb(px(5.)).child(ui::lbl("Recent", t.faint))).child(rows))
                    .when(!any, |d| {
                        d.child(
                            ui::wrap("Folders your chats use show here. Choose\u{2026} browses the whole computer.")
                                .px(px(8.))
                                .text_size(ui::font(12.))
                                .text_color(t.faint),
                        )
                    }),
            )
            .children(self.check_line(t))
    }

    /// Opens the browser at a place (or the folder it was on).
    fn browse(&mut self, folder: Option<String>, cx: &mut Context<Self>) {
        let Some(nav) = self.nav.clone() else { return };
        self.browsing = true;
        let to = folder.unwrap_or_else(|| nav.read(cx).folder.clone());
        nav.update(cx, |n, cx| n.go(to.clone(), cx));
        self.pick_folder(to, cx);
        cx.notify();
    }

    /// Back to the Claude folder's tree.
    fn stop_browsing(&mut self, cx: &mut Context<Self>) {
        self.browsing = false;
        if places::is_outside(&self.folder) {
            self.pick_folder(String::new(), cx);
        }
        cx.notify();
    }

    pub fn set_machine(&mut self, machine: String, cx: &mut Context<Self>) {
        if machine == self.machine {
            return;
        }
        let changed = !self.machine.is_empty();
        if let Some(extra) = &mut self.extra {
            extra.choices.clear();
        }
        self.move_attachments(cx);
        self.machine = machine.clone();
        if changed && self.is_auto() {
            self.codex_model.clear();
            self.codex_effort.clear();
        }
        self.codex_list = None;
        self.local_models = None;
        if !self.is_auto() {
            let core = self.app.read(cx).page_core.clone();
            let there = machine.clone();
            cx.spawn(async move |this, cx| {
                let name = there.clone();
                let models = cx.background_executor().spawn(async move { core.models_for("claude", &name) }).await;
                let _ = this.update(cx, |s, cx| {
                    if s.machine == there {
                        s.local_models = models.filter(|l| l.agent.is_none());
                        cx.notify();
                    }
                });
            })
            .detach();
            if let Some(a) = self.codex_account(cx) {
                self.load_codex_list(&a, cx);
            }
        }
        self.folder.clear();
        self.opt.machine_changed();
        self.load_named(cx);
        self.check = None;
        self.check_seq += 1;
        self.prep_hint = None;
        self.browsing = false;
        self.trust_ask = None;
        self.open.clear();
        self.failed.clear();
        self.tree.clear();
        let places_ok =
            self.app.read(cx).snap.machine(&machine).is_some_and(|m| m.features.iter().any(|f| f == "places"));
        if self.is_auto() || !places_ok {
            self.nav = None;
            self.nav_sub = None;
        } else {
            let (app, m) = (self.app.clone(), machine.clone());
            let nav = cx.new(|cx| Nav::for_sheet(app, m, cx));
            self.nav_sub = Some(cx.observe(&nav, |_, _, cx| cx.notify()));
            self.nav = Some(nav);
        }
        if self.is_auto() {
            self.root = None;
            self.recent.clear();
            self.preview(cx);
            cx.notify();
            return;
        }
        let core = self.app.read(cx).page_core.clone();
        let start = core.cached_folders(&machine);
        self.root = start
            .root
            .or_else(|| self.app.read(cx).snap.machine(&machine).map(|m| m.root.clone()).filter(|r| !r.is_empty()));
        self.recent = start.recent;
        if let Some(top) = start.top {
            self.tree.insert(String::new(), top);
        }
        // Fresh recents and the top level, in the background.
        let (c1, m1, want) = (core.clone(), machine.clone(), machine.clone());
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { c1.folder_recents(&m1) }).await;
            let _ = this.update(cx, |s, cx| {
                if let Ok(f) = res
                    && s.machine == want
                {
                    if f.root.is_some() {
                        s.root = f.root;
                    }
                    s.recent = f.recent;
                    cx.notify();
                }
            });
        })
        .detach();
        self.load_level(String::new(), cx);
        cx.notify();
    }

    fn load_level(&mut self, parent: String, cx: &mut Context<Self>) {
        let core = self.app.read(cx).page_core.clone();
        let machine = self.machine.clone();
        // cached_folders already supplied the top level.
        if !parent.is_empty()
            && let Some(l) = core.cached_level(&machine, &parent)
        {
            self.tree.insert(parent.clone(), l);
        }
        cx.spawn(async move |this, cx| {
            let (c, m, p) = (core.clone(), machine.clone(), parent.clone());
            let res = cx.background_executor().spawn(async move { c.folder_level(&m, &p) }).await;
            let _ = this.update(cx, |s, cx| {
                if s.machine != machine {
                    return;
                }
                match res {
                    Ok(l) => {
                        if parent.is_empty() && l.root.is_some() {
                            s.root = l.root;
                        }
                        s.failed.remove(&parent);
                        s.tree.insert(parent, l.folders);
                    }
                    Err(e) => {
                        log::info!("folders for {machine}: {e}");
                        s.failed.insert(parent);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle(&mut self, folder: String, cx: &mut Context<Self>) {
        if !self.open.remove(&folder) {
            self.open.insert(folder.clone());
            self.load_level(folder, cx);
        }
        cx.notify();
    }

    /// The new folder's name, if one is typed: Ok(name) when the server takes it.
    fn new_name(&self, cx: &App) -> Option<Result<String, ()>> {
        let v = self.newf.read(cx).value().trim().to_string();
        if self.is_auto() {
            let v = v.trim_matches('/').to_string();
            return if v.is_empty() {
                None
            } else if valid_auto_folder(&v) {
                Some(Ok(v))
            } else {
                Some(Err(()))
            };
        }
        if v.is_empty() {
            None
        } else if valid_folder_name(&v) {
            Some(Ok(v))
        } else {
            Some(Err(()))
        }
    }

    /// The folder the chat will start in, and whether the server creates it.
    fn target(&self, cx: &App) -> Option<(String, bool)> {
        if self.is_auto() {
            // A folder typed for Auto is used as it is; Auto never creates one.
            return match self.new_name(cx) {
                None => Some((String::new(), false)),
                Some(Ok(f)) => Some((f, false)),
                Some(Err(())) => None,
            };
        }
        match self.new_name(cx) {
            None => Some((self.folder.clone(), false)),
            Some(Ok(n)) => Some((if self.folder.is_empty() { n } else { format!("{}/{n}", self.folder) }, true)),
            Some(Err(())) => None,
        }
    }

    fn reset_choice(&self, cx: &App) -> Option<(sb_core::accounts::Account, f64)> {
        self.reset_for(self.timing, cx)
    }

    fn reset_for(&self, kind: &str, cx: &App) -> Option<(sb_core::accounts::Account, f64)> {
        if self.is_auto() || self.agy_on(cx) || self.extra.is_some() {
            return None;
        }
        let account = self.shown_account(&self.all_accounts(cx), cx).filter(|a| a.agent == self.selected_agent(cx))?;
        let now = self.app.read(cx).snap.server_now.unwrap_or_else(|| chrono::Local::now().timestamp() as f64);
        let at = crate::usage::reset_start(&account, kind, now)?;
        Some((account, at))
    }

    fn label(&self, cx: &App) -> String {
        if self.is_auto() {
            return sb_core::jobs::AUTO.to_string();
        }
        self.app.read(cx).snap.label_of(&self.machine).unwrap_or_else(|| self.machine.clone())
    }

    /// True when Let Claude pick for Auto is off on the server, so Auto's pick comes from its rules. An older
    /// server that has no such switch keeps the old wording.
    fn rules_pick(&self) -> bool {
        self.prefs.as_ref().and_then(|p| p.option("ai_auto_machine")).is_some_and(|o| !o.on)
    }

    fn root_text(&self) -> String {
        self.root.clone().unwrap_or_else(|| "its Claude folder".into())
    }

    fn name(&self, cx: &App) -> String {
        let msg = self.message_text(cx);
        let folder = self.target(cx).map(|t| t.0).unwrap_or_default();
        names::created(&names::topic_from(&msg, &folder), if self.agy_on(cx) { "normal" } else { self.mode })
    }

    /// Nothing can start: the picked machine is off, or Auto has no machine it can use.
    fn offline(&self, cx: &App) -> bool {
        let snap = &self.app.read(cx).snap;
        if self.is_auto() {
            !self.auto_ready(cx)
        } else {
            !snap.machine(&self.machine).is_some_and(|m| !m.is_offline())
        }
    }

    fn where_text(&self, cx: &App) -> String {
        if let Some((why, _)) = self.first_agent(cx) {
            return why;
        }
        // Why Start is dimmed comes before where it would go.
        if self.timing == "now" && self.offline(cx) {
            return offline_words(self.is_auto(), &self.label(cx));
        }
        if let Some(sb_core::setup::CodexThere::No(why, _)) = self.codex_here(cx) {
            return why;
        }
        let Some((folder, create)) = self.target(cx) else {
            return if self.is_auto() { "Check the folder name" } else { "Check the new folder name" }.into();
        };
        let auto_place = if folder.is_empty() { String::new() } else { format!(", in {folder}") };
        let agy = self.agy_on(cx);
        let folder = places::shown(&folder, "Claude folder");
        let place = if create {
            format!("a new folder, {folder}")
        } else if folder.is_empty() {
            self.root_text()
        } else {
            folder
        };
        let mode = match self.mode {
            _ if agy || self.extra.is_some() || !self.offers("mode", cx) => "",
            "ultracode" => ", UltraCode on Opus",
            "max" => ", max effort",
            _ => "",
        };
        let model =
            if !agy && self.extra.is_none() && self.offers("model", cx) && !self.locked() && !self.model.is_empty() {
                format!(", {}", sb_core::actions::model_word(&self.model))
            } else if agy {
                self.agy_model_words(cx)
            } else {
                String::new()
            };
        if self.is_auto() && !sb_core::board::hide_computers(&self.app.read(cx).snap) {
            let who = "Auto picks";
            return format!("{who} the computer{auto_place}{mode}{model}");
        }
        if sb_core::board::hide_computers(&self.app.read(cx).snap) {
            return format!("In {place}{mode}{model}");
        }
        format!("On {} in {place}{mode}{model}", self.label(cx))
    }

    fn can_start(&self, cx: &App) -> bool {
        if self.first_agent(cx).is_some() {
            return false;
        }
        self.home == self.app.read(cx).chat_home()
            && self.queued_files.is_none()
            && self.upload_batches == 0
            && !self.sending
            && self.app.read(cx).settings.pending_queue.is_none()
            && (self.timing != "now" || !self.offline(cx))
            && (self.timing == "now" || self.app.read(cx).snap.machine(&self.machine).is_some())
            && self.target(cx).is_some()
            && (self.is_auto()
                || self.app.read(cx).snap.machine(&self.machine).is_some_and(|m| {
                    if let Some(x) = &self.extra {
                        return x.ready(m);
                    }
                    let agent = self.selected_agent(cx);
                    sb_core::setup::allows_start(m, agent)
                        && can_pick_agent(m.is_offline(), sb_core::setup::start_advice(m, agent).is_some())
                }))
            && if self.extra.is_some() {
                !self.is_auto()
            } else if self.agy_on(cx) {
                self.is_auto() || (self.agy_why_not(cx).is_none() && !self.agy_model_waits(cx))
            } else {
                !self.codex_bare
                    && !matches!(self.codex_here(cx), Some(sb_core::setup::CodexThere::No(..)))
                    && (self.opt.other.is_empty() || self.other_error(self.on_codex(cx)).is_none())
                    && self.more_error(cx).is_none()
            }
    }

    pub fn start(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        // A folder Claude was never let into: ask here first (the server would ask too, with a 409).
        if let Some(c) = self.check.as_ref().filter(|c| c.needs_yes() && c.folder == self.folder)
            && self.can_start(cx)
            && self.new_name(cx).is_none()
            // (that answer is about Claude: the server asks for Antigravity and OpenCode itself)
            && !self.agy_on(cx) && self.extra.is_none()
        {
            self.trust_ask = self.trust_target(cx).map(|target| (c.shown.clone(), c.declined(), None, target));
            cx.notify();
            return;
        }
        self.start_with(false, cx);
    }

    /// The trust question's answer: yes starts it with `trust: true`, no leaves the sheet as it was.
    pub fn trust_open(&self) -> bool {
        self.trust_ask.is_some()
    }

    fn sheet_tab(&self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.trust_open() {
            let [no, yes] = &self.trust_buttons;
            let to_yes = if back { !yes.is_focused(window) } else { no.is_focused(window) };
            window.focus(if to_yes { yes } else { no }, cx);
        } else if !self.drop.any_open() && self.ends[usize::from(!back)].is_focused(window) {
            // The board is still mounted underneath this dialog.
            window.focus(&self.ends[usize::from(back)], cx);
        } else if back {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
    }

    fn trust_target(&self, cx: &App) -> Option<TrustTarget> {
        let (folder, create) = self.target(cx)?;
        let agent = self.extra.as_ref().map(|x| x.key.clone()).unwrap_or_else(|| self.selected_agent(cx).key().into());
        Some((self.app.read(cx).chat_home(), self.machine.clone(), folder, create, agent, self.shown_reset.clone()))
    }

    pub fn answer_trust(&mut self, yes: bool, cx: &mut Context<Self>) {
        let Some((_, _, _, asked)) = self.trust_ask.take() else { return };
        cx.notify();
        if yes && self.trust_target(cx).as_ref() != Some(&asked) {
            self.error = Some("The chat destination changed. Check the folder and start again.".into());
        } else if yes {
            self.start_with(true, cx);
        }
    }

    fn start_with(&mut self, trust: bool, cx: &mut Context<Self>) {
        if !self.can_start(cx) {
            return;
        }
        if let Some(note) = offline_start(self.app.read(cx).error.is_some(), self.unsure) {
            self.keep_draft(cx);
            self.error = Some(note.into());
            if self.quick {
                self.quick_failed(note.into(), cx);
            }
            cx.notify();
            return;
        }
        let Some((folder, create)) = self.target(cx) else { return };
        let asked_folder = folder.clone();
        let asked_target = self.trust_target(cx);
        self.fit_model(cx);
        let prompt = first_message(self.message_text(cx));
        let model = if self.locked() && self.offers("mode", cx) {
            Some(ULTRA_MODEL.to_string())
        } else {
            (!self.model.is_empty()).then(|| self.model.clone())
        };
        let effort = (!flags::effort_locked(self.mode) && !self.opt.effort.is_empty()).then(|| self.opt.effort.clone());
        let agy = self.agy_on(cx);
        let codex = self.codex_account(cx).filter(|_| !agy && self.extra.is_none());
        if let Some(a) = &codex
            && !self.codex_selection_valid(a)
        {
            self.error = Some("Choose a model and effort available here, or use Default.".into());
            cx.notify();
            return;
        }
        let mut req = match &codex {
            _ if self.extra.is_some() => NewRequest {
                machine: self.machine.clone(),
                folder,
                create,
                prompt,
                trust,
                name: self.chat_name(cx).and_then(Result::ok),
                ..Default::default()
            },
            _ if agy => self.agy_request(
                self.agy.unwrap_or(sb_core::accounts::Agent::Antigravity),
                folder,
                create,
                prompt,
                trust,
                cx,
            ),
            // A Codex chat: its account always, its own options, and none of Claude's flags, mode or tools.
            Some(a) => NewRequest {
                machine: self.machine.clone(),
                folder,
                create,
                prompt,
                mode: "normal".into(),
                trust,
                account: Some(a.id.clone()),
                agent: Some("codex".into()),
                codex: Some(self.codex_opts(cx)),
                name: self.chat_name(cx).and_then(Result::ok),
                ..Default::default()
            },
            None => NewRequest {
                machine: self.machine.clone(),
                folder,
                create,
                prompt,
                model,
                mode: self.mode.to_string(),
                effort,
                flags: self.more_flags(cx),
                other: self.opt.other.trim().to_string(),
                chrome_machine: if self.opt.chrome { self.chrome_machine.clone() } else { None },
                tools: self.tools_to_send(cx),
                trust,
                account: self.account_to_send(cx),
                agent: None,
                codex: None,
                name: self.chat_name(cx).and_then(Result::ok),
                computer: self.computer_to_send(cx),
                parent: None,
            },
        };
        if let Some(extra) = &self.extra {
            extra.apply(&mut req, self.start_fields(cx));
        } else {
            if !self.offers("model", cx) {
                req.model = None;
            }
            if !self.offers("effort", cx) {
                req.effort = None;
            }
            if !self.offers("account", cx) {
                req.account = None;
            }
            if !self.offers("mode", cx) {
                req.mode = "normal".into();
            }
            if !self.offers("worktree", cx) {
                req.flags.retain(|f| f.first().is_none_or(|v| v != "--worktree"));
            }
            if let Some(opts) = &mut req.codex {
                if !self.offers("model", cx) {
                    opts.model = None;
                }
                if !self.offers("effort", cx) {
                    opts.effort = None;
                }
                if !self.offers("worktree", cx) {
                    opts.worktree = false;
                }
                if !self.offers("mode", cx) {
                    opts.approval = None;
                    opts.sandbox = None;
                    opts.bypass = false;
                }
            }
        }
        let last_chat = (
            self.machine.clone(),
            asked_folder.clone(),
            req.agent.clone().unwrap_or_else(|| "claude".into()),
            if agy || self.extra.is_some() {
                req.account.clone()
            } else {
                self.shown_account(&self.all_accounts(cx), cx).map(|a| a.id)
            },
            if agy || self.extra.is_some() {
                req.model.clone().unwrap_or_default()
            } else if codex.is_some() {
                self.codex_model.clone()
            } else {
                self.model.clone()
            },
            if agy || self.extra.is_some() {
                req.effort.clone().unwrap_or_default()
            } else if codex.is_some() {
                self.codex_effort.clone()
            } else {
                self.opt.effort.clone()
            },
        );
        if self.timing != "now" {
            if req.prompt.trim().is_empty() {
                self.error = Some("Say what the chat should do. It starts without you.".into());
                cx.notify();
                return;
            }
            let Some(mut when) = queue_rule(self.timing, self.at_time.read(cx).value().trim()) else {
                self.error = Some("Enter a local time within the next year as YYYY-MM-DD HH:MM.".into());
                cx.notify();
                return;
            };
            if matches!(self.timing, "five" | "week") {
                let Some((account, at)) = self.reset_choice(cx) else {
                    self.error = Some("Choose a computer and check the account’s reset time.".into());
                    cx.notify();
                    return;
                };
                if !reset_matches(&self.shown_reset, self.timing, &account.id, at) {
                    self.error = Some("The account or reset time changed. Check both before scheduling.".into());
                    cx.notify();
                    return;
                }
                req.account = Some(account.id);
                when["at"] = serde_json::json!(at);
            }
            self.keep_draft(cx);
            let draft = self.draft_path.as_ref().map(|p| self.draft_saved.tracked(p));
            self.sending = true;
            self.error = None;
            let me = cx.entity().downgrade();
            let body = serde_json::json!({"request":req,"when":when});
            let id = self.app.read(cx).work_id("Schedule", &body, sb_core::talk::new_id());
            let sent = id.clone();
            let submitted = self.draft(cx);
            let scheduled = self.draft_saved.clone();
            let home = self.home.clone();
            let draft_path = self.draft_path.clone();
            let note = format!("{} on {}", self.name(cx), self.machine);
            self.app.update(cx, |st, cx| {
                st.remember_work("Schedule", note, body, &id);
                if let Some(w) = st.settings.outstanding.iter_mut().find(|w| w.id == id) {
                    w.draft = Some(scheduled.clone());
                }
                let settings = st.track_settings();
                let core = st.page_core.clone();
                st.call(
                    cx,
                    move |_| {
                        crate::save::before_send(draft.into_iter().chain(settings))?;
                        core.queue_start(&req, when, &sent)
                    },
                    move |st, result, cx| {
                        let here = st.chat_home() == home;
                        st.settle_work(
                            &id,
                            matches!(sb_core::talk::outcome(&result), sb_core::talk::Outcome::Unsure),
                            cx,
                        );
                        if result.is_ok() {
                            if let Some(p) = &draft_path {
                                scheduled.clear_if_current(p);
                            }
                            if here {
                                st.toast("Chat scheduled", None, false, cx);
                            }
                        }
                        cx.notify();
                        let _ = me.update(cx, |sheet, cx| {
                            sheet.sending = false;
                            match result {
                                Ok(()) => {
                                    if sheet.draft(cx) == submitted {
                                        sheet.drop_draft();
                                        cx.emit(SheetEvent::Close);
                                    } else {
                                        sheet.keep_draft(cx);
                                        sheet.error =
                                            Some("The earlier chat was scheduled. Your changes are still here.".into());
                                    }
                                }
                                Err(e) => sheet.error = Some(e.to_string()),
                            }
                            cx.notify();
                        });
                    },
                );
                cx.notify();
            });
            cx.notify();
            return;
        }
        self.keep_draft(cx);
        let once = self.agy_once(&req, cx);
        let quiet_codex = codex.is_some() && req.prompt.is_empty();
        let settings = self.app.update(cx, |s, _| {
            let body = serde_json::json!(req);
            let id = s.work_id("Start", &body, once.0.clone());
            s.remember_work(
                "Start",
                format!("{} on {}", names::topic_from(&req.prompt, &req.folder), req.machine),
                body,
                &id,
            );
            if let Some(w) = s.settings.outstanding.iter_mut().find(|w| w.id == id) {
                w.draft = Some(self.draft_saved.clone());
            }
            s.agy_start_out(once.clone())
        });
        let label = self.label(cx);
        let name = self.name(cx);
        // What was typed is saved before it is sent (the last keys may still be waiting for their pause): if the
        // sheet is closed and the start then fails, the message is there next time.
        let draft = self.draft_path.as_ref().map(|p| self.draft_saved.tracked(p));
        // The harbor already blocks opening another sheet while sending. Keep the
        // draft until the server answers, including across a process exit.
        let submitted = self.draft_saved.clone();
        let submitted_form = self.draft(cx);
        self.sending = true;
        self.error = None;
        cx.notify();
        let me = cx.entity().downgrade();
        let app = self.app.clone();
        let (open_term, machine) = (self.open_term, self.machine.clone());
        let (l2, n2) = (label.clone(), name.clone());
        let draft_path = self.draft_path.clone();
        let home = self.home.clone();
        self.app.update(cx, |s, cx| {
            s.start_new(
                req,
                label,
                name,
                (once.0.clone(), draft.into_iter().chain(settings).collect()),
                move |res: Result<Option<String>, CoreError>, cx: &mut App| {
                    let agy_said = app.update(cx, |s, _| s.agy_start_said(&once.0, &res));
                    if app.read(cx).chat_home() != home {
                        if res.is_ok() && let Some(p) = &draft_path {
                            submitted.clear_if_current(p);
                        }
                        let _ = me.update(cx, |s, cx| {
                            s.sending = false;
                            if res.is_ok() && s.draft(cx) == submitted_form {
                                s.drop_draft();
                                cx.emit(SheetEvent::Close);
                            } else {
                                s.keep_draft(cx);
                            }
                        });
                        return;
                    }
                    let said = agy_said.clone();
                    let shown = me.update(cx, |s, cx| {
                        s.sending = false;
                        match &res {
                            Ok(job) => {
                                s.app.update(cx, |app, _| {
                                    app.settings.last_chat_home = Some(home);
                                    app.settings.last_acp_request = agy;
                                    app.settings.last_chat = Some(last_chat);
                                    app.save_settings();
                                });
                                if s.draft(cx) != submitted_form {
                                    s.keep_draft(cx);
                                    s.error = Some("The earlier request arrived. Your changes are still here.".into());
                                    cx.notify();
                                    return;
                                }
                                if let Some(p) = &s.draft_path { submitted.clear_if_current(p); }
                                s.drop_draft();
                                // Codex starts its chat at the first message: until then there is no row.
                                if quiet_codex {
                                    s.app.update(cx, |st, cx| {
                                        st.toast(
                                            "Codex starts when you send the first message. The chat shows on the board then.",
                                            None,
                                            false,
                                            cx,
                                        )
                                    });
                                }
                                // The server remembers this setup as the last one used.
                                if !agy {
                                    s.app.update(cx, |st, cx| st.load_prefs(|_, _| {}, cx));
                                }
                                if let (true, Some(job)) = (open_term, job) {
                                    cx.emit(SheetEvent::Started { job: job.clone(), machine, label: l2, title: n2 });
                                }
                                cx.emit(SheetEvent::Close)
                            }
                            // Claude was never let into the folder: ask, then send it again with the answer.
                            Err(CoreError::Trust { folder_shown, declined, own, .. }) => {
                                let shown = if folder_shown.is_empty() {
                                    places::shown(&asked_folder, "Claude folder")
                                } else {
                                    folder_shown.clone()
                                };
                                if s.quick {
                                    let who = s.acp(cx).map_or("Claude", |a| a.name());
                                    s.quick_failed(format!("{who} needs your OK to work in {shown}. Check the folder before starting."), cx);
                                }
                                if let Some(target) = asked_target.filter(|target| s.trust_target(cx).as_ref() == Some(target)) {
                                    s.trust_ask = Some((shown, *declined, own.clone(), target));
                                } else {
                                    s.error = Some("The chat destination changed. Check the folder and start again.".into());
                                }
                            }
                            Err(e) => {
                                // (a dropped connection too: the server may have read it before that)
                                s.unsure = matches!(sb_core::talk::outcome(&res), sb_core::talk::Outcome::Unsure);
                                let said = agy_said.unwrap_or_else(|| e.to_string());
                                if s.quick {
                                    s.quick_failed(
                                        if s.unsure {
                                            sb_core::talk::MAYBE_STARTED.into()
                                        } else {
                                            format!("Couldn't start the chat. {said} Check the computer and agent, then try again.")
                                        },
                                        cx,
                                    );
                                }
                                s.error = Some(said);
                            }
                        }
                        cx.notify();
                    });
                    // Closed before the answer came back: say it in the corner instead, and a draft that started
                    // does not come back next time.
                    match (shown, res) {
                        (Err(_), Err(e)) => {
                            let why = said.unwrap_or_else(|| e.to_string());
                            app.update(cx, |s, cx| s.toast(why, None, true, cx))
                        }
                        (Err(_), Ok(_)) => {
                            if let Some(p) = &draft_path {
                                submitted.clear_if_current(p);
                            }
                        }
                        _ => {}
                    }
                },
                cx,
            )
        });
    }

    // ---------- rendering ----------

    /// "Open its terminal": a check box left of Cancel, on by default.
    fn term_toggle(&self, t: &Theme, cx: &Context<Self>) -> impl IntoElement {
        let on = self.open_term;
        let (hover, accent, line2, on_accent) = (t.hover, t.accent, t.line2, t.on_accent);
        ui::focusable_flat(div().id("nw-term"), t)
            .role(gpui::Role::CheckBox)
            .aria_label(if self.agy_on(cx) { "Open the chat" } else { "Open its terminal" })
            .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
            .flex_none()
            .h(crate::ui::font(32.))
            .px(px(8.))
            .mr(px(4.))
            .flex()
            .items_center()
            .gap(px(sb_core::chat_states::GAP))
            .rounded(px(ui::R_CTRL))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .active(|d| d.opacity(0.8))
            .text_size(ui::font(12.5))
            .text_color(if on { t.ink } else { t.dim })
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.open_term = !this.open_term;
                cx.notify();
            }))
            .child(
                div()
                    .flex_none()
                    .size(px(15.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(ui::R_MIN))
                    .when(on, |d| d.bg(accent))
                    .when(!on, |d| d.shadow(vec![Theme::ring(line2)]))
                    .when(on, |d| d.child(ui::icon("check", 11., on_accent))),
            )
            .child(if self.agy_on(cx) { "Open the chat" } else { "Open its terminal" })
    }

    /// The tools this chat starts with: Auto, or the ones on for every new chat (the server adds them too) then the
    /// picked ones. An older server (no Auto) gets the list as before, and nothing when it is empty.
    fn tools_to_send(&self, cx: &App) -> sb_core::net::Tools {
        use sb_core::net::Tools;
        let Some(lib) = self.app.read(cx).lib() else { return Tools::None };
        if lib.has_auto() && !self.tools_pick {
            return Tools::Auto;
        }
        let mut out: Vec<String> = lib.defaults.iter().filter(|d| lib.tool(d).is_some()).cloned().collect();
        for t in &self.tools {
            if lib.tool(t).is_some() && !out.contains(t) {
                out.push(t.clone());
            }
        }
        if out.is_empty() && !lib.has_auto() { Tools::None } else { Tools::Pick(out) }
    }

    /// Screenshots: the tools on Pick.
    pub fn shot_pick(&mut self, cx: &mut Context<Self>) {
        self.tools_pick = true;
        cx.notify();
    }

    /// Auto | Pick, on a server that knows Auto; Auto says in one line what the chat gets.
    fn tools_mode_line(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let app = self.app.read(cx);
        let lib = app.lib()?;
        if !lib.has_auto() {
            return None;
        }
        let pick = self.tools_pick;
        let seg = ui::seg_box(t)
            .child(
                ui::seg_btn(t, "nw-tools-auto", !pick, false)
                    .child(ui::icon("auto", 12., if pick { t.dim } else { t.accent }))
                    .aria_label("Auto")
                    .child("Auto")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.tools_pick = false;
                        cx.notify();
                    })),
            )
            .child(ui::seg_btn(t, "nw-tools-pick", pick, false).aria_label("Pick").child("Pick").on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.tools_pick = true;
                    cx.notify();
                }),
            ));
        let mut row = div().flex_1().min_w_0().flex().flex_wrap().items_center().gap(px(10.)).child(seg);
        if !pick {
            let (skills, all_skills, mcps) = lib.auto_counts();
            let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
            let skill_part = if skills > 0 && skills == all_skills {
                Some("All skills".to_string())
            } else {
                (skills > 0).then(|| plural(skills, "skill"))
            };
            let mcp_part = (mcps > 0).then(|| plural(mcps, "MCP tool"));
            let what = match (skill_part, mcp_part) {
                (Some(a), Some(b)) => format!("{a} + {b}"),
                (Some(a), None) => a,
                (None, Some(b)) => b,
                (None, None) => "No tools".to_string(),
            };
            let on = if sb_core::board::hide_computers(&app.snap) {
                String::new()
            } else if self.machine == AUTO_MACHINE {
                " on the computer Auto picks".to_string()
            } else {
                format!(" on {}", app.snap.label_of(&self.machine).unwrap_or_else(|| self.machine.clone()))
            };
            let n = skills + mcps;
            row = row.child(
                ui::line(format!("{what} {} ready{on}", if n == 1 { "is" } else { "are" }))
                    .flex_1()
                    .text_size(ui::font(12.5))
                    .text_color(t.dim),
            );
        }
        Some(row.into_any_element())
    }

    /// Tools: every tool in the library as a check chip. The ones on for every new chat are checked and locked.
    fn tools_line(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let lib = self.app.read(cx).lib()?;
        if !self.tools_pick && lib.has_auto() {
            return None;
        }
        let mut row = div().flex_1().min_w_0().flex().flex_wrap().items_center().gap(px(6.));
        if lib.tools.is_empty() {
            let open =
                ui::setup_btn(t, "nw-tools-lib", "Open Library").on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                    crate::settings::open_at(crate::settings::Section::Library, cx)
                }));
            return Some(
                ui::setup_note(t, "cube", "No tools in the library yet. Add one there to offer it to new chats.", open)
                    .into_any_element(),
            );
        }
        let mut locked_any = false;
        for tool in &lib.tools {
            let locked = lib.is_default(&tool.name);
            locked_any |= locked;
            let on = locked || self.tools.contains(&tool.name);
            let name = tool.name.clone();
            let ic = if tool.kinds.iter().any(|k| k == "mcp") { "cube" } else { "spark" };
            row = row.child(
                ui::check_chip(t, SharedString::from(format!("nw-tool-{}", tool.name)), on, locked, ic, &tool.name)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if locked {
                            return;
                        }
                        if !this.tools.contains(&name) {
                            this.tools.push(name.clone());
                        } else {
                            this.tools.retain(|x| x != &name);
                        }
                        cx.notify();
                    })),
            );
        }
        if locked_any {
            row = row.child(
                div().text_size(ui::font(12.)).text_color(t.faint).child("Locked tools stay on for every new chat."),
            );
        }
        Some(row.into_any_element())
    }

    /// A word that acts, in the accent color.
    fn link(t: &Theme, id: impl Into<gpui::ElementId>, text: impl Into<SharedString>) -> gpui::Stateful<gpui::Div> {
        ui::link(t, id, text)
    }

    /// An option that is on or off: a check box, an icon and its name.
    fn toggle_chip(t: &Theme, id: &'static str, on: bool, ic: &str, label: &str) -> gpui::Stateful<gpui::Div> {
        ui::check_chip(t, id, on, false, ic, label)
    }

    /// The setups above the form: the one used last, the saved presets, and Save.
    fn setups(&self, t: &Theme, focused: bool, cx: &Context<Self>) -> AnyElement {
        let Some(p) = &self.prefs else { return div().into_any_element() };
        let cur = self.current_setup(None);
        let blank = flags::setup(&Opts::default(), "", "normal", None);
        let chip = |id: SharedString, label: String, on: bool| {
            let (hover, accent) = (t.hover, t.accent);
            ui::focusable_flat(div().id(id), t)
                .role(gpui::Role::RadioButton)
                .aria_label(label.clone())
                .aria_selected(on)
                .flex_none()
                .h(crate::ui::font(26.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(ui::R_SHEET))
                .cursor_pointer()
                .border_1()
                .border_color(if on { accent.alpha(0.6) } else { t.line })
                .when(on, |d| d.bg(accent.alpha(if t.dark { 0.16 } else { 0.08 })).text_color(t.ink))
                .when(!on, |d| d.text_color(t.ink2).hover(move |s| s.bg(hover)))
                .text_size(ui::font(12.))
                .max_w_full()
                .child(ui::line(label))
        };
        // Every saved setup shows (the server keeps up to 12): the row wraps onto more lines.
        let mut row = div().flex_none().pt(px(2.)).flex().flex_wrap().items_center().gap(px(6.));
        if self.naming {
            return row
                .child(
                    div()
                        .w(px(170.))
                        .h(crate::ui::font(28.))
                        .px(px(9.))
                        .flex()
                        .items_center()
                        .rounded(px(ui::R_CTRL))
                        .border_1()
                        .border_color(if focused { t.accent } else { t.line })
                        .text_size(ui::font(12.5))
                        .text_color(t.ink)
                        .child(gpui_base::Input::new(&self.preset)),
                )
                .child(
                    ui::primary_btn(t, "nw-ps-save", 28.)
                        .px(px(10.))
                        .text_size(ui::font(12.5))
                        .aria_label("Save")
                        .child("Save")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_preset(cx))),
                )
                .child(
                    ui::ghost(t, "nw-ps-cancel", None, None)
                        .h(crate::ui::font(28.))
                        .px(px(8.))
                        .text_size(ui::font(12.5))
                        .child("Cancel")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.naming = false;
                            cx.notify();
                        })),
                )
                .into_any_element();
        }
        // One click back to nothing picked (the setup used last fills the options in when the sheet opens).
        if !flags::same_setup(&cur, &blank) {
            let none = blank.clone();
            row = row.child(
                chip("nw-ps-none".into(), "Defaults".into(), false)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.apply_setup(&none, cx))),
            );
        }
        if let Some(last) = p.last.clone().filter(|l| !flags::same_setup(l, &blank)) {
            let on = flags::same_setup(&cur, &last);
            row = row.child(
                chip("nw-ps-last".into(), "Last used".into(), on)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.apply_setup(&last, cx))),
            );
        }
        for (i, ps) in p.presets.iter().enumerate() {
            let on = flags::same_setup(&cur, ps);
            let ps2 = ps.clone();
            row = row.child(
                chip(
                    SharedString::from(format!("nw-ps-{i}")),
                    ps.name.clone().unwrap_or_else(|| format!("Setup {}", i + 1)),
                    on,
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.apply_setup(&ps2, cx))),
            );
        }
        let saved = p.presets.iter().any(|x| flags::same_setup(&cur, x));
        if !saved && !flags::same_setup(&cur, &blank) {
            row = row.child(
                ui::ghost(t, "nw-ps-new", None, None)
                    .h(crate::ui::font(26.))
                    .px(px(8.))
                    .text_size(ui::font(12.))
                    .child(ui::icon("plus", 12., t.dim))
                    .child("Save setup")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.naming = true;
                        this.preset.update(cx, |n, cx| {
                            n.set_value("", window, cx);
                            n.focus(window, cx);
                        });
                        cx.notify();
                    })),
            );
        }
        row.into_any_element()
    }

    /// The rows the first message box takes: from three lines up to `max`, or what its handle was dragged to.
    fn fit_message(&mut self, max: usize, cx: &mut Context<Self>) {
        let want = match self.msg_fixed {
            Some(r) => (r, r),
            None => (MSG_MIN_ROWS, max.max(MSG_MIN_ROWS)),
        };
        if want != self.msg_rows {
            self.msg_rows = want;
            self.msg.update(cx, |m, cx| m.set_auto_grow(want.0, want.1, cx));
        }
    }

    fn drag_message(&mut self, y: f32, cx: &mut Context<Self>) {
        if let Some((y0, r0)) = self.msg_drag {
            let r = (r0 as f32 + (y - y0) / MSG_LINE).round().clamp(2., 40.) as usize;
            if self.msg_fixed != Some(r) {
                self.msg_fixed = Some(r);
                cx.notify();
            }
        }
    }

    fn message_box(&self, t: &Theme, focused: bool, cx: &Context<Self>) -> impl IntoElement {
        let well = if t.dark { t.bg2 } else { t.bg };
        let hcell = self.msg_h.clone();
        let count = (self.msg_len >= MSG_COUNT_FROM).then(|| format!("{} characters", thousands(self.msg_len)));
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(7.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(ui::lbl("First message", t.label))
                    .when_some(count, |d, c| {
                        d.child(div().font_family(NUM).text_size(ui::font(11.)).text_color(t.faint).child(c))
                    }),
            )
            .child(
                div()
                    .relative()
                    .px(px(12.))
                    .pt(px(10.))
                    .pb(px(12.))
                    .rounded(px(ui::R_CARD))
                    .border_1()
                    .border_color(if focused { t.accent } else { t.line })
                    .when(focused, |d| d.shadow(vec![Theme::ring(t.accent)]))
                    .bg(well)
                    .text_size(ui::font(13.5))
                    .line_height(relative(1.5))
                    .text_color(t.ink)
                    .child(gpui_base::Textarea::new(&self.msg))
                    .child(
                        canvas(move |b, _, _| hcell.set(f32::from(b.size.height)), |_, _, _, _| {})
                            .absolute()
                            .inset_0(),
                    )
                    // The handle: drag it to make the box taller or shorter; a double click lets it follow the text again.
                    .child(
                        div()
                            .id("nw-msg-grip")
                            .absolute()
                            .bottom_0()
                            .left(px(40.))
                            .right(px(40.))
                            .h(px(9.))
                            .flex()
                            .justify_center()
                            .items_center()
                            .cursor_ns_resize()
                            .child(div().w(px(28.)).h(px(3.)).rounded_full().bg(if self.msg_drag.is_some() {
                                t.accent
                            } else {
                                t.line2
                            }))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    if e.click_count >= 2 {
                                        this.msg_fixed = None;
                                        this.msg_drag = None;
                                    } else {
                                        let rows = ((this.msg_h.get() - MSG_PAD) / MSG_LINE).round().max(2.) as usize;
                                        this.msg_drag = Some((f32::from(e.position.y), rows));
                                    }
                                    cx.notify();
                                }),
                            ),
                    ),
            )
    }

    pub fn finding_computer(&self, window: &Window, cx: &App) -> bool {
        self.fleet_inputs.iter().any(|e| e.focus_handle(cx).is_focused(window))
    }

    // Search is a view of the choices. Only a click changes the launch or Chrome target.
    fn fleet_picker(&self, t: &Theme, chrome: bool, cx: &Context<Self>) -> (Option<AnyElement>, Vec<usize>) {
        let snap = &self.app.read(cx).snap;
        let slot = usize::from(chrome);
        let input = &self.fleet_inputs[slot];
        let query = input.read(cx).value().to_string();
        if snap.machines.len() <= FLEET_PAGE && query.is_empty() {
            return (None, (0..snap.machines.len()).collect());
        }
        let (page, total, indices) = fleet_page(
            snap.machines.iter().map(|m| (m.name.as_str(), m.label.as_str())),
            &query,
            self.fleet_pages[slot],
        );
        let selected = if chrome { self.chrome_machine.as_deref() } else { Some(self.machine.as_str()) };
        let label = selected
            .filter(|id| *id != AUTO_MACHINE)
            .map(|id| snap.machine(id).map_or(id, |m| m.label.as_str()))
            .unwrap_or(if chrome { "No preference" } else { "Auto" });
        let start = page * FLEET_PAGE;
        let end = start + indices.len();
        let count =
            if total == 0 { "No matching computers".into() } else { format!("{} to {end} of {total}", start + 1) };
        let button = |name: &'static str, dest: usize| {
            ui::line_btn(t, SharedString::from(format!("fleet-{slot}-{name}")), 28.)
                .aria_label(format!("{name} page of computers"))
                .px(px(7.))
                .child(name)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.fleet_pages[slot] = dest;
                    cx.notify();
                }))
        };
        let picker = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(5.))
            .text_size(ui::font(12.))
            .text_color(t.dim)
            .child(ui::wrap(format!("Selected: {label}")))
            .child(
                div()
                    .w_full()
                    .h(crate::ui::font(32.))
                    .px(px(8.))
                    .rounded(px(ui::R_CTRL))
                    .border_1()
                    .border_color(t.line)
                    .bg(t.bg)
                    .text_color(t.ink)
                    .flex()
                    .items_center()
                    .child(gpui_base::Input::new(input)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(count)
                    .when(page > 0, |d| d.child(button("Previous", page - 1)))
                    .when(end < total, |d| d.child(button("Next", page + 1))),
            );
        (Some(picker.into_any_element()), indices)
    }

    fn chrome_line(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.opt.chrome {
            return None;
        }
        let snap = &self.app.read(cx).snap;
        let pref = self.chrome_machine.as_deref().and_then(|n| snap.machine(n));
        let up = |m: &sb_core::Machine| !m.is_offline();
        let has = |m: &sb_core::Machine| m.chrome.as_ref().is_some_and(|c| c.connector);
        let mut text = String::new();
        let mut use_to: Option<(String, String)> = None;
        if self.is_auto() {
            text = match pref {
                Some(p) => format!("Auto sends this chat to {}, its Chrome computer.", p.label),
                None => "Auto sends it to a computer with Claude in Chrome.".into(),
            };
        } else if let Some(m) = snap.machine(&self.machine) {
            let alt = pref
                .filter(|p| up(p) && p.name != m.name)
                .or_else(|| snap.machines.iter().find(|x| x.name != m.name && up(x) && has(x)));
            match &m.chrome {
                Some(c) if !c.connector => {
                    text = format!(
                        "Claude in Chrome is unavailable on {}.{}",
                        m.label,
                        if c.installed { " Chrome is installed, but not the extension." } else { "" }
                    );
                    match alt {
                        Some(a) => use_to = Some((a.name.clone(), a.label.clone())),
                        None => text.push_str(" No online computer has Claude in Chrome available."),
                    }
                }
                _ => match pref {
                    Some(p) if p.name != m.name && up(p) => {
                        text = format!("{} is this chat's Chrome computer.", p.label);
                        use_to = Some((p.name.clone(), p.label.clone()));
                    }
                    Some(p) if p.name == m.name => text = format!("{} is this chat's Chrome computer.", m.label),
                    _ if has(m) => text = format!("Claude in Chrome on {}.", m.label),
                    _ => {}
                },
            }
        }
        // No machine online has Claude in Chrome: the shared not-set-up note, pointing at the Chrome settings.
        if !snap.machines.iter().any(|x| up(x) && has(x)) && pref.is_none() {
            let open =
                ui::setup_btn(t, "nw-chrome-set", "Open Settings").on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                    crate::settings::open_at(crate::settings::Section::Chrome, cx)
                }));
            return Some(
                ui::setup_note(
                    t,
                    "globe",
                    "Claude in Chrome isn't available on any online computer. Check Settings > Chrome or choose another option.",
                    open,
                )
                .into_any_element(),
            );
        }
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(sb_core::chat_states::GAP))
            .text_size(ui::font(12.))
            .text_color(t.dim)
            .child(ui::icon("globe", 13., t.faint));
        if !text.is_empty() {
            row = row.child(text);
        }
        if let Some((name, label)) = use_to {
            row = row.child(Self::link(t, "nw-chrome-use", format!("Use {label}")).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.chrome_machine = Some(name.clone());
                    this.set_machine(name.clone(), cx)
                },
            )));
        }
        row = row.child(
            Self::link(t, "nw-chrome-set", if self.chrome_set { "Done" } else { "Change" }).text_color(t.dim).on_click(
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.chrome_set = !this.chrome_set;
                    cx.notify();
                }),
            ),
        );
        if self.chrome_set {
            let mut keys = div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .child(div().text_color(t.faint).child("This chat's Chrome computer:"));
            let (search, indices) = self.fleet_picker(t, true, cx);
            row = row.children(search);
            for index in indices {
                let m = &snap.machines[index];
                let on = self.chrome_machine.as_deref() == Some(m.name.as_str());
                let name = m.name.clone();
                keys = keys.child(
                    ui::seg_btn(t, SharedString::from(format!("nw-cpref-{}", m.name)), on, false)
                        .h_auto()
                        .min_h(crate::ui::font(24.))
                        .py(px(3.))
                        .rounded(px(ui::R_CTRL))
                        .border_1()
                        .border_color(if on { t.accent.alpha(0.6) } else { t.line })
                        .child(ui::wrap(m.label.clone()).max_w(px(200.)).line_height(relative(1.25)))
                        .when(!has(m), |d| d.child(div().text_color(t.faint).child("(no extension)")))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            // only this chat: tap again to clear; a picked machine also runs it unless Auto picks
                            if this.chrome_machine.as_deref() == Some(name.as_str()) {
                                this.chrome_machine = None;
                            } else {
                                this.chrome_machine = Some(name.clone());
                                if !this.is_auto() {
                                    this.set_machine(name.clone(), cx);
                                }
                            }
                            this.prev_q = None;
                            this.preview(cx);
                            cx.notify();
                        })),
                );
            }
            row = row.child(keys);
        }
        Some(row.into_any_element())
    }

    /// The options band under the message and the folder: effort, Chrome, permissions, extra folders, Other
    /// flags, and the command the machine runs.
    fn options(&self, t: &Theme, other_focused: bool, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let label = |text: &str| {
            div().flex_none().w(px(LABEL_W)).text_size(ui::font(12.)).text_color(t.label).child(text.to_string())
        };
        let locked = flags::effort_locked(self.mode);
        // Five choices each: dropdowns (two to four short choices are segmented buttons).
        // The levels the picked model takes, as the machines' Claude Code reports them (a stand-in before that).
        let choices = self.effort_menu(cx);
        let shown = choices
            .iter()
            .find(|c| c.0 == self.opt.effort)
            .map(|c| c.1.clone())
            .unwrap_or_else(|| sb_core::actions::effort_word(&self.opt.effort));
        let efforts = ui::pick_owned(
            t,
            cx,
            "nw-effort",
            self.drop.is_open("nw-effort"),
            shown,
            choices.into_iter().map(|(v, l)| (v, l, None)).collect(),
            &self.opt.effort,
            locked,
            |v| &mut v.drop,
            |v, e, _| {
                v.opt.effort = e;
                v.touched = true;
            },
        );
        let perms = ui::choice(
            t,
            cx,
            "nw-perm",
            self.drop.is_open("nw-perm"),
            &PERMS,
            &self.opt.perm,
            false,
            Some("bypassPermissions"),
            |v| &mut v.drop,
            |v, p, _| {
                v.opt.perm = p.to_string();
                v.touched = true;
            },
        );
        let chrome = Self::toggle_chip(t, "nw-chrome", self.opt.chrome, "globe", "Claude in Chrome").on_click(
            cx.listener(|this, _: &ClickEvent, _, cx| {
                this.opt.chrome = !this.opt.chrome;
                this.touched = true;
                this.preview(cx);
                cx.notify();
            }),
        );
        let dirs = self.dirs_row(t, cx);
        let err = self.other_error(false);
        let well = if t.dark { t.bg2 } else { t.bg };
        let other = div()
            .flex_1()
            .min_w_0()
            .h(crate::ui::font(30.))
            .px(px(10.))
            .flex()
            .items_center()
            .rounded(px(ui::R_CTRL))
            .border_1()
            .border_color(if err.is_some() {
                t.bad
            } else if other_focused {
                t.accent
            } else {
                t.line
            })
            .bg(well)
            .font_family(NUM)
            .text_size(ui::font(12.))
            .text_color(t.ink)
            .child(gpui_base::Input::new(&self.other));
        let cmd = flags::cmd_text(&self.opt, if self.locked() { ULTRA_MODEL } else { &self.model }, self.mode);
        div()
            .flex_none()
            .px(px(22.))
            .pt(px(12.))
            .pb(px(10.))
            .flex()
            .flex_col()
            .gap(px(9.))
            .border_t_1()
            .border_color(t.rule)
            .child(div().flex().items_center().gap(px(10.)).child(label("Browser")).child(chrome))
            .children(self.chrome_line(t, cx).map(|l| div().pl(px(INDENT)).child(l)))
            .children(
                self.tools_mode_line(t, cx)
                    .map(|l| div().flex().items_center().gap(px(10.)).child(label("Tools")).child(l)),
            )
            .children(self.tools_line(t, cx).map(|l| {
                let auto = self.app.read(cx).lib().is_some_and(|l| l.has_auto());
                div()
                    .flex()
                    .items_start()
                    .gap(px(10.))
                    .child(if auto { label("").pt(px(7.)) } else { label("Tools").pt(px(7.)) })
                    .child(l)
            }))
            .child(div().flex().items_center().gap(px(10.)).child(label("Permissions")).child(perms))
            .when(self.offers("effort", cx), |d| {
                d.child(div().flex().items_center().gap(px(10.)).child(label("Effort")).child(efforts).when(
                    locked,
                    |d| {
                        d.child(div().text_size(ui::font(12.)).text_color(t.faint).child(if self.mode == "max" {
                            "Max sets it."
                        } else {
                            "UltraCode sets it."
                        }))
                    },
                ))
            })
            .child(div().flex().items_center().gap(px(10.)).child(label("Folders")).child(dirs))
            .child(self.more_section(t, window, cx))
            .child(div().flex().items_center().gap(px(10.)).child(label("Other flags")).child(other))
            .when_some(err, |d, e| d.child(div().pl(px(INDENT)).text_size(ui::font(12.)).text_color(t.bad).child(e)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(sb_core::chat_states::GAP))
                    .pl(px(INDENT))
                    .font_family(NUM)
                    .text_size(ui::font(11.5))
                    .text_color(t.faint)
                    .child(ui::icon("term", 12., t.faint))
                    .child(ui::wrap(cmd).flex_1()),
            )
    }

    /// The extra folders (--add-dir, or a Codex chat's add_dirs) and the button that adds one.
    fn dirs_row(&self, t: &Theme, cx: &Context<Self>) -> gpui::Div {
        let mut dirs = div().flex_1().min_w_0().flex().flex_wrap().items_center().gap(px(6.));
        for d in &self.opt.dirs {
            let d2 = d.clone();
            dirs = dirs.child(
                div()
                    .flex_none()
                    .h(crate::ui::font(26.))
                    .pl(px(9.))
                    .pr(px(3.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .rounded(px(ui::R_CTRL))
                    .bg(t.chip_bg)
                    .text_size(ui::font(12.))
                    .text_color(t.chip_ink)
                    .child(ui::icon("folder", 12., t.dim))
                    .child(fmt::last_seg(d))
                    .child(
                        ui::icon_btn(t, SharedString::from(format!("nw-dir-x-{d}")), "x", 20.)
                            .aria_label(format!("Remove folder {}", fmt::last_seg(d)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_dir(d2.clone(), cx))),
                    ),
            );
        }
        let auto = self.is_auto();
        if !auto {
            dirs = dirs.child(
                ui::ghost(t, "nw-dirs", None, None)
                    .h(crate::ui::font(26.))
                    .px(px(8.))
                    .text_size(ui::font(12.))
                    .when(self.adding, |d| d.bg(t.sel))
                    .child(ui::icon("plus", 12., t.dim))
                    .child(if self.opt.dirs.is_empty() { "Add a folder" } else { "Add" })
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        if this.can_browse(cx) {
                            return this.open_chooser(true, window, cx);
                        }
                        this.adding = !this.adding;
                        cx.notify();
                    })),
            );
        } else if self.opt.dirs.is_empty() {
            dirs = dirs.child(
                div().text_size(ui::font(12.)).text_color(t.faint).child("Choose a computer before adding folders."),
            );
        }
        dirs
    }

    fn field(t: &Theme, label: &str, body: impl IntoElement) -> gpui::Div {
        div().flex().flex_col().items_start().gap(px(7.)).child(ui::lbl(label, t.label)).child(body)
    }

    fn folder_row(&self, t: &Theme, f: &ApiFolder, depth: usize, expander: bool, cx: &Context<Self>) -> AnyElement {
        let added = self.adding && self.opt.dirs.contains(&f.folder);
        let on = if self.adding { added } else { f.folder == self.folder };
        let accent = t.accent;
        let name = f.name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| fmt::last_seg(&f.folder));
        let open = self.open.contains(&f.folder);
        let (pick, tog) = (f.folder.clone(), f.folder.clone());
        let hover = t.hover;
        let mut row = div().pl(px(depth as f32 * 16.)).flex().items_center().gap(px(2.));
        row = if expander && f.kids == Some(true) {
            row.child(
                ui::focusable_flat(div().id(SharedString::from(format!("fx-{}", f.folder))), t)
                    .role(gpui::Role::Button)
                    .aria_label(format!("Subfolders of {name}"))
                    .aria_expanded(open)
                    .flex_none()
                    .w(px(24.))
                    .h(crate::ui::font(30.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(ui::R_ITEM))
                    .cursor_pointer()
                    .child(ui::icon(if open { "down" } else { "chev" }, 13., t.faint))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle(tog.clone(), cx))),
            )
        } else {
            row.child(div().flex_none().w(px(24.)))
        };
        row.child(
            ui::focusable_flat(div().id(SharedString::from(format!("fr-{}-{}", depth, f.folder))), t)
                .role(gpui::Role::RadioButton)
                .aria_label(format!("Folder {}", f.folder))
                .aria_selected(on)
                .flex_1()
                .min_w_0()
                .h(crate::ui::font(30.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(ui::R_CTRL))
                .cursor_pointer()
                .text_size(ui::font(13.))
                .text_color(if on { t.ink } else { t.ink2 })
                .when(on, |d| d.bg(t.sel))
                .when(!on, |d| d.hover(move |s| s.bg(hover)))
                .child(ui::line(name).flex_1())
                .when_some(f.recent.filter(|r| *r > 0.0 && !self.adding), |d, r| {
                    d.child(
                        div()
                            .flex_none()
                            .font_family(NUM)
                            .text_size(ui::font(11.5))
                            .text_color(t.faint)
                            .child(fmt::sago(r, AppState::now())),
                    )
                })
                .when(added, |d| d.child(ui::icon("check", 13., accent)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if this.adding {
                        return this.toggle_dir(pick.clone(), cx);
                    }
                    this.pick_folder(pick.clone(), cx);
                })),
        )
        .into_any_element()
    }

    /// Auto's line under the machine row: the rules' pick for what is typed so far.
    fn preview_line(&self, t: &Theme, cx: &Context<Self>) -> impl IntoElement {
        use sb_core::TextRun;
        let run = |text: &str, bold: bool| TextRun { text: text.to_string(), bold };
        let body = match self.prev.as_ref().filter(|_| self.prev_want.is_none()) {
            None => div().text_color(t.faint).child("Finding the best fit..."),
            Some(Preview::Off(e)) => {
                div().flex().flex_col().items_start().gap(px(4.)).child(ui::wrap(e.clone()).text_color(t.bad)).when(
                    e.contains("Offline:"),
                    |d| {
                        d.child(
                            ui::line_btn(t, "wait-auto", 28.)
                                .aria_label("Choose a computer to wait for")
                                .child("Choose a computer to wait for")
                                .on_click(cx.listener(|s, _: &ClickEvent, _, cx| {
                                    if !s.sending {
                                        s.timing = "on";
                                        s.error = None;
                                        cx.notify();
                                    }
                                })),
                        )
                    },
                )
            }
            Some(Preview::Pick { label, why, others, typed }) => {
                let why = lc_first(why);
                let mut runs = vec![run("Auto: ", false), run(label, true)];
                if !why.is_empty() {
                    runs.push(run(&format!(", {why}"), false));
                }
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_color(t.ink2).child(ui::runs_text(&runs, t.ink)))
                    .children(
                        others.iter().map(|line| ui::wrap(line.clone()).text_color(t.dim).text_size(ui::font(12.))),
                    )
                    .child(if self.selected_agent(cx) != sb_core::accounts::Agent::Claude {
                        div().text_size(ui::font(12.)).text_color(t.dim).child("Auto uses rules for this agent.")
                    } else if self.rules_pick() {
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(2.))
                            .text_size(ui::font(11.5))
                            .text_color(t.faint)
                            .child(ui::wrap(rules_note()))
                            .child(ui::link(t, "nw-ai-auto", "Open Settings").on_click(cx.listener(
                                |_, _: &ClickEvent, _, cx| {
                                    crate::settings::open_at(crate::settings::Section::Privacy, cx)
                                },
                            )))
                    } else {
                        div().text_size(ui::font(11.5)).text_color(t.faint).child(if *typed {
                            "Auto checks again when you start. Project rules take priority."
                        } else {
                            "Type the first message and the pick follows it."
                        })
                    })
            }
        };
        div()
            .w_full()
            .flex()
            .items_start()
            .gap(px(7.))
            .text_size(ui::font(12.))
            .line_height(relative(1.4))
            .child(div().flex_none().pt(px(2.)).child(ui::icon("auto", 13., t.accent)))
            .child(body)
    }

    /// Auto's folder panel: the folder comes with the machine unless one is typed.
    fn auto_note(&self, t: &Theme) -> impl IntoElement {
        use sb_core::TextRun;
        div()
            .flex_1()
            .min_h_0()
            .px(px(16.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex_none()
                    .size(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(ui::R_CARD))
                    .bg(t.accent.alpha(if t.dark { 0.16 } else { 0.10 }))
                    .child(ui::icon("auto", 17., t.accent)),
            )
            .child(div().text_size(ui::font(12.5)).line_height(relative(1.5)).text_color(t.ink2).child(ui::runs_text(
                &[
                    TextRun { text: "Picked with the computer.".into(), bold: true },
                    TextRun {
                        text: " A repo the message names, if that computer has it, or else its Claude folder. Type a folder below to pick it yourself."
                            .into(),
                        bold: false,
                    },
                ],
                t.ink,
            )))
    }

    fn tree_rows(&self, t: &Theme, parent: &str, depth: usize, out: &mut Vec<AnyElement>, cx: &Context<Self>) {
        let note = |text: &str, depth: usize| {
            div()
                .ml(px(26. + depth as f32 * 16.))
                .my(px(6.))
                .text_size(ui::font(12.5))
                .text_color(t.faint)
                .child(text.to_string())
                .into_any_element()
        };
        match self.tree.get(parent) {
            Some(list) if list.is_empty() => {
                out.push(note(if parent.is_empty() { "No folders found." } else { "No subfolders." }, depth))
            }
            Some(list) => {
                for f in list {
                    out.push(self.folder_row(t, f, depth, true, cx));
                    if self.open.contains(&f.folder) {
                        self.tree_rows(t, &f.folder, depth + 1, out, cx);
                    }
                }
            }
            None if self.failed.contains(parent) => out.push(note(
                "Couldn't load the folders. Check the computer's connection, then reopen the folder list.",
                depth,
            )),
            None => {}
        }
    }

    /// The places beyond the Claude folder, under the recent folders: home and its usual folders while
    /// "Anywhere in home" is on, and the places added at the machine.
    fn places_rows(&self, t: &Theme, label: &str, rows: &mut Vec<AnyElement>, cx: &Context<Self>) {
        let Some(nav) = &self.nav else { return };
        let Some(p) = nav.read(cx).places() else { return };
        if p.old {
            return;
        }
        let list: Vec<_> = p.places.iter().filter(|x| x.kind != "claude" && (p.roam || x.kind == "place")).collect();
        if list.is_empty() && p.roam {
            return;
        }
        rows.push(
            div()
                .mt(px(12.))
                .mb(px(4.))
                .ml(px(26.))
                .child(ui::lbl(&format!("Elsewhere on {label}"), t.faint))
                .into_any_element(),
        );
        for (i, pl) in list.into_iter().enumerate() {
            let to = pl.folder.clone();
            rows.push(
                div()
                    .pl(px(16.))
                    .child(
                        crate::files::place_row(t, SharedString::from(format!("nw-pl-{i}")), pl, false).on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| this.browse(Some(to.clone()), cx)),
                        ),
                    )
                    .into_any_element(),
            );
        }
        if !p.roam {
            let m = self.machine.clone();
            rows.push(
                div()
                    .ml(px(26.))
                    .mr(px(8.))
                    .mt(px(4.))
                    .flex()
                    .flex_wrap()
                    .gap_x(px(4.))
                    .text_size(ui::font(12.))
                    .text_color(t.faint)
                    .child("Anywhere in home is off here.")
                    .child(Self::link(t, "nw-roam", "Settings").on_click(
                        cx.listener(move |_, _: &ClickEvent, _, cx| crate::settings::open_machine(m.clone(), cx)),
                    ))
                    .into_any_element(),
            );
        }
    }

    /// The browser in the picker: a place's folders one level at a time. The folder on screen is the one picked.
    fn browser(&self, t: &Theme, nav: &Entity<Nav>, cx: &Context<Self>) -> AnyElement {
        let n = nav.read(cx);
        let hover = t.hover;
        let place = n.places().and_then(|p| p.place_of(&n.folder)).cloned();
        let crumbs = places::crumbs(&n.folder, place.as_ref(), &n.claude_name());
        let last = crumbs.len().saturating_sub(1);
        let mut bar = div().flex().flex_wrap().items_center().gap(px(1.)).px(px(8.)).pb(px(4.));
        for (i, c) in crumbs.into_iter().enumerate() {
            if i > 0 {
                bar = bar.child(ui::icon("chev", 9., t.faint));
            }
            let to = c.folder.clone();
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("nw-cr-{i}")))
                    .when(i != last, |d| {
                        ui::focusable_flat(d, t).role(gpui::Role::Button).aria_label(format!("Go to {}", c.label))
                    })
                    .px(px(5.))
                    .h(crate::ui::font(22.))
                    .flex()
                    .items_center()
                    .rounded(px(ui::R_ITEM))
                    .text_size(ui::font(12.))
                    .text_color(if i == last { t.ink } else { t.dim })
                    .when(i == last, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .when(i != last, |d| {
                        d.cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.browse(Some(to.clone()), cx)))
                    })
                    .child(c.label),
            );
        }
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(1.))
            .child(
                div().px(px(4.)).pb(px(6.)).child(
                    Self::link(t, "nw-br-back", "Back to the Claude folder")
                        .text_size(ui::font(12.))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.stop_browsing(cx))),
                ),
            )
            .child(bar);
        let note = |text: String| {
            ui::wrap(text)
                .px(px(10.))
                .py(px(8.))
                .text_size(ui::font(12.5))
                .line_height(relative(1.45))
                .text_color(t.faint)
        };
        if let Some(c) = n.closed() {
            let opened = n.privacy_opened.as_deref() == Some(n.folder.as_str());
            let w = crate::files::closed_words(&c, &n.name(), &n.machine_label(cx), opened);
            let m = self.machine.clone();
            let btn = w.button.map(|b| {
                let btn = ui::line_btn(t, "nw-br-fix", 28.).px(px(10.)).text_size(ui::font(12.)).child(b);
                match c {
                    Closed::Privacy { .. } if !opened => btn.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(nav) = &this.nav {
                            nav.update(cx, |n, cx| n.open_privacy(cx))
                        }
                    })),
                    Closed::Missing => btn.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.stop_browsing(cx))),
                    Closed::RoamOff => btn.on_click(
                        cx.listener(move |_, _: &ClickEvent, _, cx| crate::settings::open_machine(m.clone(), cx)),
                    ),
                    _ => btn.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(nav) = &this.nav {
                            nav.update(cx, |n, cx| n.reload(cx))
                        }
                    })),
                }
            });
            return col
                .child(
                    div()
                        .mx(px(4.))
                        .mt(px(4.))
                        .p(px(12.))
                        .rounded(px(ui::R_CARD))
                        .bg(if w.warm { t.cold.alpha(if t.dark { 0.12 } else { 0.08 }) } else { t.panel2 })
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(sb_core::chat_states::GAP))
                                .child(div().pt(px(1.)).child(ui::icon(
                                    w.icon,
                                    13.,
                                    if w.warm { t.cold } else { t.dim },
                                )))
                                .child(
                                    ui::wrap(w.title)
                                        .flex_1()
                                        .text_size(ui::font(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .line_height(relative(1.35))
                                        .text_color(t.ink),
                                ),
                        )
                        .child(
                            ui::wrap(w.body)
                                .pl(px(21.))
                                .text_size(ui::font(12.))
                                .line_height(relative(1.45))
                                .text_color(t.dim),
                        )
                        .children(btn.map(|b| div().pl(px(21.)).pt(px(2.)).child(b))),
                )
                .into_any_element();
        }
        let Some(l) = n.shown_listing() else {
            return col
                .child(ui::loading(t, "nw-br-load", "Reading the folder").px(px(10.)).py(px(8.)))
                .into_any_element();
        };
        if l.dirs.is_empty() {
            col = col.child(note("No subfolders. You can start the chat in this folder.".into()));
        }
        for d in &l.dirs {
            let to = d.folder.clone();
            col = col.child(
                ui::focusable_flat(div().id(SharedString::from(format!("nw-br-{}", d.folder))), t)
                    .role(gpui::Role::Button)
                    .aria_label(format!("Open {}", d.name))
                    .h(crate::ui::font(30.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(ui::R_CTRL))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .text_size(ui::font(13.))
                    .text_color(t.ink2)
                    .child(ui::icon("folder", 14., t.accent))
                    .child(ui::line(d.name.clone()).flex_1())
                    .child(ui::icon("chev", 11., t.faint))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.browse(Some(to.clone()), cx))),
            );
        }
        if l.more {
            col = col.child(note("Showing the first 400 folders.".into()));
        }
        col.into_any_element()
    }

    /// Under the picker: whether Claude may work in the picked folder yet (outside the Claude folder only).
    fn check_line(&self, t: &Theme) -> Option<AnyElement> {
        let c = self.check.as_ref().filter(|c| c.folder == self.folder && c.needs_yes())?;
        let (ic, color, text) = if c.declined() {
            ("warn", t.cold, "You said no to Claude here before. Start asks again.")
        } else {
            ("info", t.dim, "Claude Code will ask for access before starting a chat here.")
        };
        Some(
            div()
                .flex_none()
                .px(px(12.))
                .py(px(7.))
                .flex()
                .items_start()
                .gap(px(sb_core::chat_states::GAP))
                .border_t_1()
                .border_color(t.rule)
                .child(div().pt(px(1.)).child(ui::icon(ic, 12., color)))
                .child(ui::wrap(text).flex_1().text_size(ui::font(11.5)).line_height(relative(1.4)).text_color(t.dim))
                .into_any_element(),
        )
    }

    /// The trust question, over the whole sheet.
    fn trust_overlay(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let (shown, declined, own, _) = self.trust_ask.clone()?;
        let w = if let Some(agent) = self.acp(cx) {
            crate::trust::acp(agent, &shown, &self.label(cx), own.as_deref())
        } else {
            crate::trust::words(&shown, declined, &self.label(cx), "start the chat")
        };
        let me = cx.entity().downgrade();
        let me2 = me.clone();
        Some(
            div()
                .absolute()
                .inset_0()
                .rounded(px(ui::R_SHEET))
                .bg(t.scrim)
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .child(crate::trust::card(
                    t,
                    "nw-trust",
                    &shown,
                    w,
                    &self.trust_buttons,
                    move |_, _, cx| {
                        let _ = me.update(cx, |s, cx| s.answer_trust(true, cx));
                    },
                    move |_, _, cx| {
                        let _ = me2.update(cx, |s, cx| s.answer_trust(false, cx));
                    },
                ))
                .into_any_element(),
        )
    }

    fn picker(&self, t: &Theme, cx: &Context<Self>) -> impl IntoElement {
        let label = self.label(cx);
        if let (true, false, Some(nav)) = (self.browsing, self.adding, &self.nav) {
            return div()
                .id("fpick")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .px(px(6.))
                .pt(px(8.))
                .pb(px(8.))
                .child(self.browser(t, nav, cx));
        }
        let hover = t.hover;
        let on = self.folder.is_empty() && !self.adding;
        let group =
            |text: &str| div().mt(px(12.)).mb(px(4.)).ml(px(26.)).child(ui::lbl(text, t.faint)).into_any_element();
        let mut rows: Vec<AnyElement> = vec![
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .child(
                    div()
                        .flex_none()
                        .w(px(24.))
                        .h(crate::ui::font(30.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(ui::icon("home", 15., t.faint)),
                )
                .child(
                    ui::focusable_flat(div().id("fr-home"), t)
                        .role(gpui::Role::RadioButton)
                        .aria_label("Home folder")
                        .aria_selected(on)
                        .flex_1()
                        .min_w_0()
                        .min_h(crate::ui::font(30.))
                        .py(px(5.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .rounded(px(ui::R_CTRL))
                        .cursor_pointer()
                        .text_size(ui::font(13.))
                        .text_color(if on { t.ink } else { t.ink2 })
                        .when(on, |d| d.bg(t.sel))
                        .when(!on, |d| d.hover(move |s| s.bg(hover)))
                        // The name never truncates; the path beside it gives way first.
                        .justify_between()
                        .child(ui::wrap(format!("{label} Claude folder")).flex_shrink(1.).line_height(relative(1.3)))
                        .when_some(self.root.clone(), |d, r| {
                            d.child(
                                div()
                                    .flex_shrink(1.)
                                    .min_w_0()
                                    .max_w(px(120.))
                                    .font_family(NUM)
                                    .text_size(ui::font(11.))
                                    .text_color(t.faint)
                                    .child(ui::line(r)),
                            )
                        })
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            if this.adding {
                                return;
                            }
                            this.pick_folder(String::new(), cx);
                        })),
                )
                .into_any_element(),
        ];
        let recent: Vec<&ApiFolder> = self.recent.iter().filter(|f| !f.folder.is_empty()).take(3).collect();
        if !recent.is_empty() {
            rows.push(group("Recent"));
            for f in recent {
                let mut f = f.clone();
                f.name = Some(f.folder.clone());
                f.kids = None;
                rows.push(self.folder_row(t, &f, 0, false, cx));
            }
        }
        if !self.adding {
            self.places_rows(t, &label, &mut rows, cx);
        }
        rows.push(group(if self.nav.is_some() && !self.adding { "In the Claude folder" } else { "All folders" }));
        self.tree_rows(t, "", 0, &mut rows, cx);
        div()
            .id("fpick")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px(px(6.))
            .pt(px(4.))
            .pb(px(8.))
            .children(rows)
    }
}

fn options_fade(offset: f32, max: f32, height: f32) -> f32 {
    let remaining = max + offset;
    if remaining > 1. { remaining.min(height) } else { 0. }
}

#[test]
fn new_chat_scroll_cue_clears_at_the_last_option() {
    assert_eq!(options_fade(0., 180., 32.), 32.);
    assert_eq!(options_fade(-172., 180., 48.), 8.);
    assert_eq!(options_fade(-180., 180., 32.), 0.);
    assert_eq!(options_fade(0., 0., 32.), 0.);
}

fn folder_column(width: f32, scale: f32) -> f32 {
    // Reserve space for the five provider buttons before growing the folder list.
    (width * 0.96 - 560.).clamp(220. + 120. * (scale - 1.), 300.)
}

#[test]
fn new_chat_gives_the_message_room_at_board_width() {
    assert!(820. * 0.96 - 68. - folder_column(820., 1.) >= 490.);
    assert_eq!(folder_column(1280., 1.), 300.);
    assert_eq!(folder_column(720., 1.), 220.);
    for scale in [1.25, 1.5] {
        let folder = folder_column(820., scale);
        assert!(folder >= 200. * scale - 20.);
        assert!(820. * 0.96 - 68. - folder >= 430.);
    }
}

impl Render for NewSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let h = f32::from(window.viewport_size().height);
        let sheet_max = (h - ui::header() - 24.).max(360.);
        if self.home != self.app.read(cx).chat_home() {
            return div().child("This draft belongs to another home.").into_any_element();
        }
        self.sync_attachments(window, cx);
        // Message edits save in the input callback. A redraw only needs to check the options.
        if self.draft_path.is_some()
            && !self.sending
            && (self.machine != self.draft_saved.machine
                || (!self.draft_saved.msg.is_empty() && self.draft_saved.choice.as_ref() != Some(&self.draft_choice()))
                || self.current_setup(None) != self.draft_saved.setup
                || if self.is_auto() {
                    self.newf.read(cx).value() != self.draft_saved.folder
                } else {
                    self.folder != self.draft_saved.folder
                })
        {
            self.keep_draft(cx);
        }
        self.agy_models_load(cx);
        // The message box grows until the rest of the sheet would no longer fit beside it, then scrolls.
        if !self.quick {
            self.fit_message((((sheet_max - 560.) / MSG_LINE) as usize).clamp(MSG_MIN_ROWS, 14), cx);
        }
        if let Some(v) = self.pending_other.take() {
            self.other.update(cx, |n, cx| n.set_value(v, window, cx));
        }
        self.fill_more(window, cx);
        // A model the account shown can't take (a folder tied to a Silk account, a setup, a pick undone) is dropped
        self.fit_model(cx);
        // Codex got its first account while the sheet was open
        if self.codex_bare {
            self.codex_fits(cx);
        }
        // Silk Compute has no UltraCode: a folder tied to a Silk account drops it
        let metered = self.metered_account(cx).is_some();
        // UltraCode runs on one model: gone from what the machines offer (or on Silk Compute), it is not offered
        let no_ultra =
            metered || (self.catalog(cx).is_some() && sb_core::actions::ultra_model(self.catalog(cx)).is_none());
        if no_ultra && self.mode == "ultracode" {
            self.mode = "normal";
        }
        if self.quick {
            return self.quick_box(window, cx);
        }
        if !self.trust_open() && self.trust_buttons.iter().any(|b| b.is_focused(window)) {
            self.focus_message(window, cx);
        }
        let other_focused = self.other.focus_handle(cx).is_focused(window);
        let preset_focused = self.preset.focus_handle(cx).is_focused(window);
        let snap = &self.app.read(cx).snap;
        let setup_only = snap.machines.len() == 1 && self.is_auto();
        let show_computers = snap.machines.len() != 1 || self.machine != snap.machines[0].name;
        let well = if t.dark { t.bg2 } else { t.bg };
        let locked = self.locked();

        // Machine: Auto first for every agent, while some online computer shares what it can do and has the agent ready.
        // Many machines or long names wrap onto more rows instead of running under the folder column.
        let mut machines = ui::seg_box(&t).flex_shrink(1.).max_w_full().flex_wrap();
        let extra = self.extra.is_some();
        let auto_ready = !extra && self.auto_ready(cx);
        let agy = self.agy_on(cx);
        let codex = self.on_codex(cx);
        if (auto_ready || self.is_auto()) && !self.codex_bare {
            let on = self.is_auto();
            let b = ui::seg_btn(&t, "nm-auto", on, !auto_ready)
                .aria_label("Choose automatically")
                .child(ui::icon("auto", 13., if on { t.accent } else { t.dim }))
                .child("Auto");
            machines = machines.child(if auto_ready {
                b.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pick_auto(cx))).into_any_element()
            } else {
                b.into_any_element()
            });
        }
        let agent = self.selected_agent(cx);
        let mut help = Vec::new();
        let (search, indices) = self.fleet_picker(&t, false, cx);
        #[cfg(test)]
        self.painted_machines.clear();
        for index in indices {
            let m = &snap.machines[index];
            let off = m.is_offline() && !codex && self.timing == "now";
            let name = m.name.clone();
            let advice = if extra { None } else { sb_core::setup::start_advice(m, agent) };
            let lacks = advice.as_ref().map(|(why, _)| why.clone());
            let allowed = self.extra.as_ref().map_or_else(|| sb_core::setup::allows_start(m, agent), |x| x.ready(m));
            let off = off || !allowed || !can_pick_agent(m.is_offline(), lacks.is_some());
            if let Some((why, fix)) = advice {
                // The selected agent already has a detailed card with its own controls.
                let detailed = allowed
                    && m.name == self.machine
                    && !m.is_offline()
                    && (codex && fix != Some("Update help") || agy && m.acp(agent).is_some());
                if !detailed {
                    let machine = name.clone();
                    let text = format!("{} · {why}", m.label);
                    help.push(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(sb_core::chat_states::GAP))
                            .child(ui::wrap(text).flex_1().min_w_0().text_size(ui::font(12.5)).text_color(t.dim))
                            .children(fix.map(|word| {
                                ui::line_btn(&t, SharedString::from(format!("nm-help-{name}")), 28.)
                                    .aria_label(format!("{word} for {} on {}", agent.name(), m.label))
                                    .child(word)
                                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                        let id = machine.clone();
                                        cx.defer(move |cx| {
                                            if matches!(word, "Settings" | "Update help") {
                                                crate::settings::open_machine(id, cx);
                                            } else {
                                                crate::agents_win::open(Some(agent), Some(id), cx);
                                            }
                                        });
                                    }))
                            })),
                    );
                }
            }
            let option = if setup_only { "Manual".to_string() } else { m.label.clone() };
            let b = ui::seg_btn(&t, SharedString::from(format!("nm-{}", m.name)), m.name == self.machine, off)
                .control_name(format!("{} · {}", option, lacks.as_deref().unwrap_or(agent.name())))
                .when_some(lacks, |b, why| b.opacity(0.6).tooltip(ui::tip_text(why)))
                .min_w_0()
                .h_auto()
                .min_h(crate::ui::font(26.))
                .py(px(3.))
                .when(!setup_only, |b| b.child(ui::machine_icon(&m.name, 15., t.machine(m.lamp()))))
                .child(ui::wrap(option).max_w(px(200.)).line_height(relative(1.25)));
            #[cfg(test)]
            self.painted_machines.push(index);
            machines = machines.child(if off {
                b.into_any_element()
            } else {
                b.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.set_machine(name.clone(), cx);
                    this.codex_fits(cx);
                }))
                .into_any_element()
            });
        }
        // Mode
        let mut modes = ui::seg_box(&t);
        for (v, label, _) in MODES.into_iter().filter(|m| !(no_ultra && m.0 == "ultracode")) {
            let on = self.mode == v;
            modes = modes.child(
                ui::seg_btn(&t, SharedString::from(format!("mode-{v}")), on, false)
                    .when(on && v == "ultracode", |d| d.text_color(t.cold))
                    .child(label)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_mode(v, cx))),
            );
        }
        let mode_hint = MODES.iter().find(|m| m.0 == self.mode).map(|m| m.2).unwrap_or("");
        // Model: a menu, from what the machines' Claude Code offers today (GET /api/models)
        let mut menu = sb_core::actions::model_menu(self.catalog(cx));
        if let Some(list) = self.catalog(cx) {
            for m in &mut menu {
                if let Some(row) = list.models.iter().chain(&list.more).find(|r| r.id == m.id) {
                    m.efforts =
                        row.efforts.iter().filter(|e| !matches!(e.as_str(), "max" | "ultracode")).cloned().collect();
                }
            }
        } else {
            menu.retain(|m| m.id.is_empty());
        }
        let models = ui::model_pick(
            &t,
            cx,
            "nw-model",
            self.drop.is_open("nw-model"),
            self.drop.more,
            &self.drop.scroll,
            &menu,
            &self.model,
            locked.then_some(ULTRA_MODEL),
            |v| &mut v.drop,
            |v, k, _| v.model = k,
        );
        let warn = if locked { ultra_warn(&snap.plan, AppState::now()) } else { None };
        let ultra = locked.then(|| {
            div()
                .mt(px(-4.))
                .px(px(11.))
                .py(px(9.))
                .rounded(px(ui::R_CARD))
                .bg(t.cold.alpha(0.09))
                .flex()
                .flex_col()
                .gap(px(5.))
                .text_size(ui::font(12.))
                .line_height(relative(1.45))
                .text_color(t.ink2)
                .child(ULTRA_NOTE)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_color(t.cold)
                        .child(ui::icon("lock", 13., t.cold))
                        .child("The model is locked to Opus."),
                )
                .when_some(warn, |d, w| d.child(div().text_color(t.cold).child(w)))
        });

        let path = match self.target(cx) {
            _ if self.is_auto() => match self.target(cx) {
                Some((f, _)) if !f.is_empty() => f,
                _ => "Picked with the computer".to_string(),
            },
            Some((f, _)) if f.is_empty() => self.root_text(),
            Some((f, _)) if places::is_outside(&f) => places::shown(&f, "Claude folder"),
            Some((f, _)) => match &self.root {
                Some(r) => format!("{r}/{f}"),
                None => f,
            },
            None => self.root_text(),
        };
        let auto = self.is_auto();
        if self.newf_auto != auto {
            // A name typed for one kind of pick means something else for the other: start the field empty.
            self.newf_auto = auto;
            self.newf.update(cx, |n, cx| n.set_value("", window, cx));
        }
        let bad_name = matches!(self.new_name(cx), Some(Err(())));
        let place = if self.folder.is_empty() { self.root_text() } else { self.folder.clone() };
        let ph =
            if auto { "Folder (optional), like switchboard".to_string() } else { format!("New folder in {place}") };
        if self.newf_ph != ph {
            self.newf_ph = ph.clone();
            self.newf.update(cx, |n, cx| n.set_placeholder(ph, window, cx));
        }
        let name = self.name(cx);
        let (topic, tag) = names::split(&name);
        let where_text = self.where_text(cx);
        let offline = self.timing == "now" && self.offline(cx);
        let can = self.can_start(cx);
        let msg_focused = self.msg.focus_handle(cx).is_focused(window);
        let newf_focused = self.newf.focus_handle(cx).is_focused(window);

        let left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(if h <= 740. { 9. } else { 14. }))
            .children(self.agent_row(&t, cx).map(|row| Self::field(&t, "Agent", row)))
            .when(show_computers, |d| {
                d.child(
                    Self::field(
                        &t,
                        if setup_only { "Setup" } else { "Computer" },
                        div().w_full().flex().flex_col().gap(px(6.)).children(search).child(machines),
                    )
                    .when(auto && !setup_only, |d| d.child(self.preview_line(&t, cx)))
                    .when(!auto && self.prev.is_some(), |d| {
                        d.child(
                            ui::link(&t, "auto-project-rule", "Choose a computer for this project in Settings")
                                .on_click(|_: &ClickEvent, _, cx| {
                                    crate::settings::open_at(crate::settings::Section::Projects, cx)
                                }),
                        )
                    }),
                )
            })
            .children(help)
            .children(self.extra_fields(&t, cx))
            .children(self.agy_box(&t, cx).filter(|_| agy))
            .children(self.agy_model_field(&t, cx).filter(|_| agy && self.offers("model", cx)))
            .children(self.codex_box(&t, cx).filter(|_| !extra))
            .when(!extra && !codex && !agy && self.offers("mode", cx), |d| {
                d.child(Self::field(&t, "Mode", modes).when(!locked, |d| {
                    d.child(
                        div().text_size(ui::font(12.)).line_height(relative(1.35)).text_color(t.faint).child(mode_hint),
                    )
                }))
                .children(ultra)
            })
            .when(!extra && !agy && !self.codex_bare && (self.offers("model", cx) || self.offers("account", cx)), |d| {
                d.child(match self.switcher(&t, &menu, cx) {
                    Some(sw) => Self::field(
                        &t,
                        if !self.offers("model", cx) {
                            "Account"
                        } else if self.offers("effort", cx) {
                            "Model and effort"
                        } else {
                            "Model"
                        },
                        sw,
                    ),
                    None => Self::field(&t, "Model", models),
                })
            })
            .child(self.message_box(&t, msg_focused, cx))
            .children(self.attachment_buttons(&t, cx))
            .children(self.file_targets(&t, cx))
            .when(self.upload_batches > 0, |d| d.child("Uploading…"))
            .children(self.file_error.clone().map(|e| {
                ui::wrap(format!("{e} Drop files here to attach them."))
                    .id("retry-attachments")
                    .text_color(t.bad)
                    .on_drop(cx.listener(|s, paths: &gpui::ExternalPaths, window, cx| {
                        s.attach_quick(paths.paths().to_vec(), None, window, cx);
                    }))
            }));

        // The folder column is as tall as the left one (it is drawn over its own empty box, so its list never sets
        // the height), and never shorter than a few folders.
        let selected = if auto || agy { None } else { self.shown_account(&self.all_accounts(cx), cx) };
        let right = div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .gap(px(7.))
            .child(ui::lbl("Folder", t.label))
            .children(
                self.prep_warning(cx, selected.as_ref())
                    .map(|line| ui::wrap(line).text_size(ui::font(12.)).text_color(t.bad)),
            )
            .child(if !auto && !self.adding && self.can_browse(cx) {
                self.folder_card(&t, well, path, cx).into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .rounded(px(ui::R_CARD))
                    .border_1()
                    .border_color(t.line)
                    .bg(well)
                    .overflow_hidden()
                    .child(if self.adding && !auto {
                        div()
                            .flex_none()
                            .h(crate::ui::font(34.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .gap(px(sb_core::chat_states::GAP))
                            .border_b_1()
                            .border_color(t.rule)
                            .bg(t.accent.alpha(if t.dark { 0.14 } else { 0.07 }))
                            .text_size(ui::font(12.))
                            .text_color(t.ink)
                            .child(ui::icon("plus", 13., t.accent))
                            .child(ui::line("Folders Claude may also use").flex_1())
                            .child(Self::link(&t, "nw-dirs-done", "Done").on_click(cx.listener(
                                |this, _: &ClickEvent, _, cx| {
                                    this.adding = false;
                                    cx.notify();
                                },
                            )))
                    } else {
                        div()
                            .flex_none()
                            .h(crate::ui::font(34.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .gap(px(sb_core::chat_states::GAP))
                            .border_b_1()
                            .border_color(t.rule)
                            .font_family(NUM)
                            .text_size(ui::font(11.5))
                            .text_color(t.ink2)
                            .child(if auto { ui::icon("auto", 14., t.accent) } else { ui::icon("folder", 14., t.dim) })
                            .child(ui::line(path.clone()).flex_1().id("nw-path").tooltip(ui::tip_text(path)))
                    })
                    .child(if auto {
                        self.auto_note(&t).into_any_element()
                    } else {
                        self.picker(&t, cx).into_any_element()
                    })
                    .when(!auto && !agy, |d| d.children(self.check_line(&t)))
                    .into_any_element()
            })
            .child(
                div()
                    .flex_none()
                    .h(crate::ui::font(30.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(sb_core::chat_states::GAP))
                    .rounded(px(ui::R_CTRL))
                    .border_1()
                    .border_color(if bad_name {
                        t.bad
                    } else if newf_focused {
                        t.accent
                    } else {
                        t.line
                    })
                    .bg(well)
                    .text_size(ui::font(12.5))
                    .text_color(t.ink)
                    .child(ui::icon(if auto { "folder" } else { "plus" }, 13., t.faint))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .items_center()
                            .child(gpui_base::Input::new(&self.newf)),
                    ),
            )
            .when(bad_name, |d| {
                d.child(
                    div()
                        .text_size(ui::font(11.5))
                        .text_color(t.bad)
                        .child("Use letters, numbers, spaces, dots, dashes or underscores."),
                )
            });
        let right_w = folder_column(
            f32::from(window.viewport_size().width),
            ui::text_scale(self.app.read(cx).settings.ui_text_scale),
        );
        let right = div().relative().w(px(right_w)).flex_none().min_h(px(300.)).child(right);

        let reset = if !self.quick && matches!(self.timing, "five" | "week") { self.reset_choice(cx) } else { None };
        self.shown_reset = reset.as_ref().map(|(a, at)| (self.timing, a.id.clone(), *at));
        let shown = self.shown_reset.clone();
        let start = ui::primary_btn(&t, "nw-go", 32.)
            .track_focus(&self.ends[1])
            .control_name(if self.sending {
                "Sending"
            } else {
                match (self.timing == "now", can) {
                    (true, true) => "Start",
                    (true, false) => "Start, unavailable",
                    (false, true) => "Schedule chat",
                    (false, false) => "Schedule chat, unavailable",
                }
            })
            .px(px(12.))
            .child(ui::icon("send", 15., t.on_accent))
            .child(if self.sending {
                "Sending"
            } else if self.timing != "now" {
                "Schedule chat"
            } else {
                "Start"
            })
            .child(ui::kbd_in(&ui::mod_cap("↵"), t.on_accent.alpha(0.75), t.on_accent.alpha(0.35)))
            .when(!can, |d| d.opacity(0.5).cursor_default())
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                if shown != this.shown_reset {
                    this.error = Some("The account or reset time changed. Check both before scheduling.".into());
                    cx.notify();
                    return;
                }
                this.start(window, cx)
            }));

        let trust = self.trust_overlay(&t, cx);
        // Read the scroll position at paint time, after the message and options have been laid out.
        let body = self.body_scroll.clone();
        let panel = t.panel2;
        let edge = canvas(
            |_, _, _| {},
            move |mut bounds, _, window, _| {
                let height =
                    options_fade(body.offset().y.into(), body.max_offset().y.into(), bounds.size.height.into());
                if height > 0. {
                    bounds.origin.y += bounds.size.height - px(height);
                    bounds.size.height = px(height);
                    let fade = gpui::linear_gradient(
                        180.,
                        gpui::linear_color_stop(panel.opacity(0.), 0.),
                        gpui::linear_color_stop(panel, 0.75),
                    );
                    window.paint_quad(gpui::fill(bounds, fade));
                }
            },
        )
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .h(ui::font(32.));
        div()
            .id("new-sheet")
            .key_context("NewSheet")
            .role(gpui::Role::Dialog)
            .aria_label("New chat")
            .on_action(cx.listener(|s, _: &crate::view::Escape, window, cx| {
                if s.drop.any_open() && !s.trust_open() && !window.context_stack().iter().any(|c| c.contains("confirming")) {
                    s.drop.dismiss(window, cx);
                    cx.notify();
                } else {
                    cx.propagate();
                }
            }))
            .relative()
            .on_action(cx.listener(|s, _: &crate::view::FocusNext, window, cx| s.sheet_tab(false, window, cx)))
            .on_action(cx.listener(|s, _: &crate::view::FocusPrev, window, cx| s.sheet_tab(true, window, cx)))
            .max_h(px(sheet_max))
            .flex()
            .flex_col()
            .when(self.msg_drag.is_some(), |d| {
                d.cursor_ns_resize()
                    .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                        if e.pressed_button == Some(MouseButton::Left) {
                            this.drag_message(f32::from(e.position.y), cx);
                        } else {
                            this.msg_drag = None;
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseUpEvent, _, cx| {
                            this.msg_drag = None;
                            cx.notify();
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseUpEvent, _, cx| {
                            this.msg_drag = None;
                            cx.notify();
                        }),
                    )
            })
            .child(
                div()
                    .flex_none()
                    .pt(px(16.))
                    .pr(px(12.))
                    .pb(px(6.))
                    .pl(px(22.))
                    .flex()
                    .items_start()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(ui::font(15.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.ink)
                                    .child("New chat"),
                            )
                            .child(div().text_size(ui::font(12.)).text_color(t.faint).child(if agy {
                                "Runs in the background on that computer. You read and answer it here."
                            } else {
                                "Runs in the background on that computer, with a link to open it anywhere."
                            })),
                    )
                    .child(
                        ui::icon_btn(&t, "nw-close", "x", 26.)
                            .track_focus(&self.ends[0])
                            .control_name("Close New chat")
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SheetEvent::Close))),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_shrink(1.)
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("nw-body")
                            .flex_shrink(1.)
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.body_scroll)
                            .when(!agy, |d| d.child(div().px(px(22.)).child(self.setups(&t, preset_focused, cx))))
                            .child(
                                div().flex().gap(px(22.)).pt(px(10.)).px(px(22.)).pb(px(14.)).child(left).child(right),
                            )
                            .when(!self.quick, |d| d.children({
                                let id = if self.extra.is_some() { None } else if self.on_codex(cx) { self.codex_account(cx).map(|a| a.id) }
                                    else if agy { None } else { self.shown_account(&self.all_accounts(cx), cx).map(|a| a.id).or_else(|| Some("default".into())) };
                                let forecast = {
                                    let snap = &self.app.read(cx).snap;
                                    let ref_now = crate::usage::forecast_now(snap, crate::state::AppState::now());
                                    let provider = if self.on_codex(cx) { "codex" } else { "claude" };
                                    snap.forecasts
                                        .iter()
                                        .find(|f| id.as_deref().is_some_and(|a| f.applies(a, provider, true, ref_now)))
                                        .cloned()
                                };
                                forecast.map(|f| {
                                    let kind = if f.window == "five" { "five" } else { "week" };
                                    let line = crate::usage::forecast_line(&f);
                                    let period = crate::usage::forecast_period(&f);
                                    div().flex().flex_wrap().items_center().gap(px(6.)).px(px(22.)).py(px(6.))
                                        .child(ui::wrap(format!("{} · {line}", f.account)))
                                        .when(self.reset_for(kind, cx).is_some(), |d| d.child(ui::seg_btn(&t, "after-reset", self.timing == kind, self.sending).aria_label("After reset")
                                            .child("After reset").on_click(cx.listener(move |s, _, _, cx| {
                                                if !s.sending { s.timing = kind; cx.notify(); }
                                            }))))
                                        .child(ui::line_btn(&t, "forecast-period", 32.).aria_label("How is this estimated?").child("How is this estimated?")
                                            .on_click(cx.listener(move |s, _: &ClickEvent, _, cx| {
                                                s.app.update(cx, |app, cx| app.toast(period.clone(), None, false, cx));
                                            })))
                                })
                            }))
                            .when(!self.quick && matches!(self.timing, "five" | "week"), |d| {
                                let words = match reset.as_ref() {
                                    Some((account, at)) => format!("Earliest start {} · {} · {}\n{}",
                                        crate::usage::local_date(*at), self.label(cx), account.name,
                                        self.msg.read(cx).value().trim()),
                                    None => "Choose a computer and check the account’s reset time.".into(),
                                };
                                d.child(div().px(px(22.)).py(px(8.)).child(ui::wrap(words)))
                            })
                            .child(if agy || extra {
                                div().into_any_element()
                            } else if !codex {
                                self.options(&t, other_focused, window, cx).into_any_element()
                            } else {
                                self.codex_options(&t, window, cx)
                            }),
                    )
                    .child(edge)
                    .child(ui::scrollbar(&self.body_scroll)),
            )
            .when(!self.quick, |d| d.child(
                div().flex_none().flex().flex_wrap().items_center().gap(px(6.)).px(px(18.)).py(px(6.))
                    .border_t_1().border_color(t.rule)
                    .children([("now", "Now"), ("on", "When online"), ("at", "At a time"),
                        ("five", "5-hour reset"), ("week", "Weekly reset")].into_iter()
                        .filter(|(kind, _)| !matches!(*kind, "five" | "week") || self.reset_for(kind, cx).is_some())
                        .map(|(kind, title)| {
                        ui::seg_btn(&t, kind, self.timing == kind, self.sending).aria_label(title).child(title)
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if !s.sending { s.timing = kind; s.error = None; cx.notify(); }
                            }))
                    }))
                    .when(self.timing == "at", |d| d.child(div().w(px(180.)).child(gpui_base::Input::new(&self.at_time))))
                    .when(self.timing != "now" && self.is_auto(), |d| d.child("Choose a computer."))
            ))
            .when(!self.sending && self.app.read(cx).settings.pending_queue.is_some(), |d| d.child(
                div().flex().flex_wrap().items_center().gap(px(sb_core::chat_states::GAP)).px(px(18.))
                    .child("Check Scheduled work on the board. Sending again may start two chats.")
                    .child(ui::line_btn(&t, "queue-ack", 26.).aria_label("Allow another start. This could start two chats.").child("Allow another start")
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.app.update(cx, |st, cx| {
                                st.settings.pending_queue = None;
                                st.save_settings();
                                cx.notify();
                            });
                            cx.notify();
                        })))
            ))
            .child(
                div()
                    .flex_none()
                    .py(px(12.))
                    .pr(px(14.))
                    .pl(px(22.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.))
                    .border_t_1()
                    .border_color(t.rule)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(220.))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .min_w_0()
                                    .child(
                                        ui::line(topic)
                                            .text_size(ui::font(13.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(t.ink),
                                    )
                                    .when_some(tag, |d, tg| d.child(ui::tag(&t, &tg))),
                            )
                            .child(match &self.error {
                                // (nobody knows if it did)
                                Some(e) if e == sb_core::talk::MAYBE_STARTED || e == OFFLINE_START => {
                                    ui::wrap(e.clone()).text_size(ui::font(12.)).text_color(t.bad)
                                }
                                None if !self.sending
                                    && agy
                                    && self.agy_doubt(&self.msg.read(cx).value(), cx).is_some() =>
                                {
                                    ui::wrap(sb_core::talk::MAYBE_STARTED).text_size(ui::font(12.)).text_color(t.bad)
                                }
                                Some(e) if self.unsure => ui::wrap(format!(
                                    "Switchboard couldn't confirm that the chat started. {e} Check the board before trying again."
                                ))
                                .text_size(ui::font(12.))
                                .text_color(t.bad),
                                Some(e) => div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .min_w_0()
                                    .child(ui::icon("x", 13., t.bad))
                                    .child(
                                        ui::wrap(format!(
                                            "Couldn't start the chat. {e} Check the computer and agent, then try again."
                                        ))
                                        .text_size(ui::font(12.))
                                        .text_color(t.bad),
                                    ),
                                None => ui::wrap(where_text).text_size(ui::font(12.)).text_color(if bad_name || offline {
                                    t.bad
                                } else {
                                    t.dim
                                }),
                            }),
                    )
                    .child(self.term_toggle(&t, cx))
                    .child(
                        ui::line_btn(&t, "nw-cancel", 32.)
                            .px(px(12.))
                            .text_size(ui::font(13.))
                            .aria_label("Cancel")
                            .child("Cancel")
                            // Cancel keeps the draft for next time, as the X, Esc and a click outside do: "not
                            // now" should never cost a long first message.
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SheetEvent::Close))),
                    )
                    .child(self.first_button(&t, start.into_any_element(), cx)),
            )
            .children(trust)
            .children(self.chooser_overlay(&t))
            .into_any_element()
    }
}

const FLEET_PAGE: usize = 8;

fn fleet_page<'a>(
    rows: impl Iterator<Item = (&'a str, &'a str)>,
    query: &str,
    page: usize,
) -> (usize, usize, Vec<usize>) {
    let q = query.trim().to_lowercase();
    let contains = |text: &str| {
        if q.is_ascii() && text.is_ascii() {
            text.as_bytes().windows(q.len()).any(|part| part.eq_ignore_ascii_case(q.as_bytes()))
        } else {
            text.to_lowercase().contains(&q)
        }
    };
    let mut matches = Vec::with_capacity(FLEET_PAGE);
    let mut total = 0;
    for (index, (id, label)) in rows.enumerate() {
        if !q.is_empty() && !contains(label) && !contains(id) {
            continue;
        }
        // Until the requested page exists, keep the last page for clamping.
        if total / FLEET_PAGE <= page {
            if total % FLEET_PAGE == 0 {
                matches.clear();
            }
            matches.push(index);
        }
        total += 1;
    }
    (page.min(total.saturating_sub(1) / FLEET_PAGE), total, matches)
}

/// An offline computer is still a choice for a scheduled chat.
const OFFLINE_START: &str =
    "Your home computer is off or unreachable. Your message is kept here. Try again when it reconnects.";

fn offline_start(offline: bool, unsure: bool) -> Option<&'static str> {
    (offline && !unsure).then_some(OFFLINE_START)
}

fn can_pick_agent(offline: bool, unavailable: bool) -> bool {
    offline || !unavailable
}

fn offline_words(auto: bool, label: &str) -> String {
    if auto {
        "No computer is available for Auto. Connect an eligible computer or choose one yourself.".into()
    } else {
        format!("{label} is offline")
    }
}

/// What Auto says when its pick came from its rules, because Let Claude pick for Auto is off.
pub fn rules_note() -> &'static str {
    "Picked by rules. Turn on Let Claude pick for Auto in Settings to have Claude choose."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_code_keeps_its_first_indent_and_last_newline() {
        let code = "    if ready:\r\n\tprint(\"two  spaces\")\r\n\r\n";
        assert_eq!(first_message(code.into()), code);
        assert!(first_message(" \t\r\n".into()).is_empty());
    }

    #[test]
    fn fleet_search_bounds_rendering_and_preserves_source_indices() {
        let ids: Vec<_> = (0..10_000).map(|i| format!("id-{i}")).collect();
        let rows = || ids.iter().enumerate().map(|(i, id)| (id.as_str(), if i == 9999 { "Work" } else { "Personal" }));
        assert_eq!(fleet_page(rows(), "", 0), (0, 10_000, (0..8).collect()));
        assert_eq!(fleet_page(rows(), " WORK ", 42), (0, 1, vec![9999]));
        assert_eq!(fleet_page(rows(), "ID-9999", 0).2, vec![9999]);
        assert_eq!(fleet_page(rows(), "missing", 2), (0, 0, vec![]));
        assert_eq!(fleet_page(rows(), "", usize::MAX).2, (9992..10000).collect::<Vec<_>>());
    }

    #[test]
    fn fleet_search_clamps_to_partial_pages_and_folds_unicode() {
        let rows = || (0..19).map(|_| ("id", "Étage"));
        assert_eq!(fleet_page(rows(), "éT", 1), (1, 19, (8..16).collect()));
        assert_eq!(fleet_page(rows(), "", usize::MAX), (2, 19, vec![16, 17, 18]));
    }

    #[test]
    #[ignore = "offline input timing, run with --ignored --nocapture in release mode"]
    fn fleet_input_timing() {
        let ids: Vec<_> = (0..10_000).map(|i| format!("computer-{i}")).collect();
        for query in ["", "c", "co", "computer-9", "computer-9999", "absent"] {
            let mut times = Vec::new();
            for _ in 0..21 {
                let start = std::time::Instant::now();
                let rows = ids.iter().map(|id| (id.as_str(), "Personal"));
                std::hint::black_box(fleet_page(rows, query, 0));
                times.push(start.elapsed());
            }
            times.sort();
            println!("query={query:?} rows=10000 median={:?} p95={:?}", times[10], times[19]);
        }
    }

    #[test]
    fn scheduling_checks_the_displayed_reset() {
        let shown = Some(("five", "a".to_string(), 1060.));
        assert!(reset_matches(&shown, "five", "a", 1060.));
        assert!(!reset_matches(&shown, "five", "b", 1060.));
        assert!(!reset_matches(&shown, "five", "a", 1061.));
        assert!(!reset_matches(&shown, "week", "a", 1060.));
    }

    #[test]
    fn offline_start_keeps_the_message_without_claiming_a_send() {
        assert!(offline_start(true, false).unwrap().contains("message is kept"));
        assert_eq!(offline_start(false, false), None);
        assert_eq!(offline_start(true, true), None);
    }

    #[test]
    fn a_start_that_cannot_happen_says_why() {
        assert!(!can_pick_agent(false, true));
        assert!(can_pick_agent(false, false));
        assert!(can_pick_agent(true, true), "an offline computer can still be scheduled");
        assert_eq!(offline_words(false, "Studio"), "Studio is offline");
        assert_eq!(
            offline_words(true, "Auto"),
            "No computer is available for Auto. Connect an eligible computer or choose one yourself."
        );
    }

    #[test]
    fn a_long_legacy_draft_survives_and_a_broken_one_does_not_block_opening() {
        let dir = crate::testdir::path("old-long-draft");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("new-draft.json");
        let text = "a".repeat(1_000_000);
        std::fs::write(&path, serde_json::json!({"msg": &text}).to_string()).unwrap();
        let old = Draft::load(&path, AppState::now()).unwrap();
        assert!(old.uploads.is_empty());
        assert_eq!(old.msg, text);
        std::fs::write(&path, "{").unwrap();
        assert!(Draft::load(&path, AppState::now()).is_none());
    }

    #[test]
    fn a_sent_draft_goes_even_when_its_time_was_rounded() {
        let path = crate::testdir::path("rounded-draft").join("draft.json");
        let draft = Draft { msg: "Sent".into(), saved: 1798392259.0624497, ..Default::default() };
        Draft { saved: draft.saved - 2e-7, ..draft.clone() }.save(&path);
        assert!(Draft::load(&path, draft.saved).is_some());
        let now = Draft { saved: AppState::now(), ..draft };
        Draft { saved: now.saved - 2e-7, ..now.clone() }.save(&path);
        now.clear_if_current(&path);
        assert!(Draft::load(&path, AppState::now()).is_none());
    }

    #[test]
    fn a_late_start_cannot_clear_a_newer_draft() {
        let dir = crate::testdir::path("late-start");
        let path = dir.join("draft.json");
        let mut draft = Draft { msg: "First".into(), saved: AppState::now(), ..Default::default() };
        draft.save(&path);
        let old = draft.clone();
        draft.msg = "Next".into();
        draft.save(&path);
        old.clear_if_current(&path);
        // (the time may come back from the file a hair different)
        assert_eq!(Draft::load(&path, AppState::now()).map(|d| d.msg), Some(draft.msg.clone()));
        draft.clear_if_current(&path);
        assert!(Draft::load(&path, AppState::now()).is_none());
    }

    #[test]
    fn a_draft_comes_back_until_it_starts_or_is_cleared() {
        let dir = crate::testdir::path("sb-draft");
        let p = dir.join("new-draft.json");
        let d = Draft {
            msg: "Fix the build 🚀 日本語".into(),
            machine: "studio".into(),
            saved: 1000.,
            ..Default::default()
        };
        d.save(&p);
        assert_eq!(Draft::load(&p, 1000. + 3600.).as_ref(), Some(&d));
        assert_eq!(Draft::load(&p, 1000. + 30. * 86400.).as_ref(), Some(&d));
        let on_disk = || crate::save::wait(Duration::from_secs(20));
        on_disk();
        assert!(p.exists());
        // nothing typed: nothing kept
        Draft { msg: "  ".into(), ..d.clone() }.save(&p);
        assert_eq!(Draft::load(&p, 1000.), None);
        on_disk();
        assert!(!p.exists());
        // Cancel: what was typed is not offered again
        d.save(&p);
        Draft::default().save(&p);
        on_disk();
        assert!(!p.exists());
        assert_eq!(thousands(52340), "52,340");
        assert_eq!(thousands(999), "999");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

pub(crate) fn queue_rule(kind: &str, time: &str) -> Option<serde_json::Value> {
    use serde_json::json;
    match kind {
        "on" => Some(json!({"kind":"on"})),
        "five" | "week" => Some(json!({"kind":"reset","window":kind})),
        "at" => {
            let at = chrono::NaiveDateTime::parse_from_str(time, "%Y-%m-%d %H:%M")
                .ok()?
                .and_local_timezone(chrono::Local)
                .single()?;
            let now = chrono::Local::now();
            (at > now && at.timestamp() - now.timestamp() <= 365 * 86400)
                .then(|| json!({"kind":"at","at":at.timestamp()}))
        }
        _ => None,
    }
}

#[test]
fn queue_rules_never_default_to_now() {
    assert!(queue_rule("at", "2001-01-01 12:00").is_none());
    assert!(queue_rule("at", "12:00").is_none());
    assert!(queue_rule("now", "").is_none());
    assert_eq!(queue_rule("week", "").unwrap()["window"], "week");
    assert_eq!(queue_rule("five", "").unwrap()["kind"], "reset");
    assert_eq!(queue_rule("on", "").unwrap()["kind"], "on");
}

#[cfg(test)]
mod preview_tests {
    use super::*;

    #[gpui::test]
    fn new_chat_wraps_between_close_and_the_actual_start_action(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        cx.update(crate::view::bind_keys);
        let w = cx.add_window(|window, cx| NewSheet::new(app, None, window, cx));
        cx.run_until_parked();
        w.update(cx, |s, window, cx| window.focus(&s.ends[0], cx)).unwrap();
        w.update(cx, |s, window, cx| {
            s.drop.toggle_from("nw-model", window, cx);
            window.focus(&s.ends[1], cx);
        })
        .unwrap();
        cx.simulate_keystrokes(w.into(), "escape");
        w.update(cx, |s, window, _| {
            assert!(!s.drop.any_open());
            assert!(s.ends[0].is_focused(window));
        })
        .unwrap();
        cx.simulate_keystrokes(w.into(), "shift-tab");
        let name = ui::probe_name(|| cx.simulate_keystrokes(w.into(), "f12"));
        assert!(matches!(name.as_str(), "Start" | "Start, unavailable"), "{name}");
        cx.simulate_keystrokes(w.into(), "tab");
        assert_eq!(ui::probe_name(|| cx.simulate_keystrokes(w.into(), "f12")), "Close New chat");
    }

    #[gpui::test]
    fn folder_cancel_returns_to_new_chat_without_choosing(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        cx.update(crate::view::bind_keys);
        let (sheet, cx) = cx.add_window_view(|window, cx| NewSheet::new(app, None, window, cx));
        cx.run_until_parked();
        sheet.update_in(cx, |s, window, cx| {
            s.machine = "work".into();
            window.focus(&s.ends[0], cx);
            s.open_chooser(false, window, cx);
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("shift-tab shift-tab");
        assert_eq!(ui::probe_name(|| cx.simulate_keystrokes("f12")), "Cancel");
        let key = gpui::Keystroke::parse("enter").unwrap();
        cx.simulate_event(gpui::KeyDownEvent { keystroke: key.clone(), is_held: false, prefer_character_input: false });
        cx.simulate_event(gpui::KeyUpEvent { keystroke: key });
        cx.run_until_parked();
        sheet.update_in(cx, |s, window, _| {
            assert!(s.chooser.is_none());
            assert!(s.ends[0].is_focused(window));
        });
    }

    #[gpui::test]
    fn trust_answer_stays_with_the_original_destination(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::new(app, None, window, cx));
        w.update(cx, |s, window, cx| {
            let target = s.trust_target(cx).unwrap();
            s.trust_ask = Some(("Project".into(), false, None, target));
            s.sheet_tab(false, window, cx);
            assert!(s.trust_buttons[0].is_focused(window));
            s.sheet_tab(true, window, cx);
            assert!(s.trust_buttons[1].is_focused(window));
            s.machine.push('2');
            s.answer_trust(true, cx);
            assert!(!s.sending && !s.trust_open());
            assert!(s.error.as_deref().unwrap().contains("destination changed"));
        })
        .unwrap();
    }

    #[gpui::test]
    fn hidden_claude_flags_do_not_block_codex(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::new(app, None, window, cx));
        w.update(cx, |s, _, _| {
            s.opt.other = "--note 'unfinished".into();
            assert!(s.other_error(false).is_some());
            assert!(s.other_error(true).is_none());
        })
        .unwrap();
    }

    #[gpui::test]
    fn auto_skips_building_the_hidden_tool_list(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::new(app, None, window, cx));
        w.update(cx, |s, _, cx| {
            let tool = sb_core::api::ApiTool { name: "test".into(), auto: Some(true), ..Default::default() };
            s.app.update(cx, |app, _| {
                app.library = Some(Ok(sb_core::api::ApiLibrary { tools: vec![tool], ..Default::default() }));
            });
            assert!(s.tools_line(&Theme::dark(), cx).is_none());
            s.tools_pick = true;
            assert!(s.tools_line(&Theme::dark(), cx).is_some());
        })
        .unwrap();
    }

    #[gpui::test]
    fn reopening_a_draft_keeps_its_account_and_agent_options(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::new(app, None, window, cx));
        w.update(cx, |s, _, cx| {
            s.account = Some("work".into());
            s.codex_model = "selected".into();
            s.codex_effort = "high".into();
            for agent in [None, Some(sb_core::accounts::Agent::Antigravity)] {
                s.agy = agent;
                if let Some(a) = agent {
                    s.agy_pick.restore(a, "chosen".into(), "low".into());
                }
                let saved = serde_json::to_vec(&s.draft(cx)).unwrap();
                let draft: Draft = serde_json::from_slice(&saved).unwrap();
                s.restore_choice(Default::default());
                s.agy_pick = Default::default();
                s.restore_choice(draft.choice.unwrap());
                assert_eq!(s.account.as_deref(), Some("work"));
                assert_eq!((&*s.codex_model, &*s.codex_effort), ("selected", "high"));
                assert_eq!(s.agy, agent);
                if agent.is_some() {
                    assert_eq!(s.agy_pick.saved(), ("chosen".to_owned(), "low".to_owned()));
                }
            }
        })
        .unwrap();
    }

    #[gpui::test]
    fn closing_a_reset_preview_keeps_the_unsent_draft(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::new(app, None, window, cx));
        let path = crate::testdir::path("cancel-reset-preview").join("draft.json");
        w.update(cx, |s, window, cx| {
            s.draft_path = Some(path.clone());
            s.account = Some("work".into());
            s.msg.update(cx, |m, cx| m.set_value("Check the build", window, cx));
            s.keep_draft(cx);
            let before = Draft::load(&path, AppState::now()).unwrap();
            s.timing = "five";
            s.shown_reset = Some(("five", "work".into(), 1_800_000_060.));
            s.save_on_close(cx);
            assert!(!s.sending);
            assert!(Draft::load(&path, AppState::now()).as_ref() == Some(&before));
        })
        .unwrap();
    }

    #[gpui::test]
    fn closing_an_unchanged_sheet_does_not_restore_a_sent_draft(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::new(app, None, window, cx));
        let path = crate::testdir::path("sent-elsewhere").join("draft.json");
        w.update(cx, |s, window, cx| {
            s.draft_path = Some(path.clone());
            s.msg.update(cx, |m, cx| m.set_value("Sent", window, cx));
            s.keep_draft(cx);
            assert!(Draft::load(&path, AppState::now()).is_some());
            s.account = Some("work".into());
            s.save_on_close(cx);
            s.draft_saved = Draft::load(&path, AppState::now()).unwrap();
            assert_eq!(s.draft_saved.choice.as_ref().unwrap().account.as_deref(), Some("work"));
            s.draft_saved.clear_if_current(&path);
            s.account = Some("other".into());
            s.flush_draft(cx);
            s.save_on_close(cx);
            assert!(Draft::load(&path, AppState::now()).is_none());
        })
        .unwrap();
    }

    #[gpui::test]
    fn closing_during_a_start_keeps_the_next_message(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::new(app, None, window, cx));
        let path = crate::testdir::path("pending-edit").join("draft.json");
        w.update(cx, |s, window, cx| {
            s.draft_path = Some(path.clone());
            s.draft_saved = Draft { msg: "Scheduled".into(), saved: AppState::now(), ..Default::default() };
            s.draft_saved.save(&path);
            s.sending = true;
            s.msg.update(cx, |m, cx| m.set_value("Next".to_string(), window, cx));
            s.save_on_close(cx);
            s.draft_saved.clear_if_current(&path);
            assert_eq!(Draft::load(&path, AppState::now()).unwrap().msg, "Next");
        })
        .unwrap();
    }

    #[gpui::test]
    fn finishing_a_start_leaves_a_newer_draft_alone(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::new(app, None, window, cx));
        let path = crate::testdir::path("scheduled-draft").join("draft.json");
        w.update(cx, |s, _, _| {
            s.draft_path = Some(path.clone());
            let old = Draft { msg: "Scheduled".into(), saved: AppState::now(), ..Default::default() };
            let new = Draft { msg: "Next".into(), ..old.clone() };
            new.save(&path);
            old.clear_if_current(&path);
            s.drop_draft();
            assert!(s.draft_path.is_none());
            assert_eq!(Draft::load(&path, AppState::now()).unwrap().msg, new.msg);
        })
        .unwrap();
    }

    #[gpui::test]
    fn large_picker_filters_the_last_page_without_changing_the_choice(cx: &mut gpui::TestAppContext) {
        exercise_picker(3000, cx);
    }

    #[gpui::test]
    fn ten_thousand_computers_keep_keyboard_selection_after_resize(cx: &mut gpui::TestAppContext) {
        exercise_picker(10_000, cx);
    }

    fn exercise_picker(count: usize, cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let raw = include_str!("../../sb-core/tests/fixtures/api_sessions.json");
        let snap = sb_core::model::normalize(&serde_json::from_str(raw).unwrap(), 1.);
        app.update(cx, |a, _| {
            a.snap.machines = (0..count)
                .map(|n| {
                    let mut m = snap.machines[0].clone();
                    m.name = format!("id-{n}");
                    m.label = format!("Computer {n}");
                    m.sessions.clear();
                    if n >= count - 2 {
                        m.accounts = serde_json::from_value(serde_json::json!([
                            {"id":"work","name":"Work","signed_in":true},
                            {"id":"other","name":"Work","signed_in":true}
                        ]))
                        .unwrap();
                    }
                    m
                })
                .collect();
        });
        cx.update(crate::view::bind_keys);
        let (sheet, visual) = cx.add_window_view(|window, cx| NewSheet::new(app, None, window, cx));
        visual.run_until_parked();
        sheet.update_in(visual, |s, _, cx| {
            assert_eq!(s.painted_machines, (0..8).collect::<Vec<_>>());
            s.account = Some("work".into());
            s.fleet_pages[0] = count / FLEET_PAGE - 1;
            cx.notify();
        });
        visual.run_until_parked();
        let before = sheet.update_in(visual, |s, window, cx| {
            assert_eq!(s.painted_machines, (count - FLEET_PAGE..count).collect::<Vec<_>>());
            s.fleet_inputs[0].update(cx, |input, cx| {
                input.set_value(format!("Computer {}", (count - 1) / 10), window, cx);
                cx.emit(InputEvent::Change);
            });
            window.focus(&s.fleet_inputs[0].focus_handle(cx), cx);
            s.machine.clone()
        });
        visual.run_until_parked();
        visual.simulate_keystrokes("end");
        visual.simulate_input("9");
        for width in [720., 1440.] {
            visual.simulate_resize(gpui::size(px(width), px(600.)));
            visual.run_until_parked();
            sheet.update_in(visual, |s, window, cx| {
                assert!(s.finding_computer(window, cx));
                assert_eq!(s.fleet_pages[0], 0);
                assert_eq!(s.painted_machines, [count - 1]);
                assert_eq!(s.machine, before);
            });
        }
        let reached = (0..12).any(|_| {
            visual.simulate_keystrokes("tab");
            visual.run_until_parked();
            ui::probe_name(|| visual.simulate_keystrokes("f12")).starts_with(&format!("Computer {} ·", count - 1))
        });
        assert!(reached, "the search result must be reachable from the field");
        let k = gpui::Keystroke::parse("enter").unwrap();
        visual.simulate_event(gpui::KeyDownEvent {
            keystroke: k.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        visual.simulate_event(gpui::KeyUpEvent { keystroke: k });
        visual.run_until_parked();
        sheet.read_with(visual, |s, cx| {
            assert_eq!(s.machine, format!("id-{}", count - 1));
            assert_eq!(s.account_to_send(cx).as_deref(), Some("work"));
        });
        cx.update(|_| {});
    }

    #[gpui::test]
    fn fresh_chat_uses_the_sole_destination_or_auto_with_a_manual_override(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        for count in [1, 5] {
            let rows: Vec<_> = (0..count)
                .map(|i| {
                    serde_json::json!({
                        "name":format!("id-{i}"), "label":format!("Desk {i}"), "online":true, "sessions":[]
                    })
                })
                .collect();
            let raw = serde_json::from_value(serde_json::json!({"machines":rows})).unwrap();
            app.update(cx, |a, _| {
                a.snap = sb_core::model::normalize(&raw, 1.);
                a.snap.machines[0].has_caps = true;
            });
            let w = cx.add_window(|window, cx| NewSheet::new(app.clone(), None, window, cx));
            w.update(cx, |s, _, cx| {
                if count == 1 {
                    assert_eq!(s.machine, "id-0");
                    assert!(!s.where_text(cx).contains("Desk 0"));
                } else {
                    assert!(s.is_auto());
                    s.set_machine("id-3".to_string(), cx);
                    assert_eq!(s.machine, "id-3");
                }
            })
            .unwrap();
        }
    }

    #[gpui::test]
    fn a_reconnected_picker_requires_the_original_id_even_with_identical_labels(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let fleet = |scope: &str| {
            let rows: Vec<_> = (0..300)
                .map(|i| {
                    serde_json::json!({
                        "name":format!("{scope}-{i}"), "label":format!("Computer {i}"), "online":true, "sessions":[]
                    })
                })
                .collect();
            let raw = serde_json::from_value(serde_json::json!({"machines":rows})).unwrap();
            sb_core::model::normalize(&raw, 1.)
        };
        app.update(cx, |a, _| a.snap = fleet("work"));
        let w = cx.add_window(|window, cx| NewSheet::new(app, Some("work-299".into()), window, cx));
        w.update(cx, |s, _, cx| {
            s.fleet_pages[0] = 37;
            for scope in ["work", "other", "other", "work"] {
                s.app.update(cx, |a, _| a.snap = fleet(scope));
                assert_eq!(s.fleet_picker(&Theme::get(cx), false, cx).1, [296, 297, 298, 299]);
                assert_eq!(s.can_start(cx), scope == "work");
                assert_eq!(s.machine, "work-299");
            }
        })
        .unwrap();
    }

    #[gpui::test]
    fn searching_does_not_pick_a_computer_or_change_the_other_page(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::new(app, None, window, cx));
        let before = w
            .update(cx, |s, window, cx| {
                s.fleet_pages = [3, 4];
                s.fleet_inputs[0].update(cx, |input, cx| {
                    input.set_value("Work", window, cx);
                    cx.emit(InputEvent::Change); // set_value alone says nothing, typing does
                });
                (s.machine.clone(), s.chrome_machine.clone(), s.folder.clone())
            })
            .unwrap();
        cx.run_until_parked();
        w.update(cx, |s, _, _| {
            assert_eq!(s.fleet_pages, [0, 4]);
            assert_eq!((s.machine.clone(), s.chrome_machine.clone(), s.folder.clone()), before);
        })
        .unwrap();
    }

    #[gpui::test]
    fn changing_computers_drops_both_model_lists(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::new(app, None, window, cx));
        w.update(cx, |s, _, cx| {
            s.set_machine("desk".into(), cx);
            s.local_models = Some(Default::default());
            s.codex_list = Some(("work".into(), Default::default()));
            s.prep_hint = Some(("home".into(), "Missing keys".into()));
            let ticket = s.check_seq;
            s.set_machine("laptop".into(), cx);
            assert!(s.prep_hint.is_none() && ticket != s.check_seq);
            assert!(s.local_models.is_none() && s.codex_list.is_none());
        })
        .unwrap();
    }

    #[gpui::test]
    fn undoing_an_edit_cancels_the_pending_auto_pick(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::new(app, None, window, cx));
        w.update(cx, |s, _, cx| {
            s.pick_auto(cx);
            s.prev_q = None;
            s.prev_want = None;
            s.preview(cx);
            s.prev_q = s.prev_want.take();
            s.prev_want = Some("another message".into());
            let old = s.prev_seq;
            s.preview(cx);
            assert!(s.prev_want.is_none());
            assert_ne!(s.prev_seq, old);
        })
        .unwrap();
    }

    #[gpui::test]
    fn autos_answer_counts_while_another_computer_is_picked(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::new(app, None, window, cx));
        cx.run_until_parked();
        w.update(cx, |s, _, cx| {
            s.set_machine("laptop".into(), cx);
            (s.prev, s.prev_q, s.prev_want) = (None, None, None);
            s.pick_auto(cx);
            assert!(s.prev_want.is_some(), "asked");
            s.set_machine("laptop".into(), cx);
        })
        .unwrap();
        cx.run_until_parked();
        w.update(cx, |s, _, cx| s.pick_auto(cx)).unwrap();
        cx.run_until_parked();
        // there is no server in a test, so what Auto says is that it can't be asked
        w.update(cx, |s, _, _| assert!(matches!(s.prev, Some(Preview::Off(_))))).unwrap();
    }

    #[test]
    fn draft_save_now_flushes_to_disk_immediately() {
        let dir = crate::testdir::path("sb-draft-now");
        let path = dir.join("new-draft.json");
        let draft = Draft {
            msg: "Keep this draft safe".into(),
            machine: "studio".into(),
            saved: AppState::now(),
            ..Default::default()
        };
        assert!(crate::save::before_send([draft.tracked(&path)]).is_ok());
        // Read directly from disk (bypassing crate::save::read_json's in-memory buffer) to prove it flushed.
        let raw = std::fs::read(&path).expect("draft must already be on disk");
        let loaded: Draft = serde_json::from_slice(&raw).unwrap();
        assert_eq!(loaded.msg, "Keep this draft safe");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

pub(crate) fn account_prompt(error: Option<&str>) -> bool {
    let text = error.unwrap_or_default().to_ascii_lowercase();
    text.contains("open accounts") && text.contains("sign in")
}

#[test]
fn first_chat_recognizes_the_account_recovery_message() {
    assert!(account_prompt(Some("Open Accounts in Switchboard, pick “Default” and press Sign in to Claude.")));
    assert!(!account_prompt(Some("Check the folder")));
    assert!(!account_prompt(None));
}

impl NewSheet {
    fn first_agent(&self, cx: &App) -> Option<(String, &'static str)> {
        use sb_core::accounts::{Agent, State};
        if self.extra.is_some() || self.sending || self.timing != "now" || self.home != self.app.read(cx).chat_home() {
            return None;
        }
        let m = self.app.read(cx).snap.machine(&self.machine)?;
        let agent = self.selected_agent(cx);
        if m.is_offline() || !matches!(agent, Agent::Claude | Agent::Codex) || !sb_core::setup::allows_start(m, agent) {
            return None;
        }
        let advice = sb_core::setup::start_advice(m, agent);
        // (the same name as the Codex box says)
        let name = if agent == Agent::Codex { "Codex" } else { agent.name() };
        if matches!(advice, Some((_, Some("Install")))) {
            return Some((format!("{name} isn't installed on {}.", m.label), "Install"));
        }
        let account = self.shown_account(&self.all_accounts(cx), cx).filter(|a| a.agent == agent);
        if account.as_ref().is_some_and(|a| a.api_key || a.metered) {
            return None;
        }
        let state = account.as_ref().and_then(|a| a.machines.iter().find(|r| r.machine == m.name)).map(|r| &r.state);
        let told = (agent == Agent::Claude
            && account.as_ref().is_none_or(|a| a.id == sb_core::accounts::DEFAULT_ID)
            && !m.accounts.iter().any(|a| a.id == sb_core::accounts::DEFAULT_ID))
        .then(|| self.app.read(cx).told_state(&m.name))
        .flatten();
        let state = told.as_ref().or(state);
        if state == Some(&State::SignedOut) || account_prompt(self.error.as_deref()) {
            return Some((format!("Sign in to {name} on {}.", m.label), "Sign in"));
        }
        if state != Some(&State::SignedIn)
            && let Some((why, Some("Sign in"))) = advice
        {
            return Some((why, "Sign in"));
        }
        None
    }

    fn first_button(&self, t: &Theme, start: AnyElement, cx: &Context<Self>) -> AnyElement {
        let Some((_, word)) = self.first_agent(cx) else { return start };
        ui::primary_btn(t, "first-agent", 32.)
            .aria_label(word)
            .child(word)
            .on_click(cx.listener(move |s, _: &ClickEvent, _, cx| {
                if !s.first_agent(cx).is_some_and(|(_, action)| action == word) {
                    return;
                }
                let machine = s.machine.clone();
                let agent = s.selected_agent(cx);
                if word == "Sign in"
                    && let Some(a) = s.shown_account(&s.all_accounts(cx), cx).filter(|a| a.agent == agent)
                {
                    let method = (agent == sb_core::accounts::Agent::Codex).then_some("chatgpt");
                    s.app.update(cx, |app, cx| app.start_sign_in(machine, &a, method, cx));
                    s.error = None;
                    cx.notify();
                } else {
                    cx.defer(move |cx| crate::agents_win::open(Some(agent), Some(machine), cx));
                }
            }))
            .into_any_element()
    }
}
