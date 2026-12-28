//! The install, update and uninstall flows, shared by the screens and --quiet. Each runs on a worker thread and
//! reports what it is doing through `Event`s; the one question it may need answered (force a copy that will not quit)
//! goes back through `ask_force`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::brand::{NAME, bundle};
use crate::platform::{Applied, Dir, DiskImage, Platform, writable};
use crate::record::{self, Choice, Choices, Decision, Record};
use crate::swap;
use crate::uninstall;
use crate::version::{Kind, Version, kind};

/// How long a running copy gets to quit after it is asked, before the user is asked about forcing it.
pub const QUIT_WAIT: Duration = Duration::from_secs(15);

/// What the installer was told on its command line.
#[derive(Clone, Debug, Default)]
pub struct Opts {
    /// The new bundle; found next to the installer when not given.
    pub app: Option<PathBuf>,
    /// The folder to install into, instead of the usual ones.
    pub dest: Option<PathBuf>,
    pub choices: Choices,
    pub open: bool,
    pub force_quit: bool,
    pub remove_data: bool,
    pub eject: bool,
}

/// Everything known before anything changes: what is being installed, where, over what.
#[derive(Clone, Debug)]
pub struct Setup {
    pub payload: PathBuf,
    pub version: Version,
    pub dir: Dir,
    pub dest: PathBuf,
    /// The installed version: None when nothing is installed, Some(None) when its version is unreadable.
    pub installed: Option<Option<Version>>,
    pub kind: Kind,
    pub record: Option<Record>,
    pub disk_image: Option<DiskImage>,
    /// A copy is running from `dest`.
    pub running: bool,
    /// Why `dir` was picked over the first choice ("Applications needs an admin password"), if it was.
    pub why_dir: Option<String>,
    /// Problems that do not stop the install (Platform::warnings).
    pub warnings: Vec<String>,
}

impl Setup {
    /// The window's headline and --quiet's first line.
    pub fn title(&self) -> String {
        match &self.kind {
            Kind::Fresh => format!("Install {NAME} {}", self.version),
            Kind::Update { from } => format!("Update {NAME} from {from} to {}", self.version),
            Kind::Reinstall => format!("Reinstall {NAME} {}", self.version),
            Kind::Unknown => format!("Update {NAME} to {}", self.version),
            Kind::Downgrade { .. } => format!("A newer {NAME} is already installed"),
        }
    }

    /// The refusal, for a downgrade.
    pub fn refusal(&self) -> Option<String> {
        let Kind::Downgrade { installed } = &self.kind else { return None };
        Some(format!(
            "You have {NAME} {installed} in {}. This installer contains the older version {}. Nothing changed. \
             To install the older version, uninstall {installed} first.",
            self.dir.label, self.version
        ))
    }

    pub fn is_update(&self) -> bool {
        matches!(self.kind, Kind::Update { .. } | Kind::Unknown)
    }

    /// The first-run choices were made at an earlier install; they are not asked for again.
    pub fn chosen_before(&self) -> bool {
        self.record.is_some()
    }
}

/// The new bundle: `--app`, else `<NAME>.app` next to the installer app (on the disk image), else inside its
/// Resources folder.
pub fn find_payload(given: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(p) = given {
        return if p.join("Contents").is_dir() {
            Ok(p.to_path_buf())
        } else {
            Err(format!("{} isn't a Mac app. Open the installer from the {NAME} disk image.", p.display()))
        };
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    payload_near(&exe).into_iter().find(|p| p.join("Contents").is_dir()).ok_or_else(|| {
        format!("Couldn't find {} next to the installer. Open the installer from the disk image.", bundle())
    })
}

/// Where the app can sit relative to the installer's binary, best first.
fn payload_near(exe: &Path) -> Vec<PathBuf> {
    let mut tries = vec![];
    // <folder>/<Install X.app>/Contents/MacOS/<exe>: the folder holding the installer is four levels up.
    if let Some(folder) = exe.ancestors().nth(4) {
        tries.push(folder.join(bundle()));
    }
    if let Some(contents) = exe.ancestors().nth(2) {
        tries.push(contents.join("Resources").join(bundle()));
    }
    if let Some(dir) = exe.parent() {
        tries.push(dir.join(bundle()));
    }
    tries
}

/// The installed copy, if any: in `dest` when given, else in the usual folders, first found.
pub fn find_installed(p: &dyn Platform, dest: Option<&Path>) -> Option<(Dir, PathBuf)> {
    let name = p.bundle_name();
    dirs_for(p, dest).into_iter().map(|d| (d.path.join(&name), d)).find(|(app, _)| app.exists()).map(|(a, d)| (d, a))
}

fn dirs_for(p: &dyn Platform, dest: Option<&Path>) -> Vec<Dir> {
    match dest {
        Some(d) => vec![Dir { path: d.to_path_buf(), label: d.display().to_string() }],
        None => p.install_dirs(),
    }
}

// One installer or uninstaller at a time per place. The lock lives in the temporary folder, so nothing stays behind
// beside the app. It is never unlinked: that would let a second opener lock another inode. `dest` may be empty (an
// uninstall that finds the app gone already).
fn destination_lock(dest: &Path) -> Result<std::fs::File, String> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    dest.hash(&mut h);
    let path = std::env::temp_dir().join(format!("switchboard-install-{:016x}.lock", h.finish()));
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|e| format!("Couldn't lock the installation folder. {e}"))?;
    // A program being started holds a copy of every open file for a moment, also of a lock just let go.
    for _ in 0..20 {
        if lock.try_lock().is_ok() {
            return Ok(lock);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    Err("Another installer may be using this folder. Try again when it finishes.".into())
}

/// Puts back an app that an install which was cut short (a crash, the power) left moved aside with nothing in its
/// place. Without this the next install saw no app, called itself a fresh install, and left the old copy hidden
/// in the folder for good.
fn put_back(p: &dyn Platform, dirs: &[Dir]) {
    for d in dirs {
        let dest = d.path.join(p.bundle_name());
        let Some(aside) = swap::plan(&dest, &dest, true).backup else { continue };
        if dest.symlink_metadata().is_err() && aside.symlink_metadata().is_ok() {
            let Ok(_lock) = destination_lock(&dest) else { continue };
            if dest.symlink_metadata().is_ok() {
                continue;
            }
            let _ = p.rename(&aside, &dest); // (if it cannot be, the install goes on as before)
        }
    }
}

/// Picks the folder and works out what this install means. Changes nothing, but for putting back an app that an
/// earlier install left moved aside.
pub fn prepare(p: &dyn Platform, opts: &Opts) -> Result<Setup, String> {
    let payload = p.find_payload(opts.app.as_deref())?;
    let version = p.bundle_version(&payload).and_then(|v| Version::parse(&v)).ok_or_else(|| {
        format!(
            "The installer couldn't read the version of {}. Download a new installer and try again.",
            payload.display()
        )
    })?;
    put_back(p, &dirs_for(p, opts.dest.as_deref()));
    let (dir, why_dir) = match find_installed(p, opts.dest.as_deref()) {
        // Said now, before the running app is asked to quit for an update that then cannot be copied in.
        Some((dir, app)) if !writable(&dir.path) => {
            return Err(format!(
                "You can't update {NAME} in {} from this account. Use an account that can change that folder, \
                 or remove the existing copy first. Nothing changed.",
                app.display()
            ));
        }
        Some((dir, _)) => (dir, None),
        None => pick_dir(&dirs_for(p, opts.dest.as_deref()))?,
    };
    let dest = dir.path.join(p.bundle_name());
    let installed = dest.exists().then(|| p.bundle_version(&dest).and_then(|v| Version::parse(&v)));
    let kind = kind(installed.as_ref().map(|v| v.as_ref()), &version);
    let record = p.settings_dir().and_then(|d| record::read(&d));
    let running = installed.is_some() && !p.running(&dest).is_empty();
    let warnings = p.warnings();
    Ok(Setup {
        payload,
        version,
        dir,
        dest,
        installed,
        kind,
        record,
        disk_image: p.disk_image(),
        running,
        why_dir,
        warnings,
    })
}

/// The first folder this account can write to, creating a missing one in the home folder. The reason the first
/// choice was passed over comes back with it.
fn pick_dir(dirs: &[Dir]) -> Result<(Dir, Option<String>), String> {
    let mut why = None;
    for (i, d) in dirs.iter().enumerate() {
        if !d.path.exists() && (i > 0 || dirs.len() == 1) {
            let _ = std::fs::create_dir_all(&d.path);
        }
        if writable(&d.path) {
            return Ok((d.clone(), why));
        }
        if why.is_none() {
            why = Some(format!(
                "Installing in {} requires an administrator password. This installer uses a folder you can change yourself.",
                d.label
            ));
        }
    }
    Err(format!(
        "This account can't install {NAME} in any of these folders. Check their permissions or use another account. {}",
        dirs.iter().map(|d| d.path.display().to_string()).collect::<Vec<_>>().join(", ")
    ))
}

/// A step on the progress list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    Quit,
    Copy,
    Verify,
    Swap,
    /// Windows: the Start menu shortcut and the Settings > Apps entry.
    Register,
    Choices,
    Remove(uninstall::What),
}

impl Task {
    pub fn label(self) -> String {
        match self {
            Task::Quit => format!("Asking {NAME} to quit"),
            Task::Copy => format!("Copying {NAME}"),
            Task::Verify => "Checking the copied app".into(),
            Task::Swap => format!("Moving {NAME} into its folder"),
            Task::Register => format!("Adding {NAME} to the Start menu and Settings > Apps"),
            Task::Choices => "Saving your choices".into(),
            Task::Remove(w) => {
                let l = match w {
                    uninstall::What::App | uninstall::What::Dock | uninstall::What::Registry => w.label().to_string(),
                    _ => lowercase_first(w.label()),
                };
                format!("Removing {l}")
            }
        }
    }
    /// One word for --quiet's lines.
    pub fn tag(self) -> &'static str {
        match self {
            Task::Quit => "quit",
            Task::Copy => "copy",
            Task::Verify => "verify",
            Task::Swap => "swap",
            Task::Register => "register",
            Task::Choices => "first-run",
            Task::Remove(_) => "remove",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Start(Task),
    Done(Task, String),
    /// The running copy did not quit; the flow waits for `ask_force`.
    Stuck,
}

/// What happened, for the done screen.
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub notes: Vec<String>,
}

/// Whether the user closed the window while this worked. What isn't started then stays undone, what is started finishes.
pub type Stop<'a> = &'a dyn Fn() -> bool;

/// Asks a running copy to quit and waits. Err when it is still running and the user would not have it forced.
fn quit_running(
    p: &dyn Platform,
    app: &Path,
    stop: Stop,
    ask_force: &mut dyn FnMut() -> bool,
    ev: &mut dyn FnMut(Event),
) -> Result<(), String> {
    if p.running(app).is_empty() {
        return Ok(());
    }
    ev(Event::Start(Task::Quit));
    p.ask_to_quit(app);
    let gone = wait_gone(p, app, QUIT_WAIT, stop);
    if stop() {
        return Err(swap::STOPPED.into());
    }
    if !gone {
        ev(Event::Stuck);
        if !ask_force() {
            if stop() {
                return Err(swap::STOPPED.into());
            }
            return Err(format!("{NAME} is still open. Quit it, then try again. Nothing was changed."));
        }
        p.force_quit(app);
        if !wait_gone(p, app, Duration::from_secs(5), &|| false) {
            return Err(format!(
                "{NAME} is still open. Quit it yourself, then run the installer again. Nothing changed."
            ));
        }
        ev(Event::Done(Task::Quit, "Forced to quit".into()));
        return Ok(());
    }
    ev(Event::Done(Task::Quit, "Closed".into()));
    Ok(())
}

fn wait_gone(p: &dyn Platform, app: &Path, within: Duration, stop: Stop) -> bool {
    let start = Instant::now();
    while start.elapsed() < within && !stop() {
        if p.running(app).is_empty() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    p.running(app).is_empty()
}

/// The swap's file operations through the platform (its copy and its check).
struct PlatformFs<'a>(&'a dyn Platform, Stop<'a>);

impl swap::Fs for PlatformFs<'_> {
    fn exists(&self, p: &Path) -> bool {
        p.symlink_metadata().is_ok()
    }
    fn copy_tree(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        self.0.copy_app(from, to)
    }
    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        self.0.rename(from, to)
    }
    fn remove_tree(&self, p: &Path) -> std::io::Result<()> {
        self.0.remove_copy(p)
    }
    fn verify(&self, app: &Path) -> std::io::Result<()> {
        self.0.verify_app(app)
    }
    fn stopped(&self) -> bool {
        (self.1)()
    }
}

/// Installs or updates. `choices` are applied only when no first-run record exists yet. Stopped before the swap, it
/// leaves everything as it was; from the swap on it goes through to the end.
pub fn install(
    p: &dyn Platform,
    s: &Setup,
    choices: Choices,
    stop: Stop,
    ask_force: &mut dyn FnMut() -> bool,
    ev: &mut dyn FnMut(Event),
) -> Result<Outcome, String> {
    if let Some(no) = s.refusal() {
        return Err(no);
    }
    let mut out = Outcome::default();
    let _lock = destination_lock(&s.dest)?;
    let installed = s.dest.exists().then(|| p.bundle_version(&s.dest).and_then(|v| Version::parse(&v)));
    if installed != s.installed {
        return Err("The installed app changed. Start the installer again.".into());
    }
    quit_running(p, &s.dest, stop, ask_force, ev)?;

    let plan = swap::plan(&s.payload, &s.dest, s.dest.symlink_metadata().is_ok());
    let fs = PlatformFs(p, stop);
    let mut last: Option<Task> = None;
    let mut progress = |step: swap::Step| {
        let t = match step {
            swap::Step::Copy => Task::Copy,
            swap::Step::Verify => Task::Verify,
            swap::Step::Swap => Task::Swap,
            swap::Step::Cleanup => return,
        };
        if let Some(l) = last.replace(t) {
            ev(Event::Done(l, String::new()));
        }
        ev(Event::Start(t));
    };
    let left = swap::run(&plan, &fs, &mut progress).map_err(|e| e.to_string())?;
    ev(Event::Done(Task::Swap, s.dest.display().to_string()));
    if let Some(l) = left {
        out.notes.push(format!(
            "{NAME} is installed. Some files remain at {}. Check for files you want to keep before removing that folder.",
            l.display()
        ));
    }
    if p.registers() {
        // The app is in place by now, so a failure here is said, not undone.
        ev(Event::Start(Task::Register));
        match p.register(&s.dest, &s.version.to_string()) {
            Ok(d) => ev(Event::Done(Task::Register, d)),
            Err(e) => {
                out.notes.push(format!(
                    "Windows couldn't add the shortcut or uninstall entry. {e} Open {NAME} from its installation folder. Run the installer again to retry."
                ));
                ev(Event::Done(Task::Register, "Failed".into()));
            }
        }
    }

    if s.chosen_before() {
        return Ok(out);
    }
    let Some(settings) = p.settings_dir() else { return Ok(out) };
    let Decision::Apply(c) = record::decide(record::read(&settings), choices) else {
        out.notes.push("Your installation choices were skipped. Check your shortcuts and login settings.".into());
        return Ok(out);
    };
    ev(Event::Start(Task::Choices));
    let mut said = vec![];
    let offered = p.choices();
    for choice in Choice::ALL {
        let (on, what) = (c.get(choice), choice.name());
        // A choice this system does not offer is only mentioned when it was asked for (a --quiet flag).
        if !on {
            if offered.contains(&choice) {
                said.push(format!("{what} off"));
            }
            continue;
        }
        let res = match choice {
            Choice::OpenAtLogin => p.set_login_item(&s.dest, true),
            Choice::Dock => p.set_in_dock(&s.dest, true),
            Choice::DesktopShortcut => p.set_desktop_shortcut(&s.dest, true),
        };
        match res {
            Ok(Applied::Done) => said.push(format!("{what} on")),
            Ok(Applied::Skipped(why)) => {
                said.push(format!("{what} skipped"));
                out.notes.push(format!("Couldn't apply {what}. {why} You can set it up yourself later."));
            }
            Err(e) => {
                said.push(format!("{what} failed"));
                out.notes.push(format!("Couldn't apply {what}. {e} Change it manually after installation."));
            }
        }
    }
    // Saved even when every choice is off, so a later install does not ask again.
    if let Err(e) = record::save(&settings, c, &s.version.to_string(), record::now()) {
        out.notes.push(format!(
            "Couldn't save your choices in {}. {e} Check the folder permissions. The installer may ask again next time.",
            settings.display()
        ));
    }
    ev(Event::Done(Task::Choices, said.join(", ")));
    Ok(out)
}

/// The uninstall plan for the installed copy.
pub fn uninstall_plan(p: &dyn Platform, app: &Path, remove_data: bool) -> uninstall::Plan {
    uninstall::plan(&p.layout(app), remove_data, |q| q.symlink_metadata().is_ok())
}

/// Removes what the plan lists, after the app has quit. Stops at the first failure and says what is left. The user can
/// stop it while it waits for the app to quit; from then on it goes through to the end, so nothing is left without a word.
pub fn uninstall(
    p: &dyn Platform,
    plan: &uninstall::Plan,
    stop: Stop,
    ask_force: &mut dyn FnMut() -> bool,
    ev: &mut dyn FnMut(Event),
) -> Result<Outcome, String> {
    use uninstall::What;
    let app = plan.remove.iter().find(|i| i.what == What::App).map(|i| i.path.clone()).unwrap_or_default();
    let _lock = destination_lock(&app)?;
    quit_running(p, &app, stop, ask_force, ev)?;
    let mut out = Outcome::default();
    // The app first, so a failed removal (such as a file in the app folder held open on Windows) leaves the
    // shortcuts, login item, Dock icon and Settings > Apps entry intact until the app itself is gone.
    let order =
        [What::App, What::LoginItem, What::Dock, What::Shortcuts, What::Registry, What::Caches, What::Data, What::Node];
    for what in order {
        let items: Vec<_> = plan.remove.iter().filter(|i| i.what == what).collect();
        if items.is_empty() {
            continue;
        }
        let t = Task::Remove(what);
        ev(Event::Start(t));
        for i in &items {
            let res = match what {
                What::LoginItem => p.set_login_item(&app, false),
                What::Dock => p.set_in_dock(&app, false),
                What::Registry => p.unregister(&app),
                What::App => p.remove_app(&i.path),
                What::Node => remove_node(&i.path),
                _ => p.remove_item(&i.path).map(|_| Applied::Done),
            };
            match res {
                Ok(Applied::Done) => {}
                Ok(Applied::Skipped(why)) if what == What::App => out.notes.push(why),
                Ok(Applied::Skipped(why)) => out.notes.push(format!("{} is still here. {why}", what.label())),
                Err(e) => {
                    return Err(format!(
                        "Couldn't remove {}. {e} Close anything using it, check its permissions and try again.",
                        i.path.display()
                    ));
                }
            }
            // unregister handles all the listed keys in one call.
            if what == What::Registry {
                break;
            }
        }
        let detail = items.iter().map(|i| i.path.display().to_string()).collect::<Vec<_>>().join(", ");
        ev(Event::Done(t, detail));
    }
    // The login item, Dock icon and shortcuts the record noted are gone now, so a later install asks again.
    if let Some(d) = p.settings_dir()
        && let Err(e) = std::fs::remove_file(record::path(&d))
        && e.kind() != std::io::ErrorKind::NotFound
    {
        out.notes.push(format!("Couldn't clear your installation choices. {e} A new install may skip those options."));
    }
    p.finish_uninstall();
    Ok(out)
}

/// Has switchboard-node take itself out (stop, leave what starts it at login, remove its token), then removes the
/// program if it is still there: on Windows a program cannot delete itself. A node that cannot do that at all (one
/// from before it had `uninstall`, or one that will not run) is left whole. One that began and then reported that
/// something would not go has removed the rest by then: nothing more of it is touched here, the program stays so
/// that `switchboard-node uninstall` can be run again, and the note says it did not finish.
fn remove_node(node: &Path) -> std::io::Result<Applied> {
    if !node.symlink_metadata().is_ok_and(|m| m.is_file())
        || !node.parent().is_some_and(|p| matches!(swap::plain_dir(p), Ok(true)))
    {
        return Ok(Applied::Skipped("Could not verify the helper file. Check the helper on this computer.".into()));
    }
    let mut cmd = std::process::Command::new(node);
    cmd.arg("uninstall").stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    match cmd.output() {
        Ok(out) if out.status.success() => match std::fs::remove_file(node) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Applied::Done),
            result => result.map(|_| Applied::Done),
        },
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr);
            let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("it gave no reason").trim();
            Ok(Applied::Skipped(format!(
                "The {NAME} helper couldn't remove itself. {last} Check the helper on this computer before trying again."
            )))
        }
        Err(e) => Ok(Applied::Skipped(format!(
            "The {NAME} helper couldn't remove itself. {e} Check the helper on this computer before trying again."
        ))),
    }
}

pub fn lowercase_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().chain(c).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uninstall::Layout;
    use std::io;

    /// A platform whose folders are under a temp root.
    struct Test {
        root: PathBuf,
        locked_system: bool,
    }

    impl Platform for Test {
        fn install_dirs(&self) -> Vec<Dir> {
            vec![
                Dir { path: self.root.join("Applications"), label: "Applications".into() },
                Dir { path: self.root.join("home/Applications"), label: "Applications in your home folder".into() },
            ]
        }
        fn set_login_item(&self, _: &Path, _: bool) -> io::Result<Applied> {
            Ok(Applied::Done)
        }
        fn set_in_dock(&self, _: &Path, _: bool) -> io::Result<Applied> {
            Ok(Applied::Skipped("no Dock here".into()))
        }
        fn open_app(&self, _: &Path) -> io::Result<()> {
            Ok(())
        }
        fn settings_dir(&self) -> Option<PathBuf> {
            Some(self.root.join("home/settings"))
        }
        fn layout(&self, app: &Path) -> Layout {
            Layout {
                app: app.into(),
                caches: vec![self.root.join("home/cache")],
                data: vec![self.root.join("home/settings")],
                node: Some(self.root.join("home/bin/switchboard-node")),
                ..Default::default()
            }
        }
    }

    fn app(at: &Path, version: &str) {
        std::fs::create_dir_all(at.join("Contents")).unwrap();
        std::fs::write(
            at.join("Contents/Info.plist"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>"#
            ),
        )
        .unwrap();
    }

    fn setup(tag: &str, locked_system: bool) -> Test {
        let root = crate::testdir::path(&format!("sb-install-flow-{tag}"));
        std::fs::create_dir_all(root.join("Applications")).unwrap();
        if locked_system {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(root.join("Applications"), std::fs::Permissions::from_mode(0o555)).unwrap();
            }
        }
        Test { root, locked_system }
    }

    /// The window is closed the moment a step starts, for each step there is.
    #[test]
    fn closing_at_any_step_leaves_a_whole_app() {
        let t = setup("closing", false);
        let dest = t.root.join("Applications/Switchboard.app");
        let old = prepare(&t, &opts(&t, "1.0.0")).unwrap();
        install(&t, &old, Choices::default(), &|| false, &mut || false, &mut |_| {}).unwrap();
        let new = prepare(&t, &opts(&t, "1.0.1")).unwrap();
        for (at, stops) in [(Task::Copy, true), (Task::Verify, true), (Task::Swap, false)] {
            let closed = std::cell::Cell::new(false);
            let mut ev = |e: Event| closed.set(closed.get() || matches!(e, Event::Start(x) if x == at));
            let res = install(&t, &new, Choices::default(), &|| closed.get(), &mut || false, &mut ev);
            assert!(closed.get(), "{at:?} was reached");
            assert_eq!(res.err().as_deref(), stops.then_some(swap::STOPPED), "{at:?}");
            assert_eq!(t.bundle_version(&dest).as_deref(), Some(if stops { "1.0.0" } else { "1.0.1" }), "{at:?}");
            let left: Vec<_> =
                std::fs::read_dir(dest.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
            assert_eq!(left, ["Switchboard.app"], "{at:?}: no copy stays behind");
        }
        // Uninstalling goes on to the end, whichever step the window was closed at.
        let plan = uninstall_plan(&t, &dest, true);
        uninstall(&t, &plan, &|| true, &mut || false, &mut |_| {}).unwrap();
        assert!(!dest.exists() && !t.root.join("home/settings").exists());
    }

    #[test]
    fn closing_while_the_old_app_quits_changes_nothing() {
        struct Open(Test);
        impl Platform for Open {
            fn install_dirs(&self) -> Vec<Dir> {
                self.0.install_dirs()
            }
            fn set_login_item(&self, a: &Path, on: bool) -> io::Result<Applied> {
                self.0.set_login_item(a, on)
            }
            fn set_in_dock(&self, a: &Path, on: bool) -> io::Result<Applied> {
                self.0.set_in_dock(a, on)
            }
            fn open_app(&self, a: &Path) -> io::Result<()> {
                self.0.open_app(a)
            }
            fn settings_dir(&self) -> Option<PathBuf> {
                self.0.settings_dir()
            }
            fn layout(&self, app: &Path) -> Layout {
                self.0.layout(app)
            }
            fn running(&self, _: &Path) -> Vec<u32> {
                vec![1]
            }
        }
        let t = setup("closing-quit", false);
        let old = prepare(&t, &opts(&t, "1.0.0")).unwrap();
        install(&t, &old, Choices::default(), &|| false, &mut || false, &mut |_| {}).unwrap();
        let new = prepare(&t, &opts(&t, "1.0.1")).unwrap();
        let o = Open(t);
        let mut never = || panic!("nobody is there to ask");
        let no = install(&o, &new, Choices::default(), &|| true, &mut never, &mut |_| {}).unwrap_err();
        assert_eq!(no, swap::STOPPED);
        let plan = uninstall_plan(&o, &new.dest, true);
        assert_eq!(uninstall(&o, &plan, &|| true, &mut never, &mut |_| {}).unwrap_err(), swap::STOPPED);
        assert_eq!(o.bundle_version(&new.dest).as_deref(), Some("1.0.0"));
    }

    impl Drop for Test {
        fn drop(&mut self) {
            // Read on every system (Windows has no mode bits to put back), so the field is never unused there.
            if self.locked_system {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(
                        self.root.join("Applications"),
                        std::fs::Permissions::from_mode(0o755),
                    );
                }
            }
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn opts(t: &Test, v: &str) -> Opts {
        let payload = t.root.join(format!("dmg-{v}/Switchboard.app"));
        app(&payload, v);
        Opts { app: Some(payload), ..Default::default() }
    }

    #[test]
    fn fresh_install_then_update_then_refused_downgrade() {
        let t = setup("cycle", false);
        let s = prepare(&t, &opts(&t, "0.8.3")).unwrap();
        assert_eq!(s.kind, Kind::Fresh);
        assert_eq!(s.dir.label, "Applications");
        assert_eq!(s.title(), "Install Switchboard 0.8.3");
        let asked = Choices { open_at_login: true, add_to_dock: true, ..Default::default() };
        let mut events = vec![];
        let out = install(&t, &s, asked, &|| false, &mut || false, &mut |e| events.push(e)).unwrap();
        assert!(events.contains(&Event::Done(Task::Choices, "open at login on, Dock skipped".into())), "{events:?}");
        assert_eq!(out.notes, ["Couldn't apply Dock. no Dock here You can set it up yourself later."]);
        assert_eq!(record::read(&t.root.join("home/settings")).unwrap().choices, asked);

        let s = prepare(&t, &opts(&t, "0.9.0")).unwrap();
        assert_eq!(s.title(), "Update Switchboard from 0.8.3 to 0.9.0");
        assert!(s.chosen_before());
        let mut events = vec![];
        install(&t, &s, Choices::default(), &|| false, &mut || false, &mut |e| events.push(e)).unwrap();
        assert!(!events.iter().any(|e| matches!(e, Event::Start(Task::Choices))), "first-run choices applied twice");
        assert_eq!(crate::platform::info_plist_version(&s.dest).as_deref(), Some("0.9.0"));

        let s = prepare(&t, &opts(&t, "0.8.4")).unwrap();
        assert_eq!(s.kind, Kind::Downgrade { installed: Version::parse("0.9.0").unwrap() });
        let no = install(&t, &s, Choices::default(), &|| false, &mut || false, &mut |_| {}).unwrap_err();
        assert!(no.contains("You have Switchboard 0.9.0") && no.contains("older version 0.8.4"), "{no}");
        assert_eq!(crate::platform::info_plist_version(&s.dest).as_deref(), Some("0.9.0"), "unchanged");
    }

    #[test]
    fn first_run_requires_absence_at_preview_and_install() {
        let t = setup("choices-change", false);
        let path = record::path(&t.settings_dir().unwrap());
        let s = prepare(&t, &opts(&t, "1.0.0")).unwrap();
        assert!(!s.chosen_before());
        std::fs::create_dir_all(&path).unwrap();
        let asked = Choices { open_at_login: true, ..Default::default() };
        let out = install(&t, &s, asked, &|| false, &mut || false, &mut |_| {}).unwrap();
        assert!(out.notes.iter().any(|n| n.contains("installation choices")));

        let s = prepare(&t, &opts(&t, "1.0.1")).unwrap();
        assert!(s.chosen_before());
        std::fs::remove_dir(&path).unwrap();
        let mut events = vec![];
        install(&t, &s, asked, &|| false, &mut || false, &mut |e| events.push(e)).unwrap();
        assert!(!events.contains(&Event::Start(Task::Choices)));
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn falls_back_to_the_home_folder_and_says_why() {
        let t = setup("locked", true);
        if writable(&t.root.join("Applications")) {
            return; // running as root: every folder is writable
        }
        let s = prepare(&t, &opts(&t, "1.0.0")).unwrap();
        assert_eq!(s.dir.label, "Applications in your home folder");
        assert!(s.why_dir.as_deref().unwrap().contains("requires an administrator password"));
    }

    #[cfg(unix)]
    #[test]
    fn an_installed_copy_this_account_cannot_change_is_said_before_anything_happens() {
        use std::os::unix::fs::PermissionsExt;
        let t = setup("readonly", false);
        app(&t.root.join("Applications/Switchboard.app"), "0.8.3");
        let lock =
            |m| std::fs::set_permissions(t.root.join("Applications"), std::fs::Permissions::from_mode(m)).unwrap();
        lock(0o555);
        if writable(&t.root.join("Applications")) {
            return; // running as root: every folder is writable
        }
        let said = prepare(&t, &opts(&t, "0.9.0")).map(|s| s.dir.label);
        lock(0o755);
        let no = said.unwrap_err();
        assert!(no.contains("can't update Switchboard"), "{no}");
        assert!(no.contains("Applications/Switchboard.app") && no.ends_with("Nothing changed."), "{no}");
        // (and no second copy went into the home folder)
        assert!(!t.root.join("home/Applications/Switchboard.app").exists());
    }

    #[test]
    fn only_one_writer_per_destination() {
        let t = setup("lock", false);
        let s = prepare(&t, &opts(&t, "0.9.0")).unwrap();
        let guard = destination_lock(&s.dest).unwrap();
        assert!(install(&t, &s, Choices::default(), &|| false, &mut || false, &mut |_| {}).is_err());
        assert!(destination_lock(&s.dest.with_file_name("other")).is_ok());
        drop(guard);
        assert!(destination_lock(&s.dest).is_ok());
    }

    #[test]
    fn an_app_left_moved_aside_by_a_cut_short_install_is_put_back() {
        let t = setup("aside", false);
        // as a power cut in the middle of an update leaves the folder: the old app aside, nothing in its place
        app(&t.root.join("Applications/.Switchboard.app.old"), "0.8.3");
        let s = prepare(&t, &opts(&t, "0.9.0")).unwrap();
        assert_eq!(s.kind, Kind::Update { from: Version::parse("0.8.3").unwrap() }, "{}", s.title());
        assert_eq!(crate::platform::info_plist_version(&s.dest).as_deref(), Some("0.8.3"));
        install(&t, &s, Choices::default(), &|| false, &mut || false, &mut |_| {}).unwrap();
        assert_eq!(crate::platform::info_plist_version(&s.dest).as_deref(), Some("0.9.0"));
        assert!(!t.root.join("Applications/.Switchboard.app.old").exists(), "nothing left behind");
        // an app that is in place is never replaced by a leftover
        app(&t.root.join("Applications/.Switchboard.app.old"), "0.1.0");
        let s = prepare(&t, &opts(&t, "0.9.1")).unwrap();
        assert_eq!(crate::platform::info_plist_version(&s.dest).as_deref(), Some("0.9.0"));
        drop(s);
    }

    #[test]
    fn uninstall_reports_choices_that_could_not_be_cleared() {
        let t = setup("choices-stuck", false);
        let dest = t.root.join("Applications/Switchboard.app");
        app(&dest, "1.0.0");
        std::fs::create_dir_all(record::path(&t.settings_dir().unwrap())).unwrap();
        let plan = uninstall_plan(&t, &dest, false);
        let out = uninstall(&t, &plan, &|| false, &mut || false, &mut |_| {}).unwrap();
        assert!(out.notes.iter().any(|n| n.contains("installation choices")));
    }

    #[test]
    fn uninstall_keeps_data_unless_asked() {
        let t = setup("uninstall", false);
        let s = prepare(&t, &opts(&t, "1.0.0")).unwrap();
        install(&t, &s, Choices::default(), &|| false, &mut || false, &mut |_| {}).unwrap();
        std::fs::create_dir_all(t.root.join("home/cache")).unwrap();

        let plan = uninstall_plan(&t, &s.dest, false);
        uninstall(&t, &plan, &|| false, &mut || false, &mut |_| {}).unwrap();
        assert!(!s.dest.exists() && !t.root.join("home/cache").exists());
        assert!(t.root.join("home/settings").exists(), "data kept");
        assert!(!t.root.join("home/settings/first-run.json").exists(), "choices are asked again next time");

        app(&s.dest, "1.0.0");
        let plan = uninstall_plan(&t, &s.dest, true);
        uninstall(&t, &plan, &|| false, &mut || false, &mut |_| {}).unwrap();
        assert!(!t.root.join("home/settings").exists());
    }

    /// A stand-in for switchboard-node: `uninstall` removes its token and says so, or fails when told to.
    #[cfg(unix)]
    fn fake_node(t: &Test, works: bool) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let node = t.root.join("home/bin/switchboard-node");
        std::fs::create_dir_all(node.parent().unwrap()).unwrap();
        std::fs::write(t.root.join("home/node.json"), "{}").unwrap();
        let body = if works {
            "#!/bin/sh\n[ \"$1\" = uninstall ] || exit 2\nrm \"$(dirname \"$0\")/../node.json\"\n"
        } else {
            "#!/bin/sh\necho 'usage: switchboard-node pair <hub> <code>' >&2\nexit 2\n"
        };
        std::fs::write(&node, body).unwrap();
        std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
        node
    }

    #[cfg(unix)]
    #[test]
    fn uninstall_leaves_the_node_alone_unless_data_goes_too() {
        let t = setup("uninstall-node", false);
        let s = prepare(&t, &opts(&t, "1.0.0")).unwrap();
        install(&t, &s, Choices::default(), &|| false, &mut || false, &mut |_| {}).unwrap();
        let node = fake_node(&t, true);
        let token = t.root.join("home/node.json");

        let plan = uninstall_plan(&t, &s.dest, false);
        assert_eq!(plan.keep.last().map(|i| i.what), Some(uninstall::What::Node));
        uninstall(&t, &plan, &|| false, &mut || false, &mut |_| {}).unwrap();
        assert!(node.exists() && token.exists(), "the computer stays linked");

        app(&s.dest, "1.0.0");
        let plan = uninstall_plan(&t, &s.dest, true);
        let mut done = vec![];
        let out = uninstall(&t, &plan, &|| false, &mut || false, &mut |e| {
            if let Event::Done(t, _) = e {
                done.push(t);
            }
        })
        .unwrap();
        assert!(!token.exists(), "the node was asked to take itself out");
        assert!(!node.exists(), "and its program is gone");
        assert_eq!(done.last(), Some(&Task::Remove(uninstall::What::Node)), "last, after everything of the app's");
        assert!(out.notes.is_empty(), "{:?}", out.notes);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_place_of_the_node_is_left_alone() {
        let t = setup("uninstall-node-link", false);
        let node = fake_node(&t, true);
        let target = node.with_extension("other");
        std::fs::rename(&node, &target).unwrap();
        std::os::unix::fs::symlink(&target, &node).unwrap();
        assert!(matches!(remove_node(&node).unwrap(), Applied::Skipped(_)));
        assert!(node.is_symlink() && t.root.join("home/node.json").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_node_that_cannot_remove_itself_is_left_whole_and_said() {
        let t = setup("uninstall-old-node", false);
        let s = prepare(&t, &opts(&t, "1.0.0")).unwrap();
        install(&t, &s, Choices::default(), &|| false, &mut || false, &mut |_| {}).unwrap();
        let node = fake_node(&t, false);
        let plan = uninstall_plan(&t, &s.dest, true);
        let out = uninstall(&t, &plan, &|| false, &mut || false, &mut |_| {}).unwrap();
        assert!(!s.dest.exists(), "the app itself is still uninstalled");
        assert!(node.exists() && t.root.join("home/node.json").exists(), "not half removed");
        assert_eq!(
            out.notes,
            ["This computer's connection to the home computer is still here. The Switchboard helper couldn't remove \
              itself. usage: switchboard-node pair <hub> <code> Check the helper on this computer before trying again."]
        );
    }

    #[test]
    fn task_labels() {
        assert_eq!(
            Task::Remove(uninstall::What::Node).label(),
            "Removing this computer's connection to the home computer"
        );
        assert_eq!(Task::Remove(uninstall::What::Dock).label(), "Removing Dock icon");
        assert_eq!(Task::Remove(uninstall::What::Registry).label(), "Removing Settings > Apps entry");
        assert_eq!(Task::Remove(uninstall::What::Caches).label(), "Removing cached files, logs and window positions");
        assert_eq!(Task::Remove(uninstall::What::App).label(), "Removing Switchboard");
    }

    #[test]
    fn finds_the_app_next_to_the_installer() {
        let tries = payload_near(Path::new("/Volumes/S/Install S.app/Contents/MacOS/switchboard-install"));
        assert_eq!(tries[0], Path::new("/Volumes/S").join(bundle()), "the disk image's root comes first");
        assert_eq!(tries[1], Path::new("/Volumes/S/Install S.app/Contents/Resources").join(bundle()));
    }

    #[test]
    fn missing_payload_says_where_to_open_from() {
        let e = find_payload(Some(Path::new("/nowhere/Switchboard.app"))).unwrap_err();
        assert!(e.contains("isn't a Mac app"));
    }

    /// Answers like Windows: registers every install, offers a desktop shortcut instead of the Dock, and keeps a
    /// registry entry the uninstaller removes after the app.
    struct Registering {
        t: Test,
        calls: std::sync::Mutex<Vec<String>>,
        /// The app's folder is open in a terminal: it can be emptied but not removed.
        folder_stays: bool,
        /// Another program holds a file in the app folder open.
        app_busy: bool,
    }

    impl Registering {
        fn said(&self, s: String) {
            self.calls.lock().unwrap().push(s);
        }
    }

    impl Platform for Registering {
        fn install_dirs(&self) -> Vec<Dir> {
            self.t.install_dirs()
        }
        fn choices(&self) -> &'static [Choice] {
            &[Choice::OpenAtLogin, Choice::DesktopShortcut]
        }
        fn set_login_item(&self, _: &Path, on: bool) -> io::Result<Applied> {
            self.said(format!("login {on}"));
            Ok(Applied::Done)
        }
        fn set_in_dock(&self, _: &Path, _: bool) -> io::Result<Applied> {
            panic!("Windows has no Dock")
        }
        fn set_desktop_shortcut(&self, _: &Path, on: bool) -> io::Result<Applied> {
            self.said(format!("desktop {on}"));
            Ok(Applied::Done)
        }
        fn registers(&self) -> bool {
            true
        }
        fn register(&self, _: &Path, version: &str) -> io::Result<String> {
            self.said(format!("register {version}"));
            Ok("start menu".into())
        }
        fn remove_app(&self, app: &Path) -> io::Result<Applied> {
            if self.app_busy {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "file in use"));
            }
            swap::remove_tree(app)?;
            if self.folder_stays {
                std::fs::create_dir_all(app)?;
                return Ok(Applied::Skipped("The empty folder is still there.".into()));
            }
            Ok(Applied::Done)
        }
        fn unregister(&self, app: &Path) -> io::Result<Applied> {
            assert!(!app.join("Contents").exists(), "the entry goes after the app");
            self.said("unregister".into());
            Ok(Applied::Done)
        }
        fn open_app(&self, _: &Path) -> io::Result<()> {
            Ok(())
        }
        fn settings_dir(&self) -> Option<PathBuf> {
            self.t.settings_dir()
        }
        fn layout(&self, app: &Path) -> Layout {
            Layout {
                entries: vec![uninstall::Item { what: uninstall::What::Registry, path: "HKCU\\entry".into() }],
                ..self.t.layout(app)
            }
        }
    }

    #[test]
    fn a_registering_system_registers_every_install_and_applies_choices_once() {
        let r = Registering {
            t: setup("registering", false),
            calls: Default::default(),
            folder_stays: false,
            app_busy: false,
        };
        let s = prepare(&r, &opts(&r.t, "0.8.3")).unwrap();
        let asked = Choices { desktop_shortcut: true, ..Default::default() };
        let mut events = vec![];
        install(&r, &s, asked, &|| false, &mut || false, &mut |e| events.push(e)).unwrap();
        assert!(events.contains(&Event::Done(Task::Register, "start menu".into())), "{events:?}");
        assert!(
            events.contains(&Event::Done(Task::Choices, "open at login off, desktop shortcut on".into())),
            "the Dock is not offered, so not mentioned: {events:?}"
        );
        let s = prepare(&r, &opts(&r.t, "0.9.0")).unwrap();
        install(&r, &s, Choices { open_at_login: true, ..Default::default() }, &|| false, &mut || false, &mut |_| {})
            .unwrap();
        assert_eq!(*r.calls.lock().unwrap(), ["register 0.8.3", "desktop true", "register 0.9.0"]);

        let mut plan = uninstall_plan(&r, &s.dest, false);
        plan.remove.push(uninstall::Item { what: uninstall::What::Registry, path: "HKCU\\protocol".into() });
        r.calls.lock().unwrap().clear();
        uninstall(&r, &plan, &|| false, &mut || false, &mut |_| {}).unwrap();
        assert_eq!(*r.calls.lock().unwrap(), ["unregister"]);
    }

    #[test]
    fn an_empty_folder_that_stays_does_not_stop_the_uninstall() {
        let r = Registering {
            t: setup("folder-stays", false),
            calls: Default::default(),
            folder_stays: true,
            app_busy: false,
        };
        let s = prepare(&r, &opts(&r.t, "1.0.0")).unwrap();
        install(&r, &s, Choices::default(), &|| false, &mut || false, &mut |_| {}).unwrap();
        let plan = uninstall_plan(&r, &s.dest, true);
        let out = uninstall(&r, &plan, &|| false, &mut || false, &mut |_| {}).unwrap();
        assert_eq!(r.calls.lock().unwrap().last().unwrap(), "unregister", "no dead entry in Settings");
        assert!(!r.t.root.join("home/settings").exists(), "the settings went too");
        assert_eq!(out.notes, ["The empty folder is still there."]);
    }

    #[test]
    fn a_failed_app_removal_leaves_shortcuts_and_login_item_intact() {
        let r =
            Registering { t: setup("app-busy", false), calls: Default::default(), folder_stays: false, app_busy: true };
        let s = prepare(&r, &opts(&r.t, "1.0.0")).unwrap();
        install(&r, &s, Choices::default(), &|| false, &mut || false, &mut |_| {}).unwrap();
        let shortcut = r.t.root.join("home/desktop/Switchboard.lnk");
        std::fs::create_dir_all(shortcut.parent().unwrap()).unwrap();
        std::fs::write(&shortcut, "lnk").unwrap();
        r.calls.lock().unwrap().clear();
        let mut plan = uninstall_plan(&r, &s.dest, false);
        plan.remove.push(uninstall::Item { what: uninstall::What::LoginItem, path: "HKCU\\Run\\Switchboard".into() });
        plan.remove.push(uninstall::Item { what: uninstall::What::Shortcuts, path: shortcut.clone() });
        let err = uninstall(&r, &plan, &|| false, &mut || false, &mut |_| {}).unwrap_err();
        assert!(err.contains("file in use"), "{err}");
        assert!(shortcut.exists(), "shortcut must stay when app removal fails");
        assert!(r.calls.lock().unwrap().is_empty(), "neither login item nor registry should be touched: {:?}", r.calls);
    }
}
