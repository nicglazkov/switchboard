//! A local terminal: a shell on this computer in a PTY of its own, spoken to through the same channels as the hub
//! (`Conn`), so the tab draws it with everything a chat's terminal has. Nothing goes through the server, and it is
//! never on the board.
//!
//! Four threads: one reads the output, one takes what the tab asks for (input, sizes, Close) in order, one writes the
//! input, and one waits for the shell to end. A close from the tab (or the tab going away) ends the shell.
//!
//! The writer is on its own because a program that doesn't read its input stops it for as long as that takes: a sleep
//! or a build with a long paste behind it. Sizes, Ctrl+C and Close still get through then.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;
use std::time::Instant;

use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use sb_core::term::shells::{self, Profile};
use sb_core::term::ws::{Closed, Conn, FromHub, ToHub};

/// What the tab keeps to ask whether a program other than the shell is running.
pub struct Pty {
    keys: Arc<Keys>,
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    pid: Option<u32>,
}

impl Pty {
    pub(super) fn take_interrupt_notice(&self) -> Option<FromHub> {
        self.keys.lock().interrupt_notice.take()
    }

    pub(super) fn paste(&self, tx: &smol::channel::Sender<ToHub>, bytes: Vec<u8>) -> bool {
        self.keys.paste(tx, bytes)
    }

    /// The program a close would cut off, or None while the shell itself is in front.
    pub fn busy(&self) -> Option<String> {
        #[cfg(unix)]
        {
            let lead = self.master.lock().ok()?.process_group_leader()?;
            if lead <= 0 || Some(lead as u32) == self.pid {
                return None;
            }
            Some(name_of(lead as u32).unwrap_or_else(|| "a program".into()))
        }
        #[cfg(not(unix))]
        {
            // ConPTY cannot identify the foreground child. An open local shell is
            // enough to ask. The tab checks Phase::Open before calling this.
            let _ = (&self.master, self.pid);
            Some("A local shell".into())
        }
    }
}

#[cfg(target_os = "linux")]
fn name_of(pid: u32) -> Option<String> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(s.trim().to_string()).filter(|s| !s.is_empty())
}

#[cfg(target_os = "macos")]
fn name_of(pid: u32) -> Option<String> {
    // Closing a window checks every local tab on the UI thread.
    #[link(name = "proc")]
    unsafe extern "C" {
        fn proc_name(pid: i32, buffer: *mut std::ffi::c_void, size: u32) -> i32;
    }
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is writable for the supplied byte count.
    let n = unsafe { proc_name(pid.try_into().ok()?, buf.as_mut_ptr().cast(), buf.len() as u32) };
    let name = std::str::from_utf8(buf.get(..usize::try_from(n).ok()?)?).ok()?.trim_end_matches('\0');
    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn local_close_can_read_the_foreground_process_without_ps() {
    assert!(name_of(std::process::id()).is_some());
    assert_eq!(name_of(u32::MAX), None);
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn name_of(pid: u32) -> Option<String> {
    let out = sb_core::quiet::command("ps").args(["-o", "comm=", "-p", &pid.to_string()]).output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let base = s.rsplit('/').next().unwrap_or(&s).trim_start_matches('-').to_string();
    Some(base).filter(|s| !s.is_empty())
}

/// Input goes to the terminal in pieces of this much, so little is left to go in after a Close or a Ctrl+C.
const PIECE: usize = 512;
/// Input that has gone in after this long wasn't stuck: Ctrl+C then follows it as a key.
const GOES_IN: Duration = Duration::from_millis(20);
/// How long Ctrl+C waits to go in as a key before the program is interrupted directly.
#[cfg(unix)]
const CTRL_C_WAIT: Duration = Duration::from_millis(300);
/// How long the shell gets to end by itself after a Close.
#[cfg(unix)]
const HANGUP_WAIT: Duration = Duration::from_secs(1);

type Master = Mutex<Box<dyn MasterPty + Send>>;
/// None once the shell has been waited for: its PID may belong to another process by then.
type Killer = Mutex<Option<Box<dyn ChildKiller + Send + Sync>>>;

/// What was typed and pasted and has not gone into the terminal yet. There is no limit: nothing typed is dropped.
#[derive(Default)]
struct Keys {
    state: Mutex<KeysState>,
    changed: Condvar,
}

#[derive(Default)]
struct KeysState {
    waiting: VecDeque<(Vec<u8>, bool)>,
    interrupt_notice: Option<FromHub>,
    pastes: usize,
    /// A write is under way, and may be stuck.
    writing: bool,
    /// Counts the times everything was called off: a write that began before the last one stops at its next piece.
    called_off: u64,
    /// The shell is gone: the writer lets go of the terminal.
    over: bool,
}

impl Keys {
    fn lock(&self) -> MutexGuard<'_, KeysState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    // Reserve before enqueueing. A blocked write still owns its slot.
    fn paste(&self, tx: &smol::channel::Sender<ToHub>, bytes: Vec<u8>) -> bool {
        let mut g = self.lock();
        if g.over || g.pastes >= super::PASTE_SLOTS || tx.try_send(ToHub::Paste(bytes)).is_err() {
            return false;
        }
        g.pastes += 1;
        true
    }

    // A full output queue already guarantees another batch. Keep the notice for
    // that batch without blocking Close, and prefer a failure over a later cutoff.
    fn report_interrupt(&self, tell: &smol::channel::Sender<FromHub>, ok: bool) {
        let mut state = self.lock();
        let notice = if ok { FromHub::CutOff } else { FromHub::InputFailed };
        if let Err(smol::channel::TrySendError::Full(event)) = tell.try_send(notice)
            && (!ok || state.interrupt_notice.is_none())
        {
            state.interrupt_notice = Some(event);
        }
    }

    fn push(&self, b: Vec<u8>) {
        self.enqueue(b, false);
    }

    fn enqueue(&self, b: Vec<u8>, paste: bool) {
        self.lock().waiting.push_back((b, paste));
        self.changed.notify_all();
    }

    fn call_off(&self) {
        let mut g = self.lock();
        let cancelled = g.waiting.iter().filter(|(_, paste)| *paste).count();
        g.pastes = g.pastes.saturating_sub(cancelled);
        g.waiting.clear();
        g.called_off += 1;
    }

    fn over(&self) {
        self.lock().over = true;
        self.changed.notify_all();
    }

    /// Waits until everything has gone in. False: it has not after `limit`.
    fn sent(&self, limit: Duration) -> bool {
        let end = Instant::now() + limit;
        let mut g = self.lock();
        while g.writing || !g.waiting.is_empty() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            g = self.changed.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        true
    }

    // Check cancellation before each retry, even after a short or interrupted write.
    fn write_piece(&self, to: &mut impl Write, mut piece: &[u8], began: u64) -> bool {
        while !piece.is_empty() {
            if self.lock().called_off != began {
                return false;
            }
            match to.write(piece) {
                Ok(0) => return false,
                Ok(n) => piece = &piece[n..],
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return false,
            }
        }
        to.flush().is_ok()
    }

    /// The writer's thread, until `over`. It keeps hold of `to` until then: letting go of a terminal types an end of
    /// input into it, which must not reach a shell that is still there.
    fn write_to(&self, to: &mut impl Write, failed: impl Fn()) {
        let mut g = self.lock();
        loop {
            if g.over {
                return;
            }
            let Some((next, paste)) = g.waiting.pop_front() else {
                g = self.changed.wait(g).unwrap_or_else(|e| e.into_inner());
                continue;
            };
            g.writing = true;
            let began = g.called_off;
            for piece in next.chunks(PIECE) {
                if g.called_off != began {
                    break;
                }
                drop(g);
                // (it fails once the shell is gone, which the tab hears about by itself)
                let ok = self.write_piece(to, piece, began);
                g = self.lock();
                if !ok {
                    // Never block Close on the tab reading its notifications.
                    if !g.over && began == g.called_off {
                        drop(g);
                        failed();
                        g = self.lock();
                    }
                    break;
                }
            }
            if paste {
                g.pastes = g.pastes.saturating_sub(1);
            }
            g.writing = false;
            self.changed.notify_all();
        }
    }
}

/// Throws away what the terminal holds and no program has read. It goes through the terminal's own device, as the
/// side a program reads from.
#[cfg(unix)]
fn flush_input(master: &Master) {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let Some(tty) = master.lock().ok().and_then(|m| m.tty_name()) else { return };
    let opened =
        std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK).open(tty);
    if let Ok(f) = opened {
        // SAFETY: a plain call on a descriptor that is open for as long as `f` lives.
        unsafe { libc::tcflush(f.as_raw_fd(), libc::TCIFLUSH) };
    }
}

/// Signals the program in front and everything it started with it.
#[cfg(unix)]
fn signal_front(master: &Master, signal: i32) {
    let front = master.lock().ok().and_then(|m| m.process_group_leader());
    if let Some(group) = front.filter(|g| *g > 1) {
        // SAFETY: no pointers; a group that is gone by now only makes it fail.
        unsafe { libc::kill(-group, signal) };
    }
}

/// Ctrl+C while input is stuck. Where the terminal turns the key into an interrupt, it also throws away what was
/// typed before it, so that is done here for all of it: the rest of a paste must not run as commands once the
/// program has ended. A program that reads Ctrl+C as a key like any other gets it in its turn.
/// True when input was thrown away, which the tab then says.
fn ctrl_c(keys: &Keys, master: &Master) -> bool {
    #[cfg(unix)]
    {
        let interrupts = master
            .lock()
            .ok()
            .and_then(|m| m.get_termios())
            .is_some_and(|t| t.local_flags.bits() & libc::ISIG != 0 && t.control_chars[libc::VINTR] == CTRL_C);
        if interrupts && !keys.sent(GOES_IN) {
            keys.call_off();
            flush_input(master);
            // the piece that was stuck goes in now: that goes too
            let ready = keys.sent(CTRL_C_WAIT);
            flush_input(master);
            if ready {
                keys.push(vec![CTRL_C]);
            }
            if !ready || !keys.sent(CTRL_C_WAIT) {
                keys.call_off();
                signal_front(master, libc::SIGINT);
            }
            return true;
        }
    }
    #[cfg(not(unix))]
    let _ = master;
    keys.push(vec![CTRL_C]);
    false
}

const CTRL_C: u8 = 3;

/// The tab closed: nothing more goes in, and the shell ends, whatever the writer is stuck in.
fn close(keys: &Keys, master: &Master, killer: &Killer, pid: Option<u32>) {
    let alive = || killer.lock().is_ok_and(|k| k.is_some());
    keys.call_off();
    if alive() {
        // The foreground group is still attached while the shell is alive.
        #[cfg(unix)]
        let end = Instant::now() + HANGUP_WAIT;
        #[cfg(unix)]
        {
            // The piece that was stuck goes in once there is room, so clear again until nothing is on its way. The
            // shell reads what is left as commands when the program in front of it ends.
            flush_input(master);
            while !keys.sent(GOES_IN) && Instant::now() < end {
                flush_input(master);
            }
            flush_input(master);
            let front = || master.lock().ok().and_then(|m| m.process_group_leader());
            if let Some(group) = front().filter(|g| *g > 1 && Some(*g as u32) != pid) {
                signal_front(master, libc::SIGHUP);
                while alive() && front() == Some(group) && Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(20));
                }
                if alive() && front() == Some(group) {
                    // SAFETY: only the foreground group of this terminal.
                    unsafe { libc::kill(-group, libc::SIGKILL) };
                }
            }
        }
        if let Ok(mut k) = killer.lock()
            && let Some(k) = k.as_mut()
        {
            let _ = k.kill();
        }
        #[cfg(unix)]
        {
            while alive() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(20));
            }
            // It would not go. The lock is held, so it has not been waited for and its PID is still its own.
            if let (Ok(k), Some(pid)) = (killer.lock(), pid)
                && k.is_some()
            {
                // SAFETY: no pointers.
                unsafe { libc::kill(pid as i32, libc::SIGKILL) };
            }
        }
    }
    // A program that lives on without the terminal (nohup) must not read the paste either.
    #[cfg(unix)]
    flush_input(master);
    #[cfg(not(unix))]
    let _ = (master, pid);
    keys.over();
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize { rows: rows.max(1), cols: cols.max(1), pixel_width: 0, pixel_height: 0 }
}

/// The home folder, where every local terminal starts.
fn home() -> Option<String> {
    let k = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var(k).ok().filter(|h| !h.is_empty() && std::path::Path::new(h).is_dir())
}

/// Starts the profile's shell at this size. The events come as the hub's would: "open" at once, the output, then
/// the exit code and a normal close.
pub fn spawn(p: &Profile, cols: u16, rows: u16) -> std::io::Result<(Conn, Pty)> {
    let pair = native_pty_system().openpty(size(cols, rows)).map_err(io_err)?;
    let mut cmd = CommandBuilder::new(&p.program);
    #[cfg(windows)]
    if let Some(profile) = home() {
        let bin = std::path::Path::new(&profile).join(".local/bin");
        if ["claude.exe", "codex.exe"].iter().any(|name| bin.join(name).is_file()) {
            add_agent_bin(&mut cmd, bin);
        }
    }
    cmd.args(&p.args);
    let lang = std::env::var("LANG").ok();
    for (k, v) in shells::env(lang.as_deref()) {
        cmd.env(k, v);
    }
    // Left over when the app itself was started from a terminal; they would describe that one, not this.
    for k in ["TERM_PROGRAM_VERSION", "TERM_SESSION_ID", "ITERM_SESSION_ID", "WT_SESSION", "WT_PROFILE_ID"] {
        cmd.env_remove(k);
    }
    if let Some(h) = home() {
        cmd.cwd(h);
    }
    let mut reader = pair.master.try_clone_reader().map_err(io_err)?;
    let mut writer = pair.master.take_writer().map_err(io_err)?;
    // Windows hands "ignore Ctrl+C" down to every child, and what started this app (an updater, ssh) may have it set.
    #[cfg(windows)]
    // SAFETY: no handler is passed; this only clears that setting for this process and its children.
    unsafe {
        windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 0);
    }
    let mut child = pair.slave.spawn_command(cmd).map_err(io_err)?;
    drop(pair.slave); // the shell holds the only slave side, so its exit ends our reads
    let pid = child.process_id();
    #[cfg(windows)]
    let job = pid.and_then(shell_job);
    let killer: Arc<Killer> = Arc::new(Mutex::new(Some(child.clone_killer())));
    let master = Arc::new(Mutex::new(pair.master));

    let (out_tx, out_rx) = smol::channel::bounded::<FromHub>(256);
    // No limit, as for a chat: the tab can't wait, and what doesn't fit would be lost.
    let (in_tx, in_rx) = smol::channel::unbounded::<ToHub>();
    let _ = out_tx.try_send(FromHub::Status("open".into()));

    // Output. It ends at EOF (or EIO once the shell and everything it started are gone).
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let tx = out_tx.clone();
    std::thread::Builder::new().name("local-read".into()).spawn(move || {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            if tx.send_blocking(FromHub::Data(buf[..n].to_vec())).is_err() {
                break; // the tab is gone
            }
        }
        let _ = done_tx.send(());
    })?;

    let keys = Arc::new(Keys::default());
    let for_tab = keys.clone();
    let k = keys.clone();
    let report = out_tx.clone();
    let _writer_thread = std::thread::Builder::new().name("local-write".into()).spawn(move || {
        k.write_to(&mut writer, || {
            k.report_interrupt(&report, false);
        });
    })?;

    // What the tab asks for. A close, or the tab dropping its end, ends the shell.
    let (m, k, tell) = (master.clone(), killer.clone(), out_tx.clone());
    std::thread::Builder::new().name("local-ask".into()).spawn(move || {
        while let Ok(msg) = in_rx.recv_blocking() {
            match msg {
                ToHub::Input(b) if b == [CTRL_C] => {
                    #[cfg(windows)]
                    if !keys.sent(GOES_IN) {
                        cancel_pipe(&keys, &_writer_thread);
                        let ok = finish_interrupt(&keys, &_writer_thread, interrupt_console(&k, pid));
                        keys.report_interrupt(&tell, ok);
                        continue;
                    }
                    if ctrl_c(&keys, &m) {
                        keys.report_interrupt(&tell, true);
                    }
                }
                ToHub::Input(b) => keys.push(b),
                ToHub::Paste(b) => keys.enqueue(b, true),
                ToHub::Resize { cols, rows } => {
                    if let Ok(m) = m.lock() {
                        let _ = m.resize(size(cols, rows));
                    }
                }
                ToHub::Focus | ToHub::Redraw => {}
                ToHub::Close | ToHub::Cut => break,
            }
        }
        // A closed tab may still own its receiver without draining it.
        tell.close();
        #[cfg(windows)]
        {
            cancel_pipe(&keys, &_writer_thread);
            drop(job);
        }
        close(&keys, &m, &k, pid);
    })?;

    // The end: the code once the shell exits, after the last output (a program it left behind holding the
    // terminal gets a moment, not forever).
    std::thread::Builder::new().name("local-wait".into()).spawn(move || {
        let st = child.wait().ok();
        killer.lock().unwrap_or_else(|e| e.into_inner()).take(); // a close after this would signal a stranger
        let _ = done_rx.recv_timeout(Duration::from_millis(800));
        let code = st.as_ref().map(|s| s.exit_code() as i64);
        let note = st.as_ref().and_then(|s| s.signal().map(|sig| format!("The shell was stopped ({sig}).")));
        let _ = out_tx.send_blocking(FromHub::Exit { code, note });
        let _ = out_tx.send_blocking(FromHub::Closed(Closed::Normal));
    })?;

    Ok((Conn { tx: in_tx, rx: out_rx }, Pty { master, pid, keys: for_tab }))
}

/// portable-pty returns anyhow errors; this keeps anyhow out of our own dependency list.
fn io_err(e: impl std::fmt::Display) -> std::io::Error {
    std::io::Error::other(e.to_string())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(20);

    fn until(what: &str, mut ok: impl FnMut() -> bool) {
        let end = Instant::now() + LONG;
        while !ok() {
            assert!(Instant::now() < end, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The threads of local terminals this process has now.
    #[cfg(target_os = "linux")]
    fn threads() -> usize {
        let names = std::fs::read_dir("/proc/self/task").unwrap().flatten();
        names.filter(|t| std::fs::read_to_string(t.path().join("comm")).is_ok_and(|n| n.starts_with("local-"))).count()
    }

    fn runs(pid: i32) -> bool {
        // SAFETY: signal 0 only asks.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    /// A shell running `program`, with 256 KB pasted behind it that would each make `ran` if a shell read them.
    /// Gives the program's process group, and what the terminal has shown.
    fn stuck(program: &str, name: &str, ran: &std::path::Path) -> (Conn, Pty, i32, Arc<Mutex<Vec<u8>>>) {
        let sh = Profile { id: "sh".into(), name: "sh".into(), program: "/bin/sh".into(), args: vec!["-i".into()] };
        let (conn, pty) = spawn(&sh, 80, 24).unwrap();
        let shown = Arc::new(Mutex::new(Vec::new()));
        let (rx, out) = (conn.rx.clone(), shown.clone());
        std::thread::spawn(move || {
            while let Ok(ev) = rx.recv_blocking() {
                match ev {
                    FromHub::Data(b) => out.lock().unwrap().extend(b),
                    FromHub::CutOff => out.lock().unwrap().extend(b"<cut off>"),
                    _ => {}
                }
            }
        });
        conn.tx.try_send(ToHub::Input(format!("{program}\n").into_bytes())).unwrap();
        until("the program is in front", || pty.busy().as_deref() == Some(name));
        let front = pty.master.lock().unwrap().process_group_leader().unwrap();
        let line = format!("touch {}\n", ran.display());
        assert!(pty.paste(&conn.tx, line.repeat(256 * 1024 / line.len() + 1).into_bytes()));
        until("the paste reached the writer", || pty.keys.lock().writing);
        assert!(!pty.keys.sent(Duration::from_millis(300)), "the paste should still be blocked");
        // more keys than the queue used to hold
        for _ in 0..400 {
            conn.tx.try_send(ToHub::Input(b"x".to_vec())).expect("no key is dropped");
        }
        (conn, pty, front, shown)
    }

    // One test, so that nothing else has local terminals open while the threads are counted.
    #[test]
    fn a_program_that_does_not_read_can_be_interrupted_and_closed() {
        let ran = crate::testdir::path("sb-local-ran");

        // Ctrl+C ends it, and the shell takes the next command instead of the rest of the paste.
        let (conn, pty, front, shown) = stuck("sleep 600", "sleep", &ran);
        conn.tx.try_send(ToHub::Input(vec![CTRL_C])).unwrap();
        until("Ctrl+C ended it", || !runs(front));
        conn.tx.try_send(ToHub::Input(b"echo so-$((40+2))\n".to_vec())).unwrap();
        until("the shell answers", || String::from_utf8_lossy(&shown.lock().unwrap()).contains("so-42"));
        assert!(!ran.exists(), "the paste ran after Ctrl+C");
        assert_eq!(pty.keys.lock().pastes, 0, "the interrupted paste released its slot");
        let text = || String::from_utf8_lossy(&shown.lock().unwrap()).into_owned();
        until("the tab hears that the paste was cut off", || text().contains("<cut off>"));
        // With nothing waiting, Ctrl+C throws nothing away and says nothing.
        conn.tx.try_send(ToHub::Input(b"sleep 601\n".to_vec())).unwrap();
        until("the next program is in front", || pty.busy().as_deref() == Some("sleep"));
        conn.tx.try_send(ToHub::Input(vec![CTRL_C])).unwrap();
        until("Ctrl+C ended that one too", || pty.busy().is_none());
        conn.tx.try_send(ToHub::Input(b"echo and-$((40+3))\n".to_vec())).unwrap();
        until("the shell answers again", || text().contains("and-43"));
        assert_eq!(text().matches("<cut off>").count(), 1);
        conn.tx.try_send(ToHub::Close).unwrap();
        drop((conn, pty));
        #[cfg(target_os = "linux")]
        until("no thread is left", || threads() == 0);

        // Keep the receiver alive, with no consumer, even after Close.
        let sh = Profile { id: "sh".into(), name: "sh".into(), program: "/bin/sh".into(), args: vec!["-i".into()] };
        let (full, terminal) = spawn(&sh, 80, 24).unwrap();
        full.tx.try_send(ToHub::Input(b"while :; do echo output; done\n".to_vec())).unwrap();
        until("full output queue", || full.rx.is_full());
        full.tx.try_send(ToHub::Close).unwrap();
        until("closed output", || full.rx.is_closed());
        #[cfg(target_os = "linux")]
        until("no blocked sender", || threads() == 0);
        drop((full, terminal));

        // Close ends the shell and the program, also a program and a shell that ignore a hangup.
        for (program, name) in [("sleep 600", "sleep"), ("trap '' HUP; sleep 600", "sleep")] {
            let (conn, pty, front, _) = stuck(program, name, &ran);
            let shell = pty.pid.unwrap() as i32;
            conn.tx.try_send(ToHub::Close).unwrap();
            drop((conn, pty));
            until("the shell ended", || !runs(shell));
            #[cfg(target_os = "linux")]
            until("no thread is left", || threads() == 0);
            until("the program ended", || !runs(front));
        }
        assert!(!ran.exists(), "the paste ran after Close");
    }

    #[test]
    fn local_pastes_are_bounded_before_the_writer_and_released_on_cancel() {
        let keys = Keys::default();
        let (tx, rx) = smol::channel::unbounded();
        for _ in 0..super::super::PASTE_SLOTS {
            assert!(keys.paste(&tx, vec![1]));
        }
        assert!(!keys.paste(&tx, vec![2]));
        while let Ok(ToHub::Paste(bytes)) = rx.try_recv() {
            keys.enqueue(bytes, true);
        }
        keys.call_off();
        assert!(keys.paste(&tx, vec![3]));
    }

    #[test]
    fn a_short_write_reports_the_unsent_tail_without_retrying() {
        let keys = Keys::default();
        keys.push(b"abc".to_vec());
        let mut buf = [0; 2];
        let warned = std::cell::Cell::new(false);
        keys.write_to(&mut &mut buf[..], || {
            warned.set(true);
            keys.over();
        });
        assert!(warned.get());
        assert_eq!(&buf, b"ab");
    }

    #[test]
    fn what_is_called_off_stops_at_the_next_piece() {
        struct Slow<'a>(&'a Keys, Vec<u8>);
        impl Write for Slow<'_> {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.1.extend(b);
                if self.1.len() == 2 * PIECE {
                    self.0.call_off(); // while this piece is on its way
                    self.0.push(b"next".to_vec());
                } else if b == b"next" {
                    self.0.over();
                }
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let keys = Keys::default();
        keys.push(vec![b'a'; 10 * PIECE]);
        keys.push(b"after".to_vec());
        let mut to = Slow(&keys, Vec::new());
        keys.write_to(&mut to, || panic!("unexpected write failure"));
        assert_eq!(to.1.len(), 2 * PIECE + 4);
        assert!(to.1.ends_with(b"next"));
    }
}

/// Cancel the synchronous WriteFile on our dedicated writer. It can still be between
/// releasing the queue lock and entering the kernel, so check again for a short time.
#[cfg(windows)]
fn cancel_pipe(keys: &Keys, writer: &std::thread::JoinHandle<()>) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::IO::CancelSynchronousIo;
    keys.call_off();
    let end = Instant::now() + Duration::from_millis(100);
    while keys.lock().writing && Instant::now() < end {
        // SAFETY: the join handle owns the writer thread handle throughout.
        unsafe { CancelSynchronousIo(writer.as_raw_handle()) };
        if keys.sent(Duration::from_millis(5)) {
            break;
        }
    }
}

// End the shell's children too, even when one still owns a console pipe.
#[cfg(windows)]
fn shell_job(pid: u32) -> Option<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};
    // SAFETY: the shell handle is still held by the child. Neither handle is inherited.
    unsafe {
        let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
        if process.is_null() {
            return None;
        }
        let process = OwnedHandle::from_raw_handle(process);
        let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if raw.is_null() {
            return None;
        }
        let job = OwnedHandle::from_raw_handle(raw);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            std::ptr::addr_of!(limits).cast(),
            std::mem::size_of_val(&limits) as u32,
        ) == 0
        {
            return None;
        }
        (AssignProcessToJobObject(raw, process.as_raw_handle()) != 0).then_some(job)
    }
}

#[cfg(windows)]
fn interrupt_console(killer: &Killer, pid: Option<u32>) -> Option<bool> {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::DETACHED_PROCESS;
    let (Ok(shell), Some(pid), Ok(exe)) = (killer.lock(), pid, std::env::current_exe()) else { return Some(false) };
    if shell.is_none() {
        return Some(false);
    }
    // The test program has no main of the app: there a test of this name does the same.
    let args: &[&str] = if cfg!(test) {
        &["--ignored", "--exact", "term::local::interrupts_the_console_it_is_told"]
    } else {
        &["--interrupt-local-console"]
    };
    let Ok(mut helper) = sb_core::quiet::command(exe)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .creation_flags(DETACHED_PROCESS)
        .spawn()
    else {
        return Some(false);
    };
    if !helper.stdin.take().is_some_and(|mut input| input.write_all(&pid.to_le_bytes()).is_ok()) {
        if helper.kill().is_ok() {
            let _ = helper.wait();
        }
        return Some(false);
    }
    let end = Instant::now() + Duration::from_millis(500);
    loop {
        match helper.try_wait() {
            Ok(Some(status)) => {
                return match status.code() {
                    Some(0) => Some(true),
                    Some(1) => Some(false),
                    _ => None,
                };
            }
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                if helper.kill().is_ok() {
                    let _ = helper.wait();
                }
                return None;
            }
        }
    }
}

// Only a definite refusal can fall back to a key. Never leave that key queued indefinitely.
#[cfg(windows)]
fn finish_interrupt(keys: &Keys, writer: &std::thread::JoinHandle<()>, result: Option<bool>) -> bool {
    if result != Some(false) {
        return result == Some(true);
    }
    keys.push(vec![CTRL_C]);
    if keys.sent(Duration::from_millis(100)) {
        return true;
    }
    cancel_pipe(keys, writer);
    false
}

#[cfg(windows)]
fn same_desktop(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    let mut shell = 0;
    let mut helper = 0;
    // SAFETY: valid entry size, one snapshot held until the last query.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snap, &mut entry);
        while more != 0 {
            if entry.th32ProcessID == pid {
                shell = entry.th32ParentProcessID;
            } else if entry.th32ProcessID == std::process::id() {
                helper = entry.th32ParentProcessID;
            }
            more = Process32NextW(snap, &mut entry);
        }
        CloseHandle(snap);
    }
    shell != 0 && helper == shell
}

#[cfg(windows)]
pub(crate) fn interrupt_helper() {
    let mut args = std::env::args_os().skip(1);
    if !args.next().is_some_and(|a| a == "--interrupt-local-console") {
        return;
    }
    if args.next().is_some() {
        std::process::exit(1);
    }
    interrupt_told();
}

#[cfg(all(test, windows))]
#[test]
#[ignore = "interrupt_console starts it"]
fn interrupts_the_console_it_is_told() {
    interrupt_told();
}

/// Ctrl+C to the console of the process whose number comes in on stdin.
#[cfg(windows)]
fn interrupt_told() -> ! {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Console::*;
    let mut bytes = [0; 4];
    if std::io::stdin().read_exact(&mut bytes).is_err() {
        std::process::exit(1);
    }
    let pid = u32::from_le_bytes(bytes);
    if pid == 0 || pid == u32::MAX || !same_desktop(pid) {
        std::process::exit(1);
    }
    // SAFETY: attach in this process alone. Only send to the attached console,
    // with this helper ignoring its own interrupt. The file owns its handle.
    unsafe {
        if AttachConsole(pid) == 0 || SetConsoleCtrlHandler(None, 1) == 0 {
            std::process::exit(1);
        }
        if let Ok(input) = std::fs::OpenOptions::new().read(true).write(true).open("CONIN$") {
            FlushConsoleInputBuffer(input.as_raw_handle());
        }
        std::process::exit(if GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) != 0 { 0 } else { 1 });
    }
}

#[cfg(all(test, windows))]
#[test]
fn cancelling_a_blocked_windows_paste_releases_the_writer_without_a_reader() {
    let (_reader, mut pipe) = std::io::pipe().unwrap();
    let keys = Arc::new(Keys::default());
    let k = keys.clone();
    let writer = std::thread::spawn(move || k.write_to(&mut pipe, || panic!("unexpected input failure")));
    keys.push(vec![b'x'; 8 * 1024 * 1024]);
    let end = Instant::now() + Duration::from_secs(3);
    while !keys.lock().writing {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
    }
    keys.push(b"queued".to_vec());
    assert!(!keys.sent(GOES_IN));
    cancel_pipe(&keys, &writer);
    assert!(keys.sent(Duration::from_millis(500)));
    assert!(!finish_interrupt(&keys, &writer, None));
    assert!(keys.lock().waiting.is_empty());
    keys.over();
    writer.join().unwrap();
}

#[cfg(test)]
#[test]
fn a_cancelled_windows_piece_is_not_retried_after_interrupted() {
    struct Blocked<'a>(&'a Keys);
    impl Write for Blocked<'_> {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            assert_eq!(self.0.lock().called_off, 0);
            self.0.call_off();
            Err(std::io::ErrorKind::Interrupted.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            panic!("cancelled")
        }
    }
    let keys = Keys::default();
    assert!(!keys.write_piece(&mut Blocked(&keys), b"paste", 0));
}

#[test]
fn cancelling_a_large_paste_drops_queued_keys_and_preserves_new_input() {
    let keys = Keys::default();
    let before = keys.lock().called_off;
    keys.enqueue(vec![1; 256 * 1024], true);
    for _ in 0..400 {
        keys.push(vec![2]);
    }
    keys.call_off();
    assert!(keys.lock().waiting.is_empty());
    let mut output = Vec::new();
    assert!(!keys.write_piece(&mut output, b"old", before));
    let after = keys.lock().called_off;
    assert!(keys.write_piece(&mut output, b"next", after));
    assert_eq!(output, b"next");
    keys.over();
    let (tx, _rx) = smol::channel::unbounded();
    assert!(!keys.paste(&tx, vec![3]));
}

#[test]
fn full_output_queue_keeps_an_interrupt_failure_without_blocking_close() {
    let keys = Keys::default();
    let (tx, rx) = smol::channel::bounded(1);
    assert!(tx.try_send(FromHub::Data(vec![1])).is_ok());
    keys.report_interrupt(&tx, true);
    assert!(matches!(keys.lock().interrupt_notice.take(), Some(FromHub::CutOff)));
    keys.report_interrupt(&tx, false);
    keys.report_interrupt(&tx, true);
    assert!(matches!(rx.try_recv(), Ok(FromHub::Data(_))));
    assert!(matches!(keys.lock().interrupt_notice.take(), Some(FromHub::InputFailed)));
    keys.report_interrupt(&tx, true);
    assert!(matches!(rx.try_recv(), Ok(FromHub::CutOff)));
    assert!(keys.lock().interrupt_notice.is_none());
}

/// A shell in the empty home folder that criteria.py made, never in the person's own.
#[cfg(all(test, windows))]
fn scratch_shell(program: &str, args: &[&str]) -> (std::path::PathBuf, Conn, Pty) {
    let root = std::env::current_dir().unwrap();
    assert_eq!(root, std::path::PathBuf::from(std::env::var_os("SB_TRIES_HOME").unwrap()));
    assert_eq!(root, std::path::PathBuf::from(home().unwrap()));
    let args = args.iter().map(|a| a.to_string()).collect();
    let (conn, pty) =
        spawn(&Profile { id: "try".into(), name: "try".into(), program: program.into(), args }, 80, 24).unwrap();
    // The console starts nothing until its question about the cursor is answered. In the app the terminal does that.
    conn.tx.try_send(ToHub::Input(b"\x1b[1;1R".to_vec())).unwrap();
    (root, conn, pty)
}

/// What the terminal got so far, for a failed check.
#[cfg(all(test, windows))]
fn shown(conn: &Conn) -> String {
    let mut all = Vec::new();
    while let Ok(m) = conn.rx.try_recv() {
        if let FromHub::Data(b) = m {
            all.extend(b);
        }
    }
    String::from_utf8_lossy(&all).escape_debug().to_string()
}

/// The text of a file that a shell wrote, whatever its encoding, once it is there and says something.
#[cfg(all(test, windows))]
fn written(file: &std::path::Path, seconds: u64) -> Option<String> {
    let end = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < end {
        let bytes = std::fs::read(file).unwrap_or_default();
        let text: String = bytes.iter().filter(|b| b.is_ascii_graphic()).map(|b| *b as char).collect();
        if !text.is_empty() {
            return Some(text);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

#[cfg(all(test, windows))]
#[test]
#[ignore = "requires the isolated criteria.py environment"]
fn windows_shells_move_with_home_end_and_ctrl_arrows() {
    use sb_core::term::keys::{Mods, edit_key, encode};
    // Nothing goes into the person's own PowerShell history.
    let quiet = ["-NoLogo", "-NoProfile", "-NoExit", "-Command", "Set-PSReadLineOption -HistorySaveStyle SaveNothing"];
    for (n, program, args) in
        [(1, std::env::var("COMSPEC").unwrap(), &["/D", "/Q"][..]), (2, "powershell.exe".into(), &quiet[..])]
    {
        let (root, conn, pty) = scratch_shell(&program, args);
        let send = |b: &[u8]| conn.tx.try_send(ToHub::Input(b.to_vec())).unwrap();
        let ready = root.join(format!("ready{n}"));
        send(format!("echo yes >ready{n}\r").as_bytes());
        assert!(written(&ready, 30).is_some(), "{program} never answered: {}", shown(&conn));
        let press = |key: &str, ctrl: bool| {
            let mods = Mods { ctrl, ..Mods::NONE };
            assert_eq!(edit_key(key, mods, false, false, true), None);
            send(&encode(key, mods, false).unwrap());
            std::thread::sleep(Duration::from_millis(150));
        };
        send(b"cho ab cd");
        press("home", false);
        send(b"e");
        press("end", false);
        send(b" f");
        press("left", true);
        send(b"X");
        press("home", false);
        press("right", true);
        send(b"Y");
        press("end", false);
        send(format!(" >keys{n}\r").as_bytes());
        assert_eq!(
            written(&root.join(format!("keys{n}")), 10).as_deref(),
            Some("YabcdXf"),
            "{program}: {}",
            shown(&conn)
        );
        conn.tx.try_send(ToHub::Close).unwrap();
        drop((conn, pty));
    }
}

#[cfg(all(test, windows))]
#[test]
#[ignore = "requires the isolated criteria.py environment"]
fn ctrl_c_ends_a_windows_program_that_does_not_read() {
    let (root, conn, pty) = scratch_shell(&std::env::var("COMSPEC").unwrap(), &["/D", "/Q"]);
    let send = |b: &[u8]| conn.tx.try_send(ToHub::Input(b.to_vec())).unwrap();
    let line = b"echo ran>marker\r";
    for (n, stuck) in [(1, false), (2, true)] {
        send(
            format!("\"%SB_TRY_PYTHON%\" -I -B -c \"import time;open('ready{n}','w').write('yes');time.sleep(60)\"\r")
                .as_bytes(),
        );
        assert!(written(&root.join(format!("ready{n}")), 20).is_some(), "the program never started");
        if stuck {
            assert!(pty.paste(&conn.tx, line.repeat(256 * 1024 / line.len() + 1)));
            let end = Instant::now() + Duration::from_secs(5);
            while !pty.keys.lock().writing || pty.keys.sent(Duration::from_millis(300)) {
                assert!(Instant::now() < end, "the paste never blocked");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        send(&[CTRL_C]);
        std::thread::sleep(Duration::from_millis(1500));
        send(format!("echo yes>after{n}\r").as_bytes());
        assert!(
            written(&root.join(format!("after{n}")), 10).is_some(),
            "no shell again, stuck paste: {stuck}: {}",
            shown(&conn)
        );
    }
    conn.tx.try_send(ToHub::Close).unwrap();
    drop((conn, pty));
    assert!(!root.join("marker").exists(), "the paste ran after Ctrl+C");
}

#[cfg(all(test, windows))]
#[test]
#[ignore = "requires the isolated criteria.py environment"]
fn close_blocked_windows_shell_in_scratch_home() {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};

    fn watch(pid: u32) -> OwnedHandle {
        // SAFETY: synchronize-only, not inherited. OwnedHandle closes the process handle.
        let raw = unsafe { OpenProcess(0x0010_0000, 0, pid) };
        assert!(!raw.is_null());
        unsafe { OwnedHandle::from_raw_handle(raw) }
    }

    let (root, conn, pty) = scratch_shell(&std::env::var("COMSPEC").unwrap(), &["/D", "/Q"]);
    let parent = watch(pty.pid.unwrap());
    let command = b"\"%SB_TRY_PYTHON%\" -I -B -c \"import os,time,pathlib;pathlib.Path('ready').write_text(str(os.getpid()));time.sleep(30)\"\r";
    conn.tx.try_send(ToHub::Input(command.to_vec())).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    let child = loop {
        if let Some(pid) = std::fs::read_to_string(root.join("ready")).ok().and_then(|s| s.parse().ok()) {
            break watch(pid);
        }
        assert!(Instant::now() < end, "the nonreading child never started");
        std::thread::sleep(Duration::from_millis(20));
    };
    let line = b"echo ran>marker\r";
    assert!(pty.paste(&conn.tx, line.repeat(256 * 1024 / line.len() + 1)));
    while !pty.keys.lock().writing {
        assert!(Instant::now() < end, "the paste never blocked");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!pty.keys.sent(Duration::from_millis(300)));
    conn.tx.try_send(ToHub::Close).unwrap();
    drop((conn, pty));
    for process in [parent, child] {
        // SAFETY: the owned handle remains open throughout the bounded wait.
        assert_eq!(unsafe { WaitForSingleObject(process.as_raw_handle(), 5000) }, 0);
    }
    assert!(!root.join("marker").exists());
}

// The native installer can leave its bin directory out of both registry PATHs.
// Preserve the PTY's search order and extend only this new shell's environment.
#[cfg(any(windows, test))]
fn add_agent_bin(cmd: &mut CommandBuilder, bin: std::path::PathBuf) {
    let mut paths: Vec<_> = cmd.get_env("PATH").into_iter().flat_map(std::env::split_paths).collect();
    if bin.is_absolute() && !paths.contains(&bin) {
        paths.push(bin);
        if let Ok(path) = std::env::join_paths(paths) {
            cmd.env("PATH", path);
        }
    }
}

#[test]
fn first_terminal_adds_native_agent_bin_once_and_last() {
    let mut cmd = CommandBuilder::new("shell");
    let root = std::env::temp_dir();
    let bin = root.join("profile with spaces/.local/bin");
    cmd.env("PATH", &root);
    add_agent_bin(&mut cmd, bin.clone());
    add_agent_bin(&mut cmd, bin.clone());
    assert_eq!(std::env::split_paths(cmd.get_env("PATH").unwrap()).collect::<Vec<_>>(), [root, bin]);
}
