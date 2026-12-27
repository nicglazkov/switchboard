//! Only the running installation and known Switchboard files. Never recurse into a user directory.
#[allow(dead_code)]
#[path = "../../sb-install/src/uninstall.rs"]
pub mod uninstall;
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use uninstall::{Layout, Plan, What};

#[derive(Default)]
pub struct Removal {
    pub plan: Option<Plan>,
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

fn selected(layout: &Layout, exists: impl Fn(&Path) -> bool) -> Plan {
    let mut plan = uninstall::plan(layout, true, exists);
    (plan.remove, plan.keep) = plan.remove.into_iter().partition(|i| i.what == What::App);
    plan
}

pub fn review() -> Result<Plan, String> {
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
    let mut unknown = false;
    for p in l.login_item.iter().chain(&l.shortcuts).chain(&l.data).chain(&l.caches).chain(&l.node) {
        if p.try_exists().is_err() {
            unknown = true;
        }
    }
    if unknown {
        return Err("I couldn’t check all the files. Nothing changed.".into());
    }
    if unknown {
        return Err("I couldn’t check all the files. Nothing changed.".into());
    }
    if fs::symlink_metadata(&l.app).map_or(true, |m| m.is_symlink()) {
        return Err("Open the installed copy of Switchboard to remove it.".into());
    }
    Ok(selected(&l, Path::exists))
}

pub fn run(plan: Plan) -> Result<(), String> {
    if cfg!(test) {
        return Err("Removal needs a test launcher.".into());
    }
    if review()? != plan {
        return Err("The list changed. Review it again.".into());
    }
    let [item] = plan.remove.as_slice() else { return Err("Review the list again.".into()) };
    // Reserve a new directory so rename cannot replace an existing item in the Trash.
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("No home folder.")?);
    let trash = home.join(if cfg!(target_os = "macos") { ".Trash" } else { ".local/share/Trash/files" });
    let dest = trash.join(format!("Switchboard-{}", sb_core::talk::new_id()));
    let name = item.path.file_name().ok_or("Could not locate the app.")?;
    fs::create_dir(&dest).map_err(|_| "Could not open the Trash. Move the app there manually.")?;
    fs::rename(&item.path, dest.join(name))
        .map_err(|_| "Could not move the app to the Trash. Move it there manually.".to_string())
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
