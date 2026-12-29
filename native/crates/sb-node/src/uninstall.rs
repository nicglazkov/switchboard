//! `switchboard-node uninstall`: stop the node, take it out of what starts it at login, and remove the program and
//! its settings (node.json, which holds the token). What is to be done is worked out first as a list of steps, the
//! same for every OS to read and test; then the list is carried out and each thing removed is said.
//!
//! The hub is not told: this computer stays in Switchboard's list, offline, until it is removed in Settings,
//! Machines. The log, and the helper for Claude Code, are named when they stay.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::{LABEL, TASK};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Mac,
    Linux,
    Windows,
}

impl Os {
    pub fn here() -> Os {
        if cfg!(target_os = "macos") {
            Os::Mac
        } else if cfg!(windows) {
            Os::Windows
        } else {
            Os::Linux
        }
    }
}

/// Where the node's things are on this computer.
pub struct Places {
    pub os: Os,
    pub home: PathBuf,
    /// where `install` put the program
    pub program: PathBuf,
    /// node.json
    pub config: PathBuf,
    /// node.lock, beside it
    pub lock: PathBuf,
    /// the user's number, for launchd (Mac)
    pub uid: String,
    /// this process, which is not to stop itself (Windows)
    pub pid: u32,
    /// True when the program at `program` is the one running this (Windows cannot delete that one).
    pub running_from_program: bool,
    /// Programs an update moved aside, still in the folder (Windows).
    pub old: Vec<PathBuf>,
    /// What is kept beside node.json for when it cannot be read (its .bak, and damaged ones put aside): each may
    /// hold the token.
    pub copies: Vec<PathBuf>,
    /// `--purge`: this computer's key and its list of paired devices go as well.
    pub purge: bool,
    /// device.key, its copies and keys.lock.
    pub key: Vec<PathBuf>,
    /// paired.json and its copies (a home computer has one).
    pub paired: Vec<PathBuf>,
    /// Where its log can be (see `logs`).
    pub logs: Vec<PathBuf>,
}

/// Where the node's log is, by how it was started: by launchd, or by hand on a computer with no service manager
/// (`switchboard link` and install-agent.sh). systemd keeps its own, and on Windows it writes none.
pub fn logs(os: Os, home: &Path) -> Vec<PathBuf> {
    match os {
        // (.1: the end of the last full one)
        Os::Mac => ["", ".1"].map(|n| home.join(format!("Library/Logs/switchboard-node.log{n}"))).to_vec(),
        Os::Linux => ["node.log", "node.log.1", "logs/node.log", "logs/node.log.1"]
            .map(|f| home.join(".local/share/switchboard").join(f))
            .to_vec(),
        Os::Windows => vec![],
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// A command. One that fails had nothing to do (no such service, nothing running), and nothing is said then.
    /// When it works `did` is said, unless that is empty or what it printed does not have `only_if_says` in it.
    Run { cmd: &'static str, args: Vec<String>, did: String, only_if_says: &'static str },
    /// A file. One that is not there is passed over without a word.
    Remove { what: &'static str, path: PathBuf },
    /// A folder that is Switchboard's, when nothing is left in it. Not worth a word.
    RemoveEmpty { path: PathBuf },
    /// The Linux service, which an earlier version may have written in a way that ends chats when it stops: put right
    /// first (unit.rs). When that can't be done, nothing after it is done either.
    KeepChats { unit: PathBuf },
    /// A file that has to stay for now, and why.
    Leave { path: PathBuf, why: &'static str },
    /// Something to say, when any of these files is there.
    Note { text: &'static str, if_any: Vec<PathBuf> },
}

fn run(cmd: &'static str, args: &[&str], did: &str) -> Step {
    Step::Run { cmd, args: args.iter().map(|a| a.to_string()).collect(), did: did.into(), only_if_says: "" }
}

/// A path as a pattern for `pkill -f`, which reads its argument as a regular expression.
fn literal(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if r"\.^$*+?()[]{}|".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Everything `uninstall` does, in order.
///
/// On a Mac and on Linux the node is stopped last, after its files are gone. `uninstall` may itself be running
/// under the node (asked for from Switchboard, in a terminal the node opened), and stopping the service closes
/// that terminal: stopped first, the uninstaller would end there with the program and the token still in place.
/// Chats started from the node keep running. Windows has to stop the node first, since a program that is running cannot be deleted there, and
/// stopping it there does not stop what it started.
pub fn plan(p: &Places) -> Vec<Step> {
    let program = p.program.display().to_string();
    // (a node started by hand, or by the installer on a system with no service manager)
    let by_hand =
        || run("pkill", &["-f", &format!("^{} run$", literal(&program))], "Stopped the node that was running");
    let (mut steps, mut last) = (vec![], vec![]);
    match p.os {
        Os::Mac => {
            let plist = p.home.join(format!("Library/LaunchAgents/{LABEL}.plist"));
            steps.push(Step::Remove { what: "its login item", path: plist });
            let target = format!("gui/{}/{LABEL}", p.uid);
            last.push(run("launchctl", &["bootout", &target], &format!("Stopped the node ({LABEL})")));
            last.push(by_hand());
        }
        Os::Linux => {
            let unit = crate::unit::path(&p.home);
            steps.push(Step::KeepChats { unit: unit.clone() });
            // (out of what starts at login, while its file is still there to say where that is)
            steps.push(run("systemctl", &["--user", "disable", "switchboard-node"], ""));
            // A partial removal can leave a dangling link that disable no longer knows about.
            let link = unit.with_file_name("default.target.wants/switchboard-node.service");
            if std::fs::read_link(&link).is_ok_and(|to| to == unit || to == Path::new("../switchboard-node.service")) {
                steps.push(Step::Remove { what: "its login link", path: link });
            }
            steps.push(Step::Remove { what: "its user service", path: unit });
            // systemd reads its files again only after the stop: once it has seen that this one is gone it is back
            // to its defaults, and stopping the service then ends every chat started from it.
            let did = "Stopped the user service switchboard-node";
            last.push(run("systemctl", &["--user", "stop", "switchboard-node"], did));
            last.push(run("systemctl", &["--user", "daemon-reload"], ""));
            last.push(by_hand());
        }
        Os::Windows => {
            steps.push(run("schtasks", &["/End", "/TN", TASK], ""));
            steps.push(run("schtasks", &["/Delete", "/TN", TASK, "/F"], &format!("Removed the logon task {TASK}")));
            // The task only starts the node, through a launcher: ending it leaves the node running. Every node but
            // this process is stopped (taskkill reports success with nothing to stop, hence the word looked for).
            let name = p.program.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            steps.push(Step::Run {
                cmd: "taskkill",
                args: ["/F", "/IM", &name, "/FI", &format!("PID ne {}", p.pid)].map(String::from).to_vec(),
                did: "Stopped the node that was running".into(),
                only_if_says: "SUCCESS",
            });
            steps.push(Step::Remove {
                what: "the launcher its logon task ran",
                path: p.program.with_file_name("switchboard-node.vbs"),
            });
            steps.push(Step::Remove {
                what: "a leftover of its logon task",
                path: p.program.with_file_name("switchboard-node-task.xml"),
            });
            for old in &p.old {
                steps.push(Step::Remove { what: "an older copy of the program", path: old.clone() });
            }
        }
    }
    if p.os == Os::Windows && p.running_from_program {
        let why = "it's the program doing this, and Windows won't delete a program while it runs. Delete it \
                   yourself now";
        steps.push(Step::Leave { path: p.program.clone(), why });
    } else {
        steps.push(Step::Remove { what: "the program", path: p.program.clone() });
    }
    steps.push(Step::Remove { what: "its settings and the token for the server", path: p.config.clone() });
    for copy in &p.copies {
        steps.push(Step::Remove { what: "a copy of its settings", path: copy.clone() });
    }
    steps.push(Step::Remove { what: "its lock file", path: p.lock.clone() });
    steps.extend(keys_plan(p));
    for log in &p.logs {
        steps.push(if p.purge {
            Step::Remove { what: "its log", path: log.clone() }
        } else {
            Step::Leave { path: log.clone(), why: "its log. uninstall --purge removes it too" }
        });
    }
    let why = "the helper, which is still in Claude Code. To take it out, run its uninstall: sb.py uninstall";
    steps.push(Step::Leave { path: p.home.join(".claude/switchboard/sb.py"), why });
    if p.purge {
        for f in [Some(&p.config), p.paired.first()].into_iter().flatten() {
            steps.extend(f.parent().map(|d| Step::RemoveEmpty { path: d.into() }));
        }
    }
    steps.extend(last);
    steps
}

pub const KEPT: &str = "Left this computer's key and its list of paired devices, so installing again needs no pairing \
                        again. To remove them as well: switchboard-node uninstall --purge";
pub const PURGED: &str = "Removing this computer's key and its list of paired devices: every device paired with this \
                          computer, and this computer where it was paired with a home computer, will need to pair again.";

/// What becomes of this computer's key and its list of paired devices: they stay, and that is said, unless
/// `--purge` was asked for. Nothing at all on a computer that never had keys.
fn keys_plan(p: &Places) -> Vec<Step> {
    let all: Vec<PathBuf> = p.key.iter().chain(&p.paired).cloned().collect();
    if all.is_empty() {
        return vec![];
    }
    // (the lock alone is not worth a word: it is empty, and a node that runs makes it again)
    let worth: Vec<PathBuf> = all.iter().filter(|f| f.extension().is_none_or(|e| e != "lock")).cloned().collect();
    if !p.purge {
        return vec![Step::Note { text: KEPT, if_any: worth }];
    }
    let mut steps = vec![Step::Note { text: PURGED, if_any: worth }];
    for (i, f) in p.key.iter().enumerate() {
        let what = match (i, f.extension().is_some_and(|e| e == "lock")) {
            (_, true) => "the lock file of its key",
            (0, _) => "this computer's key",
            _ => "a copy of this computer's key",
        };
        steps.push(Step::Remove { what, path: f.clone() });
    }
    for (i, f) in p.paired.iter().enumerate() {
        let what = if i == 0 { "the list of paired devices" } else { "a copy of the list of paired devices" };
        steps.push(Step::Remove { what, path: f.clone() });
    }
    steps
}

/// A file and what is kept beside it (`config_copies`).
pub fn with_copies(path: &Path) -> Vec<PathBuf> {
    let mut out = vec![path.to_path_buf()];
    out.extend(config_copies(path));
    out
}

/// What a program that was killed while it wrote `path` left beside it: "<name>.<pid>.<n>.tmp" (sb-core durable.rs).
fn half_written(path: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return vec![] };
    let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
    let start = format!("{}.", name.to_string_lossy());
    let digits = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    let ours = |n: &str| {
        n.strip_prefix(&start)
            .and_then(|r| r.strip_suffix(".tmp"))
            .and_then(|r| r.split_once('.'))
            .is_some_and(|(pid, counter)| digits(pid) && digits(counter))
    };
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| ours(&n.to_string_lossy())))
        .collect()
}

/// Runs a command with its arguments: what it printed, or why it failed.
pub type Sh<'a> = &'a dyn Fn(&str, &[String]) -> Result<String, String>;

/// How long a file that will not go is tried again for on Windows. A node that was just stopped still holds its
/// program for a moment after taskkill returns, and deleting it in that moment is refused (a sharing violation).
pub const WINDOWS_PATIENCE: Duration = Duration::from_secs(2);

/// Removes a file, trying again for up to `patience` while that fails (a file that is not there is never tried
/// again: there is nothing to wait for).
fn remove(path: &Path, patience: Duration) -> std::io::Result<()> {
    let began = Instant::now();
    loop {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound && began.elapsed() < patience => {
                std::thread::sleep(Duration::from_millis(100));
            }
            done => return done,
        }
    }
}

/// Does the steps. What was done, one line each, and whether something that should have gone is still there.
/// `patience` is how long a file that cannot be removed is tried again for (`WINDOWS_PATIENCE` there, none
/// elsewhere).
#[cfg(test)]
pub fn carry_out(steps: &[Step], sh: Sh, patience: Duration) -> (Vec<String>, bool) {
    let mut said = vec![];
    let failed = carry_out_saying(steps, sh, patience, &mut |line| said.push(line));
    (said, failed)
}

/// `carry_out`, with each line handed over as soon as its step is done: the last step may be the end of this
/// process too (see `plan`), and what was done before it should have been said by then.
pub fn carry_out_saying(steps: &[Step], sh: Sh, patience: Duration, say: &mut dyn FnMut(String)) -> bool {
    let mut failed = false;
    for step in steps {
        match step {
            Step::Run { cmd, args, did, only_if_says } => {
                if let Ok(out) = sh(cmd, args)
                    && !did.is_empty()
                    && out.contains(only_if_says)
                {
                    say(format!("{did}."));
                }
            }
            Step::KeepChats { unit } => {
                let ctl = |args: &[&str]| {
                    sh("systemctl", &["--user"].iter().chain(args).map(|a| a.to_string()).collect::<Vec<_>>())
                };
                if let Err(e) = crate::unit::keep_chats(unit, &ctl) {
                    let then = match (crate::unit::loaded(&ctl), unit.exists()) {
                        (Err(_), _) => {
                            format!("Where systemd isn't running, delete {} and try again.", unit.display())
                        }
                        (Ok(_), true) => "Remove the KillMode line there, run: systemctl --user daemon-reload. Then \
                                          uninstall again."
                            .into(),
                        (Ok(_), false) => {
                            "Remove any KillMode line there, run: systemctl --user daemon-reload. Then install again \
                             before you uninstall."
                                .into()
                        }
                    };
                    say(format!(
                        "Nothing was removed: stopping the user service now could end chats that are running, and it \
                         couldn't be changed ({e}). {then}"
                    ));
                    return true;
                }
            }
            Step::Remove { what, path } => match remove(path, patience) {
                Ok(()) => say(format!("Removed {what}: {}", path.display())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    failed = true;
                    say(format!("Couldn't remove {what}, {} ({e}).", path.display()));
                }
            },
            Step::RemoveEmpty { path } => {
                let _ = std::fs::remove_dir(path);
            }
            Step::Leave { path, why } => {
                if path.exists() {
                    say(format!("Left {}: {why}.", path.display()));
                }
            }
            Step::Note { text, if_any } => {
                if if_any.iter().any(|f| f.exists()) {
                    say(text.to_string());
                }
            }
        }
    }
    failed
}

/// Backups, interrupted writes and damaged copies beside each file written by durable.rs.
pub fn config_copies(config: &Path) -> Vec<PathBuf> {
    let Some(name) = config.file_name().map(|n| n.to_string_lossy().into_owned()) else { return vec![] };
    let mut out = vec![config.with_file_name(format!("{name}.bak"))];
    out.extend(half_written(config));
    out.extend(sb_core::durable::bads(config).into_iter().map(|n| config.with_file_name(n)));
    out
}

/// The moved-aside programs ("switchboard-node.<pid>.old") in the folder of `program`.
pub fn old_programs(program: &Path) -> Vec<PathBuf> {
    let Some(dir) = program.parent() else { return vec![] };
    let stem = program.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().to_lowercase();
            name.strip_prefix(&format!("{stem}."))
                .and_then(|r| r.strip_suffix(".old"))
                .is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(os: Os, home: &Path) -> Places {
        let program = match os {
            Os::Windows => home.join("AppData/Local/Switchboard/switchboard-node.exe"),
            // (spelled out: this path goes into the pkill pattern as text, and on a Windows host `join` would
            // put a backslash in a Mac or Linux path)
            _ => PathBuf::from(format!("{}/.local/bin/switchboard-node", home.display())),
        };
        Places {
            os,
            home: home.into(),
            program,
            config: home.join(".config/switchboard/node.json"),
            lock: home.join(".config/switchboard/node.lock"),
            uid: "501".into(),
            pid: 4242,
            running_from_program: false,
            old: vec![],
            copies: vec![],
            purge: false,
            key: vec![],
            paired: vec![],
            logs: vec![],
        }
    }

    #[test]
    fn the_log_and_the_helper_are_named_and_purge_takes_the_log_and_empty_folders() {
        let home = crate::testdir::path("sbnode-log");
        let none = |_: &str, _: &[String]| Err("nothing".to_string());
        for os in [Os::Mac, Os::Linux] {
            let _ = std::fs::remove_dir_all(&home);
            let share = home.join(".local/share/switchboard");
            let mut p = places(os, &home);
            p.logs = logs(os, &home);
            p.paired = vec![share.join("paired.json")];
            let (log, sb) = (p.logs[0].clone(), home.join(".claude/switchboard/sb.py"));
            for f in [&p.config, &p.paired[0], &log, &sb] {
                std::fs::create_dir_all(f.parent().unwrap()).unwrap();
                std::fs::write(f, "x").unwrap();
            }
            let (said, failed) = carry_out(&plan(&p), &none, Duration::ZERO);
            assert!(!failed && log.exists() && sb.exists(), "{said:?}");
            assert!(said.iter().any(|l| l.contains(&log.display().to_string())), "{said:?}");
            assert!(said.iter().any(|l| l.contains(&sb.display().to_string())), "{said:?}");
            p.purge = true;
            let (said, failed) = carry_out(&plan(&p), &none, Duration::ZERO);
            assert!(!failed && !log.exists() && sb.exists(), "{said:?}");
            assert!(!share.exists() && !p.config.parent().unwrap().exists(), "empty folders go: {said:?}");
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_copies_kept_beside_node_json_go_with_it() {
        // each may hold the token (durable.rs keeps node.json.bak, and a damaged node.json as node.json.bad-<time>)
        let home = crate::testdir::path("sbnode-copies");
        let mut p = places(Os::Linux, &home);
        let dir = p.config.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();
        for n in ["node.json", "node.json.bak", "node.json.bad-20261122-101500", "config.json", "config.json.bak"] {
            std::fs::write(dir.join(n), "{}").unwrap();
        }
        p.copies = config_copies(&p.config);
        let all = lines(&p);
        for n in ["node.json", "node.json.bak", "node.json.bad-20261122-101500"] {
            assert!(all.contains(&format!("rm .config/switchboard/{n}")), "{n}: {all:?}");
        }
        assert!(!all.iter().any(|l| l.contains("config.json")), "the helper's own files are not the node's: {all:?}");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The plan as short lines: "run <cmd> <args>", "rm <path under home>", "leave <path under home>".
    fn lines(p: &Places) -> Vec<String> {
        let rel = |q: &Path| q.strip_prefix(&p.home).unwrap().to_string_lossy().replace('\\', "/");
        plan(p)
            .iter()
            .map(|s| match s {
                Step::Run { cmd, args, .. } => format!("run {cmd} {}", args.join(" ")),
                Step::Remove { path, .. } => format!("rm {}", rel(path)),
                Step::RemoveEmpty { path } => format!("rmdir {}", rel(path)),
                Step::KeepChats { unit } => format!("keep chats {}", rel(unit)),
                Step::Leave { path, .. } => format!("leave {}", rel(path)),
                Step::Note { text, .. } => format!("say {text}"),
            })
            .collect()
    }

    #[test]
    fn what_uninstall_does_on_each_system() {
        let home = Path::new("/Users/you");
        assert_eq!(
            lines(&places(Os::Mac, home)),
            [
                "rm Library/LaunchAgents/com.switchboard.node.plist",
                "rm .local/bin/switchboard-node",
                "rm .config/switchboard/node.json",
                "rm .config/switchboard/node.lock",
                "leave .claude/switchboard/sb.py",
                // last: run from a terminal the node opened, this is where the uninstaller itself may end
                "run launchctl bootout gui/501/com.switchboard.node",
                r"run pkill -f ^/Users/you/\.local/bin/switchboard-node run$",
            ]
        );
        let home = Path::new("/home/you");
        assert_eq!(
            lines(&places(Os::Linux, home)),
            [
                "keep chats .config/systemd/user/switchboard-node.service",
                "run systemctl --user disable switchboard-node",
                "rm .config/systemd/user/switchboard-node.service",
                "rm .local/bin/switchboard-node",
                "rm .config/switchboard/node.json",
                "rm .config/switchboard/node.lock",
                "leave .claude/switchboard/sb.py",
                "run systemctl --user stop switchboard-node",
                // (only now: a service whose file systemd knows to be gone ends its chats when it stops)
                "run systemctl --user daemon-reload",
                r"run pkill -f ^/home/you/\.local/bin/switchboard-node run$",
            ]
        );
        let mut win = places(Os::Windows, home);
        win.old = vec![home.join("AppData/Local/Switchboard/switchboard-node.77.old")];
        let common = [
            "run schtasks /End /TN SwitchboardNode",
            "run schtasks /Delete /TN SwitchboardNode /F",
            "run taskkill /F /IM switchboard-node.exe /FI PID ne 4242",
            "rm AppData/Local/Switchboard/switchboard-node.vbs",
            "rm AppData/Local/Switchboard/switchboard-node-task.xml",
            "rm AppData/Local/Switchboard/switchboard-node.77.old",
        ];
        let ends = |program: &str| {
            let mut all: Vec<String> = common.iter().map(|s| s.to_string()).collect();
            all.extend(
                [
                    program,
                    "rm .config/switchboard/node.json",
                    "rm .config/switchboard/node.lock",
                    "leave .claude/switchboard/sb.py",
                ]
                .map(String::from),
            );
            all
        };
        assert_eq!(lines(&win), ends("rm AppData/Local/Switchboard/switchboard-node.exe"));
        // run from the installed copy itself, Windows keeps that one file, and uninstall says so
        win.running_from_program = true;
        assert_eq!(lines(&win), ends("leave AppData/Local/Switchboard/switchboard-node.exe"));
        // nowhere else is the program ever left
        let mut mac = places(Os::Mac, home);
        mac.running_from_program = true;
        assert!(lines(&mac).contains(&"rm .local/bin/switchboard-node".to_string()));
    }

    #[test]
    fn the_key_and_the_paired_devices_stay_unless_purged() {
        let home = crate::testdir::path("sb-node-uninstall-keys");
        let cfg = home.join(".config/switchboard");
        let share = home.join(".local/share/switchboard");
        let files = || {
            for d in [&cfg, &share] {
                std::fs::create_dir_all(d).unwrap();
            }
            for f in ["node.json", "device.key", "device.key.bak", "keys.lock"] {
                std::fs::write(cfg.join(f), "x").unwrap();
            }
            for f in ["paired.json", "paired.json.bak"] {
                std::fs::write(share.join(f), "{}").unwrap();
            }
        };
        let with_keys = |purge: bool| {
            let mut p = places(Os::Linux, &home);
            p.purge = purge;
            p.key = with_copies(&cfg.join("device.key")).into_iter().chain([cfg.join("keys.lock")]).collect();
            p.paired = with_copies(&share.join("paired.json"));
            p
        };
        let quiet = |_: &str, _: &[String]| Err("nothing".to_string());

        // plain: the key and the list stay, and one line says so and how to remove them
        files();
        let (said, failed) = carry_out(&plan(&with_keys(false)), &quiet, Duration::ZERO);
        assert!(!failed);
        // (the path in the first line is spelled as the system spells it, so only its start is compared)
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said[0].starts_with("Removed its settings and the token for the server: "), "{said:?}");
        assert!(said[0].ends_with("node.json"), "{said:?}");
        assert_eq!(said[1], KEPT);
        for f in ["device.key", "device.key.bak", "keys.lock"] {
            assert!(cfg.join(f).exists(), "{f}");
        }
        assert!(share.join("paired.json").exists() && share.join("paired.json.bak").exists());

        // --purge: all of it goes, after a line that says what that costs
        files();
        let (said, failed) = carry_out(&plan(&with_keys(true)), &quiet, Duration::ZERO);
        assert!(!failed);
        assert_eq!(said[1], PURGED);
        assert!(PURGED.contains("will need to pair again"));
        assert_eq!(
            said[2..].iter().map(|l| l.split(':').next().unwrap()).collect::<Vec<_>>(),
            [
                "Removed this computer's key",
                "Removed a copy of this computer's key",
                "Removed the lock file of its key",
                "Removed the list of paired devices",
                "Removed a copy of the list of paired devices",
            ]
        );
        assert!(!cfg.exists() && !share.exists(), "both folders were left empty, so they went too");

        // a computer that never had keys hears nothing about them, purged or not
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(cfg.join("node.json"), "x").unwrap();
        for purge in [false, true] {
            let (said, _) = carry_out(&plan(&with_keys(purge)), &quiet, Duration::ZERO);
            assert_eq!(said.len(), usize::from(!purge), "only node.json, the first time: {said:?}");
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_half_written_file_is_found_and_nothing_else() {
        let dir = crate::testdir::path("sb-node-uninstall-half");
        std::fs::create_dir_all(&dir).unwrap();
        for f in [
            "node-port.json",
            "node-port.json.812.3.tmp",
            "node-port.json.mine.tmp",
            "node-port.json.812.tmp",
            "node-port.json.812..tmp",
            "node-port.json.1.2.3.tmp",
            "node.json.812.3.tmp",
        ] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        assert_eq!(half_written(&dir.join("node-port.json")), [dir.join("node-port.json.812.3.tmp")]);
        assert!(config_copies(&dir.join("node.json")).contains(&dir.join("node.json.812.3.tmp")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    const SHOWN: &str = "KillMode=process\nMainPID=77\nDropInPaths=\n";

    #[test]
    fn a_service_that_would_end_chats_is_put_right_first_or_nothing_is_done() {
        let home = crate::testdir::path("sb-node-uninstall-old");
        let p = places(Os::Linux, &home);
        let unit = crate::unit::path(&home);
        for (f, text) in [(&p.program, "x"), (&p.config, "x"), (&unit, "[Service]\nRestart=always\n")] {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        }
        let (said, failed) = carry_out(&plan(&p), &|_, _| Err("no bus".into()), Duration::ZERO);
        assert!(failed && said.len() == 1 && said[0].starts_with("Nothing was removed: "), "{said:?}");
        assert!(said[0].contains("Where systemd isn't running, delete "), "{said:?}");
        assert!(p.program.exists() && p.config.exists() && unit.exists());
        // systemd runs it and a file beside the unit ends chats: nobody is told to delete the unit, and nothing is
        // stopped when it is gone
        let text = std::fs::read_to_string(&unit).unwrap();
        for there in [true, false] {
            let stuck = |_: &str, args: &[String]| match args[1].as_str() {
                "show" => Ok("KillMode=control-group\nMainPID=77\nDropInPaths=/h/mine.conf\n".to_string()),
                "daemon-reload" if there => Ok(String::new()),
                other => panic!("{other} with the unit there: {there}"),
            };
            let (said, failed) = carry_out(&plan(&p), &stuck, Duration::ZERO);
            assert!(failed && said.len() == 1 && said[0].contains("see /h/mine.conf"), "{said:?}");
            assert!(said[0].contains("daemon-reload") && !said[0].contains("delete"), "{said:?}");
            assert!(p.program.exists() && p.config.exists());
            let _ = std::fs::remove_file(&unit);
        }
        std::fs::write(&unit, text).unwrap();
        let ran = std::sync::Mutex::new(vec![]);
        let sh = |cmd: &str, args: &[String]| {
            let has = std::fs::read_to_string(&unit).is_ok_and(|t| t.contains("KillMode=process"));
            if args[1] == "show" {
                return Ok(SHOWN.into());
            }
            ran.lock().unwrap().push(format!("{cmd} {} {has}", args.join(" ")));
            Ok(String::new())
        };
        assert!(!carry_out(&plan(&p), &sh, Duration::ZERO).1);
        assert_eq!(
            ran.lock().unwrap()[..4],
            [
                "systemctl --user daemon-reload true",
                "systemctl --user disable switchboard-node true",
                "systemctl --user stop switchboard-node false",
                "systemctl --user daemon-reload false",
            ]
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[cfg(unix)]
    #[test]
    fn retry_removes_only_the_nodes_own_startup_link() {
        use std::os::unix::fs::symlink;

        let home = crate::testdir::path("sb-node-login-link");
        let p = places(Os::Linux, &home);
        let unit = crate::unit::path(&home);
        let link = unit.with_file_name("default.target.wants/switchboard-node.service");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        for target in [unit.as_path(), Path::new("../switchboard-node.service"), Path::new("../other.service")] {
            symlink(target, &link).unwrap();
            let (_, failed) = carry_out(&plan(&p), &|_, _| Err("offline".into()), Duration::ZERO);
            assert!(!failed);
            assert_eq!(link.is_symlink(), target == Path::new("../other.service"));
        }
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn uninstall_removes_what_is_there_and_says_only_that() {
        let home = crate::testdir::path("sb-node-uninstall");
        let p = places(Os::Linux, &home);
        let unit = home.join(".config/systemd/user/switchboard-node.service");
        for f in [&p.program, &p.config, &unit] {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "x").unwrap();
        }
        let other = home.join(".config/switchboard/config.json");
        std::fs::write(&other, "{}").unwrap();
        let ran = std::sync::Mutex::new(vec![]);
        // the service was there to stop; nothing ran outside it (pkill found nothing)
        let sh = |cmd: &str, args: &[String]| {
            if args.iter().any(|a| a == "show") {
                return Ok(SHOWN.into());
            }
            ran.lock().unwrap().push(format!("{cmd} {}", args.join(" ")));
            if cmd == "pkill" { Err("nothing".to_string()) } else { Ok(String::new()) }
        };
        let (said, failed) = carry_out(&plan(&p), &sh, Duration::ZERO);
        assert!(!failed, "{said:?}");
        assert_eq!(ran.lock().unwrap().len(), 4);
        assert_eq!(
            said,
            [
                format!("Removed its user service: {}", unit.display()),
                format!("Removed the program: {}", p.program.display()),
                format!("Removed its settings and the token for the server: {}", p.config.display()),
                "Stopped the user service switchboard-node.".to_string(),
            ],
            "the lock file was never there, and the reload is not news"
        );
        assert!(!p.program.exists() && !p.config.exists() && !unit.exists());
        assert!(other.exists(), "the server's and the helper's settings in the same folder are not the node's");
        // a second time there is nothing to do, and nothing is said
        let (said, failed) = carry_out(&plan(&p), &|_, _| Err("no such unit".into()), Duration::ZERO);
        assert_eq!((said, failed), (vec![], false));
        // something that will not go is said, and counts as not done (a folder where the file should be)
        std::fs::create_dir_all(&p.config).unwrap();
        let (said, failed) = carry_out(&plan(&p), &|_, _| Err("no".into()), Duration::ZERO);
        assert!(failed && said.len() == 1 && said[0].starts_with("Couldn't remove its settings"), "{said:?}");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_uninstall_ended_by_stopping_its_own_node_has_removed_and_said_everything_by_then() {
        // run from a terminal the node opened: stopping the service is the end of the uninstaller too
        let home = crate::testdir::path("sb-node-uninstall-own");
        for os in [Os::Linux, Os::Mac] {
            let p = places(os, &home);
            for f in [&p.program, &p.config, &p.lock] {
                std::fs::create_dir_all(f.parent().unwrap()).unwrap();
                std::fs::write(f, "x").unwrap();
            }
            let said = std::sync::Mutex::new(vec![]);
            let at_the_stop = std::sync::Mutex::new(None);
            let sh = |cmd: &str, args: &[String]| {
                if args.iter().any(|a| a == "stop" || a == "bootout") {
                    // where this process would be killed: what is on disk, and what has been said, so far
                    let left = [&p.program, &p.config, &p.lock].iter().filter(|f| f.exists()).count();
                    *at_the_stop.lock().unwrap() = Some((left, said.lock().unwrap().len()));
                }
                let _ = cmd;
                Ok(String::new())
            };
            carry_out_saying(&plan(&p), &sh, Duration::ZERO, &mut |l| said.lock().unwrap().push(l));
            assert_eq!(*at_the_stop.lock().unwrap(), Some((0, 3)), "{os:?}: {:?}", said.lock().unwrap());
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_command_that_reports_success_with_nothing_done_is_not_news() {
        let step = Step::Run { cmd: "taskkill", args: vec![], did: "Stopped the node".into(), only_if_says: "SUCCESS" };
        let none = |_: &str, _: &[String]| Ok("INFO: No tasks running with the specified criteria.".to_string());
        assert_eq!(carry_out(std::slice::from_ref(&step), &none, Duration::ZERO).0, Vec::<String>::new());
        let one = |_: &str, _: &[String]| Ok("SUCCESS: The process with PID 77 has been terminated.".to_string());
        assert_eq!(carry_out(&[step], &one, Duration::ZERO).0, ["Stopped the node."]);
    }

    /// Holds a file so it can't be deleted until the result is called. The file stays where it is all along: one
    /// that is gone for even an instant counts as removed already.
    #[cfg(windows)]
    fn hold(path: &Path) -> impl FnOnce() + Send + 'static {
        use std::os::windows::fs::OpenOptionsExt;
        let open = std::fs::OpenOptions::new().read(true).share_mode(0).open(path).unwrap();
        move || drop(open)
    }

    /// The same where an open file can be deleted: its folder is read-only meanwhile (which doesn't stop root).
    #[cfg(unix)]
    fn hold(path: &Path) -> impl FnOnce() + Send + 'static {
        use std::os::unix::fs::PermissionsExt;
        let dir = path.parent().unwrap().to_path_buf();
        let mode = move |m| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o555);
        move || mode(0o755)
    }

    #[test]
    fn a_file_still_held_for_a_moment_is_tried_again() {
        // What Windows does with the program of a node that was just stopped: for a moment it will not be deleted.
        let dir = crate::testdir::path("sb-node-held");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("switchboard-node.exe");
        std::fs::write(&path, "x").unwrap();
        let step = [Step::Remove { what: "the program", path: path.clone() }];
        let nothing = |_: &str, _: &[String]| Err(String::new());
        // with no patience it is reported as not removed, as it was
        let let_go = hold(&path);
        let (said, failed) = carry_out(&step, &nothing, Duration::ZERO);
        assert!(failed && said[0].starts_with("Couldn't remove the program"), "{said:?}");
        // one that never lets go is given up on after the patience
        let began = Instant::now();
        let (_, failed) = carry_out(&step, &nothing, Duration::from_millis(300));
        assert!(failed && began.elapsed() >= Duration::from_millis(300) && began.elapsed() < Duration::from_secs(2));
        // with it, the file goes once it is let go, well inside the two seconds
        let began = Instant::now();
        let letting_go = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(350));
            let_go();
        });
        let (said, failed) = carry_out(&step, &nothing, WINDOWS_PATIENCE);
        let took = began.elapsed();
        letting_go.join().unwrap();
        assert_eq!((said, failed), (vec![format!("Removed the program: {}", path.display())], false));
        assert!(!path.exists() && took < Duration::from_millis(1500), "{took:?}");
        // and a missing file is not waited for (a wait would show every time, a busy computer doesn't)
        let at_once = (0..20).any(|_| {
            let began = Instant::now();
            assert_eq!(carry_out(&step, &nothing, WINDOWS_PATIENCE), (vec![], false));
            began.elapsed() < Duration::from_millis(100)
        });
        assert!(at_once);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn older_copies_of_the_program_are_found_beside_it() {
        let dir = crate::testdir::path("sb-node-old");
        std::fs::create_dir_all(&dir).unwrap();
        for n in [
            "switchboard-node.exe",
            "switchboard-node.812.old",
            "Switchboard-Node.9.OLD",
            "switchboard-node.notes.old",
            "switchboard-node..old",
            "switchboard.ps1",
            "x.old",
        ] {
            std::fs::write(dir.join(n), "").unwrap();
        }
        let mut names: Vec<String> = old_programs(&dir.join("switchboard-node.exe"))
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_lowercase())
            .collect();
        names.sort();
        assert_eq!(names, ["switchboard-node.812.old", "switchboard-node.9.old"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
