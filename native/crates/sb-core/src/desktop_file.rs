//! A creation receipt travels with the file. Unsupported filesystems keep the file.
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    os::unix::{fs::MetadataExt, io::AsRawFd},
    path::Path,
};

const NAME: &std::ffi::CStr = c"user.switchboard.created";

fn stamp(file: &File, scope: &Path) -> Option<[u8; 32]> {
    let m = file.metadata().ok()?;
    if !m.is_file() || m.nlink() != 1 {
        return None;
    }
    let mut h = Sha256::new();
    h.update(m.dev().to_le_bytes());
    h.update(m.ino().to_le_bytes());
    h.update(scope.as_os_str().as_encoded_bytes());
    // The installer writes the login item on behalf of the app. Desktop
    // caches and logs, however, belong only to the copy that created them.
    if scope == Path::new("log") || scope.extension().is_some_and(|e| e == "json" || e == "txt") {
        static EXE: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
        let exe = EXE.get_or_init(|| std::env::current_exe().ok()).as_ref()?;
        h.update(exe.as_os_str().as_encoded_bytes());
    }
    h.update(m.len().to_le_bytes());
    h.update(m.mtime().to_le_bytes());
    h.update(m.mtime_nsec().to_le_bytes());
    Some(h.finalize().into())
}

pub fn mark(file: &File, scope: &Path) {
    let Some(bytes) = stamp(file, scope) else { return };
    // The descriptor and the fixed-size buffer stay live for this synchronous call.
    unsafe {
        #[cfg(target_os = "macos")]
        libc::fsetxattr(file.as_raw_fd(), NAME.as_ptr(), bytes.as_ptr().cast(), bytes.len(), 0, 0);
        #[cfg(target_os = "linux")]
        libc::fsetxattr(file.as_raw_fd(), NAME.as_ptr(), bytes.as_ptr().cast(), bytes.len(), 0);
    }
}

pub fn matches(path: &Path, scope: &Path) -> bool {
    use std::os::unix::fs::OpenOptionsExt;
    let Ok(file) = File::options().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path) else {
        return false;
    };
    matches_file(&file, scope)
}

pub fn matches_file(file: &File, scope: &Path) -> bool {
    let Some(expected) = stamp(file, scope) else { return false };
    let mut buf = [0u8; 32];
    // The kernel receives exactly the writable capacity of buf.
    let n = unsafe {
        #[cfg(target_os = "macos")]
        let n = libc::fgetxattr(file.as_raw_fd(), NAME.as_ptr(), buf.as_mut_ptr().cast(), buf.len(), 0, 0);
        #[cfg(target_os = "linux")]
        let n = libc::fgetxattr(file.as_raw_fd(), NAME.as_ptr(), buf.as_mut_ptr().cast(), buf.len());
        n
    };
    n == buf.len() as isize && buf == expected
}

pub fn can_mark(path: &Path, scope: &Path) -> bool {
    path.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) || matches(path, scope)
}
