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
    Ok(Review {
        inventory,
        helpers: helpers(&home),
        files: plan,
        identity: identity(&l.app).map_err(|_| changed)?,
        executable,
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
    let review = Review {
        inventory: Default::default(),
        helpers: None,
        files: selected(&layout, Path::exists),
        identity: id,
        executable: id,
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
        helpers: None,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Helpers {
    kit: PathBuf,
    agent: Option<(u64, u64)>,
    node: Option<(u64, u64)>,
}

fn matching(path: &Path, original: &Path) -> Option<(u64, u64)> {
    use std::io::Read;
    let regular = |p: &Path| p.symlink_metadata().is_ok_and(|m| m.is_file());
    if !regular(path) || !regular(original) {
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
    let Python::Found { path, .. } = find_python(Os::this()) else {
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
