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
    AnyElement, App, ClickEvent, Context, FocusHandle, FontWeight, Hsla, IntoElement, ParentElement, Role,
    ScrollHandle, StatefulInteractiveElement, Styled, Toggled, Window, div, prelude::*, px, relative,
};
use sb_core::accounts::{Account, Agent, State};
use sb_core::hostsetup::{
    self, Check, Choices, Facts, Install, Key, Kit, LOCAL_URL, Mark, Os, Power, Python, StepState, Verdict,
};
use sb_core::keys;

use crate::setupscene::{self, Held, Strip, Who, main_btn, named, side_btn};
use crate::theme::{NUM, Theme};
use crate::ui;
use crate::view::{BoardView, Ctx, Go, Leave};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// The first page when setup is opened again.
    Again,
    Intro,
    Checks,
    Confirm,
    Running,
    Failed,
    /// The optional settings, once the server runs. Three pages of them (`Setup::opt`).
    Options,
    Account,
    Phone,
    Computers,
    Chat,
    Done,
}

/// The installer said nothing for this long: the bridge stops building and the page says it's still working.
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

/// Setup's state.
pub struct Setup {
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
    /// The newest phone in the server's list of devices.
    phone: Option<String>,
    os: Os,
    power: Option<Power>,
    python: Option<Python>,
    busy: Option<Vec<u16>>,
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
    fn new(cx: &mut App) -> Setup {
        Setup {
            page: Page::Intro,
            again: false,
            base: LOCAL_URL.into(),
            opt: 0,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            fresh: true,
            heard: Instant::now(),
            slow: false,
            phone: None,
            os: shown_os(),
            power: None,
            python: None,
            busy: None,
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

    fn laptop(&self) -> bool {
        matches!(self.power, Some(Power::Laptop(_)))
    }

    /// The optional settings have arrived.
    fn show_choices(&mut self, c: Choices, cx: &mut App) {
        self.rows = c.rows.iter().map(|_| cx.focus_handle().tab_stop(true)).collect();
        self.choices = Some(c);
        self.turn(Page::Options);
    }

    /// Another page: it starts at its top and takes the keyboard.
    fn turn(&mut self, page: Page) {
        self.page = page;
        (self.fresh, self.scroll) = (true, ScrollHandle::new());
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
    End(bool),
}

impl BoardView {
    pub fn open_setup(&mut self, cx: &mut Context<Self>) {
        self.view_board(cx);
        self.setup = Some(Setup::new(cx));
    }

    /// From Settings: the same steps again on the server in use, from the optional settings on. A setup that is open
    /// already stays where it is.
    pub fn open_setup_again(&mut self, cx: &mut Context<Self>) {
        self.set_tab(0, cx);
        if self.setup.is_none() {
            let mut s = Setup::new(cx);
            let core = &self.app.read(cx).core;
            s.base = core.server().or_else(|| core.servers().first().cloned()).unwrap_or_else(|| LOCAL_URL.into());
            (s.again, s.page) = (true, Page::Again);
            self.setup = Some(s);
            self.watch_phone(cx);
        }
        cx.notify();
    }

    pub fn close_setup(&mut self, cx: &mut Context<Self>) {
        self.leave_setup(Go::Board, cx);
    }

    /// Closes setup to show `to`. False: setup stays in front, because the installer runs, or because switches were
    /// picked and not saved. Then it asks first, and OK goes on to `to`.
    pub fn leave_setup(&mut self, to: Go, cx: &mut Context<Self>) -> bool {
        if self.setup.as_ref().is_some_and(|s| s.page == Page::Running) {
            return false;
        }
        if self.setup_unsaved() {
            self.ask_leave_setup(to, cx);
            return false;
        }
        if self.setup.take().is_some() {
            cx.notify();
        }
        true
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
        cx.spawn(async move |this, cx| {
            let mut first = true;
            loop {
                let core = this.update(cx, |v, cx| {
                    let s = v.setup.as_ref().filter(|s| !s.shot)?;
                    Some((first || s.page == Page::Phone).then(|| v.app.read(cx).core.clone()))
                });
                let Ok(Some(core)) = core else { break };
                if let Some(core) = core {
                    let got = cx.background_executor().spawn(async move { core.keys_devices() }).await;
                    let phone = got.ok().and_then(|d| {
                        let phones = d.into_iter().filter(|d| d.kind == "phone");
                        phones.max_by(|a, b| a.paired.total_cmp(&b.paired)).map(|d| d.name)
                    });
                    let _ = this.update(cx, |v, cx| {
                        if let Some(s) = v.setup.as_mut().filter(|s| phone.is_some() && s.phone != phone) {
                            s.phone = phone;
                            cx.notify();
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
        let pass = s.pass;
        s.power = None;
        s.python = None;
        s.busy = None;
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
                    (
                        hostsetup::detect_power(),
                        hostsetup::python_for(os, kit.as_ref()),
                        hostsetup::busy_ports(hostsetup::ports(os)),
                        kit,
                        hostsetup::server_installed(os),
                    )
                })
                .await;
            // Long enough to see that each row was looked at.
            cx.background_executor().timer(Duration::from_millis(450)).await;
            let _ = this.update(cx, |v, cx| {
                if let Some(s) = &mut v.setup
                    && s.pass == pass
                {
                    (s.power, s.python, s.busy, s.kit) = (Some(looked.0), Some(looked.1), Some(looked.2), looked.3);
                    s.kit_looked = true;
                    s.installed = looked.4;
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
            searching: self.find.searching() || !self.find.started(),
            others: self.find.others(),
            here: self.find.here(),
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
        cx.notify();
        if s.shot {
            return;
        }
        let Some(kit) = s.kit.clone() else {
            s.install.line("install-server.sh: this copy of the app does not carry the server.");
            s.install.finish(false);
            s.turn(Page::Failed);
            return;
        };
        let (prog, args) = kit.command(s.os);
        let py = match &s.python {
            Some(Python::Found { path, .. }) => Some(path.clone()),
            _ => None,
        };
        let path = hostsetup::install_path(s.os, py.as_deref(), &std::env::var("PATH").unwrap_or_default());
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
        let (tx, rx) = smol::channel::unbounded::<Said>();
        let spawned = std::thread::Builder::new().name("sb-install".into()).spawn(move || {
            let mut cmd = sb_core::quiet::command(&prog);
            cmd.args(&args)
                .env("PATH", path)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            if let Some(h) = &home {
                cmd.current_dir(h);
            }
            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    let _ = tx.send_blocking(Said::Line(format!("Couldn't start the installer: {e}")));
                    let _ = tx.send_blocking(Said::End(false));
                    return;
                }
            };
            let err = child.stderr.take().map(|e| {
                let tx = tx.clone();
                std::thread::spawn(move || {
                    for l in std::io::BufReader::new(e).lines().map_while(Result::ok) {
                        let _ = tx.send_blocking(Said::Line(l));
                    }
                })
            });
            if let Some(out) = child.stdout.take() {
                for l in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                    let _ = tx.send_blocking(Said::Line(l));
                }
            }
            if let Some(h) = err {
                let _ = h.join();
            }
            let ok = child.wait().is_ok_and(|s| s.success());
            let _ = tx.send_blocking(Said::End(ok));
        });
        if let Err(e) = spawned {
            s.install.line(&format!("Couldn't start the installer: {e}"));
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

    fn installer_said(&mut self, said: Said, cx: &mut Context<Self>) {
        let Some(s) = &mut self.setup else { return };
        (s.heard, s.slow) = (Instant::now(), false);
        match said {
            Said::Line(l) => s.install.line(&l),
            Said::End(ok) => {
                s.install.finish(ok);
                if ok {
                    let _ = self.app.update(cx, |a, cx| {
                        // Notifications here are optional too. On an app that never had a server they start off.
                        if a.settings.saved.servers.is_empty() && a.settings.notify.is_none() {
                            a.settings.notify = Some(false);
                        }
                        a.use_server(LOCAL_URL, cx)
                    });
                    self.open_options(cx);
                    self.watch_phone(cx);
                } else {
                    s.turn(Page::Failed);
                }
            }
        }
        cx.notify();
    }

    /// The optional settings page: asks the server what there is and what is on.
    fn open_options(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &mut self.setup else { return };
        s.turn(Page::Options);
        s.pass += 1;
        (s.choices, s.choices_err, s.saving, s.opt) = (None, None, false, 0);
        cx.notify();
        if s.shot {
            return;
        }
        let (pass, base) = (s.pass, s.base.clone());
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let got = cx.background_executor().spawn(async move { core.setup_options(&base) }).await;
            let _ = this.update(cx, |v, cx| {
                let here = v.app.read(cx).notify_on();
                if let Some(s) = v.setup.as_mut().filter(|s| s.pass == pass) {
                    match got {
                        Ok(d) => s.show_choices(Choices::new(d, here), cx),
                        Err(e) => s.choices_err = Some(format!("Couldn't load these settings. {e}")),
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
        let (pass, base) = (s.pass, s.base.clone());
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let (mut c, body) = (c.clone(), c.body());
            let send = async move { ticket.take().then(|| core.save_setup_options(&base, &body)) };
            // None: setup was closed before it left.
            let Some(res) = cx.background_executor().spawn(send).await else { return };
            let _ = this.update(cx, |v, cx| {
                if res.is_ok() {
                    v.app.update(cx, |a, cx| {
                        a.settings.notify = Some(c.here());
                        a.save_settings();
                        a.load_prefs(|_, _| {}, cx);
                    });
                }
                let Some(s) = v.setup.as_mut().filter(|s| s.pass == pass) else { return };
                s.saving = false;
                match res {
                    Ok(_) => {
                        c.keep();
                        s.choices = Some(c);
                        if matches!(v.leave_asked(), Some(Leave::Setup(_))) {
                            v.drop_confirm();
                        }
                        v.setup_page(Page::Account, cx)
                    }
                    Err(e) => {
                        s.choices_err = Some(format!("That didn't save, so nothing changed. {e}"));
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
        let free = self.overlay.is_none();
        if let Some(s) = self.setup.as_mut().filter(|s| s.fresh && free) {
            s.fresh = false;
            window.focus(&s.focus, cx);
        }
    }

    /// What gets the keyboard when nothing in a setup page has it: the page.
    pub fn setup_handle(&self) -> Option<&FocusHandle> {
        self.setup.as_ref().map(|s| &s.focus)
    }

    /// Enter with no control focused: what the page's main button does. The page before the installer runs has no such
    /// default, so that Enter held down on the page before it installs nothing.
    pub fn setup_enter(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.setup else { return };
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
            Page::Options if s.choices.is_none() && s.choices_err.is_some() => self.open_options(cx),
            Page::Options => self.next_options(cx),
            Page::Account => self.setup_page(Page::Phone, cx),
            Page::Phone => self.setup_page(Page::Computers, cx),
            Page::Computers => self.setup_page(Page::Chat, cx),
            Page::Chat => self.setup_page(Page::Done, cx),
            Page::Done => self.close_setup(cx),
        }
    }

    /// After Tab: the switches are scrolled into sight when one of them has the focus.
    pub fn setup_follow(&self, window: &Window) {
        if let Some(s) = self.setup.as_ref().filter(|s| s.rows.iter().any(|h| h.is_focused(window))) {
            // The strip's title is item 0.
            s.scroll.scroll_to_item(1);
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
        node.or_else(|| crate::library::this_mac().map(str::to_string))
            .filter(known)
            .or_else(|| (all.len() == 1).then(|| all[0].name.clone()))
    }

    /// This computer's account with `agent`: the default one, or the first.
    fn account_here(app: &crate::state::AppState, agent: Agent) -> Option<(Account, State)> {
        let here = Self::here_name(app)?;
        let state = |a: &Account| a.machines.iter().find(|m| m.machine == here).map(|m| m.state.clone());
        let mut all: Vec<_> = app
            .accounts()
            .into_iter()
            .filter(|a| a.agent == agent && !a.api_key)
            .filter_map(|a| state(&a).map(|s| (a, s)))
            .collect();
        all.sort_by_key(|(a, s)| (*s != State::SignedIn, !a.default));
        (!all.is_empty()).then(|| all.swap_remove(0))
    }

    /// What the picture shows for a setup page. Everything in it is something the app knows.
    pub fn setup_scene(&self, app: &crate::state::AppState, s: &Setup) -> (sb_scene::Setup, Who) {
        use sb_scene::{Link, Step};
        let step = match s.page {
            Page::Again => Step::Open,
            Page::Intro | Page::Checks | Page::Confirm | Page::Running | Page::Failed => Step::Home,
            Page::Options => Step::Options(s.opt_page().map_or(0, |o| o.0)),
            Page::Account => Step::Account,
            Page::Phone => Step::Phone,
            Page::Computers => Step::Computers,
            Page::Chat => Step::Chat,
            Page::Done => Step::Done,
        };
        let far = Self::elsewhere(app, s);
        // The server in use answers. An error is the last thing it, or the way to it, said.
        let server = match () {
            _ if s.shot => Link::On,
            _ if app.error.is_some() => Link::Failed,
            _ if app.live => Link::On,
            _ => Link::Working(0.),
        };
        let here = match s.page {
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
        if matches!(s.page, Page::Intro | Page::Checks | Page::Confirm | Page::Running | Page::Failed) {
            return (now, who);
        }
        let sign = |agent| match Self::account_here(app, agent) {
            Some((_, State::SignedIn)) => sb_scene::Account::On,
            Some((a, _)) if app.sign_in_waiting(&a.id) => sb_scene::Account::Waiting,
            _ => sb_scene::Account::Off,
        };
        (now.claude, now.codex) = (sign(Agent::Claude), sign(Agent::Codex));
        now.phone = s.phone.is_some();
        let mine = Self::here_name(app);
        let home = who.host.as_ref().map(|h| h.to_lowercase());
        let other = app
            .snap
            .machines
            .iter()
            .filter(|m| Some(&m.name) != mine.as_ref() && Some(m.name.to_lowercase()) != home)
            .nth(usize::from(far.is_some() && home.is_none()));
        if let Some(m) = other.filter(|_| mine.is_some()) {
            now.added = Link::On;
            who.added = Some(m.label.clone());
        }
        let last = app.snap.sessions().into_iter().next();
        now.chat = last.is_some();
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
            Page::Options => self.setup_options(c, s),
            Page::Account => self.setup_account(c, s),
            Page::Phone => self.setup_phone(c, s),
            Page::Computers => self.setup_computers(c),
            Page::Chat => self.setup_chat(c),
            Page::Done => self.setup_done(c, s),
        };
        let mut over = vec![];
        if s.page == Page::Options
            && let (Some(ch), Some((_, rows, _))) = (&s.choices, s.opt_page())
            && let Some(at) = self.picture.as_ref().and_then(|p| p.read(c.cx).flags_at())
        {
            // A click on a flag flips its switch. The switch under it is the real control, so this has no name.
            let flags = rows.into_iter().map(|i| ch.rows[i].key.clone()).filter(|k| setupscene::has_flag(k));
            for (key, [from, to]) in flags.zip(at) {
                let hit = div()
                    .id(gpui::ElementId::from(format!("flag-{key}")))
                    .absolute()
                    .top_0()
                    .h_full()
                    .left(relative(from))
                    .w(relative(to - from))
                    .cursor_pointer()
                    .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| this.flip(&key, cx)));
                over.push(hit.into_any_element());
            }
        }
        if s.page != Page::Running {
            let x = ui::icon_btn(&t, "setup-close", "x", 30.)
                .bg(t.panel2)
                .shadow(vec![Theme::ring(t.line2)])
                .role(Role::Button)
                .aria_label("Close setup")
                .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| this.close_setup(cx)));
            over.push(div().absolute().top(px(12.)).right(px(12.)).child(x).into_any_element());
        }
        self.scene_screen(c, strip, Held { focus: Some(&s.focus), scroll: Some(&s.scroll), over })
    }

    /// A button that goes to another page.
    fn to(&self, c: &Ctx, id: &'static str, label: &str, page: Page, main: bool) -> AnyElement {
        let b = if main { main_btn(&c.t, id, label.to_string()) } else { side_btn(&c.t, id, label.to_string()) };
        b.on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| this.setup_page(page, cx))).into_any_element()
    }

    fn setup_again(&self, c: &Ctx, _s: &Setup) -> Strip {
        let t = c.t;
        Strip {
            title: "Go through setup again".into(),
            sub: "The optional settings, your accounts, your phone and your other computers. What's already set up \
                  stays as it is."
                .into(),
            buttons: vec![
                side_btn(&t, "setup-notnow", "Close")
                    .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| this.close_setup(cx)))
                    .into_any_element(),
                main_btn(&t, "setup-start", "Start")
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
                "It serves all your computers and phones",
                format!(
                    "{} keeps the list of your Claude Code chats and computers. The apps on your other computers and \
                     your phone connect to it.",
                    capital(this)
                ),
            ))
            .child(point(
                &t,
                "It needs to stay on and awake, 24/7",
                "If it sleeps or shuts down, your phone and your other computers lose Switchboard until it's back.",
            ))
            .child(point(
                &t,
                "It stays on your network",
                "Your devices talk to it directly, at home or over Tailscale. It's not a cloud service, and there's \
                 no account.",
            ));
        Strip {
            title: format!("Set up {this} as your Switchboard server?"),
            sub: "One computer runs Switchboard, and everything else connects to it.".into(),
            body: Some(body.into_any_element()),
            buttons: vec![
                side_btn(&t, "setup-notnow", "Not now")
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
            Verdict::Blocked => Some("Fix what's marked, then check again.".to_string()),
            Verdict::NeedsYes => Some("Decide whether to use this laptop anyway.".to_string()),
            Verdict::Checking | Verdict::Go => None,
        };
        let mut buttons = vec![self.to(c, "setup-back1", "Back", Page::Intro, false)];
        if verdict == Verdict::Blocked {
            buttons.push(self.to(c, "setup-recheck", "Check again", Page::Checks, true));
        } else {
            let go = verdict == Verdict::Go;
            let next = main_btn(&t, "setup-next", "Continue")
                .when(!go, |b| b.opacity(0.45).cursor_default().aria_description("Not ready yet"))
                .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if go {
                        this.setup_page(Page::Confirm, cx);
                    }
                }));
            buttons.push(next.into_any_element());
        }
        Strip {
            title: format!("Checking {}", s.os.this_one()),
            sub: "A few things the server needs first.".into(),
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
            Mark::Wait => ui::spinner(gpui::ElementId::from(format!("chk-spin-{i}")), 16., t.dim),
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
                    .child("Install Apple's command line tools")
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
                    .child("Connect to it")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.setup = None;
                        this.use_found(&url, cx);
                    }))
                    .into_any_element()
            }),
            (Key::Kit, _) => Some(
                ui::link(&t, "setup-guide", "Open the setup guide")
                    .text_size(px(12.5))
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
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if ch.mark == Mark::Wait { t.dim } else { t.ink }),
                    )
                    .when(!ch.detail.is_empty(), |d| {
                        d.child(
                            ui::wrap(ch.detail.clone())
                                .text_size(px(12.))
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
                .child(ui::wrap(text).flex_1().text_size(px(13.)).line_height(relative(1.45)).text_color(t.ink2))
        };
        let services = match s.os {
            Os::Mac => "It starts now and each time you log in, as your own background items. No admin password.",
            Os::Linux => "It starts now and each time you log in, as your own user services. No admin password.",
            Os::Windows => "It starts now and each time you log in, as your own logon tasks.",
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(item("folder", "The server goes in your home folder, in ~/.local/share/switchboard.".into()))
            .child(item("relaunch", services.into()))
            .child(item("info", hostsetup::login_tip(s.os, false)))
            .child(if hub {
                item("term", "The hub comes with it, for terminals and for linking computers with a code.".into())
            } else {
                item(
                    "info",
                    "This build has no hub, so there are no terminals and computers are added over ssh instead of \
                     with a code. Running the installer again from a full copy adds it."
                        .into(),
                )
            })
            .child(item(
                "globe",
                format!(
                    "It answers on ports {}, on your network only.",
                    hostsetup::and_list(&hostsetup::ports(s.os).iter().map(|p| p.to_string()).collect::<Vec<_>>())
                ),
            ));
        Strip {
            title: format!("Set up {this} as your Switchboard server"),
            sub: "This is what happens next. It takes about a minute.".into(),
            body: Some(body.into_any_element()),
            buttons: vec![
                self.to(c, "setup-back2", "Back", Page::Checks, false),
                main_btn(&t, "setup-run", "Set up")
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
                StepState::Now => ui::spinner(gpui::ElementId::from(format!("step-spin-{i}")), 16., t.accent),
                StepState::Done => badge(t.warm, "check"),
                StepState::Failed => badge(t.bad, "x"),
            };
            div().flex().items_center().gap(px(12.)).child(lead).child(
                ui::wrap(st.title.clone())
                    .flex_1()
                    .text_size(px(13.))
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
                .text_size(px(11.5))
                .text_color(if failed { t.ink2 } else { t.dim })
                .children(shown.into_iter().map(ui::wrap))
        });
        let (title, sub) = if failed {
            ("Setup didn't finish".into(), "Here's the last thing the installer said. Fix that, then try again.")
        } else if s.slow {
            (format!("Setting up {}", s.os.this_one()), "This is taking longer than usual. It's still working.")
        } else {
            (format!("Setting up {}", s.os.this_one()), "This takes about a minute. Keep the app open.")
        };
        let mut buttons = vec![];
        if failed {
            let close = side_btn(&t, "setup-fail-close", "Close")
                .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| this.close_setup(cx)));
            buttons = vec![close.into_any_element(), self.to(c, "setup-retry", "Try again", Page::Checks, true)];
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(div().flex().flex_col().gap(px(8.)).children(steps))
            .children(log);
        Strip { title, sub: sub.into(), body: Some(body.into_any_element()), buttons, ..Default::default() }
    }

    fn setup_options(&self, c: &Ctx, s: &Setup) -> Strip {
        let t = c.t;
        let cx = c.cx;
        let err = s.choices_err.clone().map(|e| ui::wrap(e).text_size(px(13.)).text_color(t.bad));
        let mut strip = Strip {
            title: "Optional settings".into(),
            sub: "Some of these send chat text to Claude or change your Claude setup, so nothing is on unless you \
                  turn it on."
                .into(),
            wide: true,
            ..Default::default()
        };
        let (Some(ch), Some((_, on_page, pages))) = (&s.choices, s.opt_page()) else {
            if err.is_some() {
                strip.buttons = vec![
                    self.to(c, "setup-opt-skip", "Skip", Page::Account, false),
                    main_btn(&t, "setup-opt-again", "Try again")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_options(cx)))
                        .into_any_element(),
                ];
                strip.body = err.map(|e| e.into_any_element());
            } else {
                strip.body = Some(ui::loading(&t, "setup-opt-load", "Asking the server").into_any_element());
            }
            return strip;
        };
        // Each switch is under its own flag: there's room for four, also on a page with fewer.
        let narrow = self.win_w < 940.;
        let cols = on_page.iter().filter_map(|&i| Some((&ch.rows[i], s.rows.get(i)?))).map(|(o, focus)| {
            let key = o.key.clone();
            let usage = if o.usage.is_empty() { "Uses none of your plan." } else { o.usage.as_str() };
            let sw = ui::switch(&t, gpui::ElementId::from(format!("setup-opt-{key}")), o.on, false)
                .track_focus(focus)
                .role(Role::Switch)
                .aria_label(o.label.clone())
                .aria_description(format!("{} {} {usage}", o.does, o.sends))
                .aria_toggled(if o.on { Toggled::True } else { Toggled::False })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.flip(&key, cx)));
            div()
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
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.ink),
                        )
                        .child(
                            ui::wrap(format!("{} {}", o.does, o.sends))
                                .text_size(px(12.5))
                                .line_height(relative(1.45))
                                .text_color(t.ink2),
                        )
                        .child(ui::wrap(usage.to_string()).text_size(px(12.)).text_color(t.dim)),
                )
        });
        let rows = div()
            .flex()
            .when(narrow, |d| d.flex_col().gap(px(14.)))
            .when(!narrow, |d| d.items_start().gap(px(28.)))
            .children(cols)
            .when(!narrow, |d| d.children((on_page.len()..4).map(|_| div().flex_1())));
        strip.body = Some(div().flex().flex_col().gap(px(12.)).child(rows).children(err).into_any_element());
        let last = s.opt + 1 >= pages;
        strip.hint = Some(format!("{} of {pages}", s.opt + 1));
        if ch.any() && last {
            let none =
                side_btn(&t, "setup-opt-none", "Turn all off").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    if let Some(c) = this.setup.as_mut().filter(|s| !s.saving).and_then(|s| s.choices.as_mut()) {
                        c.all_off();
                        cx.notify();
                    }
                }));
            strip.buttons.push(none.into_any_element());
        }
        if s.opt > 0 {
            let back = side_btn(&t, "setup-opt-back", "Back").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                if let Some(s) = this.setup.as_mut().filter(|s| !s.saving) {
                    s.opt = s.opt.saturating_sub(1);
                    s.turn(Page::Options);
                    cx.notify();
                }
            }));
            strip.buttons.push(back.into_any_element());
        }
        let label = match (last, ch.any()) {
            (false, _) => "Next",
            (true, true) => "Save and continue",
            (true, false) => "Leave them all off",
        };
        let next = main_btn(&t, "setup-opt-save", label)
            .when(s.saving, |b| b.opacity(0.6))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.next_options(cx)));
        strip.buttons.push(next.into_any_element());
        strip
    }

    fn setup_account(&self, c: &Ctx, _s: &Setup) -> Strip {
        let t = c.t;
        let row = |agent: Agent, name: &'static str| {
            let found = Self::account_here(c.app, agent);
            let waiting = found.as_ref().is_some_and(|(a, _)| c.app.sign_in_waiting(&a.id));
            let (said, act): (&str, Option<&'static str>) = match found.as_ref().map(|f| &f.1) {
                Some(State::SignedIn) => ("Signed in", None),
                _ if waiting => ("Finish in the window that opened", None),
                Some(State::NotInstalled) => ("Not on this computer", Some("How to install")),
                Some(State::SignedOut) => ("Not signed in", Some("Sign in")),
                Some(_) => ("Not known yet", Some("Open accounts")),
                None => ("Not found yet", Some("Open accounts")),
            };
            let on = matches!(found, Some((_, State::SignedIn)));
            let id = if agent == Agent::Claude { "setup-claude" } else { "setup-codex" };
            let button = act.map(|label| {
                ui::line_btn(&t, id, 32.)
                    .px(px(14.))
                    .role(Role::Button)
                    .aria_label(format!("{label}, {name}"))
                    .child(label)
                    .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| this.setup_sign_in(agent, cx)))
            });
            div()
                .min_h(px(52.))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(t.ink).child(name))
                        .child(ui::wrap(said).text_size(px(12.5)).text_color(if on { t.warm } else { t.ink2 })),
                )
                .when(on, |d| d.child(badge(t.warm, "check")))
                .children(button)
        };
        let body = div()
            .flex()
            .flex_col()
            .child(row(Agent::Claude, "Claude"))
            .child(div().h(px(1.)).bg(t.line))
            .child(row(Agent::Codex, "Codex"));
        let signed = [Agent::Claude, Agent::Codex]
            .iter()
            .any(|a| matches!(Self::account_here(c.app, *a), Some((_, State::SignedIn))));
        Strip {
            title: "Sign in to your accounts".into(),
            sub: "Chats on this computer use your own Claude or Codex account. One is enough.".into(),
            body: Some(body.into_any_element()),
            buttons: vec![self.to(c, "setup-acct-next", if signed { "Continue" } else { "Later" }, Page::Phone, true)],
            ..Default::default()
        }
    }

    /// An account's button: its sign-in, how to install its program, or the Accounts window for anything else.
    fn setup_sign_in(&mut self, agent: Agent, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        match (Self::account_here(app, agent), Self::here_name(app)) {
            (Some((_, State::NotInstalled)), _) => crate::state::open_link(cx, agent.install_url()),
            (Some((a, State::SignedOut)), Some(here)) => {
                let how = (agent == Agent::Codex).then_some("chatgpt");
                self.app.update(cx, |s, cx| s.start_sign_in(here, &a, how, cx));
            }
            _ => crate::accounts::open(None, cx),
        }
        cx.notify();
    }

    fn setup_phone(&self, c: &Ctx, s: &Setup) -> Strip {
        let t = c.t;
        let done = s.phone.is_some();
        let body = match &s.phone {
            Some(name) => done_line(&t, format!("{name} is connected.")),
            None => ui::wrap(hostsetup::find_tip(s.os))
                .text_size(px(13.))
                .line_height(relative(1.5))
                .text_color(t.ink2)
                .into_any_element(),
        };
        let add = side_btn(&t, "setup-phone-add", if done { "Add another" } else { "Add a phone" })
            .on_click(|_: &ClickEvent, _, cx| crate::settings::open_at(crate::settings::Section::Devices, cx));
        Strip {
            title: "Add your phone".into(),
            sub: "See your chats and answer them from the Switchboard app on your phone.".into(),
            body: Some(body),
            buttons: vec![
                add.into_any_element(),
                self.to(c, "setup-phone-next", if done { "Continue" } else { "Later" }, Page::Computers, true),
            ],
            ..Default::default()
        }
    }

    fn setup_computers(&self, c: &Ctx) -> Strip {
        let t = c.t;
        let mine = Self::here_name(c.app);
        let others: Vec<String> = c
            .app
            .snap
            .machines
            .iter()
            .filter(|m| mine.is_some() && Some(&m.name) != mine.as_ref())
            .map(|m| m.label.clone())
            .collect();
        let done = !others.is_empty();
        let body = if done {
            let are = if others.len() == 1 { "is" } else { "are" };
            done_line(&t, format!("{} {are} connected.", hostsetup::and_list(&others)))
        } else {
            ui::wrap("You get a code to type on the other computer. Nothing changes there until you do.")
                .text_size(px(13.))
                .line_height(relative(1.5))
                .text_color(t.ink2)
                .into_any_element()
        };
        let add = side_btn(&t, "setup-add", if done { "Add another" } else { "Add a computer" })
            .on_click(|_: &ClickEvent, _, cx| crate::files::open_pair(cx));
        Strip {
            title: "Add your other computers".into(),
            sub: "Chats can run on any computer you add, and you see all of them here.".into(),
            body: Some(body),
            buttons: vec![
                add.into_any_element(),
                self.to(c, "setup-computers-next", if done { "Continue" } else { "Later" }, Page::Chat, true),
            ],
            ..Default::default()
        }
    }

    fn setup_chat(&self, c: &Ctx) -> Strip {
        let t = c.t;
        let done = !c.app.snap.sessions().is_empty();
        let new = side_btn(&t, "setup-chat-new", "New chat")
            .on_click(c.cx.listener(|this, _: &ClickEvent, window, cx| this.open_new(None, window, cx)));
        Strip {
            title: if done { "Your chats are here" } else { "Start your first chat" }.into(),
            sub: "Pick a folder and say what you want done. The chat shows up on the board.".into(),
            buttons: vec![
                new.into_any_element(),
                self.to(c, "setup-chat-next", if done { "Continue" } else { "Later" }, Page::Done, true),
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
            let login =
                (!s.again).then(|| col("Starting at login", hostsetup::login_tip(s.os, s.install.by_hand), None));
            d.child(col("Keep it awake", awake, open)).children(login)
        });
        let said = s.choices.as_ref().map(|ch| ch.summary());
        let said = said.or_else(|| s.choices_err.clone());
        let cols = cols.children(said.map(|said| {
            let back = named(ui::line_btn(&t, "setup-opt-again", 30.).px(px(12.)), "Back to these settings")
                .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| this.open_options(cx)))
                .into_any_element();
            col("Optional settings", said, Some(back))
        }));
        Strip {
            title: if far || s.again {
                "You're set up".into()
            } else {
                format!("{} is your Switchboard server", capital(this))
            },
            sub: "You can go through setup again from Settings, Server.".into(),
            wide: true,
            body: Some(cols.into_any_element()),
            buttons: vec![
                main_btn(&t, "setup-done", "Open the board")
                    .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| this.close_setup(cx)))
                    .into_any_element(),
            ],
            ..Default::default()
        }
    }

    /// `shots` states for setup: SB_SHOT=setup=<again|intro|checking|checks|laptop|laptopyes|blocked|confirm|nohub|
    /// running|failed|options|options2|options3|account|phone|computers|chat|done|donelaptop>.
    pub fn shot_setup(&mut self, what: &str, cx: &mut Context<Self>) {
        self.find_shot = true;
        let run = self.find.start();
        self.find.finish(run, None);
        let mut s = Setup::new(cx);
        s.shot = true;
        s.kit_looked = true;
        s.kit = Some(Kit { root: PathBuf::from("/Applications/Switchboard.app/Contents/Resources/server-kit") });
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
            "blocked" => {
                good(&mut s);
                s.python = Some(Python::Missing(
                    "Python 3 comes with Apple's command line tools, which aren't installed yet.".into(),
                ));
                s.busy = Some(vec![8131]);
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
            "account" => s.page = Page::Account,
            "phone" => s.page = Page::Phone,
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
        .child(ui::wrap(title.to_string()).text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.ink))
        .child(ui::wrap(body).text_size(px(12.5)).line_height(relative(1.45)).text_color(t.ink2))
}

/// Something that's done, with a mark.
fn done_line(t: &Theme, text: String) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(badge(t.warm, "check"))
        .child(ui::wrap(text).text_size(px(14.)).font_weight(FontWeight::MEDIUM).text_color(t.ink))
        .into_any_element()
}

fn card(t: &Theme) -> gpui::Div {
    div().rounded(px(ui::R_CARD)).border_1().border_color(t.line).bg(t.panel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::Main;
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
            assert!(c.body.contains("may have been saved") && c.ok == "Close", "it could have left by now");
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
}
