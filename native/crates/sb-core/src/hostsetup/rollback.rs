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
    if std::env::var_os("SWITCHBOARD_BASE").is_some() {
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
    paths(os).iter().all(|p| missing(&home.join(p)) && missing(&home.join(format!("{p}.setup-backup"))))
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
                    r#"command -v systemctl >/dev/null || exit 0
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
    let mut hash = Sha256::new();
    io::copy(&mut fs::File::open(path).ok()?, &mut hash).ok()?;
    Some(format!("{:x}", hash.finalize()))
}

fn stamp(path: &Path, name: &str) -> Option<String> {
    let info = path.symlink_metadata().ok()?;
    let file = match name {
        "app" if info.is_dir() => path.join("server/server.py"),
        "downloads" if info.is_dir() => path.join("node/sb.py"),
        "app" | "downloads" => return None,
        _ if info.is_file() => path.to_owned(),
        _ => return None,
    };
    let meta = file.symlink_metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let time = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(format!("v2-{}-{}", time.as_nanos(), digest(&file)?))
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
            rows.push((relative.to_owned(), stamp(&path, name)?));
        }
        Some(Self(rows))
    }

    pub fn checked_services(&self) -> bool {
        !self.0.is_empty() && self.0.iter().all(|(_, stamp)| stamp.starts_with("v2-"))
    }

    pub fn preview(&self) -> String {
        let names = self.0.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>().join("\n");
        format!(
            "Stop this server and its login services. Connected devices lose access. Keep Python, settings, the helper, history and remaining keys. Add .setup-backup to each name below and keep the contents.\n{names}"
        )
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
            let Ok(mut child) =
                cmd.arg("stop-setup").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
            else {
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
        let _lock = if os != Os::Windows {
            let path = home.join(".local/share/switchboard/install.lock");
            let Ok(lock) = fs::OpenOptions::new().write(true).open(path) else { return false };
            if lock.try_lock().is_err() {
                return false;
            }
            Some(lock)
        } else {
            None
        };
        let mut moves = vec![];
        let list = paths(os);
        let mut next = self.0.iter().peekable();
        for &name in &list {
            let path = home.join(name);
            let Some((_, expected)) = next.next_if(|(p, _)| p == name) else {
                if !missing(&path) || name.ends_with("/app") || list.last() == Some(&name) {
                    return false;
                }
                continue;
            };
            let backup = home.join(format!("{name}.setup-backup"));
            let source = if missing(&path) { &backup } else { &path };
            if stamp(source, name.rsplit('/').next().unwrap()).as_ref() != Some(expected) {
                return false;
            }
            if source == &path {
                if !missing(&backup) {
                    return false;
                }
                moves.push((path, backup, name, expected));
            } else if !moves.is_empty() {
                // An interrupted undo can only have moved a prefix of the receipt.
                return false;
            }
        }
        if next.next().is_some() {
            return false;
        }
        if moves.len() == self.0.len() && !stop(&home.join(list.last().unwrap())) {
            return false;
        }
        moves.into_iter().all(|(p, b, name, expected)| {
            missing(&b)
                && stamp(&p, name.rsplit('/').next().unwrap()).as_ref() == Some(expected)
                && fs::rename(p, b).is_ok()
        })
    }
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
    assert!(r.checked_services());
    let mut old = r.clone();
    old.0[0].1 = old.0[0].1.trim_start_matches("v2-").to_string();
    assert!(!old.checked_services());
    lock.try_lock().unwrap();
    assert!(!r.apply(Os::Linux, &home, |_| panic!()));
    drop(lock);
    assert!(!r.apply(Os::Linux, &home, |_| false));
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
    assert!(!r.apply(Os::Linux, &home, |_| panic!()));
    fs::remove_file(ctl.with_extension("setup-backup")).unwrap();
    let aside = ctl.with_extension("setup-backup");
    fs::rename(&ctl, &aside).unwrap();
    assert!(!r.apply(Os::Linux, &home, |_| panic!()));
    assert!(app.exists());
    fs::rename(aside, &ctl).unwrap();
    fs::rename(&app, app.with_extension("setup-backup")).unwrap();
    for _ in 0..2 {
        assert!(r.apply(Os::Linux, &home, |_| panic!()));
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
    let run = home.join(".local/share/switchboard/run");
    fs::create_dir_all(&run).unwrap();
    fs::write(run.join("server.pid"), "1").unwrap();
    assert!(!clean_start(Os::Linux, &home, || true));
    fs::remove_dir_all(home).unwrap();
}
