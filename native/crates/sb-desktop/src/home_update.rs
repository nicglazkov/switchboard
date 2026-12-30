//! Use the same kit as first-run setup, including its Windows extraction checks.
use sb_core::api::ApiServer;
use sb_core::hostsetup::{self, Kit, Os};
use sb_core::update::Ver;
use std::fs;
use std::path::Path;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn newer(current: &str, bundled: &str) -> bool {
    matches!((Ver::parse(current), Ver::parse(bundled)), (Some(a), Some(b)) if b > a)
}

fn retry_parts(i: &ApiServer) -> bool {
    i.version == VERSION
        && i.update.as_ref().is_some_and(|u| u.step == "bundled" && u.version == VERSION && u.ok == Some(false))
}

// Only reclaim a stale marker after a fresh server response has said
// no update is running. Keep an OS lock for the life of this app's work.
fn take_lock(lock: &Path) -> std::io::Result<fs::File> {
    let file = match fs::File::create_new(lock) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let f = fs::OpenOptions::new().write(true).open(lock)?;
            f.try_lock()?;
            if f.metadata()?.modified()?.elapsed().map_or(true, |age| age.as_secs() < 60) {
                return Err(e);
            }
            f.set_modified(std::time::SystemTime::now())?;
            return Ok(f);
        }
        Err(e) => return Err(e),
    };
    file.try_lock()?;
    Ok(file)
}

// Older servers use only the marker age once progress is 15 minutes old.
// Keep it younger than serverctl.LOCK_FRESH even during a long installer.
fn keep_fresh(file: fs::File, interval: std::time::Duration) -> std::io::Result<std::sync::mpsc::Sender<()>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("home-update-lock".into()).spawn(move || {
        while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(interval) {
            if let Err(e) = file.set_modified(std::time::SystemTime::now()) {
                eprintln!("Could not refresh the home update lock. Retrying in 15 seconds. {e}");
            }
        }
    })?;
    Ok(tx)
}

pub fn checking(i: &ApiServer) -> bool {
    i.mode == "windows"
        && !i.can_manage
        && match i.why_not.as_deref() {
            Some("Checking the sign-in tasks...") => true,
            Some("Could not verify the Windows sign-in tasks. Check Task Scheduler.") => newer(&i.version, "0.9.58"),
            _ => false,
        }
}

pub fn offered(i: &ApiServer) -> bool {
    matches!(Os::this(), Os::Windows | Os::Mac)
        && (i.can_manage || checking(i))
        && (newer(&i.version, VERSION) || retry_parts(i))
        && !newer(VERSION, &i.hub.version)
        && !i.update.as_ref().is_some_and(|u| u.ok.is_none())
}

fn version(root: &Path) -> Option<String> {
    Some(fs::read_to_string(root.join("VERSION")).ok()?.split_whitespace().next()?.into())
}

pub fn install(
    info: &ApiServer,
    addr: &str,
    node: &dyn sb_core::keys::NodeControl,
    id: &str,
) -> Result<(), &'static str> {
    let os = Os::this();
    let valid = || {
        node.status().is_ok_and(|n| {
            n.id.as_deref() == Some(id)
                && crate::update::home_helper(&n)
                && n.version.as_deref().is_some_and(|v| !newer(VERSION, v))
        })
    };
    let changed = "The home or its version changed. Check the server again.";
    let kit = Kit::find().ok_or("This app has no server kit.")?;
    if !info.can_manage || !offered(info) || kit.hub(os).is_none() || version(&kit.root).as_deref() != Some(VERSION) {
        return Err(changed);
    }
    let binary = if cfg!(windows) { "switchboard-node.exe" } else { "switchboard-node-mac" };
    if !kit.root.join("native/dist").join(binary).is_file() {
        return Err("The app is missing the connection helper.");
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).ok_or(changed)?;
    let base = std::env::var_os(if cfg!(windows) { "LOCALAPPDATA" } else { "HOME" }).ok_or(changed)?;
    let app = hostsetup::app_dir(os, base.as_ref());
    let dir = Path::new(&home).join(".local/share/switchboard/update");
    fs::create_dir_all(&dir).map_err(|_| "Cannot save update progress.")?;
    let lock = dir.join("lock");
    let guard = take_lock(&lock).map_err(|_| "Another update holds the update lock.")?;
    let _heartbeat =
        keep_fresh(guard, std::time::Duration::from_secs(15)).map_err(|_| "Could not start the home update.")?;
    let result = (|| {
        if !crate::state::installed_home(addr) || !valid() || version(&app).as_ref() != Some(&info.version) {
            return Err(changed);
        }
        let startup = match info.mode.as_str() {
            "windows" => info.start_at_login.ok_or("Check the sign-in tasks first.")?,
            "launchd" => true,
            "plain" => false,
            _ => return Err(changed),
        };
        let (program, mut args) = kit.command(os, false);
        args.push(hostsetup::startup_flag(os, startup).into());
        if os == Os::Windows {
            args.extend(["-NoLink".into(), "-KeepPython".into(), "-VerifyTasks".into()]);
        } else {
            args.push("--no-link".into());
        }
        // The server can reclaim an old lock unless state.json also says it is busy.
        let start = crate::state::AppState::now();
        let progress = |ok: Option<bool>| {
            let data = serde_json::json!({"started":start, "at":crate::state::AppState::now(),
                "from":info.version, "version":VERSION, "step":if ok == Some(true) { "done" } else { "bundled" }, "ok":ok});
            fs::write(dir.join("state.json"), data.to_string()).map_err(|_| "Cannot save update progress.")
        };
        progress(None)?;
        let path = hostsetup::install_path(os, None, &std::env::var("PATH").unwrap_or_default());
        let result = if !retry_parts(info)
            && (!sb_core::quiet::command(program)
                .args(args)
                .env("PATH", path)
                .current_dir(&home)
                .output()
                .is_ok_and(|o| o.status.success())
                || version(&app).as_deref() != Some(VERSION))
        {
            Err("The home installer failed. Check the server before trying again.")
        } else if !crate::update::install_parts(&kit, true, valid) {
            Err("Server updated. Try updating this home again to finish the helper.")
        } else if !fs::read(kit.root.join("agent/sb.py")).is_ok_and(|bytes| {
            fs::read(Path::new(&home).join(".claude/switchboard/sb.py")).is_ok_and(|installed| installed == bytes)
        }) {
            Err("Could not verify the installed chat helper.")
        } else {
            for _ in 0..30 {
                if node.status().is_ok_and(|n| n.id.as_deref() == Some(id) && n.version.as_deref() == Some(VERSION)) {
                    progress(Some(true))?;
                    return Ok(());
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            Err("Server updated. Could not confirm the new connection helper.")
        };
        progress(Some(false))?;
        result
    })();
    let _ = fs::remove_file(lock);
    result
}

#[test]
fn bundled_home_requires_strict_upgrade() {
    assert!(newer("0.9.57", "0.9.58"));
    for old in ["", "unknown", "0.9.58", "0.9.100", "1.0.0"] {
        assert!(!newer(old, "0.9.58"));
    }
}

#[test]
fn interrupted_bundle_can_finish_without_reinstalling_the_server() {
    let mut info = ApiServer { version: VERSION.into(), ..Default::default() };
    assert!(!retry_parts(&info));
    info.update = Some(sb_core::api::ApiServerUpdate {
        version: VERSION.into(),
        step: "bundled".into(),
        ok: Some(false),
        ..Default::default()
    });
    assert!(retry_parts(&info));
    info.update.as_mut().unwrap().ok = None;
    assert!(!retry_parts(&info));
    info.update.as_mut().unwrap().ok = Some(true);
    assert!(!retry_parts(&info));

    let path = std::env::temp_dir().join(format!("sb-home-lock-{}", std::process::id()));
    let held = take_lock(&path).unwrap();
    held.set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(100)).unwrap();
    assert!(take_lock(&path).is_err());
    drop(held);
    drop(take_lock(&path).unwrap());
    assert!(take_lock(&path).is_err());
    fs::remove_file(path).unwrap();
}

#[test]
fn a_long_home_update_keeps_the_old_server_lock_fresh() {
    use std::time::{Duration, SystemTime};
    let path = std::env::temp_dir().join(format!("sb-home-heartbeat-{}", std::process::id()));
    let file = take_lock(&path).unwrap();
    let old = SystemTime::now() - Duration::from_secs(1000);
    file.set_modified(old).unwrap();
    let heartbeat = keep_fresh(file, Duration::from_millis(10)).unwrap();
    for _ in 0..100 {
        if fs::metadata(&path).unwrap().modified().unwrap().elapsed().unwrap_or_default().as_secs() < 60 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(fs::metadata(&path).unwrap().modified().unwrap() > old + Duration::from_secs(900));
    drop(heartbeat);
    fs::remove_file(path).unwrap();
}

#[test]
fn retry_old_task_check_without_authorizing_install() {
    let mut i = ApiServer {
        mode: "windows".into(),
        version: "0.9.57".into(),
        why_not: Some("Could not verify the Windows sign-in tasks. Check Task Scheduler.".into()),
        ..Default::default()
    };
    assert!(checking(&i));
    assert!(!i.can_manage);
    i.version = "0.9.58".into();
    assert!(!checking(&i));
    assert!(!offered(&i));
}

pub fn notice(i: &ApiServer) -> Option<&'static str> {
    offered(i).then_some(if i.version == VERSION {
        "Finish updating the helper and node on this computer."
    } else {
        "The home on this computer is older than the app."
    })
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn older_home_notice() {
    let mut i = ApiServer { version: "0.9.56".into(), can_manage: true, ..Default::default() };
    assert!(notice(&i).unwrap().contains("older than the app"));
    i.version = VERSION.into();
    assert_eq!(notice(&i), None);
}
