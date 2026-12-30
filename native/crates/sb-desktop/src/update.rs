//! Updates in the app (docs/architecture.md, Updates). It looks for a newer build a little after launch and then
//! once a day, and offers it in the header: "Restart to update" installs it now and opens it, "Install on quit"
//! installs it when Switchboard quits. Nothing is installed until the user picks one. sb-core's update.rs checks the
//! signed list, downloads and swaps; this file unpacks the download, makes sure the new build runs, and handles
//! the first start after an install (the old build comes back if the new one never reports healthy).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::*, px, relative,
};
use sb_core::update::{self as up, Offer};

use crate::state::AppState;
use crate::ui;
use crate::view::{BoardView, Ctx};

/// A new build that has run this long without crashing counts as healthy, and the old copy goes.
const HEALTHY_AFTER: Duration = Duration::from_secs(20);
/// Cancelled or abandoned update downloads older than this are swept at launch (#268).
const STALE_DOWNLOAD_AGE: Duration = Duration::from_secs(7 * 86400);

// Fixed notices only. Installer diagnostics can contain private paths.
fn mark_failure(path: &Path) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, b"1");
}

fn finish_saves() {
    if !crate::save::finish()
        && let Some(state) = up::state_path()
    {
        mark_failure(&state.with_extension("save-incomplete"));
    }
}

fn quit_notice(state: &Path, rollback: Option<String>) -> Option<String> {
    let mut notes = Vec::new();
    for (ext, words) in [
        ("save-incomplete", "Your last edit may be missing. Check your drafts."),
        ("install-failed", "The update didn’t install on quit. Try again in Settings > Updates."),
    ] {
        if std::fs::remove_file(state.with_extension(ext)).is_ok() {
            notes.push(words.to_owned());
        }
    }
    if let Some(version) = rollback {
        notes.push(format!("{} To try it again, open Settings, then Updates.", rolled_back_words(&version)));
    }
    (!notes.is_empty()).then(|| notes.join(" "))
}

#[test]
fn quit_notices_are_independent_and_shown_once() {
    let dir = std::env::temp_dir().join(sb_core::talk::new_id());
    let state = dir.join("update.json");
    mark_failure(&state.with_extension("save-incomplete"));
    mark_failure(&state.with_extension("install-failed"));
    let text = quit_notice(&state, Some("2.0".into())).unwrap();
    assert!(text.contains("Version 2.0") && text.contains("restored"));
    assert!(text.contains("edit") && text.contains("update"));
    assert!(quit_notice(&state, None).is_none());
    std::fs::remove_dir(dir).unwrap();
}

/// When the download is done: install now and reopen, or wait for quit.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Then {
    Restart,
    OnQuit,
}

#[derive(Clone, Default)]
pub enum Upd {
    #[default]
    Idle,
    Getting {
        got: Arc<AtomicU64>,
        total: Arc<AtomicU64>,
        then: Then,
    },
    /// Downloaded, checked and unpacked; it goes in when Switchboard quits.
    OnQuit(Box<Staged>),
    Failed(String),
}

/// A checked build unpacked beside the one it replaces, ready for the swap.
#[derive(Clone)]
pub struct Staged {
    new: PathBuf,
    target: PathBuf,
    offer: Offer,
    /// Folders to delete once it is in place.
    scratch: Vec<PathBuf>,
    _guard: Arc<std::fs::File>,
}

/// Before any window: handles the first start after an install (sb_core::update::at_launch). When the new build
/// failed its first run, this puts the old one back, opens it and exits.
pub fn at_launch() {
    // An update cut off between its two renames left this app under its kept-copy name: give it its own back.
    if let Ok(app) = this_app() {
        up::restore_if_stranded(up::kind(), &app);
    }
    let Some(state) = up::state_path() else { return };
    if let Some(back) = up::at_launch(up::kind(), &state, up::this_build()) {
        if let Err(e) = open_app(&back) {
            log::error!("could not open the previous version again: {e}");
        }
        std::process::exit(0);
    }
    if up::load_state(&state).pending.is_none()
        && let Ok(app) = this_app()
        && let Some(folder) = app.parent()
    {
        sweep_stale_staging_in(folder, Some(&app), download_dir().as_deref(), SystemTime::now());
    }
    // The Linux app had the name of the server's command (sb_core::linuxname). Not while an update is on trial: its
    // record names the old place, for going back.
    #[cfg(target_os = "linux")]
    if up::load_state(&state).pending.is_none()
        && let (Some(home), Ok(app), Ok(me)) =
            (std::env::var_os("HOME"), this_app(), std::fs::metadata("/proc/self/exe"))
        && let Some(new) = sb_core::linuxname::settle(Path::new(&home), &app, &me)
    {
        log::info!("the app moved from {} to {}", app.display(), new.display());
    }
}

fn own_helper(item: &up::ComputerUpdate, node: &sb_core::keys::NodeStatus) -> bool {
    item.kind == "helper"
        && item.state == "ready"
        && item.want.as_deref() == Some(env!("CARGO_PKG_VERSION"))
        && home_helper(node)
        && node.machine.as_deref().is_some_and(|m| item.id.strip_prefix("helper:") == Some(m))
}

pub(crate) fn home_helper(node: &sb_core::keys::NodeStatus) -> bool {
    node.role == sb_core::keys::Role::Home
        && node.home.is_none()
        && node.id.is_some()
        && node.machine.as_deref().is_some_and(|m| !m.is_empty())
}

fn update_local(item: &up::ComputerUpdate, node: &dyn sb_core::keys::NodeControl, id: Option<String>) -> bool {
    use sb_core::hostsetup::Kit;
    let Some(kit) = Kit::find() else { return false };
    let valid = || node.status().is_ok_and(|n| n.id == id && own_helper(item, &n));
    install_parts(&kit, item.needs_code == Some(true), valid)
}

pub(crate) fn install_parts(kit: &sb_core::hostsetup::Kit, link: bool, valid: impl Fn() -> bool) -> bool {
    use sb_core::quiet;
    let (mut install, file) = if cfg!(windows) {
        let mut cmd = quiet::command("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(kit.root.join("scripts/install/install-agent.ps1"))
            .args(["-Bundled", "-Update"]);
        (cmd, "switchboard-node.exe")
    } else {
        let mut cmd = quiet::command("/bin/bash");
        cmd.arg(kit.root.join("scripts/install/install-agent.sh")).args(["--bundled", "--update"]);
        (cmd, if cfg!(target_os = "macos") { "switchboard-node-mac" } else { "switchboard-node-linux" })
    };
    let program = kit.root.join("native/dist").join(file);
    valid()
        && (!link || program.is_file())
        && install.output().is_ok_and(|o| o.status.success())
        && (!link || (valid() && quiet::command(program).arg("install").output().is_ok_and(|o| o.status.success())))
}

impl AppState {
    fn update_helper(&mut self, item: up::ComputerUpdate, cx: &mut Context<Self>) {
        let Some(n) = self.keys.node.as_ref() else { return };
        if !own_helper(&item, n)
            || self.updating_helper
            || !self.core.server().as_deref().is_some_and(crate::state::installed_home)
            || !self.pending_updates.iter().any(|p| p.id == item.id && p.target == item.target && p.state == "ready")
        {
            return;
        }
        let id = n.id.clone();
        let node = self.node.clone();
        self.updating_helper = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let ok = cx.background_executor().spawn(async move { update_local(&item, &*node, id) }).await;
            let _ = this.update(cx, |s, cx| {
                s.updating_helper = false;
                s.toast(
                    if ok {
                        "Helper updated on this computer"
                    } else {
                        "Couldn’t update this helper. Check the installation and try again."
                    },
                    None,
                    !ok,
                    cx,
                );
                s.check_computers(cx);
                cx.notify();
            });
            // The first look is while the helper is still reconnecting, and would call it offline until the next one.
            if ok {
                cx.background_executor().timer(Duration::from_secs(10)).await;
                let _ = this.update(cx, |s, cx| s.check_computers(cx));
            }
        })
        .detach();
    }

    /// The healthy report and Install on quit, set up once at start.
    pub fn update_hooks(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(HEALTHY_AFTER).await;
            healthy();
        })
        .detach();
        // A new version that didn't start was put back: said once, and kept for Settings > Updates.
        if let Some(state) = up::state_path() {
            if let Some(note) = quit_notice(&state, up::take_rollback_news(&state)) {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                    let _ = this.update(cx, |s, cx| s.toast(note, None, true, cx));
                })
                .detach();
            }
            let st = up::load_state(&state);
            self.rolled_back = st.bad_build.is_some().then(|| st.bad_version.unwrap_or_default());
        }
        cx.on_app_quit(|s, _| {
            s.typed_flush();
            finish_saves();
            // A clean quit counts as a healthy run too.
            healthy();
            if let Upd::OnQuit(st) = &s.upd {
                match swap(st) {
                    Ok(_) => log::info!("update: {} installed on quit", st.offer.version),
                    Err(e) => {
                        if let Some(state) = up::state_path() {
                            mark_failure(&state.with_extension("install-failed"));
                        }
                        log::error!("update on quit: {e}");
                    }
                }
            }
            async {}
        })
        .detach();
    }

    /// Looks for a newer build when one is due (a little after launch, then daily, and sooner after one that
    /// failed), one look at a time.
    pub fn check_update(&mut self, cx: &mut Context<Self>) {
        let now = AppState::now();
        if self.pending_at.is_none_or(|at| now < at || now - at >= 55.) {
            self.check_computers(cx);
        }
        if up::check_due(now, self.update_started, self.update_at, self.update_fails, self.update_busy) {
            self.check_offers(cx);
        }
    }

    /// Looks now (Settings > Updates, Check now), unless a look is already under way.
    pub fn look_for_update(&mut self, cx: &mut Context<Self>) {
        if self.settings.deferred_build.take().is_some() {
            self.save_settings();
        }
        self.check_computers(cx);
        self.check_offers(cx);
    }

    // A package-managed desktop still has a home server and helpers.
    pub(crate) fn check_computers(&mut self, cx: &mut Context<Self>) {
        self.pending_at = Some(AppState::now());
        self.pending_seq += 1;
        let seq = self.pending_seq;
        let client = self.page_core.clone();
        let local = self.core.server().as_deref().is_some_and(crate::state::installed_home);
        cx.spawn(async move |this, cx| {
            if local {
                let core = client.clone();
                let home = cx.background_executor().spawn(async move { core.server_info() }).await;
                let _ = this.update(cx, |app, cx| {
                    if app.pending_seq == seq
                        && let Ok(info) = home
                    {
                        app.home_offer = app
                            .keys
                            .node
                            .as_ref()
                            .filter(|n| home_helper(n))
                            .and_then(|_| crate::home_update::notice(&info));
                        cx.notify();
                    }
                });
            }
            let pending = cx.background_executor().spawn(async move { client.pending_updates() }).await;
            let _ = this.update(cx, |app, cx| {
                if app.pending_seq != seq {
                    return;
                }
                let Ok(list) = pending else {
                    app.pending_warning = Some(if app.pending_updates.is_empty() {
                        "Couldn’t check for computer updates.".into()
                    } else {
                        "Couldn’t check updates. Showing the last list.".into()
                    });
                    cx.notify();
                    return;
                };
                app.pending_warning = list
                    .error
                    .as_ref()
                    .filter(|e| !e.is_empty())
                    .map(|_| "Couldn’t check the server release. The list may be out of date.".into());
                app.pending_updates = computer_offers(list, &app.pending_updates);
                cx.notify();
            });
        })
        .detach();
    }

    fn check_offers(&mut self, cx: &mut Context<Self>) {
        if up::off_reason().is_some() || self.update_busy {
            return;
        }
        self.update_at = Some(AppState::now());
        self.update_busy = true;
        cx.notify();
        let core = self.core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let bad = up::state_path().and_then(|p| up::load_state(&p).bad_build);
                    core.update_offer(bad.as_deref())
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.update_busy = false;
                s.update_err = res.as_ref().err().map(|e| e.to_string());
                s.update_fails = if res.is_err() { s.update_fails.saturating_add(1) } else { 0 };
                match res {
                    // A download or a queued install keeps the offer it is for.
                    Ok(o) => replace_offer(&mut s.update, &mut s.upd, o),
                    Err(e) => log::info!("update check: {e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Settings > Updates, Try it again: the version that was put back may be offered once more.
    pub fn retry_rolled_back(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = up::state_path()
            && let Err(e) = up::forget_bad(&state)
        {
            self.toast("Couldn't allow this version again. Try again.", Some(e.to_string()), true, cx);
            return;
        }
        self.rolled_back = None;
        self.look_for_update(cx);
        cx.notify();
    }

    /// Restart to update or Install on quit: download (resuming), check, unpack, make sure it runs; then install
    /// and reopen, or wait for quit.
    pub fn run_update(&mut self, then: Then, cx: &mut Context<Self>) {
        let Some(o) = self.update.clone() else { return };
        match (&self.upd, then) {
            (Upd::Getting { .. }, _) => return,
            (Upd::OnQuit(_), Then::Restart) => {
                cx.defer(crate::view::request_restart);
                return;
            }
            (Upd::OnQuit(_), Then::OnQuit) => return,
            _ => {}
        }
        // Before the download: an app that can't be replaced where it is says so now, not after 100 MB.
        if let Err(e) = this_app().and_then(|app| can_replace(&app)) {
            self.upd = Upd::Failed(e);
            cx.notify();
            return;
        }
        let (got, total) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        self.upd = Upd::Getting { got: got.clone(), total: total.clone(), then };
        cx.notify();
        // Redraw while it comes down, so the bar moves.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(200)).await;
                let going = this.update(cx, |s, cx| {
                    cx.notify();
                    matches!(s.upd, Upd::Getting { .. })
                });
                if !going.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let ua = format!("SwitchboardDesktop/{}", sb_core::version());
            let res = cx
                .background_executor()
                .spawn(async move {
                    let dir = download_dir()
                        .ok_or("No download folder is available. Check your permissions and try again.")?;
                    let guard = update_lock(&dir)
                        .map_err(|_| "Cannot reserve the update folder. Check for another update and try again.")?;
                    let file = up::download(&o, &dir, &got, &total, &ua).map_err(|e| e.to_string())?;
                    stage(&file, &dir, &o, guard)
                })
                .await;
            let _ = this.update(cx, |s, cx| s.finish(res, then, cx));
        })
        .detach();
    }

    fn finish(&mut self, res: Result<Staged, String>, then: Then, cx: &mut Context<Self>) {
        self.upd = match (res, then) {
            (Ok(st), Then::OnQuit) => Upd::OnQuit(Box::new(st)),
            // Ready, and kept as for a quit until the restart goes ahead: the board window asks first while a
            // local terminal runs a program (view::request_restart), and Cancel there leaves it to install on quit.
            (Ok(st), Then::Restart) => {
                cx.defer(crate::view::request_restart);
                Upd::OnQuit(Box::new(st))
            }
            (Err(e), _) => Upd::Failed(e),
        };
        cx.notify();
    }

    /// The version that waits for a quit goes in now, and Switchboard reopens as it.
    pub fn restart_now(&mut self, cx: &mut Context<Self>) {
        let st = match std::mem::take(&mut self.upd) {
            Upd::OnQuit(st) => st,
            other => {
                self.upd = other;
                return;
            }
        };
        // The new version reads the settings as it opens, before this one has quit.
        self.typed_flush();
        finish_saves();
        self.upd = match swap(&st) {
            Ok(app) => match open_app(&app) {
                Ok(()) => {
                    cx.quit();
                    Upd::Idle
                }
                Err(e) => Upd::Failed(format!(
                    "Version {} installed but couldn't open. {e} Quit and reopen Switchboard.",
                    st.offer.version
                )),
            },
            Err(e) => Upd::Failed(e),
        };
        if matches!(self.upd, Upd::Failed(_)) {
            crate::save::stay();
        }
        cx.notify();
    }

    /// Undoes Install on quit (the download stays, so choosing it again is quick).
    fn cancel_on_quit(&mut self, cx: &mut Context<Self>) {
        if let Upd::OnQuit(st) = &self.upd {
            clean_staged_unpack(st);
            self.upd = Upd::Idle;
            cx.notify();
        }
    }
}

/// The new build has run a while, or quit cleanly.
fn healthy() {
    if let Some(state) = up::state_path() {
        up::report_healthy(&state, up::this_build());
    }
}

/// Downloads go into the cache folder, so a stopped one can resume after a restart.
fn download_dir() -> Option<PathBuf> {
    sb_core::cache::default_dir().map(|d| d.join("updates"))
}

/// What is replaced: the .app bundle on a Mac, the program elsewhere.
fn this_app() -> Result<PathBuf, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("Couldn't find Switchboard. {e} Reopen the installed app and try again."))?;
    if cfg!(target_os = "macos") {
        // .../Switchboard.app/Contents/MacOS/Switchboard
        exe.ancestors()
            .nth(3)
            .filter(|p| p.extension().is_some_and(|x| x == "app"))
            .map(Path::to_path_buf)
            .ok_or_else(|| "Open Switchboard.app to update, or download the latest release.".into())
    } else {
        Ok(exe)
    }
}

/// "Version 0.9.0 didn't start on this computer, so the one before it was put back."
pub fn rolled_back_words(version: &str) -> String {
    let what = if version.is_empty() { "The new version".to_string() } else { format!("Version {version}") };
    format!("{what} couldn't start. Switchboard restored the previous version.")
}

/// Whether the update can go where `app` is: the new build is unpacked beside it and renamed over it, so its
/// folder has to take a new file. A copy run from a disk image, or from a folder only an administrator can
/// change, can't update itself.
fn can_replace(app: &Path) -> Result<(), String> {
    let folder = app.parent().ok_or("No folder above the app")?;
    let probe = folder.join(format!(".Switchboard-check-{}", std::process::id()));
    for attempt in 0..4 {
        let path = if attempt == 0 { probe.clone() } else { probe.with_extension(attempt.to_string()) };
        match std::fs::File::create_new(&path) {
            Ok(file) => {
                drop(file);
                let _ = std::fs::remove_file(path);
                return Ok(());
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(format!(
                    "Switchboard can't write to {} ({}). Move it to a folder you can change or download the latest release.",
                    folder.display(),
                    e.kind()
                ));
            }
        }
    }
    Err("Switchboard couldn't check the update folder. Try again after reopening the app.".into())
}

/// Unpacks the checked download next to the app it replaces (the same folder, so the swap is a rename), and runs
/// the new build once with --version to be sure it starts on this computer.
fn stage(file: &Path, _dir: &Path, o: &Offer, guard: Arc<std::fs::File>) -> Result<Staged, String> {
    let target = this_app()?;
    let folder = target.parent().ok_or("No folder above the app")?.to_path_buf();
    let unpack = folder.join(STAGING);
    let new = in_staging(&unpack, || unpack_update(file, &unpack, &o.version))?;
    Ok(Staged { _guard: guard, new, target, offer: o.clone(), scratch: vec![unpack, file.to_path_buf()] })
}

fn in_staging(unpack: &Path, prepare: impl FnOnce() -> Result<PathBuf, String>) -> Result<PathBuf, String> {
    remove_staging(unpack);
    std::fs::create_dir(unpack).map_err(|e| format!("Could not create an update folder. {e}"))?;
    let mark = unpack.join(".owner");
    if let Err(e) = std::fs::write(&mark, OWNER) {
        // A partial marker would block every later attempt, even after space is freed.
        let _ = std::fs::remove_file(mark);
        let _ = std::fs::remove_dir(unpack);
        return Err(format!("Could not mark the update folder. {e}"));
    }
    prepare().inspect_err(|_| remove_staging(unpack))
}

fn unpack_update(file: &Path, unpack: &Path, version: &str) -> Result<PathBuf, String> {
    let run = |cmd: &str, args: &[&str]| {
        run(cmd, args).map_err(|e| format!("Couldn't unpack the update. {e} Download it again."))
    };
    let (new, bin) = match up::kind() {
        up::Kind::Bundle => {
            run("ditto", &["-x", "-k", &file.to_string_lossy(), &unpack.to_string_lossy()])?;
            let new = unpack.join("Switchboard.app");
            let bin = new.join("Contents").join("MacOS").join("Switchboard");
            (new, bin)
        }
        up::Kind::Exe => {
            run(&windows_tar(), &["-xf", &file.to_string_lossy(), "-C", &unpack.to_string_lossy()])?;
            let new = unpack.join("Switchboard.exe");
            (new.clone(), new)
        }
        up::Kind::Bin => {
            // The download is the binary itself.
            let new = unpack.join("Switchboard.new");
            std::fs::copy(file, &new).map_err(|e| format!("Couldn't unpack the update. {e} Download it again."))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755));
            }
            (new.clone(), new)
        }
    };
    if !bin.is_file() {
        return Err("The downloaded file doesn't contain Switchboard. Download the release again.".into());
    }
    starts(&bin, version)?;
    Ok(new)
}

/// Runs `bin --version` and expects "Switchboard <version>" back within a few seconds.
fn starts(bin: &Path, version: &str) -> Result<(), String> {
    let bad = |why: &str| format!("The new version couldn't start. {why} Your current version is unchanged.");
    let mut cmd = std::process::Command::new(bin);
    // CREATE_NO_WINDOW, in case the new build is a console program.
    #[cfg(target_os = "windows")]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000);
    let mut child = cmd
        .arg("--version")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| bad(&e.to_string()))?;
    for _ in 0..100 {
        match child.try_wait() {
            Ok(Some(_)) => {
                let out = child.wait_with_output().map_err(|e| bad(&e.to_string()))?;
                let text = String::from_utf8_lossy(&out.stdout);
                return if out.status.success() && text.trim() == format!("Switchboard {version}") {
                    Ok(())
                } else {
                    Err(bad("it didn't say its version"))
                };
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(bad(&e.to_string())),
        }
    }
    let _ = child.kill();
    Err(bad("it didn't answer"))
}

const STAGING: &str = ".Switchboard-update-v1";
const OWNER: &[u8] = b"Switchboard desktop update v1";

fn ordinary_dir(path: &Path) -> bool {
    let Ok(meta) = path.symlink_metadata() else { return false };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    meta.is_dir()
}

fn remove_staging(path: &Path) {
    let mark = path.join(".owner");
    if ordinary_dir(path) && !mark.is_symlink() && mark.is_file() && std::fs::read(mark).is_ok_and(|data| data == OWNER)
    {
        up::remove_any(path);
    }
}

fn clean_staged_unpack(st: &Staged) {
    for path in &st.scratch {
        if path.file_name().is_some_and(|name| name == STAGING) {
            remove_staging(path);
        }
    }
}

fn download_name(name: &str) -> bool {
    let base = match name.strip_suffix(".partial") {
        Some(part) => match part.rsplit_once('.') {
            Some((file, hash)) if hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()) => file,
            _ => part,
        },
        None => name,
    };
    matches!(base, "Switchboard-mac.zip" | "Switchboard-windows.zip" | "Switchboard-linux-x86_64")
}

fn cached_downloads(dir: &Path) -> std::io::Result<Vec<(PathBuf, std::fs::Metadata)>> {
    if !ordinary_dir(dir) {
        return Err(std::io::Error::other("Linked cache folder"));
    }
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file() && download_name(&entry.file_name().to_string_lossy()) {
            files.push((entry.path(), entry.metadata()?));
        }
    }
    Ok(files)
}

fn known_bytes(dir: Option<PathBuf>, names: &[&str]) -> Option<u64> {
    let dir = dir?;
    let mut total = 0;
    for name in names {
        match dir.join(name).symlink_metadata() {
            Ok(meta) if meta.is_file() => total += meta.len(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            _ => return None,
        }
    }
    Some(total)
}

pub fn download_space(clear: bool) -> String {
    let cache = known_bytes(sb_core::cache::default_dir(), &["sessions.json", "folders.json"]);
    let settings = known_bytes(
        sb_core::cache::settings_dir(),
        &["settings.json", "settings.json.bak", "update.json", "update.json.bad"],
    );
    let size = |n: Option<u64>| n.map_or_else(|| "unknown".to_string(), |b| format!("{:.2} MB", b as f64 / 1e6));
    format!("Chat and folder cache {}. Settings {}. {}", size(cache), size(settings), downloads(clear))
}

fn downloads(clear: bool) -> String {
    let Some(dir) = download_dir() else { return "No download folder.".into() };
    match dir.symlink_metadata() {
        Ok(meta) if meta.is_dir() => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return "No cached updates.".into(),
        _ => return "Could not check the download folder.".into(),
    }
    let Ok(_guard) = update_lock(&dir) else { return "An update is in use. Try again later.".into() };
    let Ok(files) = cached_downloads(&dir) else { return "Could not read the download folder.".into() };
    let mut bytes = 0u64;
    let mut failed = false;
    for (path, meta) in files {
        if clear && std::fs::remove_file(path).is_ok() {
            continue;
        }
        failed |= clear;
        bytes += meta.len();
    }
    if failed {
        return format!("Could not clear all downloads. {:.1} MB remain.", bytes as f64 / 1e6);
    }
    format!("{:.1} MB in saved downloads. Clearing them requires downloading again.", bytes as f64 / 1e6)
}

fn update_lock(dir: &Path) -> std::io::Result<Arc<std::fs::File>> {
    std::fs::create_dir_all(dir)?;
    if !ordinary_dir(dir) {
        return Err(std::io::Error::other("Linked update folder"));
    }
    // (write, not append: Windows only locks a file opened with full write access)
    let file = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(dir.with_extension("lock"))?;
    file.try_lock().map_err(std::io::Error::from)?;
    Ok(Arc::new(file))
}

fn sweep_stale_staging_in(app_folder: &Path, _target: Option<&Path>, downloads: Option<&Path>, now: SystemTime) {
    let Some(dir) = downloads else { return };
    let Ok(_guard) = update_lock(dir) else { return };
    remove_staging(&app_folder.join(STAGING));
    let Ok(files) = cached_downloads(dir) else { return };
    for (path, meta) in files {
        if meta.modified().ok().and_then(|t| now.duration_since(t).ok()).is_some_and(|age| age > STALE_DOWNLOAD_AGE) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The swap: the new build in place, the old one kept, update.json noting it (sb_core::update::swap_in). Answers where
/// the app is, which may not be where it was when this was staged.
fn swap(st: &Staged) -> Result<PathBuf, String> {
    let state = up::state_path().ok_or("Couldn't find the settings folder. Check your permissions and try again.")?;
    let from = up::this_build().unwrap_or_default();
    let target =
        if cfg!(target_os = "linux") { sb_core::linuxname::update_target(&st.target)? } else { st.target.clone() };
    if let Err(e) = up::swap_in(up::kind(), &st.new, &target, &state, &st.offer, from) {
        clean_staged_unpack(st);
        return Err(e);
    }
    clean_staged_unpack(st);
    for path in &st.scratch {
        if path.file_name().is_some_and(|n| download_name(&n.to_string_lossy())) {
            let _ = std::fs::remove_file(path);
        }
    }
    Ok(target)
}

/// Windows' own bsdtar (Windows 10 1803 and later), which unpacks zips. A bare "tar" could find Git's GNU tar first on
/// the PATH, and that one can't read a zip.
fn windows_tar() -> String {
    match std::env::var_os("SystemRoot") {
        Some(root) => std::path::Path::new(&root).join("System32").join("tar.exe").to_string_lossy().into_owned(),
        None => "tar".into(),
    }
}

/// Windows: after an update, the build that was replaced is Switchboard.old.exe until the new one reports healthy,
/// and one that failed its first run is left as Switchboard.failed.exe, because a running exe can't be deleted.
/// Remove a failed one once it has quit, and an old one only when no install is waiting to prove itself.
#[cfg(target_os = "windows")]
pub fn sweep_old() {
    let Ok(exe) = std::env::current_exe() else { return };
    let (Some(state), Some(dir)) = (up::state_path(), download_dir()) else { return };
    if up::load_state(&state).retired.is_none() {
        return;
    }
    std::thread::spawn(move || {
        for _ in 0..10 {
            let Ok(guard) = update_lock(&dir) else { return };
            if !up::sweep_retired(&state, &exe) {
                return;
            }
            drop(guard);
            std::thread::sleep(Duration::from_secs(3));
        }
    });
}

fn run(cmd: &str, args: &[&str]) -> Result<(), String> {
    let mut c = std::process::Command::new(cmd);
    c.args(args);
    // No console window flashing up for tar.exe.
    #[cfg(target_os = "windows")]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
    match c.status() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("{cmd} failed ({s}).")),
        Err(e) => Err(format!("Couldn't run {cmd}: {e}")),
    }
}

/// Opens `app` (a bundle on a Mac, a program elsewhere). Chats keep running on their machines; terminals reattach.
fn open_app(app: &Path) -> std::io::Result<()> {
    if cfg!(target_os = "macos") {
        // `open -n` after a moment, so this one has quit first.
        std::process::Command::new("sh").arg("-c").arg("sleep 1; open -n \"$0\"").arg(app).spawn().map(|_| ())
    } else {
        let mut command = std::process::Command::new(app);
        if cfg!(windows) {
            // The old listener can still be running until restart_now quits.
            command.arg("--after-update");
        }
        command.spawn().map(|_| ())
    }
}

/// "Update Switchboard, from 0.8.4 to 0.9.0".
pub fn offer_title(o: &Offer) -> String {
    if o.from == o.version {
        format!("Update Switchboard {} to a newer build", o.from)
    } else {
        format!("Update Switchboard from {} to {}", o.from, o.version)
    }
}

impl BoardView {
    /// The header's "Update ready" pill, when there is a newer build.
    pub fn update_chip(&self, c: &Ctx) -> Option<AnyElement> {
        if c.app.pending_updates.is_empty()
            && !show_offer(c.app)
            && c.app.pending_warning.is_none()
            && c.app.home_offer.is_none()
        {
            return None;
        }
        let t = c.t;
        let failed = matches!(c.app.upd, Upd::Failed(_)) || c.app.pending_updates.iter().any(|i| i.state == "failed");
        let label = if failed {
            "Update failed".into()
        } else if c.app.pending_warning.is_some() {
            "Check updates".into()
        } else if !show_offer(c.app) {
            "Computer updates".into()
        } else {
            chip_label(&c.app.upd)
        };
        let tint = if failed { t.bad } else { t.accent };
        Some(
            ui::focusable(div().id("update-chip"), &t)
                .role(gpui::Role::Button)
                .aria_label(label.clone())
                .aria_expanded(self.update_open)
                .flex_none()
                .h(crate::ui::font(28.))
                .px(px(10.))
                .mr(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(ui::R_SHEET))
                .bg(tint.alpha(if t.dark { 0.16 } else { 0.11 }))
                .text_size(crate::ui::font(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tint)
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.update_open = !this.update_open;
                    cx.notify();
                }))
                .max_h(px(38.))
                .child(ui::icon("update", 13., tint))
                .tooltip(ui::tip_text(label.clone()))
                .when(self.win_w >= 760. * ui::text_scale(c.app.settings.ui_text_scale), |d| d.child(label))
                .into_any_element(),
        )
    }

    /// What the update is, with Restart to update and Install on quit (or how the download is going).
    pub fn update_pop(&mut self, c: &Ctx, w: f32) -> Option<AnyElement> {
        if !self.update_open {
            return None;
        }
        if !show_offer(c.app)
            && c.app.pending_updates.is_empty()
            && c.app.pending_warning.is_none()
            && c.app.home_offer.is_none()
        {
            self.update_open = false;
            return None;
        }
        let t = c.t;
        let cx = c.cx;
        let app_offer = c.app.update.as_ref().filter(|_| show_offer(c.app)).map(|o| {
            let built = o.built.map(|b| format!("Built {}. ", sb_core::fmt::md(b))).unwrap_or_default();
            let queued = matches!(c.app.upd, Upd::OnQuit(_));
            let now = AppState::now();
            let working = c.app.snap.machines.iter().flat_map(|m| &m.sessions).filter(|s| s.working(now)).count();
            let note = format!("{built}{}", install_note(queued, working));
            let btn = |id: &'static str, label: &'static str| {
                ui::ghost(&t, id, Some(label), None).h(crate::ui::font(32.)).px(px(10.)).text_size(crate::ui::font(13.))
            };
            let body = match &c.app.upd {
                Upd::Getting { got, total, then } => {
                    let (g, n) = (got.load(Ordering::Relaxed), total.load(Ordering::Relaxed));
                    let f = if n > 0 { (g as f32 / n as f32).clamp(0.02, 1.) } else { 0.1 };
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(div().text_size(crate::ui::font(13.)).text_color(t.ink2).child(match (f >= 1., then) {
                            (false, _) => "Downloading update",
                            (true, Then::Restart) => "Installing update. Switchboard will reopen.",
                            (true, Then::OnQuit) => "Verifying update",
                        }))
                        .child(
                            div()
                                .h(px(4.))
                                .rounded_full()
                                .bg(t.track)
                                .child(div().h_full().w(relative(f)).rounded_full().bg(t.accent)),
                        )
                        .into_any_element()
                }
                st => div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .when(matches!(st, Upd::Idle), |d| {
                        let build = o.build.clone();
                        d.child(btn("upd-later", "Later").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.app.update(cx, |s, cx| {
                                s.settings.deferred_build = Some(build.clone());
                                s.save_settings();
                                cx.notify();
                            });
                            this.update_open = false;
                            cx.notify();
                        })))
                    })
                    .children(match st {
                        Upd::Failed(e) => Some(ui::wrap(e.clone()).text_size(crate::ui::font(12.5)).text_color(t.bad)),
                        _ => None,
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap(px(8.))
                            .when(o.page.starts_with("https://"), |d| {
                                let page = o.page.clone();
                                d.child(
                                    btn("upd-news", "What's new")
                                        .on_click(move |_, _, cx| crate::state::open_link(cx, &page)),
                                )
                            })
                            .child(if queued {
                                btn("upd-cancel", "Cancel scheduled update").on_click(cx.listener(
                                    |this, _: &ClickEvent, _, cx| this.app.update(cx, |s, cx| s.cancel_on_quit(cx)),
                                ))
                            } else {
                                btn("upd-close", "Close").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.update_open = false;
                                    cx.notify();
                                }))
                            })
                            .when(!queued, |d| {
                                d.child(btn("upd-quit", "Install on quit").on_click(cx.listener(
                                    |this, _: &ClickEvent, _, cx| {
                                        this.app.update(cx, |s, cx| s.run_update(Then::OnQuit, cx))
                                    },
                                )))
                            })
                            .child(
                                ui::primary_btn(&t, "upd-go", 32.)
                                    .px(px(14.))
                                    .text_size(crate::ui::font(13.))
                                    .child(ui::icon("update", 14., t.on_accent))
                                    .aria_label("Update and restart")
                                    .child("Update and restart")
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.app.update(cx, |s, cx| s.run_update(Then::Restart, cx))
                                    })),
                            ),
                    )
                    .into_any_element(),
            };
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    ui::wrap(offer_title(o))
                        .text_size(crate::ui::font(15.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(t.ink),
                )
                .child(ui::wrap(note).text_size(crate::ui::font(13.)).line_height(relative(1.45)).text_color(t.dim))
                .child(body)
        });
        let source = c.app.page_core.clone();
        let visible = c.app.pending_updates.iter().filter(|i| c.app.home_offer.is_none() || i.kind != "server");
        let computers = visible.enumerate().map(|(index, item)| {
            let item = item.clone();
            let source = source.clone();
            let local = c.app.core.server().as_deref().is_some_and(crate::state::installed_home)
                && c.app.keys.node.as_ref().is_some_and(|n| own_helper(&item, n));
            let request = item.clone();
            let notes = item.notes.clone().filter(|url| url.starts_with("https://github.com/"));
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .text_size(crate::ui::font(13.))
                .child(ui::wrap(if local {
                    format!(
                        "Helper on this computer to {}. {}",
                        env!("CARGO_PKG_VERSION"),
                        if item.needs_code == Some(true) { "The link will restart." } else { "" }
                    )
                } else {
                    item.description()
                }))
                .when(item.kind == "server", |d| {
                    d.child(ui::line_btn(&t, ("server-settings", index), 30.).child("Open server settings").on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.update_open = false;
                            cx.defer(|cx| crate::settings::open_at(crate::settings::Section::Server, cx));
                        }),
                    ))
                })
                .when(local, |d| {
                    d.child(
                        ui::line_btn(&t, ("update-helper", index), 30.)
                            .child(if c.app.updating_helper { "Updating…" } else { "Update this helper" })
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.app.update(cx, |s, cx| s.update_helper(request.clone(), cx));
                            })),
                    )
                })
                .children(item.helper_guide().filter(|_| !local).map(|url| {
                    ui::link(&t, ("helper-guide", index), "Update instructions")
                        .on_click(move |_, _, cx| crate::state::open_link(cx, &url))
                }))
                .children(notes.map(|url| {
                    ui::link(&t, ("changes", index), "What's new")
                        .on_click(move |_, _, cx| crate::state::open_link(cx, &url))
                }))
                .when(item.state != "running", |row| {
                    row.child(ui::link(&t, ("defer", index), "Later").on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            let core = this.app.read(cx).page_core.clone();
                            if !Arc::ptr_eq(&source, &core) {
                                return;
                            }
                            this.update_open = false;
                            cx.notify();
                            let target = item.clone();
                            let client = core.clone();
                            let request = target.clone();
                            this.app.update(cx, |_, cx| {
                                cx.spawn(async move |app, cx| {
                                    let result = cx
                                        .background_executor()
                                        .spawn(async move { client.defer_update(&request) })
                                        .await;
                                    let _ = app.update(cx, |s, cx| {
                                        if Arc::ptr_eq(&core, &s.page_core) {
                                            if result.is_ok() {
                                                s.pending_seq += 1;
                                                saved_later(&mut s.pending_updates, &target, &mut s.pending_warning);
                                            } else {
                                                s.pending_warning = Some(LATER_FAILED.into());
                                            }
                                            cx.notify();
                                        }
                                    });
                                })
                                .detach();
                            });
                        },
                    )))
                })
        });
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.update_open = false;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id("update-pop")
                        .absolute()
                        .top(px(ui::header() + 4.))
                        .right(px(if w < 820. { 12. } else { 200. + crate::chrome::app_menu_room() }))
                        .w(px(400.))
                        .max_w(px((w - 24.).max(260.)))
                        .max_h(relative(0.85))
                        .overflow_y_scroll()
                        .p(px(16.))
                        .rounded(px(ui::R_POP))
                        .border_1()
                        .border_color(t.line2)
                        .bg(t.panel2)
                        .shadow(t.drop())
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .when_some(c.app.home_offer, |d, note| {
                            d.child(ui::wrap(note)).child(
                                ui::line_btn(&t, "home-settings", 30.).child("Open server settings").on_click(
                                    cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.update_open = false;
                                        cx.defer(|cx| crate::settings::open_at(crate::settings::Section::Server, cx));
                                    }),
                                ),
                            )
                        })
                        .children(app_offer)
                        .children(c.app.pending_warning.clone().map(ui::wrap))
                        .children(computers),
                )
                .into_any_element(),
        )
    }
}

const LATER_FAILED: &str = "Couldn’t save Later. Try again.";

fn install_note(queued: bool, working: usize) -> String {
    let action = if queued {
        "The update will install when you quit."
    } else {
        "Restart Switchboard to install now, or install when you quit."
    };
    match working {
        0 => format!("{action} Your chats keep running."),
        1 => format!("{action} One chat is working and will keep running."),
        n => format!("{action} {n} chats are working and will keep running."),
    }
}

#[test]
fn app_only_updates_report_work_even_without_a_computer_offer() {
    assert!(install_note(false, 1).contains("One chat is working"));
    assert!(install_note(true, 3).contains("3 chats are working"));
    assert!(install_note(true, 3).contains("when you quit"));
    assert!(!install_note(false, 0).contains("are working"));
}

fn saved_later(rows: &mut Vec<up::ComputerUpdate>, target: &up::ComputerUpdate, warning: &mut Option<String>) {
    // A refresh may have seen this computer start updating while Later was in flight.
    rows.retain(|i| i.state == "running" || i.id != target.id || i.target != target.target);
    if warning.as_deref() == Some(LATER_FAILED) {
        *warning = None;
    }
}

fn replace_offer(current: &mut Option<Offer>, state: &mut Upd, next: Option<Offer>) {
    if matches!(state, Upd::Idle | Upd::Failed(_)) {
        if current.as_ref().map(|o| &o.build) != next.as_ref().map(|o| &o.build) {
            *state = Upd::Idle;
        }
        *current = next;
    }
}

fn computer_offers(mut list: up::PendingList, previous: &[up::ComputerUpdate]) -> Vec<up::ComputerUpdate> {
    if list.error.as_ref().is_some_and(|e| !e.is_empty()) && !list.updates.iter().any(|i| i.kind == "server") {
        list.updates.extend(previous.iter().filter(|i| i.kind == "server").cloned());
    }
    list.updates
        .into_iter()
        .filter(|i| (!i.later || i.state == "running") && matches!(i.kind.as_str(), "helper" | "server"))
        .collect()
}

fn deferred(build: &str, later: Option<&str>, state: &Upd) -> bool {
    matches!(state, Upd::Idle) && !build.is_empty() && Some(build) == later
}

fn show_offer(app: &AppState) -> bool {
    app.update.as_ref().is_some_and(|o| !deferred(&o.build, app.settings.deferred_build.as_deref(), &app.upd))
}

/// The header pill's words: where the update stands, also while its popup is closed.
fn chip_label(upd: &Upd) -> String {
    match upd {
        Upd::Idle => "Update ready".into(),
        Upd::OnQuit(_) => "Update on quit".into(),
        Upd::Failed(_) => "Update failed".into(),
        Upd::Getting { got, total, .. } => {
            let (g, n) = (got.load(Ordering::Relaxed), total.load(Ordering::Relaxed));
            match (g * 100).checked_div(n) {
                Some(p) if p >= 100 => "Installing".into(),
                Some(p) => format!("Downloading {p}%"),
                None => "Downloading".into(),
            }
        }
    }
}

fn app_progress(state: &Upd, version: &str) -> String {
    match state {
        Upd::Getting { .. } => format!(" Updating to version {version}. {}.", chip_label(state)),
        Upd::Failed(_) => format!(" Update to version {version} failed. Select “Update failed” for details."),
        Upd::OnQuit(_) => format!(" Version {version} will install when you quit."),
        Upd::Idle => format!(" Version {version} is ready. Open the update at the top of the window."),
    }
}

/// Settings > Updates: what this build does about updates, in plain words.
pub fn status_line(app: &AppState) -> String {
    if let Some(off) = up::off_reason() {
        return off.to_string();
    }
    if let (Some(v), None) = (&app.rolled_back, &app.update) {
        let last = if app.update_busy { " Checking now." } else { "" };
        return format!(
            "{} Switchboard will skip this version unless you choose Offer this version again. You'll still see newer versions.{last}",
            rolled_back_words(v)
        );
    }
    let last = match app.update_at {
        _ if app.update_busy => "Checking now.".to_string(),
        Some(t) => format!("Last checked {}.", sb_core::fmt::md(t)),
        None => "Switchboard checks shortly after opening.".to_string(),
    };
    let found = match (&app.update, &app.upd) {
        (Some(o), _) if !show_offer(app) => {
            format!(" Version {} was put off. Choose Check now to show it again.", o.version)
        }
        (Some(o), state) => app_progress(state, &o.version),
        (None, _) if app.update_busy => String::new(),
        (None, _) if app.update_err.is_some() => {
            format!(
                " Couldn't check for updates. {} Choose Check now to try again.",
                app.update_err.as_deref().unwrap_or_default()
            )
        }
        (None, _) if app.update_at.is_some() => " No desktop app update was offered.".to_string(),
        _ => String::new(),
    };
    format!(
        "Switchboard checks daily and asks before installing an update. It retries failed checks automatically. {last}{found}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_update_requires_this_home_and_the_bundled_version() {
        use sb_core::keys::{NodeStatus, Role};
        let mut item: up::ComputerUpdate = serde_json::from_value(serde_json::json!({
            "id":"helper:here","target":"2","kind":"helper","state":"ready","later":false,
            "label":"Work","chats":0,"restarts":[],"want":env!("CARGO_PKG_VERSION")
        }))
        .unwrap();
        let mut n =
            NodeStatus { id: Some("id".into()), machine: Some("here".into()), role: Role::Home, ..Default::default() };
        assert!(own_helper(&item, &n));
        n.role = Role::Member;
        assert!(!own_helper(&item, &n));
        n.role = Role::Home;
        item.want = None;
        assert!(!own_helper(&item, &n));
    }

    #[test]
    fn running_updates_survive_later_and_only_a_good_check_clears_the_list() {
        let list = serde_json::from_str(r#"{"updates":[
            {"id":"server","target":"2","kind":"server","state":"running","later":true,"label":"Home","chats":1,"restarts":[]},
            {"id":"helper:w","target":"2","kind":"helper","state":"off","later":true,"label":"Work","chats":0,"restarts":[]}
        ]}"#).unwrap();
        let before = computer_offers(list, &[]);
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].kind, "server");
        let empty = |error| up::PendingList { updates: vec![], error };
        assert_eq!(computer_offers(empty(Some("offline".into())), &before).len(), 1);
        assert!(computer_offers(empty(None), &before).is_empty());
    }

    #[test]
    fn later_keeps_a_newly_running_update_and_clears_only_its_own_error() {
        let mut row: up::ComputerUpdate = serde_json::from_str(
            r#"{"id":"server","target":"2","kind":"server",
            "state":"off","later":false,"label":"Home","chats":1,"restarts":[]}"#,
        )
        .unwrap();
        let target = row.clone();
        row.state = "running".into();
        let mut rows = vec![row];
        let mut warning = Some(LATER_FAILED.into());
        saved_later(&mut rows, &target, &mut warning);
        assert_eq!(rows.len(), 1);
        assert_eq!(warning, None);
        rows[0].state = "off".into();
        warning = Some("Offline".into());
        saved_later(&mut rows, &target, &mut warning);
        assert!(rows.is_empty());
        assert_eq!(warning.as_deref(), Some("Offline"));
    }

    #[test]
    fn a_failed_download_belongs_only_to_that_build() {
        let offer = |build: &str| {
            Some(Offer {
                from: "1".into(),
                version: "2".into(),
                build: build.into(),
                built: None,
                url: String::new(),
                sha256: String::new(),
                size: 1,
                file: String::new(),
                page: String::new(),
            })
        };
        let mut current = offer("42");
        let mut state = Upd::Failed("Retry".into());
        replace_offer(&mut current, &mut state, offer("42"));
        assert!(matches!(state, Upd::Failed(_)));
        replace_offer(&mut current, &mut state, offer("43"));
        assert!(matches!(state, Upd::Idle));
        assert_eq!(current, offer("43"));
        state = Upd::Failed("Retry".into());
        replace_offer(&mut current, &mut state, None);
        assert!(matches!(state, Upd::Idle));
    }

    #[gpui::test]
    fn an_empty_update_popup_does_not_reopen_for_the_next_check(cx: &mut gpui::TestAppContext) {
        cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| BoardView::new(None, window, cx));
        w.update(cx, |v, _, cx| {
            v.update_open = true;
            let app = v.app.clone();
            let c = Ctx {
                usage: Default::default(),
                t: crate::theme::Theme::get(cx),
                app: app.read(cx),
                now: 0.,
                cx,
                card_w: 120.,
            };
            assert!(v.update_pop(&c, 900.).is_none());
            assert!(!v.update_open);
        })
        .unwrap();
    }

    #[test]
    fn later_only_hides_the_same_idle_build() {
        assert!(deferred("42", Some("42"), &Upd::Idle));
        assert!(!deferred("43", Some("42"), &Upd::Idle));
        assert!(!deferred("42", Some("42"), &Upd::Failed("Retry".into())));
    }

    #[test]
    fn settings_do_not_offer_a_download_again_while_it_runs_or_after_failure() {
        let getting =
            Upd::Getting { got: Arc::new(AtomicU64::new(1)), total: Arc::new(AtomicU64::new(2)), then: Then::Restart };
        assert!(app_progress(&getting, "2").contains("Downloading 50%"));
        assert!(app_progress(&Upd::Failed("retry".into()), "2").contains("Select “Update failed”"));
        assert!(app_progress(&Upd::Idle, "2").contains("is ready"));
    }

    #[test]
    fn the_header_pill_says_where_the_update_stands() {
        assert_eq!(chip_label(&Upd::Idle), "Update ready");
        assert_eq!(chip_label(&Upd::Failed("no".into())), "Update failed");
        let getting = |g: u64, n: u64| Upd::Getting {
            got: Arc::new(AtomicU64::new(g)),
            total: Arc::new(AtomicU64::new(n)),
            then: Then::OnQuit,
        };
        assert_eq!(chip_label(&getting(0, 0)), "Downloading", "before the size is known");
        assert_eq!(chip_label(&getting(21, 50)), "Downloading 42%");
        assert_eq!(chip_label(&getting(50, 50)), "Installing");
    }

    #[test]
    fn an_app_in_a_folder_it_cannot_write_to_says_so_before_downloading() {
        let dir = crate::testdir::path("sb-upd-probe");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(can_replace(&dir.join("Switchboard.app")), Ok(()));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "the probe file is gone");
        let prior = dir.join(format!(".Switchboard-check-{}", std::process::id()));
        std::fs::write(&prior, b"keep").unwrap();
        assert_eq!(can_replace(&dir.join("Switchboard.app")), Ok(()));
        assert_eq!(std::fs::read(&prior).unwrap(), b"keep");
        let e = can_replace(&dir.join("gone").join("Switchboard.app")).unwrap_err();
        assert!(e.starts_with("Switchboard can't write to "), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_rolled_back_version_is_named_when_known() {
        assert!(rolled_back_words("0.9.0").starts_with("Version 0.9.0 couldn't start"));
        assert!(rolled_back_words("").starts_with("The new version couldn't start"));
    }

    #[test]
    fn storage_counts_only_named_files_and_reports_unknown_sizes() {
        let dir = crate::testdir::path("storage-size");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cache"), b"abc").unwrap();
        std::fs::write(dir.join("other"), b"mine").unwrap();
        assert_eq!(known_bytes(Some(dir.clone()), &["cache", "missing"]), Some(3));
        assert_eq!(known_bytes(Some(dir.clone()), &["."]), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[cfg(unix)]
    fn cleanup_keeps_linked_downloads_and_staging() {
        let root = crate::testdir::path("linked-staging");
        std::fs::create_dir_all(root.join("keep")).unwrap();
        std::fs::write(root.join("keep/.owner"), OWNER).unwrap();
        let link = root.join(STAGING);
        std::os::unix::fs::symlink(root.join("keep"), &link).unwrap();
        assert!(cached_downloads(&link).is_err());
        remove_staging(&link);
        assert!(link.is_symlink() && root.join("keep/.owner").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn failed_extraction_frees_space_for_a_retry() {
        let dir = crate::testdir::path("sb-upd-retry");
        let unpack = dir.join(STAGING);
        std::fs::create_dir_all(&dir).unwrap();
        let failed = in_staging(&unpack, || {
            std::fs::write(unpack.join("payload"), b"partial").unwrap();
            Err("out of space".into())
        });
        assert!(failed.is_err() && !unpack.exists());
        assert!(in_staging(&unpack, || Ok(unpack.clone())).is_ok());
        assert!(unpack.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stale_update_staging_and_old_downloads_are_swept_on_launch() {
        let dir = crate::testdir::path("sb-upd-sweep");
        let _ = std::fs::remove_dir_all(&dir);
        let app_dir = dir.join("apps");
        let dl_dir = dir.join("updates");
        let unpack = app_dir.join(STAGING);
        std::fs::create_dir_all(&unpack).unwrap();
        std::fs::create_dir_all(&dl_dir).unwrap();
        std::fs::write(unpack.join("payload"), b"big").unwrap();
        let unrelated = dl_dir.join("notes.zip");
        std::fs::write(&unrelated, b"mine").unwrap();
        sweep_stale_staging_in(&app_dir, None, Some(&dl_dir), SystemTime::now());
        assert!(unpack.exists(), "unmarked folders are never ours");
        std::fs::write(unpack.join(".owner"), OWNER).unwrap();
        let fresh = dl_dir.join("Switchboard-mac.zip");
        let old = dl_dir.join("Switchboard-mac.zip.0123456789abcdef.partial");
        std::fs::write(&fresh, b"new").unwrap();
        std::fs::write(&old, b"old").unwrap();

        let now = SystemTime::now();
        let guard = update_lock(&dl_dir).unwrap();
        sweep_stale_staging_in(&app_dir, None, Some(&dl_dir), now + Duration::from_secs(8 * 86400));
        assert!(unpack.exists() && old.exists());
        drop(guard);
        sweep_stale_staging_in(&app_dir, None, Some(&dl_dir), now);
        assert!(!unpack.exists(), "abandoned .Switchboard-update must be removed at launch");
        assert!(fresh.exists() && old.exists(), "recent downloads stay for retry");

        // Eight days later, stale downloads go too.
        sweep_stale_staging_in(&app_dir, None, Some(&dl_dir), now + Duration::from_secs(8 * 86400));
        assert!(unrelated.exists());
        assert!(!fresh.exists() && !old.exists(), "old update downloads must be swept");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
