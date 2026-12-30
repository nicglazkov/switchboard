//! The Linux user service, and what a restart of it leaves running.
//!
//! Chats can live in this service's group: the first tmux or Claude background service on a computer is started by
//! the first request that needs one. systemd's default (`KillMode=control-group`) ends that whole group whenever
//! this program stops, so one update ended every chat. With `KillMode=process` only this program is stopped, and
//! with `OOMPolicy=continue` a build in a chat that used too much memory doesn't take the service down with it.
//!
//! What should end with this program then has to end by itself: terminals hang up when their other end closes, and
//! a request that is still running is looked for by the next start (`leftover_requests`), and so is a program that was
//! packing the home computer's state or starting its parts (`Step`).

use std::path::{Path, PathBuf};

pub const KEEPS_CHATS: [(&str, &str); 2] = [("KillMode", "process"), ("OOMPolicy", "continue")];

pub fn path(home: &Path) -> PathBuf {
    home.join(".config/systemd/user/switchboard-node.service")
}

/// The unit with the lines above added where they are missing. None when there is nothing to add, or when this
/// isn't a service's text.
pub fn with_missing_lines(text: &str) -> Option<String> {
    let (mut inside, mut has) = (false, [false; 2]);
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == "[Service]";
        } else if inside && let Some((key, _)) = line.split_once('=') {
            for (i, (k, _)) in KEEPS_CHATS.iter().enumerate() {
                has[i] |= key.trim() == *k;
            }
        }
    }
    let add: String =
        KEEPS_CHATS.iter().zip(has).filter(|(_, has)| !has).map(|((k, v), _)| format!("{k}={v}\n")).collect();
    if add.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut added = false;
    for line in text.split_inclusive('\n') {
        out.push_str(line);
        if !added && line.trim() == "[Service]" {
            if !line.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&add);
            added = true;
        }
    }
    added.then_some(out)
}

/// `systemctl --user` with these arguments: what it printed.
pub type Ctl<'a> = &'a dyn Fn(&[&str]) -> Result<String, String>;

/// The service as systemd has it now. The file can say something else: one that wasn't read yet, or another file
/// beside it that changes it.
#[derive(Debug, PartialEq, Eq)]
pub struct Loaded {
    kill_mode: String,
    /// The process systemd runs as the service, 0 when it doesn't run.
    pub main_pid: u32,
    /// The unit's own file and the ones beside it that change it.
    file: String,
    drop_ins: String,
}

pub fn loaded(ctl: Ctl) -> Result<Loaded, String> {
    let what = ["KillMode", "MainPID", "FragmentPath", "DropInPaths"].map(|p| ["-p", p]).concat();
    let out = ctl(&[&["show", "switchboard-node"], &what[..]].concat())?;
    let get = |key: &str| out.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('=')).map(str::to_string);
    match (get("KillMode"), get("MainPID").and_then(|p| p.parse().ok())) {
        (Some(kill_mode), Some(main_pid)) if !kill_mode.is_empty() => {
            let path = |key| get(key).unwrap_or_default();
            Ok(Loaded { kill_mode, main_pid, file: path("FragmentPath"), drop_ins: path("DropInPaths") })
        }
        _ => Err("systemctl didn't say how the service stops".into()),
    }
}

impl Loaded {
    /// Why stopping the service now would end the chats in it. None when it wouldn't.
    pub fn ends_chats(&self) -> Option<String> {
        if self.main_pid == 0 || matches!(self.kill_mode.as_str(), "process" | "none") {
            return None;
        }
        let from = if self.drop_ins.is_empty() { &self.file } else { &self.drop_ins };
        let from = if from.is_empty() { String::new() } else { format!(", see {from}") };
        Some(format!("its KillMode is {}{from}", self.kill_mode))
    }
}

/// Makes the service safe to stop: adds the lines a unit from an earlier version lacks, and has systemd read the file
/// when what it has would end chats, all without a restart. True when it changed something. When systemd can't be
/// told, the file is put back as it was.
///
/// Without the file there is nothing to mend, and systemd may still run the service: only what it says counts then. It
/// isn't told to read again, because it would forget the lines the service was started with.
pub fn keep_chats(unit: &Path, ctl: Ctl) -> Result<bool, String> {
    let Ok(old) = std::fs::read_to_string(unit) else {
        return match loaded(ctl).ok().and_then(|l| l.ends_chats()) {
            Some(why) => Err(why),
            None => Ok(false),
        };
    };
    let reload = || ctl(&["daemon-reload"]).map(|_| ());
    let mut changed = false;
    if let Some(new) = with_missing_lines(&old) {
        write_and_read(unit, &old, &new, &reload)?;
        changed = true;
    }
    if loaded(ctl)?.ends_chats().is_none() {
        return Ok(changed);
    }
    if !changed {
        reload()?;
    }
    match loaded(ctl)?.ends_chats() {
        Some(why) => Err(why),
        None => Ok(true),
    }
}

fn write_and_read(unit: &Path, old: &str, new: &str, reload: &dyn Fn() -> Result<(), String>) -> Result<(), String> {
    let put = |text: &str| {
        let tmp = unit.with_extension("service.new");
        std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, unit)).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    };
    put(new).map_err(|e| format!("couldn't write {} ({e})", unit.display()))?;
    if let Err(e) = reload() {
        let _ = put(old);
        return Err(e);
    }
    Ok(())
}

/// A process and when it started, so that a number used again is not taken for the same one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Left {
    pub pid: u32,
    started: String,
}

/// The parent and the start time in /proc/<pid>/stat. The name in it can hold spaces and brackets.
fn parent_and_start(stat: &str) -> Option<(u32, String)> {
    let mut rest = stat.rsplit_once(')')?.1.split_whitespace();
    let parent = rest.nth(1)?.parse().ok()?;
    Some((parent, rest.nth(17)?.to_string()))
}

/// The service cgroup and parent PID of a running service process, from `/proc/<pid>`.
pub fn service_context(proc: &Path, pid: u32) -> Option<(String, u32)> {
    let read = |what: &str| std::fs::read_to_string(proc.join(pid.to_string()).join(what)).ok();
    let group = read("cgroup").filter(|g| g.trim_end().ends_with(".service"))?;
    let (parent, _) = parent_and_start(&read("stat")?)?;
    Some((group, parent))
}

fn request_commands(python: &str, sb: &str) -> [String; 2] {
    let boot = crate::link::RPC_BOOT;
    [format!("{python}\0{sb}\0rpc\0"), format!("{python}\0-I\0-c\0{boot}\0{sb}\0rpc\0")]
}

/// Requests (`sb.py rpc`) in `group` whose parent is `parent` (and not `skip`).
pub fn requests_in(proc: &Path, group: &str, parent: u32, skip: u32, python: &str, sb: &str) -> Vec<Left> {
    let read = |pid: u32, what: &str| std::fs::read_to_string(proc.join(pid.to_string()).join(what)).ok();
    let asked = request_commands(python, sb);
    let mut out: Vec<Left> = std::fs::read_dir(proc)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(|&pid| pid != skip && read(pid, "cmdline").is_some_and(|cmd| asked.contains(&cmd)))
        .filter(|&pid| read(pid, "cgroup").as_deref() == Some(group))
        .filter_map(|pid| {
            let (p, started) = parent_and_start(&read(pid, "stat")?)?;
            (p == parent).then_some(Left { pid, started })
        })
        .collect();
    out.sort_by_key(|l| l.pid);
    out
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn is_reaper(proc: &Path, pid: u32) -> bool {
    if pid == 1 {
        return true;
    }
    let Ok(cmd) = std::fs::read_to_string(proc.join(pid.to_string()).join("cmdline")) else { return false };
    let mut parts = cmd.split('\0').filter(|s| !s.is_empty());
    let first = parts.next().unwrap_or_default();
    let is_systemd = first == "systemd" || first.ends_with("/systemd");
    is_systemd && parts.any(|a| a == "--user")
}

/// Orphaned requests (`sb.py rpc`) left in `service` after the service already exited, reparented to systemd --user
/// (or PID 1). Never matches a chat, tmux, Claude's background service, or an `sb.py` run under a shell.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn orphaned_service_requests(proc: &Path, service: &str, python: &str, sb: &str) -> Vec<Left> {
    let read = |pid: u32, what: &str| std::fs::read_to_string(proc.join(pid.to_string()).join(what)).ok();
    let asked = request_commands(python, sb);
    let suffix = format!("/{service}");
    let mut out: Vec<Left> = std::fs::read_dir(proc)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(|&pid| read(pid, "cmdline").is_some_and(|cmd| asked.contains(&cmd)))
        .filter(|&pid| read(pid, "cgroup").is_some_and(|g| g.trim_end().ends_with(&suffix)))
        .filter_map(|pid| {
            let (p, started) = parent_and_start(&read(pid, "stat")?)?;
            is_reaper(proc, p).then_some(Left { pid, started })
        })
        .collect();
    out.sort_by_key(|l| l.pid);
    out
}

/// Requests (`sb.py rpc`) an earlier run of this service left behind when it crashed: in this service's group, run
/// exactly as this program runs them, and handed over to the parent of this program. Empty outside a service. A chat,
/// tmux, or an `sb.py` somebody runs in a chat never matches.
pub fn leftover_requests(proc: &Path, me: u32, python: &str, sb: &str) -> Vec<Left> {
    let Some((group, parent)) = service_context(proc, me) else { return vec![] };
    requests_in(proc, &group, parent, me, python, sb)
}

const STEP: &str = "home-step.";

/// A program that packs or unpacks the home computer's state, or starts and stops its parts, while it runs: its
/// number and start time and ours, in a file in `dir`. A run that ends without getting to `drop` leaves the file, and
/// the next one knows from it exactly which program is left, whatever that one started meanwhile. Linux only:
/// elsewhere the system still ends them with this program, or never did.
pub struct Step(Option<PathBuf>);

impl Step {
    pub fn new(dir: &Path, child: Option<u32>) -> Step {
        if !cfg!(target_os = "linux") {
            return Step(None);
        }
        Step::write(Path::new("/proc"), dir, std::process::id(), child)
    }

    fn write(proc: &Path, dir: &Path, me: u32, child: Option<u32>) -> Step {
        let Some(child) = child else { return Step(None) };
        let (Some(c), Some(m)) = (started(proc, child), started(proc, me)) else { return Step(None) };
        let file = dir.join(format!("{STEP}{child}"));
        let text = format!("{child} {c} {me} {m} {}\n", boot(proc));
        Step(std::fs::write(&file, text).is_ok().then_some(file))
    }
}

impl Drop for Step {
    fn drop(&mut self) {
        if let Some(f) = &self.0 {
            let _ = std::fs::remove_file(f);
        }
    }
}

fn started(proc: &Path, pid: u32) -> Option<String> {
    Some(parent_and_start(&std::fs::read_to_string(proc.join(pid.to_string()).join("stat")).ok()?)?.1)
}

/// Another start of the computer can use the same numbers again.
fn boot(proc: &Path) -> String {
    let id = std::fs::read_to_string(proc.join("sys/kernel/random/boot_id")).unwrap_or_default();
    if id.trim().is_empty() { "-".into() } else { id.trim().into() }
}

/// What `Step` files say is still running although the run that started it is gone. Files with nothing behind them
/// are removed.
pub fn steps_left(proc: &Path, dir: &Path) -> Vec<Left> {
    let now = boot(proc);
    if now == "-" {
        return vec![];
    }
    let mut out = vec![];
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = f.file_name();
        let Some(number) = name.to_str().and_then(|s| s.strip_prefix(STEP)) else { continue };
        if number.parse::<u32>().is_err() || !f.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(f.path()) else { continue };
        let w: Vec<&str> = text.split_whitespace().collect();
        let same = |pid: &str, at: &str| {
            let id = pid.parse().ok()?;
            match started(proc, id) {
                Some(start) => Some(start == at),
                None if matches!(proc.join(id.to_string()).try_exists(), Ok(false)) => Some(false),
                None => None,
            }
        };
        if let [pid, at, by, by_at, boot] = w[..]
            && pid == number
            && boot == now
        {
            match same(pid, at) {
                None => continue,
                Some(true) => {
                    if same(by, by_at) == Some(false) {
                        out.push(Left { pid: pid.parse().unwrap_or_default(), started: at.into() });
                    }
                    continue;
                }
                Some(false) => {}
            }
        }
        let _ = std::fs::remove_file(f.path());
    }
    out.sort_by_key(|l| l.pid);
    out
}

/// After a Linux uninstall stops the service, wait up to `grace` for any leftover requests (`sb.py rpc`) or home
/// steps (`home-step.*`) to finish on their own, end any that still hang, and remove leftover `home-step.*` files.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[allow(clippy::too_many_arguments)] // (each one is a part of the system that a test replaces)
pub fn end_after_uninstall(
    proc: &Path,
    dir: &Path,
    service_ctx: Option<&(String, u32)>,
    python: &str,
    sb: &str,
    grace: std::time::Duration,
    mut wait: impl FnMut(std::time::Duration),
    mut kill: impl FnMut(u32),
) {
    let reqs = || match service_ctx {
        Some((group, parent)) => requests_in(proc, group, *parent, 0, python, sb),
        None => orphaned_service_requests(proc, "switchboard-node.service", python, sb),
    };
    let before_reqs = reqs();
    let before_steps = steps_left(proc, dir);
    if !before_reqs.is_empty() || !before_steps.is_empty() {
        let step = std::time::Duration::from_millis(200);
        let mut waited = std::time::Duration::ZERO;
        while waited < grace {
            let cur_reqs = reqs();
            let cur_steps = steps_left(proc, dir);
            let still_req = cur_reqs.iter().any(|l| before_reqs.contains(l));
            let still_step = cur_steps.iter().any(|l| before_steps.contains(l));
            if !still_req && !still_step {
                break;
            }
            let slice = step.min(grace - waited);
            wait(slice);
            waited += slice;
        }
        for l in reqs().iter().filter(|l| before_reqs.contains(l)) {
            kill(l.pid);
        }
        for l in steps_left(proc, dir).iter().filter(|l| before_steps.contains(l)) {
            kill(l.pid);
            let _ = std::fs::remove_file(dir.join(format!("{STEP}{}", l.pid)));
        }
    }
    // Remove any dead or stale home-step.* files so none stays after uninstall.
    let _ = steps_left(proc, dir);
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "[Unit]\nDescription=Switchboard node (links this machine to the hub)\n\
                       After=network-online.target\n\n[Service]\nExecStart=\"/home/you/.local/bin/switchboard-node\" run\n\
                       Restart=always\nRestartSec=5\n\n[Install]\nWantedBy=default.target\n";

    fn scratch(tag: &str) -> PathBuf {
        let d = crate::testdir::path(&format!("sbnode-unit-{tag}"));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_unit_from_an_earlier_version_gets_both_lines_and_keeps_the_rest() {
        let new = with_missing_lines(OLD).unwrap();
        assert!(new.contains("[Service]\nKillMode=process\nOOMPolicy=continue\nExecStart="), "{new}");
        assert_eq!(new.replace("KillMode=process\nOOMPolicy=continue\n", ""), OLD);
        assert_eq!(with_missing_lines(&new), None, "once is enough");
        // only what is missing, and only what is in the service's own part counts
        let half = OLD.replace("Restart=always", "KillMode = mixed\nRestart=always");
        let new = with_missing_lines(&half).unwrap();
        assert!(new.contains("KillMode = mixed") && !new.contains("KillMode=process"), "{new}");
        assert!(new.contains("[Service]\nOOMPolicy=continue\n"), "{new}");
        assert!(with_missing_lines(&OLD.replace("[Unit]\n", "[Unit]\nKillMode=process\n")).is_some());
        assert_eq!(with_missing_lines("x"), None);
    }

    #[test]
    fn a_unit_systemd_did_not_read_is_put_back() {
        let d = scratch("reload");
        let unit = d.join("switchboard-node.service");
        assert_eq!(keep_chats(&unit, &|_| Err("no bus".into())), Ok(false), "no unit, no systemd");
        std::fs::write(&unit, OLD).unwrap();
        assert_eq!(keep_chats(&unit, &|_| Err("no bus".into())), Err("no bus".into()));
        assert_eq!(std::fs::read_to_string(&unit).unwrap(), OLD);
        let sys = Systemd::new(&unit);
        assert_eq!(keep_chats(&unit, &|a| sys.ctl(a)), Ok(true));
        assert_eq!(keep_chats(&unit, &|a| sys.ctl(a)), Ok(false));
        assert_eq!(sys.reloads.get(), 1, "read once");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1, "no work file stays");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// systemd as far as this goes: it knows what was in the file at the last reload, and a drop-in beside it.
    struct Systemd<'a> {
        unit: &'a Path,
        read: std::cell::RefCell<String>,
        drop_in: std::cell::Cell<bool>,
        reloads: std::cell::Cell<u32>,
    }

    impl Systemd<'_> {
        fn new(unit: &Path) -> Systemd<'_> {
            Systemd { unit, read: OLD.to_string().into(), drop_in: false.into(), reloads: 0.into() }
        }

        fn ctl(&self, args: &[&str]) -> Result<String, String> {
            if args == ["daemon-reload"] {
                self.reloads.set(self.reloads.get() + 1);
                *self.read.borrow_mut() = std::fs::read_to_string(self.unit).unwrap();
                return Ok(String::new());
            }
            assert_eq!(args[0], "show");
            let safe = self.read.borrow().contains("KillMode=process") && !self.drop_in.get();
            let mode = if safe { "process" } else { "control-group" };
            let from = if self.drop_in.get() { "/h/mine.conf" } else { "" };
            Ok(format!("KillMode={mode}\nMainPID=77\nDropInPaths={from}"))
        }
    }

    #[test]
    fn what_systemd_has_counts_and_not_what_the_file_says() {
        let d = scratch("unread");
        let unit = d.join("switchboard-node.service");
        // an install wrote the new file and couldn't have it read
        std::fs::write(&unit, with_missing_lines(OLD).unwrap()).unwrap();
        let sys = Systemd::new(&unit);
        assert!(loaded(&|a| sys.ctl(a)).unwrap().ends_chats().is_some());
        let refuses = |a: &[&str]| if a == ["daemon-reload"] { Err("no bus".into()) } else { sys.ctl(a) };
        assert_eq!(keep_chats(&unit, &refuses), Err("no bus".into()));
        assert_eq!(keep_chats(&unit, &|a| sys.ctl(a)), Ok(true));
        assert_eq!(loaded(&|a| sys.ctl(a)).unwrap().ends_chats(), None);
        // somebody's own file beside it says otherwise: nothing here can mend that, so it is said
        sys.drop_in.set(true);
        let why = "its KillMode is control-group, see /h/mine.conf";
        assert_eq!(keep_chats(&unit, &|a| sys.ctl(a)), Err(why.into()));
        // the file is gone and the service still runs: systemd is asked all the same, and reads nothing again
        std::fs::remove_file(&unit).unwrap();
        let reloads = sys.reloads.get();
        assert_eq!(keep_chats(&unit, &|a| sys.ctl(a)), Err(why.into()));
        sys.drop_in.set(false);
        assert_eq!(keep_chats(&unit, &|a| sys.ctl(a)), Ok(false));
        assert_eq!(sys.reloads.get(), reloads);
        // the unit itself is named when nothing is beside it
        let own =
            loaded(&|_| Ok("KillMode=mixed\nMainPID=7\nFragmentPath=/h/own.service\nDropInPaths=\n".into())).unwrap();
        assert_eq!(own.ends_chats().unwrap(), "its KillMode is mixed, see /h/own.service");
        // a service that doesn't run has nothing to stop, and no answer is not a yes
        let off = loaded(&|_| Ok("KillMode=control-group\nMainPID=0\n".into())).unwrap();
        assert_eq!(off.ends_chats(), None);
        assert!(loaded(&|_| Ok(String::new())).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_home_step_is_left_only_when_its_own_run_is_gone() {
        let d = scratch("steps");
        let (proc, dir) = (d.join("proc"), d.join("config"));
        std::fs::create_dir_all(&dir).unwrap();
        let put = |pid: u32, at: u32| {
            std::fs::create_dir_all(proc.join(pid.to_string())).unwrap();
            let zeros = "0 ".repeat(17);
            std::fs::write(proc.join(pid.to_string()).join("stat"), format!("{pid} (a) S 1 {zeros}{at} 0\n")).unwrap();
        };
        let boot = |id: &str| {
            std::fs::create_dir_all(proc.join("sys/kernel/random")).unwrap();
            std::fs::write(proc.join("sys/kernel/random/boot_id"), id).unwrap();
        };
        let files = || std::fs::read_dir(&dir).unwrap().count();
        boot("one\n");
        put(10, 100);
        put(20, 200);
        drop(Step::write(&proc, &dir, 10, Some(20)));
        assert_eq!(files(), 0, "it ended the usual way");
        std::mem::forget(Step::write(&proc, &dir, 10, Some(20)));
        assert_eq!((steps_left(&proc, &dir), files()), (vec![], 1), "the run that started it is still there");
        for pid in [10, 20] {
            std::fs::write(proc.join(pid.to_string()).join("stat"), "incomplete").unwrap();
            assert_eq!((steps_left(&proc, &dir), files()), (vec![], 1), "unknown process {pid}");
            put(pid, pid * 10);
        }
        boot("");
        assert_eq!((steps_left(&proc, &dir), files()), (vec![], 1), "unknown boot");
        boot("one");
        std::fs::remove_dir_all(proc.join("10")).unwrap();
        assert_eq!(steps_left(&proc, &dir), [Left { pid: 20, started: "200".into() }]);
        put(10, 999); // the number of that run, used again
        assert_eq!(steps_left(&proc, &dir).len(), 1);
        boot("two\n");
        assert_eq!((steps_left(&proc, &dir), files()), (vec![], 0), "from before a restart of the computer");
        std::mem::forget(Step::write(&proc, &dir, 10, Some(20)));
        put(20, 201);
        assert_eq!((steps_left(&proc, &dir), files()), (vec![], 0), "another program has the number now");
        std::fs::write(dir.join("home-step.5"), "x").unwrap();
        assert_eq!((steps_left(&proc, &dir), files()), (vec![], 0));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_requests_an_earlier_run_left_are_found() {
        let d = scratch("proc");
        let put = |pid: u32, parent: u32, group: &str, argv: &[&str]| {
            let p = d.join(pid.to_string());
            std::fs::create_dir_all(&p).unwrap();
            let zeros = "0 ".repeat(17);
            std::fs::write(p.join("stat"), format!("{pid} (a) b) S {parent} {zeros}{pid}77 0 0\n")).unwrap();
            std::fs::write(p.join("cgroup"), format!("0::/user.slice/{group}\n")).unwrap();
            std::fs::write(p.join("cmdline"), argv.iter().map(|a| format!("{a}\0")).collect::<String>()).unwrap();
        };
        let rpc = ["python3", "/h/sb.py", "rpc"];
        let cached = ["python3", "-I", "-c", crate::link::RPC_BOOT, "/h/sb.py", "rpc"];
        put(100, 9, "node.service", &["/h/switchboard-node", "run"]);
        put(101, 9, "node.service", &rpc); // left by the run before
        put(102, 100, "node.service", &rpc); // this run's own
        put(103, 9, "session-3.scope", &rpc); // over ssh
        put(104, 50, "node.service", &rpc); // somebody's, in a chat
        put(105, 9, "node.service", &["tmux", "new-session"]);
        put(106, 9, "node.service", &["python3", "/h/sb.py", "launcher"]);
        put(107, 9, "node.service", &cached);
        put(108, 9, "node.service", &["python3", "-I", "-c", "other", "/h/sb.py", "rpc"]);
        std::fs::create_dir_all(d.join("self")).unwrap();
        let found = leftover_requests(&d, 100, "python3", "/h/sb.py");
        assert_eq!(found, [Left { pid: 101, started: "10177".into() }, Left { pid: 107, started: "10777".into() }]);
        put(100, 9, "session-3.scope", &["/h/switchboard-node", "run"]);
        assert_eq!(leftover_requests(&d, 100, "python3", "/h/sb.py"), [], "not run by a service");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn uninstall_ends_hanging_requests_and_home_steps_and_removes_step_files() {
        let d = scratch("uninstall-leftovers");
        let (proc, dir) = (d.join("proc"), d.join("config"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(proc.join("sys/kernel/random")).unwrap();
        std::fs::write(proc.join("sys/kernel/random/boot_id"), "boot-1\n").unwrap();
        let put = |pid: u32, parent: u32, group: &str, argv: &[&str]| {
            let p = proc.join(pid.to_string());
            std::fs::create_dir_all(&p).unwrap();
            let zeros = "0 ".repeat(17);
            std::fs::write(p.join("stat"), format!("{pid} (a) S {parent} {zeros}{pid}00 0\n")).unwrap();
            std::fs::write(p.join("cgroup"), format!("0::/user.slice/{group}\n")).unwrap();
            std::fs::write(p.join("cmdline"), argv.iter().map(|a| format!("{a}\0")).collect::<String>()).unwrap();
        };
        let rpc = ["python3", "/h/sb.py", "rpc"];
        let cached = ["python3", "-I", "-c", crate::link::RPC_BOOT, "/h/sb.py", "rpc"];
        put(9, 1, "init.scope", &["/lib/systemd/systemd", "--user"]);
        put(10, 9, "switchboard-node.service", &["/h/switchboard-node", "run"]);
        put(20, 9, "switchboard-node.service", &["tar", "-cf", "state.tar"]); // hanging home step
        put(21, 9, "switchboard-node.service", &cached); // hanging request
        put(22, 9, "switchboard-node.service", &rpc); // request that finishes in time
        put(23, 50, "switchboard-node.service", &rpc); // user's sb.py in a chat
        put(24, 9, "switchboard-node.service", &["tmux", "new-session"]);
        put(25, 9, "switchboard-node.service", &["claude", "--daemon"]);
        std::mem::forget(Step::write(&proc, &dir, 10, Some(20)));
        std::fs::write(dir.join("home-step.999"), "999 1 10 1000 boot-1\n").unwrap(); // stale step file

        let notes = dir.join("home-step.notes");
        std::fs::write(&notes, "25 2500 10 1000 boot-1\n").unwrap();
        let ctx = service_context(&proc, 10).unwrap();
        // Service stops: pid 10 is gone.
        std::fs::remove_dir_all(proc.join("10")).unwrap();
        let mut killed = vec![];
        let mut ticks = 0;
        end_after_uninstall(
            &proc,
            &dir,
            Some(&ctx),
            "python3",
            "/h/sb.py",
            std::time::Duration::from_millis(400),
            |_| {
                ticks += 1;
                if ticks == 1 {
                    let _ = std::fs::remove_dir_all(proc.join("22")); // finishes on its own
                }
            },
            |pid| killed.push(pid),
        );
        killed.sort();
        assert_eq!(killed, vec![20, 21], "only hanging home step and hanging rpc request are killed");
        assert!(notes.exists(), "leave unrelated files alone");
        std::fs::remove_file(notes).unwrap();
        let left_files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
        assert!(left_files.is_empty(), "no home-step.* file stays: {left_files:?}");

        // Also works without service_ctx (when the service had already stopped before uninstall ran).
        let mut killed2 = vec![];
        end_after_uninstall(
            &proc,
            &dir,
            None,
            "python3",
            "/h/sb.py",
            std::time::Duration::from_millis(10),
            |_| {},
            |pid| killed2.push(pid),
        );
        assert_eq!(killed2, vec![21], "orphaned request under systemd --user is still found, never chat/tmux/claude");
        let _ = std::fs::remove_dir_all(&d);
    }
}
