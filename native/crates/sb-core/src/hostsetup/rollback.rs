//! Fresh desktop installs only. Keep each component beside its original location.
use super::{Kit, Os, Path, PathBuf};
use sha2::{Digest, Sha256};
use std::{fs, io, process::Stdio};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Receipt(Vec<(String, String)>);

fn paths(os: Os) -> Vec<&'static str> {
    if os == Os::Windows {
        return vec![
            "Switchboard/SwitchboardServer.vbs",
            "Switchboard/SwitchboardHub.vbs",
            "Switchboard/SwitchboardDownloads.vbs",
            "Switchboard/switchboard-hub.exe",
            "Switchboard/downloads",
            "Switchboard/app",
            "Switchboard/switchboard.ps1",
        ];
    }
    let mut list = match os {
        Os::Mac => vec![
            "Library/LaunchAgents/com.switchboard.server.plist",
            "Library/LaunchAgents/com.switchboard.hub.plist",
            "Library/LaunchAgents/com.switchboard.downloads.plist",
        ],
        _ => vec![
            ".config/systemd/user/switchboard.service",
            ".config/systemd/user/switchboard-hub.service",
            ".config/systemd/user/switchboard-downloads.service",
        ],
    };
    list.extend([
        ".local/bin/switchboard-hub",
        ".local/share/switchboard/downloads",
        ".local/share/switchboard/app",
        ".local/bin/switchboard",
    ]);
    list
}

fn root(os: Os) -> Option<PathBuf> {
    if ["SWITCHBOARD_BASE", "SWITCHBOARD_CONFIG_DIR", "SWITCHBOARD_STATE_DIR"]
        .iter()
        .any(|k| std::env::var_os(k).is_some())
    {
        return None;
    }
    std::env::var_os(if os == Os::Windows { "LOCALAPPDATA" } else { "HOME" })
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn missing(path: &Path) -> bool {
    path.symlink_metadata().is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

fn clean_start(os: Os, home: &Path, services_absent: impl FnOnce() -> bool) -> bool {
    let retained = if os == Os::Windows { "Switchboard/python.txt" } else { ".local/share/switchboard/env" };
    missing(&home.join(retained))
        && (os != Os::Windows
            || ["old", "env.txt", "by-hand.txt"].iter().all(|p| missing(&home.join("Switchboard").join(p))))
        && (os == Os::Windows || missing(&home.join(".local/share/switchboard/app.old")))
        && missing(&home.join(".config/switchboard/server.json"))
        && missing(&home.join(".config/switchboard/fleet.json"))
        && paths(os).iter().all(|p| missing(&home.join(p)) && missing(&home.join(format!("{p}.setup-backup"))))
        && (os == Os::Windows
            || ["server", "hub", "downloads"]
                .iter()
                .all(|p| missing(&home.join(format!(".local/share/switchboard/run/{p}.pid")))))
        && (os != Os::Linux
            || paths(os).iter().take(3).all(|name| {
                let unit = Path::new(name);
                missing(&home.join(unit.parent().unwrap()).join("default.target.wants").join(unit.file_name().unwrap()))
            }))
        && services_absent()
}

pub fn fresh(os: Os) -> bool {
    let Some(home) = root(os) else { return false };
    if os == Os::Windows {
        let Some(profile) = std::env::var_os("USERPROFILE").map(PathBuf::from).filter(|p| p.is_absolute()) else {
            return false;
        };
        if ["server.json", "fleet.json"].iter().any(|file| !missing(&profile.join(".config/switchboard").join(file))) {
            return false;
        }
    }
    clean_start(os, &home, || {
        let mut cmd = match os {
            Os::Windows => {
                let mut c = crate::quiet::command("powershell.exe");
                c.args(["-NoProfile", "-NonInteractive", "-Command",
                    r#"$ErrorActionPreference = 'Stop'
                    $scheduler = New-Object -ComObject 'Schedule.Service'
                    $scheduler.Connect()
                    $tasks = $scheduler.GetFolder('\').GetTasks(1)
                    if ($null -eq $tasks -or ($tasks | Where-Object { $_.Name -in 'SwitchboardServer','SwitchboardHub','SwitchboardDownloads' })) { exit 1 }"#]);
                c
            }
            Os::Mac => {
                let mut c = crate::quiet::command("bash");
                c.args([
                    "-c",
                    r#"for name in server hub downloads; do
                    launchctl print "gui/$(id -u)/com.switchboard.$name"
                    [ "$?" = 113 ] || exit 1
                done"#,
                ]);
                c
            }
            Os::Linux => {
                let mut c = crate::quiet::command("bash");
                c.args([
                    "-c",
                    r#"command -v systemctl >/dev/null || exit 1
                for unit in switchboard switchboard-hub switchboard-downloads; do
                    [ "$(systemctl --user show -p LoadState --value "$unit.service")" = not-found ] || exit 1
                done"#,
                ]);
                c
            }
        };
        let Ok(mut child) = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else {
            return false;
        };
        for _ in 0..50 {
            if let Ok(Some(status)) = child.try_wait() {
                return status.success();
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let _ = child.kill();
        let _ = child.wait();
        false
    })
}

fn digest(path: &Path) -> Option<String> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut hash = Sha256::new();
    io::copy(&mut fs::File::open(path).ok()?, &mut hash).ok()?;
    Some(format!("{:x}", hash.finalize()))
}

fn fingerprint(path: &Path, hash: &mut Sha256) -> Option<()> {
    let meta = path.symlink_metadata().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        hash.update(meta.dev().to_le_bytes());
        hash.update(meta.ino().to_le_bytes());
        hash.update(meta.mode().to_le_bytes());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return None;
        }
        // Not the creation time: a file renamed back within 15 seconds takes over an older one (name tunneling).
    }
    if meta.is_file() {
        hash.update(b"file");
        hash.update(meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos().to_le_bytes());
        hash.update(digest(path)?);
    } else if meta.is_dir() {
        hash.update(b"dir");
        let mut names =
            fs::read_dir(path).ok()?.map(|e| e.map(|e| e.file_name())).collect::<io::Result<Vec<_>>>().ok()?;
        names.sort();
        hash.update(names.len().to_le_bytes());
        for name in names {
            hash.update(name.len().to_le_bytes());
            hash.update(name.as_encoded_bytes());
            fingerprint(&path.join(name), hash)?;
        }
    } else {
        return None;
    }
    Some(())
}

fn stamp(path: &Path, name: &str) -> Option<String> {
    let dir = matches!(name, "app" | "downloads");
    if path.symlink_metadata().ok()?.is_dir() != dir {
        return None;
    }
    let mut hash = Sha256::new();
    hash.update(path.parent()?.canonicalize().ok()?.as_os_str().as_encoded_bytes());
    fingerprint(path, &mut hash)?;
    Some(format!("v4-{:x}", hash.finalize()))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn move_aside(from: &Path, to: &Path) -> bool {
    use std::ffi::{CString, c_char};
    use std::os::unix::ffi::OsStrExt;
    let Ok(a) = CString::new(from.as_os_str().as_bytes()) else { return false };
    let Ok(b) = CString::new(to.as_os_str().as_bytes()) else { return false };
    #[cfg(target_os = "linux")]
    {
        unsafe extern "C" {
            fn renameat2(fd: i32, a: *const c_char, dst: i32, b: *const c_char, flags: u32) -> i32;
        }
        const AT_FDCWD: i32 = -100;
        const RENAME_NOREPLACE: u32 = 1;
        // SAFETY: both NUL-terminated paths live through the call.
        unsafe { renameat2(AT_FDCWD, a.as_ptr(), AT_FDCWD, b.as_ptr(), RENAME_NOREPLACE) == 0 }
    }
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn renamex_np(a: *const c_char, b: *const c_char, flags: u32) -> i32;
        }
        const RENAME_EXCL: u32 = 4;
        // SAFETY: both NUL-terminated paths live through the call.
        unsafe { renamex_np(a.as_ptr(), b.as_ptr(), RENAME_EXCL) == 0 }
    }
}

#[cfg(windows)]
fn move_aside(from: &Path, to: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileW(from: *const u16, to: *const u16) -> i32;
    }
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let (a, b) = (wide(from), wide(to));
    // SAFETY: both paths are local filesystem names terminated by a wide NUL.
    unsafe { MoveFileW(a.as_ptr(), b.as_ptr()) != 0 }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn move_aside(_: &Path, _: &Path) -> bool {
    false
}

/// Keep the file in place. Closing the handle releases the lock even on process exit.
pub fn installation_lock(path: &Path) -> Result<fs::File, String> {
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

fn undo_lock(os: Os, home: &Path) -> Option<fs::File> {
    if os == Os::Windows {
        return installation_lock(&home.join("Temp/switchboard-server-install.lock")).ok();
    }
    let path = home.join(".local/share/switchboard/install.lock");
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let lock = installation_lock(&path).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let opened = lock.metadata().ok()?;
        let current = path.symlink_metadata().ok()?;
        if (opened.dev(), opened.ino()) != (current.dev(), current.ino()) {
            return None;
        }
    }
    Some(lock)
}

impl Receipt {
    pub fn capture(os: Os, kit: &Kit) -> Option<Self> {
        let home = root(os)?;
        let ctl = if os == Os::Windows { "switchboard.ps1" } else { "switchboard" };
        let mut rows = vec![];
        for relative in paths(os) {
            let path = home.join(relative);
            let name = path.file_name()?.to_str()?;
            if name == ctl {
                if digest(&path)? != digest(&kit.root.join("scripts/install").join(ctl))? {
                    return None;
                }
            } else if name == "app" {
                if digest(&path.join("server/server.py"))? != digest(&kit.root.join("server/server.py"))? {
                    return None;
                }
            } else if missing(&path) {
                continue;
            }
            let mut fingerprint = stamp(&path, name)?;
            if let Some(task) = name.strip_suffix(".vbs") {
                let definition = std::env::var(format!("SB_SETUP_{task}")).ok()?;
                fingerprint.push(':');
                fingerprint.push_str(&definition);
            }
            rows.push((relative.to_owned(), fingerprint));
        }
        Some(Self(rows))
    }

    pub fn checked_services(&self) -> bool {
        !self.0.is_empty() && self.0.iter().all(|(_, stamp)| stamp.starts_with("v4-"))
    }

    pub fn preview(&self) -> String {
        let names = self.0.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>().join("\n");
        format!(
            "Other devices will disconnect. Switchboard stops the server and any services set up to start it at sign-in. Python, settings, the helper, chat history and remaining keys stay on this computer. Switchboard renames each item below by adding .setup-backup. The contents stay the same.\n{names}"
        )
    }

    /// Recheck the saved files after a failed stop or partial move.
    pub fn remaining(&self, os: Os) -> String {
        self.remaining_at(os, root(os).as_deref())
    }

    fn remaining_at(&self, os: Os, home: Option<&Path>) -> String {
        let left = match home.and_then(|home| self.pending(os, home)) {
            Some(items) if !items.is_empty() => {
                let names = items.into_iter().map(|(name, _)| name).collect::<Vec<_>>().join("\n");
                format!("Still to back up:\n{names}")
            }
            _ => "Couldn’t verify the backup. Check the listed files and their .setup-backup copies.".into(),
        };
        format!("{left}\nChoose Stop and back up server again to retry.")
    }

    pub fn undo(&self, os: Os) -> bool {
        let Some(home) = root(os) else { return false };
        self.apply(os, &home, |controller| {
            let Some(kit) = Kit::find() else { return false };
            let script = kit.root.join("scripts/install").join(controller.file_name().unwrap());
            let Some(hash) = digest(&script) else { return false };
            if digest(controller) != Some(hash) {
                return false;
            }
            let mut cmd = if os == Os::Windows {
                let mut cmd = crate::quiet::command("powershell.exe");
                cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]).arg(&script);
                cmd
            } else {
                let mut cmd = crate::quiet::command("bash");
                cmd.arg(&script);
                cmd
            };
            cmd.arg("stop-setup");
            if os == Os::Windows {
                for (path, stamp) in &self.0 {
                    if let Some(task) = path.strip_prefix("Switchboard/").and_then(|p| p.strip_suffix(".vbs")) {
                        let Some((_, definition)) = stamp.split_once(':') else { return false };
                        cmd.env(format!("SB_SETUP_{task}"), definition);
                    }
                }
            } else if self.0.first().is_some_and(|(path, _)| path == paths(os)[0]) {
                cmd.arg(if os == Os::Mac { "launchd" } else { "systemd" });
            }
            let Ok(mut child) = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else {
                return false;
            };
            for _ in 0..450 {
                if let Ok(Some(status)) = child.try_wait() {
                    return status.success();
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            let _ = child.kill();
            let _ = child.wait();
            false
        })
    }

    fn apply(&self, os: Os, home: &Path, stop: impl FnOnce(&Path) -> bool) -> bool {
        if !self.checked_services() {
            return false;
        }
        let Some(_lock) = undo_lock(os, home) else { return false };
        let Some(moves) = self.pending(os, home) else { return false };
        if moves.is_empty() {
            return true;
        }
        if !stop(&home.join(paths(os).last().unwrap())) || self.pending(os, home).as_ref() != Some(&moves) {
            return false;
        }
        moves.into_iter().all(|(name, expected)| {
            let path = home.join(name);
            let backup = home.join(format!("{name}.setup-backup"));
            missing(&backup)
                && stamp(&path, name.rsplit('/').next().unwrap()).as_deref() == Some(expected)
                && move_aside(&path, &backup)
        })
    }

    fn pending(&self, os: Os, home: &Path) -> Option<Vec<(&'static str, &str)>> {
        let mut moves = vec![];
        let list = paths(os);
        let mut next = self.0.iter().peekable();
        for &name in &list {
            let path = home.join(name);
            let Some((_, expected)) = next.next_if(|(p, _)| p == name) else {
                if !missing(&path)
                    || !missing(&home.join(format!("{name}.setup-backup")))
                    || name.ends_with("/app")
                    || list.last() == Some(&name)
                {
                    return None;
                }
                continue;
            };
            let backup = home.join(format!("{name}.setup-backup"));
            let source = if missing(&path) { &backup } else { &path };
            let expected = if name.ends_with(".vbs") { expected.split_once(':')?.0 } else { expected.as_str() };
            if stamp(source, name.rsplit('/').next().unwrap()).as_deref() != Some(expected) {
                return None;
            }
            if source == &path {
                if !missing(&backup) {
                    return None;
                }
                moves.push((name, expected));
            } else if !moves.is_empty() {
                // An interrupted undo can only have moved a prefix of the receipt.
                return None;
            }
        }
        if next.next().is_some() {
            return None;
        }
        Some(moves)
    }
}

#[test]
fn windows_undo_resumes_after_moving_the_app_without_touching_settings() {
    let home = crate::testdir::path("windows-setup-undo");
    let base = home.join("Switchboard");
    let app = base.join("app");
    let ctl = base.join("switchboard.ps1");
    fs::create_dir_all(home.join("Temp")).unwrap();
    fs::create_dir_all(&app).unwrap();
    fs::write(app.join("extra"), "personal").unwrap();
    fs::write(base.join("settings.json"), "before").unwrap();
    fs::write(&ctl, "stand-in").unwrap();
    let receipt = Receipt(vec![
        ("Switchboard/app".into(), stamp(&app, "app").unwrap()),
        ("Switchboard/switchboard.ps1".into(), stamp(&ctl, "switchboard.ps1").unwrap()),
    ]);
    fs::rename(&app, base.join("app.setup-backup")).unwrap();
    let left = receipt.remaining_at(Os::Windows, Some(&home));
    assert!(left.contains("Switchboard/switchboard.ps1"));
    assert!(!left.contains("Switchboard/app"));
    assert!(left.contains("Stop and back up server"));
    assert!(receipt.apply(Os::Windows, &home, |path| path == ctl.as_path()));
    assert!(receipt.apply(Os::Windows, &home, |_| panic!("already stopped")));
    assert!(!ctl.exists());
    assert_eq!(fs::read(base.join("switchboard.ps1.setup-backup")).unwrap(), b"stand-in");
    assert_eq!(fs::read(base.join("app.setup-backup/extra")).unwrap(), b"personal");
    assert_eq!(fs::read(base.join("settings.json")).unwrap(), b"before");
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn undo_install_preserves_contents_and_resumes_after_a_move() {
    let home = crate::testdir::path("setup-undo");
    let app = home.join(".local/share/switchboard/app");
    let ctl = home.join(".local/bin/switchboard");
    fs::create_dir_all(app.join("server")).unwrap();
    fs::create_dir_all(ctl.parent().unwrap()).unwrap();
    let lock = fs::File::create(app.parent().unwrap().join("install.lock")).unwrap();
    fs::write(app.join("server/server.py"), "installed").unwrap();
    fs::write(app.join("personal"), "keep").unwrap();
    fs::write(&ctl, "control").unwrap();
    assert!(stamp(&ctl, "downloads").is_none());
    let r = Receipt(vec![
        (".local/share/switchboard/app".into(), stamp(&app, "app").unwrap()),
        (".local/bin/switchboard".into(), stamp(&ctl, "switchboard").unwrap()),
    ]);
    assert!(r.preview().contains(".local/share/switchboard/app\n.local/bin/switchboard"));
    assert!(r.preview().contains("Other devices will disconnect"));
    assert!(r.preview().contains("renames each item below by adding .setup-backup"));
    assert!(r.checked_services());
    let mut old = r.clone();
    old.0[0].1 = old.0[0].1.replace("v4-", "v3-");
    assert!(!old.checked_services());
    fs::write(app.join("extra"), "added after setup").unwrap();
    assert!(!r.apply(Os::Linux, &home, |_| panic!()));
    assert!(r.remaining_at(Os::Linux, Some(&home)).contains("Couldn’t verify"));
    fs::remove_file(app.join("extra")).unwrap();
    assert!(!old.apply(Os::Linux, &home, |_| panic!()));
    lock.try_lock().unwrap();
    assert!(!r.apply(Os::Linux, &home, |_| panic!()));
    drop(lock);
    assert!(!r.apply(Os::Linux, &home, |_| {
        let other = fs::OpenOptions::new().write(true).open(app.parent().unwrap().join("install.lock")).unwrap();
        assert!(other.try_lock().is_err());
        false
    }));
    let unexpected = home.join(".local/bin/switchboard-hub.setup-backup");
    fs::write(&unexpected, "other").unwrap();
    assert!(!r.apply(Os::Linux, &home, |_| panic!()));
    fs::remove_file(unexpected).unwrap();
    let aside = ctl.with_extension("setup-backup");
    assert!(!r.apply(Os::Linux, &home, |_| {
        fs::write(&aside, "changed during stop").unwrap();
        true
    }));
    assert!(app.exists());
    fs::remove_file(aside).unwrap();
    let old = app.join("server/server.py");
    let saved = app.join("saved");
    assert!(!r.apply(Os::Linux, &home, |_| {
        fs::rename(&old, &saved).unwrap();
        fs::write(&old, "replacement").unwrap();
        true
    }));
    assert_eq!(fs::read(&old).unwrap(), b"replacement");
    fs::remove_file(&old).unwrap();
    fs::rename(saved, old).unwrap();
    fs::write(ctl.with_extension("setup-backup"), "existing").unwrap();
    assert!(!move_aside(&ctl, &ctl.with_extension("setup-backup")));
    assert_eq!(fs::read(ctl.with_extension("setup-backup")).unwrap(), b"existing");
    assert!(!r.apply(Os::Linux, &home, |_| panic!()));
    fs::remove_file(ctl.with_extension("setup-backup")).unwrap();
    let aside = ctl.with_extension("setup-backup");
    fs::rename(&ctl, &aside).unwrap();
    assert!(!r.apply(Os::Linux, &home, |_| panic!()));
    assert!(app.exists());
    fs::rename(aside, &ctl).unwrap();
    fs::rename(&app, app.with_extension("setup-backup")).unwrap();
    assert!(!r.apply(Os::Linux, &home, |_| false));
    assert!(ctl.exists());
    for _ in 0..2 {
        assert!(r.apply(Os::Linux, &home, |_| true));
    }
    assert_eq!(fs::read(app.with_extension("setup-backup").join("personal")).unwrap(), b"keep");
    fs::write(&ctl, "replacement").unwrap();
    assert!(!r.apply(Os::Linux, &home, |_| panic!()));
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn existing_service_or_pid_prevents_an_install_receipt() {
    let home = crate::testdir::path("setup-baseline");
    for os in [Os::Linux, Os::Windows, Os::Mac] {
        assert!(!clean_start(os, &home, || false));
        assert!(clean_start(os, &home, || true));
    }
    for (os, name) in [(Os::Windows, "Switchboard/env.txt"), (Os::Linux, ".local/share/switchboard/app.old")] {
        let retained = home.join(name);
        fs::create_dir_all(retained.parent().unwrap()).unwrap();
        fs::write(&retained, "previous install").unwrap();
        assert!(!clean_start(os, &home, || true));
        fs::remove_file(retained).unwrap();
    }
    let cfg = home.join(".config/switchboard");
    fs::create_dir_all(&cfg).unwrap();
    fs::write(cfg.join("server.json"), "{}").unwrap();
    assert!(!clean_start(Os::Linux, &home, || true));
    fs::remove_file(cfg.join("server.json")).unwrap();
    let run = home.join(".local/share/switchboard/run");
    fs::create_dir_all(&run).unwrap();
    fs::write(run.join("server.pid"), "1").unwrap();
    assert!(!clean_start(Os::Linux, &home, || true));
    fs::remove_dir_all(home).unwrap();
}
