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
    pub inventory: crate::removal_inventory::Inventory,
    identity: (u64, u64),
    executable: (u64, u64),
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
        l.login_item = Some(home.join(".config/autostart/switchboard.desktop"));
        l.shortcuts.push(home.join(".local/share/applications/switchboard.desktop"));
    }
    if let Some(dir) = sb_core::cache::default_dir() {
        l.caches = ["sessions.json", "folders.json"].map(|s| dir.join(s)).to_vec();
    }
    if let Some(dir) = sb_core::cache::settings_dir() {
        l.data = ["settings.json", "settings.json.bak"].map(|s| dir.join(s)).to_vec();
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

pub fn review() -> Result<Review, String> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.parent().is_some())
        .ok_or("I can’t find your home folder.")?;
    let exe = std::env::current_exe().map_err(|_| "I can’t locate this app.")?;
    let l = layout(&exe, &home).map_err(|e| {
        if e.kind() == io::ErrorKind::PermissionDenied {
            "Use your package manager to remove Switchboard. Your chats and settings stay."
        } else {
            "Open the installed copy of Switchboard to remove it."
        }
    })?;
    if fs::symlink_metadata(&l.app).map_or(true, |m| !verify_app_target(&m, cfg!(target_os = "macos"))) {
        return Err("Open the installed copy of Switchboard to remove it.".into());
    }
    let plan = selected(&l, |p| !matches!(p.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound));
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
    inventory.desktop();
    Ok(Review { inventory, files: plan, identity: identity(&l.app).map_err(|_| changed)?, executable })
}

fn same_removal(before: &Review, current: &Review) -> bool {
    before.identity == current.identity
        && before.executable == current.executable
        && before.files.remove == current.files.remove
}

pub fn run(plan: Review) -> Result<(), String> {
    if cfg!(test) {
        return Err("Removal needs a test launcher.".into());
    }
    if !same_removal(&plan, &review()?) {
        return Err("The list changed. Review it again.".into());
    }
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("No home folder.")?);
    let trash = if cfg!(target_os = "macos") {
        home.join(".Trash")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".local/share"))
            .join("Trash/files")
    };
    let owner = home.metadata().map_err(|_| "Could not check your home folder.")?.uid();
    move_to_trash(&plan, &trash, cfg!(target_os = "macos"), owner)
}

fn same_volume(device: u64, trash_device: u64) -> Result<(), String> {
    if device != trash_device {
        return Err("The Trash is on another drive. Nothing moved. Quit and move the app to the Trash yourself.".into());
    }
    Ok(())
}

fn trash_dir(dir: &Path, owner: u32) -> Result<fs::Metadata, String> {
    let failed = "Could not verify your Trash. Nothing moved.";
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|_| failed)?;
    let m = dir.symlink_metadata().map_err(|_| failed)?;
    if !m.is_dir() || m.uid() != owner || m.mode() & 0o022 != 0 {
        return Err(failed.into());
    }
    Ok(m)
}

fn move_to_trash(plan: &Review, trash: &Path, mac: bool, owner: u32) -> Result<(), String> {
    let app = match plan.files.remove.as_slice() {
        [item] if item.what == What::App => &item.path,
        _ => return Err("Review the list again.".into()),
    };
    let failed = "Could not move the app to the Trash. Nothing moved.";
    if !mac {
        trash_dir(trash.parent().ok_or(failed)?, owner)?;
    }
    let m = trash_dir(trash, owner)?;
    same_volume(plan.identity.0, m.dev())?;
    let name = format!("Switchboard-{}{}", sb_core::talk::new_id(), if mac { ".app" } else { "" });
    let target = trash.join(&name);
    if !matches!(target.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound)
        || identity(app).ok() != Some(plan.identity)
    {
        return Err("The list changed. Review it again.".into());
    }
    // Freedesktop file managers need the original path and deletion date to restore the app.
    let mut info = None;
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
            let _ = fs::remove_file(path);
            return Err(failed.into());
        }
        info = Some(path);
    }
    let executable = if mac { app.join("Contents/MacOS/Switchboard") } else { app.clone() };
    if identity(app).ok() != Some(plan.identity)
        || identity(&executable).ok() != Some(plan.executable)
        || fs::rename(app, target).is_err()
    {
        if let Some(path) = info {
            let _ = fs::remove_file(path);
        }
        return Err(failed.into());
    }
    Ok(())
}

#[test]
fn only_the_reviewed_app_moves_even_with_matching_markers() {
    let dir = crate::testdir::path("sb-remove-owned");
    let trash = dir.join("Trash/files");
    fs::create_dir_all(&dir).unwrap();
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
    let review =
        Review { inventory: Default::default(), files: selected(&layout, Path::exists), identity: id, executable: id };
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
    let saved = dir.join("saved");
    fs::rename(&app, &saved).unwrap();
    fs::write(&app, "replacement").unwrap();
    assert!(move_to_trash(&review, &trash, false, owner).is_err());
    assert_eq!(fs::read_to_string(&app).unwrap(), "replacement");
    fs::rename(saved, &app).unwrap();
    move_to_trash(&review, &trash, false, owner).unwrap();
    assert!(!app.exists() && login.exists() && cache.exists() && helper.exists());
    let info = fs::read_dir(trash.with_file_name("info")).unwrap().next().unwrap().unwrap().path();
    assert!(fs::read_to_string(info).unwrap().contains("app%20copy"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn mac_trash_keeps_the_bundle_intact_and_leaves_neighboring_files() {
    let home = crate::testdir::path("mac-trash-review");
    let app = home.join("Applications/Switchboard.app");
    let exe = app.join("Contents/MacOS/Switchboard");
    let trash = home.join(".Trash");
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::write(&exe, "fixture").unwrap();
    let login = home.join("launcher.plist");
    fs::write(&login, "existing").unwrap();
    let layout = Layout { app: app.clone(), login_item: Some(login.clone()), ..Default::default() };
    let plan = Review {
        inventory: Default::default(),
        files: selected(&layout, Path::exists),
        identity: identity(&app).unwrap(),
        executable: identity(&exe).unwrap(),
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
