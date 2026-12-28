//! Windows: an older switchboard-node that an update left running.
//!
//! An update there renames the program that runs and starts the new one, and the old one is to leave by itself
//! (`Own::superseded`). One that doesn't is stopped here, by the new one, once that has worked for a while. Only a
//! process that is certainly such a leftover is touched:
//!   - this user runs it;
//!   - it was started as the installed switchboard-node.exe, with `run`;
//!   - its file is still in the install folder, under another name. Windows says a program's name now as well as the
//!     one it was started by, so it doesn't matter what the file was renamed to, or by whom;
//!   - no program runs under it: an open terminal or a request that isn't finished. Chats run apart from it.
//!
//! One that still has this computer's key is left alone too: keys.rs hands that over.

use std::path::Path;
#[cfg(any(windows, test))]
use std::path::PathBuf;

/// What Windows says about one process.
#[cfg(any(windows, test))]
#[derive(Debug, Clone)]
struct Proc {
    same_user: bool,
    /// The file name it was started by.
    started_as: String,
    /// Where its file is now.
    file: PathBuf,
    command: String,
    /// The programs it started that still run.
    children: Vec<String>,
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(any(windows, test))]
impl Proc {
    /// True for one an update left, where `installed` is the file of the node that runs now.
    fn left_by_update(&self, installed: &Path) -> bool {
        let dir = |p: &Path| p.parent().map(|d| d.to_string_lossy().into_owned()).filter(|d| !d.is_empty());
        let here = dir(&self.file).zip(dir(installed)).is_some_and(|(a, b)| same(&a, &b));
        self.same_user
            && here
            && same(&self.started_as, &name(installed))
            && !same(&name(&self.file), &name(installed))
            && self.command.split_whitespace().last() == Some("run")
    }

    /// Whether something runs through it. (conhost.exe is its own console.)
    fn busy(&self) -> bool {
        self.children.iter().any(|c| !same(c, "conhost.exe"))
    }
}

/// Whether the file of this process has another name now than when it started. Never off Windows.
pub fn renamed(started: &Path) -> bool {
    #[cfg(windows)]
    let now = win::own_file();
    #[cfg(not(windows))]
    let now = None::<std::path::PathBuf>;
    now.is_some_and(|f| !same(&name(&f), &name(started)))
}

/// Looks once a minute, while `works` says that this node does its job, and stops what an update left.
#[cfg(windows)]
pub async fn watch(installed: PathBuf, works: impl Fn() -> bool) {
    let mut steady = 0;
    let mut said = std::collections::HashSet::new();
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        steady = if works() { (steady + 1).min(2) } else { 0 };
        if steady < 2 {
            continue;
        }
        let at = installed.clone();
        let found = tokio::task::spawn_blocking(move || win::stop_older(&at)).await.unwrap_or_default();
        keep_current(&mut said, &found);
        for (pid, done) in found {
            if said.insert((pid, done)) {
                crate::link::log(match done {
                    Done::Stopped => format!("stopped an older switchboard-node that an update had left ({pid})"),
                    Done::Busy => {
                        format!("an older switchboard-node ({pid}) still has something open; it stays for now")
                    }
                    Done::Failed => format!("couldn't stop an older switchboard-node ({pid})"),
                });
            }
        }
    }
}

#[cfg(any(windows, test))]
fn keep_current(said: &mut std::collections::HashSet<(u32, Done)>, found: &[(u32, Done)]) {
    said.retain(|entry| found.contains(entry));
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Done {
    Stopped,
    Busy,
    Failed,
}

#[cfg(windows)]
mod win {
    use super::{Done, Proc, name, same};
    use std::path::{Path, PathBuf};
    use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessCommandLineInformation};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, UNICODE_STRING};
    use windows_sys::Win32::Security::{EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
        QueryFullProcessImageNameW, TerminateProcess,
    };

    struct Handle(HANDLE);

    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    /// Where the file of a process is now.
    fn file_of(process: HANDLE) -> Option<PathBuf> {
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len) } != 0;
        ok.then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
    }

    pub fn own_file() -> Option<PathBuf> {
        file_of(unsafe { GetCurrentProcess() })
    }

    fn command_of(process: HANDLE) -> Option<String> {
        // (u64s, so that the UNICODE_STRING at the start is aligned; its text comes right after it)
        let mut buf = vec![0u64; 8200];
        let size = (buf.len() * 8) as u32;
        let mut len = 0;
        let to = buf.as_mut_ptr().cast();
        if unsafe { NtQueryInformationProcess(process, ProcessCommandLineInformation, to, size, &mut len) } != 0 {
            return None;
        }
        let s = unsafe { &*buf.as_ptr().cast::<UNICODE_STRING>() };
        if s.Buffer.is_null() {
            return None;
        }
        Some(String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(s.Buffer, s.Length as usize / 2) }))
    }

    /// The user a process runs as (a TOKEN_USER, with the id it points at behind it).
    fn user_of(process: HANDLE) -> Option<Vec<u64>> {
        let mut token: HANDLE = std::ptr::null_mut();
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return None;
        }
        let token = Handle(token);
        let mut buf = vec![0u64; 32];
        let mut len = 0;
        let size = (buf.len() * 8) as u32;
        let ok = unsafe { GetTokenInformation(token.0, TokenUser, buf.as_mut_ptr().cast(), size, &mut len) } != 0;
        ok.then_some(buf)
    }

    fn same_user(a: HANDLE, b: HANDLE) -> bool {
        let (Some(a), Some(b)) = (user_of(a), user_of(b)) else { return false };
        let sid = |u: &Vec<u64>| unsafe { (*u.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        unsafe { EqualSid(sid(&a), sid(&b)) != 0 }
    }

    /// Every process: its number, its parent's, and the file name it was started by.
    fn all() -> Vec<(u32, u32, String)> {
        let mut out = vec![];
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap == INVALID_HANDLE_VALUE {
            return out;
        }
        let snap = Handle(snap);
        let mut e: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = unsafe { Process32FirstW(snap.0, &mut e) } != 0;
        while more {
            let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            out.push((e.th32ProcessID, e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..n])));
            more = unsafe { Process32NextW(snap.0, &mut e) } != 0;
        }
        out
    }

    /// Stops what an update left beside the node installed at `installed`.
    pub fn stop_older(installed: &Path) -> Vec<(u32, Done)> {
        let all = all();
        let mut out = vec![];
        for (pid, _, started_as) in all.iter().filter(|p| p.0 != std::process::id() && same(&p.2, &name(installed))) {
            // (what is looked at and what is stopped is one process: its number can't pass to another one meanwhile)
            let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE, 0, *pid) };
            if h.is_null() {
                continue; // another user's, or gone
            }
            let h = Handle(h);
            let (Some(file), Some(command)) = (file_of(h.0), command_of(h.0)) else { continue };
            let children = all.iter().filter(|c| c.1 == *pid).map(|c| c.2.clone()).collect();
            let same_user = same_user(h.0, unsafe { GetCurrentProcess() });
            let p = Proc { same_user, started_as: started_as.clone(), file, command, children };
            if !p.left_by_update(installed) {
                continue;
            }
            out.push((
                *pid,
                match p.busy() {
                    true => Done::Busy,
                    false if unsafe { TerminateProcess(h.0, 0) } != 0 => Done::Stopped,
                    false => Done::Failed,
                },
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_updates_leave_no_log_keys() {
        let mut said = std::collections::HashSet::from([(1, Done::Stopped), (2, Done::Busy), (3, Done::Failed)]);
        keep_current(&mut said, &[(2, Done::Busy)]);
        assert_eq!(said, std::collections::HashSet::from([(2, Done::Busy)]));
        keep_current(&mut said, &[]);
        assert!(said.is_empty());
    }

    #[test]
    fn only_a_node_an_update_left_counts() {
        let dir = Path::new(if cfg!(windows) { r"C:\Users\you\AppData\Local\Switchboard" } else { "/opt/sb" });
        let installed = dir.join("switchboard-node.exe");
        let left = Proc {
            same_user: true,
            started_as: "switchboard-node.exe".into(),
            file: dir.join("switchboard-node.before-0923.exe"),
            command: format!("\"{}\" run", installed.display()),
            children: vec!["conhost.exe".into()],
        };
        assert!(left.left_by_update(&installed) && !left.busy());
        for file in ["switchboard-node.4242.old", "Kept.exe"] {
            assert!(Proc { file: dir.join(file), ..left.clone() }.left_by_update(&installed), "{file}");
        }
        for (why, p) in [
            ("another user's", Proc { same_user: false, ..left.clone() }),
            ("the one that is installed", Proc { file: dir.join("Switchboard-Node.exe"), ..left.clone() }),
            ("another folder", Proc { file: dir.join("app").join("switchboard-node.1.old"), ..left.clone() }),
            ("no folder", Proc { file: "switchboard-node.1.old".into(), ..left.clone() }),
            ("another program", Proc { started_as: "python.exe".into(), ..left.clone() }),
            (
                "a copy started by its own name",
                Proc { started_as: "switchboard-node.before-0923.exe".into(), ..left.clone() },
            ),
            ("one that pairs", Proc { command: "switchboard-node.exe pair ABCD-EFGH".into(), ..left.clone() }),
            ("no command", Proc { command: String::new(), ..left.clone() }),
        ] {
            assert!(!p.left_by_update(&installed), "{why}");
        }
        for child in ["claude.exe", "python.exe"] {
            assert!(Proc { children: vec!["conhost.exe".into(), child.into()], ..left.clone() }.busy(), "{child}");
        }
    }

    /// Not a test: what the copies of this program do in the one below.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn stays_up() {
        let child = std::env::var("SB_TEST_CHILD").is_ok().then(|| {
            std::process::Command::new("ping")
                .args(["-n", "60", "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .spawn()
        });
        std::thread::sleep(std::time::Duration::from_secs(60));
        drop(child);
    }

    /// Real processes: this test program, copied under made-up names into a folder of its own.
    #[cfg(windows)]
    #[test]
    fn a_renamed_copy_is_stopped_and_nothing_else() {
        use std::os::windows::process::CommandExt;
        use std::process::{Child, Command, Stdio};
        struct Stop(Vec<Child>, PathBuf);
        impl Drop for Stop {
            fn drop(&mut self) {
                for c in &mut self.0 {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                for _ in 0..20 {
                    if std::fs::remove_dir_all(&self.1).is_ok() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
        }
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("sb-older-{}", std::process::id()));
        // (canonicalize writes \\?\ in front, which Windows leaves out of a program's own path)
        let dir = PathBuf::from(dir.to_string_lossy().trim_start_matches(r"\\?\"));
        std::fs::create_dir_all(dir.join("other")).unwrap();
        let mut all = Stop(vec![], dir.clone());
        let me = std::env::current_exe().unwrap();
        let mut start = |exe: &Path, last: &str, child: bool| {
            let mut c = Command::new(exe);
            c.args(["older::tests::stays_up", "--exact", "--ignored", last]);
            c.stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            if child {
                c.env("SB_TEST_CHILD", "1");
            }
            all.0.push(c.spawn().unwrap());
            all.0.last().unwrap().id()
        };
        let installed = dir.join("sb-made-up.exe");
        // what an update does, `n` times: the file that runs gets another name, and a new one takes its place
        let mut put = |to: &str, last: &str, child: bool| {
            std::fs::copy(&me, &installed).unwrap();
            let pid = start(&installed, last, child);
            std::thread::sleep(std::time::Duration::from_millis(700));
            std::fs::rename(&installed, dir.join(to)).unwrap();
            pid
        };
        let old = put("sb-made-up.before-1.exe", "run", false);
        let aside = put("sb-made-up.4242.old", "run", false);
        let busy = put("sb-made-up.7.old", "run", true);
        let _pairs = put("sb-made-up.8.old", "pair", false);
        let _moved = put("other/sb-made-up.9.old", "run", false);
        std::fs::copy(&me, &installed).unwrap();
        let _now = start(&installed, "run", false);
        std::thread::sleep(std::time::Duration::from_millis(700));
        let mut done = win::stop_older(&installed);
        done.sort_by_key(|d| d.0);
        let mut want = vec![(old, Done::Stopped), (aside, Done::Stopped), (busy, Done::Busy)];
        want.sort_by_key(|d| d.0);
        assert_eq!(done, want);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let up: Vec<bool> = all.0.iter_mut().map(|c| c.try_wait().unwrap().is_none()).collect();
        assert_eq!(up, [false, false, true, true, true, true]);
        assert!(!renamed(&me), "this one kept its name");
    }
}
