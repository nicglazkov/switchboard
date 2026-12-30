//! Only the running installation. Never recurse into a user directory.
#[allow(dead_code)]
#[path = "../../sb-install/src/uninstall.rs"]
pub mod uninstall;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use uninstall::{Layout, Plan, What};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub files: Plan,
    pub helpers: Option<Helpers>,
    pub inventory: crate::removal_inventory::Inventory,
    pub extras: Vec<(PathBuf, (u64, u64))>,
    identity: (u64, u64),
    executable: (u64, u64),
    version: (u64, i64, i64),
}

fn identity(path: &Path) -> io::Result<(u64, u64)> {
    let m = path.symlink_metadata()?;
    Ok((m.dev(), m.ino()))
}

#[derive(Default)]
pub struct Removal {
    pub plan: Option<Review>,
    pub note: String,
    pub busy: bool,
    pub confirmation: Option<HelperCheck>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct HelperCheck {
    pub home: String,
    pub local: Option<String>,
    pub settings: String,
    pub unchecked: bool,
}

fn layout(exe: &Path, home: &Path) -> io::Result<Layout> {
    let mut l = Layout::default();
    if cfg!(target_os = "macos") {
        let app = exe.ancestors().nth(3).ok_or(io::ErrorKind::InvalidInput)?;
        if !exe.ends_with("Switchboard.app/Contents/MacOS/Switchboard")
            || !(app.parent() == Some(Path::new("/Applications"))
                || app.parent() == Some(home.join("Applications").as_path()))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        l.app = app.into();
        let prefix = sb_core::brand::DESKTOP_ID.trim_end_matches(".desktop");
        l.login_item = Some(home.join(format!("Library/LaunchAgents/{prefix}.launcher.plist")));
    } else {
        if exe.starts_with("/usr/lib/switchboard") {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if !["Switchboard-linux-arm64", "Switchboard", "switchboard-app", "Switchboard-linux-x86_64"]
            .iter()
            .any(|s| exe.ends_with(*s))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        l.app = exe.into();
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".local/share"));
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        l.login_item = Some(config.join("autostart/switchboard.desktop"));
        l.shortcuts.push(data.join("applications/switchboard.desktop"));
        for size in [16, 24, 32, 48, 64, 128, 256, 512] {
            l.shortcuts.push(data.join(format!("icons/hicolor/{size}x{size}/apps/switchboard.png")));
        }
        l.shortcuts.push(data.join("pixmaps/switchboard.png"));
    }
    if let Some(dir) = sb_core::cache::default_dir() {
        l.caches = ["sessions.json", "folders.json"].map(|s| dir.join(s)).to_vec();
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().ends_with("-THIRD-PARTY-NOTICES.txt") {
                    l.caches.push(entry.path());
                }
            }
            l.caches.sort();
        }
    }
    if let Some(dir) = sb_core::cache::settings_dir() {
        l.data = ["settings.json", "settings.json.bak"].map(|s| dir.join(s)).to_vec();
    }
    if let Some(dir) = crate::logs::dir().filter(|d| d.is_absolute()) {
        l.caches.push(dir.join(crate::logs::FILE));
        for i in 1..crate::logs::KEEP {
            l.caches.push(dir.join(format!("{}.{i}", crate::logs::FILE)));
        }
    }
    l.node = Some(home.join(".local/bin/switchboard-node"));
    Ok(l)
}

// File names, snippets of a script and cache schemas do not prove ownership.
// The only object we can identify is this installation. In particular, never
// invoke a service uninstaller here. It can stop chats and remove other files.
fn selected(layout: &Layout, exists: impl Fn(&Path) -> bool) -> Plan {
    let mut plan = uninstall::plan(layout, true, exists);
    let (remove, keep): (Vec<_>, Vec<_>) = plan.remove.into_iter().partition(|i| i.what == What::App);
    plan.remove = remove;
    plan.keep.extend(keep);
    plan
}

fn verify_app_target(meta: &fs::Metadata, is_mac: bool) -> bool {
    if meta.file_type().is_symlink() {
        return false;
    }
    if is_mac { meta.is_dir() } else { meta.is_file() }
}

fn owned(path: &Path, app: &Path, owner: u32) -> Option<(u64, u64)> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let m = path.symlink_metadata().ok()?;
        if m.uid() != owner || !m.is_file() || m.nlink() != 1 || path.canonicalize().ok()? != path {
            return None;
        }
        let name = path.file_name()?.to_str()?;
        let scope = if name.ends_with(".launcher.plist") || name.ends_with(".desktop") || name.ends_with(".png") {
            app
        } else if name.starts_with(crate::logs::FILE) {
            Path::new("log")
        } else {
            path
        };
        if sb_core::desktop_file::matches(path, scope) {
            return Some((m.dev(), m.ino()));
        }
    }
    None
}

fn reviewed_files(
    plan: &mut Plan,
    app: &Path,
    owner: u32,
    allowed: impl Fn(&Path) -> bool,
) -> Vec<(PathBuf, (u64, u64))> {
    let mut extras = vec![];
    plan.keep.retain(|item| {
        if matches!(item.what, What::LoginItem | What::Shortcuts | What::Caches)
            && allowed(&item.path)
            && let Some(id) = owned(&item.path, app, owner)
        {
            extras.push((item.path.clone(), id));
            return false;
        }
        true
    });
    extras
}

fn owner_id() -> u32 {
    // No pointer arguments or failure case.
    unsafe { libc::geteuid() }
}

fn login_home() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut result = std::ptr::null_mut();
    let mut buf = vec![0u8; 16384];
    // getpwuid_r initializes entry on success and its strings live in buf.
    let bytes = unsafe {
        if libc::getpwuid_r(owner_id(), entry.as_mut_ptr(), buf.as_mut_ptr().cast(), buf.len(), &mut result) != 0
            || result.is_null()
            || (*result).pw_dir.is_null()
        {
            return None;
        }
        std::ffi::CStr::from_ptr((*result).pw_dir).to_bytes()
    };
    let home = PathBuf::from(std::ffi::OsStr::from_bytes(bytes));
    (home.is_absolute()
        && home.parent().is_some()
        && home.symlink_metadata().ok()?.uid() == owner_id()
        && home.canonicalize().ok()? == home)
        .then_some(home)
}

fn version(exe: &Path) -> io::Result<(u64, i64, i64)> {
    let m = exe.symlink_metadata()?;
    Ok((m.len(), m.mtime(), m.mtime_nsec()))
}

fn ours(path: &Path, owner: u32, bundle: bool) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| verify_app_target(&m, bundle) && m.uid() == owner && (bundle || m.nlink() == 1))
        && path.canonicalize().is_ok_and(|p| p == path)
}

fn standard_location(path: &Path, home: &Path) -> bool {
    let Some(dir) = path.parent() else { return false };
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
    let mac = cfg!(target_os = "macos");
    if name.starts_with(crate::logs::FILE) {
        return dir == home.join(if mac { "Library/Logs/Switchboard" } else { ".local/state/switchboard/logs" });
    }
    if name.ends_with(".launcher.plist") {
        return mac && dir == home.join("Library/LaunchAgents");
    }
    if name.ends_with(".desktop") {
        return !mac && (dir == home.join(".config/autostart") || dir == home.join(".local/share/applications"));
    }
    if name.ends_with(".png") {
        return !mac
            && (dir == home.join(".local/share/pixmaps") || dir.starts_with(home.join(".local/share/icons/hicolor")));
    }
    dir == if mac {
        home.join("Library/Caches").join(sb_core::brand::DESKTOP_ID)
    } else {
        home.join(".cache/switchboard")
    }
}

pub fn review() -> Result<Review, String> {
    let home = login_home().ok_or("I couldn’t verify your home folder. All files stay here.")?;
    let exe = std::env::current_exe().map_err(|_| "I can’t locate this app.")?;
    let l = layout(&exe, &home).map_err(|e| {
        if e.kind() == io::ErrorKind::PermissionDenied {
            "Use your package manager to remove Switchboard. Your chats and settings stay."
        } else {
            "Open the installed copy of Switchboard to remove it."
        }
    })?;
    if !ours(&l.app, owner_id(), cfg!(target_os = "macos")) || !ours(&exe, owner_id(), false) {
        return Err("I couldn’t verify this copy belongs to you. All files stay here.".into());
    }
    let mut plan = selected(&l, |p| !matches!(p.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound));
    let changed = "The app changed. Open the installed copy again.";
    let executable = identity(&exe).map_err(|_| changed)?;
    #[cfg(target_os = "linux")]
    {
        let running = fs::metadata("/proc/self/exe").map_err(|_| changed)?;
        if (running.dev(), running.ino()) != executable {
            return Err(changed.into());
        }
    }
    let mut inventory = crate::removal_inventory::Inventory::local(&home);
    let extras = reviewed_files(&mut plan, &l.app, owner_id(), |path| standard_location(path, &home));
    inventory.desktop(&extras);
    Ok(Review {
        extras,
        helpers: if std::env::var_os("HOME").as_deref() != Some(home.as_os_str()) {
            None
        } else {
            helpers(&home).filter(|parts| {
                !inventory.protect_home() || (inventory.verified_server() && parts.home_command(&home).is_some())
            })
        },
        inventory,
        files: plan,
        identity: identity(&l.app).map_err(|_| changed)?,
        executable,
        version: version(&exe).map_err(|_| changed)?,
    })
}

pub fn kept_folders(plan: &Review) -> Vec<PathBuf> {
    let mut folders: Vec<_> = plan
        .files
        .keep
        .iter()
        .filter_map(|item| item.path.parent())
        .filter(|folder| folder.is_absolute() && folder.parent().is_some())
        .map(Path::to_path_buf)
        .collect();
    folders.sort();
    folders.dedup();
    folders
}

fn same_removal(before: &Review, current: &Review) -> bool {
    before.identity == current.identity
        && before.version == current.version
        && before.executable == current.executable
        && before.extras == current.extras
        && before.files.remove == current.files.remove
}

pub fn run(plan: Review) -> Result<(), String> {
    if cfg!(test) {
        return Err("Removal needs a test launcher.".into());
    }
    if !same_removal(&plan, &review()?) {
        return Err("The list changed. Review it again.".into());
    }
    let home = login_home().ok_or("I couldn’t verify your home folder. All files stay here.")?;
    let trash = home.join(if cfg!(target_os = "macos") { ".Trash" } else { ".local/share/Trash/files" });
    let owner = owner_id();
    move_to_trash(&plan, &trash, cfg!(target_os = "macos"), owner)
}

fn same_volume(device: u64, trash_device: u64) -> Result<(), String> {
    if device != trash_device {
        return Err("Trash is on another drive. Review the files, then quit and move the app to Trash yourself.".into());
    }
    Ok(())
}

fn trash_dir(dir: &Path, owner: u32) -> Result<fs::Metadata, String> {
    let failed = "Could not verify your Trash. Check its permissions and review removal again.";
    // Check the existing prefix before creating anything through it.
    let prefix = dir
        .ancestors()
        .find(|p| {
            !matches!(p.symlink_metadata(),
        Err(e) if e.kind() == io::ErrorKind::NotFound)
        })
        .ok_or(failed)?;
    if prefix.canonicalize().map_err(|_| failed)? != prefix {
        return Err(failed.into());
    }
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|_| failed)?;
    let m = dir.symlink_metadata().map_err(|_| failed)?;
    if dir.canonicalize().map_err(|_| failed)? != dir || !m.is_dir() || m.uid() != owner || m.mode() & 0o022 != 0 {
        return Err(failed.into());
    }
    Ok(m)
}

fn move_to_trash(plan: &Review, trash: &Path, mac: bool, owner: u32) -> Result<(), String> {
    let app = match plan.files.remove.as_slice() {
        [item] if item.what == What::App => &item.path,
        _ => return Err("Review the list again.".into()),
    };
    let changed = "Files changed. Review removal again.";
    let executable = if mac { app.join("Contents/MacOS/Switchboard") } else { app.clone() };
    if !ours(app, owner, mac)
        || !ours(&executable, owner, false)
        || version(&executable).ok() != Some(plan.version)
        || identity(app).ok() != Some(plan.identity)
        || identity(&executable).ok() != Some(plan.executable)
        || plan.extras.iter().any(|(path, id)| owned(path, app, owner) != Some(*id))
    {
        return Err(changed.into());
    }
    for (_, id) in &plan.extras {
        same_volume(id.0, plan.identity.0)?;
    }
    for (path, id) in &plan.extras {
        trash_item(path, *id, path, *id, trash, mac, owner, || owned(path, app, owner) == Some(*id))?;
    }
    trash_item(app, plan.identity, &executable, plan.executable, trash, mac, owner, || {
        version(&executable).ok() == Some(plan.version)
    })
}

// Never replace a file already in Trash, even if it arrives after review.
fn move_exclusive(source: &Path, target: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(source.as_os_str().as_bytes())?;
    let to = std::ffi::CString::new(target.as_os_str().as_bytes())?;
    // Both NUL-terminated path buffers remain live for the syscall.
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    let result = unsafe {
        unsafe extern "C" {
            fn renamex_np(from: *const libc::c_char, to: *const libc::c_char, flags: libc::c_uint) -> libc::c_int;
        }
        const RENAME_EXCL: libc::c_uint = 0x00000004;
        renamex_np(from.as_ptr(), to.as_ptr(), RENAME_EXCL)
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let result = -1;
    if result == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

#[allow(clippy::too_many_arguments)]
fn trash_item(
    app: &Path,
    id: (u64, u64),
    executable: &Path,
    exe_id: (u64, u64),
    trash: &Path,
    mac: bool,
    owner: u32,
    still_valid: impl FnOnce() -> bool,
) -> Result<(), String> {
    let failed = "Couldn’t finish moving files to Trash. Review what remains.";
    if !mac {
        trash_dir(trash.parent().ok_or(failed)?, owner)?;
    }
    let m = trash_dir(trash, owner)?;
    same_volume(id.0, m.dev())?;
    let name = format!("Switchboard-{}{}", sb_core::talk::new_id(), if mac && app != executable { ".app" } else { "" });
    let target = trash.join(&name);
    if !matches!(target.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound)
        || identity(app).ok() != Some(id)
    {
        return Err("The list changed. Review it again.".into());
    }
    // Freedesktop file managers need the original path and deletion date to restore the app.
    // Leave a failed receipt in Trash rather than unlinking a possibly replaced path.
    if !mac {
        use std::io::Write;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::OpenOptionsExt;
        let dir = trash.with_file_name("info");
        trash_dir(&dir, owner)?;
        let path = dir.join(format!("{name}.trashinfo"));
        let mut file =
            fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).map_err(|_| failed)?;
        let mut encoded = String::new();
        for &b in app.as_os_str().as_bytes() {
            if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
                encoded.push(b as char);
            } else {
                encoded.push_str(&format!("%{b:02X}"));
            }
        }
        let date = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
        if writeln!(file, "[Trash Info]\nPath={encoded}\nDeletionDate={date}").is_err() {
            return Err(failed.into());
        }
    }
    if identity(app).ok() != Some(id)
        || identity(executable).ok() != Some(exe_id)
        || !ours(app, owner, mac && app != executable)
        || !ours(executable, owner, false)
        || !still_valid()
        || move_exclusive(app, &target).is_err()
    {
        return Err(failed.into());
    }
    Ok(())
}

#[test]
fn only_the_reviewed_app_moves_even_with_matching_markers() {
    let dir = crate::testdir::path("sb-remove-owned");
    fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let trash = dir.join("Trash/files");
    let app = dir.join("app copy");
    let login = dir.join("login.desktop");
    let cache = dir.join("sessions.json");
    let helper = dir.join("sb.py");
    fs::write(&app, "fixture").unwrap();
    fs::write(&login, format!("[Desktop Entry]\nExec={}", app.display())).unwrap();
    fs::write(&cache, r#"{"v":1,"fetched_at":3,"data":{"machines":[]}}"#).unwrap();
    fs::write(&helper, "# Switchboard machine agent:\ndef uninstall(home=None): pass").unwrap();
    let layout = Layout {
        app: app.clone(),
        login_item: Some(login.clone()),
        node: Some(helper.clone()),
        caches: vec![cache.clone()],
        ..Default::default()
    };
    let owner = dir.metadata().unwrap().uid();
    let id = identity(&app).unwrap();
    let review = Review {
        extras: vec![],
        inventory: Default::default(),
        helpers: None,
        files: selected(&layout, Path::exists),
        identity: id,
        executable: id,
        version: version(&app).unwrap(),
    };
    assert_eq!(kept_folders(&review), vec![dir.clone()]);
    let mut updated = review.clone();
    updated.inventory.lines.push("another log".into());
    updated.files.keep.clear();
    assert!(same_removal(&review, &updated));
    updated.executable.1 ^= 1;
    assert!(!same_removal(&review, &updated));
    assert!(same_volume(1, 2).is_err());
    let link = dir.join("redirect");
    std::os::unix::fs::symlink(&dir, &link).unwrap();
    assert!(move_to_trash(&review, &link.join("files"), false, owner).is_err());
    assert!(app.exists());
    assert!(!dir.join("files").exists());
    assert!(trash_dir(&link.join("more/files"), owner).is_err());
    assert!(!dir.join("more").exists());
    assert!(move_to_trash(&review, &trash, false, owner ^ 1).is_err());
    assert!(move_exclusive(&app, &helper).is_err());
    assert!(fs::read_to_string(&helper).unwrap().starts_with("# Switchboard"));
    let alias = dir.join("another-copy");
    fs::hard_link(&app, &alias).unwrap();
    assert!(move_to_trash(&review, &trash, false, owner).is_err());
    fs::remove_file(alias).unwrap();
    let saved = dir.join("saved");
    fs::rename(&app, &saved).unwrap();
    fs::write(&app, "replacement").unwrap();
    assert!(move_to_trash(&review, &trash, false, owner).is_err());
    assert_eq!(fs::read_to_string(&app).unwrap(), "replacement");
    fs::rename(saved, &app).unwrap();
    fs::write(&app, "different size").unwrap();
    assert!(move_to_trash(&review, &trash, false, owner).is_err());
    let mut review = review;
    review.version = version(&app).unwrap();
    move_to_trash(&review, &trash, false, owner).unwrap();
    assert!(!app.exists() && login.exists() && cache.exists() && helper.exists());
    let info = fs::read_dir(trash.with_file_name("info")).unwrap().next().unwrap().unwrap().path();
    assert!(fs::read_to_string(info).unwrap().contains("app%20copy"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn mac_trash_keeps_the_bundle_intact_and_leaves_neighboring_files() {
    let home = crate::testdir::path("mac-trash-review");
    fs::create_dir_all(&home).unwrap();
    let home = home.canonicalize().unwrap();
    let app = home.join("Applications/Switchboard.app");
    let exe = app.join("Contents/MacOS/Switchboard");
    let trash = home.join(".Trash");
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::write(&exe, "fixture").unwrap();
    let login = home.join("launcher.plist");
    fs::write(&login, "existing").unwrap();
    let layout = Layout { app: app.clone(), login_item: Some(login.clone()), ..Default::default() };
    let plan = Review {
        extras: vec![],
        inventory: Default::default(),
        helpers: None,
        files: selected(&layout, Path::exists),
        identity: identity(&app).unwrap(),
        executable: identity(&exe).unwrap(),
        version: version(&exe).unwrap(),
    };
    let saved = home.join("before");
    fs::rename(&exe, &saved).unwrap();
    fs::write(&exe, "replacement").unwrap();
    assert!(move_to_trash(&plan, &trash, true, home.metadata().unwrap().uid()).is_err());
    assert_eq!(fs::read_to_string(&exe).unwrap(), "replacement");
    fs::rename(saved, &exe).unwrap();
    move_to_trash(&plan, &trash, true, home.metadata().unwrap().uid()).unwrap();
    assert!(!app.exists());
    let moved = fs::read_dir(trash).unwrap().next().unwrap().unwrap().path();
    assert_eq!(fs::read_to_string(moved.join("Contents/MacOS/Switchboard")).unwrap(), "fixture");
    assert_eq!(fs::read_to_string(login).unwrap(), "existing");
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn filenames_do_not_prove_ownership() {
    let l = Layout {
        app: "/app".into(),
        node: Some("/helper".into()),
        data: vec!["/settings".into()],
        caches: vec!["/cache".into()],
        shortcuts: vec!["/shortcut".into()],
        login_item: Some("/login".into()),
        ..Default::default()
    };
    let plan = selected(&l, |_| true);
    assert_eq!(plan.remove.len(), 1);
    assert_eq!(plan.remove[0].what, What::App);
    assert_eq!(plan.keep.len(), 5);
}

#[test]
fn app_target_must_match_platform_kind_and_never_be_a_symlink() {
    let dir = crate::testdir::path("sb-removal-kind");
    let app_dir = dir.join("Switchboard.app");
    let bin_file = dir.join("Switchboard");
    fs::create_dir_all(&app_dir).unwrap();
    fs::write(&bin_file, b"elf").unwrap();
    assert!(verify_app_target(&fs::symlink_metadata(&app_dir).unwrap(), true));
    assert!(!verify_app_target(&fs::symlink_metadata(&app_dir).unwrap(), false));
    assert!(verify_app_target(&fs::symlink_metadata(&bin_file).unwrap(), false));
    assert!(!verify_app_target(&fs::symlink_metadata(&bin_file).unwrap(), true));
    #[cfg(unix)]
    {
        let sym = dir.join("Switchboard-link.app");
        std::os::unix::fs::symlink(&app_dir, &sym).unwrap();
        assert!(!verify_app_target(&fs::symlink_metadata(&sym).unwrap(), true));
        assert!(!verify_app_target(&fs::symlink_metadata(&sym).unwrap(), false));
    }
    let _ = fs::remove_dir_all(&dir);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Helpers {
    kit: PathBuf,
    agent: Option<(u64, u64)>,
    node: Option<(u64, u64)>,
}

fn matching(path: &Path, original: &Path) -> Option<(u64, u64)> {
    use std::io::Read;
    let regular = |p: &Path| p.symlink_metadata().is_ok_and(|m| m.is_file());
    if !ours(path, owner_id(), false) || !regular(original) {
        return None;
    }
    let id = identity(path).ok()?;
    let mut a = fs::File::open(path).ok()?;
    let mut b = fs::File::open(original).ok()?;
    let len = a.metadata().ok()?.len();
    if len == 0 || len != b.metadata().ok()?.len() {
        return None;
    }
    let (mut x, mut y) = ([0; 16384], [0; 16384]);
    let mut remaining = len;
    loop {
        let n = a.read(&mut x).ok()?;
        if n == 0 {
            return (remaining == 0 && b.read(&mut y).ok()? == 0 && identity(path).ok()? == id).then_some(id);
        }
        remaining = remaining.checked_sub(n as u64)?;
        b.read_exact(&mut y[..n]).ok()?;
        if x[..n] != y[..n] {
            return None;
        }
    }
}

impl Helpers {
    fn home_command(&self, home: &Path) -> Option<PathBuf> {
        self.agent?;
        self.node?;
        let cmd = home.join(".local/bin/switchboard");
        if cmd.canonicalize().ok()? != cmd || !sb_core::hostsetup::server_installed(sb_core::hostsetup::Os::this()) {
            return None;
        }
        matching(&cmd, &self.kit.join("scripts/install/switchboard"))?;
        Some(cmd)
    }
}

pub fn local_home(server: Option<String>, node: Option<&sb_core::keys::NodeStatus>) -> bool {
    server.as_deref().is_some_and(crate::state::installed_home) && home_node(node)
}

fn home_node(node: Option<&sb_core::keys::NodeStatus>) -> bool {
    node.is_some_and(|n| n.role == sb_core::keys::Role::Home && n.id.is_some() && n.home.is_none())
}

#[test]
fn home_removal_rejects_another_link_or_server() {
    use sb_core::keys::{NodeStatus, Role};
    let mut node = NodeStatus { role: Role::Home, id: Some("here".into()), ..Default::default() };
    assert!(home_node(Some(&node)));
    assert!(!local_home(None, Some(&node)));
    node.role = Role::Member;
    assert!(!home_node(Some(&node)));
    assert!(!home_node(None));
}

pub fn remove_home(
    plan: Review,
    settings: String,
    node: &dyn sb_core::keys::NodeControl,
    id: Option<String>,
) -> Result<(), String> {
    let changed = "Check the home computer and review removal again.";
    let home = login_home().ok_or(changed)?;
    let cmd = plan.helpers.as_ref().and_then(|p| p.home_command(&home)).ok_or(changed)?;
    if check_helpers(&plan)?.1 != settings {
        return Err(changed.into());
    }
    let current = node.status().map_err(|_| changed)?;
    if current.id != id || current.role != sb_core::keys::Role::Home || current.home.is_some() {
        return Err(changed.into());
    }
    if !quiet(sb_core::quiet::command(cmd).args(["uninstall", "--yes"]))
        || sb_core::hostsetup::server_installed(sb_core::hostsetup::Os::this())
        || [".local/bin/switchboard-node", ".claude/switchboard/sb.py", ".local/bin/switchboard-hub"]
            .iter()
            .any(|p| home.join(p).try_exists().unwrap_or(true))
    {
        return Err("Home removal did not finish. The app stayed here.".into());
    }
    run(plan)
}

fn node_name() -> &'static str {
    if cfg!(target_os = "macos") { "native/dist/switchboard-node-mac" } else { "native/dist/switchboard-node-linux" }
}

fn helpers(home: &Path) -> Option<Helpers> {
    if [
        "SB_SERVER_KIT",
        "SWITCHBOARD_NODE_CONFIG",
        "SWITCHBOARD_BASE",
        "SWITCHBOARD_CONFIG_DIR",
        "SWITCHBOARD_STATE_DIR",
        "SB_HOME",
        "SB_USER_HOME",
        "CLAUDE_CONFIG_DIR",
        "CODEX_HOME",
    ]
    .iter()
    .any(|key| std::env::var_os(key).is_some())
    {
        return None;
    }
    let kit = sb_core::hostsetup::Kit::find()?.root;
    let root = home.canonicalize().ok()?;
    let reviewed = |name: &str, source: &str| {
        let file = home.join(name);
        if file.canonicalize().ok()? != root.join(name) {
            return None;
        }
        matching(&file, &kit.join(source))
    };
    let agent = reviewed(".claude/switchboard/sb.py", "agent/sb.py");
    let node = reviewed(".local/bin/switchboard-node", node_name());
    (agent.is_some() || node.is_some()).then_some(Helpers { kit, agent, node })
}

impl Helpers {
    pub fn description(&self) -> String {
        let mut lines = vec![];
        if self.agent.is_some() {
            lines.push("Remove the matching chat helper, its hooks, tools and search index.");
        }
        if self.node.is_some() {
            lines.push("Remove the matching link program, its login service and connection settings. Other devices may lose access to this computer.");
        }
        lines.push("Finish work here first. New work can arrive during removal. Keep the server, chats, accounts, keys and logs. Review again afterward to see what remains.");
        lines.join(" ")
    }
}

fn remove_link(home: &Path, source: &Path, id: (u64, u64), run: impl FnOnce() -> bool) -> bool {
    let installed = home.join(".local/bin/switchboard-node");
    let service = home.join(if cfg!(target_os = "macos") {
        "Library/LaunchAgents/com.switchboard.node.plist"
    } else {
        ".config/systemd/user/switchboard-node.service"
    });
    matching(&installed, source) == Some(id)
        && run()
        && [installed, service].iter().all(|p| p.symlink_metadata().is_err_and(|e| e.kind() == io::ErrorKind::NotFound))
}

pub fn needs_helpers(board: &sb_core::Snapshot, local: Option<&str>) -> bool {
    board.later.iter().any(|task| {
        (task.live() || task.unsure()) && local.is_none_or(|name| task.machine.is_empty() || task.machine == name)
    }) || local.and_then(|name| board.machine(name)).is_some_and(|m| m.sessions.iter().any(|s| s.alive))
}

#[test]
fn a_waiting_start_on_this_computer_needs_the_helper() {
    let mut board = sb_core::Snapshot::empty();
    board.later.push(sb_core::later::Item { state: "waiting".into(), machine: "one".into(), ..Default::default() });
    assert!(needs_helpers(&board, Some("one")));
    assert!(needs_helpers(&board, None));
    assert!(!needs_helpers(&board, Some("two")));
    board.later[0].state = "unclear".into();
    assert!(needs_helpers(&board, Some("one")));
}

fn quiet(cmd: &mut std::process::Command) -> bool {
    use std::process::Stdio;
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

pub fn check_helpers(plan: &Review) -> Result<(PathBuf, String), String> {
    use sb_core::hostsetup::{Os, Python, find_python};
    use std::process::Stdio;
    let changed = "The installation changed. Review removal again.";
    let parts = plan.helpers.as_ref().ok_or(changed)?;
    if cfg!(test) || review()? != *plan {
        return Err(changed.into());
    }
    let failed = "Check running chats and waiting work before reviewing removal again.";
    let bundled = login_home().map(|h| h.join(".local/share/switchboard/python/bin/python3"));
    let path = if let Some(path) = bundled.filter(|p| p.is_file()) {
        path
    } else if let Python::Found { path, .. } = find_python(Os::this()) {
        path
    } else {
        return Err("Couldn’t find Python to check for active chats. The helpers stay here.".into());
    };
    let check = sb_core::quiet::command(&path)
        .args(["-I", "-B"])
        .arg(parts.kit.join("server/leftovers.py"))
        .args(["chats", "--os", if cfg!(target_os = "macos") { "mac" } else { "linux" }])
        .stdin(Stdio::null())
        .output()
        .map_err(|_| failed)?;
    if !check.status.success() || check.stdout.as_slice() != b"0\n" {
        return Err("Check running chats, terminals and waiting tasks before removing helpers.".into());
    }
    let mut cmd = sb_core::quiet::command(&path);
    cmd.args(["-I", "-B"]).arg(parts.kit.join("agent/sb.py")).arg("check-removal");
    if parts.agent.is_some() {
        cmd.arg("--settings");
    }
    let result = cmd.stdin(Stdio::null()).output().map_err(|_| failed)?;
    if !result.status.success() {
        return Err("Check local work and helper settings before reviewing removal again.".into());
    }
    Ok((path, String::from_utf8_lossy(&result.stdout).trim().to_string()))
}

pub fn remove_helpers(plan: &Review, (path, digest): (PathBuf, String)) -> Result<(), String> {
    if cfg!(test) {
        return Err("Unavailable".into());
    }
    let changed = "Work or settings changed, so review removal again.";
    let parts = plan.helpers.as_ref().ok_or(changed)?;
    if review()?.helpers != plan.helpers {
        return Err(changed.into());
    }
    let home = PathBuf::from(std::env::var_os("HOME").ok_or(changed)?);
    let failed = "Removal may be incomplete. Review the files again before retrying.";
    let idle = || {
        quiet(sb_core::quiet::command(&path).args(["-I", "-B"]).arg(parts.kit.join("agent/sb.py")).arg("check-removal"))
    };
    if let Some(id) = parts.node {
        let source = parts.kit.join(node_name());
        if matching(&home.join(".local/bin/switchboard-node"), &source) != Some(id)
            || !quiet(sb_core::quiet::command(&source).args(["uninstall", "--check-reviewed"]))
        {
            return Err("Couldn’t verify the link service, so review removal again.".into());
        }
    }
    if let Some(id) = parts.agent {
        let source = parts.kit.join("agent/sb.py");
        let installed = home.join(".claude/switchboard/sb.py");
        if matching(&installed, &source) != Some(id) {
            return Err(changed.into());
        }
        use std::process::Stdio;
        let status = sb_core::quiet::command(&path)
            .args(["-I", "-B"])
            .arg(&source)
            .arg("remove-reviewed")
            .arg(digest)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|_| failed)?;
        if status.code() == Some(2) {
            return Err(changed.into());
        }
        if !status.success() {
            return Err(failed.into());
        }
    }
    if let Some(id) = parts.node {
        let source = parts.kit.join(node_name());
        if !idle()
            || !remove_link(&home, &source, id, || {
                quiet(sb_core::quiet::command(&source).args(["uninstall", "--reviewed"]))
            })
        {
            return Err(failed.into());
        }
    }
    if let Some(id) = parts.agent {
        let source = parts.kit.join("agent/sb.py");
        let installed = home.join(".claude/switchboard/sb.py");
        let mut check = sb_core::quiet::command(&path);
        check.args(["-I", "-B"]).arg(&source).args(["check-removal", "--detached"]);
        if !quiet(&mut check) || matching(&installed, &source) != Some(id) {
            return Err(failed.into());
        }
        fs::remove_file(installed).map_err(|_| failed)?;
    }
    Ok(())
}

#[test]
fn only_matching_regular_helpers_are_offered() {
    let dir = crate::testdir::path("sb-reviewed-helper");
    fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let source = dir.join("source");
    let installed = dir.join("installed");
    fs::write(&source, "bundle").unwrap();
    fs::write(&installed, "edited").unwrap();
    assert_eq!(matching(&installed, &source), None);
    fs::write(&installed, "bundle").unwrap();
    assert_eq!(matching(&installed, &source), identity(&installed).ok());
    let link = dir.join("link");
    std::os::unix::fs::symlink(&installed, &link).unwrap();
    assert_eq!(matching(&link, &source), None);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn link_removal_checks_login_service_and_program_after_the_uninstaller() {
    let home = crate::testdir::path("link-removal");
    fs::create_dir_all(&home).unwrap();
    let home = home.canonicalize().unwrap();
    let kit = home.join("kit");
    let program = home.join(".local/bin/switchboard-node");
    let service = home.join(if cfg!(target_os = "macos") {
        "Library/LaunchAgents/com.switchboard.node.plist"
    } else {
        ".config/systemd/user/switchboard-node.service"
    });
    fs::create_dir_all(program.parent().unwrap()).unwrap();
    fs::create_dir_all(service.parent().unwrap()).unwrap();
    fs::write(&kit, "bundle").unwrap();
    fs::write(&program, "bundle").unwrap();
    fs::write(&service, "login").unwrap();
    let id = identity(&program).unwrap();
    assert!(!remove_link(&home, &kit, id, || true));
    assert!(!remove_link(&home, &kit, id, || fs::remove_file(&program).is_ok()));
    assert!(service.exists());
    fs::write(&program, "bundle").unwrap();
    assert!(remove_link(&home, &kit, identity(&program).unwrap(), || {
        fs::remove_file(&program).is_ok() && fs::remove_file(&service).is_ok()
    }));
    assert!(kit.exists());
    fs::remove_dir_all(home).unwrap();
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[test]
fn removal_inventory_before_and_after_login_and_cache_cleanup() {
    for mac in [true, false] {
        let root = crate::testdir::path(if mac { "remove-mac-items" } else { "remove-linux-items" });
        fs::create_dir_all(&root).unwrap();
        let home = root.canonicalize().unwrap();
        let owner = home.metadata().unwrap().uid();
        let app = home.join(if mac { "Switchboard.app" } else { "Switchboard" });
        let exe = if mac { app.join("Contents/MacOS/Switchboard") } else { app.clone() };
        let login = home.join(if mac {
            "Library/LaunchAgents/app.launcher.plist"
        } else {
            ".config/autostart/switchboard.desktop"
        });
        let server = home.join(".config/switchboard/server.json");
        let cache = home.join("sessions.json");
        let log = home.join(crate::logs::FILE);
        let existing = home.join("folders.json");
        let other = home.join("switchboard.png");
        for path in [&exe, &login, &server, &log, &existing, &other] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "fixture").unwrap();
        }
        assert!(!sb_core::desktop_file::can_mark(&existing, &existing));
        sb_core::cache::write_atomic(&cache, b"snapshot").unwrap();
        sb_core::cache::write_atomic(&cache, b"refresh").unwrap();
        sb_core::cache::write_atomic(&existing, b"fixture").unwrap();
        for (file, scope) in [(&login, app.as_path()), (&log, Path::new("log"))] {
            sb_core::desktop_file::mark(&fs::File::options().write(true).open(file).unwrap(), scope);
        }
        let layout = Layout {
            app: app.clone(),
            login_item: Some(login.clone()),
            shortcuts: vec![other.clone()],
            caches: vec![cache.clone(), log.clone(), existing.clone()],
            ..Default::default()
        };
        let mut files = selected(&layout, Path::exists);
        let extras = reviewed_files(&mut files, &app, owner, |_| true);
        let before = crate::removal_inventory::Inventory::local(&home);
        assert!(before.protect_home());
        let mut review = Review {
            files,
            extras,
            inventory: before,
            helpers: None,
            identity: identity(&app).unwrap(),
            executable: identity(&exe).unwrap(),
            version: version(&exe).unwrap(),
        };
        let trash = home.join(if mac { ".Trash" } else { "Trash/files" });
        if !sb_core::desktop_file::matches(&login, &app) {
            assert!(review.extras.iter().all(|(p, _)| p != &login));
            fs::remove_dir_all(home).unwrap();
            continue;
        }
        assert_eq!(review.extras.len(), 3);
        assert!(owned(&login, &home.join("second-copy"), owner).is_none());
        assert!(owned(&cache, &app, owner ^ 1).is_none());
        let mut redirected = selected(&layout, Path::exists);
        let allowed = reviewed_files(&mut redirected, &app, owner, |p| standard_location(p, &home));
        assert!(allowed.iter().all(|(p, _)| p != &cache && p != &log));
        assert!(redirected.keep.iter().any(|i| i.path == cache));
        fs::write(&login, "changed after review").unwrap();
        assert!(move_to_trash(&review, &trash, mac, owner).is_err());
        assert!(app.exists() && cache.exists());
        review.extras.retain(|(p, _)| p != &login);
        let mut files = selected(&layout, Path::exists);
        assert_eq!(reviewed_files(&mut files, &app, owner, |_| true), review.extras);
        sb_core::desktop_file::mark(&fs::File::options().write(true).open(&login).unwrap(), &app);
        review.extras = reviewed_files(&mut selected(&layout, Path::exists), &app, owner, |_| true);
        move_to_trash(&review, &trash, mac, owner).unwrap();
        assert!(!login.exists() && !cache.exists() && !log.exists() && !app.exists());
        assert_eq!(fs::read_dir(&trash).unwrap().count(), 4);
        for path in [&server, &existing, &other] {
            assert_eq!(fs::read_to_string(path).unwrap(), "fixture");
        }
        assert_eq!(crate::removal_inventory::Inventory::local(&home), review.inventory);
        fs::remove_dir_all(home).unwrap();
    }
}
