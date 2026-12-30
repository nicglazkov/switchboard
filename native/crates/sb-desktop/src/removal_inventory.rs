//! Read-only inventory. Files found here never become removal targets.
use std::{fs, io, path::Path};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inventory {
    pub lines: Vec<String>,
    server: bool,
    incomplete: bool,
}

impl Inventory {
    pub fn warning(&self) -> &'static str {
        if self.server {
            "Home server files found here. Other computers and phones may depend on this computer. Move your home server before removing its services or those devices could lose access."
        } else if self.incomplete {
            "I couldn’t check whether this is your home computer. Move your home server before removing its services or other devices could lose access."
        } else {
            "If this is your home computer, move your home server before removing its services so other devices stay connected."
        }
    }

    fn check(&mut self, path: &Path, server: bool, list: bool) {
        let label = path.to_string_lossy().replace(['\r', '\n', '\t'], " ");
        let metadata = match path.symlink_metadata() {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return,
            Err(_) => {
                self.incomplete = true;
                self.lines.push(format!("Couldn’t check {label}"));
                return;
            }
        };
        self.server |= server;
        if list && metadata.is_dir() {
            let mut names = Vec::new();
            let result = fs::read_dir(path).and_then(|mut entries| {
                entries.try_for_each(|entry| {
                    names.push(entry?.file_name().to_string_lossy().replace(['\r', '\n', '\t'], " "));
                    Ok(())
                })
            });
            if result.is_err() {
                self.incomplete = true;
                names.push("(couldn’t check every file)".into());
            }
            if !names.is_empty() {
                names.sort();
                self.lines.push(format!("{label} including {}", names.join(", ")));
                return;
            }
        }
        self.lines.push(label);
    }

    pub fn local(home: &Path) -> Self {
        let mut found = Self::default();
        for relative in [
            ".config/switchboard/server.json",
            ".local/share/switchboard/app/server/server.py",
            ".local/share/switchboard/paired.json",
            ".config/systemd/user/switchboard.service",
            ".config/systemd/user/switchboard-hub.service",
            "Library/LaunchAgents/com.switchboard.server.plist",
            "Library/LaunchAgents/com.switchboard.hub.plist",
        ] {
            found.check(&home.join(relative), true, false);
        }
        for relative in [
            ".config/switchboard",
            ".local/share/switchboard",
            ".claude/switchboard",
            ".ssh/switchboard_ed25519",
            ".ssh/switchboard_ed25519.pub",
            ".local/bin/switchboard",
            ".local/bin/switchboard-hub",
            ".config/systemd/user/switchboard-node.service",
            ".config/systemd/user/switchboard-downloads.service",
            "Library/LaunchAgents/com.switchboard.node.plist",
            "Library/LaunchAgents/com.switchboard.downloads.plist",
            "Library/Logs/switchboard-node.log",
            "Library/Logs/switchboard-node.log.1",
            ".local/bin/switchboard-node",
            ".local/bin/switchboard-before",
        ] {
            found.check(&home.join(relative), false, true);
        }
        let id = sb_core::brand::DESKTOP_ID;
        for relative in [
            format!("Library/Preferences/{id}.plist"),
            format!("Library/HTTPStorages/{id}"),
            format!("Library/Saved Application State/{id}.savedState"),
        ] {
            found.check(&home.join(relative), false, false);
        }
        found
    }

    #[cfg(any(not(unix), test))]
    fn windows_files(&mut self, local: &Path) {
        self.check(&local.join("Switchboard/app"), true, false);
        self.check(&local.join("Switchboard"), false, true);
        self.check(&local.join("Programs/Switchboard"), false, true);
    }

    #[cfg(not(unix))]
    pub fn windows() -> Self {
        let absolute = |key: &str| std::env::var_os(key).map(std::path::PathBuf::from).filter(|p| p.is_absolute());
        let mut inventory = match absolute("USERPROFILE") {
            Some(home) => Self::local(&home),
            None => {
                Self {
                    incomplete: true, lines: vec!["Couldn’t locate your home folder.".into()], ..Default::default()
                }
            }
        };
        if let Some(local) = absolute("LOCALAPPDATA") {
            inventory.windows_files(&local);
        } else {
            inventory.incomplete = true;
            inventory.lines.push("Couldn’t locate your local app files.".into());
        }
        inventory
    }

    #[cfg(unix)]
    pub fn verified_server(&self) -> bool {
        self.server && !self.incomplete
    }

    #[cfg(unix)]
    pub fn protect_home(&self) -> bool {
        self.server || self.incomplete
    }

    #[cfg(unix)]
    pub fn desktop(&mut self, extras: &[(std::path::PathBuf, (u64, u64))]) {
        if let Some(logs) = crate::logs::dir() {
            self.check(&logs, false, false);
        }
        self.check(&std::env::temp_dir().join("Switchboard-THIRD-PARTY-NOTICES.txt"), false, false);
        for dir in [sb_core::cache::default_dir(), sb_core::cache::settings_dir()] {
            if let Some(dir) = dir {
                self.check(&dir, false, false);
                if dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                    if let Ok(entries) = fs::read_dir(&dir) {
                        for entry in entries {
                            let Ok(entry) = entry else {
                                self.incomplete = true;
                                continue;
                            };
                            let path = entry.path();
                            if !extras.iter().any(|(p, _)| *p == path) {
                                self.check(&path, false, false);
                            }
                        }
                    } else {
                        self.incomplete = true;
                    }
                }
            } else {
                self.incomplete = true;
                self.lines.push("Couldn’t locate a settings or cache folder.".into());
            }
        }
        self.lines.sort();
        self.lines.dedup();
    }
}

#[test]
fn home_server_and_unknown_files_are_named_without_changing_them() {
    let home = crate::testdir::path("removal-inventory");
    let folder = home.join(".config/switchboard");
    fs::create_dir_all(&folder).unwrap();
    let personal = folder.join("personal.txt");
    fs::write(&personal, "private contents").unwrap();
    let first = Inventory::local(&home);
    assert!(!first.server);
    fs::write(folder.join("server.json"), "{}").unwrap();
    let second = Inventory::local(&home);
    assert_ne!(first, second);
    assert!(second.warning().contains("Other computers"));
    assert!(second.lines.iter().any(|s| s.contains("personal.txt")));
    assert!(!second.lines.iter().any(|s| s.contains("private contents")));
    assert_eq!(fs::read_to_string(personal).unwrap(), "private contents");
}

#[cfg(unix)]
#[test]
fn inventory_names_a_link_without_listing_its_target() {
    let home = crate::testdir::path("removal-link");
    fs::create_dir_all(home.join(".claude")).unwrap();
    fs::write(home.join("unrelated"), "text").unwrap();
    std::os::unix::fs::symlink(&home, home.join(".claude/switchboard")).unwrap();
    let found = Inventory::local(&home);
    assert!(found.lines.iter().any(|s| s.ends_with(".claude/switchboard")));
    assert!(!found.lines.iter().any(|s| s.contains("unrelated")));
}

#[test]
fn windows_server_and_app_are_distinct() {
    let local = crate::testdir::path("removal-windows");
    let installed = local.join("Programs/Switchboard");
    fs::create_dir_all(&installed).unwrap();
    fs::write(installed.join("personal.txt"), "my file").unwrap();
    let mut first = Inventory::default();
    first.windows_files(&local);
    assert!(!first.server);
    assert!(first.lines.iter().any(|s| s.contains("personal.txt")));
    fs::create_dir_all(local.join("Switchboard/app")).unwrap();
    let mut second = Inventory::default();
    second.windows_files(&local);
    assert!(second.server);
}
