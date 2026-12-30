//! Setup: "Run the server on this computer", then the optional settings, the accounts, the phone, the other computers
//! and a first chat. Settings opens it again ("Run setup again"), and then it starts at the optional settings.
//!
//! It fills the window under the header: the picture (setupscene.rs) shows what's true, and the strip under it has one
//! step at a time. Intro (what being the server means), the checks (a laptop, Python 3, the ports, another server on
//! the network), a confirm, the bundled installer's progress, the optional settings (all off, in the server's own
//! words), then the steps that can wait. The decisions and the words for the checks are in sb_core::hostsetup. Each
//! screen's words are together in its own function.
//!
//! The installer is the kit's own `install-server.sh --yes --no-setup`, run as the user with its output piped (so it
//! prints plain `== <step>` lines), never with sudo. The app changes no power settings itself: Done opens the right
//! pane of System Settings.

use std::io::BufRead;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, FocusHandle, FontWeight, Hsla, IntoElement, ParentElement, Role,
    ScrollHandle, Stateful, StatefulInteractiveElement, Styled, Toggled, Window, canvas, div, prelude::*, px, relative,
};
use sb_core::accounts::{Account, Agent, State};
use sb_core::hostsetup::{self, Check, Choices, Facts, Install, Key, Kit, Mark, Os, Power, Python, StepState, Verdict};
use sb_core::keys;

use crate::setupscene::{self, Held, Strip, Who, main_btn, named, side_btn};
use crate::theme::{NUM, Theme};
use crate::ui;
use crate::view::{BoardView, Ctx, Go, Leave};

mod agy;
mod lists;
mod undo;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Page {
    /// The first page when setup is opened again.
    Again,
    Intro,
    Checks,
    Confirm,
    Running,
    Failed,
    /// The server has just been set up: this computer's name.
    Home,
    Connections,
    /// The optional settings, once the server runs. Three pages of them (`Setup::opt`).
    Options,
    Account,
    Phone,
    Computers,
    Chat,
    Done,
    /// What setup has done so far, and how to undo it. Reached from any page after the server runs (`Setup::from`).
    SoFar,
}

/// The agents this app can sign in to on the accounts page.
const SIGN_IN: [Agent; 2] = [Agent::Claude, Agent::Codex];

/// The installer said nothing for this long: the picture stops moving on and the page says it's still working.
const QUIET: Duration = Duration::from_secs(45);
/// How often the phone page asks whether a phone has been added.
const PHONE_EVERY: Duration = Duration::from_secs(5);

/// Settles who is first: a save that leaves, or closing setup, which calls it off.
#[derive(Clone, Default)]
struct Ticket(Arc<AtomicBool>);

impl Ticket {
    /// True for the first one to ask.
    fn take(&self) -> bool {
        !self.0.swap(true, Ordering::SeqCst)
    }
}

/// The installer that runs: its process, while it can still be told something, and whether it was told to stop.
#[derive(Clone, Default)]
struct Installer(Arc<std::sync::Mutex<(Option<u32>, bool)>>);

impl Installer {
    /// It has started, or (None) it's about to be waited for: from then on its number may be another program's.
    fn runs(&self, pid: Option<u32>) {
        let mut me = self.0.lock().unwrap_or_else(|e| e.into_inner());
        me.0 = pid;
        if me.1 {
            Self::tell(pid);
        }
    }

    /// Asks it to stop. It ends the command it's at, puts back the server that was here before, and ends.
    fn stop(&self) {
        let mut me = self.0.lock().unwrap_or_else(|e| e.into_inner());
        me.1 = true;
        Self::tell(me.0);
    }

    #[cfg(unix)]
    fn tell(pid: Option<u32>) {
        if let Some(pid) = pid {
            // SAFETY: a plain signal to our own child, which nobody has waited for yet.
            unsafe { libc::kill(pid as i32, libc::SIGTERM) };
        }
    }

    #[cfg(not(unix))]
    fn tell(_: Option<u32>) {}
}

/// Whether the installer can be stopped halfway. Windows has no way to ask it to.
const CAN_STOP: bool = cfg!(unix);

/// What quitting finds while the installer runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Installing {
    /// `before`: a server was here already. `command`: the one that removes it all is in place.
    Going { before: bool, command: bool },
    /// The app leaves once it's done.
    Leaving,
}

/// Asked before leaving while the installer runs. `busy`: what else quitting ends.
pub fn installing_confirm(is: Installing, restart: bool, busy: Option<String>) -> sb_core::actions::Confirm {
    let verb = if restart { "restart" } else { "quit" };
    let what = match is {
        Installing::Leaving => format!(
            "Switchboard will {verb} when setup finishes. Leaving now may interrupt setup. If that happens, run setup \
             again."
        ),
        _ if !CAN_STOP => format!("Setup can't stop safely yet. Switchboard can {verb} when it finishes."),
        Installing::Going { before: true, .. } => {
            "If you stop now, setup will try to restore the previous server. If the new server is already running, it \
             will stay in place."
                .into()
        }
        Installing::Going { before: false, .. } => {
            "If you stop now, setup will remove what it put in place so far. Run setup again any time to start over."
                .into()
        }
    };
    let (ok, cancel) = match is {
        Installing::Leaving => ("Keep waiting", format!("{} now", capital(verb))),
        _ if CAN_STOP => ("Continue setup", format!("Stop setup and {verb}")),
        _ => ("Continue setup", format!("{} after setup", capital(verb))),
    };
    sb_core::actions::Confirm {
        title: "Setup is still running".into(),
        body: busy.map_or(what.clone(), |b| format!("{what} {b}")),
        ok: ok.into(),
        cancel,
    }
}

/// Setup's state.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Progress {
    page: Page,
    again: bool,
    server: u64,
    // An open setup must follow the same verified move before it saves progress again.
    #[serde(skip)]
    moved: Option<(String, String)>,
    opt: usize,
    picks: Vec<(String, bool)>,
    // Compare with a fresh list on restart. Never keep device keys in setup progress.
    #[serde(default)]
    old_phones: Option<Vec<u64>>,
    old_keys: Option<Vec<u64>>,
    paired_after: Option<u64>,
    #[serde(default)]
    old_computers: Option<Vec<u64>>,
    #[serde(default)]
    undo: Vec<undo::Change>,
    laptop: bool,
    #[serde(default)]
    start_at_login: bool,
    #[serde(default)]
    existing_install: bool,
    #[serde(default)]
    manual_start: bool,
    other_ports: bool,
    connection: Option<String>,
}

impl Progress {
    pub(crate) fn move_local(&mut self, was: &str, now: &str) {
        if !self.again && self.server == setup_tag(was) {
            let first = self.moved.take().map_or_else(|| was.to_owned(), |(first, _)| first);
            self.moved = Some((first, now.to_owned()));
            self.server = setup_tag(now);
        }
    }
}

fn windows_base() -> Option<String> {
    std::env::var("SWITCHBOARD_BASE").ok().filter(|v| !v.is_empty())
}

fn install_location(os: Os, base: Option<&str>) -> String {
    if os == Os::Windows {
        let root = base.unwrap_or(r"%LOCALAPPDATA%\Switchboard").trim_end_matches(['/', '\\']);
        format!(r"The server will be installed in {root}\app.")
    } else {
        "The server will be installed in ~/.local/share/switchboard/app.".into()
    }
}

fn restart_tip(os: Os, base: Option<&str>) -> String {
    if os == Os::Windows
        && let Some(base) = base
    {
        let root = base.trim_end_matches(['/', '\\']).replace('\'', "''");
        return format!(
            "After a restart, open PowerShell and run\npowershell -NoProfile -ExecutionPolicy Bypass -File '{root}\\switchboard.ps1' start"
        );
    }
    hostsetup::login_tip(os, true)
}

#[test]
fn windows_review_and_restart_share_the_install_root() {
    let base = Some(r"D:\App's folder\");
    assert!(install_location(Os::Windows, base).contains(r"D:\App's folder\app"));
    assert!(restart_tip(Os::Windows, base).contains(r"'D:\App''s folder\switchboard.ps1'"));
    assert!(install_location(Os::Windows, None).contains(r"%LOCALAPPDATA%\Switchboard\app"));
    assert_eq!(restart_tip(Os::Windows, None), hostsetup::login_tip(Os::Windows, true));
}

fn setup_tag(base: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    base.hash(&mut h);
    h.finish()
}

fn resume_page(page: Page, installed: bool, again: bool) -> Page {
    match page {
        Page::Running | Page::Failed | Page::Confirm | Page::Checks => Page::Checks,
        Page::Intro | Page::Again => page,
        _ if !again && !installed => Page::Checks,
        _ => page,
    }
}

pub struct Setup {
    session: Arc<()>,
    restore: Option<Progress>,
    reset_ask: bool,
    undo: Vec<undo::Change>,
    undo_notes: Vec<String>,
    undo_ask: Option<undo::Target>,
    pub page: Page,
    /// Opened again from Settings: the server was there before.
    again: bool,
    /// The server whose settings these are.
    base: String,
    /// Which page of optional settings.
    opt: usize,
    /// The strip has the focus when a page opens, so Enter does what the main button does and Tab goes to the first
    /// control.
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// The page has not been given the focus yet (that takes a window: setup_focus).
    fresh: bool,
    /// When the installer last said something, and whether that was too long ago.
    heard: Instant,
    slow: bool,
    installer: Installer,
    /// A server was here when the installer started.
    before: bool,
    /// The app quits, or restarts (true), once the installer has ended.
    leaving: Option<bool>,
    /// The phones in the server's list of devices, in the order they were added.
    phones: Vec<keys::Device>,
    paired: Vec<keys::Device>,
    device_read: Option<bool>,
    devices_loaded: bool,
    pair_revision: u64,
    /// The phones and computers that were there before setup, once that's known.
    old_phones: Option<Vec<u64>>,
    old_keys: Option<Vec<u64>>,
    paired_after: Option<u64>,
    old_computers: Option<Vec<u64>>,
    /// The accounts setup made, the ones it opened a sign-in for, and the optional settings it turned on.
    made: Vec<String>,
    tried: Vec<String>,
    turned: Vec<String>,
    /// The names that can be changed on the page that shows.
    fields: Vec<lists::Field>,
    relay_field: Option<gpui::Entity<gpui_base::input::InputState>>,
    connection: Option<String>,
    connecting: bool,
    /// The names that weren't saved, and the ones that were changed.
    wrong: Vec<lists::Wrong>,
    renamed: Vec<lists::Renamed>,
    /// What on the page takes the keyboard, and where it is.
    sight: std::cell::RefCell<Vec<lists::Sight>>,
    /// Which of those has the keyboard.
    has: Option<String>,
    /// Why a device wasn't removed.
    err: Option<String>,
    /// The device Remove was pressed for once, and the one that's being removed.
    sure: Option<String>,
    dropping: Option<String>,
    /// The setting the pointer is on, and the one that has the keyboard: its switch and its flag light up together.
    over: Option<String>,
    at: Option<String>,
    /// The page `Page::SoFar` goes back to.
    from: Page,
    os: Os,
    power: Option<Power>,
    python: Option<Python>,
    busy: Option<Vec<u16>>,
    /// Who has them, and the user's yes to other ports in their place.
    who: Vec<String>,
    other_ports: bool,
    start_at_login: bool,
    kit: Option<Kit>,
    /// The kit was looked for (None before the first check).
    kit_looked: bool,
    /// An earlier setup left the server's files on this computer.
    installed: bool,
    laptop_yes: bool,
    install: Install,
    /// Counts check runs, so a slow one that was overtaken is dropped.
    pass: u64,
    /// The optional settings as picked so far; None until the server has said what there is.
    choices: Option<Choices>,
    /// Why they could not be read or saved.
    choices_err: Option<String>,
    saving: bool,
    /// The save that `saving` is about.
    ticket: Ticket,
    /// One for each switch, so that Tab brings the one it reaches into sight.
    rows: Vec<FocusHandle>,
    /// `shots`: fixed facts, nothing runs.
    shot: bool,
    /// `shots`: whether the kit has a hub, since the frames' kit is not on disk.
    hub_shot: Option<bool>,
}

/// The kind of computer the words are for: the one the app runs on. `shots` builds can ask for another's words on
/// the find, join and setup screens with SB_AS_MAC=1 or SB_AS_WINDOWS=1 (the Mac's frames come from a Linux host).
pub fn shown_os() -> Os {
    #[cfg(feature = "shots")]
    {
        if std::env::var_os("SB_AS_MAC").is_some() {
            return Os::Mac;
        }
        if std::env::var_os("SB_AS_WINDOWS").is_some() {
            return Os::Windows;
        }
    }
    Os::this()
}

impl Setup {
    fn clear_choices(&mut self) {
        self.restore = None;
        self.reset_ask = false;
        self.choices = None;
        self.fields.clear();
        self.wrong.clear();
        self.relay_field = None;
        self.connection = None;
        self.laptop_yes = false;
        self.start_at_login = true;
        self.other_ports = false;
        self.opt = 0;
        self.pass += 1;
    }

    /// The page whose picture shows. The page over another one leaves its picture.
    fn behind(&self) -> Page {
        if self.page == Page::SoFar { self.from } else { self.page }
    }

    fn new(cx: &mut App) -> Setup {
        Setup {
            session: Arc::new(()),
            restore: None,
            reset_ask: false,
            undo: vec![],
            undo_notes: vec![],
            undo_ask: None,
            page: Page::Intro,
            again: false,
            base: hostsetup::local_url(),
            opt: 0,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            fresh: true,
            heard: Instant::now(),
            slow: false,
            installer: Installer::default(),
            before: false,
            leaving: None,
            phones: vec![],
            paired: vec![],
            device_read: None,
            devices_loaded: false,
            pair_revision: 0,
            old_keys: None,
            paired_after: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs()),
            old_phones: None,
            old_computers: None,
            made: vec![],
            tried: vec![],
            turned: vec![],
            fields: vec![],
            relay_field: None,
            connection: None,
            connecting: false,
            wrong: vec![],
            renamed: vec![],
            sight: Default::default(),
            has: None,
            err: None,
            sure: None,
            dropping: None,
            over: None,
            at: None,
            from: Page::Options,
            os: shown_os(),
            power: None,
            python: None,
            busy: None,
            who: vec![],
            other_ports: false,
            start_at_login: true,
            kit: None,
            kit_looked: false,
            installed: false,
            laptop_yes: false,
            install: Install::new(&hostsetup::plan(shown_os(), true)),
            pass: 0,
            choices: None,
            choices_err: None,
            saving: false,
            ticket: Ticket::default(),
            rows: vec![],
            shot: false,
            hub_shot: None,
        }
    }

    fn owns_save(&self, session: &Arc<()>, pass: u64) -> bool {
        self.saving && self.pass == pass && Arc::ptr_eq(&self.session, session)
    }

    fn can_recheck(&self, session: &Arc<()>, pass: u64) -> bool {
        Arc::ptr_eq(session, &self.session)
            && pass == self.pass
            && !self.saving
            && self.choices.is_none()
            && self.restore.as_ref().is_some_and(|saved| saved.picks.is_empty() && saved.undo == self.undo)
    }

    fn laptop(&self) -> bool {
        matches!(self.power, Some(Power::Laptop(_)))
    }

    fn set_choices(&mut self, c: Choices, cx: &mut App) {
        self.rows = c.rows.iter().map(|_| cx.focus_handle().tab_stop(true)).collect();
        self.choices = Some(c);
    }

    fn awaiting_options(&self, session: &Arc<()>, pass: u64) -> bool {
        self.behind() == Page::Options && self.pass == pass && Arc::ptr_eq(&self.session, session)
    }

    /// The optional settings have arrived.
    fn show_choices(&mut self, mut c: Choices, cx: &mut App) {
        if let Some(saved) = self.restore.take() {
            self.opt = saved.opt.min(setupscene::option_pages(&c).len().saturating_sub(1));
            for row in &mut c.rows {
                if let Some((_, on)) = saved.picks.iter().find(|(key, _)| key == &row.key) {
                    row.on = *on;
                }
            }
        }
        self.set_choices(c, cx);
        if self.page != Page::SoFar {
            self.turn(Page::Options);
        }
    }

    /// Another page: it starts at its top and takes the keyboard.
    fn turn(&mut self, page: Page) {
        self.undo_ask = None;
        self.page = page;
        (self.fresh, self.scroll) = (true, ScrollHandle::new());
        self.sight.borrow_mut().clear();
        (self.err, self.sure, self.over) = (None, None, None);
    }

    /// The page of optional settings that shows: its stretch of pier and its rows, and how many pages there are.
    fn opt_page(&self) -> Option<(u8, Vec<usize>, usize)> {
        let mut all = setupscene::option_pages(self.choices.as_ref()?);
        let n = all.len();
        let at = self.opt.min(n.checked_sub(1)?);
        let (pier, rows) = all.swap_remove(at);
        Some((pier, rows, n))
    }

    /// How much of the installer's work is done.
    fn part(&self) -> f32 {
        let steps = &self.install.steps;
        steps.iter().filter(|x| x.state == StepState::Done).count() as f32 / steps.len().max(1) as f32
    }

    fn hub(&self) -> bool {
        self.hub_shot.unwrap_or_else(|| self.kit.as_ref().is_some_and(|k| k.hub(self.os).is_some()))
    }
}

/// What the installer thread reports.
enum Said {
    Line(String),
    Installed(hostsetup::rollback::Receipt),
    End(bool),
}

impl BoardView {
    fn remember_setup(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.setup.as_mut().filter(|s| !s.shot) else { return };
        if !s.again
            && let Some(saved) = &self.app.read(cx).settings.setup_progress
            && let Some((was, now)) = &saved.moved
            && &s.base == was
        {
            s.base.clone_from(now);
        }
        // Undo from the last page is still work in progress. Keep its
        // remaining receipts if the app quits between two reversals.
        let page = if s.behind() == Page::Done
            && ((s.page == Page::SoFar && s.undo.iter().any(undo::reversible))
                || s.undo.iter().any(|step| matches!(step, undo::Change::Pair { .. })))
        {
            Page::Options
        } else {
            s.behind()
        };
        let picks = s
            .choices
            .as_ref()
            .map(|c| c.rows.iter().filter(|o| c.changed(&o.key)).map(|o| (o.key.clone(), o.on)).collect())
            .or_else(|| s.restore.as_ref().map(|r| r.picks.clone()))
            .unwrap_or_default();
        let saved = (page != Page::Done).then(|| Progress {
            page,
            undo: s.undo.clone(),
            old_phones: s.old_phones.clone(),
            old_keys: s.old_keys.clone(),
            paired_after: s.paired_after,
            old_computers: s.old_computers.clone(),
            again: s.again,
            server: setup_tag(&s.base),
            moved: None,
            opt: s.restore.as_ref().map_or(s.opt, |r| r.opt),
            picks,
            laptop: s.laptop_yes,
            start_at_login: s.start_at_login,
            existing_install: s.before,
            manual_start: s.install.by_hand,
            other_ports: s.other_ports,
            connection: s.connection.clone().filter(|id| keys::CONNECTIONS.iter().any(|(k, _, _)| *k == id.as_str())),
        });
        if self.app.read(cx).settings.setup_progress != saved {
            self.app.update(cx, |a, _| {
                a.settings.setup_progress = saved;
                a.save_settings();
            });
        }
    }

    pub fn resume_setup(&mut self, cx: &mut Context<Self>) {
        let Some(saved) = self.app.read(cx).settings.setup_progress.clone() else { return };
        let mut s = Setup::new(cx);
        if saved.again {
            let core = &self.app.read(cx).core;
            s.base = core.server().or_else(|| core.servers().first().cloned()).unwrap_or_else(hostsetup::local_url);
        }
        if setup_tag(&s.base) != saved.server {
            return;
        }
        s.again = saved.again;
        s.old_phones = saved.old_phones.clone();
        s.old_keys = saved.old_keys.clone();
        s.paired_after = saved.paired_after.or(s.paired_after);
        s.old_computers = saved.old_computers.clone();
        s.undo = saved.undo.iter().filter(|step| undo::reversible(step)).cloned().collect();
        s.connection = saved.connection.clone();
        s.laptop_yes = saved.laptop;
        s.start_at_login = saved.start_at_login;
        s.before = saved.existing_install;
        s.install.by_hand = saved.manual_start;
        s.other_ports = saved.other_ports;
        s.installed = !s.again && hostsetup::server_installed(s.os);
        let page = resume_page(saved.page, s.installed, s.again);
        s.restore = Some(saved);
        self.setup = Some(s);
        if page == Page::Options {
            self.open_options(cx);
        } else {
            self.setup_page(page, cx);
        }
        if matches!(page, Page::Account | Page::Phone | Page::Computers | Page::Chat) {
            self.recheck_options(cx);
            if page != Page::Account {
                self.app.update(cx, |a, cx| a.refresh_accounts(cx));
            }
        }
        if !matches!(page, Page::Intro | Page::Checks) {
            self.watch_phone(cx);
        }
    }

    /// Restore the flags on later pages from the current settings. Never advance a page or save a choice.
    fn recheck_options(&self, cx: &mut Context<Self>) {
        let Some(s) = &self.setup else { return };
        let (base, session, pass) = (s.base.clone(), s.session.clone(), s.pass);
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let Ok(got) = cx.background_executor().spawn(async move { core.setup_options(&base) }).await else {
                return;
            };
            let _ = this.update(cx, |v, cx| {
                let Some(s) = &mut v.setup else { return };
                if !s.can_recheck(&session, pass) {
                    return;
                }
                s.set_choices(Choices::new(got, v.app.read(cx).notify_on()), cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_setup(&mut self, cx: &mut Context<Self>) {
        self.view_board(cx);
        self.setup = Some(Setup::new(cx));
        self.resume_setup(cx);
    }

    /// From Settings: the same steps again on the server in use, from the optional settings on. A setup that is open
    /// already stays where it is.
    pub fn open_setup_again(&mut self, cx: &mut Context<Self>) {
        self.set_tab(0, cx);
        if self.setup.is_none() {
            let mut s = Setup::new(cx);
            let core = &self.app.read(cx).core;
            s.base = core.server().or_else(|| core.servers().first().cloned()).unwrap_or_else(hostsetup::local_url);
            (s.again, s.page) = (true, Page::Again);
            self.setup = Some(s);
            self.watch_phone(cx);
            if self
                .app
                .read(cx)
                .settings
                .setup_progress
                .as_ref()
                .is_some_and(|r| r.server == setup_tag(&self.setup.as_ref().unwrap().base))
            {
                self.resume_setup(cx);
            }
        }
        cx.notify();
    }

    pub fn close_setup(&mut self, cx: &mut Context<Self>) {
        self.leave_setup(Go::Board, cx);
    }

    /// Closes setup to show `to`. False: setup stays in front, because the installer runs, or because switches were
    /// picked and not saved. Then it asks first, and OK goes on to `to`.
    pub fn leave_setup(&mut self, to: Go, cx: &mut Context<Self>) -> bool {
        if self.setup.as_ref().is_some_and(|s| s.page == Page::SoFar && s.saving) {
            return false;
        }
        self.save_names(cx);
        if self.setup.as_ref().is_some_and(|s| s.page == Page::Running) {
            return false;
        }
        if self.setup_unsaved() {
            self.ask_leave_setup(to, cx);
            return false;
        }
        self.remember_setup(cx);
        if self.setup.take().is_some() {
            cx.notify();
        }
        true
    }

    pub fn discard_setup_choices(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.setup.as_mut() {
            s.choices = None;
            s.restore = None;
        }
        self.remember_setup(cx);
        self.drop_setup();
    }

    /// Closes setup without saving, as was asked. A save that hasn't left yet doesn't leave any more.
    pub fn drop_setup(&mut self) {
        if let Some(s) = self.setup.take().filter(|s| s.saving) {
            s.ticket.take();
        }
    }

    /// The picked switches are on their way to the server.
    pub fn setup_saving(&self) -> bool {
        self.setup.as_ref().is_some_and(|s| s.saving)
    }

    /// Switches were picked in setup and not saved.
    pub fn setup_unsaved(&self) -> bool {
        self.setup.as_ref().and_then(|s| s.choices.as_ref()).is_some_and(|c| c.unsaved())
    }

    fn setup_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.save_names(cx);
        let Some(s) = &mut self.setup else { return };
        s.turn(page);
        let shot = s.shot;
        match page {
            Page::Checks => self.run_checks(cx),
            Page::Account if !shot => self.app.update(cx, |a, cx| a.refresh_accounts(cx)),
            _ => {}
        }
        cx.notify();
    }

    /// Asks the server for its devices: once now, then now and then while the phone page shows.
    fn watch_phone(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.setup.as_ref().map(|s| s.session.clone()) else { return };
        cx.spawn(async move |this, cx| {
            let mut first = true;
            loop {
                let core = this.update(cx, |v, cx| {
                    let s = v.setup.as_ref().filter(|s| !s.shot && Arc::ptr_eq(&session, &s.session))?;
                    Some(
                        (first || matches!(s.page, Page::Phone | Page::Computers | Page::SoFar))
                            .then(|| (v.app.read(cx).core.clone(), s.base.clone(), s.pair_revision)),
                    )
                });
                let Ok(Some(core)) = core else { break };
                if let Some((core, base, revision)) = core {
                    let got = cx.background_executor().spawn(async move { core.setup_devices_at(&base) }).await;
                    let _ = this.update(cx, |v, cx| {
                        let Some(s) = v.setup.as_mut().filter(|s| Arc::ptr_eq(&session, &s.session)) else { return };
                        // Ignore a poll that began before a removal finished.
                        if revision != s.pair_revision {
                            return;
                        }
                        let status = Some(got.is_ok());
                        if s.device_read != status {
                            s.device_read = status;
                            cx.notify();
                        }
                        let Ok(mut paired) = got else { return };
                        s.devices_loaded = true;
                        paired.sort_by(|a, b| a.paired.total_cmp(&b.paired));
                        let phones: Vec<_> = paired.iter().filter(|d| d.kind == "phone").cloned().collect();
                        let baseline = s.old_keys.is_none();
                        s.old_keys.get_or_insert_with(|| paired.iter().map(|p| setup_tag(&p.id)).collect());
                        s.old_phones.get_or_insert_with(|| phones.iter().map(|p| setup_tag(&p.id)).collect());
                        let who = |v: &[keys::Device]| {
                            v.iter()
                                .map(|p| {
                                    (
                                        p.id.clone(),
                                        p.name.clone(),
                                        p.kind.clone(),
                                        p.machine.clone(),
                                        p.paired,
                                        p.via.clone(),
                                    )
                                })
                                .collect::<Vec<_>>()
                        };
                        if who(&s.paired) != who(&paired) {
                            s.paired = paired;
                            s.phones = phones;
                            cx.notify();
                        }
                        if baseline {
                            v.remember_setup(cx);
                        }
                    });
                    first = false;
                }
                cx.background_executor().timer(PHONE_EVERY).await;
            }
        })
        .detach();
    }

    /// Looks at this computer again: battery, Python, ports and the kit (the network search was already done).
    fn run_checks(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &mut self.setup else { return };
        if s.shot {
            return;
        }
        s.pass += 1;
        let (pass, session) = (s.pass, s.session.clone());
        s.power = None;
        s.python = None;
        (s.busy, s.who) = (None, vec![]);
        let os = s.os;
        // "Check again" looks for other servers again too: one that was switched off since is no longer in the way.
        if !self.find.started() || (pass > 1 && !self.find.searching()) {
            self.start_search(cx);
        }
        cx.spawn(async move |this, cx| {
            let looked = cx
                .background_executor()
                .spawn(async move {
                    let kit = Kit::find();
                    let busy = hostsetup::busy_ports(&hostsetup::ports(os));
                    let python = if cfg!(windows_kit) && kit.is_none() {
                        Python::Missing("Check free space and Windows Security, then choose Check again.".into())
                    } else {
                        hostsetup::python_for(os, kit.as_ref())
                    };
                    let who = match (&kit, &python) {
                        (Some(k), _) if os != Os::Windows && !busy.is_empty() => match hostsetup::find_python(os) {
                            Python::Found { path, .. } => hostsetup::who_has(k, &path, &busy),
                            _ => vec![],
                        },
                        (Some(k), Python::Found { path, .. }) if !busy.is_empty() => hostsetup::who_has(k, path, &busy),
                        _ => vec![],
                    };
                    (hostsetup::detect_power(), python, busy, kit, hostsetup::server_installed(os), who)
                })
                .await;
            // Long enough to see that each row was looked at.
            cx.background_executor().timer(Duration::from_millis(450)).await;
            let _ = this.update(cx, |v, cx| {
                if let Some(s) = &mut v.setup
                    && s.pass == pass
                    && Arc::ptr_eq(&s.session, &session)
                {
                    (s.power, s.python, s.busy, s.kit) = (Some(looked.0), Some(looked.1), Some(looked.2), looked.3);
                    // Keep unapplied option picks until the options themselves arrive.
                    s.other_ports &= s.busy.as_ref().is_some_and(|ports| !ports.is_empty());
                    s.kit_looked = true;
                    (s.installed, s.who) = (looked.4, looked.5);
                    s.install = Install::new(&hostsetup::plan(s.os, s.hub()));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn facts(&self, s: &Setup) -> Facts {
        Facts {
            power: s.power.clone(),
            python: s.python.clone(),
            busy: s.busy.clone(),
            who: s.who.clone(),
            other_ports: s.other_ports,
            searching: self.find.searching() || !self.find.started(),
            others: self.find.others(),
            // A first link can fail after the local server starts. Let setup repair that same installation.
            here: self.find.here().filter(|_| {
                !(cfg!(windows_kit)
                    && s.installed
                    && std::env::var_os("LOCALAPPDATA").is_some_and(|d| {
                        let base = PathBuf::from(d).join("Switchboard");
                        base.join("first-home.pending").is_file() || base.join("restore-home.link").is_file()
                    }))
            }),
            kit: s.kit.is_some() || !s.kit_looked,
            installed: s.installed,
        }
    }

    /// Runs the kit's installer and follows its lines.
    fn run_install(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &mut self.setup else { return };
        s.turn(Page::Running);
        s.install = Install::new(&hostsetup::plan(s.os, s.hub()));
        (s.heard, s.slow) = (Instant::now(), false);
        (s.installer, s.leaving) = (Installer::default(), None);
        s.before = !s.shot && hostsetup::server_installed(s.os);
        cx.notify();
        if s.shot {
            return;
        }
        let Some(kit) = s.kit.clone() else {
            s.install.line(
                "This copy of Switchboard doesn't include the server. Open the setup guide to install it separately.",
            );
            s.install.finish(false);
            s.turn(Page::Failed);
            return;
        };
        let (prog, mut args) = kit.command(s.os, s.other_ports);
        if !s.before {
            args.push(hostsetup::startup_flag(s.os, s.start_at_login).into());
        }
        let py = match &s.python {
            Some(Python::Found { path, .. }) => Some(path.clone()),
            _ => None,
        };
        let path = hostsetup::install_path(s.os, py.as_deref(), &std::env::var("PATH").unwrap_or_default());
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
        let (tx, rx) = smol::channel::unbounded::<Said>();
        let installer = s.installer.clone();
        let first_install = !s.before && !s.again;
        let spawned = std::thread::Builder::new().name("sb-install".into()).spawn(move || {
            let _kit = kit;
            let mut sealed = None;
            let mut cmd = sb_core::quiet::command(&prog);
            cmd.args(&args)
                .env_remove("SB_DESKTOP_RECEIPT")
                .env_remove("SB_DESKTOP_RECEIPT_VERSION")
                .env("PATH", path)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            if cfg!(windows_kit) {
                cmd.env("SB_GUIDED_HOME", "1");
            }
            if first_install && let Ok(exe) = std::env::current_exe() {
                cmd.env("SB_DESKTOP_RECEIPT", exe).env("SB_DESKTOP_RECEIPT_VERSION", "4");
            }
            if let Some(h) = &home {
                cmd.current_dir(h);
            }
            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    let _ = tx.send_blocking(Said::Line(format!(
                        "The server installer couldn't start. {e} Check that the installer is available and try again."
                    )));
                    let _ = tx.send_blocking(Said::End(false));
                    return;
                }
            };
            installer.runs(Some(child.id()));
            let err = child.stderr.take().map(|e| {
                let tx = tx.clone();
                std::thread::spawn(move || {
                    for l in installer_lines(e) {
                        let _ = tx.send_blocking(Said::Line(l));
                    }
                })
            });
            if let Some(out) = child.stdout.take() {
                for l in installer_lines(out) {
                    if let Some(line) = l.strip_prefix("SB_RECEIPT ") {
                        sealed = serde_json::from_str::<hostsetup::rollback::Receipt>(line).ok();
                        continue;
                    }
                    let _ = tx.send_blocking(Said::Line(l));
                }
            }
            if let Some(h) = err {
                let _ = h.join();
            }
            installer.runs(None);
            let ok = child.wait().is_ok_and(|s| s.success());
            if ok
                && first_install
                && let Some(receipt) = sealed
                && receipt.checked_services()
            {
                let _ = tx.send_blocking(Said::Installed(receipt));
            }
            let _ = tx.send_blocking(Said::End(ok));
        });
        if let Err(e) = spawned {
            s.install.line(&format!(
                "The server installer couldn't start. {e} Check that the installer is available and try again."
            ));
            s.install.finish(false);
            s.turn(Page::Failed);
            return;
        }
        cx.spawn(async move |this, cx| {
            while let Ok(said) = rx.recv().await {
                let end = matches!(said, Said::End(_));
                let gone = this.update(cx, |v, cx| v.installer_said(said, cx)).is_err();
                if gone || end {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let going = this.update(cx, |v, cx| {
                    let Some(s) = v.setup.as_mut().filter(|s| s.page == Page::Running) else { return false };
                    let slow = s.heard.elapsed() >= QUIET;
                    if slow != s.slow {
                        s.slow = slow;
                        cx.notify();
                    }
                    true
                });
                if !going.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    /// The installer runs.
    pub fn setup_installing(&self) -> Option<Installing> {
        let s = self.setup.as_ref().filter(|s| s.page == Page::Running)?;
        if s.leaving.is_some() {
            return Some(Installing::Leaving);
        }
        let command = std::env::var_os("HOME").is_some_and(|h| hostsetup::has_command(std::path::Path::new(&h)));
        Some(Installing::Going { before: s.before, command })
    }

    /// Leaves once the installer has ended, and stops it first where that's possible.
    pub fn leave_install(&mut self, restart: bool, cx: &mut Context<Self>) {
        let Some(s) = self.setup.as_mut().filter(|s| s.page == Page::Running) else { return };
        s.leaving = Some(restart);
        (s.heard, s.slow) = (Instant::now(), false);
        s.installer.stop();
        cx.notify();
    }

    fn installer_said(&mut self, said: Said, cx: &mut Context<Self>) {
        if matches!(said, Said::End(_)) && matches!(self.leave_asked(), Some(Leave::Install { .. })) {
            self.drop_confirm();
        }
        let Some(s) = &mut self.setup else { return };
        (s.heard, s.slow) = (Instant::now(), false);
        match said {
            Said::Line(l) => s.install.line(&l),
            Said::Installed(receipt) => {
                s.undo.insert(0, undo::Change::Install(receipt));
            }
            Said::End(ok) => {
                s.install.finish(ok);
                // One that failed by itself says why instead, and so does one that couldn't put the old server back.
                let stay = s.install.not_back() || !(ok || CAN_STOP);
                let leave = s.leaving.take().filter(|_| !stay);
                if ok {
                    self.app.update(cx, |a, cx| {
                        // Notifications here are optional too. On an app that never had a server they start off.
                        let first = a.settings.saved.servers.is_empty();
                        if first && a.settings.notify.is_none() {
                            a.settings.notify = Some(false);
                        }
                        let port = sb_core::ports::here()[0];
                        a.settings.move_installed_server(port);
                        a.settings.installed_port = Some(port);
                        let connected = a.use_server(&format!("http://localhost:{port}"), cx);
                        if connected.is_ok() && first && !s.before && !s.again {
                            a.first_home_appearance();
                        }
                    });
                    s.base = hostsetup::local_url(); // (the installer may have picked another port)
                    if !s.before {
                        s.connection = sb_core::cache::settings_dir()
                            .and_then(|p| std::fs::read_to_string(p.join(keys::CONNECTION_HINT)).ok())
                            .filter(|v| keys::CONNECTIONS.iter().any(|(id, _, _)| *id == v.as_str()));
                    }
                    s.turn(Page::Home);
                    self.remember_setup(cx);
                    self.watch_phone(cx);
                } else {
                    s.turn(Page::Failed);
                }
                match leave {
                    Some(true) => self.app.update(cx, |a, cx| a.restart_now(cx)),
                    Some(false) => cx.quit(),
                    None => {}
                }
            }
        }
        cx.notify();
    }

    /// The optional settings page: asks the server what there is and what is on.
    fn open_options(&mut self, cx: &mut Context<Self>) {
        self.save_names(cx);
        let Some(s) = &mut self.setup else { return };
        s.turn(Page::Options);
        // Switches that were picked and not saved are still picked.
        if s.choices.as_ref().is_some_and(|c| c.unsaved()) {
            s.opt = 0;
            cx.notify();
            return;
        }
        s.pass += 1;
        (s.choices, s.choices_err, s.saving, s.opt) = (None, None, false, 0);
        cx.notify();
        if s.shot {
            return;
        }
        let (pass, base, session) = (s.pass, s.base.clone(), s.session.clone());
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let got = cx.background_executor().spawn(async move { core.setup_options(&base) }).await;
            let _ = this.update(cx, |v, cx| {
                let here = v.app.read(cx).notify_on();
                if let Some(s) = v.setup.as_mut().filter(|s| s.awaiting_options(&session, pass)) {
                    match got {
                        Ok(d) => s.show_choices(Choices::new(d, here), cx),
                        Err(e) => {
                            s.choices_err = Some(format!(
                                "Couldn't load your settings from the home computer. {e} Check the connection and try \
                                 again, or continue without changing them."
                            ))
                        }
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The next page of optional settings, or after the last one: save.
    fn next_options(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.setup.as_mut().filter(|s| !s.saving) else { return };
        let Some((_, _, n)) = s.opt_page() else { return };
        if s.opt + 1 < n {
            s.opt += 1;
            s.turn(Page::Options);
            cx.notify();
        } else {
            self.save_options(cx);
        }
    }

    fn flip(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(c) = self.setup.as_mut().filter(|s| !s.saving).and_then(|s| s.choices.as_mut()) {
            c.toggle(key);
            cx.notify();
        }
    }

    /// Saves what is picked, all at once, and goes on to the accounts. A save that fails says why and changes nothing.
    fn save_options(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &mut self.setup else { return };
        let Some(c) = s.choices.clone().filter(|_| !s.saving) else { return };
        if s.shot {
            s.turn(Page::Account);
            cx.notify();
            return;
        }
        (s.saving, s.choices_err, s.ticket) = (true, None, Ticket::default());
        let ticket = s.ticket.clone();
        cx.notify();
        let (pass, base, session) = (s.pass, s.base.clone(), s.session.clone());
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let (mut c, body) = (c.clone(), c.body());
            let send = async move { ticket.take().then(|| core.save_setup_options(&base, &body)) };
            // None: setup was closed before it left.
            let Some(res) = cx.background_executor().spawn(send).await else { return };
            let _ = this.update(cx, |v, cx| {
                let Some(s) = v.setup.as_mut().filter(|s| s.owns_save(&session, pass)) else { return };
                s.saving = false;
                match res {
                    Ok(saved) => {
                        let here = v.app.read(cx).notify_on();
                        let changed_here = c.changed(hostsetup::HERE) && here != c.here();
                        if !changed_here {
                            c.restored(hostsetup::HERE, here);
                        }
                        v.app.update(cx, |a, cx| {
                            if changed_here {
                                a.settings.notify = Some(c.here());
                                a.save_settings();
                            }
                            a.load_prefs(|_, _| {}, cx);
                        });
                        if let Some(receipt) = saved.undo_notify {
                            undo::record_notify(&mut s.undo, receipt);
                        }
                        s.turned.retain(|l| c.rows.iter().any(|o| o.on && o.label == *l));
                        s.turned.extend(c.turning_on());
                        for o in &c.rows {
                            let written = undo::acknowledged(&o.key, saved.changed.as_deref(), changed_here);
                            if written && o.key != "notifications" && c.changed(&o.key) {
                                undo::record_switch(&mut s.undo, &o.key, &o.label, o.on);
                            }
                        }
                        c.keep();
                        s.choices = Some(c);
                        if matches!(v.leave_asked(), Some(Leave::Setup(_))) {
                            v.drop_confirm();
                        }
                        v.setup_page(Page::Account, cx)
                    }
                    Err(e) => {
                        s.choices_err = Some(format!(
                            "Couldn't confirm that your settings were saved. {e} Check the connection and try saving \
                             again."
                        ));
                        // The question said it was being saved.
                        if let Some(&Leave::Setup(to)) = v.leave_asked() {
                            v.ask_leave_setup(to, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Gives a page the keyboard when it opens (from render, which has the window). Not under a sheet: that has it.
    pub fn setup_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_setup(cx);
        let free = self.overlay.is_none();
        // Setup closed, and what had the keyboard went with it: the board has it, unless something else took it.
        let closed = std::mem::replace(&mut self.setup_seen, self.setup.is_some()) && self.setup.is_none();
        let now = window.focused(cx).map(|f| f.downgrade());
        if closed && free && (now.is_none() || now == self.focus_seen) {
            window.focus(&self.focus, cx);
        }
        if let Some(s) = self.setup.as_mut().filter(|s| s.fresh && free) {
            s.fresh = false;
            window.focus(&s.focus, cx);
        }
    }

    /// The page that setup's picture is for.
    pub fn setup_page_shown(&self) -> Option<Page> {
        self.setup.as_ref().map(Setup::behind)
    }

    /// What gets the keyboard when nothing in a setup page has it: the page.
    pub fn setup_handle(&self) -> Option<&FocusHandle> {
        self.setup.as_ref().map(|s| &s.focus)
    }

    /// Enter with no control focused: what the page's main button does. The page before the installer runs has no such
    /// default, so that Enter held down on the page before it installs nothing.
    pub fn setup_enter(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.setup else { return };
        if s.saving || s.reset_ask {
            return;
        }
        match s.page {
            Page::Again => self.open_options(cx),
            Page::Intro => self.setup_page(Page::Checks, cx),
            Page::Checks => {
                let list = hostsetup::checks(s.os, &self.facts(s));
                if hostsetup::verdict(&list, s.laptop_yes) == Verdict::Go {
                    self.setup_page(Page::Confirm, cx);
                }
            }
            Page::Confirm | Page::Running => {}
            Page::Failed => self.setup_page(Page::Checks, cx),
            Page::Home => self.setup_page(Page::Connections, cx),
            Page::Connections => {}
            Page::Options if s.choices.is_none() && s.choices_err.is_some() => self.open_options(cx),
            Page::Options => self.next_options(cx),
            Page::Account => self.setup_page(Page::Phone, cx),
            Page::Phone => self.setup_page(Page::Computers, cx),
            Page::Computers => self.setup_page(Page::Chat, cx),
            Page::Chat => self.setup_page(Page::Done, cx),
            Page::Done => self.close_setup(cx),
            Page::SoFar => {
                let from = s.from;
                self.setup_page(from, cx)
            }
        }
    }

    /// Whether the server in use is on another computer, and that computer's name if it's known.
    fn elsewhere(app: &crate::state::AppState, s: &Setup) -> Option<Option<String>> {
        let node = app.keys.node.as_ref();
        if node.is_some_and(|n| n.role == keys::Role::Member) {
            return Some(node.and_then(|n| n.home.as_ref()).map(|h| h.name.clone()));
        }
        (s.again && !keys::loopback_base(&s.base)).then_some(None)
    }

    /// This computer's name in the list of computers.
    fn here_name(app: &crate::state::AppState) -> Option<String> {
        let node = app.keys.node.as_ref().and_then(|n| n.machine.clone());
        let all = &app.snap.machines;
        let known = |n: &String| all.iter().any(|m| m.name == *n);
        node.or_else(|| app.lib_machine.clone().filter(|_| cfg!(target_os = "macos")))
            .filter(known)
            .or_else(|| (all.len() == 1).then(|| all[0].name.clone()))
    }

    /// What the picture shows for a setup page. Everything in it is something the app knows.
    pub fn setup_scene(&self, app: &crate::state::AppState, s: &Setup) -> (sb_scene::Setup, Who) {
        use sb_scene::{Link, Step};
        let page = s.behind();
        let step = match page {
            Page::Again => Step::Open,
            Page::Intro
            | Page::Checks
            | Page::Confirm
            | Page::Running
            | Page::Failed
            | Page::Home
            | Page::Connections => Step::Home,
            Page::Options => Step::Options(s.opt_page().map_or(0, |o| o.0)),
            Page::Account => Step::Account,
            Page::Phone => Step::Phone,
            Page::Computers => Step::Computers,
            Page::Chat => Step::Chat,
            Page::Done | Page::SoFar => Step::Done,
        };
        let far = Self::elsewhere(app, s);
        // The server in use answers. An error is the last thing it, or the way to it, said.
        let server = match () {
            _ if s.shot => Link::On,
            _ if app.error.is_some() => Link::Failed,
            _ if app.live => Link::On,
            _ => Link::Working(0.),
        };
        let here = match page {
            Page::Intro | Page::Checks | Page::Confirm => Link::Off,
            Page::Running if s.slow => Link::Stalled(s.part()),
            Page::Running => Link::Working(s.part()),
            Page::Failed => Link::Failed,
            _ if far.is_none() => server,
            _ => Link::On,
        };
        let host = if far.is_some() { server } else { Link::Off };
        let mut who = Who { host: far.clone().flatten(), ..Default::default() };
        let mut now = sb_scene::Setup { step, here, host, ..Default::default() };
        now.flags = setupscene::flags(s.choices.as_ref());
        now.hot = s.over.as_deref().or(s.at.as_deref()).and_then(setupscene::sign);
        if matches!(page, Page::Intro | Page::Checks | Page::Confirm | Page::Running | Page::Failed) {
            return (now, who);
        }
        let here = Self::here_name(app).unwrap_or_default();
        for agent in SIGN_IN {
            let all = Self::accounts_here(app, agent);
            if all.is_empty() {
                now.accounts.push(sb_scene::Account::Off);
                who.accounts.push(agent.name().into());
            }
            for (a, st) in all {
                now.accounts.push(match () {
                    _ if app.sign_in_waiting(&here, &a.id) => sb_scene::Account::Waiting,
                    _ if Self::ready(&a, &st) => sb_scene::Account::On,
                    _ => sb_scene::Account::Off,
                });
                who.accounts.push(if a.default { agent.name().into() } else { a.name });
            }
        }
        for (agent, house) in Self::acp_houses(app) {
            now.accounts.push(house);
            who.accounts.push(agent.name().into());
        }
        let mine = Self::here_name(app);
        let home = who.host.as_ref().map(|h| h.to_lowercase());
        let others = app
            .snap
            .machines
            .iter()
            .filter(|m| mine.is_some() && Some(&m.name) != mine.as_ref() && Some(m.name.to_lowercase()) != home)
            .skip(usize::from(far.is_some() && home.is_none()));
        let others = others.map(|m| {
            let kind = match m.form.as_deref() {
                Some("laptop") => sb_scene::Kind::Laptop,
                Some("server") => sb_scene::Kind::Server,
                _ => sb_scene::Kind::Desktop,
            };
            (format!("computer {}", m.name), m.label.clone(), kind)
        });
        let phones = s.phones.iter().map(|p| (format!("phone {}", p.id), p.name.clone(), sb_scene::Kind::Phone));
        setupscene::connect(&mut now, &mut who, others.chain(phones).collect());
        let last = app.snap.sessions().into_iter().next();
        // The ship lies right in front of the houses, so it stays out where those are what the page is about.
        now.chat = last.is_some() && page != Page::Account;
        who.chat = last.map(|x| x.title.clone()).filter(|x| !x.is_empty());
        (now, who)
    }

    /// Setup, in the window's place for the board.
    pub fn setup_view(&self, c: &Ctx, s: &Setup) -> AnyElement {
        let t = c.t;
        let strip = match s.page {
            Page::Again => self.setup_again(c, s),
            Page::Intro => self.setup_intro(c, s),
            Page::Checks => self.setup_checks(c, s),
            Page::Confirm => self.setup_confirm(c, s),
            Page::Running | Page::Failed => self.setup_running(c, s),
            Page::Home => self.setup_home(c, s),
            Page::Connections => self.setup_connections(c, s),
            Page::Options => self.setup_options(c, s),
            Page::Account => self.setup_account(c, s),
            Page::Phone => self.setup_phone(c, s),
            Page::Computers => self.setup_computers(c, s),
            Page::Chat => self.setup_chat(c, s),
            Page::Done => self.setup_done(c, s),
            Page::SoFar => self.setup_so_far(c, s),
        };
        let mut over = vec![];
        if s.page == Page::Options
            && let (Some(ch), Some((_, rows, _))) = (&s.choices, s.opt_page())
            && let Some(at) = self.picture.as_ref().and_then(|p| p.read(c.cx).flags_at())
        {
            let flags = rows.into_iter().map(|i| &ch.rows[i]).filter(|o| setupscene::has_flag(&o.key));
            for (option, [from, to]) in flags.zip(at) {
                let key = option.key.clone();
                let on = key.clone();
                let hit = div()
                    .id(gpui::ElementId::from(format!("flag-{key}")))
                    .role(gpui::Role::Switch)
                    .aria_label(option.label.clone())
                    .aria_toggled(if option.on { Toggled::True } else { Toggled::False })
                    .absolute()
                    .top_0()
                    .h_full()
                    .left(relative(from))
                    .w(relative(to - from))
                    .cursor_pointer()
                    .on_hover(c.cx.listener(move |this, h: &bool, _, cx| this.look_at(&on, *h, cx)))
                    .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| this.flip(&key, cx)));
                over.push(hit.into_any_element());
            }
        }
        if s.page != Page::Running {
            let x = ui::icon_btn(&t, "setup-close", "x", 30.)
                .occlude()
                .bg(t.panel2)
                .shadow(vec![Theme::ring(t.line2)])
                .role(Role::Button)
                .aria_label("Close setup")
                .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| this.close_setup(cx)));
            // Once the server runs there may be something to undo.
            let early = [Page::Again, Page::Intro, Page::Checks, Page::Confirm, Page::Failed, Page::SoFar];
            let done = (!early.contains(&s.page) || (!s.undo.is_empty() && s.page != Page::SoFar)).then(|| {
                named(ui::line_btn(&t, "setup-sofar", 30.).px(px(12.)).bg(t.panel2).occlude(), "Stop or undo").on_click(
                    c.cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(s) = this.setup.as_mut().filter(|s| !s.saving) {
                            s.from = s.page;
                            this.setup_page(Page::SoFar, cx);
                        }
                    }),
                )
            });
            let row = div().absolute().top(px(12.)).right(px(12.)).flex().items_center().gap(px(8.));
            let reset = named(
                ui::line_btn(&t, "setup-reset", 30.).bg(t.panel2).occlude(),
                if s.reset_ask { "Clear choices" } else { "Start over" },
            )
            .on_click(c.cx.listener(|v, _: &ClickEvent, _, cx| {
                let Some(old) = v.setup.as_mut().filter(|s| !s.saving && !s.connecting && s.dropping.is_none()) else {
                    return;
                };
                if !old.reset_ask {
                    old.reset_ask = true;
                    cx.notify();
                    return;
                }
                old.clear_choices();
                let page = if old.again {
                    Page::Again
                } else if hostsetup::server_installed(old.os)
                    && !matches!(old.page, Page::Intro | Page::Checks | Page::Confirm | Page::Failed)
                {
                    Page::Home
                } else {
                    Page::Intro
                };
                old.turn(page);
                v.remember_setup(cx);
                cx.notify();
            }));
            if s.reset_ask {
                over.push(
                    div()
                        .absolute()
                        .top(px(52.))
                        .right(px(12.))
                        .w(px(300.))
                        .bg(t.panel)
                        .p(px(12.))
                        .child(ui::wrap("Clear unfinished choices? Installed programs, chats and saved changes stay."))
                        .child(side_btn(&t, "cancel-reset", "Cancel").on_click(c.cx.listener(
                            |v, _: &ClickEvent, _, cx| {
                                if let Some(s) = &mut v.setup {
                                    s.reset_ask = false;
                                }
                                cx.notify();
                            },
                        )))
                        .into_any_element(),
                );
            }
            over.push(row.children(done).child(reset).child(x).into_any_element());
        }
        self.scene_screen(c, strip, Held { focus: Some(&s.focus), scroll: Some(&s.scroll), over })
    }

    /// A button that goes to another page.
    fn to(&self, c: &Ctx, id: &'static str, label: &str, page: Page, main: bool) -> AnyElement {
        let b = if main { main_btn(&c.t, id, label.to_string()) } else { side_btn(&c.t, id, label.to_string()) };
        b.on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| this.setup_page(page, cx))).into_any_element()
    }

    /// Back, to the page before.
    fn back(&self, c: &Ctx, s: &Setup) -> AnyElement {
        let page = s.page;
        side_btn(&c.t, "setup-back", "Back")
            .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| match page {
                Page::Connections => this.setup_page(Page::Home, cx),
                Page::Options => match this.setup.as_mut().filter(|s| !s.saving) {
                    Some(s) if s.opt > 0 => {
                        s.opt -= 1;
                        s.turn(Page::Options);
                        cx.notify();
                    }
                    Some(s) => {
                        let first = if s.again { Page::Again } else { Page::Connections };
                        this.setup_page(first, cx)
                    }
                    None => {}
                },
                // The settings weren't loaded, or that failed.
                Page::Account if this.setup.as_ref().is_some_and(|s| s.choices.is_none()) => this.open_options(cx),
                Page::Account => this.setup_page(Page::Options, cx),
                Page::Phone => this.setup_page(Page::Account, cx),
                Page::Computers => this.setup_page(Page::Phone, cx),
                Page::Chat => this.setup_page(Page::Computers, cx),
                Page::Done => this.setup_page(Page::Chat, cx),
                _ => this.setup_page(Page::Intro, cx),
            }))
            .into_any_element()
    }

    /// The pointer came to, or left, a setting's switch or its flag.
    fn look_at(&mut self, key: &str, over: bool, cx: &mut Context<Self>) {
        let Some(s) = &mut self.setup else { return };
        if over {
            s.over = Some(key.into());
        } else if s.over.as_deref() == Some(key) {
            s.over = None;
        }
        cx.notify();
    }

    fn setup_again(&self, c: &Ctx, _s: &Setup) -> Strip {
        let t = c.t;
        Strip {
            title: "Review your setup".into(),
            sub: "Review your optional settings, accounts, phones and computers. Your existing setup stays in place \
                  unless you change it."
                .into(),
            buttons: vec![
                side_btn(&t, "setup-notnow", "Close")
                    .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| this.close_setup(cx)))
                    .into_any_element(),
                main_btn(&t, "setup-start", "Review optional settings")
                    .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| this.open_options(cx)))
                    .into_any_element(),
            ],
            ..Default::default()
        }
    }

    fn setup_intro(&self, c: &Ctx, s: &Setup) -> Strip {
        let t = c.t;
        let this = s.os.this_one();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(point(
                &t,
                "One board for all your devices",
                format!(
                    "{} keeps the list of your computers and coding chats. You can see them from your other computers \
                     and phones.",
                    capital(this)
                ),
            ))
            .child(point(
                &t,
                "Keep this computer awake",
                "If it sleeps or shuts down, your other devices can't reach Switchboard until it wakes up.",
            ))
            .child(point(
                &t,
                "You run the server",
                "Your devices can connect over your network or Tailscale. You don't need a Switchboard account.",
            ));
        Strip {
            title: format!("Make {this} your home computer?"),
            sub: "Your home computer runs the Switchboard server. Your other computers and phones connect to it."
                .into(),
            body: Some(body.into_any_element()),
            buttons: vec![
                side_btn(&t, "setup-notnow", "Close setup")
                    .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| this.close_setup(cx)))
                    .into_any_element(),
                self.to(c, "setup-check", &format!("Check {this}"), Page::Checks, true),
            ],
            ..Default::default()
        }
    }

    fn setup_checks(&self, c: &Ctx, s: &Setup) -> Strip {
        let t = c.t;
        let list = hostsetup::checks(s.os, &self.facts(s));
        let verdict = hostsetup::verdict(&list, s.laptop_yes);
        let rows = list.iter().enumerate().map(|(i, ch)| self.check_row(c, s, ch, i));
        let hint = match verdict {
            Verdict::Blocked => Some("Fix the problems marked above, then choose Check again.".to_string()),
            Verdict::NeedsYes => Some("Decide whether to use this laptop anyway.".to_string()),
            Verdict::Checking | Verdict::Go => None,
        };
        let mut buttons = vec![self.to(c, "setup-back1", "Back", Page::Intro, false)];
        if verdict == Verdict::Blocked {
            buttons.push(self.to(c, "setup-recheck", "Check again", Page::Checks, true));
        } else {
            let go = verdict == Verdict::Go;
            let next = main_btn(&t, "setup-next", "Review server setup")
                .when(!go, |b| b.opacity(0.45).cursor_default().aria_description("Finish the checks first"))
                .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if go {
                        this.setup_page(Page::Confirm, cx);
                    }
                }));
            buttons.push(next.into_any_element());
        }
        Strip {
            title: format!("Checking {}", s.os.this_one()),
            sub: "Switchboard is checking whether this computer can run the server.".into(),
            wide: true,
            hint,
            body: Some(card(&t).overflow_hidden().children(rows).into_any_element()),
            buttons,
        }
    }

    fn check_row(&self, c: &Ctx, s: &Setup, ch: &Check, i: usize) -> AnyElement {
        let t = c.t;
        let cx = c.cx;
        let mark = match ch.mark {
            Mark::Wait => crate::setupscene::busy(c.cx, gpui::ElementId::from(format!("chk-spin-{i}")), 16., t.dim),
            Mark::Ok => badge(t.warm, "check"),
            Mark::Warn => badge(t.cold, "warn"),
            Mark::Bad => badge(t.bad, "x"),
        };
        let laptop_warn = ch.key == Key::Laptop && ch.mark == Mark::Warn;
        let yes = s.laptop_yes;
        let fix: Option<AnyElement> = match (ch.key, ch.mark) {
            (Key::Python, Mark::Bad) if s.os == Os::Mac && matches!(s.python, Some(Python::Missing(_))) => Some(
                ui::line_btn(&t, "setup-clt", 28.)
                    .px(px(12.))
                    .aria_label("Open Apple's command line tools installer")
                    .child("Open Apple's command line tools installer")
                    .on_click(cx.listener(|_, _: &ClickEvent, _, _| {
                        // Apple's own installer asks first; nothing is installed without the user's yes there.
                        if !cfg!(feature = "shots") {
                            let _ = std::process::Command::new("/usr/bin/xcode-select").arg("--install").spawn();
                        }
                    }))
                    .into_any_element(),
            ),
            (Key::Others, Mark::Bad) => self.find.here().map(|h| {
                let url = h.url.clone();
                ui::line_btn(&t, "setup-use-here", 28.)
                    .px(px(12.))
                    .aria_label("Use this server")
                    .child("Use this server")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.setup = None;
                        this.use_found(&url, cx);
                    }))
                    .into_any_element()
            }),
            (Key::Ports, Mark::Bad) => Some(
                ui::line_btn(&t, "setup-other-ports", 28.)
                    .px(px(12.))
                    .child(format!("Use {}", hostsetup::other_ports_words(s.busy.as_ref().map_or(1, Vec::len))))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(s) = &mut this.setup {
                            s.other_ports = true;
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            ),
            (Key::Kit, _) => Some(
                ui::link(&t, "setup-guide", "Open the setup guide")
                    .text_size(crate::ui::font(12.5))
                    .on_click(|_: &ClickEvent, _, cx| crate::state::open_link(cx, &ui::install_guide()))
                    .into_any_element(),
            ),
            _ => None,
        };
        div()
            .px(px(14.))
            .py(px(12.))
            .flex()
            .items_start()
            .gap(px(12.))
            .when(i > 0, |d| d.border_t_1().border_color(t.line))
            .when(laptop_warn, |d| d.bg(t.cold.alpha(if t.dark { 0.08 } else { 0.07 })))
            .child(div().flex_none().pt(px(1.)).child(mark))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        ui::wrap(ch.title.clone())
                            .text_size(crate::ui::font(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if ch.mark == Mark::Wait { t.dim } else { t.ink }),
                    )
                    .when(!ch.detail.is_empty(), |d| {
                        d.child(
                            ui::wrap(ch.detail.clone())
                                .text_size(crate::ui::font(12.))
                                .line_height(relative(1.45))
                                .text_color(t.dim),
                        )
                    })
                    .when(laptop_warn, |d| {
                        d.child(
                            div().mt(px(6.)).flex().child(
                                ui::check_chip(&t, "setup-laptop-yes", yes, false, "laptop", "Use this laptop anyway")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        if let Some(s) = &mut this.setup {
                                            s.laptop_yes = !s.laptop_yes;
                                        }
                                        cx.notify();
                                    })),
                            ),
                        )
                    })
                    .children(fix.map(|f| div().mt(px(6.)).flex().child(f))),
            )
            .into_any_element()
    }

    fn setup_confirm(&self, c: &Ctx, s: &Setup) -> Strip {
        let t = c.t;
        let this = s.os.this_one();
        let hub = s.hub();
        let item = |ic: &str, text: String| {
            div()
                .flex()
                .items_start()
                .gap(px(10.))
                .child(div().flex_none().pt(px(2.)).child(ui::icon(ic, 13., t.dim)))
                .child(
                    ui::wrap(text)
                        .flex_1()
                        .text_size(crate::ui::font(13.))
                        .line_height(relative(1.45))
                        .text_color(t.ink2),
                )
        };
        let had = s.installed || s.again;
        let services = if had {
            "The server starts now. Your existing sign-in startup choice stays the same."
        } else if s.start_at_login {
            "The server starts now and every time you sign in."
        } else {
            "After restarting this computer, start the server yourself."
        };
        let location = install_location(s.os, windows_base().as_deref());
        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(item("folder", location))
            .when(s.os == Os::Windows, |d| {
                d.child(item(
                    "info",
                    "Only on your home network, go to Windows Settings > Network & internet > your network > Private network. \
                     Then allow the apps on Private only when Windows Firewall asks. You can decline to use this PC alone."
                        .into(),
                ))
            })
            .child(item("relaunch", services.into()))
            .when(!had, |d| {
                let label = if s.start_at_login { "Start at login: On" } else { "Start at login: Off" };
                d.child(side_btn(&t, "setup-start-login", label).on_click(c.cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        if let Some(setup) = &mut this.setup {
                            setup.start_at_login = !setup.start_at_login;
                            cx.notify();
                        }
                    },
                )))
            })
            .child(if hub {
                item(
                    "term",
                    "Setup includes the hub. It lets you open terminals and connect computers with a code.".into(),
                )
            } else {
                item(
                    "info",
                    "This copy doesn't include the hub. Terminals and connection codes won't be available. You can add \
                     computers over SSH. Run setup from a full copy of Switchboard to add the hub later."
                        .into(),
                )
            })
            .child(item(
                "globe",
                format!(
                    "The server will listen on ports {}.",
                    hostsetup::ports_words(
                        &hostsetup::ports(s.os),
                        s.busy.as_deref().filter(|_| s.other_ports).unwrap_or(&[])
                    )
                ),
            ));
        Strip {
            title: format!("Set up the server on {this}"),
            sub: "Setup usually takes about a minute.".into(),
            body: Some(body.into_any_element()),
            buttons: vec![
                self.to(c, "setup-back2", "Back", Page::Checks, false),
                main_btn(&t, "setup-run", "Install and start server")
                    .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| this.run_install(cx)))
                    .into_any_element(),
            ],
            ..Default::default()
        }
    }

    fn setup_running(&self, c: &Ctx, s: &Setup) -> Strip {
        let t = c.t;
        let failed = s.page == Page::Failed;
        let steps = s.install.steps.iter().enumerate().map(|(i, st)| {
            let lead: AnyElement = match st.state {
                StepState::Todo => div()
                    .size(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().size(px(6.)).rounded_full().bg(t.line2))
                    .into_any_element(),
                StepState::Now => {
                    crate::setupscene::busy(c.cx, gpui::ElementId::from(format!("step-spin-{i}")), 16., t.accent)
                }
                StepState::Done => badge(t.warm, "check"),
                StepState::Failed => badge(t.bad, "x"),
            };
            let status = match st.state {
                StepState::Todo => "Waiting",
                StepState::Now => "In progress",
                StepState::Done => "Done",
                StepState::Failed => "Failed",
            };
            div()
                .id(("install-step", i))
                .role(Role::Group)
                .aria_label(status)
                .flex()
                .items_center()
                .gap(px(12.))
                .child(lead)
                .child(
                    ui::wrap(st.title.clone())
                        .flex_1()
                        .text_size(crate::ui::font(13.))
                        .when(st.state == StepState::Now, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .text_color(match st.state {
                            StepState::Todo => t.dim,
                            StepState::Failed => t.bad,
                            _ => t.ink,
                        }),
                )
        });
        let tail = s.install.tail();
        let shown: Vec<String> = if failed {
            // The step lines are the list above; what the installer said under them is what helps.
            let said: Vec<&String> = tail.iter().filter(|l| !l.starts_with("== ")).collect();
            said[said.len().saturating_sub(8)..].iter().map(|l| l.to_string()).collect()
        } else {
            tail.iter().rev().find(|l| !l.starts_with("== ")).cloned().into_iter().collect()
        };
        let log = (!shown.is_empty()).then(|| {
            div()
                .px(px(12.))
                .py(px(10.))
                .rounded(px(ui::R_CTRL))
                .bg(t.bg2)
                .border_1()
                .border_color(if failed { t.bad.alpha(0.35) } else { t.line })
                .flex()
                .flex_col()
                .gap(px(2.))
                .font_family(NUM)
                .text_size(crate::ui::font(11.5))
                .text_color(if failed { t.ink2 } else { t.dim })
                .children(shown.into_iter().map(ui::wrap))
        });
        let (title, sub) = if failed {
            // The last step is starting it.
            let start = s.install.steps.last().is_some_and(|x| x.state == StepState::Failed);
            if s.install.not_back() {
                (
                    "The previous server couldn't be restored".into(),
                    "Run setup again. The installer will try to restore your previous server before installing \
                     anything else.",
                )
            } else {
                let title = if start { "The server didn't start" } else { "Setup didn't finish" };
                (
                    title.into(),
                    "Check the installer details below. Fix the problem, then check this computer again. You can copy \
                     the details if you need help.",
                )
            }
        } else if s.leaving.is_some() && CAN_STOP {
            ("Stopping setup".into(), "Switchboard will close when setup stops.")
        } else if s.leaving.is_some() {
            (format!("Setting up {}", s.os.this_one()), "Switchboard will close when setup finishes.")
        } else if s.slow {
            (
                format!("Setting up {}", s.os.this_one()),
                "Setup is taking longer than usual. Keep Switchboard open while you wait.",
            )
        } else {
            (format!("Setting up {}", s.os.this_one()), "This usually takes about a minute. Keep Switchboard open.")
        };
        let mut buttons = vec![];
        if failed {
            let copy = side_btn(&t, "setup-fail-copy", "Copy details").on_click(c.cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    let said = this.setup.as_ref().map(|s| s.install.tail().join("\n")).unwrap_or_default();
                    crate::state::copy_text(cx, said);
                    this.app.update(cx, |a, cx| a.toast("Copied", None, false, cx));
                },
            ));
            buttons = vec![
                self.back(c, s),
                copy.into_any_element(),
                self.to(c, "setup-retry", "Check this computer again", Page::Checks, true),
            ];
        }
        let spoken = setupscene::install_status(&s.install).map(|line| ui::spoken("install-progress", line));
        let body = div().flex().flex_col().gap(px(14.)).children(spoken).map(|d| {
            let steps = div().flex().flex_col().gap(px(8.)).children(steps);
            // What went wrong comes first: a small window shows only the top.
            if failed { d.children(log).child(steps) } else { d.child(steps).children(log) }
        });
        Strip { title, sub: sub.into(), body: Some(body.into_any_element()), buttons, ..Default::default() }
    }

    fn setup_options(&self, c: &Ctx, s: &Setup) -> Strip {
        let t = c.t;
        let cx = c.cx;
        let err = s.choices_err.clone().map(|e| ui::wrap(e).text_size(crate::ui::font(13.)).text_color(t.bad));
        let mut strip = Strip {
            title: "Optional settings".into(),
            sub: "Choose what Switchboard can do. Each setting explains what it sends, who receives it and whether it \
                  uses your plan. Your changes take effect when you save."
                .into(),
            wide: true,
            ..Default::default()
        };
        let (Some(ch), Some((_, on_page, pages))) = (&s.choices, s.opt_page()) else {
            if err.is_some() {
                strip.buttons = vec![
                    self.back(c, s),
                    self.to(c, "setup-opt-skip", "Continue without changes", Page::Account, false),
                    main_btn(&t, "setup-opt-again", "Reload settings")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_options(cx)))
                        .into_any_element(),
                ];
                strip.body = err.map(|e| e.into_any_element());
            } else {
                strip.buttons.push(self.back(c, s));
                strip.body = Some(ui::loading(&t, "setup-opt-load", "Loading your settings").into_any_element());
            }
            return strip;
        };
        let narrow = stack_options(self.win_w, ui::text_scale(c.app.settings.ui_text_scale), on_page.len());
        let cols = on_page.iter().filter_map(|&i| Some((&ch.rows[i], s.rows.get(i)?))).map(|(o, focus)| {
            let key = o.key.clone();
            let on = o.key.clone();
            let usage = if o.usage.is_empty() { "Uses none of your plan." } else { o.usage.as_str() };
            let sw = ui::switch(&t, gpui::ElementId::from(format!("setup-opt-{key}")), o.on, false)
                .track_focus(focus)
                .role(Role::Switch)
                .aria_label(o.label.clone())
                .aria_description(format!("{} {} {usage}", o.does, o.sends))
                .aria_toggled(if o.on { Toggled::True } else { Toggled::False })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.flip(&key, cx)));
            div()
                .id(gpui::ElementId::from(format!("setup-col-{on}")))
                .on_hover(cx.listener(move |this, h: &bool, _, cx| this.look_at(&on, *h, cx)))
                .min_w_0()
                .flex()
                .when(narrow, |d| d.w_full().gap(px(14.)))
                .when(!narrow, |d| d.flex_1().flex_col().gap(px(10.)))
                .child(sw)
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            ui::wrap(o.label.clone())
                                .text_size(crate::ui::font(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.ink),
                        )
                        .child(
                            ui::wrap(format!("{} {}", o.does, o.sends))
                                .text_size(crate::ui::font(12.5))
                                .line_height(relative(1.45))
                                .text_color(t.ink2),
                        )
                        .child(ui::wrap(usage.to_string()).text_size(crate::ui::font(12.)).text_color(t.dim)),
                )
        });
        let rows = div()
            .flex()
            .when(narrow, |d| d.flex_col().gap(px(14.)))
            .when(!narrow, |d| d.items_start().gap(px(28.)))
            .children(cols);
        strip.body = Some(div().flex().flex_col().gap(px(12.)).child(rows).children(err).into_any_element());
        let last = s.opt + 1 >= pages;
        let on = ch.rows.iter().filter(|o| o.on).count();
        let on = match on {
            0 => "All settings off.".into(),
            1 => "1 setting on.".into(),
            n => format!("{n} settings on."),
        };
        strip.hint = Some(format!("Page {} of {pages}. {on}", s.opt + 1));
        if ch.any() && last {
            let none = side_btn(&t, "setup-opt-none", "Turn off all settings").on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    if let Some(c) = this.setup.as_mut().filter(|s| !s.saving).and_then(|s| s.choices.as_mut()) {
                        c.all_off();
                        cx.notify();
                    }
                },
            ));
            strip.buttons.push(none.into_any_element());
        }
        strip.buttons.insert(0, self.back(c, s));
        let label = match (last, ch.any()) {
            (false, _) => "Next",
            (true, true) => "Save and continue",
            (true, false) => "Save with all settings off",
        };
        let next = main_btn(&t, "setup-opt-save", label)
            .when(s.saving, |b| b.opacity(0.6))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.next_options(cx)));
        strip.buttons.push(next.into_any_element());
        strip
    }

    fn setup_chat(&self, c: &Ctx, s: &Setup) -> Strip {
        let t = c.t;
        let done = !c.app.snap.sessions().is_empty();
        let new = side_btn(&t, "setup-chat-new", "New chat")
            .on_click(c.cx.listener(|this, _: &ClickEvent, window, cx| this.open_new(None, window, cx)));
        Strip {
            title: if done { "Your chats are on the board" } else { "Start your first chat" }.into(),
            sub: "Choose a computer, a folder and an agent. Describe what you want done. The chat will appear on the \
                  board."
                .into(),
            buttons: vec![
                self.back(c, s),
                new.into_any_element(),
                self.to(
                    c,
                    "setup-chat-next",
                    if done { "Review setup" } else { "Skip the first chat" },
                    Page::Done,
                    true,
                ),
            ],
            ..Default::default()
        }
    }

    fn setup_done(&self, c: &Ctx, s: &Setup) -> Strip {
        let t = c.t;
        let this = s.os.this_one();
        let far = Self::elsewhere(c.app, s).is_some();
        let (awake, btn) = hostsetup::awake_tip(s.os, s.laptop());
        let col = |title: &str, body: String, action: Option<AnyElement>| {
            div()
                .flex_1()
                .min_w(px(220.))
                .flex()
                .flex_col()
                .items_start()
                .gap(px(4.))
                .child(point(&t, title, body))
                .children(action.map(|a| div().mt(px(6.)).child(a)))
        };
        let open = btn.map(|(label, url)| {
            named(ui::line_btn(&t, "setup-energy", 30.).px(px(12.)), label)
                .on_click(move |_: &ClickEvent, _, cx| crate::state::open_link(cx, url))
                .into_any_element()
        });
        let cols = div().flex().flex_wrap().items_start().gap(px(28.));
        // What this computer has to do as the server, when it is the server.
        let cols = cols.when(!far, |d| {
            let login = (!s.again).then(|| {
                let note = if s.before {
                    "Your existing choice was kept.".to_string()
                } else if s.start_at_login && !s.install.by_hand {
                    "On. The server starts when you sign in.".to_string()
                } else {
                    format!("Off. {}", restart_tip(s.os, windows_base().as_deref()))
                };
                col("Starting at login", note, None)
            });
            d.child(col("Keep the home computer awake", awake, open)).children(login)
        });
        let mut there: Vec<String> = Self::others(c.app)
            .into_iter()
            .map(|(_, label, on)| if on { label } else { format!("{label} (offline)") })
            .collect();
        there.extend(s.phones.iter().map(|p| p.name.clone()));
        let mut accounts: Vec<String> = SIGN_IN
            .into_iter()
            .flat_map(|a| Self::accounts_here(c.app, a))
            .filter(|(a, st)| Self::ready(a, st))
            .map(|(a, _)| if a.default { a.agent.name().into() } else { format!("{} ({})", a.name, a.agent.name()) })
            .collect();
        accounts.extend(Self::acp_here(c.app).iter().filter(|a| a.counts()).map(|a| a.agent.name().into()));
        let or = |v: Vec<String>, none: &str| if v.is_empty() { none.into() } else { hostsetup::and_list(&v) };
        let notice = if s.shot { None } else { lists::device_notice(s.device_read, s.devices_loaded) };
        let devices = match notice {
            Some(note) if there.is_empty() => note.to_string(),
            Some(note) => format!("{}. {note}", hostsetup::and_list(&there)),
            None => format!("{}.", or(there, "No other devices")),
        };
        let mut has = vec![
            col("Your devices", format!("{devices} Manage them in Settings > Devices."), None),
            col(
                "Ready to use",
                format!(
                    "{}. Manage accounts in Accounts and agents in Settings > Computers.",
                    or(accounts, "No agents ready")
                ),
                None,
            ),
        ];
        if let Some(said) = s.choices.as_ref().map(|ch| ch.summary()).or_else(|| s.choices_err.clone()) {
            has.push(col("Optional settings", said, None));
        }
        let cols = div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(div().flex().flex_wrap().items_start().gap(px(28.)).children(has))
            .when(!far, |d| d.child(cols));
        Strip {
            title: if far || s.again {
                "Setup complete".into()
            } else {
                format!("{} is your home computer", capital(this))
            },
            sub: "You can run setup again from Settings > Server.".into(),
            wide: true,
            body: Some(cols.into_any_element()),
            buttons: vec![
                self.back(c, s),
                main_btn(&t, "setup-done", "Open the board")
                    .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| this.close_setup(cx)))
                    .into_any_element(),
            ],
            ..Default::default()
        }
    }

    /// `shots` states for setup: SB_SHOT=setup=<again|intro|checking|checks|laptop|laptopyes|blocked|confirm|nohub|
    /// running|failed|home|options|options2|options3|account|phone|phones|computers|chat|done|donelaptop|sofar>.
    pub fn shot_setup(&mut self, what: &str, cx: &mut Context<Self>) {
        self.find_shot = true;
        let run = self.find.start();
        self.find.finish(run, None);
        let mut s = Setup::new(cx);
        s.shot = true;
        s.kit_looked = true;
        s.kit = Some(Kit::new(PathBuf::from("/Applications/Switchboard.app/Contents/Resources/server-kit")));
        let good = |s: &mut Setup| {
            s.power = Some(Power::Desktop);
            s.python = Some(Python::Found { path: "/usr/bin/python3".into(), version: "3.9.6".into() });
            s.busy = Some(vec![]);
        };
        let laptop = Power::Laptop("It has a built-in battery.".into());
        match what {
            "checking" => s.page = Page::Checks,
            "checks" => {
                good(&mut s);
                s.page = Page::Checks;
            }
            "laptop" | "laptopyes" => {
                good(&mut s);
                s.power = Some(laptop.clone());
                s.laptop_yes = what == "laptopyes";
                s.page = Page::Checks;
            }
            "otherports" => {
                good(&mut s);
                (s.busy, s.other_ports, s.page) = (Some(vec![8131]), true, Page::Checks);
            }
            "blocked" => {
                good(&mut s);
                s.python = Some(Python::Missing(
                    "Python 3 comes with Apple's command line tools, which aren't installed yet.".into(),
                ));
                (s.busy, s.who) = (Some(vec![8131]), vec!["nginx already uses port 8131.".into()]);
                let run = self.find.start();
                self.find.add(run, "studio1", "http://studio1.local:8130");
                self.find.finish(run, None);
                s.page = Page::Checks;
            }
            "confirm" | "nohub" => {
                good(&mut s);
                s.page = Page::Confirm;
            }
            "running" => {
                good(&mut s);
                s.page = Page::Running;
            }
            "failed" => {
                good(&mut s);
                s.page = Page::Failed;
            }
            "again" => (s.again, s.page) = (true, Page::Again),
            "home" => s.page = Page::Home,
            "sofar" => (s.page, s.from) = (Page::SoFar, Page::Chat),
            "account" => s.page = Page::Account,
            "phone" => s.page = Page::Phone,
            "phones" => s.page = Page::Phone,
            "computers" => s.page = Page::Computers,
            "chat" => s.page = Page::Chat,
            "options" | "options2" | "options3" => {
                good(&mut s);
                let row = |key: &str, label: &str, does: &str, sends: &str, usage: &str| sb_core::api::ApiSetupOption {
                    key: key.into(),
                    label: label.into(),
                    does: does.into(),
                    sends: sends.into(),
                    usage: usage.into(),
                    ..Default::default()
                };
                let options = vec![
                    row(
                        "ai_chat_names",
                        "Name new chats",
                        "Names a new chat from its first message.",
                        "That message goes to Claude.",
                        "Uses your Claude plan.",
                    ),
                    row(
                        "ai_auto_machine",
                        "Let Claude pick for Auto",
                        "Picks a computer for tasks you send to Auto.",
                        "The task and the folder you picked go to Claude, with what it can choose from: each \
                         computer's name, system, processor, graphics card, total and free memory, tools, connected \
                         phones, repo folders, how many chats are working on it, and what you wrote that it can do.",
                        "Uses your Claude plan.",
                    ),
                    row(
                        "setup_subagent_rule",
                        "Subagent model rule",
                        "Tells Claude which model to give its subagents: Haiku for single lookups, Sonnet for search and \
                         reading, and the default model for design and code.",
                        "Adds a short rule to ~/.claude/CLAUDE.md on each computer.",
                        "",
                    ),
                    row(
                        "setup_explore_agent",
                        "Explore agent on Sonnet",
                        "Runs the Explore agent on Sonnet, and only lets it read.",
                        "Writes ~/.claude/agents/Explore.md on each computer. If you wrote your own, it's left alone.",
                        "",
                    ),
                ];
                s.show_choices(
                    Choices::new(sb_core::api::ApiSetupOptions { options, ..Default::default() }, false),
                    cx,
                );
                s.opt = what.strip_prefix("options").and_then(|n| n.parse::<usize>().ok()).map_or(0, |n| n - 1);
            }
            "done" | "donelaptop" => {
                good(&mut s);
                if what == "donelaptop" {
                    s.power = Some(laptop);
                }
                s.page = Page::Done;
            }
            _ => {}
        }
        if ["phones", "chat", "sofar", "done"].contains(&what) {
            let phone = |id: &str, name: &str| keys::Device { id: id.into(), name: name.into(), ..Default::default() };
            s.phones = vec![phone("p1", "Phone"), phone("p2", "Tablet")];
            s.old_phones = Some(vec![]);
            s.tried = vec!["a1".into()];
            s.turned = vec!["Name new chats".into(), "Subagent model rule".into()];
        }
        s.hub_shot = Some(what != "nohub");
        s.install = Install::new(&hostsetup::plan(s.os, s.hub()));
        match what {
            "running" => {
                for l in
                    ["== Checking this machine", "Python 3.9.6 at /usr/bin/python3", "== Putting the server in place"]
                {
                    s.install.line(l);
                }
                s.install.line("Server in ~/.local/share/switchboard/app");
            }
            "failed" => {
                for l in [
                    "== Checking this machine",
                    "Python 3.9.6 at /usr/bin/python3",
                    "Time zone America/Los_Angeles",
                    "== Putting the server in place",
                    "Server in ~/.local/share/switchboard/app",
                    "== The hub",
                    "Hub: switchboard-hub 0.9.0",
                    "== Downloads for Add a machine",
                    "  ready: switchboard-node-mac",
                    "== Running it (launchd)",
                    "install-server.sh: the server did not start. See: switchboard logs",
                ] {
                    s.install.line(l);
                }
                s.install.finish(false);
            }
            "done" | "donelaptop" => s.install.finish(true),
            _ => {}
        }
        self.setup = Some(s);
        cx.notify();
    }
}

fn installer_lines(stream: impl std::io::Read) -> impl Iterator<Item = String> {
    std::io::BufReader::new(stream)
        .split(b'\n')
        .map_while(Result::ok)
        .map(|bytes| String::from_utf8_lossy(&bytes).trim_end_matches('\r').to_owned())
}

#[test]
fn installer_keeps_reading_after_a_local_code_page_line() {
    let mut lines = installer_lines(&b"\xe9\r\nSB_RECEIPT []\r\n"[..]);
    assert_eq!(lines.nth(1).as_deref(), Some("SB_RECEIPT []"));
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// A filled round mark: done (check), a warning, or failed (x).
fn badge(color: Hsla, ic: &str) -> AnyElement {
    div()
        .flex_none()
        .size(px(16.))
        .rounded_full()
        .bg(color.alpha(0.18))
        .flex()
        .items_center()
        .justify_center()
        .child(ui::icon(ic, 11., color))
        .into_any_element()
}

/// A bold line and what it means.
fn point(t: &Theme, title: &str, body: impl Into<gpui::SharedString>) -> gpui::Div {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            ui::wrap(title.to_string())
                .text_size(crate::ui::font(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.ink),
        )
        .child(ui::wrap(body).text_size(crate::ui::font(12.5)).line_height(relative(1.45)).text_color(t.ink2))
}

fn card(t: &Theme) -> gpui::Div {
    div().rounded(px(ui::R_CARD)).border_1().border_color(t.line).bg(t.panel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{SignInState, Told};
    use crate::view::Main;
    use gpui::Focusable;
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use sb_core::api::{ApiSetupOption, ApiSetupOptions};

    /// The board with a stopped chat selected, and setup opened again in front of it.
    fn in_setup(cx: &mut TestAppContext) -> (Entity<BoardView>, String, &mut VisualTestContext) {
        let raw = include_str!("../../sb-core/tests/fixtures/api_sessions.json");
        let snap = sb_core::model::normalize(&serde_json::from_str(raw).unwrap(), 0.);
        let key = snap.sessions().into_iter().find(|s| !s.alive).expect("a stopped chat").key.clone();
        let app = cx.update(|cx| {
            crate::view::bind_keys(cx);
            crate::state::init_for_test(cx)
        });
        app.update(cx, |a, _| (a.snap, a.live) = (snap, true));
        let (v, cx) = cx.add_window_view(|window, cx| BoardView::new(None, window, cx));
        v.update(cx, |v, cx| {
            v.select(Some(key.clone()), cx);
            v.open_setup_again(cx);
        });
        cx.run_until_parked();
        (v, key, cx)
    }

    fn go(v: &Entity<BoardView>, page: Page, cx: &mut VisualTestContext) {
        v.update(cx, |v, cx| v.setup_page(page, cx));
        cx.run_until_parked();
    }

    /// The page of switches, with one of them flipped.
    fn picked(v: &Entity<BoardView>, cx: &mut VisualTestContext) {
        v.update(cx, |v, cx| {
            let options = vec![ApiSetupOption { key: "ai_chat_names".into(), ..Default::default() }];
            let c = Choices::new(ApiSetupOptions { options, ..Default::default() }, false);
            v.setup.as_mut().unwrap().show_choices(c, cx);
            v.flip("ai_chat_names", cx);
        });
        cx.run_until_parked();
    }

    fn page(v: &Entity<BoardView>, cx: &mut VisualTestContext) -> Option<Page> {
        v.read_with(cx, |v, _| v.setup.as_ref().map(|s| s.page))
    }

    #[gpui::test]
    fn setup_checkpoint_keeps_choices_without_raw_connection_details(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        v.update(cx, |v, cx| {
            let s = v.setup.as_mut().unwrap();
            s.page = Page::Phone;
            s.base = "https://example.invalid/private-address".into();
            s.connection = Some("pasted-pairing-code".into());
            s.err = Some("private-error".into());
            s.before = true;
            s.install.by_hand = true;
            s.other_ports = true;
            v.remember_setup(cx);
            let saved = v.app.read(cx).settings.setup_progress.clone().unwrap();
            let encoded = serde_json::to_string(&saved).unwrap();
            for transient in ["private-address", "pasted-pairing-code", "private-error"] {
                assert!(!encoded.contains(transient));
            }
            let resumed: Progress = serde_json::from_str(&encoded).unwrap();
            assert!(resumed.other_ports);
            assert!(resumed.existing_install && resumed.manual_start);
            assert_eq!(resumed.page, Page::Phone);
            assert!(resumed.connection.is_none());
        });
    }

    #[gpui::test]
    fn a_new_machine_does_not_open_settings_during_setup(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        go(&v, Page::Phone, cx);
        v.update(cx, |v, cx| {
            v.remember_setup(cx);
            assert!(!crate::settings::ask_root("studio".into(), cx));
            assert!(v.app.read(cx).settings_win.is_none());
        });
    }

    #[gpui::test]
    fn start_over_clears_unfinished_choices_and_keeps_undo(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        picked(&v, cx);
        v.update(cx, |v, _| {
            let s = v.setup.as_mut().unwrap();
            undo::record_switch(&mut s.undo, "ai_chat_names", "Chat names", true);
            let receipts = s.undo.len();
            assert!(receipts > 0);
            assert!(s.start_at_login);
            s.start_at_login = false;
            s.other_ports = true;
            s.laptop_yes = true;
            s.clear_choices();
            assert!(s.choices.is_none() && s.restore.is_none());
            assert!(s.start_at_login);
            assert!(!s.other_ports && !s.laptop_yes);
            assert_eq!(s.undo.len(), receipts);
        });
    }

    #[gpui::test]
    fn closing_during_final_review_preserves_remaining_undo(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        v.update(cx, |v, cx| {
            let s = v.setup.as_mut().unwrap();
            s.page = Page::SoFar;
            s.from = Page::Done;
            undo::record_switch(&mut s.undo, "ai_chat_names", "Chat names", true);
            v.remember_setup(cx);
            let saved = v.app.read(cx).settings.setup_progress.clone().unwrap();
            assert_eq!(saved.page, Page::Options);
            assert_eq!(saved.undo.len(), 1);
            let receipt = serde_json::from_str(r#"[["service","v4-test"]]"#).unwrap();
            v.setup.as_mut().unwrap().undo = vec![undo::Change::Install(receipt)];
            v.remember_setup(cx);
            assert!(v.app.read(cx).settings.setup_progress.is_some());
            let s = v.setup.as_mut().unwrap();
            s.undo = vec![undo::Change::Pair { tag: 7, name: "Tablet".into(), kind: "phone".into(), paired: 10 }];
            s.turn(Page::Done);
            v.remember_setup(cx);
            let saved = v.app.read(cx).settings.setup_progress.clone().unwrap();
            assert_eq!(saved.undo, v.setup.as_ref().unwrap().undo);
            v.setup.as_mut().unwrap().undo.clear();
            v.remember_setup(cx);
            assert!(v.app.read(cx).settings.setup_progress.is_none());
        });
    }

    #[gpui::test]
    fn open_setup_follows_verified_port_before_saving_again(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        v.update(cx, |v, cx| {
            let s = v.setup.as_mut().unwrap();
            s.again = false;
            s.base = "http://localhost:8130".into();
            s.turn(Page::Home);
            v.remember_setup(cx);
            v.app.update(cx, |a, _| {
                a.settings.saved.add_typed("http://localhost:8130");
                a.settings.installed_port = Some(8130);
                assert!(a.settings.move_installed_server(8140));
                assert!(a.settings.move_installed_server(8150));
            });
            v.remember_setup(cx);
            let saved = v.app.read(cx).settings.setup_progress.as_ref().unwrap();
            assert_eq!(saved.server, setup_tag("http://localhost:8150"));
            assert_eq!(v.setup.as_ref().unwrap().base, "http://localhost:8150");
            assert!(saved.moved.is_none());
        });
    }

    #[gpui::test]
    fn saved_choices_survive_another_render_before_options_arrive(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        picked(&v, cx);
        v.update(cx, |v, cx| {
            let s = v.setup.as_mut().unwrap();
            s.other_ports = true;
            s.start_at_login = false;
            s.old_phones = Some(vec![setup_tag("old-device-id")]);
            v.remember_setup(cx);
            let saved = v.app.read(cx).settings.setup_progress.clone().unwrap();
            assert!(saved.other_ports);
            let json = serde_json::to_string(&saved).unwrap();
            assert!(!json.contains("old-device-id"));
            let mut legacy = serde_json::to_value(&saved).unwrap();
            let fields = legacy.as_object_mut().unwrap();
            fields.remove("old_keys");
            fields.remove("paired_after");
            let previous: Progress = serde_json::from_value(legacy).unwrap();
            assert_eq!(previous.picks, saved.picks);
            assert!(previous.old_keys.is_none() && previous.paired_after.is_none());
            let saved: Progress = serde_json::from_str(&json).unwrap();
            assert!(!saved.start_at_login);
            let mut local = saved.clone();
            local.server = setup_tag("old");
            local.again = true;
            local.move_local("old", "new");
            assert_eq!(local.server, setup_tag("old"));
            local.again = false;
            local.move_local("other", "new");
            assert_eq!(local.server, setup_tag("old"));
            local.move_local("old", "new");
            assert_eq!(local.server, setup_tag("new"));
            let mut settings = crate::state::Settings::default();
            settings.saved.add_typed("http://localhost:8130");
            settings.saved.add_typed("http://localhost:8140");
            settings.installed_port = Some(8130);
            let mut existing = saved.clone();
            existing.again = false;
            existing.server = setup_tag("http://localhost:8130");
            settings.setup_progress = Some(existing);
            assert!(settings.move_installed_server(8140));
            assert_eq!(settings.setup_progress.unwrap().server, setup_tag("http://localhost:8140"));
            assert_eq!(saved.old_phones, Some(vec![setup_tag("old-device-id")]));
            let s = v.setup.as_mut().unwrap();
            s.choices = None;
            s.restore = Some(saved);
            s.turn(Page::Checks);
            v.remember_setup(cx);
            let saved = v.app.read(cx).settings.setup_progress.clone().unwrap();
            assert_eq!(saved.picks, vec![("ai_chat_names".to_string(), true)]);
            let s = v.setup.as_mut().unwrap();
            let options = vec![ApiSetupOption { key: "ai_chat_names".into(), ..Default::default() }];
            assert!(!s.can_recheck(&s.session, s.pass), "a late reply cannot erase a pick");
            let mut blank = saved.clone();
            blank.picks.clear();
            s.restore = Some(blank);
            assert!(s.can_recheck(&s.session, s.pass));
            assert!(!s.can_recheck(&Arc::new(()), s.pass));
            assert!(!s.can_recheck(&s.session, s.pass + 1));
            assert!(!s.owns_save(&s.session, s.pass));
            s.saving = true;
            assert!(s.owns_save(&s.session, s.pass));
            assert!(!s.owns_save(&Arc::new(()), s.pass));
            assert!(!s.owns_save(&s.session, s.pass + 1));
            s.saving = false;
            s.restore = Some(saved);
            s.show_choices(Choices::new(ApiSetupOptions { options, ..Default::default() }, false), cx);
            assert!(s.choices.as_ref().unwrap().changed("ai_chat_names"));
        });
    }

    #[gpui::test]
    fn no_key_in_setup_reaches_the_chat_behind_it(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        go(&v, Page::Phone, cx);
        cx.simulate_keystrokes("shift-enter alt-enter f r c");
        v.read_with(cx, |v, _| assert!(v.tabs.is_empty() && v.float.is_none()));
        assert_eq!(cx.windows().len(), 1);
        assert_eq!(page(&v, cx), Some(Page::Phone));
        // A click on the picture gives the keyboard to the window itself: Enter is still the page's.
        v.update_in(cx, |v, window, cx| window.focus(&v.focus, cx));
        cx.simulate_keystrokes("enter");
        assert_eq!(page(&v, cx), Some(Page::Computers));
        v.read_with(cx, |v, _| assert!(v.tabs.is_empty()));
        // A sheet over setup gives the keyboard back to the page.
        v.update_in(cx, |v, window, cx| {
            v.open_palette(window, cx);
            v.close_overlay(window, cx);
            assert!(v.setup.as_ref().unwrap().focus.is_focused(window));
        });
    }

    #[gpui::test]
    fn enter_goes_on_after_a_click_on_the_picture(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        go(&v, Page::Phone, cx);
        v.update_in(cx, |v, window, cx| {
            let picture = v.picture.as_ref().unwrap().read(cx).focus.clone();
            window.focus(&picture, cx)
        });
        cx.simulate_keystrokes("enter");
        assert_eq!(page(&v, cx), Some(Page::Computers));
    }

    #[gpui::test]
    fn the_boards_shortcuts_work_after_setup_closes(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        cx.simulate_resize(gpui::size(px(720.), px(500.)));
        let palette = |v: &Entity<BoardView>, cx: &mut VisualTestContext| {
            cx.simulate_keystrokes("secondary-k");
            v.read_with(cx, |v, _| matches!(v.overlay, crate::view::Overlay::Palette))
        };
        for picture in [false, true] {
            v.update(cx, |v, cx| v.open_setup_again(cx));
            cx.run_until_parked();
            if picture {
                v.update_in(cx, |v, window, cx| {
                    let picture = v.picture.as_ref().unwrap().read(cx).focus.clone();
                    window.focus(&picture, cx)
                });
            }
            cx.simulate_keystrokes("escape");
            assert_eq!(page(&v, cx), None);
            assert!(palette(&v, cx), "picture: {picture}");
            cx.simulate_keystrokes("escape");
        }
        // A sheet that was opened over setup keeps the keyboard when setup closes behind it.
        v.update(cx, |v, cx| v.open_setup_again(cx));
        cx.run_until_parked();
        v.update_in(cx, |v, window, cx| {
            v.open_palette(window, cx);
            v.close_setup(cx);
        });
        cx.run_until_parked();
        v.update_in(cx, |v, window, _| assert!(!v.focus.is_focused(window)));
    }

    #[gpui::test]
    fn home_setup_waits_for_a_connection_choice(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        go(&v, Page::Home, cx);
        for _ in 0..2 {
            v.update(cx, |v, cx| v.setup_enter(cx));
            assert_eq!(page(&v, cx), Some(Page::Connections));
        }
    }

    #[gpui::test]
    fn tab_then_enter_returns_to_setup_with_the_picks(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        picked(&v, cx);
        cx.simulate_keystrokes("escape tab");
        let key = gpui::Keystroke::parse("enter").unwrap();
        cx.simulate_event(gpui::KeyDownEvent { keystroke: key.clone(), is_held: false, prefer_character_input: false });
        cx.simulate_event(gpui::KeyUpEvent { keystroke: key });
        cx.run_until_parked();
        v.read_with(cx, |v, _| assert!(v.confirm.is_none() && v.setup_unsaved()));
    }

    #[gpui::test]
    fn picked_switches_are_not_lost_without_a_question(cx: &mut TestAppContext) {
        let (v, key, cx) = in_setup(cx);
        picked(&v, cx);
        cx.simulate_keystrokes("escape");
        v.read_with(cx, |v, _| assert!(v.setup.is_some() && v.confirm.is_some()));
        cx.simulate_keystrokes("escape");
        v.read_with(cx, |v, _| assert!(v.setup.is_some() && v.confirm.is_none()));
        // A terminal waits in the tab row, and shows once setup may close.
        v.update(cx, |v, cx| v.open_terminal(key, false, cx));
        cx.run_until_parked();
        v.read_with(cx, |v, _| {
            assert!(v.setup.is_some() && v.confirm.is_some());
            assert_eq!((v.tabs.len(), v.tab), (1, 0));
        });
        cx.simulate_keystrokes("enter");
        v.read_with(cx, |v, _| {
            assert!(v.setup.is_none() && v.confirm.is_none());
            assert_eq!(v.tab, 1);
        });
    }

    #[gpui::test]
    fn closing_calls_off_a_save_that_has_not_left(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        picked(&v, cx);
        let ticket = v.update(cx, |v, cx| {
            v.setup.as_mut().unwrap().base = "http://127.0.0.1:9".into(); // nobody answers there
            v.save_options(cx);
            let ticket = v.setup.as_ref().unwrap().ticket.clone();
            v.close_setup(cx);
            let (_, c) = v.confirm.as_ref().unwrap();
            assert!(
                c.body.contains("check which settings were saved") && c.ok == "Close while saving",
                "it could have left by now"
            );
            v.confirm_ok(cx);
            assert!(v.setup.is_none());
            ticket
        });
        assert!(!ticket.take(), "closing was first, so the save can't leave");
        cx.run_until_parked();
    }

    #[gpui::test]
    fn quitting_says_that_switches_are_not_saved(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        assert!(!v.update_in(cx, |v, window, cx| v.ask_before_quit(window, cx)), "nothing to lose");
        picked(&v, cx);
        assert!(v.update_in(cx, |v, window, cx| v.ask_before_quit(window, cx)));
        cx.simulate_keystrokes("escape");
        v.read_with(cx, |v, _| assert!(v.setup_unsaved() && v.confirm.is_none()));
    }

    #[gpui::test]
    fn this_computers_light_goes_out_with_its_server(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        go(&v, Page::Phone, cx);
        let here = |v: &Entity<BoardView>, cx: &mut VisualTestContext| {
            v.read_with(cx, |v, cx| v.setup_scene(v.app.read(cx), v.setup.as_ref().unwrap()).0.here)
        };
        v.update(cx, |v, cx| v.app.update(cx, |a, _| (a.live, a.error) = (true, None)));
        assert_eq!(here(&v, cx), sb_scene::Link::On);
        v.update(cx, |v, cx| v.app.update(cx, |a, _| a.error = Some("no answer".into())));
        assert_eq!(here(&v, cx), sb_scene::Link::Failed);
    }

    #[gpui::test]
    fn history_closes_setup_or_asks_first(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        picked(&v, cx);
        cx.simulate_keystrokes("secondary-b");
        v.read_with(cx, |v, _| assert!(v.setup.is_some() && v.confirm.is_some() && v.main == Main::Board));
        cx.simulate_keystrokes("enter");
        v.read_with(cx, |v, _| assert!(v.setup.is_none() && v.main == Main::History));
    }

    /// Setup on the computer called studio, with these accounts there: (id, name, agent, state).
    fn with_accounts(v: &Entity<BoardView>, all: &[(&str, &str, &str, &str)], cx: &mut VisualTestContext) {
        let rows: Vec<_> = all
            .iter()
            .map(|(id, name, agent, state)| {
                serde_json::json!({
                    "id": id,
                    "name": name,
                    "agent": agent,
                    "default": *id == "default",
                    "signed_in": *state == "signed_in",
                    "installed": *state != "not_installed",
                })
            })
            .collect();
        // As the helper does: the list says nothing of a default account that's the only one, and op status does.
        let lone = matches!(all, [("default", ..)]);
        let said = lone.then(|| serde_json::json!({"ok": true, "accounts": rows}));
        let rows = if lone { vec![] } else { rows };
        let list =
            serde_json::json!({"machines": [{"machine": "studio", "online": true, "can": true, "accounts": rows}]});
        let list = serde_json::from_value(list).unwrap();
        v.update(cx, |v, cx| {
            v.app.update(cx, |a, cx| {
                a.keys.node = Some(keys::NodeStatus { machine: Some("studio".into()), ..Default::default() });
                a.accounts_list = Some(list);
                // (its helper says that Claude Code is there)
                let there = !all.iter().any(|x| x.3 == "not_installed");
                let setups = serde_json::json!({"claude": {"version": "2.1.0"}});
                if let Some(m) = a.snap.machines.iter_mut().find(|m| m.name == "studio") {
                    m.agent_setup = there.then(|| serde_json::from_value(setups).unwrap());
                }
                if let Some(said) = said {
                    a.heard_accounts("studio", Some(&serde_json::from_value(said).unwrap()));
                }
                cx.notify();
            })
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn an_agents_button_does_what_is_left_to_do(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        let next = |cx: &mut VisualTestContext, a| v.read_with(cx, |v, cx| BoardView::next_account(v.app.read(cx), a));
        with_accounts(&v, &[("default", "Default", "claude", "signed_out")], cx);
        assert!(matches!(next(cx, Agent::Claude), lists::Next::SignIn(a) if a.id == "default"));
        let rows = |v: &Entity<BoardView>, cx: &mut VisualTestContext| {
            v.read_with(cx, |v, cx| BoardView::accounts_here(v.app.read(cx), Agent::Claude).len())
        };
        assert_eq!(rows(&v, cx), 0, "the default account isn't one until it's signed in");
        with_accounts(&v, &[("default", "Default", "claude", "signed_in"), ("a1", "Work", "claude", "signed_in")], cx);
        assert_eq!((rows(&v, cx), next(cx, Agent::Claude)), (2, lists::Next::Add));
        // This helper doesn't say that it can use Codex, so it's too old.
        assert_eq!(next(cx, Agent::Codex), lists::Next::Update);
        with_accounts(&v, &[("default", "Default", "claude", "not_installed")], cx);
        assert_eq!(next(cx, Agent::Claude), lists::Next::Install(None));
        // The scene has a house for each, dark for an agent without an account.
        let scene = |v: &BoardView, cx: &App| v.setup_scene(v.app.read(cx), v.setup.as_ref().unwrap());
        with_accounts(&v, &[("default", "Default", "claude", "signed_in"), ("a1", "Work", "claude", "signed_out")], cx);
        v.read_with(cx, |v, cx| {
            let (now, who) = scene(v, cx);
            use sb_scene::Account::{Off, On};
            assert_eq!(now.accounts, [On, Off, Off]);
            assert_eq!(who.accounts, ["Claude Code", "Work", Agent::Codex.name()]);
        });
    }

    #[gpui::test]
    fn an_agent_that_is_not_there_is_installed_before_an_account_is_made(cx: &mut TestAppContext) {
        use sb_core::setup::Op;
        let (v, _, cx) = in_setup(cx);
        let setup = |of: serde_json::Value, cx: &mut VisualTestContext| {
            v.update(cx, |v, cx| {
                v.app.update(cx, |a, cx| {
                    let raw = serde_json::json!({"machines": [{"name": "studio", "label": "Studio", "online": true,
                        "sessions": [], "features": ["codex", "accounts"], "agent_setup": {"codex": of}}]});
                    a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
                    cx.notify();
                })
            });
            cx.run_until_parked();
            v.read_with(cx, |v, cx| BoardView::next_account(v.app.read(cx), Agent::Codex))
        };
        let press = |cx: &mut VisualTestContext| {
            v.update(cx, |v, cx| {
                v.setup_sign_in(Agent::Codex, cx);
                // (read before the answer that never comes here)
                v.app.read(cx).test_setup.clone()
            })
        };
        let gone = || serde_json::json!({"action": "install", "command": "get codex"});
        with_accounts(&v, &[("a1", "Work", "claude", "signed_in")], cx);
        assert_eq!(setup(gone(), cx), lists::Next::Install(Some("get codex".into())));
        let want = serde_json::json!({"op": "install", "machine": "studio", "agent": "codex"});
        assert_eq!(press(cx), std::slice::from_ref(&want));
        assert_eq!(press(cx).len(), 1, "one at a time");
        cx.run_until_parked();
        v.read_with(cx, |v, _| assert!(v.setup.as_ref().unwrap().made.is_empty(), "no account was made"));
        // Chats of it run there: the next press goes on.
        v.update(cx, |v, cx| {
            v.app.update(cx, |a, _| {
                let why = "2 chats are running.".to_string();
                a.setup_question(crate::state::SetupAsk {
                    machine: "studio".into(),
                    agent: Agent::Codex,
                    op: Op::Install,
                    why,
                });
                assert_eq!(a.setup_why("studio", Agent::Codex), Some("2 chats are running."));
            })
        });
        assert_eq!(press(cx).last().unwrap()["anyway"], true);
        cx.run_until_parked();
        // Its tab is open: no second installer.
        v.update(cx, |v, cx| v.app.update(cx, |a, _| a.login_opened("studio", "setup:codex")));
        assert_eq!(press(cx).len(), 2);
        v.update(cx, |v, cx| v.app.update(cx, |a, cx| a.login_closed("studio", "setup:codex", 2, cx)));
        assert_eq!(press(cx).len(), 3);
        cx.run_until_parked();
        // An account only where it's sure to be there.
        assert_eq!(setup(serde_json::json!({"version": "1.2.0"}), cx), lists::Next::Add);
        let slow = serde_json::json!({"state": "unknown", "action": "install", "command": "get codex"});
        assert_eq!(setup(slow, cx), lists::Next::Ask(true));
        with_accounts(&v, &[("c1", "Personal", "codex", "not_installed")], cx);
        assert_eq!(setup(serde_json::Value::Null, cx), lists::Next::Install(None));
        // Just installed, and the accounts were read before that.
        assert_eq!(setup(serde_json::json!({"version": "1.2.0"}), cx), lists::Next::Unsure);
    }

    #[gpui::test]
    fn an_account_is_made_only_where_its_agent_is_known_to_be(cx: &mut TestAppContext) {
        use lists::Next::{Add, Ask, Never, Unsure, Update};
        let (v, _, cx) = in_setup(cx);
        // What the button does, and whether pressing it asked for a new account.
        let press = |more: serde_json::Value, agent, cx: &mut VisualTestContext| {
            let mut m = serde_json::json!({"name": "studio", "label": "Studio", "online": true, "sessions": [],
                "features": ["codex", "accounts", "agent_setup"]});
            m.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            v.update(cx, |v, cx| {
                let raw = serde_json::from_value(serde_json::json!({ "machines": [m] })).unwrap();
                v.app.update(cx, |a, _| a.snap = sb_core::model::normalize(&raw, 1791782400.));
                let next = BoardView::next_account(v.app.read(cx), agent);
                if next != Add {
                    v.setup_sign_in(agent, cx);
                    assert_eq!(v.app.read(cx).acct_busy, 0, "no account");
                }
                next
            })
        };
        let old = || serde_json::json!({"features": ["codex", "accounts"]});
        with_accounts(&v, &[("default", "Default", "claude", "signed_in")], cx);
        for (more, want) in [
            (serde_json::json!({"os": "windows", "agent_setup": {"codex": {"state": "unsupported"}}}), Never),
            (
                serde_json::json!({"os": "windows", "agent_setup": {"codex": {"action": "install", "command": "get codex"}}}),
                Never,
            ),
            (serde_json::json!({"os": "windows", "features": ["codex", "accounts"]}), Never),
            (serde_json::json!({"agent_setup": {"claude": {"version": "2.1.0"}}}), Ask(false)),
            (serde_json::json!({"agent_setup": {"codex": {}}}), Ask(false)),
            (serde_json::json!({}), Ask(false)),
            (serde_json::json!({"online": false, "features": []}), Ask(false)),
            (old(), Update),
            (serde_json::json!({"agent_setup": {"codex": {"version": "1.2.0"}}}), Add),
        ] {
            assert_eq!(press(more.clone(), Agent::Codex, cx), want, "{more}");
        }
        // A helper that can't ask Claude Code goes on saying what it knew, so signed in doesn't mean it's still there.
        assert_eq!(press(old(), Agent::Claude, cx), Update);
        assert_eq!(press(serde_json::json!({"agent_setup": {}}), Agent::Claude, cx), Ask(false));
        assert_eq!(press(serde_json::json!({"agent_setup": {"claude": {"version": "2.1.0"}}}), Agent::Claude, cx), Add);
        let slow = serde_json::json!({"agent_setup": {"claude": {"state": "unknown"}}});
        assert_eq!(press(slow, Agent::Claude, cx), Ask(true));
        with_accounts(&v, &[("c1", "Personal", "codex", "signed_in")], cx);
        assert_eq!(press(old(), Agent::Codex, cx), Add, "one that's signed in works");
        v.update(cx, |v, cx| v.app.update(cx, |a, _| a.told.clear()));
        assert_eq!(press(old(), Agent::Claude, cx), Unsure);
    }

    #[gpui::test]
    fn check_again_asks_a_computer_that_shows_as_offline(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        with_accounts(&v, &[], cx);
        for features in [serde_json::json!([]), serde_json::json!(["accounts", "agent_setup"])] {
            v.update(cx, |v, cx| {
                let m = serde_json::json!({"name": "studio", "label": "Studio", "online": false, "sessions": [],
                    "features": features});
                let raw = serde_json::from_value(serde_json::json!({ "machines": [m] })).unwrap();
                v.app.update(cx, |a, _| {
                    a.snap = sb_core::model::normalize(&raw, 1791782400.);
                    a.told.clear();
                });
                assert_eq!(BoardView::next_account(v.app.read(cx), Agent::Claude), lists::Next::Unsure);
                v.setup_sign_in(Agent::Claude, cx);
                // (read before the answer that never comes here)
                assert_eq!(v.app.read(cx).told.get("studio"), Some(&Told::Asking), "{features}");
            });
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn an_account_nobody_knows_of_never_leads_to_a_second_one(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        let next = |cx: &mut VisualTestContext| {
            v.read_with(cx, |v, cx| {
                let app = v.app.read(cx);
                (BoardView::next_account(app, Agent::Claude), BoardView::accounts_here(app, Agent::Claude).len())
            })
        };
        let told = |said: Option<Told>, cx: &mut VisualTestContext| {
            v.update(cx, |v, cx| {
                v.app.update(cx, |a, _| {
                    a.told.clear();
                    a.told.extend(said.map(|t| ("studio".to_string(), t)));
                })
            });
        };
        // The list is empty, as for every computer with only the default account.
        with_accounts(&v, &[], cx);
        for (said, want) in [
            (None, lists::Next::Unsure),
            (Some(Told::Asking), lists::Next::Look),
            (Some(Told::Unsure), lists::Next::Unsure),
        ] {
            told(said, cx);
            assert_eq!(next(cx), (want, 0));
        }
        // Another computer has accounts, and this one's list is still empty.
        with_accounts(&v, &[("default", "Default", "claude", "signed_out"), ("a1", "Work", "claude", "signed_in")], cx);
        v.update(cx, |v, cx| {
            v.app.update(cx, |a, _| {
                let l = a.accounts_list.as_mut().unwrap();
                l.machines[0].machine = "tower".into();
                l.machines.push(
                    serde_json::from_value(serde_json::json!({"machine": "studio", "can": true, "accounts": []}))
                        .unwrap(),
                );
            })
        });
        assert_eq!(next(cx), (lists::Next::Unsure, 0));
        // Already signed in to Claude Code: that account shows, and only then can there be another one.
        with_accounts(&v, &[("default", "Default", "claude", "signed_in")], cx);
        assert_eq!(next(cx), (lists::Next::Add, 1));
        // No answer this time doesn't take that back.
        v.update(cx, |v, cx| v.app.update(cx, |a, _| a.heard_accounts("studio", None)));
        assert_eq!(next(cx), (lists::Next::Add, 1));
    }

    #[gpui::test]
    fn setup_and_accounts_say_the_same_of_a_computer_with_one_account(cx: &mut TestAppContext) {
        use sb_core::accounts::State;
        let (v, _, cx) = in_setup(cx);
        let machine = |name: &str| serde_json::json!({"name": name, "label": name, "online": true, "sessions": []});
        let snap = serde_json::json!({"machines": [machine("studio"), machine("laptop")]});
        // Studio lists its default account beside another one. The laptop has only the default one.
        let list = serde_json::json!({"machines": [
            {"machine": "studio", "online": true, "can": true, "accounts": [
                {"id": "default", "name": "Default", "default": true, "agent": "claude", "signed_in": false},
                {"id": "work", "name": "Work", "agent": "claude", "signed_in": true}]},
            {"machine": "laptop", "online": false, "can": true, "accounts": []}]});
        v.update(cx, |v, cx| {
            v.app.update(cx, |a, _| {
                a.snap = sb_core::model::normalize(&serde_json::from_value(snap).unwrap(), 0.);
                a.keys.node = Some(keys::NodeStatus { machine: Some("laptop".into()), ..Default::default() });
                a.accounts_list = Some(serde_json::from_value(list).unwrap());
                a.told.clear();
            })
        });
        // The default account on the laptop, in setup and in Accounts, then as a whole in Accounts and in the top bar.
        let says = |told: Option<Told>, cx: &mut VisualTestContext| {
            v.update(cx, |v, cx| {
                v.app.update(cx, |a, _| {
                    a.told.extend(told.map(|t| ("laptop".to_string(), t)));
                    let setup = BoardView::states(a, Agent::Claude).into_iter().find(|(a, _)| a.default).unwrap().1;
                    let of = |all: Vec<Account>| all.into_iter().find(|a| a.default).unwrap();
                    let (accounts, bar) = (of(a.accounts_told()), of(a.accounts()));
                    let there = accounts.machines.into_iter().find(|m| m.machine == "laptop").unwrap().state;
                    (setup, there, accounts.state, bar.state)
                })
            })
        };
        use State::{SignedIn, SignedOut, Unknown};
        assert_eq!(says(None, cx), (Unknown, Unknown, SignedOut, SignedOut), "a computer that is off changes nothing");
        assert_eq!(says(Some(Told::Is(SignedIn)), cx), (SignedIn, SignedIn, SignedIn, SignedOut));
        assert_eq!(says(Some(Told::Is(SignedOut)), cx), (SignedOut, SignedOut, SignedOut, SignedOut));
        // The top bar doesn't take a "signed out" that nobody asks about again.
        v.update(cx, |v, cx| {
            v.app.update(cx, |a, _| {
                a.accounts_list = None;
                a.told.insert("studio".into(), Told::Is(SignedOut));
                assert_eq!((a.accounts_told()[0].state.clone(), a.accounts()[0].state.clone()), (SignedOut, Unknown));
            })
        });
    }

    #[gpui::test]
    fn resumed_options_have_controls_and_keep_the_current_page(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        v.update(cx, |v, cx| {
            let s = v.setup.as_mut().unwrap();
            let choices = || {
                let options = vec![ApiSetupOption { key: "ai_chat_names".into(), ..Default::default() }];
                Choices::new(ApiSetupOptions { options, ..Default::default() }, false)
            };
            s.turn(Page::Options);
            assert!(s.awaiting_options(&s.session, s.pass));
            s.turn(Page::Connections);
            assert!(!s.awaiting_options(&s.session, s.pass));
            s.turn(Page::Account);
            s.set_choices(choices(), cx);
            assert_eq!(s.page, Page::Account);
            s.turn(Page::Options);
            assert!(s.opt_page().unwrap().1.iter().all(|i| s.rows.get(*i).is_some()));
            s.from = Page::Options;
            s.turn(Page::SoFar);
            assert!(s.awaiting_options(&s.session, s.pass));
            s.show_choices(choices(), cx);
            assert_eq!(s.page, Page::SoFar);
            assert_eq!(s.behind(), Page::Options);
        });
    }

    #[gpui::test]
    fn picked_switches_are_still_there_after_going_back(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        picked(&v, cx);
        go(&v, Page::Again, cx);
        v.update(cx, |v, cx| v.open_options(cx));
        cx.run_until_parked();
        assert_eq!(page(&v, cx), Some(Page::Options));
        v.read_with(cx, |v, _| assert!(v.setup_unsaved() && v.setup.as_ref().unwrap().choices_err.is_none()));
    }

    #[gpui::test]
    fn a_second_sign_in_waits_for_the_first(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        with_accounts(&v, &[("a1", "Work", "claude", "signed_out"), ("c1", "Personal", "codex", "signed_out")], cx);
        let sign_in = |agent: Agent, cx: &mut VisualTestContext| {
            v.update(cx, |v, cx| {
                let (a, _) = BoardView::accounts_here(v.app.read(cx), agent).remove(0);
                v.sign_in_here(a, cx);
            })
        };
        let now = |cx: &mut VisualTestContext| {
            v.read_with(cx, |v, cx| v.app.read(cx).sign_ins.last().map(|s| s.account.clone()))
        };
        sign_in(Agent::Claude, cx);
        sign_in(Agent::Codex, cx);
        assert_eq!(now(cx).as_deref(), Some("a1"));
        // It couldn't start: its card says why, the other one doesn't, and the next can go.
        v.update(cx, |v, cx| {
            v.app.update(cx, |a, _| {
                a.sign_ins.last_mut().unwrap().state = SignInState::Failed("Claude Code isn't on Studio.".into())
            });
            let why = |a| BoardView::why_not(v.app.read(cx), a);
            assert_eq!(
                why(Agent::Claude),
                Some((
                    "Couldn't start sign-in. Claude Code isn't on Studio. Check that the agent opens, then try again."
                        .into(),
                    true
                ))
            );
            assert_eq!(why(Agent::Codex), None);
        });
        sign_in(Agent::Codex, cx);
        assert_eq!(now(cx).as_deref(), Some("c1"));
    }

    #[gpui::test]
    fn a_name_that_was_not_saved_is_still_in_its_field(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        with_accounts(&v, &[("a1", "Work", "claude", "signed_in")], cx);
        go(&v, Page::Account, cx);
        let of = || lists::Of::Account("a1".into());
        v.update_in(cx, |v, window, cx| {
            let input = v.setup.as_ref().unwrap().fields[0].input.clone();
            input.update(cx, |i, cx| i.set_value("Personal", window, cx));
        });
        // The answer comes when the next page shows.
        v.update(cx, |v, cx| {
            v.setup_page(Page::Phone, cx);
            v.name_said(&of(), "Work", "Personal", Err("That name is taken.".into()), cx);
        });
        cx.run_until_parked();
        v.read_with(cx, |v, cx| assert!(v.app.read(cx).toasts.iter().any(|t| t.title.contains("That name is taken."))));
        go(&v, Page::Account, cx);
        let typed = |cx: &mut VisualTestContext| {
            v.read_with(cx, |v, cx| v.setup.as_ref().unwrap().fields[0].input.read(cx).value().to_string())
        };
        assert_eq!(typed(cx), "Personal");
        v.read_with(cx, |v, _| assert_eq!(v.setup.as_ref().unwrap().wrong.len(), 1));
        go(&v, Page::Phone, cx);
        v.read_with(cx, |v, _| assert_eq!(v.setup.as_ref().unwrap().wrong.len(), 1));
        v.update(cx, |v, cx| {
            v.drop_setup();
            v.name_said(&of(), "Work", "Personal", Err("Lost reply.".into()), cx);
        });
        v.read_with(cx, |v, cx| assert!(v.app.read(cx).toasts.iter().any(|t| t.title.contains("Lost reply."))));
    }

    #[gpui::test]
    fn an_account_that_is_not_signed_in_and_a_new_name_can_be_undone(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        with_accounts(&v, &[("a1", "Work", "claude", "signed_out")], cx);
        let done = |v: &BoardView, cx: &mut Context<BoardView>| -> Vec<String> {
            let c = Ctx { usage: Default::default(), t: Theme::dark(), app: v.app.read(cx), now: 0., cx, card_w: 0. };
            v.so_far(&c, v.setup.as_ref().unwrap()).into_iter().map(|x| x.0).collect()
        };
        v.update(cx, |v, cx| {
            assert!(done(v, cx).is_empty());
            v.name_reply(&Arc::new(()), &lists::Of::Computer("work".into()), "Work", "Personal", Ok(()), cx);
            assert!(v.setup.as_ref().unwrap().undo.is_empty());
            assert!(v.setup.as_ref().unwrap().renamed.is_empty());
            v.setup.as_mut().unwrap().made.push("a1".into());
            v.name_said(&lists::Of::Computer("studio".into()), "Studio", "Tower", Ok(()), cx);
            let all = done(v, cx);
            assert_eq!(all[0], "Work was added to Claude Code but isn't signed in");
            // A computer's name is in the list of changes that can be undone.
            assert_eq!(all.len(), 1);
            let name =
                |was: &str, now: &str| undo::Change::Name { id: "studio".into(), was: was.into(), now: now.into() };
            assert_eq!(v.setup.as_ref().unwrap().undo, [name("Studio", "Tower")]);
            v.name_said(&lists::Of::Computer("studio".into()), "Tower", "Attic", Ok(()), cx);
            assert_eq!(v.setup.as_ref().unwrap().undo, [name("Studio", "Attic")]);
            // Back to the old name: nothing was changed.
            v.name_said(&lists::Of::Computer("studio".into()), "Attic", "Studio", Ok(()), cx);
            assert_eq!(done(v, cx).len(), 1);
            assert!(v.setup.as_ref().unwrap().undo.is_empty());
        });
    }

    #[gpui::test]
    fn tab_brings_a_field_into_sight(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        let ids: Vec<String> = (0..12).map(|i| format!("a{i:02}")).collect();
        let all: Vec<_> = ids.iter().map(|i| (i.as_str(), i.as_str(), "claude", "signed_in")).collect();
        with_accounts(&v, &all, cx);
        cx.simulate_resize(gpui::size(px(700.), px(560.)));
        go(&v, Page::Account, cx);
        let last = |v: &BoardView, window: &Window, cx: &App| {
            v.setup.as_ref().unwrap().fields[11].input.read(cx).focus_handle(cx).is_focused(window)
        };
        for _ in 0..60 {
            cx.simulate_keystrokes("tab");
            cx.run_until_parked();
            if v.update_in(cx, |v, window, cx| last(v, window, cx)) {
                break;
            }
        }
        v.update_in(cx, |v, window, cx| {
            assert!(last(v, window, cx), "Tab got to it");
            let s = v.setup.as_ref().unwrap();
            let (at, view) = (s.seen_at("setup-name-account-a11").unwrap(), s.scroll.bounds());
            assert!(at.top() >= view.top() && at.bottom() <= view.bottom(), "{at:?} in {view:?}");
        });
    }

    #[gpui::test]
    fn leaving_while_the_installer_runs_asks_first_and_stays_by_default(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        go(&v, Page::Running, cx);
        for key in ["enter", "escape"] {
            assert!(v.update_in(cx, |v, window, cx| v.ask_before_quit(window, cx)));
            v.read_with(cx, |v, _| {
                assert_eq!(v.leave_asked(), Some(&Leave::Install { restart: false, now: false }));
                assert_eq!(v.confirm.as_ref().unwrap().1.ok, "Continue setup");
            });
            cx.simulate_keystrokes(key);
            v.read_with(cx, |v, _| {
                assert!(v.confirm.is_none() && matches!(v.setup_installing(), Some(Installing::Going { .. })))
            });
        }
        // Told to stop: every quit asks until the installer has ended, however long it says nothing.
        v.update(cx, |v, cx| {
            v.setup.as_mut().unwrap().slow = true;
            v.leave_install(false, cx);
            assert!(!v.setup.as_ref().unwrap().slow, "the wait starts anew");
        });
        for (slow, key) in [(false, "enter"), (true, "escape"), (true, "enter")] {
            v.update(cx, |v, _| v.setup.as_mut().unwrap().slow = slow);
            assert!(v.update_in(cx, |v, window, cx| v.ask_before_quit(window, cx)));
            v.read_with(cx, |v, _| {
                assert_eq!(v.leave_asked(), Some(&Leave::Install { restart: false, now: true }));
                assert_eq!(v.confirm.as_ref().unwrap().1.ok, "Keep waiting");
            });
            cx.simulate_keystrokes(key);
            v.read_with(cx, |v, _| assert!(v.confirm.is_none() && v.setup_installing() == Some(Installing::Leaving)));
        }
        // The old server isn't back: the app stays and says so, though it was told to leave.
        v.update(cx, |v, cx| {
            let said = "install-server.sh: stopped before it finished. The server that was here before could not be put \
                        back as a whole. Its files are kept in ~/.local/share/switchboard. Run this again to put it back.";
            v.installer_said(Said::Line(said.into()), cx);
            v.installer_said(Said::End(false), cx);
            let s = v.setup.as_ref().unwrap();
            assert!(s.page == Page::Failed && s.leaving.is_none() && s.install.not_back());
        });
        // It ended while the question was up: there's nothing left to stop.
        go(&v, Page::Running, cx);
        v.update_in(cx, |v, window, cx| {
            (v.setup.as_mut().unwrap().leaving, v.setup.as_mut().unwrap().slow) = (None, false);
            assert!(v.ask_before_quit(window, cx));
            v.installer_said(Said::End(false), cx);
            assert!(v.confirm.is_none() && v.setup.as_ref().unwrap().page == Page::Failed);
        });
    }

    #[test]
    fn the_question_says_what_a_stop_leaves() {
        let says = |before, command| installing_confirm(Installing::Going { before, command }, false, None).body;
        assert_eq!(says(false, true).contains("remove what it put in place"), CAN_STOP);
        assert_eq!(says(false, false).contains("remove what it put in place"), CAN_STOP);
        assert_eq!(says(true, true).contains("restore the previous server"), CAN_STOP);
        assert_eq!(installing_confirm(Installing::Leaving, true, None).cancel, "Restart now");
    }

    /// The installer gets the signal it cleans up after, also when Stop comes before it has started.
    #[cfg(unix)]
    #[test]
    fn stopping_lets_the_installer_clean_up() {
        for early in [false, true] {
            let installer = Installer::default();
            if early {
                installer.stop();
            }
            let mut child = sb_core::quiet::command("/bin/sh")
                .args(["-c", "trap 'echo cleaned; exit 7' TERM; kill -STOP $$; while :; do sleep 0.05; done"])
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            // It stands still once its trap is set, so the signal can't come before that.
            let pid = child.id() as i32;
            let mut st = 0;
            assert_eq!(unsafe { libc::waitpid(pid, &mut st, libc::WUNTRACED) }, pid);
            assert!(libc::WIFSTOPPED(st));
            installer.runs(Some(child.id()));
            if !early {
                installer.stop();
            }
            unsafe { libc::kill(pid, libc::SIGCONT) };
            let mut said = String::new();
            std::io::Read::read_to_string(&mut child.stdout.take().unwrap(), &mut said).unwrap();
            assert_eq!((said.trim(), child.wait().unwrap().code()), ("cleaned", Some(7)));
        }
    }

    #[gpui::test]
    fn escape_in_a_name_brings_the_old_one_back_and_setup_stays(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        with_accounts(&v, &[("a1", "Work", "claude", "signed_in")], cx);
        go(&v, Page::Account, cx);
        let input = v.read_with(cx, |v, _| v.setup.as_ref().unwrap().fields[0].input.clone());
        let focus = |v: &Entity<BoardView>, cx: &mut VisualTestContext| {
            v.update_in(cx, |_, window, cx| window.focus(&gpui::Focusable::focus_handle(input.read(cx), cx), cx));
            cx.run_until_parked();
        };
        focus(&v, cx);
        cx.simulate_input("Night ");
        assert!(input.read_with(cx, |i, _| i.value().contains("Night")));
        cx.simulate_keystrokes("escape");
        assert_eq!(input.read_with(cx, |i, _| i.value().to_string()), "Work");
        assert_eq!(page(&v, cx), Some(Page::Account));
        // Enter saves it and stays on the page, and a new name from the server is shown.
        focus(&v, cx);
        cx.simulate_input("Night ");
        cx.simulate_keystrokes("enter");
        assert_eq!(page(&v, cx), Some(Page::Account));
        with_accounts(&v, &[("a1", "Personal", "claude", "signed_in")], cx);
        assert_eq!(input.read_with(cx, |i, _| i.value().to_string()), "Personal");
        go(&v, Page::Phone, cx);
        v.read_with(cx, |v, _| assert!(v.setup.as_ref().unwrap().fields.is_empty()));
    }

    #[gpui::test]
    fn what_setup_has_done_goes_back_to_where_it_was_opened(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        go(&v, Page::Computers, cx);
        v.update(cx, |v, cx| {
            v.setup.as_mut().unwrap().from = Page::Computers;
            v.setup_page(Page::SoFar, cx);
        });
        cx.run_until_parked();
        // The picture stays the one of that page.
        let step = v.read_with(cx, |v, cx| v.setup_scene(v.app.read(cx), v.setup.as_ref().unwrap()).0.step);
        assert_eq!(step, sb_scene::Step::Computers);
        cx.simulate_keystrokes("enter");
        assert_eq!(page(&v, cx), Some(Page::Computers));
    }

    #[gpui::test]
    fn the_switch_under_the_pointer_lights_its_flag(cx: &mut TestAppContext) {
        let (v, _, cx) = in_setup(cx);
        picked(&v, cx);
        let hot = |v: &Entity<BoardView>, cx: &mut VisualTestContext| {
            v.read_with(cx, |v, cx| v.setup_scene(v.app.read(cx), v.setup.as_ref().unwrap()).0.hot)
        };
        v.update(cx, |v, cx| v.look_at("ai_chat_names", true, cx));
        assert_eq!(hot(&v, cx), setupscene::sign("ai_chat_names"));
        // Leaving another one, which can be told after coming to this one, changes nothing.
        v.update(cx, |v, cx| v.look_at("ai_auto_machine", false, cx));
        assert!(hot(&v, cx).is_some());
        v.update(cx, |v, cx| v.look_at("ai_chat_names", false, cx));
        assert_eq!(hot(&v, cx), None);
    }
}

#[test]
fn each_setup_checkpoint_returns_without_installing_again() {
    use Page::*;
    for page in [Checks, Confirm, Running, Failed] {
        assert_eq!(resume_page(page, true, true), Checks);
    }
    for page in [Home, Connections, Options, Account, Phone, Computers, Chat, Done, SoFar] {
        assert_eq!(resume_page(page, true, false), page);
        assert_eq!(resume_page(page, false, true), page);
        assert_eq!(resume_page(page, false, false), Checks);
    }
    assert_eq!(resume_page(Again, true, true), Again);
    assert_eq!(resume_page(Intro, false, false), Intro);
}

#[test]
fn resume_never_runs_an_installer_from_a_saved_page() {
    assert_eq!(resume_page(Page::Running, true, false), Page::Checks);
    assert_eq!(resume_page(Page::Options, false, false), Page::Checks);
    assert_eq!(resume_page(Page::Options, true, false), Page::Options);
    assert_eq!(resume_page(Page::Phone, false, true), Page::Phone);
}

// Allow for the strip insets and the gap between each pair of switches.
fn stack_options(width: f32, scale: f32, count: usize) -> bool {
    width < 80. + 28. * count.saturating_sub(1) as f32 + 220. * scale * count as f32
}

#[test]
fn optional_settings_use_only_the_columns_on_this_page() {
    assert!(!stack_options(1280., 1.5, 2));
    assert!(!stack_options(820., 1., 2));
    assert!(stack_options(820., 1., 4));
    assert!(stack_options(1280., 1.5, 4));
}
