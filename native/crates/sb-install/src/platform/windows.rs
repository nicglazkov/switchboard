//! Windows. A per-user install with no admin rights: the app goes in %LOCALAPPDATA%\Programs\Switchboard (the
//! exe, its license notices and the uninstaller), and everything else is under HKCU or in the user's own folders:
//! a Start menu shortcut (always), a desktop shortcut and an HKCU Run value for "Open at login" (both only when
//! chosen), and the Settings > Apps entry under HKCU\...\Uninstall.
//!
//! A running copy is asked to quit by closing its windows (WM_CLOSE, the same as clicking the close button), and is
//! stopped with TerminateProcess only when the user says so. The uninstaller lives in the app's folder, so when it
//! removes that folder it moves its own exe to the temp folder last, and deletes it from there once it has exited.
//!
//! Tests point every place at a throwaway folder and registry key with SB_INSTALL_TEST_ROOT and
//! SB_INSTALL_TEST_REG (both or neither), so a test run never touches the real Start menu, desktop, Run key or
//! Settings > Apps.

use std::path::{Path, PathBuf};

use crate::brand::{DESKTOP_ID, HOMEPAGE, NAME, PUBLISHER};
use crate::record::Choice;

/// A throwaway folder that stands in for every folder the installer writes to. Tests only.
pub const TEST_ROOT: &str = "SB_INSTALL_TEST_ROOT";
/// A throwaway HKCU key (`Software\SwitchboardTest-<anything>`) that stands in for the Uninstall, Run and
/// AppUserModelId keys. Tests only.
pub const TEST_REG: &str = "SB_INSTALL_TEST_REG";
const TEST_REG_PREFIX: &str = r"Software\SwitchboardTest-";

/// The app's exe in its folder.
pub fn exe_name() -> String {
    format!("{NAME}.exe")
}

/// The uninstaller's name in the app's folder (a copy of the installer with nothing attached).
pub fn uninstaller_name() -> String {
    format!("Uninstall {NAME}.exe")
}

/// Every place the Windows backend reads or writes outside the app's folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Places {
    /// The folder the app's folder goes in: %LOCALAPPDATA%\Programs.
    pub programs: PathBuf,
    /// The user's Start menu programs folder.
    pub start_menu: PathBuf,
    /// None when Windows has no Desktop folder: it was deleted, or moved to a drive that isn't there now.
    pub desktop: Option<PathBuf>,
    /// The app's settings folder (settings.json, first-run.json): %APPDATA%\Switchboard.
    pub settings: PathBuf,
    /// %LOCALAPPDATA%\Switchboard\cache, and \logs (sb-desktop's logs.rs), which the server shares on Windows.
    pub cache: PathBuf,
    pub logs: PathBuf,
    /// HKCU subkeys.
    pub uninstall_key: String,
    pub run_key: String,
    pub protocol_key: String,
    /// Where Windows looks up the name the app's notifications show (GPUI writes it the first time).
    pub aumid_key: String,
    /// Where `switchboard-node install` puts the node: %LOCALAPPDATA%\Switchboard\switchboard-node.exe.
    pub node: PathBuf,
    /// Running against a test sandbox.
    pub test: bool,
}

impl Places {
    /// The real places, or the test sandbox when SB_INSTALL_TEST_ROOT and SB_INSTALL_TEST_REG are set.
    pub fn from_env() -> Result<Places, String> {
        let root = std::env::var_os(TEST_ROOT).filter(|v| !v.is_empty());
        let reg = std::env::var(TEST_REG).ok().filter(|v| !v.is_empty());
        match (root, reg) {
            (None, None) => Places::real(),
            (Some(root), Some(reg)) => Places::sandbox(Path::new(&root), &reg),
            _ => Err(format!("set both {TEST_ROOT} and {TEST_REG}, or neither")),
        }
    }

    pub fn real() -> Result<Places, String> {
        Places::found(&|v| std::env::var_os(v), dirs::desktop_dir())
    }

    /// The real places, from the environment and the desktop Windows names, if it names one.
    fn found(var: &dyn Fn(&str) -> Option<std::ffi::OsString>, desktop: Option<PathBuf>) -> Result<Places, String> {
        let env = |v: &str| var(v).map(PathBuf::from).filter(|p| p.is_absolute());
        let local = env("LOCALAPPDATA").ok_or("LOCALAPPDATA isn't set")?;
        let roaming = env("APPDATA").ok_or("APPDATA isn't set")?;
        let settings = sb_core::cache::settings_dir().unwrap_or_else(|| roaming.join(NAME));
        let cache = sb_core::cache::default_dir().unwrap_or_else(|| local.join(NAME).join("cache"));
        Ok(Places {
            programs: local.join("Programs"),
            start_menu: roaming.join(r"Microsoft\Windows\Start Menu\Programs"),
            desktop: desktop.filter(|d| d.is_dir()),
            settings,
            cache,
            logs: local.join(NAME).join("logs"),
            node: local.join("Switchboard").join("switchboard-node.exe"),
            uninstall_key: format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{DESKTOP_ID}"),
            protocol_key: r"Software\Classes\switchboard".into(),
            run_key: r"Software\Microsoft\Windows\CurrentVersion\Run".into(),
            aumid_key: format!(r"Software\Classes\AppUserModelId\{DESKTOP_ID}"),
            test: false,
        })
    }

    /// Every folder under `root` and every key under HKCU\`reg`.
    pub fn sandbox(root: &Path, reg: &str) -> Result<Places, String> {
        if !root.is_absolute() {
            return Err(format!("{TEST_ROOT} must be a full path"));
        }
        let ok = reg.strip_prefix(TEST_REG_PREFIX).is_some_and(|rest| {
            !rest.is_empty() && rest.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        });
        if !ok {
            return Err(format!(r"{TEST_REG} must be {TEST_REG_PREFIX}<letters, digits or dashes>"));
        }
        Ok(Places {
            programs: root.join("Programs"),
            start_menu: root.join(r"Start Menu\Programs"),
            desktop: Some(root.join("Desktop")),
            settings: root.join("Roaming").join(NAME),
            cache: root.join("Local").join(NAME).join("cache"),
            logs: root.join("Local").join(NAME).join("logs"),
            node: root.join("Local").join("Switchboard").join("switchboard-node.exe"),
            uninstall_key: format!(r"{reg}\Uninstall\{DESKTOP_ID}"),
            protocol_key: format!(r"{reg}\switchboard"),
            run_key: format!(r"{reg}\Run"),
            aumid_key: format!(r"{reg}\AppUserModelId\{DESKTOP_ID}"),
            test: true,
        })
    }

    pub fn start_shortcut(&self) -> PathBuf {
        self.start_menu.join(format!("{NAME}.lnk"))
    }

    pub fn desktop_shortcut(&self) -> Option<PathBuf> {
        Some(self.desktop.as_ref()?.join(format!("{NAME}.lnk")))
    }

    /// The choices Windows offers. No desktop shortcut without a desktop.
    pub fn choices(&self) -> &'static [Choice] {
        if self.desktop.is_some() { &[Choice::OpenAtLogin, Choice::DesktopShortcut] } else { &[Choice::OpenAtLogin] }
    }

    /// Said before installing when there is no desktop to put a shortcut on.
    pub fn no_desktop(&self) -> Option<String> {
        self.desktop
            .is_none()
            .then(|| format!("Windows can't find your Desktop folder. You can still open {NAME} from the Start menu."))
    }
}

/// The options screen's words for a choice on Windows.
pub fn choice_text(c: Choice) -> (String, String) {
    match c {
        Choice::OpenAtLogin => (
            format!("Open {NAME} at login"),
            "Opens the app when you sign in to Windows. This setting sends nothing to anyone and uses none of your plan."
                .into(),
        ),
        Choice::DesktopShortcut => (
            "Add a desktop shortcut".into(),
            format!(
                "Puts {NAME} on your desktop. You get a Start menu shortcut either way. \
                 This setting sends nothing to anyone and uses none of your plan."
            ),
        ),
        Choice::Dock => super::mac_choice_text(c),
    }
}

/// What every Windows install adds besides the app's folder, said on the welcome screen.
pub fn also_adds() -> String {
    format!("{NAME} adds a Start menu shortcut. You can uninstall it from Settings > Apps.")
}

/// A registry value as the Settings > Apps entry holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Str(String),
    Dword(u32),
}

/// A path in double quotes, the way Windows command lines want it.
pub fn quoted(p: &Path) -> String {
    format!("\"{}\"", p.display())
}

/// The values of the Settings > Apps entry for the app installed at `app`.
pub fn uninstall_values(app: &Path, version: &str, size_kb: u32) -> Vec<(&'static str, Value)> {
    let exe = app.join(exe_name());
    let uninstaller = quoted(&app.join(uninstaller_name()));
    let s = |v: String| Value::Str(v);
    vec![
        ("DisplayName", s(NAME.into())),
        ("DisplayVersion", s(version.into())),
        ("Publisher", s(PUBLISHER.into())),
        ("DisplayIcon", s(format!("{},0", exe.display()))),
        ("InstallLocation", s(app.display().to_string())),
        ("UninstallString", s(format!("{uninstaller} --uninstall"))),
        ("QuietUninstallString", s(format!("{uninstaller} --uninstall --quiet"))),
        ("URLInfoAbout", s(HOMEPAGE.into())),
        ("EstimatedSize", Value::Dword(size_kb)),
        ("NoModify", Value::Dword(1)),
        ("NoRepair", Value::Dword(1)),
    ]
}

/// The Run value for "Open at login".
pub fn run_value(app: &Path) -> String {
    quoted(&app.join(exe_name()))
}

/// The size of a folder in KB, rounded up, as Settings > Apps shows it.
pub fn folder_kb(dir: &Path) -> u32 {
    fn walk(p: &Path) -> u64 {
        match p.symlink_metadata() {
            Ok(m) if m.is_dir() => std::fs::read_dir(p).map_or(0, |rd| rd.flatten().map(|e| walk(&e.path())).sum()),
            Ok(m) => m.len(),
            Err(_) => 0,
        }
    }
    u32::try_from(walk(dir).div_ceil(1024)).unwrap_or(u32::MAX)
}

/// True when `path` is `dir` or inside it, compared the way Windows compares paths (case and slashes ignored).
pub fn inside(path: &Path, dir: &Path) -> bool {
    let norm = |p: &Path| {
        let s = p.display().to_string().replace('/', "\\").to_lowercase();
        let s = s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(s);
        s.trim_end_matches('\\').to_string()
    };
    let (p, d) = (norm(path), norm(dir));
    !d.is_empty() && (p == d || p.starts_with(&format!("{d}\\")))
}

/// The command a finished uninstaller leaves behind to delete its own exe (and the folder it sits in) once it has
/// exited: cmd waits two seconds with ping, then deletes. It runs with CREATE_NO_WINDOW, so no console shows.
#[cfg(any(windows, test))]
const DELETE_ARGS: &str = r#"/d /v:off /c ping -n 3 127.0.0.1 >nul & if not exist "%SB_UNINSTALL_EXE%\*" del /q "%SB_UNINSTALL_EXE%" & rmdir "%SB_UNINSTALL_DIR%""#;

#[cfg(any(windows, test))]
fn self_delete_command(folder: &Path) -> std::process::Command {
    // cmd expands %names% even in quotes. Expand a single variable once, keeping the path literal.
    let mut cmd = sb_core::quiet::command("cmd.exe");
    cmd.env("SB_UNINSTALL_DIR", folder);
    cmd.env("SB_UNINSTALL_EXE", folder.join(uninstaller_name()));
    cmd
}

/// The messages for what the GPU check found (see sys::graphics).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Graphics {
    Hardware,
    /// Only Windows' software renderer (the Basic Render Driver) can draw.
    SoftwareOnly,
    None,
}

impl Graphics {
    pub fn warning(self) -> Option<String> {
        match self {
            Graphics::Hardware => None,
            Graphics::SoftwareOnly => Some(format!(
                "Windows is using its basic display driver. {NAME} may feel slow. \
                 Install the driver from your computer or graphics card maker."
            )),
            Graphics::None => Some(format!(
                "{NAME} needs DirectX 11. Your current graphics driver doesn't support it. \
                 Install or update the driver from your computer or graphics card maker, then try again."
            )),
        }
    }
}

const TEMP_OWNER: &str = ".switchboard-installer";

#[cfg(any(windows, test))]
fn reserve_temp(dir: &Path) -> std::io::Result<()> {
    // A PID can be reused. Never adopt an existing folder, even one with our name.
    std::fs::create_dir(dir)?;
    if let Err(e) = std::fs::write(dir.join(TEMP_OWNER), NAME) {
        let _ = std::fs::remove_dir(dir);
        return Err(e);
    }
    Ok(())
}

/// Move the running uninstaller to a private folder, trying the install volume if TEMP is elsewhere.
#[cfg(any(windows, test))]
fn move_uninstaller(own: &Path, temp: &Path) -> std::io::Result<PathBuf> {
    let move_to = |parent: &Path| {
        let away = parent.join(format!("sb-uninstall-{}", std::process::id()));
        reserve_temp(&away)?;
        if let Err(e) = std::fs::rename(own, away.join(uninstaller_name())) {
            let _ = std::fs::remove_file(away.join(TEMP_OWNER));
            let _ = std::fs::remove_dir(&away);
            return Err(e);
        }
        Ok(away)
    };
    move_to(temp).or_else(|e| match own.parent().and_then(Path::parent) {
        Some(parent) => move_to(parent),
        None => Err(e),
    })
}

/// Removes leftover `sb-setup-<pid>` and `sb-uninstall-<pid>` folders in `temp` whose installer process is gone.
/// Leaves `my_pid`, live PIDs and unrelated folders alone.
pub fn clean_stale_setup_dirs(temp: &Path, my_pid: u32, alive: impl Fn(u32) -> bool) {
    let Ok(entries) = std::fs::read_dir(temp) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let rest = name.strip_prefix("sb-setup-").or_else(|| name.strip_prefix("sb-uninstall-"));
        let Some(pid) =
            rest.filter(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit())).and_then(|r| r.parse::<u32>().ok())
        else {
            continue;
        };
        if pid != my_pid
            && !alive(pid)
            && entry.file_type().is_ok_and(|t| t.is_dir())
            && std::fs::read_to_string(entry.path().join(TEMP_OWNER)).is_ok_and(|s| s == NAME)
        {
            if name.starts_with("sb-uninstall-") {
                let _ = remove_file(&entry.path().join(uninstaller_name()));
                let _ = remove_file(&entry.path().join(TEMP_OWNER));
                let _ = std::fs::remove_dir(entry.path());
            } else {
                let _ = crate::swap::remove_tree(&entry.path());
            }
        }
    }
}

fn remove_empty(dir: &Path) {
    if matches!(crate::swap::plain_dir(dir), Ok(true)) {
        let _ = std::fs::remove_dir(dir);
    }
}

fn same_location(location: Option<&str>, app: &Path) -> bool {
    location.is_some_and(|value| app.to_str().is_some_and(|s| s.eq_ignore_ascii_case(value)))
}

fn remove_file(path: &Path) -> std::io::Result<()> {
    let parent = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    if !crate::swap::plain_dir(parent)? {
        return Ok(());
    }
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(meta) if meta.is_file() => std::fs::remove_file(path),
        Ok(_) => Err(std::io::Error::other("This is no longer a regular file.")),
        Err(e) => Err(e),
    }
}

#[cfg(any(windows, test))]
fn remove_copy(dir: &Path) -> std::io::Result<()> {
    use crate::swap::{Left, remove_app_folder};
    match remove_app_folder(dir, &uninstaller_name(), |p| std::fs::remove_file(p))? {
        Left::Nothing => Ok(()),
        Left::Folder(e) => Err(e),
        Left::Uninstaller => Err(std::io::Error::other("Couldn't remove the old uninstaller.")),
        Left::Kept(_) => Err(std::io::Error::other(format!(
            "Move the remaining files in {} to a safe place and try again.",
            dir.display()
        ))),
    }
}

fn files(layout: &mut crate::uninstall::Layout, p: &Places) {
    use crate::uninstall::{Item, What};
    let mut keep = Vec::new();
    for dir in [&layout.app, &p.cache, &p.settings, &p.logs] {
        match crate::swap::plain_dir(dir) {
            Ok(false) => continue,
            Err(_) => {
                keep.push(dir.clone());
                continue;
            }
            Ok(true) => {}
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            keep.push(dir.clone());
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                keep.push(dir.clone());
                continue;
            };
            let path = entry.path();
            let name = entry.file_name();
            let n = name.to_str().unwrap_or("");
            if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
                keep.push(path);
            } else if dir == &layout.app {
                if !crate::swap::installed_file(&path) && !name.eq_ignore_ascii_case(uninstaller_name().as_str()) {
                    keep.push(path);
                }
            } else if dir == &p.cache
                && matches!(n, "sessions.json" | "sessions.json.bak" | "folders.json" | "folders.json.bak")
            {
                layout.caches.push(path);
            } else if dir == &p.settings
                && matches!(n, "settings.json" | "settings.json.bak" | "update.json" | "update.json.bak")
            {
                layout.data.push(path);
            } else if dir == &p.logs && (n == format!("{NAME}.log") || (1..=5).any(|i| n == format!("{NAME}.log.{i}")))
            {
                layout.caches.push(path);
            } else if dir != &p.settings || n != crate::record::FILE {
                keep.push(path);
            }
        }
    }
    keep.sort();
    keep.dedup();
    layout.entries.extend(keep.into_iter().map(|path| Item { what: What::Other, path }));
}

#[cfg(windows)]
pub use real::Windows;
#[cfg(windows)]
pub use sys::{alert, attach_console, graphics};

#[cfg(windows)]
mod real {
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    use super::super::{Applied, Dir, Platform};
    use super::{Places, Value, exe_name, folder_kb, inside, run_value, sys, uninstall_values, uninstaller_name};
    use crate::brand::NAME;
    use crate::record::Choice;
    use crate::swap::Left;
    use crate::uninstall::{Item, Layout, What};

    pub struct Windows {
        places: Places,
        /// Where the attached app was unpacked, removed at cleanup.
        unpacked: Mutex<Option<PathBuf>>,
        /// The folder the uninstaller moved its own exe to, deleted after it exits.
        self_delete: Mutex<Option<PathBuf>>,
    }

    impl Windows {
        pub fn new(places: Places) -> Windows {
            if !places.test {
                Self::clean_stale();
            }
            Windows { places, unpacked: Mutex::new(None), self_delete: Mutex::new(None) }
        }

        fn clean_stale() {
            let live: std::collections::HashSet<u32> = sys::processes().into_iter().map(|(p, _)| p).collect();
            if live.is_empty() {
                return;
            }
            super::clean_stale_setup_dirs(&std::env::temp_dir(), std::process::id(), |pid| live.contains(&pid));
        }

        fn present(&self, key: &str, value: Option<&str>) -> bool {
            match windows_registry::CURRENT_USER.open(key) {
                Ok(k) => value.is_none_or(|v| k.get_value(v).is_ok()),
                Err(_) => false,
            }
        }
    }

    fn reg_err(e: windows::core::Error) -> io::Error {
        io::Error::other(e.message())
    }

    /// Missing is fine when removing.
    fn gone(r: windows::core::Result<()>) -> io::Result<()> {
        match r {
            Err(e) if e.code() == windows::core::HRESULT::from_win32(2) => Ok(()),
            r => r.map_err(reg_err),
        }
    }

    impl Platform for Windows {
        fn install_dirs(&self) -> Vec<Dir> {
            vec![Dir { path: self.places.programs.clone(), label: "Programs in your user folder".into() }]
        }

        fn bundle_name(&self) -> String {
            NAME.into()
        }

        fn find_payload(&self, given: Option<&Path>) -> Result<PathBuf, String> {
            if let Some(p) = given {
                return if p.join(exe_name()).is_file() {
                    Ok(p.to_path_buf())
                } else {
                    Err(format!(
                        "{} is missing from {}. Download a new installer and try again.",
                        exe_name(),
                        p.display()
                    ))
                };
            }
            if let Some(p) = self.unpacked.lock().ok().and_then(|u| u.clone()) {
                return Ok(p);
            }
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let missing =
                || format!("The installer is missing {NAME}. Download {NAME}-Setup again and open the new copy.");
            if !crate::pack::attached(&exe).map_err(|e| e.to_string())?.is_some() {
                return Err(missing());
            }
            if !self.places.test {
                Self::clean_stale();
            }
            let root = std::env::temp_dir().join(format!("sb-setup-{}", std::process::id()));
            super::reserve_temp(&root).map_err(|e| format!("Couldn't create a temporary setup folder. {e}"))?;
            let dir = root.join(NAME);
            if let Err(e) = crate::pack::extract(&exe, &dir) {
                let _ = crate::swap::remove_tree(dir.parent().unwrap_or(&dir));
                return Err(format!("Couldn't unpack {NAME}. {e} Download the installer again and retry."));
            }
            if let Ok(mut u) = self.unpacked.lock() {
                *u = Some(dir.clone());
            }
            Ok(dir)
        }

        fn choices(&self) -> &'static [Choice] {
            self.places.choices()
        }

        fn also_adds(&self) -> Option<String> {
            Some(super::also_adds())
        }

        fn choice_text(&self, c: Choice) -> (String, String) {
            super::choice_text(c)
        }

        fn settings_app(&self) -> &'static str {
            "Settings"
        }

        fn warnings(&self) -> Vec<String> {
            sys::graphics().warning().into_iter().chain(self.places.no_desktop()).collect()
        }

        fn bundle_version(&self, app: &Path) -> Option<String> {
            sys::file_version(&app.join(exe_name()))
        }

        fn running(&self, app: &Path) -> Vec<u32> {
            let me = std::process::id();
            sys::processes().into_iter().filter(|(pid, exe)| *pid != me && inside(exe, app)).map(|(p, _)| p).collect()
        }

        fn ask_to_quit(&self, app: &Path) {
            sys::close_windows(&self.running(app));
        }

        fn force_quit(&self, app: &Path) {
            for pid in self.running(app) {
                sys::terminate(pid);
            }
        }

        fn remove_copy(&self, app: &Path) -> io::Result<()> {
            super::remove_copy(app)
        }

        fn verify_app(&self, app: &Path) -> io::Result<()> {
            // Never run here: a copy that reads back as a Windows program with a version is good enough, and
            // starting it could open its window.
            let exe = app.join(exe_name());
            let mut head = [0u8; 2];
            std::io::Read::read_exact(&mut std::fs::File::open(&exe)?, &mut head)?;
            if &head != b"MZ" {
                return Err(io::Error::other(format!("{} isn't a Windows program", exe.display())));
            }
            sys::file_version(&exe).map(|_| ()).ok_or_else(|| io::Error::other("it states no version"))
        }

        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            // A just-stopped process or a virus scan of the new files can hold them for a moment.
            let mut last = None;
            for _ in 0..15 {
                match std::fs::rename(from, to) {
                    Ok(()) => return Ok(()),
                    Err(e) if e.kind() == io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(32) => {
                        last = Some(e);
                        std::thread::sleep(std::time::Duration::from_millis(200));
                    }
                    Err(e) => return Err(e),
                }
            }
            Err(last.unwrap_or_else(|| io::Error::other("busy")))
        }

        fn set_login_item(&self, app: &Path, on: bool) -> io::Result<Applied> {
            let key = windows_registry::CURRENT_USER;
            if on {
                key.create(&self.places.run_key).and_then(|k| k.set_string(NAME, run_value(app))).map_err(reg_err)?;
            } else if let Ok(k) = key.options().read().write().open(&self.places.run_key) {
                if k.get_string(NAME).ok().as_deref() != Some(run_value(app).as_str()) {
                    return Ok(Applied::Skipped("The login item changed. Check Startup apps in Windows.".into()));
                }
                gone(k.remove_value(NAME))?;
            }
            Ok(Applied::Done)
        }

        fn set_in_dock(&self, _app: &Path, _on: bool) -> io::Result<Applied> {
            Ok(Applied::Skipped("Windows has no Dock; the Start menu shortcut is always added".into()))
        }

        fn set_desktop_shortcut(&self, app: &Path, on: bool) -> io::Result<Applied> {
            let Some(lnk) = self.places.desktop_shortcut() else {
                return Ok(Applied::Skipped("Windows can't find your Desktop folder".into()));
            };
            if on {
                std::fs::create_dir_all(lnk.parent().unwrap_or(Path::new("")))?;
                sys::shortcut(&lnk, &app.join(exe_name()), app)?;
            } else {
                crate::swap::remove_tree(&lnk)?;
            }
            Ok(Applied::Done)
        }

        fn registers(&self) -> bool {
            true
        }

        fn register(&self, app: &Path, version: &str) -> io::Result<String> {
            std::fs::create_dir_all(&self.places.start_menu)?;
            sys::shortcut(&self.places.start_shortcut(), &app.join(exe_name()), app)?;
            let protocol = windows_registry::CURRENT_USER.create(&self.places.protocol_key).map_err(reg_err)?;
            protocol.set_string("", "URL:Switchboard").map_err(reg_err)?;
            protocol.set_string("URL Protocol", "").map_err(reg_err)?;
            let command = format!(r#""{}" "%1""#, app.join(exe_name()).display());
            windows_registry::CURRENT_USER
                .create(format!(r"{}\shell\open\command", self.places.protocol_key))
                .and_then(|key| key.set_string("", command))
                .map_err(reg_err)?;
            let k = windows_registry::CURRENT_USER.create(&self.places.uninstall_key).map_err(reg_err)?;
            for (name, v) in uninstall_values(app, version, folder_kb(app)) {
                match v {
                    Value::Str(s) => k.set_string(name, s),
                    Value::Dword(d) => k.set_u32(name, d),
                }
                .map_err(reg_err)?;
            }
            Ok(format!("{}, HKCU\\{}", self.places.start_shortcut().display(), self.places.uninstall_key))
        }

        fn unregister(&self, app: &Path) -> io::Result<Applied> {
            let registration = windows_registry::CURRENT_USER.open(&self.places.uninstall_key);
            if let Ok(key) = registration {
                if !super::same_location(key.get_string("InstallLocation").ok().as_deref(), app) {
                    return Ok(Applied::Skipped("The registration may belong to another copy.".into()));
                }
                drop(key);
                gone(windows_registry::CURRENT_USER.remove_tree(&self.places.uninstall_key))?;
            }
            let command = format!(r"{}\shell\open\command", self.places.protocol_key);
            let ours = format!(r#""{}" "%1""#, app.join(exe_name()).display());
            if windows_registry::CURRENT_USER.open(&command).and_then(|key| key.get_string("")).ok() == Some(ours) {
                gone(windows_registry::CURRENT_USER.remove_tree(&self.places.protocol_key))?;
            }
            gone(windows_registry::CURRENT_USER.remove_tree(&self.places.aumid_key))?;
            Ok(Applied::Done)
        }

        fn remove_app(&self, app: &Path) -> io::Result<Applied> {
            // Opened from Explorer, or from a terminal in the app's folder, this program works in that folder, and
            // Windows won't remove a folder a program works in.
            let _ = std::env::set_current_dir(std::env::temp_dir());
            let me = std::env::current_exe()?;
            let aside = |own: &Path| {
                if !inside(&me, app) {
                    return std::fs::remove_file(own);
                }
                // A running exe can be renamed but not deleted: move it out, and delete it once it has quit.
                let away = super::move_uninstaller(own, &std::env::temp_dir())?;
                let _ = std::fs::remove_file(away.join(super::TEMP_OWNER)); // (the clean-up at the end takes the program and an empty folder)
                if let Ok(mut s) = self.self_delete.lock() {
                    *s = Some(away);
                }
                Ok(())
            };
            Ok(match crate::swap::remove_app_folder(app, &uninstaller_name(), aside)? {
                Left::Nothing => Applied::Done,
                Left::Kept(paths) => Applied::Skipped(format!(
                    "Kept {}",
                    paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")
                )),
                Left::Uninstaller => Applied::Skipped(format!(
                    "{NAME} is gone. Close this window, then delete the remaining uninstaller in {}.",
                    app.display()
                )),
                Left::Folder(e) => Applied::Skipped(format!(
                    "{NAME} is gone. Its folder is still at {}. {e} Check what is inside before removing it.",
                    app.display()
                )),
            })
        }

        fn remove_item(&self, file: &Path) -> io::Result<()> {
            super::remove_file(file)
        }

        fn finish_uninstall(&self) {
            for dir in [&self.places.logs, &self.places.cache, &self.places.settings] {
                super::remove_empty(dir);
            }
            if let Some(parent) = self.places.logs.parent() {
                super::remove_empty(parent);
            }
        }

        fn cleanup(&self) {
            if let Some(dir) = self.unpacked.lock().ok().and_then(|mut u| u.take()) {
                let _ = crate::swap::remove_tree(dir.parent().unwrap_or(&dir));
            }
            if let Some(dir) = self.self_delete.lock().ok().and_then(|mut s| s.take()) {
                sys::delete_after_exit(&dir);
            }
        }

        fn own_install(&self) -> Option<PathBuf> {
            let me = std::env::current_exe().ok()?;
            let dir = me.parent()?;
            let named = me.file_name().is_some_and(|n| n.eq_ignore_ascii_case(uninstaller_name().as_str()));
            (named && dir.join(exe_name()).is_file()).then(|| dir.to_path_buf())
        }

        fn open_app(&self, app: &Path) -> io::Result<()> {
            sys::start_detached(&app.join(exe_name()), app)
        }

        fn settings_dir(&self) -> Option<PathBuf> {
            if crate::swap::plain_dir(&self.places.settings).is_err() {
                return None;
            }
            Some(self.places.settings.clone())
        }

        fn layout(&self, app: &Path) -> Layout {
            let p = &self.places;
            let mut entries = vec![];
            if self.present(&p.run_key, Some(NAME)) {
                entries.push(Item { what: What::LoginItem, path: format!(r"HKCU\{}\{NAME}", p.run_key).into() });
            }
            for key in [&p.uninstall_key, &p.aumid_key, &p.protocol_key] {
                if self.present(key, None) {
                    entries.push(Item { what: What::Registry, path: format!(r"HKCU\{key}").into() });
                }
            }
            let mut layout = Layout {
                app: app.to_path_buf(),
                shortcuts: std::iter::once(p.start_shortcut()).chain(p.desktop_shortcut()).collect(),
                entries,
                node: Some(p.node.clone()),
                ..Default::default()
            };
            super::files(&mut layout, p);
            layout
        }
    }
}

/// The calls into Windows.
#[cfg(windows)]
mod sys {
    use std::io;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};

    use windows::Win32::Foundation::{CloseHandle, HMODULE, HWND, LPARAM, WPARAM};
    use windows::Win32::Graphics::Direct3D::{
        D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
    };
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice,
    };
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
    use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile,
    };
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
        QueryFullProcessImageNameW, TerminateProcess,
    };
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, MB_ICONWARNING, MB_OK, MessageBoxW, PostMessageW,
        WM_CLOSE,
    };
    use windows::core::{BOOL, HSTRING, Interface, PWSTR};

    use super::Graphics;
    use crate::brand::{DESKTOP_ID, NAME};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;

    /// ProductVersion from the exe's version resource ("0.8.4", "1.0.0-beta.2"), else its fixed file version.
    pub fn file_version(exe: &Path) -> Option<String> {
        let name = HSTRING::from(exe.as_os_str());
        unsafe {
            let size = GetFileVersionInfoSizeW(&name, None);
            if size == 0 {
                return None;
            }
            let mut buf = vec![0u8; size as usize];
            GetFileVersionInfoW(&name, None, size, buf.as_mut_ptr().cast()).ok()?;
            let query = |sub: &str| -> Option<(*const u8, u32)> {
                let mut p = std::ptr::null_mut();
                let mut len = 0u32;
                VerQueryValueW(buf.as_ptr().cast(), &HSTRING::from(sub), &mut p, &mut len)
                    .as_bool()
                    .then_some((p as *const u8, len))
                    .filter(|(p, l)| !p.is_null() && *l > 0)
            };
            let mut langs = vec![(0x0409u16, 0x04b0u16)];
            if let Some((p, len)) = query(r"\VarFileInfo\Translation")
                && len >= 4
            {
                let w = p as *const u16;
                langs.insert(0, (*w, *w.add(1)));
            }
            for (lang, cp) in langs {
                if let Some((p, len)) = query(&format!(r"\StringFileInfo\{lang:04x}{cp:04x}\ProductVersion")) {
                    let s = std::slice::from_raw_parts(p as *const u16, len as usize);
                    let v = String::from_utf16_lossy(s).trim_end_matches('\0').trim().to_string();
                    if !v.is_empty() {
                        return Some(v);
                    }
                }
            }
            let (p, len) = query("\\")?;
            if (len as usize) < 16 {
                return None;
            }
            // VS_FIXEDFILEINFO: dwFileVersionMS at 8, dwFileVersionLS at 12.
            let d =
                |at: usize| u32::from_le_bytes(std::slice::from_raw_parts(p.add(at), 4).try_into().unwrap_or([0; 4]));
            let (ms, ls) = (d(8), d(12));
            Some(format!("{}.{}.{}", ms >> 16, ms & 0xffff, ls >> 16))
        }
    }

    /// Every process this account can see, with its exe's full path.
    pub fn processes() -> Vec<(u32, PathBuf)> {
        let mut out = vec![];
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut more = Process32FirstW(snap, &mut e).is_ok();
            while more {
                if let Some(p) = image_path(e.th32ProcessID) {
                    out.push((e.th32ProcessID, p));
                }
                more = Process32NextW(snap, &mut e).is_ok();
            }
            let _ = CloseHandle(snap);
        }
        out
    }

    fn image_path(pid: u32) -> Option<PathBuf> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut buf = vec![0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
            let _ = CloseHandle(h);
            ok.then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
        }
    }

    /// Posts WM_CLOSE to the visible top-level windows of these processes: the same as clicking their close button.
    pub fn close_windows(pids: &[u32]) {
        unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
            let pids = unsafe { &*(lp.0 as *const Vec<u32>) };
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
            if pids.contains(&pid) && unsafe { IsWindowVisible(hwnd) }.as_bool() {
                let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }
            BOOL(1)
        }
        if pids.is_empty() {
            return;
        }
        let list = pids.to_vec();
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(&list as *const Vec<u32> as isize));
        }
    }

    pub fn terminate(pid: u32) {
        unsafe {
            if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                let _ = TerminateProcess(h, 1);
                let _ = CloseHandle(h);
            }
        }
    }

    /// A .lnk at `lnk` that opens `exe` in `dir`, carrying the app's AppUserModelID so the taskbar groups its
    /// windows with the pinned shortcut.
    pub fn shortcut(lnk: &Path, exe: &Path, dir: &Path) -> io::Result<()> {
        let io = |e: windows::core::Error| io::Error::other(e.message());
        unsafe {
            // Already initialized on this thread is fine.
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(io)?;
            link.SetPath(&HSTRING::from(exe.as_os_str())).map_err(io)?;
            link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str())).map_err(io)?;
            link.SetDescription(&HSTRING::from(NAME)).map_err(io)?;
            link.SetIconLocation(&HSTRING::from(exe.as_os_str()), 0).map_err(io)?;
            let store: IPropertyStore = link.cast().map_err(io)?;
            store.SetValue(&PKEY_AppUserModel_ID, &PROPVARIANT::from(DESKTOP_ID)).map_err(io)?;
            store.Commit().map_err(io)?;
            let file: IPersistFile = link.cast().map_err(io)?;
            file.Save(&HSTRING::from(lnk.as_os_str()), true).map_err(io)?;
        }
        Ok(())
    }

    /// What can draw GPUI's window: a Direct3D 11 device at feature level 10.1 or better, as gpui_windows makes it.
    pub fn graphics() -> Graphics {
        unsafe {
            let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return Graphics::None };
            let mut found = Graphics::None;
            let mut i = 0;
            while let Ok(adapter) = factory.EnumAdapters1(i) {
                i += 1;
                let soft = adapter.GetDesc1().is_ok_and(|d| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0);
                let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1];
                let ok = D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(&levels),
                    D3D11_SDK_VERSION,
                    None,
                    None,
                    None,
                )
                .is_ok();
                // The Basic Render Driver shows up as an adapter with no SOFTWARE flag but this vendor id.
                let basic = adapter.GetDesc1().is_ok_and(|d| d.VendorId == 0x1414 && d.DeviceId == 0x8c);
                if ok && !soft && !basic {
                    return Graphics::Hardware;
                }
                if ok {
                    found = Graphics::SoftwareOnly;
                }
            }
            found
        }
    }

    /// Deletes `folder` (the uninstaller's own exe and its folder) once this process has exited.
    pub fn delete_after_exit(folder: &Path) {
        let _ = super::self_delete_command(folder)
            .raw_arg(super::DELETE_ARGS)
            .current_dir(std::env::temp_dir())
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }

    pub fn start_detached(exe: &Path, dir: &Path) -> io::Result<()> {
        std::process::Command::new(exe)
            .current_dir(dir)
            .creation_flags(DETACHED_PROCESS)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
    }

    /// A plain message box, for when the installer's own window cannot open (no graphics driver, say).
    pub fn alert(title: &str, text: &str) {
        unsafe {
            MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(title), MB_OK | MB_ICONWARNING);
        }
    }

    /// The installer is a window program, so it has no console of its own. When it was started from one and its
    /// output is not already going to a pipe or file (--quiet, --help, --version), print there.
    pub fn attach_console() {
        use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE};
        unsafe {
            let out = GetStdHandle(STD_OUTPUT_HANDLE);
            if out.map_or(true, |h| h.is_invalid() || h.0.is_null()) {
                let _ = AttachConsole(ATTACH_PARENT_PROCESS);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn windows_uninstall_from_inside_the_app_folder() {
        use super::super::Platform;
        // Only the child changes its working directory. Other tests may run in parallel.
        if std::env::var_os("SB_TRY_CWD_CHILD").is_none() {
            let result = sb_core::quiet::command(std::env::current_exe().unwrap())
                .arg("windows_uninstall_from_inside_the_app_folder")
                .env("SB_TRY_CWD_CHILD", "1")
                .output()
                .unwrap();
            assert!(result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"));
            return;
        }
        let root = crate::testdir::path("sb-install-cwd");
        let places = Places::sandbox(&root, r"Software\SwitchboardTest-cwd").unwrap();
        let app = root.join(NAME);
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join(uninstaller_name()), "test").unwrap();
        std::env::set_current_dir(&app).unwrap();
        Windows::new(places).remove_app(&app).unwrap();
        assert!(!app.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn cancelled_setup_keeps_empty_settings() {
        use super::super::Platform;
        let root = crate::testdir::path("sb-install-cancel");
        let places = Places::sandbox(&root, r"Software\SwitchboardTest-cancel").unwrap();
        std::fs::create_dir_all(&places.settings).unwrap();
        let windows = Windows::new(places.clone());
        windows.cleanup();
        assert!(places.settings.is_dir());
        windows.finish_uninstall();
        assert!(!places.settings.exists());
    }

    #[test]
    fn update_cleanup_keeps_other_files_like_uninstall() {
        let root = crate::testdir::path("sb-install-update");
        let dir = root.join(".Switchboard.old");
        std::fs::create_dir_all(dir.join("notes")).unwrap();
        std::fs::write(dir.join("notes/personal"), "mine").unwrap();
        std::fs::write(dir.join(exe_name()), "old").unwrap();
        std::fs::write(dir.join(uninstaller_name()), "old").unwrap();
        assert!(remove_copy(&dir).is_err());
        assert_eq!(std::fs::read(dir.join("notes/personal")).unwrap(), b"mine");
        assert!(!dir.join(exe_name()).exists());
        assert!(!dir.join(uninstaller_name()).exists());
        std::fs::rename(dir.join("notes"), root.join("notes")).unwrap();
        remove_copy(&dir).unwrap();
        assert!(!dir.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn registration_must_match_the_copy_being_removed() {
        let app = Path::new("Programs/Switchboard");
        assert!(same_location(Some("Programs/switchboard"), app));
        assert!(!same_location(Some("Other/Switchboard"), app));
        assert!(!same_location(None, app));
    }

    #[test]
    fn full_removal_lists_other_files_and_never_recurses_into_them() {
        use crate::uninstall::{Layout, What, plan};
        let root = crate::testdir::path("sb-install-review");
        let p = Places::sandbox(&root, r"Software\SwitchboardTest-files").unwrap();
        let mut layout = Layout { app: p.programs.join(NAME), ..Default::default() };
        for dir in [&layout.app, &p.settings, &p.cache, &p.logs] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("personal.txt"), "mine").unwrap();
        }
        let settings = p.settings.join("settings.json");
        std::fs::write(&settings, "{}").unwrap();
        std::fs::write(p.cache.join("sessions.json"), "{}").unwrap();
        files(&mut layout, &p);
        let reviewed = plan(&layout, true, Path::exists);
        assert_eq!(reviewed.keep.len(), 4);
        assert!(reviewed.keep.iter().all(|item| item.what == What::Other && item.path.ends_with("personal.txt")));
        assert_eq!(reviewed.remove.len(), 3);
        std::fs::remove_file(&settings).unwrap();
        std::fs::create_dir(&settings).unwrap();
        std::fs::write(settings.join("changed"), "mine").unwrap();
        assert!(remove_file(&settings).is_err());
        assert!(settings.join("changed").is_file());
    }

    #[test]
    fn sandbox_puts_everything_under_its_root() {
        let root = if cfg!(windows) { PathBuf::from(r"C:\t\sb") } else { PathBuf::from("/t/sb") };
        let p = Places::sandbox(&root, r"Software\SwitchboardTest-ab12").unwrap();
        for dir in [&p.programs, &p.start_menu, p.desktop.as_ref().unwrap(), &p.settings, &p.cache, &p.logs] {
            assert!(dir.starts_with(&root), "{}", dir.display());
        }
        for key in [&p.uninstall_key, &p.run_key, &p.aumid_key] {
            assert!(key.starts_with(r"Software\SwitchboardTest-ab12\"), "{key}");
        }
        assert!(p.test);
        assert!(Places::sandbox(&root, r"Software\Microsoft\Windows").is_err());
        assert!(Places::sandbox(&root, r"Software\SwitchboardTest-").is_err());
        assert!(Places::sandbox(&root, r"Software\SwitchboardTest-a\..\..\Microsoft").is_err());
        assert!(Places::sandbox(Path::new("relative"), r"Software\SwitchboardTest-x").is_err());
    }

    /// (#599) Setup ended without a word when Windows named no desktop.
    #[test]
    fn works_without_a_desktop_folder() {
        let home = crate::testdir::path("sb-install-desktop");
        let moved = home.join("OneDrive").join("Desktop");
        std::fs::create_dir_all(&moved).unwrap();
        let var = |v: &str| Some(home.join(v).into_os_string());
        let found = |desktop: Option<PathBuf>| Places::found(&var, desktop).unwrap();

        let there = found(Some(moved.clone()));
        assert_eq!(there.desktop_shortcut(), Some(moved.join(format!("{NAME}.lnk"))));
        assert_eq!(there.choices(), [Choice::OpenAtLogin, Choice::DesktopShortcut]);
        assert_eq!(there.no_desktop(), None);

        // no Desktop folder, and one moved to a drive that isn't there now
        for gone in [None, Some(home.join("unplugged drive").join("Desktop"))] {
            let p = found(gone);
            assert_eq!((p.desktop.clone(), p.desktop_shortcut()), (None, None));
            assert_eq!(p.choices(), [Choice::OpenAtLogin]);
            assert!(p.no_desktop().unwrap().contains("Start menu"));
            assert!(p.start_shortcut().starts_with(home.join("APPDATA")));
        }
        assert!(Places::found(&|_| None, None).unwrap_err().contains("LOCALAPPDATA"));
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_shortcut_that_was_asked_for_is_skipped_without_a_desktop() {
        use super::super::{Applied, Platform};
        let mut p = Places::sandbox(Path::new(r"C:\t\sb"), r"Software\SwitchboardTest-nodesk").unwrap();
        p.desktop = None;
        let w = Windows::new(p.clone());
        let app = Path::new(r"C:\t\sb\Programs\Switchboard");
        assert!(matches!(w.set_desktop_shortcut(app, true).unwrap(), Applied::Skipped(why) if why.contains("Desktop")));
        assert_eq!(w.layout(app).shortcuts, [p.start_shortcut()]);
    }

    #[test]
    fn real_keys_are_per_user() {
        // Only the key paths are checked here: Places::real reads the environment.
        let p = Places::sandbox(Path::new(if cfg!(windows) { r"C:\x" } else { "/x" }), r"Software\SwitchboardTest-x")
            .unwrap();
        assert!(p.uninstall_key.ends_with(&format!(r"\Uninstall\{DESKTOP_ID}")));
        assert_eq!(p.start_shortcut().file_name().unwrap(), format!("{NAME}.lnk").as_str());
    }

    #[test]
    fn settings_apps_entry() {
        let app = Path::new(r"C:\Users\you\AppData\Local\Programs\Switchboard");
        let v = uninstall_values(app, "0.8.4", 41_000);
        let get = |k: &str| v.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(get("DisplayName"), Value::Str(NAME.into()));
        assert_eq!(get("DisplayVersion"), Value::Str("0.8.4".into()));
        assert_eq!(get("Publisher"), Value::Str(PUBLISHER.into()));
        let Value::Str(u) = get("UninstallString") else { panic!() };
        assert!(u.starts_with('"') && u.ends_with(&format!("{}\" --uninstall", uninstaller_name())), "{u}");
        let Value::Str(q) = get("QuietUninstallString") else { panic!() };
        assert!(q.ends_with("--uninstall --quiet"));
        assert_eq!(get("EstimatedSize"), Value::Dword(41_000));
        assert_eq!(get("NoModify"), Value::Dword(1));
        assert_eq!(get("NoRepair"), Value::Dword(1));
        for k in ["DisplayIcon", "InstallLocation", "QuietUninstallString"] {
            assert!(v.iter().any(|(n, _)| *n == k), "{k}");
        }
        assert!(run_value(app).starts_with('"') && run_value(app).ends_with(&format!("{}\"", exe_name())));
    }

    #[test]
    fn paths_compare_like_windows() {
        let app = Path::new(r"C:\Users\You\AppData\Local\Programs\Switchboard");
        assert!(inside(Path::new(r"c:\users\you\appdata\local\programs\switchboard\Switchboard.exe"), app));
        assert!(inside(Path::new(r"\\?\C:\Users\You\AppData\Local\Programs\Switchboard\x\y.exe"), app));
        assert!(inside(app, app));
        assert!(!inside(Path::new(r"C:\Users\You\AppData\Local\Programs\Switchboard2\Switchboard.exe"), app));
        assert!(!inside(Path::new(r"C:\Windows\explorer.exe"), app));
    }

    #[test]
    fn folder_sizes_round_up() {
        let d = crate::testdir::path("sb-install-kb");
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("a"), vec![0u8; 1500]).unwrap();
        std::fs::write(d.join("sub/b"), vec![0u8; 600]).unwrap();
        assert_eq!(folder_kb(&d), 3);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn failed_moves_leave_the_uninstaller_and_existing_folder_alone() {
        let root = crate::testdir::path("sb-install-collision");
        let app = root.join(NAME);
        std::fs::create_dir_all(&app).unwrap();
        let own = app.join(uninstaller_name());
        std::fs::write(&own, "original").unwrap();
        let taken = root.join(format!("sb-uninstall-{}", std::process::id()));
        std::fs::create_dir(&taken).unwrap();
        std::fs::write(taken.join(uninstaller_name()), "other").unwrap();
        assert!(move_uninstaller(&own, &root.join("missing")).is_err());
        assert_eq!(std::fs::read_to_string(own).unwrap(), "original");
        assert_eq!(std::fs::read_to_string(taken.join(uninstaller_name())).unwrap(), "other");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn delayed_cleanup_leaves_a_new_install_alone_when_temp_is_unavailable() {
        let root = crate::testdir::path("sb-install-reinstall");
        let app = root.join(NAME);
        std::fs::create_dir_all(&app).unwrap();
        let own = app.join(uninstaller_name());
        std::fs::write(&own, "old").unwrap();
        let away = move_uninstaller(&own, &root.join("missing")).unwrap();
        assert_eq!(away.parent(), Some(root.as_path()));
        assert!(away.join(uninstaller_name()).is_file());
        std::fs::write(&own, "new").unwrap();
        crate::swap::remove_tree(&away).unwrap();
        assert_eq!(std::fs::read_to_string(&own).unwrap(), "new");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn self_delete_waits_then_removes_only_its_folder() {
        let folder = Path::new(r"C:\Temp %USER% !work!\sb-uninstall-42");
        let c = self_delete_command(folder);
        assert!(!DELETE_ARGS.contains("/s "));
        assert!(DELETE_ARGS.contains(r#"del /q "%SB_UNINSTALL_EXE%""#));
        assert!(DELETE_ARGS.ends_with(r#""%SB_UNINSTALL_DIR%""#));
        assert!(c.get_envs().any(|(k, v)| k == "SB_UNINSTALL_DIR" && v == Some(folder.as_os_str())));
    }

    #[test]
    fn graphics_messages() {
        assert_eq!(Graphics::Hardware.warning(), None);
        assert!(Graphics::None.warning().unwrap().contains("DirectX 11"));
        assert!(Graphics::SoftwareOnly.warning().unwrap().contains("may feel slow"));
    }

    #[test]
    fn stale_setup_folders_are_cleaned_while_live_ones_stay() {
        let d = crate::testdir::path("sb-install-stale-setup");
        let _ = std::fs::remove_dir_all(&d);
        for name in ["sb-setup-111", "sb-uninstall-112", "sb-setup-222", "sb-setup-333", "sb-setup-notes", "other"] {
            std::fs::create_dir_all(&d).unwrap();
            reserve_temp(&d.join(name)).unwrap();
            std::fs::write(d.join(name).join("x"), "data").unwrap();
        }
        reserve_temp(&d.join("sb-uninstall-113")).unwrap();
        for name in ["sb-uninstall-112", "sb-uninstall-113"] {
            std::fs::write(d.join(name).join(uninstaller_name()), "app").unwrap();
        }
        let other = d.join("sb-setup-444");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("mine"), "data").unwrap();
        assert!(reserve_temp(&other).is_err());
        clean_stale_setup_dirs(&d, 333, |pid| pid == 222);
        assert!(other.join("mine").exists());
        assert!(!d.join("sb-setup-111").exists(), "dead setup dir goes");
        assert!(d.join("sb-uninstall-112/x").is_file());
        assert!(!d.join("sb-uninstall-112").join(uninstaller_name()).exists());
        assert!(!d.join("sb-uninstall-113").exists());
        assert!(d.join("sb-setup-222").exists(), "live setup dir stays");
        assert!(d.join("sb-setup-333").exists(), "own setup dir stays");
        assert!(d.join("sb-setup-notes").exists(), "non-pid folder stays");
        assert!(d.join("other").exists(), "unrelated folder stays");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
