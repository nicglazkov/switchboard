//! The terminal recorder (spec 2026-10-14, terminal pipeline). With `SB_TERM_REC=1` every terminal's connection is
//! written to a capture in `~/Library/Logs/Switchboard/term/` (on other systems the local data folder's
//! `Switchboard/term`; `SB_TERM_REC=<folder>` picks another): each frame both ways with its time, so a glitch can be
//! replayed through the same parser at the same sizes (`cargo run -p sb-core --features grid --example term_replay`).
//!
//! Only the tabs Switchboard opens to sign in, sign out, install or update are left out. A sign-in you run yourself
//! in another tab is recorded, with what you type or paste there.
//!
//! The format is plain enough to read in a hex viewer: a first line `SBREC1`, then per frame a header line
//! `<ms since start> <kind> <length>`, the frame's bytes, and a newline. Kinds: `o` output from the hub (binary),
//! `T` a text frame from the hub, `i` input to the hub (binary), `t` a text frame to the hub, `c` a note from the
//! client (where it connected, why it closed).

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub const MAGIC: &[u8] = b"SBREC1\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Out,
    TextIn,
    Input,
    TextOut,
    Note,
}

impl Kind {
    fn letter(self) -> char {
        match self {
            Kind::Out => 'o',
            Kind::TextIn => 'T',
            Kind::Input => 'i',
            Kind::TextOut => 't',
            Kind::Note => 'c',
        }
    }

    fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "o" => Kind::Out,
            "T" => Kind::TextIn,
            "i" => Kind::Input,
            "t" => Kind::TextOut,
            "c" => Kind::Note,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub ms: u64,
    pub kind: Kind,
    pub bytes: Vec<u8>,
}

pub struct Recorder {
    out: Option<BufWriter<File>>,
    start: Instant,
    pub path: PathBuf,
}

/// Where captures go, if recording is on.
pub fn dir() -> Option<PathBuf> {
    let v = std::env::var("SB_TERM_REC").ok().filter(|v| !v.is_empty() && v != "0")?;
    if v != "1" {
        return Some(PathBuf::from(v));
    }
    if cfg!(target_os = "macos") {
        return dirs::home_dir().map(|h| h.join("Library/Logs/Switchboard/term"));
    }
    dirs::data_local_dir().map(|d| d.join("Switchboard/term"))
}

impl Recorder {
    /// A new capture in `dir`, named for the time and `label`.
    pub fn create(dir: &Path, label: &str) -> std::io::Result<Recorder> {
        std::fs::create_dir_all(dir)?;
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let label: String =
            label.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).take(40).collect();
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let path = dir.join(format!("{stamp}-{}-{n}-{label}.rec", std::process::id()));
        let mut out = BufWriter::new(File::create(&path)?);
        out.write_all(MAGIC)?;
        Ok(Recorder { out: Some(out), start: Instant::now(), path })
    }

    /// Recording is on (`SB_TERM_REC`): a capture for this connection, or None.
    /// Never for a `private` one (a tab opened to sign in, sign out, install or update): it can show a link and a
    /// code, and takes what is pasted there.
    pub fn from_env(label: &str, private: bool) -> Option<Recorder> {
        Recorder::unless(private, dir(), label)
    }

    fn unless(private: bool, dir: Option<PathBuf>, label: &str) -> Option<Recorder> {
        let d = dir.filter(|_| !private)?;
        match Recorder::create(&d, label) {
            Ok(r) => Some(r),
            Err(e) => {
                log::warn!("terminal recorder: {e}");
                None
            }
        }
    }

    pub fn frame(&mut self, kind: Kind, bytes: &[u8]) {
        let Some(out) = self.out.as_mut() else { return };
        let ms = self.start.elapsed().as_millis() as u64;
        let result = writeln!(out, "{ms} {} {}", kind.letter(), bytes.len())
            .and_then(|_| out.write_all(bytes))
            .and_then(|_| out.write_all(b"\n"))
            .and_then(|_| out.flush());
        if let Err(e) = result {
            log::warn!("Terminal recording stopped because the capture could not be saved. {e}");
            drop(self.out.take().map(BufWriter::into_parts));
        }
    }
}

/// Reads a capture back.
pub fn read(data: &[u8]) -> Result<Vec<Frame>, String> {
    let mut rest = data.strip_prefix(MAGIC).ok_or("not a terminal capture (no SBREC1 line)")?;
    let mut frames = Vec::new();
    while !rest.is_empty() {
        let nl = rest.iter().position(|&b| b == b'\n').ok_or("a header with no end")?;
        let head = std::str::from_utf8(&rest[..nl]).map_err(|_| "a header that is not text")?;
        let mut parts = head.split(' ');
        let (Some(ms), Some(kind), Some(len), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
            return Err(format!("a bad header: {head:?}"));
        };
        let ms: u64 = ms.parse().map_err(|_| format!("a bad time: {head:?}"))?;
        let kind = Kind::parse(kind).ok_or_else(|| format!("a bad kind: {head:?}"))?;
        let len: usize = len.parse().map_err(|_| format!("a bad length: {head:?}"))?;
        let payload = &rest[nl + 1..];
        let body = payload.get(..len).ok_or("a frame cut short")?;
        frames.push(Frame { ms, kind, bytes: body.to_vec() });
        // A capture may end just before the final newline if the process died.
        rest = match &payload[len..] {
            [] => &[],
            [b'\n', tail @ ..] => tail,
            _ => return Err("missing frame separator".into()),
        };
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sign_in_is_never_recorded() {
        let dir = crate::testdir::path("sbrec-private");
        assert!(Recorder::unless(true, Some(dir.clone()), "term").is_none());
        assert!(!dir.exists(), "not even an empty capture");
        assert!(Recorder::unless(false, Some(dir.clone()), "term").is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_lengths_and_missing_separators() {
        assert!(read(format!("SBREC1\n5 o {}\n", usize::MAX).as_bytes()).is_err());
        assert!(read(b"SBREC1\n5 o 1\nx!6 o 1\ny\n").is_err());
        assert_eq!(read(b"SBREC1\n5 o 1\nx").unwrap()[0].bytes, b"x");
    }

    #[test]
    fn a_failed_write_stops_recording() {
        let dir = crate::testdir::path("sbrec-write");
        let mut r = Recorder::create(&dir, "term").unwrap();
        drop(r.out.take());
        r.out = Some(BufWriter::new(File::open(&r.path).unwrap()));
        r.frame(Kind::Out, b"first");
        assert!(r.out.is_none());
        r.frame(Kind::Out, b"second");
        assert_eq!(std::fs::read(&r.path).unwrap(), MAGIC);
    }

    #[test]
    fn writes_and_reads_back() {
        let dir = crate::testdir::path("sbrec");
        let mut r = Recorder::create(&dir, "lab c03ef0d9").unwrap();
        r.frame(Kind::Note, b"connect cols=80&rows=24");
        r.frame(Kind::TextIn, br#"{"type":"size","cols":80,"rows":24}"#);
        r.frame(Kind::Out, b"\x1b[1mhi\nthere\n");
        r.frame(Kind::Input, b"");
        let path = r.path.clone();
        drop(r);
        let frames = read(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(frames.len(), 4);
        assert_eq!(frames[2].kind, Kind::Out);
        assert_eq!(frames[2].bytes, b"\x1b[1mhi\nthere\n");
        assert_eq!(frames[3].bytes, b"");
        assert!(path.file_name().unwrap().to_string_lossy().ends_with("lab_c03ef0d9.rec"));
        let _ = std::fs::remove_dir_all(dir);
        assert!(read(b"nope").is_err());
        assert!(read(b"SBREC1\n5 o 10\nshort").is_err());
    }
}
