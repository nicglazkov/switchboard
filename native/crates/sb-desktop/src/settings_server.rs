//! Settings > Server: the computer that runs Switchboard, for someone who never opens a terminal. Whether each part
//! is running, its version and a one-click update to the newest release (server/serverctl.py installs the kit the
//! signed list names), a restart, its logs, and its details to copy for a bug report.

use std::time::Duration;

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, div, prelude::*, px, relative,
};
use sb_core::api::{ApiServer, ApiServerUpdate};
use sb_core::update::ServerOffer;

use super::SettingsView;
use crate::state::AppState;
use crate::theme::{NUM, Theme};
use crate::ui;

/// How often the page asks while an update or a restart is under way, and how long it waits for the server to come
/// back before it says something went wrong.
const POLL: Duration = Duration::from_millis(1500);
const BACK_WITHIN: f64 = 180.;
const LOG_LINES: u32 = 300;

/// Whether the update being watched is over. `after` is the server's own start time of the update record that was
/// there before this one was asked for (0 when none), so the two clocks are never compared: a new record, with an
/// outcome, is the end.
fn update_finished(u: Option<&ApiServerUpdate>, after: f64) -> bool {
    u.is_some_and(|u| u.ok.is_some() && u.started > after)
}

fn restarted(previous: f64, current: f64, away: bool, elapsed: f64) -> bool {
    if previous > 0. && current > 0. {
        previous != current
    } else {
        away || elapsed > 12. // Older homes without a startup time.
    }
}

#[test]
fn a_network_gap_or_a_slow_reply_is_not_a_server_restart() {
    assert!(!restarted(100., 100., true, 15.));
    assert!(restarted(100., 105., false, 5.));
    assert!(restarted(0., 0., true, 5.));
}

/// An update the server is in the middle of (whoever started it).
fn update_running(i: &ApiServer) -> bool {
    i.update.as_ref().is_some_and(|u| u.ok.is_none() && u.started > 0.)
}

#[derive(Default)]
pub(super) struct Pane {
    /// The server's answer; `old` when it is from before 0.8.11 (no /api/server).
    info: Option<Result<ApiServer, String>>,
    old: bool,
    loading: bool,
    load_ticket: u64,
    checked_sync: f64,
    checked_offline: bool,
    offer: Option<Result<Option<ServerOffer>, String>>,
    checking: bool,
    /// An update or a restart was asked for at this time, and the page is watching for the server to come back.
    waiting: Option<(Kind, f64)>,
    /// The server stopped answering while it was being waited for (it is restarting).
    away: bool,
    sending: bool,
    error: Option<String>,
    restart_armed: Option<f64>,
    bundle_armed: Option<f64>,
    bundle_note: Option<String>,
    #[cfg(windows_kit)]
    remove_armed: Option<f64>,
    #[cfg(windows_kit)]
    removal_note: Option<String>,
    logs: Option<Logs>,
    /// Bumped when the page closes or starts watching anew, so an older watch stops.
    watch: u64,
}

impl Pane {
    fn lost_connection(&mut self, offline: bool) -> bool {
        if !offline {
            self.checked_offline = false;
        }
        offline && !self.checked_offline && !self.loading && !self.sending && self.waiting.is_none()
    }

    fn retry_after_sync(&self, synced: f64, connected: bool) -> bool {
        connected && !self.loading && !self.old && synced > self.checked_sync && matches!(self.info, Some(Err(_)))
    }

    fn finish_send(&mut self, section: super::Section) -> bool {
        self.sending = false;
        section == super::Section::Server
    }

    fn cancel_load(&mut self) {
        self.load_ticket = self.load_ticket.wrapping_add(1);
        self.loading = false;
    }

    fn finish_load(&mut self, ticket: u64) -> bool {
        if self.load_ticket != ticket {
            return false;
        }
        self.loading = false;
        true
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Update,
    Restart,
}

struct Logs {
    part: &'static str,
    text: Option<Result<String, String>>,
}

/// An update's steps as the page shows them, from selfupdate.py's.
const STEPS: [(&str, &[&str]); 4] = [
    ("Download", &["starting", "downloading"]),
    ("Check", &["unpacking", "checking"]),
    ("Install", &["server", "hub", "downloads"]),
    ("Restart", &["restarting", "starting_up"]),
];

fn step_index(step: &str) -> usize {
    if step == "done" {
        return STEPS.len();
    }
    STEPS.iter().position(|(_, s)| s.contains(&step)).unwrap_or(0)
}

fn size_text(b: u64) -> String {
    let g = b as f64 / 1e9;
    if g >= 10. {
        format!("{g:.0} GB")
    } else if g >= 1. {
        format!("{g:.1} GB")
    } else {
        format!("{:.0} MB", b as f64 / 1e6)
    }
}

fn uptime(started: f64, now: f64) -> String {
    let s = (now - started).max(0.);
    if s < 3600. {
        format!("{} min", (s / 60.).floor().max(1.))
    } else if s < 86400. {
        let h = (s / 3600.).floor();
        if h == 1. { "1 hour".into() } else { format!("{h} hours") }
    } else {
        let d = (s / 86400.).floor();
        if d == 1. { "1 day".into() } else { format!("{d} days") }
    }
}

fn mode_text(m: &str) -> &'static str {
    match m {
        "systemd" => "systemd user services",
        "launchd" => "LaunchAgents",
        "plain" => "background processes",
        "windows" => "Windows scheduled tasks",
        "checkout" => "a copy of the code",
        _ => "",
    }
}

/// The install line for a server that can't say it (from before 0.8.11).
fn install_line() -> String {
    format!(
        "curl -fsSL {}/releases/latest/download/get-server.sh | bash",
        sb_core::brand::HOMEPAGE.trim_end_matches('/')
    )
}

impl SettingsView {
    /// Opening the page: what the server says, and whether the signed list has a newer one.
    pub(super) fn server_open(&mut self, cx: &mut Context<Self>) {
        self.srv.error = None;
        self.server_load(true, cx);
        // Screenshots: SB_SHOT_SERVER_LOGS=1 opens with the logs showing.
        #[cfg(feature = "shots")]
        if std::env::var("SB_SHOT_SERVER_LOGS").is_ok_and(|v| v == "1") {
            self.server_logs("server", cx);
        }
    }

    pub(super) fn server_recovered(&mut self, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        if self.srv.lost_connection(app.error.is_some()) || self.srv.retry_after_sync(app.synced, app.error.is_none()) {
            self.server_load(false, cx);
        }
    }

    pub(super) fn server_close(&mut self) {
        #[cfg(windows_kit)]
        {
            self.srv.remove_armed = None;
        }
        self.srv.bundle_armed = None;
        self.srv.cancel_load();
        self.srv.watch += 1;
        self.srv.waiting = None;
        self.srv.restart_armed = None;
    }

    fn server_load(&mut self, offer_too: bool, cx: &mut Context<Self>) {
        if self.srv.loading {
            return;
        }
        self.srv.loading = true;
        self.srv.checked_sync = self.app.read(cx).synced;
        self.srv.checked_offline = self.app.read(cx).error.is_some();
        let ticket = self.srv.load_ticket;
        let epoch = self.machine_home;
        let core = self.app.read(cx).page_core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.server_info() }).await;
            let _ = this.update(cx, |v, cx| {
                if epoch != v.app.read(cx).prefs_epoch || !v.srv.finish_load(ticket) {
                    return;
                }
                v.srv.old = matches!(&res, Err(sb_core::net::CoreError::Server { status: 404, .. }));
                let ver = res.as_ref().map(|i| i.version.clone()).unwrap_or_default();
                // An update already under way (started from this page before it was left, or from another device)
                // is followed to its end, or its progress row would sit on one step.
                let running = res.as_ref().is_ok_and(update_running);
                if res.as_ref().is_ok_and(crate::home_update::checking) {
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(POLL).await;
                        let _ = this.update(cx, |v, cx| {
                            if ticket == v.srv.load_ticket && epoch == v.app.read(cx).prefs_epoch && !v.srv.sending {
                                v.server_load(false, cx);
                            }
                        });
                    })
                    .detach();
                }
                v.srv.info = Some(res.map_err(|e| e.to_string()));
                if running && v.srv.waiting.is_none() {
                    v.server_watch(Kind::Update, true, cx);
                }
                if offer_too {
                    v.server_check(ver, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn server_check(&mut self, ver: String, cx: &mut Context<Self>) {
        if self.srv.checking {
            return;
        }
        self.srv.checking = true;
        let epoch = self.machine_home;
        let core = self.app.read(cx).page_core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.server_offer(&ver) }).await;
            // Screenshots: SB_SHOT_SERVER_OFFER=<version> stands in for a newer kit in the signed list.
            #[cfg(feature = "shots")]
            let res = match std::env::var("SB_SHOT_SERVER_OFFER") {
                Ok(v) if !v.is_empty() => Ok(Some(ServerOffer {
                    version: v.clone(),
                    sha256: "0".repeat(64),
                    size: 7_400_000,
                    page: Some(format!("{}/releases/tag/v{v}", sb_core::brand::HOMEPAGE)),
                })),
                _ => res,
            };
            let _ = this.update(cx, |v, cx| {
                if epoch != v.app.read(cx).prefs_epoch {
                    return;
                }
                v.srv.checking = false;
                v.srv.offer = Some(res.map_err(|e| e.to_string()));
                cx.notify();
            });
        })
        .detach();
    }

    fn server_update(&mut self, o: ServerOffer, cx: &mut Context<Self>) {
        if self.srv.sending {
            return;
        }
        self.srv.sending = true;
        self.srv.error = None;
        cx.notify();
        let epoch = self.machine_home;
        let core = self.app.read(cx).page_core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.server_update(&o.version, &o.sha256) }).await;
            let _ = this.update(cx, |v, cx| {
                if epoch != v.app.read(cx).prefs_epoch || !v.srv.finish_send(v.section) {
                    return;
                }
                match res {
                    Ok(()) => v.server_watch(Kind::Update, false, cx),
                    Err(e) => v.srv.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn server_login(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.srv.sending || self.srv.loading || self.srv.waiting.is_some() {
            return;
        }
        self.srv.sending = true;
        self.srv.error = None;
        cx.notify();
        let epoch = self.machine_home;
        let core = self.app.read(cx).page_core.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { core.server_login(on) }).await;
            let _ = this.update(cx, |v, cx| {
                if epoch != v.app.read(cx).prefs_epoch || !v.srv.finish_send(v.section) {
                    return;
                }
                if let Err(e) = result {
                    v.srv.error = Some(e.to_string());
                }
                v.server_load(false, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn bundle_update(&mut self, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let Some(addr) = app.core.server().filter(|a| crate::state::installed_home(a)) else { return };
        let Some(n) = app.keys.node.as_ref().filter(|n| crate::update::home_helper(n)) else { return };
        let Some(id) = n.id.clone() else { return };
        if self.srv.sending || app.updating_helper || self.machine_home != app.prefs_epoch {
            return;
        }
        match super::arm_click(self.srv.bundle_armed, AppState::now()) {
            super::ArmClick::Go => {}
            super::ArmClick::Wait => return,
            super::ArmClick::Arm => {
                self.srv.bundle_armed = Some(AppState::now());
                self.disarm_later(cx);
                cx.notify();
                return;
            }
        }
        let node = app.node.clone();
        let core = app.page_core.clone();
        let epoch = app.prefs_epoch;
        self.srv.bundle_armed = None;
        self.srv.sending = true;
        self.srv.error = None;
        self.srv.bundle_note = Some("Updating this home computer…".into());
        self.app.update(cx, |s, _| s.updating_helper = true);
        let app = self.app.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let read = || core.server_info().map_err(|_| "Cannot reach the home server.");
                    let mut info = read()?;
                    let start = std::time::Instant::now();
                    while crate::home_update::checking(&info) && start.elapsed() < Duration::from_secs(35) {
                        std::thread::sleep(POLL);
                        info = read()?;
                    }
                    crate::home_update::install(&info, &addr, &*node, &id)?;
                    core.server_info()
                        .ok()
                        .filter(|i| {
                            i.version == crate::home_update::VERSION
                                && i.hub.running
                                && i.hub.version == crate::home_update::VERSION
                        })
                        .ok_or("Check the server and hub after restart.")?;
                    Ok::<_, &str>(())
                })
                .await;
            let ok = result.is_ok();
            app.update(cx, |s, cx| {
                s.updating_helper = false;
                s.check_computers(cx);
                cx.notify();
            });
            let _ = this.update(cx, |v, cx| {
                if epoch != v.app.read(cx).prefs_epoch {
                    return;
                }
                v.srv.sending = false;
                v.srv.bundle_note = None;
                match result {
                    Ok(()) => {
                        v.srv.bundle_note =
                            Some(format!("Installed server, hub, node and helper {}", crate::home_update::VERSION))
                    }
                    Err(e) => v.srv.error = Some(e.into()),
                }
                v.server_load(false, cx);
                cx.notify();
            });
            // The first look is while the helper is still reconnecting, and would call it offline until the next one.
            if ok {
                cx.background_executor().timer(Duration::from_secs(10)).await;
                app.update(cx, |s, cx| s.check_computers(cx));
            }
        })
        .detach();
    }

    fn server_restart(&mut self, cx: &mut Context<Self>) {
        if self.srv.sending {
            return;
        }
        let now = AppState::now();
        match super::arm_click(self.srv.restart_armed, now) {
            super::ArmClick::Go => {}
            super::ArmClick::Wait => return,
            super::ArmClick::Arm => {
                self.srv.restart_armed = Some(now);
                self.disarm_later(cx);
                cx.notify();
                return;
            }
        }
        self.srv.restart_armed = None;
        self.srv.sending = true;
        self.srv.error = None;
        cx.notify();
        let epoch = self.machine_home;
        let core = self.app.read(cx).page_core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.server_restart() }).await;
            let _ = this.update(cx, |v, cx| {
                if epoch != v.app.read(cx).prefs_epoch || !v.srv.finish_send(v.section) {
                    return;
                }
                match res {
                    Ok(()) => v.server_watch(Kind::Restart, false, cx),
                    Err(e) => v.srv.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks every POLL until the update has finished (or the restart is over) and the server answers again.
    /// `resume`: the update on the page is the one to follow (it was already running), not one just asked for.
    fn server_watch(&mut self, kind: Kind, resume: bool, cx: &mut Context<Self>) {
        self.srv.watch += 1;
        let ticket = self.srv.watch;
        let since = AppState::now();
        let info = self.srv.info.as_ref().and_then(|i| i.as_ref().ok());
        let previous = info.map_or(0., |i| i.started);
        let shown = info.and_then(|i| i.update.as_ref());
        let after = shown.map_or(0., |u| if resume { u.started - 0.001 } else { u.started });
        self.srv.waiting = Some((kind, since));
        self.srv.away = false;
        let epoch = self.machine_home;
        let core = self.app.read(cx).page_core.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let c = core.clone();
                let res = cx.background_executor().spawn(async move { c.server_info() }).await;
                let go_on = this.update(cx, |v, cx| {
                    if epoch != v.app.read(cx).prefs_epoch || v.srv.watch != ticket {
                        return false;
                    }
                    let now = AppState::now();
                    let done = match &res {
                        Err(_) => {
                            v.srv.away = true;
                            false
                        }
                        Ok(i) => {
                            let fin = match kind {
                                Kind::Restart => restarted(previous, i.started, v.srv.away, now - since),
                                Kind::Update => update_finished(i.update.as_ref(), after),
                            };
                            v.srv.info = Some(Ok(i.clone()));
                            v.srv.old = false;
                            fin
                        }
                    };
                    let late = now - since > BACK_WITHIN;
                    if done || late {
                        v.srv.waiting = None;
                        if late && !done {
                            v.srv.error = Some(if kind == Kind::Restart || v.srv.away {
                                "The server hasn't restarted yet. Wait a minute, then check your home computer.".into()
                            } else {
                                "The update is taking longer than usual. Check the update log.".into()
                            });
                        }
                        let ver = v.srv.info.as_ref().and_then(|i| i.as_ref().ok()).map(|i| i.version.clone());
                        if let Some(ver) = ver {
                            v.srv.offer = None;
                            v.server_check(ver, cx);
                        }
                        // The board's connection came through a restart too: look again now.
                        v.app.update(cx, |s, cx| s.refresh_in(Duration::from_millis(200), cx));
                    }
                    cx.notify();
                    !(done || late)
                });
                if !go_on.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn server_logs(&mut self, part: &'static str, cx: &mut Context<Self>) {
        self.srv.logs = Some(Logs { part, text: None });
        cx.notify();
        let epoch = self.machine_home;
        let core = self.app.read(cx).page_core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.server_logs(part, LOG_LINES) }).await;
            let _ = this.update(cx, |v, cx| {
                if epoch != v.app.read(cx).prefs_epoch {
                    return;
                }
                if let Some(l) = v.srv.logs.as_mut().filter(|l| l.part == part) {
                    l.text = Some(res.map_err(|e| e.to_string()));
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(windows_kit)]
    fn remove_home(&mut self, cx: &mut Context<Self>) {
        if self.srv.sending
            || self.srv.loading
            || self.srv.waiting.is_some()
            || !self.app.read(cx).core.server().as_deref().is_some_and(crate::state::installed_home)
            || self.machine_home != self.app.read(cx).prefs_epoch
        {
            return;
        }
        let now = AppState::now();
        match super::arm_click(self.srv.remove_armed, now) {
            super::ArmClick::Go => {}
            super::ArmClick::Wait => return,
            super::ArmClick::Arm => {
                self.srv.remove_armed = Some(now);
                self.disarm_later(cx);
                cx.notify();
                return;
            }
        }
        self.srv.remove_armed = None;
        self.srv.sending = true;
        self.srv.removal_note = Some("Removing the home server on this PC…".into());
        cx.notify();
        let epoch = self.machine_home;
        let app = self.app.clone();
        cx.spawn(async move |this, cx| {
            let ok = cx
                .background_executor()
                .spawn(async move {
                    use sb_core::hostsetup::{Kit, Os};
                    let Some(kit) = Kit::find() else { return false };
                    let (program, args) = kit.command(Os::Windows, false);
                    sb_core::quiet::command(program)
                        .args(args)
                        .args(["-Uninstall", "-DesktopRemoval"])
                        .output()
                        .is_ok_and(|out| out.status.success() && !sb_core::hostsetup::server_installed(Os::Windows))
                })
                .await;
            if ok {
                app.update(cx, |s, cx| {
                    if epoch == s.prefs_epoch {
                        s.removed_home(cx);
                    }
                });
                return;
            }
            let _ = this.update(cx, |v, cx| {
                if epoch != v.app.read(cx).prefs_epoch {
                    return;
                }
                v.srv.sending = false;
                v.srv.removal_note = Some(
                    "Removal could not finish. Check for another installation in progress or files in use.".into(),
                );
                cx.notify();
            });
        })
        .detach();
    }

    // ---------- the page ----------

    pub(super) fn server(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let now = AppState::now();
        if self.app.read(cx).settings.home_removed {
            return Self::head(
                t,
                "There is no home on this computer now",
                "Settings and history are still here. Go to the board to set up this computer or join another home.",
            )
            .into_any_element();
        }
        let addr = self.app.read(cx).core.server().unwrap_or_default();
        let sub = "The server runs on your home computer and connects your devices. Chats run on their own computers. \
                   Restarting the server briefly interrupts connections. Your chats normally keep running.";
        let page = div().child(Self::head(t, "Server", sub));
        #[cfg(windows_kit)]
        let page = page.when_some(self.srv.removal_note.clone(), |d, note| d.child(ui::wrap(note)));
        let info = match &self.srv.info {
            None => return page.child(ui::loading(t, "srv-loading", "Checking the server")).into_any_element(),
            Some(Err(_)) if self.srv.old => return page.child(self.server_old(t, &addr, cx)).into_any_element(),
            Some(Err(e)) => {
                let app = self.app.read(cx);
                if app.local_control().is_some() {
                    let note = match app.home_start {
                        Some(true) => "Starting Switchboard…",
                        Some(false) => "Could not start Switchboard. Check the home installation and try again.",
                        None => "This computer runs your home server. It is not responding.",
                    };
                    return page
                        .child(ui::wrap(note))
                        .child(ui::line_btn(t, "srv-start", 32.).child("Start Switchboard on this computer").on_click(
                            cx.listener(|v, _: &ClickEvent, _, cx| v.app.update(cx, |s, cx| s.start_home(cx))),
                        ))
                        .child(
                            ui::line_btn(t, "srv-retry", 32.)
                                .child("Try again")
                                .on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.server_load(true, cx))),
                        )
                        .into_any_element();
                }
                return page
                    .child(self.server_banner(
                        t,
                        "warn",
                        t.bad,
                        "Can't reach the server. Check that your home computer is on and connected, then try again.",
                        e,
                    ))
                    .child(
                        div().mt(px(12.)).child(
                            ui::line_btn(t, "srv-retry", 32.)
                                .aria_label("Try again")
                                .child("Try again")
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.server_load(true, cx))),
                        ),
                    )
                    .into_any_element();
            }
            Some(Ok(i)) => i,
        };
        let mut page = page.child(self.server_updates(t, info, now, cx)).child(self.server_status(t, info, &addr, now));
        if cfg!(target_os = "macos") && info.mode == "plain" && self.app.read(cx).local_control().is_some() {
            page = page.child(ui::wrap(
                "Start at login is off. After you restart this Mac, open Switchboard and click Start Switchboard.",
            ));
        }
        if info.mode == "windows" {
            let action = info.start_at_login.map(|on| {
                let busy = self.srv.sending || self.srv.loading || self.srv.waiting.is_some();
                ui::line_btn(t, "srv-login", 32.)
                    .child(if busy {
                        "Checking"
                    } else if on {
                        "Turn off"
                    } else {
                        "Turn on"
                    })
                    .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| v.server_login(!on, cx)))
                    .into_any_element()
            });
            let login = match info.start_at_login {
                Some(true) => "On. The server starts when you sign in. Turning this off leaves it running now.",
                Some(false) => manual_start_hint(self.app.read(cx).local_control().is_some()),
                None if crate::home_update::checking(info) => "Checking the sign-in tasks...",
                None => "Could not confirm the sign-in tasks. Check Task Scheduler on this PC.",
            };
            page = page.child(Self::group(t, "Windows home computer", None, vec![
                Self::crow(t, "Start at sign-in", Some(login.into()), action),
                Self::crow(t, "Availability", Some("This PC needs a signed-in user. Signing out or sleeping interrupts access and alerts.".into()), None),
                Self::crow(t, "Tool keys", Some("Set keys on the PC that runs the tool. Windows Credential Manager keeps them for that user.".into()), None),
                Self::crow(t, "Local terminals", Some("Windows cannot always identify the program in a terminal. Switchboard asks before closing an open shell.".into()), None),
            ]));
        }
        #[cfg(windows_kit)]
        if info.mode == "windows"
            && info.can_manage
            && crate::state::installed_home(&addr)
            && !update_running(info)
            && !self.srv.sending
            && self.srv.waiting.is_none()
            && sb_core::hostsetup::server_installed(sb_core::hostsetup::Os::Windows)
        {
            let armed = self.srv.remove_armed.is_some_and(|at| now - at < super::ARM_FOR);
            let remove = ui::line_btn(t, "remove-home", 32.)
                .child(if armed { "Click again to remove" } else { "Remove home server" })
                .on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.remove_home(cx)))
                .into_any_element();
            page = page.child(Self::crow(
                t,
                "Remove the home server from this PC",
                Some(
                    "Disconnects devices and removes the server, downloads and local link. Finish active work first. \
                      The app, helper, settings and history stay here."
                        .into(),
                ),
                Some(remove),
            ));
        }
        page.child(self.server_care(t, info, &addr, now, cx)).child(Self::setup_again(t)).into_any_element()
    }

    /// Setup, from its optional settings on, in the board window.
    fn setup_again(t: &Theme) -> AnyElement {
        let run = ui::line_btn(t, "srv-setup", 30.)
            .px(px(12.))
            .role(gpui::Role::Button)
            .aria_label("Run setup again")
            .child("Run setup again")
            .on_click(|_: &ClickEvent, _, cx| crate::state::open_setup_in_board(cx));
        let note = "Review optional settings, accounts, your phone and your other computers. Your current setup stays \
                    in place unless you change it.";
        let row = Self::crow(t, "Run setup again", Some(note.into()), Some(run.into_any_element()));
        Self::group(t, "Setup", None, vec![row])
    }

    /// A strip across the top: an icon in a tinted circle, a title and a line under it.
    fn server_banner(&self, t: &Theme, ic: &str, c: gpui::Hsla, title: &str, note: &str) -> AnyElement {
        div()
            .p(px(14.))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(px(ui::R_CARD))
            .border_1()
            .border_color(t.line)
            .bg(t.bg)
            .child(
                div()
                    .flex_none()
                    .size(px(34.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(c.alpha(if t.dark { 0.18 } else { 0.12 }))
                    .child(ui::icon(ic, 17., c)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(crate::ui::font(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink)
                            .child(title.to_string()),
                    )
                    .child(
                        ui::wrap(note.to_string())
                            .text_size(crate::ui::font(12.5))
                            .line_height(relative(1.45))
                            .text_color(t.dim),
                    ),
            )
            .into_any_element()
    }

    fn server_status(&self, t: &Theme, i: &ApiServer, addr: &str, now: f64) -> AnyElement {
        let restarting = self.srv.waiting.is_some() && self.srv.away;
        let hub_ok = !i.hub.installed || i.hub.running;
        let (ic, c, title) = if restarting {
            ("relaunch", t.cold, "Restarting".to_string())
        } else if hub_ok && i.downloads.running {
            ("check", t.warm, "Running".to_string())
        } else {
            ("warn", t.need, "Some server services aren't running".to_string())
        };
        let mut note = vec![];
        if !i.host.is_empty() {
            note.push(i.host.clone());
        }
        if !i.os.trim().is_empty() {
            note.push(i.os.trim().to_string());
        }
        if i.started > 0. && !restarting {
            note.push(format!("up {}", uptime(i.started, now)));
        }
        let dot = |on: bool| div().flex_none().size(px(8.)).rounded_full().bg(if on { t.warm } else { t.bad });
        let part = |on: bool, text: String| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(crate::ui::font(13.))
                .text_color(t.ink2)
                .child(dot(on))
                .child(text)
        };
        let hub_text = if !i.hub.installed {
            "The terminal service isn't installed. In-app terminals and computers linked through this service are \
             unavailable."
                .to_string()
        } else if !i.hub.running {
            "The terminal service has stopped. Restart the server to reconnect terminals and linked computers."
                .to_string()
        } else {
            let open = match i.hub.open {
                0 => "no terminals open".to_string(),
                1 => "1 terminal open".to_string(),
                n => format!("{n} terminals open"),
            };
            let linked = match i.hub.linked {
                0 => String::new(),
                1 => ", 1 computer linked".to_string(),
                n => format!(", {n} computers linked"),
            };
            format!("Running, {open}{linked}")
        };
        let mut rows = vec![
            Self::crow(
                t,
                "Address",
                None,
                Some(
                    div()
                        .font_family(NUM)
                        .text_size(crate::ui::font(12.5))
                        .text_color(t.ink2)
                        .child(addr.to_string())
                        .into_any_element(),
                ),
            ),
            Self::crow(
                t,
                "Terminals and linked computers",
                None,
                Some(part(!i.hub.installed || i.hub.running, hub_text).into_any_element()),
            ),
            Self::crow(
                t,
                "Downloads for adding computers",
                None,
                Some(
                    part(
                        i.downloads.running,
                        if i.downloads.running {
                            "Running".into()
                        } else {
                            "The download service has stopped. Restart the server.".into()
                        },
                    )
                    .into_any_element(),
                ),
            ),
        ];
        if let Some(d) = i.disk.as_ref().filter(|d| d.total > 0) {
            let low = d.free < 2_000_000_000;
            rows.push(Self::crow(
                t,
                "Disk space",
                low.then(|| {
                    "Disk space is low. Free some space on your home computer so Switchboard can save History and \
                     logs."
                        .to_string()
                }),
                Some(
                    div()
                        .text_size(crate::ui::font(13.))
                        .text_color(if low { t.bad } else { t.ink2 })
                        .child(format!("{} free of {}", size_text(d.free), size_text(d.total)))
                        .into_any_element(),
                ),
            ));
        }
        div()
            .flex()
            .flex_col()
            .child(self.server_banner(t, ic, c, &title, &note.join(" · ")))
            .child(Self::group(t, "Server services", None, rows))
            .into_any_element()
    }

    fn server_updates(&self, t: &Theme, i: &ApiServer, now: f64, cx: &Context<Self>) -> AnyElement {
        let ver = if i.version.is_empty() { "unknown".to_string() } else { i.version.clone() };
        let up = i.update.as_ref();
        let running = up.is_some_and(|u| u.ok.is_none()) || self.srv.waiting.is_some_and(|(k, _)| k == Kind::Update);
        let mut rows: Vec<AnyElement> = vec![];
        let app = self.app.read(cx);
        if let Some(note) = &self.srv.bundle_note {
            rows.push(ui::wrap(note.clone()).into_any_element());
        }
        if self.srv.sending && self.srv.bundle_note.is_some() {
            // The progress note replaces the button until installation finishes.
        } else if running {
            rows.push(self.server_progress(t, up, now));
        } else if crate::home_update::offered(i)
            && app.core.server().as_deref().is_some_and(crate::state::installed_home)
            && app.keys.node.as_ref().is_some_and(crate::update::home_helper)
        {
            let armed = self.srv.bundle_armed.is_some_and(|at| now - at < super::ARM_FOR);
            let button = ui::primary_btn(t, "srv-bundle", 32.)
                .child(if armed { "Confirm update" } else { "Update this home computer" })
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.bundle_update(cx)));
            rows.push(Self::crow(t, format!("Home {ver}, app {}", crate::home_update::VERSION),
                Some(if ver == crate::home_update::VERSION {
                    "Finish updating the helper and node. Chats and terminals may disconnect. Finish active work first."
                } else {
                    "Install the newer home software from this app. Chats and terminals may disconnect. Finish active work first."
                }.into()),
                Some(button.into_any_element())));
        } else if !i.can_manage {
            rows.push(Self::crow(t, format!("Version {ver}"), Some(i.why_not.clone().unwrap_or_default()), None));
            if i.mode != "windows" && i.mode != "checkout" {
                rows.push(self.server_line_row(t, &i.install_line));
            }
        } else {
            rows.push(self.server_offer_row(t, &ver, cx));
            // How the last update went, once, until a newer look replaces it.
            if let Some(u) = up.filter(|u| u.ok.is_some() && now - u.finished.unwrap_or(u.at) < 86400.) {
                rows.push(self.server_result_row(t, u));
            }
        }
        if let Some(e) = &self.srv.error {
            rows.push(
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .text_size(crate::ui::font(12.5))
                    .text_color(t.bad)
                    .child(ui::icon("warn", 14., t.bad))
                    .child(ui::wrap(e.clone()).line_height(relative(1.45)))
                    .into_any_element(),
            );
        }
        Self::group(t, "Updates", Some("Server updates use the same signed releases as the app."), rows)
    }

    fn server_offer_row(&self, t: &Theme, ver: &str, cx: &Context<Self>) -> AnyElement {
        let check = ui::ghost(t, "srv-check", Some(if self.srv.checking { "Checking" } else { "Check now" }), None)
            .h(crate::ui::font(32.))
            .px(px(10.))
            .text_size(crate::ui::font(13.))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                let ver =
                    this.srv.info.as_ref().and_then(|i| i.as_ref().ok()).map(|i| i.version.clone()).unwrap_or_default();
                this.server_check(ver, cx);
            }));
        match &self.srv.offer {
            Some(Ok(Some(o))) => {
                let o2 = o.clone();
                let page = o.page.clone();
                let ctl = div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when_some(page, |d, p| {
                        d.child(
                            ui::ghost(t, "srv-new", Some("What's new"), None)
                                .h(crate::ui::font(32.))
                                .px(px(10.))
                                .text_size(crate::ui::font(13.))
                                .on_click(move |_, _, cx| crate::state::open_link(cx, &p)),
                        )
                    })
                    .child(
                        ui::primary_btn(t, "srv-update", 32.)
                            .when(self.srv.sending, |d| d.opacity(0.6))
                            .child(ui::icon("update", 14., t.on_accent))
                            .child(if self.srv.sending { "Starting" } else { "Update server" })
                            .on_click(
                                cx.listener(move |this, _: &ClickEvent, _, cx| this.server_update(o2.clone(), cx)),
                            ),
                    );
                Self::crow(
                    t,
                    format!("Version {} is ready", o.version),
                    Some(format!(
                        "The server is on {ver}. Updating takes about a minute. Chats keep running and terminals \
                         reconnect automatically."
                    )),
                    Some(ctl.into_any_element()),
                )
            }
            Some(Ok(None)) => Self::crow(
                t,
                format!("Version {ver}"),
                Some(if sb_core::update::key().is_none() {
                    "This app can't verify server updates. Install a release with update support.".into()
                } else {
                    "No server update available.".into()
                }),
                Some(check.into_any_element()),
            ),
            Some(Err(e)) => Self::crow(
                t,
                format!("Version {ver}"),
                Some(format!("Couldn't check for server updates. {e} Try again.")),
                Some(check.into_any_element()),
            ),
            None => Self::crow(t, format!("Version {ver}"), Some("Checking for updates".into()), None),
        }
    }

    /// Download, Check, Install, Restart: done ones ticked, the current one with a spinner, and the download's bar.
    fn server_progress(&self, t: &Theme, u: Option<&ApiServerUpdate>, _now: f64) -> AnyElement {
        let step = u.map(|u| u.step.as_str()).unwrap_or("starting");
        let at = if self.srv.away { 3 } else { step_index(step) };
        let to = u.map(|u| u.version.clone()).unwrap_or_default();
        let mut steps = div().flex().items_center().gap(px(6.));
        for (n, (label, _)) in STEPS.iter().enumerate() {
            let (c, ic): (gpui::Hsla, Option<&str>) = if n < at {
                (t.warm, Some("check"))
            } else if n == at {
                (t.ink, None)
            } else {
                (t.faint, None)
            };
            if n > 0 {
                steps = steps.child(div().flex_none().w(px(18.)).h(px(1.)).bg(if n <= at { t.warm } else { t.line2 }));
            }
            steps = steps.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(crate::ui::font(12.5))
                    .text_color(c)
                    .when(n == at, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(match ic {
                        Some(i) => ui::icon(i, 13., c).into_any_element(),
                        None if n == at => ui::spinner(("srv-step", n), 13., t.accent),
                        None => div().flex_none().size(px(7.)).mx(px(3.)).rounded_full().bg(t.line2).into_any_element(),
                    })
                    .child(*label),
            );
        }
        let frac = u
            .filter(|u| u.step == "downloading" && u.total > 0)
            .map(|u| (u.got as f32 / u.total as f32).clamp(0.02, 1.));
        let note = match at {
            0 => "Downloading the server update".to_string(),
            1 => "Verifying the download".to_string(),
            2 => "Installing the server update".to_string(),
            _ => "Restarting the server. The app will reconnect.".to_string(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().text_size(crate::ui::font(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.ink).child(
                if to.is_empty() { "Updating the server".to_string() } else { format!("Updating the server to {to}") },
            ))
            .child(steps)
            .when_some(frac, |d, f| {
                d.child(
                    div()
                        .h(px(4.))
                        .rounded(px(2.))
                        .bg(t.track)
                        .child(div().h_full().w(relative(f)).rounded(px(2.)).bg(t.accent)),
                )
            })
            .child(div().text_size(crate::ui::font(12.5)).text_color(t.dim).child(note))
            .into_any_element()
    }

    fn server_result_row(&self, t: &Theme, u: &ApiServerUpdate) -> AnyElement {
        let ok = u.ok == Some(true);
        let text = if ok {
            if u.from.is_empty() {
                format!("Updated to {}", u.version)
            } else {
                format!("Updated from {} to {}", u.from, u.version)
            }
        } else {
            format!(
                "Couldn't finish updating to {}. {} Check the server log.",
                u.version,
                u.error.clone().unwrap_or_default()
            )
        };
        div()
            .flex()
            .items_start()
            .gap(px(8.))
            .text_size(crate::ui::font(12.5))
            .text_color(if ok { t.ink2 } else { t.bad })
            .child(ui::icon(if ok { "check" } else { "warn" }, 14., if ok { t.warm } else { t.bad }))
            .child(ui::wrap(text).line_height(relative(1.45)))
            .into_any_element()
    }

    /// The install line, to run once on the server, with Copy.
    fn server_line_row(&self, t: &Theme, line: &str) -> AnyElement {
        let copy = line.to_string();
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(ui::R_CTRL))
                    .bg(t.panel)
                    .border_1()
                    .border_color(t.line)
                    .font_family(NUM)
                    .text_size(crate::ui::font(12.))
                    .text_color(t.ink2)
                    .child(ui::wrap(line.to_string())),
            )
            .child(
                ui::line_btn(t, "srv-copy-line", 32.)
                    .child(ui::icon("copy", 13., t.dim))
                    .aria_label("Copy command")
                    .child("Copy command")
                    .on_click(move |_, _, cx| crate::state::copy_text(cx, copy.clone())),
            )
            .into_any_element()
    }

    /// A server from before 0.8.11: it can't say its version or update itself, so it is updated once by hand.
    fn server_old(&self, t: &Theme, _addr: &str, cx: &Context<Self>) -> AnyElement {
        let line = install_line();
        div()
            .flex()
            .flex_col()
            .child(self.server_banner(
                t,
                "update",
                t.accent,
                "Update this server manually",
                "This server is older than 0.8.11. Run this command once on your home computer to keep your settings, \
                 computers and History. Later updates can run here if supported.",
            ))
            .child(Self::group(t, "Update command", None, vec![self.server_line_row(t, &line)]))
            .child(
                div().mt(px(14.)).flex().gap(px(8.)).child(
                    ui::line_btn(t, "srv-recheck", 32.)
                        .child(ui::icon("update", 13., t.dim))
                        .aria_label("Check again")
                        .child("Check again")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.server_load(true, cx))),
                ),
            )
            .into_any_element()
    }

    fn server_care(&self, t: &Theme, i: &ApiServer, addr: &str, now: f64, cx: &Context<Self>) -> AnyElement {
        let mut rows = vec![];
        if i.can_manage {
            let armed = self.srv.restart_armed.is_some_and(|at| now - at < super::ARM_FOR);
            let busy = self.srv.waiting.is_some() || self.srv.sending || update_running(i);
            let btn = ui::line_btn(t, "srv-restart", 32.)
                .when(armed, |d| d.text_color(t.bad))
                .when(busy, |d| d.opacity(0.5))
                .child(ui::icon("relaunch", 13., if armed { t.bad } else { t.dim }))
                .child(if armed { "Confirm restart" } else { "Restart" });
            let btn = if busy {
                btn
            } else {
                btn.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.server_restart(cx)))
            };
            rows.push(Self::crow(
                t,
                "Restart the server",
                Some("Connections pause briefly while the server restarts. Terminals reconnect automatically.".into()),
                Some(btn.into_any_element()),
            ));
        }
        let open = self.srv.logs.is_some();
        rows.push(Self::crow(
            t,
            "Logs",
            Some("Check recent server activity and errors.".into()),
            Some(
                ui::line_btn(t, "srv-logs", 32.)
                    .child(ui::icon(if open { "up" } else { "down" }, 12., t.dim))
                    .child(if open { "Hide logs" } else { "Show logs" })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if this.srv.logs.is_some() {
                            this.srv.logs = None;
                            cx.notify();
                        } else {
                            this.server_logs("server", cx);
                        }
                    }))
                    .into_any_element(),
            ),
        ));
        if let Some(l) = &self.srv.logs {
            rows.push(self.server_log_view(t, l, cx));
        }
        let details = server_details(i, addr);
        rows.push(Self::crow(
            t,
            "Details for a bug report",
            Some(
                "Copy server details for a bug report. These include the server address, computer name, system, \
                 versions, how the server runs, service status and the last update, when available. Review them \
                 before sharing."
                    .into(),
            ),
            Some(
                ui::line_btn(t, "srv-copy", 32.)
                    .child(ui::icon("copy", 13., t.dim))
                    .aria_label("Copy server details")
                    .child("Copy server details")
                    .on_click(move |_, _, cx| crate::state::copy_text(cx, details.clone()))
                    .into_any_element(),
            ),
        ));
        rows.push(Self::crow(
            t,
            "Help",
            Some("Installing, updating and moving the server.".into()),
            Some(
                ui::ghost(t, "srv-help", Some("Server guide"), Some("docs"))
                    .h(crate::ui::font(32.))
                    .px(px(10.))
                    .text_size(crate::ui::font(13.))
                    .on_click(|_, _, cx| crate::state::open_link(cx, &sb_core::brand::docs("updates/#the-server")))
                    .into_any_element(),
            ),
        ));
        Self::group(t, "Maintenance", None, rows)
    }

    fn server_log_view(&self, t: &Theme, l: &Logs, cx: &Context<Self>) -> AnyElement {
        let (hover, sel) = (t.hover, t.sel);
        let mut tabs = div().flex().flex_wrap().items_center().gap(px(2.));
        for (part, label) in [("server", "Server"), ("hub", "Terminals"), ("downloads", "Downloads")] {
            let on = l.part == part;
            tabs = tabs.child(
                ui::focusable_flat(div().id(SharedString::from(format!("srv-log-{part}"))), t)
                    .role(gpui::Role::Tab)
                    .aria_label(label)
                    .aria_selected(on)
                    .h(crate::ui::font(26.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .rounded(px(ui::R_ITEM))
                    .cursor_pointer()
                    .text_size(crate::ui::font(12.5))
                    .when(on, |d| d.bg(sel).text_color(t.ink).font_weight(FontWeight::SEMIBOLD))
                    .when(!on, |d| d.text_color(t.dim).hover(move |s| s.bg(hover)))
                    .active(|d| d.opacity(0.8))
                    .child(label)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.server_logs(part, cx))),
            );
        }
        let part = l.part;
        let text = match &l.text {
            Some(Ok(s)) => s.clone(),
            _ => String::new(),
        };
        let body = match &l.text {
            None => ui::loading(t, "srv-log-loading", "Loading the log").into_any_element(),
            Some(Err(e)) => {
                div().text_size(crate::ui::font(12.5)).text_color(t.bad).child(e.clone()).into_any_element()
            }
            Some(Ok(s)) if s.trim().is_empty() => div()
                .text_size(crate::ui::font(12.5))
                .text_color(t.faint)
                .child("No log entries yet.")
                .into_any_element(),
            Some(Ok(s)) => div()
                .font_family(NUM)
                .text_size(crate::ui::font(11.5))
                .line_height(relative(1.5))
                .text_color(t.ink2)
                .children(s.lines().rev().map(|line| ui::wrap(line.to_string())))
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_y(px(6.))
                    .child(tabs)
                    .child(div().flex_1())
                    .child(div().mr(px(6.)).text_size(crate::ui::font(12.)).text_color(t.faint).child("Newest first"))
                    .child(
                        ui::ghost(t, "srv-log-refresh", Some("Refresh"), Some("update"))
                            .h(crate::ui::font(28.))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.server_logs(part, cx))),
                    )
                    .child(
                        ui::ghost(t, "srv-log-copy", Some("Copy log"), Some("copy"))
                            .h(crate::ui::font(28.))
                            .on_click(move |_, _, cx| crate::state::copy_text(cx, text.clone())),
                    ),
            )
            .child(
                div()
                    .id("srv-log-text")
                    .h(px(300.))
                    .overflow_y_scroll()
                    .p(px(10.))
                    .rounded(px(ui::R_CTRL))
                    .bg(t.panel)
                    .border_1()
                    .border_color(t.line)
                    .child(body),
            )
            .into_any_element()
    }
}

/// What "Copy details" puts on the clipboard.
fn server_details(i: &ApiServer, addr: &str) -> String {
    let mut out = vec![
        format!(
            "Switchboard server {}{}",
            if i.version.is_empty() { "(version unknown)" } else { &i.version },
            if i.commit.is_empty() { String::new() } else { format!(" ({})", i.commit) }
        ),
        format!("Address: {addr}"),
        format!("Host: {}, {}", i.host, i.os.trim()),
        format!("Runs as: {} ({})", mode_text(&i.mode), i.mode),
        format!("Python: {}", i.python),
        format!(
            "Hub: {}",
            if !i.hub.installed {
                "not installed".to_string()
            } else if i.hub.running {
                format!("running {}, {} open, {} linked", i.hub.version, i.hub.open, i.hub.linked)
            } else {
                "not running".to_string()
            }
        ),
        format!("Downloads: {}", if i.downloads.running { "running" } else { "not running" }),
        format!("App: Switchboard {}", sb_core::version()),
    ];
    if let Some(u) = &i.update {
        out.push(format!(
            "Last update: {} to {}, {}",
            if u.from.is_empty() { "?" } else { &u.from },
            u.version,
            match u.ok {
                Some(true) => "done".to_string(),
                Some(false) => format!("failed: {}", u.error.clone().unwrap_or_default()),
                None => format!("at {}", u.step),
            }
        ));
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaving_server_settings_during_a_send_skips_follow_up_requests() {
        let mut pane = Pane { sending: true, ..Default::default() };
        assert!(!pane.finish_send(super::super::Section::Appearance));
        assert!(!pane.sending);
        pane.sending = true;
        assert!(pane.finish_send(super::super::Section::Server));
        assert!(!pane.sending);
    }

    #[test]
    fn a_closed_page_cannot_restart_its_watch_or_clear_a_new_load() {
        let mut pane = super::Pane::default();
        let old = pane.load_ticket;
        pane.cancel_load();
        pane.loading = true;
        assert!(!pane.finish_load(old));
        assert!(pane.loading);
        assert!(pane.finish_load(pane.load_ticket));
    }

    #[test]
    fn an_update_is_over_when_its_own_record_has_an_outcome() {
        let rec = |started: f64, ok: Option<bool>| ApiServerUpdate { started, ok, ..Default::default() };
        // Asked for just now; the page still showed last week's finished update.
        assert!(!update_finished(Some(&rec(1000., Some(true))), 1000.), "that is the old one");
        assert!(!update_finished(Some(&rec(5000., None)), 1000.), "the new one is still going");
        assert!(update_finished(Some(&rec(5000., Some(true))), 1000.));
        assert!(update_finished(Some(&rec(5000., Some(false))), 1000.), "a failed one is over too");
        assert!(!update_finished(None, 0.));
        // Found running when the page opened: followed from just before its start.
        assert!(update_finished(Some(&rec(5000., Some(true))), 5000. - 0.001));
        // The server's clock an hour off this one's changes nothing: only its own times are compared.
        assert!(update_finished(Some(&rec(5000. - 3600., Some(true))), 1000. - 3600.));

        let mut i = ApiServer::default();
        assert!(!update_running(&i));
        i.update = Some(rec(5000., None));
        assert!(update_running(&i), "Restart waits for it");
        i.update = Some(rec(5000., Some(true)));
        assert!(!update_running(&i));
    }

    #[test]
    fn steps_follow_the_updater() {
        assert_eq!(step_index("downloading"), 0);
        assert_eq!(step_index("checking"), 1);
        assert_eq!(step_index("hub"), 2);
        assert_eq!(step_index("starting_up"), 3);
        assert_eq!(step_index("done"), 4);
    }

    #[test]
    fn uptime_reads_plainly() {
        assert_eq!(uptime(0., 90.), "1 min");
        assert_eq!(uptime(0., 3600. * 5.), "5 hours");
        assert_eq!(uptime(0., 86400. * 3.), "3 days");
        assert_eq!(size_text(120_000_000_000), "120 GB");
        assert_eq!(size_text(1_500_000_000), "1.5 GB");
    }

    #[test]
    fn the_install_line_comes_from_the_homepage() {
        assert!(install_line().starts_with("curl -fsSL https://"));
        assert!(install_line().ends_with("/releases/latest/download/get-server.sh | bash"));
    }
}

#[cfg(test)]
#[gpui::test]
fn a_home_change_discards_server_actions_and_pending_replies(cx: &mut gpui::TestAppContext) {
    let w = super::view_tests::settings(super::Section::Appearance, cx);
    w.update(cx, |v, _, cx| {
        v.srv.restart_armed = Some(AppState::now());
        v.srv.info = Some(Err("Old server".into()));
        v.srv.waiting = Some((Kind::Restart, AppState::now()));
        v.server_logs("server", cx);
        v.server_load(false, cx);
        v.app.update(cx, |s, cx| {
            s.prefs_epoch += 1;
            cx.notify();
        });
    })
    .unwrap();
    cx.run_until_parked();
    w.read_with(cx, |v, _| {
        assert!(v.srv.info.is_none() && v.srv.logs.is_none());
        assert!(v.srv.restart_armed.is_none() && v.srv.waiting.is_none() && !v.srv.loading);
    })
    .unwrap();
}

#[test]
fn first_sync_after_failure_reloads_server_details() {
    let mut pane = Pane { checked_sync: 20., info: Some(Err("offline".into())), ..Default::default() };
    assert!(!pane.retry_after_sync(20., true));
    assert!(!pane.retry_after_sync(21., false));
    assert!(pane.retry_after_sync(21., true));
    pane.loading = true;
    assert!(!pane.retry_after_sync(21., true));
    pane.loading = false;
    pane.old = true;
    assert!(!pane.retry_after_sync(21., true));
}

#[test]
fn an_open_server_pane_checks_once_when_the_board_goes_offline() {
    let mut pane = Pane::default();
    assert!(!pane.lost_connection(false));
    assert!(pane.lost_connection(true));
    pane.checked_offline = true;
    assert!(!pane.lost_connection(true));
    assert!(!pane.lost_connection(false));
    assert!(pane.lost_connection(true));
}

fn manual_start_hint(local: bool) -> &'static str {
    if local {
        "Off. After signing in, open Switchboard and click Start Switchboard on the board."
    } else {
        "Off. Turn on to start Switchboard automatically when you sign in."
    }
}

#[test]
fn manual_start_points_to_the_local_button_only() {
    assert!(manual_start_hint(true).contains("Start Switchboard"));
    assert!(!manual_start_hint(false).contains("Start Switchboard"));
    assert!(!manual_start_hint(true).contains(".ps1"));
}
