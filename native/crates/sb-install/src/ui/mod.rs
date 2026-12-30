//! The installer's window: welcome, a short tour, options, progress, done; and the uninstaller's confirm, progress and
//! done. The flows themselves (flow.rs) run on a worker thread; this only draws what they report.

mod assets;
mod screens;
mod theme;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use gpui::{
    App, AppContext, Context, KeyBinding, Menu, MenuItem, TitlebarOptions, Window, WindowAppearance,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowOptions, actions, point, px, size,
};

use crate::Args;
use crate::flow::{self, Event, Outcome, Setup, Task};
use crate::platform::{self, Dir, Platform};
use crate::record::Choices;
use crate::uninstall;
use theme::Theme;

actions!(installer, [Quit, FocusNext, FocusPrev]);

pub const MAC: bool = cfg!(target_os = "macos");

/// Screenshots draw no hover, wherever the pointer happens to rest.
pub fn still() -> bool {
    #[cfg(feature = "shots")]
    return std::env::var_os("SB_SHOT").is_some();
    #[cfg(not(feature = "shots"))]
    false
}
const WIDTH: f32 = 800.;
const HEIGHT: f32 = 600.;

#[derive(Clone, Debug, PartialEq)]
pub enum Screen {
    Welcome,
    Tour(usize),
    Connections,
    Options,
    Working,
    Done,
    Uninstall,
    Error(String),
}

impl Screen {
    /// The tall header (welcome and done) or the short one.
    fn tall(&self) -> bool {
        matches!(self, Screen::Welcome | Screen::Done)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowState {
    Waiting,
    Active,
    Done,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub task: Task,
    pub state: RowState,
    pub detail: String,
}

enum Msg {
    Event(Event),
    Finished(Result<Outcome, String>),
}

fn next_message(rx: &mpsc::Receiver<Msg>) -> Option<Msg> {
    match rx.try_recv() {
        Ok(m) => Some(m),
        Err(mpsc::TryRecvError::Empty) => None,
        Err(mpsc::TryRecvError::Disconnected) => Some(Msg::Finished(Err(
            "The installer stopped unexpectedly. Check the installed app before trying again.".into(),
        ))),
    }
}

pub struct Installer {
    p: Arc<dyn Platform>,
    pub setup: Result<Setup, String>,
    /// The installed copy, for Uninstall: its folder, bundle and version.
    pub installed: Option<(Dir, PathBuf, Option<String>)>,
    pub screen: Screen,
    /// The header's height before the last screen change, so it can glide to the new one.
    pub header_from: f32,
    /// Bumped on every screen change: the entrance animations key on it, so each screen animates in once.
    pub nav: usize,
    pub choices: Choices,
    connection: Option<&'static str>,
    pub remove_data: bool,
    preview: Option<(bool, uninstall::Plan)>,
    preview_changed: bool,
    pub uninstalling: bool,
    /// Opened with --uninstall: Cancel closes the window instead of going back to Welcome.
    pub uninstall_only: bool,
    pub rows: Vec<Row>,
    pub stuck: bool,
    /// The window was closed while it worked: it goes as soon as the work is done or undone.
    pub closing: bool,
    pub notes: Vec<String>,
    pub open_after: bool,
    pub eject_after: bool,
    force_tx: Option<mpsc::Sender<bool>>,
    /// The theme from SB_THEME (screenshots); otherwise it follows the system.
    pub theme_override: Option<bool>,
}

/// The work that is going on, if any: what asks it to stop, and its thread.
type Work = (Arc<AtomicBool>, JoinHandle<()>);
static WORK: Mutex<Option<Work>> = Mutex::new(None);

/// Asks the work to stop. False when there is nothing to wait for: also when it crashed, and will never say it's done.
fn ask_to_stop(work: Option<&Work>) -> bool {
    let Some((stop, thread)) = work else { return false };
    stop.store(true, Ordering::Relaxed);
    !thread.is_finished()
}

/// Whether the window closes by itself after work the user didn't want to wait for. Not when there is something to read.
fn closes_after(res: &Result<Outcome, String>) -> bool {
    match res {
        Ok(out) => out.notes.is_empty(),
        Err(e) => e == crate::swap::STOPPED,
    }
}

/// The platform the window is using, so whatever happens it gets its cleanup once the window is gone.
static PLATFORM: std::sync::OnceLock<Arc<dyn Platform>> = std::sync::OnceLock::new();

pub fn run(args: Args) {
    // GPUI draws with DirectX 11 on Windows and stops before any window when there is none: say so plainly instead.
    #[cfg(windows)]
    if std::env::var_os("SB_SHOT").is_none() && platform::windows::graphics() == platform::windows::Graphics::None {
        let why = platform::windows::Graphics::None.warning().unwrap_or_default();
        crate::startup::cannot_start(&format!(
            "{why}\n\nThe installer also needs DirectX 11 to open a window. You can install with --quiet, but {} still needs a compatible driver to open.",
            crate::brand::NAME
        ));
        std::process::exit(1);
    }
    let uninstall = args.uninstall;
    gpui_platform::application().with_assets(assets::Assets).run(move |cx: &mut App| {
        assets::load_fonts(cx);
        // However this ends (the Dock, signing out), the program waits here for the work, so a swap isn't cut in two.
        // (Windows gives a program only a few seconds when the user signs out.)
        cx.on_app_quit(|_| {
            let work = WORK.lock().ok().and_then(|mut w| w.take());
            if let Some((stop, thread)) = work {
                stop.store(true, Ordering::Relaxed);
                let _ = thread.join();
            }
            async {}
        })
        .detach();
        cx.bind_keys([
            KeyBinding::new(if MAC { "cmd-q" } else { "ctrl-q" }, Quit, None),
            KeyBinding::new("tab", FocusNext, None),
            KeyBinding::new("shift-tab", FocusPrev, None),
        ]);
        let name = crate::brand::NAME;
        cx.set_menus(vec![Menu::new(format!("Install {name}")).items([MenuItem::action("Quit", Quit)])]);

        let bounds = gpui::Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx);
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(if uninstall { format!("Uninstall {name}") } else { format!("Install {name}") }.into()),
                appears_transparent: MAC,
                traffic_light_position: MAC.then(|| point(px(16.), px(16.))),
            }),
            is_resizable: false,
            is_minimizable: true,
            app_id: Some("switchboard-install".into()),
            window_background: WindowBackgroundAppearance::Opaque,
            window_decorations: Some(WindowDecorations::Server),
            ..Default::default()
        };
        let args = Arc::new(args);
        let made = cx.open_window(opts, move |window, cx| {
            let view = cx.new(|cx| Installer::new(&args, window, cx));
            let (close, quit) = (view.clone(), view.clone());
            window.on_window_should_close(cx, move |_, cx| close.update(cx, |v, cx| v.may_close(cx)));
            cx.on_action(move |_: &Quit, cx| {
                if quit.update(cx, |v, cx| v.may_close(cx)) {
                    cx.quit();
                }
            });
            view
        });
        match made {
            Ok(_) => {
                crate::startup::window_is_open();
                cx.on_window_closed(|cx, _| cx.quit()).detach();
            }
            Err(e) => {
                crate::startup::cannot_start(&format!(
                    "The installer couldn't open a window. {e:#} Run it with --quiet to install without a window."
                ));
                cx.quit();
            }
        }
        cx.activate(true);
    });
    if let Some(p) = PLATFORM.get() {
        p.cleanup();
    }
}

// A repaint must not scan folders or launch defaults again. Confirmation still checks the disk afresh.
fn preview_for(
    cache: &mut Option<(bool, uninstall::Plan)>,
    remove_data: bool,
    build: impl FnOnce() -> uninstall::Plan,
) -> &uninstall::Plan {
    if cache.as_ref().is_some_and(|(was, _)| *was != remove_data) {
        *cache = None;
    }
    &cache.get_or_insert_with(|| (remove_data, build())).1
}

fn preview_covers(cache: Option<&(bool, uninstall::Plan)>, remove_data: bool, fresh: &uninstall::Plan) -> bool {
    cache.is_some_and(|(choice, shown)| {
        *choice == remove_data && fresh.remove.iter().all(|item| shown.remove.contains(item))
    })
}

fn open_on_finish(uninstall: bool) -> bool {
    !uninstall
}

impl Installer {
    fn new(args: &Args, window: &mut Window, cx: &mut Context<Self>) -> Installer {
        window.observe_window_appearance(|window, _| window.refresh()).detach();
        let theme_override = std::env::var("SB_THEME").ok().map(|t| t == "dark");
        #[cfg(feature = "shots")]
        if let Ok(shot) = std::env::var("SB_SHOT") {
            let mut v = Installer::sample(&shot, theme_override);
            v.capture_when_ready(window, cx);
            return v;
        }
        let p: Arc<dyn Platform> = Arc::from(platform::native());
        let _ = PLATFORM.set(p.clone());
        let setup = flow::prepare(p.as_ref(), &args.opts);
        let installed = flow::find_installed(p.as_ref(), args.opts.dest.as_deref()).map(|(d, app)| {
            let v = p.bundle_version(&app);
            (d, app, v)
        });
        let mut v = Installer {
            p,
            setup,
            installed,
            screen: Screen::Welcome,
            connection: None,
            header_from: 168.,
            nav: 0,
            choices: args.opts.choices,
            remove_data: args.opts.remove_data,
            preview: None,
            preview_changed: false,
            uninstalling: false,
            uninstall_only: args.uninstall,
            rows: vec![],
            stuck: false,
            closing: false,
            notes: vec![],
            open_after: open_on_finish(args.uninstall),
            // On by default: the disk image isn't needed once the app is installed.
            eject_after: true,
            force_tx: None,
            theme_override,
        };
        if args.uninstall {
            v.screen = if v.installed.is_some() {
                Screen::Uninstall
            } else {
                Screen::Error(format!("{} isn't installed, so there's nothing to uninstall.", crate::brand::NAME))
            };
            v.header_from = 76.;
        }
        let _ = cx;
        v
    }

    pub fn theme(&self, window: &Window) -> Theme {
        let dark = self
            .theme_override
            .unwrap_or_else(|| matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark));
        if dark { Theme::dark() } else { Theme::light() }
    }

    pub fn go(&mut self, s: Screen, cx: &mut Context<Self>) {
        self.header_from = if self.screen.tall() { 168. } else { 76. };
        self.preview = None;
        self.preview_changed = false;
        self.screen = s;
        self.nav += 1;
        cx.notify();
    }

    /// Welcome's Continue: the tour on a first install, else straight on.
    pub fn after_welcome(&mut self, cx: &mut Context<Self>) {
        let first = self.setup.as_ref().is_ok_and(|s| s.installed.is_none());
        if first { self.go(Screen::Tour(0), cx) } else { self.after_tour(cx) }
    }

    /// Options when the first-run choices have not been made on this account yet, else install.
    pub fn after_tour(&mut self, cx: &mut Context<Self>) {
        let chosen = self.setup.as_ref().is_ok_and(|s| s.chosen_before());
        if chosen {
            self.start_install(cx)
        } else {
            self.go(before_options(self.setup.as_ref().is_ok_and(|s| s.installed.is_none())), cx)
        }
    }

    pub fn start_install(&mut self, cx: &mut Context<Self>) {
        let Ok(setup) = self.setup.clone() else { return };
        let mut rows = vec![];
        if setup.running {
            rows.push(Task::Quit);
        }
        rows.extend([Task::Copy, Task::Verify, Task::Swap]);
        if self.p.registers() {
            rows.push(Task::Register);
        }
        if !setup.chosen_before() {
            rows.push(Task::Choices);
        }
        self.rows =
            rows.into_iter().map(|task| Row { task, state: RowState::Waiting, detail: String::new() }).collect();
        self.uninstalling = false;
        let (p, choices) = (self.p.clone(), self.choices);
        self.spawn(cx, move |stop, ask, ev| flow::install(p.as_ref(), &setup, choices, stop, ask, ev));
    }

    pub fn uninstall_plan(&self) -> Option<uninstall::Plan> {
        let (_, app, _) = self.installed.as_ref()?;
        Some(flow::uninstall_plan(self.p.as_ref(), app, self.remove_data))
    }

    /// The lists the confirm screen shows (screenshots: the sample's full lists).
    pub fn shown_plan(&mut self) -> &uninstall::Plan {
        let (p, installed, remove_data) = (&self.p, &self.installed, self.remove_data);
        preview_for(&mut self.preview, remove_data, || {
            let Some((_, app, _)) = installed else { return uninstall::Plan::default() };
            #[cfg(feature = "shots")]
            if std::env::var_os("SB_SHOT").is_some() {
                return uninstall::plan(&p.layout(app), remove_data, |_| true);
            }
            flow::uninstall_plan(p.as_ref(), app, remove_data)
        })
    }

    pub fn start_uninstall(&mut self, cx: &mut Context<Self>) {
        let Some(plan) = self.uninstall_plan() else { return };
        if !preview_covers(self.preview.as_ref(), self.remove_data, &plan) {
            self.preview = None;
            self.preview_changed = true;
            cx.notify();
            return;
        }
        let mut rows = vec![];
        if let Some((_, app, _)) = &self.installed
            && !self.p.running(app).is_empty()
        {
            rows.push(Task::Quit);
        }
        for i in &plan.remove {
            let t = Task::Remove(i.what);
            if !rows.contains(&t) {
                rows.push(t);
            }
        }
        // The flow removes the login item, the Dock icon and the shortcuts before the app; list them in that order too.
        rows.sort_by_key(|t| match t {
            Task::Quit => 0,
            Task::Remove(uninstall::What::LoginItem) => 1,
            Task::Remove(uninstall::What::Dock) => 2,
            Task::Remove(uninstall::What::Shortcuts) => 3,
            Task::Remove(uninstall::What::App) => 4,
            Task::Remove(uninstall::What::Registry) => 5,
            Task::Remove(uninstall::What::Caches) => 6,
            Task::Remove(uninstall::What::Node) => 8,
            _ => 7,
        });
        self.rows =
            rows.into_iter().map(|task| Row { task, state: RowState::Waiting, detail: String::new() }).collect();
        self.uninstalling = true;
        let p = self.p.clone();
        self.spawn(cx, move |stop, ask, ev| flow::uninstall(p.as_ref(), &plan, stop, ask, ev));
    }

    /// Runs a flow on a worker thread and feeds its events to the screen.
    fn spawn(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(flow::Stop, &mut dyn FnMut() -> bool, &mut dyn FnMut(Event)) -> Result<Outcome, String>
        + Send
        + 'static,
    ) {
        let (tx, rx) = mpsc::channel::<Msg>();
        let (force_tx, force_rx) = mpsc::channel::<bool>();
        self.force_tx = Some(force_tx);
        self.stuck = false;
        self.notes.clear();
        self.closing = false;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_too = stop.clone();
        let platform = self.p.clone();
        let app = if self.uninstalling {
            self.installed.as_ref().map(|(_, path, _)| path.clone())
        } else {
            self.setup.as_ref().ok().map(|s| s.dest.clone())
        };
        let thread = std::thread::spawn(move || {
            let stop = || stop_too.load(Ordering::Relaxed);
            let ev_tx = tx.clone();
            let mut ev = move |e: Event| {
                let _ = ev_tx.send(Msg::Event(e));
            };
            let mut ask = || {
                wait_for_choice(&force_rx, stop, || app.as_ref().is_some_and(|path| platform.running(path).is_empty()))
            };
            let res = work(&stop, &mut ask, &mut ev);
            let _ = tx.send(Msg::Finished(res));
        });
        if let Ok(mut w) = WORK.lock() {
            *w = Some((stop, thread));
        }
        self.go(Screen::Working, cx);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(60)).await;
                let mut finished = None;
                while let Some(m) = next_message(&rx) {
                    match m {
                        Msg::Event(e) => {
                            let _ = this.update(cx, |v, cx| v.on_event(e, cx));
                        }
                        Msg::Finished(r) => {
                            finished = Some(r);
                            break;
                        }
                    }
                }
                let Some(res) = finished else { continue };
                // A beat on the finished list before moving on, so the last check is seen.
                cx.background_executor().timer(Duration::from_millis(650)).await;
                let _ = this.update(cx, |v, cx| v.on_finished(res, cx));
                break;
            }
        })
        .detach();
    }

    fn on_event(&mut self, e: Event, cx: &mut Context<Self>) {
        match e {
            Event::Start(t) => {
                if !self.rows.iter().any(|r| r.task == t) {
                    self.rows.insert(0, Row { task: t, state: RowState::Waiting, detail: String::new() });
                }
                for r in self.rows.iter_mut().filter(|r| r.task == t) {
                    r.state = RowState::Active;
                }
            }
            Event::Done(t, d) => {
                for r in self.rows.iter_mut().filter(|r| r.task == t) {
                    r.state = RowState::Done;
                    r.detail = d.clone();
                }
                self.stuck = false;
            }
            Event::Stuck => self.stuck = true,
        }
        cx.notify();
    }

    /// Whether the window can go now. While it works it can't: the work is asked to stop, and the window goes after.
    fn may_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.screen != Screen::Working {
            return true;
        }
        if !WORK.lock().is_ok_and(|w| ask_to_stop(w.as_ref())) {
            return true;
        }
        self.closing = true;
        cx.notify();
        false
    }

    fn on_finished(&mut self, res: Result<Outcome, String>, cx: &mut Context<Self>) {
        if self.closing && closes_after(&res) {
            return cx.quit();
        }
        self.force_tx = None;
        self.stuck = false;
        match res {
            Ok(out) => {
                self.notes = out.notes;
                if let Some(method) = self.connection
                    && !self.uninstalling
                    && let Some(dir) = self.p.settings_dir()
                    && std::fs::write(dir.join(sb_core::keys::CONNECTION_HINT), method).is_err()
                {
                    self.notes.push("Choose your connection again in home setup.".into());
                }
                for r in &mut self.rows {
                    r.state = RowState::Done;
                }
                self.go(Screen::Done, cx);
            }
            Err(e) => self.go(Screen::Error(e), cx),
        }
    }

    /// The answer to "stop it now?" while a copy will not quit.
    pub fn answer_force(&mut self, yes: bool, cx: &mut Context<Self>) {
        if let Some(tx) = &self.force_tx {
            let _ = tx.send(yes);
        }
        self.stuck = false;
        cx.notify();
    }

    /// Done: opens the app and ejects the disk image if asked, then quits.
    pub fn finish(&mut self, cx: &mut Context<Self>) {
        if !self.uninstalling
            && let Ok(s) = &self.setup
        {
            if self.open_after
                && let Err(e) = self.p.open_app(&s.dest)
            {
                log::warn!("could not open {}: {e}", s.dest.display());
                let warning = format!("Could not open the app. Open it from {}.", s.dest.display());
                if !self.notes.contains(&warning) {
                    self.notes.push(warning);
                }
                self.open_after = false;
                cx.notify();
                return;
            }
            if self.eject_after
                && let Some(img) = &s.disk_image
                && let Err(e) = self.p.eject_after_exit(img)
            {
                log::warn!("could not eject {}: {e}", img.mount.display());
            }
        }
        self.p.cleanup();
        cx.quit();
    }
}

/// Sample states for the screenshots (SB_SHOT), with nothing installed or changed.
#[cfg(feature = "shots")]
impl Installer {
    fn sample(shot: &str, theme_override: Option<bool>) -> Installer {
        use crate::version::{Kind, Version};
        let v = |s: &str| Version::parse(s).unwrap();
        // "-win" shots answer like Windows: the per-user Programs folder, the Start menu, Settings > Apps.
        let win = shot.contains("win");
        let dir = if win {
            Dir { path: r"C:\Users\you\AppData\Local\Programs".into(), label: "Programs in your user folder".into() }
        } else {
            Dir { path: "/Applications".into(), label: "Applications".into() }
        };
        let mut setup = Setup {
            payload: "/Volumes/Switchboard/Switchboard.app".into(),
            version: v("0.9.0"),
            dir: dir.clone(),
            dest: if win {
                r"C:\Users\you\AppData\Local\Programs\Switchboard".into()
            } else {
                "/Applications/Switchboard.app".into()
            },
            installed: None,
            kind: Kind::Fresh,
            record: None,
            disk_image: (!win).then(|| platform::DiskImage {
                mount: "/Volumes/Switchboard".into(),
                image: Some("/Users/you/Downloads/Switchboard-0.9.0.dmg".into()),
            }),
            running: false,
            why_dir: None,
            warnings: if shot.contains("slowgpu") {
                platform::windows::Graphics::SoftwareOnly.warning().into_iter().collect()
            } else {
                vec![]
            },
        };
        let update = shot.contains("update");
        if update || shot.contains("downgrade") || shot.starts_with("uninstall") {
            let from = if shot.contains("downgrade") { "0.9.1" } else { "0.8.4" };
            setup.installed = Some(Some(v(from)));
            setup.kind = if shot.contains("downgrade") {
                Kind::Downgrade { installed: v(from) }
            } else {
                Kind::Update { from: v(from) }
            };
            setup.running = shot.contains("running");
            setup.record = Some(crate::record::Record { choices: Choices::default(), version: "0.8.4".into(), at: 0 });
        }
        if shot.contains("home") {
            setup.dir =
                Dir { path: "/Users/you/Applications".into(), label: "Applications in your home folder".into() };
            setup.dest = "/Users/you/Applications/Switchboard.app".into();
            setup.why_dir = Some("Applications needs an admin password, which this installer never asks for".into());
        }
        let installed = setup.installed.is_some().then(|| (dir, setup.dest.clone(), Some("0.8.4".to_string())));
        let mut i = Installer {
            p: Arc::new(Sample { win }),
            setup: Ok(setup),
            installed,
            screen: Screen::Welcome,
            connection: None,
            header_from: 168.,
            nav: 0,
            choices: Choices::default(),
            remove_data: shot.contains("data"),
            preview: None,
            preview_changed: false,
            uninstalling: shot.starts_with("uninstall"),
            uninstall_only: false,
            rows: vec![],
            stuck: false,
            closing: false,
            notes: vec![],
            open_after: open_on_finish(shot.starts_with("uninstall")),
            eject_after: false,
            force_tx: None,
            theme_override,
        };
        let row = |task, state, detail: &str| Row { task, state, detail: detail.into() };
        let base = shot.split('-').next().unwrap_or(shot);
        i.screen = match base {
            "tour" => Screen::Tour(shot.trim_start_matches("tour").trim_start_matches('-').parse().unwrap_or(1) - 1),
            "options" => Screen::Options,
            "progress" => {
                i.rows = vec![
                    row(Task::Copy, RowState::Done, ""),
                    row(Task::Verify, RowState::Done, ""),
                    row(Task::Swap, RowState::Active, ""),
                    row(Task::Choices, RowState::Waiting, ""),
                ];
                if win {
                    i.rows.insert(3, row(Task::Register, RowState::Waiting, ""));
                }
                if shot.contains("stuck") {
                    i.rows.insert(0, row(Task::Quit, RowState::Active, ""));
                    for r in i.rows.iter_mut().skip(1) {
                        r.state = RowState::Waiting;
                    }
                    i.stuck = true;
                }
                Screen::Working
            }
            "done" => Screen::Done,
            "uninstall" if shot.contains("done") => Screen::Done,
            "uninstall" => Screen::Uninstall,
            "error" => Screen::Error(
                "Couldn't put the new app in place (Operation not permitted). The old one was put back.".into(),
            ),
            _ => Screen::Welcome,
        };
        if base == "done" && shot.contains("notes") {
            i.notes = vec!["Skipped Dock: HOME isn't this account's home folder, so the Dock was left alone.".into()];
        }
        if !i.screen.tall() {
            i.header_from = 76.;
        }
        i
    }

    /// Lets the entrance animations finish (SB_SHOT_DELAY ms, default 1500), saves the frame to SB_SHOT_OUT, quits.
    fn capture_when_ready(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(out) = std::env::var_os("SB_SHOT_OUT").map(PathBuf::from) else { return };
        let settle = std::env::var("SB_SHOT_DELAY").ok().and_then(|v| v.parse().ok()).unwrap_or(1500u64);
        cx.spawn_in(window, async move |_, cx| {
            cx.background_executor().timer(Duration::from_millis(settle)).await;
            let _ = cx.update(|window, cx| {
                if MAC {
                    window.draw(cx).clear(cx);
                }
                match window.render_to_image() {
                    Ok(img) => match img.save(&out) {
                        Ok(()) => eprintln!("sb-shot saved {} ({}x{})", out.display(), img.width(), img.height()),
                        Err(e) => eprintln!("sb-shot could not save {}: {e}", out.display()),
                    },
                    // Linux has no offscreen frame: grab the X screen (shots run alone on Xvfb).
                    Err(_) if cfg!(target_os = "linux") => {
                        let ok = std::process::Command::new("import")
                            .args(["-window", "root"])
                            .arg(&out)
                            .status()
                            .is_ok_and(|s| s.success());
                        eprintln!(
                            "sb-shot {} {} (X screen)",
                            if ok { "saved" } else { "couldn't save" },
                            out.display()
                        );
                    }
                    Err(e) => eprintln!("sb-shot could not render: {e:#}"),
                }
                cx.quit();
            });
        })
        .detach();
    }
}

/// The screenshots' platform: answers like a Mac with Switchboard in /Applications (or like Windows, for the "-win"
/// shots), and changes nothing.
#[cfg(feature = "shots")]
struct Sample {
    win: bool,
}

#[cfg(feature = "shots")]
impl Platform for Sample {
    fn install_dirs(&self) -> Vec<Dir> {
        vec![Dir { path: "/Applications".into(), label: "Applications".into() }]
    }
    fn choices(&self) -> &'static [crate::record::Choice] {
        use crate::record::Choice;
        if self.win { &[Choice::OpenAtLogin, Choice::DesktopShortcut] } else { &[Choice::OpenAtLogin, Choice::Dock] }
    }
    fn choice_text(&self, c: crate::record::Choice) -> (String, String) {
        if self.win { platform::windows::choice_text(c) } else { platform::mac_choice_text(c) }
    }
    fn also_adds(&self) -> Option<String> {
        self.win.then(platform::windows::also_adds)
    }
    fn settings_app(&self) -> &'static str {
        if self.win { "Settings" } else { "System Settings" }
    }
    fn registers(&self) -> bool {
        self.win
    }
    fn set_login_item(&self, _: &std::path::Path, _: bool) -> std::io::Result<platform::Applied> {
        Ok(platform::Applied::Done)
    }
    fn set_in_dock(&self, _: &std::path::Path, _: bool) -> std::io::Result<platform::Applied> {
        Ok(platform::Applied::Done)
    }
    fn open_app(&self, _: &std::path::Path) -> std::io::Result<()> {
        Ok(())
    }
    fn layout(&self, app: &std::path::Path) -> uninstall::Layout {
        use uninstall::{Item, What};
        if self.win {
            let user = PathBuf::from(r"C:\Users\you\AppData");
            return uninstall::Layout {
                app: app.into(),
                shortcuts: vec![user.join(r"Roaming\Microsoft\Windows\Start Menu\Programs\Switchboard.lnk")],
                entries: vec![
                    Item { what: What::LoginItem, path: r"HKCU\Run\Switchboard".into() },
                    Item { what: What::Registry, path: r"HKCU\Uninstall\app".into() },
                ],
                caches: vec![user.join(r"Local\Switchboard\cache")],
                data: vec![user.join(r"Roaming\Switchboard")],
                ..Default::default()
            };
        }
        let lib = PathBuf::from("/Users/you/Library");
        uninstall::Layout {
            app: app.into(),
            login_item: Some(lib.join("LaunchAgents/launcher.plist")),
            in_dock: true,
            caches: vec![lib.join("Caches/app")],
            data: vec![lib.join("Application Support/app")],
            ..Default::default()
        }
    }
}

fn before_options(fresh: bool) -> Screen {
    if fresh { Screen::Connections } else { Screen::Options }
}

#[test]
fn only_a_new_install_asks_how_to_connect() {
    assert_eq!(before_options(true), Screen::Connections);
    assert_eq!(before_options(false), Screen::Options);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "shots")]
    #[test]
    fn finishing_opens_once_without_login_or_dock_changes() {
        let v = Installer::sample("done", None);
        assert!(v.open_after);
        assert!(!v.choices.open_at_login && !v.choices.add_to_dock);
        assert!(!Installer::sample("uninstall-done", None).open_after);
    }

    #[test]
    fn new_removals_need_a_new_preview() {
        let layout = uninstall::Layout { node: Some("helper".into()), ..Default::default() };
        let before = uninstall::plan(&layout, true, |_| false);
        let after = uninstall::plan(&layout, true, |_| true);
        let mut cache = Some((true, before.clone()));
        assert!(!preview_covers(cache.as_ref(), true, &after));
        cache = Some((true, after.clone()));
        assert!(preview_covers(cache.as_ref(), true, &after));
        assert!(preview_covers(cache.as_ref(), true, &before));
        assert!(!preview_covers(cache.as_ref(), false, &before));
    }

    #[test]
    fn repainting_the_uninstaller_reuses_the_plan_until_the_choice_changes() {
        let mut cache = None;
        let mut scans = 0;
        for remove in [false, false, true, true, false] {
            let plan = preview_for(&mut cache, remove, || {
                scans += 1;
                let layout = uninstall::Layout { data: vec!["settings".into()], ..Default::default() };
                uninstall::plan(&layout, remove, |_| true)
            });
            assert_eq!(plan.keep.is_empty(), remove);
        }
        assert_eq!(scans, 3);
    }

    #[test]
    fn a_lost_worker_ends_progress_but_queued_results_come_first() {
        let (tx, rx) = mpsc::channel();
        assert!(next_message(&rx).is_none());
        assert!(tx.send(Msg::Finished(Ok(Outcome::default()))).is_ok());
        drop(tx);
        assert!(matches!(next_message(&rx), Some(Msg::Finished(Ok(_)))));
        assert!(matches!(next_message(&rx), Some(Msg::Finished(Err(_)))));
    }

    #[test]
    fn the_window_waits_for_work_but_not_for_work_that_crashed() {
        assert!(!ask_to_stop(None));
        let (go, wait) = mpsc::channel::<()>();
        let work = (Arc::new(AtomicBool::new(false)), std::thread::spawn(move || wait.recv().unwrap()));
        assert!(ask_to_stop(Some(&work)));
        assert!(work.0.load(Ordering::Relaxed), "it was asked to stop");
        drop(go); // and now it crashes
        while !work.1.is_finished() {
            std::thread::yield_now();
        }
        assert!(!ask_to_stop(Some(&work)));
    }

    #[test]
    fn a_closed_window_stays_only_to_say_something() {
        assert!(closes_after(&Ok(Outcome::default())));
        assert!(closes_after(&Err(crate::swap::STOPPED.into())));
        assert!(!closes_after(&Ok(Outcome { notes: vec!["The old copy couldn't be removed.".into()] })));
        assert!(!closes_after(&Err("Couldn't copy the app (disk full). Nothing was changed.".into())));
    }
}

// While the question is up the user can still quit in the app itself.
fn wait_for_choice(rx: &mpsc::Receiver<bool>, stop: impl Fn() -> bool, closed: impl Fn() -> bool) -> bool {
    loop {
        match rx.recv_timeout(Duration::from_millis(400)) {
            Ok(yes) => return yes,
            Err(mpsc::RecvTimeoutError::Timeout) if !stop() && !closed() => {}
            Err(_) => return false,
        }
    }
}

#[test]
fn late_quit_ends_the_prompt_without_force() {
    let (_tx, rx) = mpsc::channel();
    let checks = std::cell::Cell::new(0);
    assert!(!wait_for_choice(
        &rx,
        || false,
        || {
            checks.set(checks.get() + 1);
            checks.get() == 2
        }
    ));
    assert_eq!(checks.get(), 2);
}
