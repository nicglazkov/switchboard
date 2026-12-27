//! What a person sees when the installer can't get as far as its window. A window program has no console on Windows, so
//! without this it would just vanish (#599). Until the window is open, every error and crash is shown in a message box
//! there and noted in the installer's log. With --quiet it stays text on stderr.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::brand::NAME;

/// In the app's log folder. The uninstaller removes it with the app's own logs.
pub const LOG: &str = "installer.log";

/// Errors stay text on stderr and in the log (--quiet): no message box.
static QUIET: AtomicBool = AtomicBool::new(false);
/// The window is open: from here on it shows errors itself, though panics are still written to the log.
static WINDOW_OPEN: AtomicBool = AtomicBool::new(false);

fn panic_message(what: Option<&str>, window_open: bool) -> String {
    let lead =
        if window_open { "The installer stopped unexpectedly." } else { "The installer stopped before it could open." };
    format!("{lead} {} Try opening it again.", what.unwrap_or("No reason given."))
}

/// Call first. A crash before the window opens is reported like any other error; a crash after the window opens is
/// still written to `installer.log`.
pub fn begin(quiet: bool) {
    QUIET.store(quiet, Ordering::Relaxed);
    WINDOW_OPEN.store(false, Ordering::Relaxed);
    let print = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        print(info);
        let p = info.payload();
        let what = p.downcast_ref::<&str>().copied().or_else(|| p.downcast_ref::<String>().map(String::as_str));
        let open = WINDOW_OPEN.load(Ordering::Relaxed);
        let msg = panic_message(what, open);
        if QUIET.load(Ordering::Relaxed) || open {
            record(&msg);
        } else {
            tell(&msg);
        }
    }));
}

/// The window is open: from here on it says what goes wrong (panics are still logged).
pub fn window_is_open() {
    WINDOW_OPEN.store(true, Ordering::Relaxed);
}

/// Says why the installer can't start. In quiet mode writes to stderr and `installer.log`; otherwise shows a message
/// box on Windows too.
pub fn cannot_start(why: &str) {
    eprintln!("switchboard-install: {why}");
    if QUIET.load(Ordering::Relaxed) || WINDOW_OPEN.load(Ordering::Relaxed) {
        record(why);
    } else {
        tell(why);
    }
}

#[cfg(windows)]
fn record(why: &str) {
    use crate::platform::windows::Places;
    let folder = Places::from_env().map_or_else(|_| std::env::temp_dir(), |p| p.logs);
    let _ = note(&folder, why).or_else(|_| note(&std::env::temp_dir(), why));
}

#[cfg(not(windows))]
fn record(_why: &str) {}

#[cfg(windows)]
fn tell(why: &str) {
    use crate::platform::windows::{Places, alert};
    // (when the folders themselves are the problem, the log goes to the temp folder)
    let folder = Places::from_env().map_or_else(|_| std::env::temp_dir(), |p| p.logs);
    let log = note(&folder, why).or_else(|_| note(&std::env::temp_dir(), why)).ok();
    alert(&format!("{NAME} installer"), &words(why, log.as_deref()));
}

/// Elsewhere stderr has it already.
#[cfg(not(windows))]
fn tell(_why: &str) {}

/// The message box's text.
#[cfg_attr(not(windows), allow(dead_code))]
fn words(why: &str, log: Option<&Path>) -> String {
    match log {
        Some(l) => format!("{why}\n\nIf it stops again, check the log at {}.", l.display()),
        None => why.to_string(),
    }
}

/// Adds the problem to the log in `folder`.
#[cfg_attr(not(windows), allow(dead_code))]
fn note(folder: &Path, why: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let at = folder.join(LOG);
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&at)?;
    let secs = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs());
    writeln!(f, "{secs} {NAME} installer {}: {why}", env!("CARGO_PKG_VERSION"))?;
    Ok(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_problem_is_noted_and_the_message_says_where() {
        let d = crate::testdir::path("sb-install-startup").join("logs");
        let at = note(&d, "APPDATA isn't set").unwrap();
        note(&d, "a second one").unwrap();
        let log = std::fs::read_to_string(&at).unwrap();
        assert_eq!(log.lines().count(), 2, "{log}");
        assert!(log.lines().next().unwrap().ends_with(": APPDATA isn't set"), "{log}");
        let said = words("APPDATA isn't set", Some(&at));
        assert!(said.starts_with("APPDATA isn't set\n") && said.contains(&at.display().to_string()), "{said}");
        assert_eq!(words("why", None), "why");
        std::fs::remove_dir_all(d.parent().unwrap()).unwrap();
    }

    #[test]
    fn crash_messages_cover_before_and_after_window_opens() {
        let before = panic_message(Some("boom"), false);
        assert!(before.contains("before it could open") && before.contains("boom"), "{before}");
        let after = panic_message(Some("late boom"), true);
        assert!(after.contains("unexpectedly") && after.contains("late boom"), "{after}");
        let d = crate::testdir::path("sb-install-startup-late").join("logs");
        let at = note(&d, &after).unwrap();
        let log = std::fs::read_to_string(&at).unwrap();
        assert!(log.contains("late boom"), "{log}");
        std::fs::remove_dir_all(d.parent().unwrap()).unwrap();
    }
}
