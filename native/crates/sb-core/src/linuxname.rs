//! The Linux app's own file name. It used to be saved as `~/.local/bin/switchboard`, which is also where the server's
//! `switchboard` command goes, so each could replace the other. It is `~/.local/bin/switchboard-app` now, and an app
//! still at the old name moves there itself. The old name then stays as a link to it, so whatever opened the app by
//! that name still does, until the server's installer wants the name (install-server.sh, `app_aside`).

#[cfg(unix)]
use std::fs::Metadata;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const OLD: &str = "switchboard";
pub const NEW: &str = "switchboard-app";
/// In every build of the app: what it calls itself when it downloads. (The server's command is a script, so it is
/// never taken for the app whatever it says.)
const MARK: &[u8] = b"SwitchboardDesktop/";

/// A compiled program (and not the server's command, which is a script).
pub fn is_program(p: &Path) -> bool {
    let mut head = [0; 4];
    std::fs::File::open(p).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head == *b"\x7fELF"
}

/// The desktop app, whatever the file is called.
pub fn is_app(p: &Path) -> bool {
    if !p.is_file() {
        return false;
    }
    std::fs::File::open(p).is_ok_and(has_app_mark)
}

fn has_app_mark(mut file: impl Read) -> bool {
    let mut buf = vec![0; 64 * 1024];
    if file.read_exact(&mut buf[..4]).is_err() || &buf[..4] != b"\x7fELF" {
        return false;
    }
    let mut kept = 4;
    loop {
        let n = match file.read(&mut buf[kept..]) {
            Ok(0) => return false,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        };
        let end = kept + n;
        if buf[..end].windows(MARK.len()).any(|w| w == MARK) {
            return true;
        }
        // A mark can straddle two reads.
        kept = end.min(MARK.len() - 1);
        buf.copy_within(end - kept..end, 0);
    }
}

/// Where an update that was staged for `staged` goes now. The app may have moved to its own name since, by itself or by
/// the server's installer, and the old name may be the server's command: only the app is ever replaced.
pub fn update_target(staged: &Path) -> Result<PathBuf, String> {
    let file = |p: &Path| p.canonicalize().ok().filter(|f| is_app(f));
    if is_app(staged) {
        // (not a link that is there now: the update goes into the app itself)
        return if staged.is_symlink() { staged.canonicalize().map_err(|e| e.to_string()) } else { Ok(staged.into()) };
    }
    (staged.file_name() == Some(OLD.as_ref()))
        .then(|| file(&staged.with_file_name(NEW)))
        .flatten()
        .ok_or_else(|| format!("The app isn't at {} anymore, so the update wasn't installed.", staged.display()))
}

#[cfg(unix)]
fn same(a: &Metadata, p: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(p).is_ok_and(|b| (a.dev(), a.ino()) == (b.dev(), b.ino()))
}

/// At a start with no update still to be proved. `exe` is where this app runs from and `me` that very file, as the
/// system has it (/proc/self/exe): only a file that is this running program is ever moved. Answers its new place.
#[cfg(unix)]
pub fn settle(home: &Path, exe: &Path, me: &Metadata) -> Option<PathBuf> {
    let bin = home.join(".local/bin");
    let (old, new) = (bin.join(OLD), bin.join(NEW));
    let link = || std::os::unix::fs::symlink(NEW, &old); // (never replaces a file that is there)
    let mut moved = None;
    if exe == old {
        if !same(me, &old) || new.symlink_metadata().is_ok() {
            return None;
        }
        std::fs::rename(&old, &new).ok()?;
        if !same(me, &new) {
            // something else was put there in that instant: it goes back
            if std::fs::hard_link(&new, &old).is_ok() {
                let _ = std::fs::remove_file(&new);
            }
            return None;
        }
        let _ = link();
        moved = Some(new.clone());
    } else if exe != new {
        return None;
    } else if !old.is_symlink() && is_app(&old) {
        // Got again from the download page: the copy at the old name would only grow old.
        let aside = bin.join(".switchboard-app-old");
        if std::fs::rename(&old, &aside).is_ok()
            && ((is_app(&aside) && link().is_ok()) || std::fs::hard_link(&aside, &old).is_ok())
        {
            let _ = std::fs::remove_file(&aside);
        }
    }
    menu(home, &old, &new);
    moved
}

/// A menu entry the person made for the old name opens the new one.
#[cfg(unix)]
fn menu(home: &Path, old: &Path, new: &Path) {
    let entry = home.join(".local/share/applications/switchboard.desktop");
    let Ok(text) = std::fs::read_to_string(&entry) else { return };
    let (old, new) = (old.to_string_lossy(), new.to_string_lossy());
    let fixed: String = text
        .split_inclusive('\n')
        .map(|l| {
            let Some(cmd) = l.strip_prefix("Exec=") else { return l.to_string() };
            let end = cmd.find(char::is_whitespace).unwrap_or(cmd.len());
            let is_old = cmd[..end] == *old || cmd[..end] == *OLD;
            if is_old { format!("Exec={new}{}", &cmd[end..]) } else { l.to_string() }
        })
        .collect();
    if fixed != text {
        let _ = std::fs::write(&entry, fixed);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const SCRIPT: &str = "#!/usr/bin/env bash\n# SwitchboardDesktop/ in a script is still a script\n";

    fn app(p: &Path, build: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, [b"\x7fELF...", MARK, build.as_bytes()].concat()).unwrap();
    }

    fn at(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let home = crate::testdir::path(&format!("sb-linuxname-{name}"));
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        std::fs::create_dir_all(home.join(".local/share/applications")).unwrap();
        let bin = home.join(".local/bin");
        (home, bin.join(OLD), bin.join(NEW))
    }

    fn start(home: &Path, exe: &Path) -> Option<PathBuf> {
        settle(home, exe, &std::fs::metadata(exe).unwrap())
    }

    #[test]
    fn finding_the_app_does_not_read_the_whole_program() {
        let mut bytes = b"\x7fELF".to_vec();
        bytes.extend_from_slice(MARK);
        bytes.resize(256 * 1024, 0);
        let mut input = std::io::Cursor::new(bytes);
        assert!(has_app_mark(&mut input));
        assert!(input.position() <= 64 * 1024);
    }

    #[test]
    fn the_app_mark_can_cross_a_read_boundary() {
        let (home, old, _) = at("boundary");
        let mut data = b"\x7fELF".to_vec();
        data.resize(64 * 1024 - 5, 0);
        data.extend_from_slice(MARK);
        std::fs::write(&old, data).unwrap();
        assert!(is_app(&old));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_app_at_the_old_name_moves_and_the_old_name_still_opens_it() {
        let (home, old, new) = at("move");
        app(&old, "1");
        let entry = home.join(".local/share/applications/switchboard.desktop");
        std::fs::write(&entry, format!("[Desktop Entry]\nExec={} --x\nIcon=switchboard\n", old.display())).unwrap();
        assert_eq!(start(&home, &old), Some(new.clone()));
        assert!(is_app(&new) && !new.is_symlink());
        assert_eq!(std::fs::read_link(&old).unwrap(), Path::new(NEW));
        let said = std::fs::read_to_string(&entry).unwrap();
        assert_eq!(said, format!("[Desktop Entry]\nExec={} --x\nIcon=switchboard\n", new.display()));
        assert_eq!(start(&home, &new), None, "once");
        // the server's command takes the name: the app is not touched by it, nor the command by the app
        std::fs::remove_file(&old).unwrap();
        std::fs::write(&old, SCRIPT).unwrap();
        assert_eq!(start(&home, &new), None);
        assert_eq!(std::fs::read_to_string(&old).unwrap(), SCRIPT);
        assert!(is_app(&new));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_update_that_waited_never_replaces_the_servers_command() {
        let (home, old, new) = at("waited");
        app(&old, "1");
        assert_eq!(update_target(&old), Ok(old.clone()), "nothing changed since");
        // the app moved itself and left a link
        std::fs::rename(&old, &new).unwrap();
        std::os::unix::fs::symlink(NEW, &old).unwrap();
        assert_eq!(update_target(&old), new.canonicalize().map_err(|e| e.to_string()));
        // a server was installed while the update waited: its command has the old name
        std::fs::remove_file(&old).unwrap();
        std::fs::write(&old, SCRIPT).unwrap();
        assert_eq!(update_target(&old), new.canonicalize().map_err(|e| e.to_string()));
        // and the app is nowhere it could be: nothing is replaced
        std::fs::remove_file(&new).unwrap();
        assert!(update_target(&old).is_err());
        std::fs::remove_file(&old).unwrap();
        assert!(update_target(&old).is_err());
        // an app kept under a name of its own stays there, and its neighbours are not it
        let own = home.join("Switchboard");
        app(&own, "1");
        assert_eq!(update_target(&own), Ok(own.clone()));
        std::fs::write(&own, SCRIPT).unwrap();
        app(&home.join(NEW), "1");
        assert!(update_target(&own).is_err());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn only_this_app_is_moved() {
        let (home, old, new) = at("only");
        // the file there is not the program that runs
        app(&old, "1");
        let other = home.join("other");
        app(&other, "2");
        assert_eq!(settle(&home, &old, &std::fs::metadata(&other).unwrap()), None);
        assert!(is_app(&old) && !old.is_symlink() && !new.exists());
        // something has the new name already
        std::fs::write(&new, "mine").unwrap();
        assert_eq!(start(&home, &old), None);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "mine");
        // an app unpacked anywhere else stays where it is
        assert_eq!(start(&home, &other), None);
        assert!(other.exists() && !old.is_symlink());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_new_download_replaces_an_app_left_at_the_old_name_and_nothing_else() {
        let (home, old, new) = at("again");
        app(&new, "2");
        std::fs::write(&old, b"\x7fELF someone else's program").unwrap();
        start(&home, &new);
        assert!(!old.is_symlink() && is_program(&old));
        app(&old, "1");
        start(&home, &new);
        assert_eq!(std::fs::read_link(&old).unwrap(), Path::new(NEW));
        assert_eq!(home.join(".local/bin").read_dir().unwrap().count(), 2, "nothing is left beside them");
        let _ = std::fs::remove_dir_all(&home);
    }
}
