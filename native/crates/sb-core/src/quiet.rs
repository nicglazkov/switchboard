//! Starting another program without a window.
//!
//! The released Windows app has no console, so Windows opens a black one for every command program it starts, unless
//! it is told not to. Whoever closes that window ends the program. So the apps start programs with `command`, and the
//! test here finds a start that doesn't.

use std::ffi::OsStr;
use std::process::Command;

/// `Command::new`, without a console window on Windows. What the program prints still comes back.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // CREATE_NO_WINDOW
    c
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    /// Starts that never run in the Windows app, by the file and the text on their line.
    const NOT_ON_WINDOWS: &[(&str, &str)] = &[
        ("sb-core/src/hostsetup.rs", "Command::new(program)"), // run_out: only built on a Mac
        ("sb-core/src/hostsetup.rs", "/usr/bin/xcode-select"),
        ("sb-desktop/src/claude_app.rs", "xdg-mime"),
        ("sb-desktop/src/hang.rs", "/usr/bin/sample"),
        ("sb-desktop/src/library.rs", "\"security\""),
        ("sb-desktop/src/serversetup.rs", "/usr/bin/xcode-select"),
        ("sb-desktop/src/update.rs", "\"sh\""),
        ("sb-desktop/src/view.rs", "\"import\""),
        ("sb-install/src/ui/mod.rs", "\"import\""),
        ("sb-install/src/platform/mac.rs", ""),
        ("sb-install/src/platform/linux.rs", ""),
    ];
    /// The app itself, which has a window of its own and no console.
    const APP: (&str, &str) = ("sb-desktop/src/update.rs", "Command::new(app)");

    fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                sources(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    /// The lines of a file that start a program without saying anything about its window.
    fn loud(text: &str) -> Vec<&str> {
        let lines: Vec<&str> = text.lines().collect();
        (0..lines.len())
            .filter(|&i| lines[i].contains("Command::new(") && !lines[i].trim_start().starts_with("//"))
            .filter(|&i| !lines[i..lines.len().min(i + 10)].iter().any(|l| l.contains("creation_flags(")))
            .map(|i| lines[i].trim())
            .collect()
    }

    #[cfg(windows)]
    #[test]
    fn quiet_child_has_no_console() {
        if std::env::var_os("SB_TRY_CONSOLE_CHILD").is_some() {
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn GetConsoleWindow() -> *mut std::ffi::c_void;
            }
            // SAFETY: no arguments and no ownership of the returned handle.
            assert!(unsafe { GetConsoleWindow() }.is_null());
            return;
        }
        let result = super::command(std::env::current_exe().unwrap())
            .arg("quiet_child_has_no_console")
            .env("SB_TRY_CONSOLE_CHILD", "1")
            .output()
            .unwrap();
        assert!(result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"));
    }

    #[test]
    fn every_start_in_the_apps_is_quiet_on_windows() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let (mut files, mut bad, mut seen) = (Vec::new(), Vec::new(), 0);
        for c in ["sb-core", "sb-desktop", "sb-install"] {
            sources(&crates.join(c).join("src"), &mut files);
        }
        for f in files {
            let name = f.strip_prefix(crates).unwrap().to_string_lossy().replace('\\', "/");
            if name == "sb-core/src/quiet.rs" {
                continue;
            }
            for line in loud(&std::fs::read_to_string(&f).unwrap()) {
                seen += 1;
                if !NOT_ON_WINDOWS.iter().chain([&APP]).any(|(file, what)| *file == name && line.contains(what)) {
                    bad.push(format!("{name}: {line}"));
                }
            }
        }
        assert!(seen > 5, "the look itself found nothing");
        assert!(bad.is_empty(), "start these with sb_core::quiet::command:\n{}", bad.join("\n"));
    }

    #[test]
    fn a_loud_start_is_found() {
        assert_eq!(
            loud("let a = std::process::Command::new(\"x\");\n// Command::new(\"y\")"),
            ["let a = std::process::Command::new(\"x\");"]
        );
        assert!(loud("let mut c = Command::new(\"x\");\nc.creation_flags(1);").is_empty());
        assert!(loud("quiet::command(\"x\")").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn what_it_prints_comes_back() {
        assert_eq!(super::command("echo").arg("hi").output().unwrap().stdout, b"hi\n");
    }
}
