//! Keeps the node's own log from growing forever where it is a plain file: on a Mac (launchd), on Linux without
//! systemd (`nohup ... >> node.log`) and on Windows under a server that is started by hand. systemd's journal has a
//! limit of its own, and a node that its Windows logon task starts writes no log.
//!
//! Whoever started the node holds the file open for as long as it runs, so the file can't be renamed. Past
//! `MAX_BYTES` its end is copied to `<name>.1` and the file is emptied through this program's own stderr: that is the
//! same open file, so the place where the next line goes moves back with it on every system.

use std::fs::{File, Metadata};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const MAX_BYTES: u64 = 4 << 20;
const EVERY: Duration = Duration::from_secs(30);

/// The places a node's log can be. No other file is ever emptied: `switchboard-node run 2> mine.txt` is the person's.
fn places(home: &Path, program: &Path) -> Vec<PathBuf> {
    let share = home.join(".local/share/switchboard");
    let mut out =
        vec![home.join("Library/Logs/switchboard-node.log"), share.join("node.log"), share.join("logs/node.log")];
    out.extend(program.parent().filter(|_| cfg!(windows)).map(|d| d.join("logs").join("node.log")));
    out
}

/// Looks at the log's size now and then, for as long as the program runs. Nothing happens when stderr is no file.
pub fn keep(home: &Path, program: &Path) {
    let places = places(home, program);
    std::thread::spawn(move || {
        loop {
            if let Ok(mut held) = stderr_file()
                && let Some(log) = places.iter().find(|p| is_same(&held, p))
            {
                let _ = trim(log, &mut held, MAX_BYTES); // (no room, say: the next look tries again)
            }
            std::thread::sleep(EVERY);
        }
    });
}

#[cfg(unix)]
fn stderr_file() -> io::Result<File> {
    use std::os::fd::AsFd;
    Ok(File::from(io::stderr().as_fd().try_clone_to_owned()?))
}

#[cfg(windows)]
fn stderr_file() -> io::Result<File> {
    use std::os::windows::io::AsHandle;
    Ok(File::from(io::stderr().as_handle().try_clone_to_owned()?))
}

fn is_same(held: &File, path: &Path) -> bool {
    let (Ok(a), Ok(b)) = (held.metadata(), std::fs::metadata(path)) else { return false };
    a.is_file() && same_file(&a, &b)
}

#[cfg(unix)]
fn same_file(a: &Metadata, b: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

/// (std has no stable file number on Windows: made at the same 100 ns is as good here, among four known names)
#[cfg(windows)]
fn same_file(a: &Metadata, b: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    a.creation_time() != 0 && a.creation_time() == b.creation_time()
}

/// Past `max` bytes: the last `max` go to `<name>.1`, and the log is emptied. Whether it was.
fn trim(log: &Path, held: &mut File, max: u64) -> io::Result<bool> {
    let mut from = File::open(log)?;
    let size = from.metadata()?.len();
    if size <= max {
        return Ok(false);
    }
    let name = log.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let (new, old) = (log.with_file_name(format!("{name}.new")), log.with_file_name(format!("{name}.1")));
    let copied = (|| {
        from.seek(SeekFrom::Start(size - max))?;
        let mut out = File::create(&new)?;
        out.set_permissions(from.metadata()?.permissions())?;
        // (no further than `max`: a line written meanwhile can be lost, and a flood of them never keeps this going)
        io::copy(&mut from.take(max), &mut out)?;
        out.flush()?;
        std::fs::rename(&new, &old)
    })();
    if copied.is_err() {
        let _ = std::fs::remove_file(&new);
        return copied.map(|()| false);
    }
    held.set_len(0)?;
    held.seek(SeekFrom::Start(0))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_log_is_emptied_in_place_and_its_end_kept_once() {
        let dir = crate::testdir::path("sb-node-log");
        std::fs::create_dir_all(&dir).unwrap();
        for append in [true, false] {
            // `>>` of a shell and of launchd appends; cmd.exe only starts at the end, and Windows won't empty an
            // append-only file
            if append && cfg!(windows) {
                continue;
            }
            let log = dir.join(format!("node-{append}.log"));
            let mut held = File::options().create(true).append(append).write(true).open(&log).unwrap();
            let mut second = held.try_clone().unwrap(); // the same open file, as stdout and stderr are
            held.write_all(b"0123456789").unwrap();
            assert!(is_same(&held, &log));
            assert!(!trim(&log, &mut held, 10).unwrap(), "not past the limit");
            second.write_all(b"abc").unwrap();
            assert!(trim(&log, &mut held, 10).unwrap());
            assert_eq!(std::fs::read(&log).unwrap(), b"");
            assert_eq!(std::fs::read(log.with_file_name(format!("node-{append}.log.1"))).unwrap(), b"3456789abc");
            second.write_all(b"next").unwrap();
            assert_eq!(std::fs::read(&log).unwrap(), b"next", "written from the start, with no gap");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_the_nodes_own_log_is_ever_emptied() {
        let dir = crate::testdir::path("sb-node-log-own");
        let list = places(&dir, &dir.join("bin/switchboard-node"));
        assert!(list.iter().all(|p| p.starts_with(&dir) && p.to_string_lossy().ends_with("node.log")), "{list:?}");
        std::fs::create_dir_all(&dir).unwrap();
        let mine = File::create(dir.join("mine.txt")).unwrap();
        assert!(!list.iter().any(|p| is_same(&mine, p)));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
