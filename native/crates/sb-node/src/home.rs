//! Moving the home computer to another computer, keeping a sealed copy of it, and bringing it back from one.
//!
//! The home computer is its key and its state. The state is everything the server and the hub keep (packed and
//! unpacked by `server/homestate.py`, which never touches a key); the key is `device.key`. Whoever holds both
//! is the home computer, so the rule every step here keeps is: **never two**. Zero for a moment is fine.
//!
//! # A move, on the computer that is home
//!
//! `home-move.json` (next to the server's settings) says how far it got, written before each step is taken:
//!
//! 1. `packing`: the other computer was asked whether it can take over (`home/status`). Pairing and removing
//!    are refused from here on. The server and the hub here are stopped, and the state is packed.
//! 2. `packed`, then `sent`: the state is sent (`home/receive`). The other computer unpacks it into a staging
//!    folder and checks it against the hash; nothing it uses has changed, and it has no key.
//! 3. `stepped_down`: `home-stepdown.json` is on disk (the server, the hub and this helper all refuse to be
//!    home while it is there) and the endpoint that answered as home is closed. Nobody is home now.
//! 4. `committing`: only now is the key sent (`home/commit`), with the home key itself as the caller: the
//!    other computer answers its pinned home only, and checks that the key it is handed is that home's.
//! 5. `committed`: it says that it took over. This computer asks it until it has proven that it is home (below).
//!    Only then does it say "done", take a new key of its own, note the other computer as its home and go on as an
//!    ordinary computer. It keeps the home key aside (`device.key.kept`) until it has heard the proof once more
//!    as one. With `--retire` it leaves the new home's list instead (`leaving`) and keeps no key.
//!
//! `undone` instead, once the move is called off: written before anything is put back, so a helper that is stopped
//! while it puts things back finishes that and nothing else.
//!
//! # Who says that the other computer took over
//!
//! Every move has an id of its own. The computer that is to take over writes down what became of it
//! (`home-taking.json`: `started`, `committed` or `undone`) and reads that before it acts: a move that is undone
//! there can't be committed any more, however late the key arrives, and one that is committed can't be undone. It
//! tells everybody who asks it as the home computer which moves made it home (`home/holds`). Only that is proof: the
//! home's id alone could be this very computer answering itself, and a refusal could come from anywhere. **The home
//! key is never wiped without that proof.**
//!
//! The move runs on its own in the helper (`watched`): the command that asked for it only watches, so closing it
//! changes nothing, and asking again watches the same move. Whatever fails up to 4 puts this computer back as it
//! was (`call_off`). A helper that was itself stopped half way goes on by itself when it starts (`recover`):
//! before 3 it calls the move off, at 3 it finishes it or calls it off, and from 4 on it finishes it, asking the
//! other computer until that answers. The same by hand:
//!
//! Stopped anywhere before 3, nothing has changed: `--resume` starts again, `--undo` tidies up. Stopped at 3,
//! the key never left: `--undo` puts this computer back. Stopped at 4, the other computer may or may not have
//! taken over, and only it knows: `--resume` asks it (as this computer's next key, if it answers as home already;
//! as the home, if it still answers as the computer it was) and finishes either way; `--undo` is refused
//! unless the other computer says it has not taken over, and has written down that the move is undone.
//!
//! # The same move, on the computer that takes over
//!
//! `home/commit` writes `home-arrive.json`, puts the key aside as `device.key.home`, swaps the staged state in,
//! makes the key this computer's own, takes itself off the list of devices and puts the old home on it, raises
//! the list's epoch, and answers. A stop anywhere in that is finished at the next look (`settle`); until it is,
//! this computer is not home, whatever the settings that arrived say.
//!
//! # A copy, and a home computer brought back from one
//!
//! `backup` packs the state while everything runs and seals it with the key (sb-link backup.rs) under a key
//! worked out from a recovery code. The code is made at the first backup, returned once, and kept nowhere:
//! `backup.key` holds what seals the next backup and cannot be turned back into the code. `restore` is the
//! second half of a move with nobody on the other side: the claim gets a restore of its own, which outranks every
//! move, and for seven days this home takes what the other devices show it of the list as it was after the backup
//! was made (`adopt`).
//!
//! # A home computer that was replaced
//!
//! Two computers can hold the home's key: one was brought back from a backup or an old disk, or an answer got lost
//! in a move. Each has a claim (sb-link roster.rs `Claim`): the restore it comes from, its epoch, and a number picked
//! at random when it became home. The claim is in every list it signs. Of two claims one is always higher, and both
//! computers find the same one, whoever asks: the lower one writes `home-stepdown.json`, says why, and stops
//! answering as home (`weigh`). The later restore wins, and any restore wins over none, so what a person brought back
//! stays, whatever was moved without its knowledge. A move takes the restore along and raises the epoch.
//!
//! A list that somebody carries here says only that there was such a home once: it may come from a backup that was
//! tried out on a computer that is off now. So a home steps back only for one that answers as home itself. Until then
//! it goes on, asks for the other one, takes no new device, and says so (`other_claim`). A person can settle it:
//! `home_stay` puts this one above.
//!
//! A clock only matters when two backups were restored on computers that know nothing of each other: the one with the
//! later time stays, which may be the wrong one, but it is one. Restoring again on the computer that stepped back
//! goes above what it stepped back for.
//!
//! Versions before claims compare the epoch only. The computer with the higher claim goes above the other's epoch as
//! soon as it sees a list of the other's, and then they step back too.
//!
//! A home computer doesn't wait to be told: at the start, and before it takes a new device, it asks its computers,
//! and looks for another home at the places they and the last home computer were seen (`look_around`). A computer that
//! took over takes no new device until the one before it has come back with its next key (`in_doubt`).
//!
//! Everything here that changes files is done by one helper or command at a time, across processes
//! (`Kit::changing`); homestate.py has a lock of its own, for one whose helper was killed.
//!
//! No key and no recovery code is ever logged or printed by this file, except the code once, in the answer to
//! the backup that made it.

use super::*;
use sb_link::backup::{self, BackupError, RecoveryCode, Sealer};
use sb_link::zeroize::{Zeroize, Zeroizing};
use serde::{Deserialize, Serialize};
use std::io::Write as _;
use std::sync::Weak;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use tokio::io::AsyncWriteExt;

/// The note a computer keeps once it has stopped being the home computer. The server (server/homestate.py) and
/// the hub look for the same file.
pub const MARKER: &str = "home-stepdown.json";
const MOVE_JOURNAL: &str = "home-move.json";
const ARRIVE_JOURNAL: &str = "home-arrive.json";
/// What became of the last move to this computer.
const TAKING: &str = "home-taking.json";
/// There from before this computer stands down until its server was stopped.
const STOPPING: &str = "home-stopping.json";
/// The last list signed here, after another computer became home, until that one has looked at it (`Owed`).
const OWED: &str = "home-owed.json";
/// Where another computer may hold this home's key, and whether that one still has to step back (`Other`).
const OTHER: &str = "home-other.json";
/// Held by the one helper or command on this computer that is changing what makes a computer the home computer.
const CHANGING: &str = "home-change.lock";
/// The home key on the computer that was home, until the new one has proven that it is.
pub const KEPT_KEY: &str = "device.key.kept";
/// The key the old home computer goes on with, made before it steps down.
const NEXT_KEY: &str = "device.key.next";
/// The home key on the computer that takes over, from the moment it arrives until it is this computer's own.
const ARRIVING_KEY: &str = "device.key.home";
const BACKUP_KEY: &str = "backup.key";
/// A list of devices a computer that was not home held when it became home from a backup: looked at once.
const WITNESS: &str = "home-witness.json";
const WITNESSES_MAX: usize = 16;
const INCOMING: &str = "home-incoming";
const OUTGOING: &str = "home-outgoing";
const BACKUPS: &str = "home-backup";

pub const STOOD_DOWN: &str = "This computer was the home computer until it moved. It isn't answering as home.";
pub const MOVING: &str = "The home computer is moving to another computer. Try again when that's done.";
const NO_PARTS: &str = "That computer doesn't have the parts a home computer needs. Install them there first: \
                        install-server.sh --standby";
/// What the status says after a restore until `home_checked`.
pub(super) const CHECK: &str = "This home computer was brought back from a backup, and nobody has checked its list of \
                                devices since. Look at the list with switchboard-node devices and remove what doesn't \
                                belong there. Then run: switchboard-node home checked";
const NOBODY_HOME: &str = "This computer has stepped down and the other computer hasn't confirmed that it took \
                           over, so this computer keeps asking it. To ask now, run: switchboard-node home move \
                           --resume. If the other computer is broken for good, restore a backup here: \
                           switchboard-node home restore <file>";
pub const UNSURE: &str = "This computer took over as the home computer, and the one before it hasn't confirmed that \
                          it stepped back. Turn that computer on, or remove it from your devices, then try again.";

/// Another computer holds a higher claim, and nobody has reached it.
pub const CLAIMED: &str = "Another computer was made the home computer from a backup or a move, and it can't be \
                           reached. This one goes on as the home computer, but adds no devices until that's settled. \
                           Until then, your other computers may still let in a device you remove here. \
                           Turn the other computer on if it should be home. If it was only a trial, keep this one: \
                           switchboard-node home stay";

/// The two folders the server keeps its settings and its state in.
#[derive(Debug, Clone)]
pub struct Folders {
    pub config: PathBuf,
    pub state: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packed {
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Staged {
    /// The hash of the archive that is staged and checked, when one is.
    pub staged: Option<String>,
    /// A server or a hub is running on the state folder.
    pub held: bool,
}

pub type Fut<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Packs and unpacks the home computer's state. The real one runs `server/homestate.py`.
pub trait StateMover: Send + Sync + 'static {
    /// Whether the tool is on this computer.
    fn present(&self) -> bool;
    fn pack<'a>(&'a self, f: &'a Folders, out: &'a Path) -> Fut<'a, Result<Packed, Refusal>>;
    fn stage<'a>(
        &'a self,
        f: &'a Folders,
        archive: &'a Path,
        sha256: Option<&'a str>,
    ) -> Fut<'a, Result<Packed, Refusal>>;
    fn swap<'a>(&'a self, f: &'a Folders) -> Fut<'a, Result<(), Refusal>>;
    fn discard<'a>(&'a self, f: &'a Folders) -> Fut<'a, Result<(), Refusal>>;
    fn status<'a>(&'a self, f: &'a Folders) -> Fut<'a, Result<Staged, Refusal>>;
}

/// The server and the hub on this computer, as one thing to stop and start. The real one runs the installed
/// `switchboard` command with `stop` or `start`.
pub trait Parts: Send + Sync + 'static {
    fn present(&self) -> bool;
    fn run<'a>(&'a self, verb: &'a str) -> Fut<'a, Result<(), String>>;
}

fn kind_of(kind: Option<&str>) -> &'static str {
    match kind {
        Some("held") => "held",
        Some("damaged") => "damaged",
        Some("newer") => "newer",
        Some("nothing") => "nothing",
        Some("unsafe") => "unsafe",
        Some("unreadable") => "unreadable",
        _ => "failed",
    }
}

/// `python homestate.py <verb> --config DIR --state DIR ...`, which prints one line of JSON.
pub struct PyMover {
    tool: PathBuf,
    /// node.json: which Python this computer's helper runs.
    config: PathBuf,
}

impl PyMover {
    async fn run(&self, f: &Folders, verb: &str, more: &[(&str, String)]) -> Result<Value, Refusal> {
        let python = crate::load_raw(&self.config).unwrap_or_default().python();
        let mut cmd = tokio::process::Command::new(&python);
        cmd.arg(&self.tool).arg(verb).arg("--config").arg(&f.config).arg("--state").arg(&f.state);
        for (k, v) in more {
            cmd.arg(k).arg(v);
        }
        let pipe = std::process::Stdio::piped;
        cmd.stdin(std::process::Stdio::null()).stdout(pipe()).stderr(pipe()).kill_on_drop(true);
        let failed = |e: std::io::Error| {
            Refusal::new(
                "failed",
                format!("The home computer's state couldn't be handled: {python} didn't start ({e})."),
            )
        };
        let child = cmd.spawn().map_err(failed)?;
        let _step = crate::unit::Step::new(self.config.parent().unwrap_or(Path::new(".")), child.id());
        let out = child.wait_with_output().await.map_err(failed)?;
        let text = String::from_utf8_lossy(&out.stdout);
        let v = text.lines().rev().find(|l| !l.trim().is_empty()).and_then(|l| serde_json::from_str::<Value>(l).ok());
        match v {
            Some(v) if v["ok"] == true => Ok(v),
            Some(v) => Err(Refusal::new(
                kind_of(v["kind"].as_str()),
                v["error"].as_str().unwrap_or("The home computer's state couldn't be handled.").to_string(),
            )),
            None => {
                Err(Refusal::new("failed", "The home computer's state couldn't be handled: the tool said nothing."))
            }
        }
    }

    fn packed(v: &Value) -> Result<Packed, Refusal> {
        match (v["sha256"].as_str(), v["bytes"].as_u64()) {
            (Some(s), Some(b)) => Ok(Packed { sha256: s.to_string(), bytes: b }),
            _ => {
                Err(Refusal::new("failed", "The home computer's state couldn't be handled: the tool's answer is odd."))
            }
        }
    }
}

impl StateMover for PyMover {
    fn present(&self) -> bool {
        self.tool.is_file()
    }

    fn pack<'a>(&'a self, f: &'a Folders, out: &'a Path) -> Fut<'a, Result<Packed, Refusal>> {
        Box::pin(async move { PyMover::packed(&self.run(f, "pack", &[("--out", out.display().to_string())]).await?) })
    }

    fn stage<'a>(
        &'a self,
        f: &'a Folders,
        archive: &'a Path,
        sha256: Option<&'a str>,
    ) -> Fut<'a, Result<Packed, Refusal>> {
        Box::pin(async move {
            let mut more = vec![("--in", archive.display().to_string())];
            if let Some(s) = sha256 {
                more.push(("--sha256", s.to_string()));
            }
            PyMover::packed(&self.run(f, "stage", &more).await?)
        })
    }

    fn swap<'a>(&'a self, f: &'a Folders) -> Fut<'a, Result<(), Refusal>> {
        Box::pin(async move { self.run(f, "swap", &[]).await.map(|_| ()) })
    }

    fn discard<'a>(&'a self, f: &'a Folders) -> Fut<'a, Result<(), Refusal>> {
        Box::pin(async move { self.run(f, "discard", &[]).await.map(|_| ()) })
    }

    fn status<'a>(&'a self, f: &'a Folders) -> Fut<'a, Result<Staged, Refusal>> {
        Box::pin(async move {
            let v = self.run(f, "status", &[]).await?;
            Ok(Staged { staged: v["staged"].as_str().map(str::to_string), held: v["held"] == true })
        })
    }
}

pub struct CmdParts {
    /// The program and what comes before the verb.
    argv: Vec<String>,
    /// The file that has to be there for the parts to count as installed.
    file: PathBuf,
    /// Where a run of it is written down (unit.rs, `Step`).
    dir: PathBuf,
}

impl Parts for CmdParts {
    fn present(&self) -> bool {
        // (the Linux app had this name once: it is not the server's command)
        self.file.is_file() && !sb_core::linuxname::is_program(&self.file)
    }

    fn run<'a>(&'a self, verb: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(async move {
            let mut cmd = tokio::process::Command::new(&self.argv[0]);
            // (nothing of what it prints is read: a part it starts must not keep this waiting on an open pipe)
            let null = std::process::Stdio::null;
            cmd.args(&self.argv[1..]).arg(verb).stdin(null()).stdout(null()).stderr(null()).kill_on_drop(true);
            let failed = |e: std::io::Error| format!("{} didn't start ({e})", self.argv[0]);
            let mut child = cmd.spawn().map_err(failed)?;
            let _step = crate::unit::Step::new(&self.dir, child.id());
            let ran = tokio::time::timeout(Duration::from_secs(180), child.wait()).await;
            match ran {
                Err(_) => Err(format!("{} {verb} didn't finish", self.argv[0])),
                Ok(Err(e)) => Err(failed(e)),
                Ok(Ok(st)) if st.success() => Ok(()),
                Ok(Ok(st)) => Err(format!("{} {verb} ended with {st}", self.argv[0])),
            }
        })
    }
}

/// What moving, copying and restoring the home computer work with on this computer.
pub struct Kit {
    pub folders: Folders,
    pub mover: Arc<dyn StateMover>,
    pub parts: Arc<dyn Parts>,
    /// Held by the one move, backup or restore that is under way.
    pub(super) one: tokio::sync::Mutex<()>,
    /// The move, backup or restore somebody here asked for, while it runs.
    job: Mutex<Option<Job>>,
    /// What came of the last one when nobody was watching any more and it failed: (what, why).
    unseen: Mutex<Option<(&'static str, String)>>,
    /// A recovery code that was made and has not reached anybody yet: the next backup's answer carries it. In
    /// memory only.
    new_code: Mutex<Option<RecoveryCode>>,
    /// The first look at the files has been taken, and what a stopped helper left was seen to.
    looked: AtomicBool,
    /// `recover` is at work.
    recovering: AtomicBool,
    /// Held while this home computer's claim is looked at to change it or to step back.
    pub(super) claiming: Mutex<()>,
    /// The highest claim of another home that somebody carried here, and where that home was last seen.
    claimed: Mutex<Option<(Claim, Vec<SocketAddr>)>>,
    /// Another computer is home now, and the note that says so could not be saved: that home, and its claim.
    down: Mutex<Option<(DeviceId, Claim)>>,
    /// This computer just took over from a home computer that had stepped down.
    arrived: AtomicBool,
    /// `finish_stop` is at work.
    stopping: AtomicBool,
    /// `tell_the_home_after` is at work.
    telling: AtomicBool,
    /// While the home computer is moving, nobody is paired or removed.
    frozen: AtomicBool,
    /// Until then the files are not looked at: an answer is on its way to the computer that asked.
    hold: Mutex<Option<Instant>>,
    /// Where a test stops a move, as a power cut would.
    #[cfg(test)]
    pub stop_at: Mutex<Option<&'static str>>,
    /// Where a test holds a move until it says go on.
    #[cfg(test)]
    pub hold_at: Mutex<Option<&'static str>>,
    /// Which save a test makes fail, as a full disk would.
    #[cfg(test)]
    pub full_at: Mutex<Option<&'static str>>,
    /// The computers of a test are all on one machine, and its list says where this one is there.
    #[cfg(test)]
    pub one_machine: bool,
    #[cfg(test)]
    pub short_probes: AtomicBool,
}

/// How long one process waits for another that changes the same files.
const TURN: Duration = Duration::from_secs(10);

pub(super) struct Changing(Option<std::fs::File>);

impl Drop for Changing {
    fn drop(&mut self) {
        if let Some(f) = &self.0 {
            let _ = f.unlock();
        }
    }
}

/// One move, backup or restore. It runs in a task of its own; whoever asked, or asks again, watches it.
struct Job {
    /// "move", "backup" or "restore".
    what: &'static str,
    /// Exactly what was asked, to know the same question when it is asked again.
    same: String,
    since: u64,
    done: tokio::sync::watch::Receiver<Option<Result<Value, Refusal>>>,
}

impl Job {
    fn running(&self) -> bool {
        self.done.has_changed().is_ok() && self.done.borrow().is_none()
    }

    fn busy(&self) -> Refusal {
        let doing = match self.what {
            "move" => "The home computer is being moved right now.",
            "backup" => "A backup is being made right now.",
            _ => "A backup is being restored right now.",
        };
        Refusal::new("busy", format!("{doing} See how far it is: switchboard-node home status"))
    }
}

impl Kit {
    fn probe_wait(&self, usual: Duration) -> Duration {
        #[cfg(test)]
        if self.short_probes.load(Ordering::SeqCst) {
            return usual.min(Duration::from_millis(500));
        }
        usual
    }

    /// From the environment: `SWITCHBOARD_HOMESTATE` names homestate.py and `SWITCHBOARD_HOME_PARTS` the program
    /// that stops and starts the server and the hub, for a setup beside the installed one. Without them, where
    /// the installer puts both.
    pub fn new(places: &Places, env: &dyn Fn(&str) -> Option<String>) -> Kit {
        let dir = |p: &Path| p.parent().map(Path::to_path_buf).unwrap_or_default();
        let folders = Folders { config: dir(&places.server_json), state: dir(&places.paired) };
        let home = crate::home();
        let app = if cfg!(windows) {
            env("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| home.join("AppData/Local")).join("Switchboard")
        } else {
            home.join(".local/share/switchboard")
        };
        let tool = env("SWITCHBOARD_HOMESTATE")
            .map(PathBuf::from)
            .unwrap_or_else(|| app.join("app").join("server").join("homestate.py"));
        let parts = match env("SWITCHBOARD_HOME_PARTS") {
            Some(p) => CmdParts { argv: vec![p.clone()], file: PathBuf::from(p), dir: dir(&places.config) },
            None if cfg!(windows) => {
                let script = app.join("switchboard.ps1");
                let argv = ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File"];
                CmdParts {
                    argv: argv.iter().map(|s| s.to_string()).chain([script.display().to_string()]).collect(),
                    file: script,
                    dir: dir(&places.config),
                }
            }
            None => {
                let script = home.join(".local/bin/switchboard");
                CmdParts { argv: vec![script.display().to_string()], file: script, dir: dir(&places.config) }
            }
        };
        Kit::with(folders, Arc::new(PyMover { tool, config: places.config.clone() }), Arc::new(parts))
    }

    /// Nothing to pack with and nothing to stop or start: this computer can keep no copy of a home computer
    /// and cannot become one.
    pub fn none(places: &Places) -> Kit {
        struct Absent;
        impl StateMover for Absent {
            fn present(&self) -> bool {
                false
            }
            fn pack<'a>(&'a self, _: &'a Folders, _: &'a Path) -> Fut<'a, Result<Packed, Refusal>> {
                Box::pin(async { Err(Refusal::new("no_parts", "The home computer's parts aren't on this computer.")) })
            }
            fn stage<'a>(
                &'a self,
                _: &'a Folders,
                _: &'a Path,
                _: Option<&'a str>,
            ) -> Fut<'a, Result<Packed, Refusal>> {
                Box::pin(async { Err(Refusal::new("no_parts", "The home computer's parts aren't on this computer.")) })
            }
            fn swap<'a>(&'a self, _: &'a Folders) -> Fut<'a, Result<(), Refusal>> {
                Box::pin(async { Err(Refusal::new("no_parts", "The home computer's parts aren't on this computer.")) })
            }
            fn discard<'a>(&'a self, _: &'a Folders) -> Fut<'a, Result<(), Refusal>> {
                Box::pin(async { Ok(()) })
            }
            fn status<'a>(&'a self, _: &'a Folders) -> Fut<'a, Result<Staged, Refusal>> {
                Box::pin(async { Ok(Staged::default()) })
            }
        }
        impl Parts for Absent {
            fn present(&self) -> bool {
                false
            }
            fn run<'a>(&'a self, _: &'a str) -> Fut<'a, Result<(), String>> {
                Box::pin(async { Ok(()) })
            }
        }
        let dir = |p: &Path| p.parent().map(Path::to_path_buf).unwrap_or_default();
        let folders = Folders { config: dir(&places.server_json), state: dir(&places.paired) };
        Kit::with(folders, Arc::new(Absent), Arc::new(Absent))
    }

    pub fn with(folders: Folders, mover: Arc<dyn StateMover>, parts: Arc<dyn Parts>) -> Kit {
        Kit {
            folders,
            mover,
            parts,
            one: tokio::sync::Mutex::new(()),
            job: Mutex::new(None),
            unseen: Mutex::new(None),
            new_code: Mutex::new(None),
            looked: AtomicBool::new(false),
            recovering: AtomicBool::new(false),
            claiming: Mutex::new(()),
            claimed: Mutex::new(None),
            down: Mutex::new(None),
            arrived: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            telling: AtomicBool::new(false),
            frozen: AtomicBool::new(false),
            hold: Mutex::new(None),
            #[cfg(test)]
            stop_at: Mutex::new(None),
            #[cfg(test)]
            hold_at: Mutex::new(None),
            #[cfg(test)]
            full_at: Mutex::new(None),
            #[cfg(test)]
            one_machine: false,
            #[cfg(test)]
            short_probes: AtomicBool::new(false),
        }
    }

    /// Whether this computer could take over as the home computer.
    pub fn can_host(&self) -> bool {
        self.mover.present() && self.parts.present()
    }

    pub(super) fn one_machine(&self) -> bool {
        #[cfg(test)]
        return self.one_machine;
        #[cfg(not(test))]
        false
    }

    pub fn frozen(&self) -> bool {
        self.frozen.load(Ordering::SeqCst)
    }

    pub(super) fn held_back(&self) -> bool {
        self.hold.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| Instant::now() < t)
    }

    /// A move that was started here and is not finished.
    pub(super) fn unfinished(&self) -> bool {
        self.file(MOVE_JOURNAL).exists()
    }

    /// At each look at the files: a move that a stopped helper left half done still holds pairing back.
    pub(super) fn look(&self) {
        if self.unfinished() {
            self.frozen.store(true, Ordering::SeqCst);
        } else if self.one.try_lock().is_ok() {
            self.frozen.store(false, Ordering::SeqCst); // (ended by a restore in a process of its own)
        }
    }

    /// The note that this computer is not home any more, also when it could not be saved.
    pub(super) fn stood_down(&self) -> Option<StoodDown> {
        let note = stood_down(&self.folders.config).map(|mut n| {
            if n.why == "moving" && !self.unfinished() {
                n.why = "moved".into(); // (the move was ended by hand: there is nothing to resume)
            }
            n
        });
        note.or_else(|| {
            let (home, Claim { restore, epoch, .. }) = (*self.down.lock().unwrap_or_else(|e| e.into_inner()))?;
            let (home, why) = (home.to_string(), "superseded".into());
            Some(StoodDown { v: 1, why, at: 0, home, epoch, restore, move_id: String::new() })
        })
    }

    /// Saves a note that could not be saved when this computer stood down.
    pub(super) fn note_again(&self) {
        let mut down = self.down.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((home, claim)) = *down
            && write_marker(&self.folders.config, "superseded", &home, claim, "").is_ok()
        {
            *down = None;
        }
    }

    pub(super) fn arriving(&self) -> bool {
        self.file(ARRIVE_JOURNAL).try_exists().unwrap_or(true)
    }

    fn arrival(&self) -> Result<Option<ArriveJournal>, Refusal> {
        // The file itself keeps this computer from starting as home, even when damaged.
        match std::fs::read(self.file(ARRIVE_JOURNAL)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Ok(raw) => match serde_json::from_slice::<ArriveJournal>(&raw) {
                Ok(j) if j.v == 1 && matches!(j.state.as_str(), "committing" | "keyed") => Ok(Some(j)),
                _ => Err(Refusal::new("damaged", "Check the home takeover record and the helper version.")),
            },
            Err(e) => {
                Err(Refusal::new("unreadable", format!("The record of taking over as home can't be read ({e}).")))
            }
        }
    }

    /// Whether this computer took over a moment ago, asked once.
    pub(super) fn just_arrived(&self) -> bool {
        self.arrived.swap(false, Ordering::SeqCst)
    }

    /// Whether this computer took over and has not started as the home computer since.
    pub(super) fn takes_over_now(&self) -> bool {
        self.arrived.load(Ordering::SeqCst)
    }

    /// The right to change what makes this computer the home computer: one helper or command at a time, whichever
    /// process it is. (Where no lock can be made, this process's own locks have to do.)
    pub(super) async fn changing(&self, most: Duration) -> Result<Changing, Refusal> {
        let end = Instant::now() + most;
        loop {
            let file = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(self.file(CHANGING));
            let Ok(f) = file else { return Ok(Changing(None)) };
            if !matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock)) {
                return Ok(Changing(Some(f)));
            }
            if Instant::now() >= end {
                return Err(Refusal::new("busy", "A move, a backup or a restore is under way here."));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn other(&self) -> Other {
        load(&self.file(OTHER)).unwrap_or_default()
    }

    /// At the first look of this process: copies of the state that a stopped helper was packing or unpacking are
    /// removed. (`home restore` can unpack one in a process of its own, so a fresh one there is left alone.)
    pub(super) fn tidy(&self) {
        if !self.unfinished() {
            let _ = std::fs::remove_dir_all(self.folders.state.join(OUTGOING));
        }
        let incoming = self.folders.state.join(INCOMING);
        let fresh = std::fs::metadata(incoming.join("restore.tar"))
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|d| d < Duration::from_secs(600)));
        if !fresh {
            let _ = std::fs::remove_dir_all(incoming);
        }
    }

    pub(super) fn first_look(&self) -> bool {
        !self.looked.swap(true, Ordering::SeqCst)
    }

    /// Writes down how far a move is.
    async fn note(&self, j: &MoveJournal) -> Result<(), Refusal> {
        self.test_full(&j.state)?;
        save(&self.file(MOVE_JOURNAL), j)?;
        #[cfg(test)]
        while *self.hold_at.lock().unwrap() == Some(j.state.as_str()) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Ok(())
    }

    #[cfg(test)]
    fn test_full(&self, step: &str) -> Result<(), Refusal> {
        match *self.full_at.lock().unwrap() == Some(step) {
            true => {
                Err(Refusal::new("save", format!("{step} couldn't be saved (the disk is full). Nothing was changed.")))
            }
            false => Ok(()),
        }
    }
    #[cfg(not(test))]
    fn test_full(&self, _: &str) -> Result<(), Refusal> {
        Ok(())
    }

    /// `test_full` for a save whose refusal is the system's own.
    fn test_save(&self, what: &str) -> std::io::Result<()> {
        self.test_full(what).map_err(|e| std::io::Error::other(e.to_string()))
    }

    fn hold_for(&self, d: Duration) {
        *self.hold.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now() + d);
    }

    fn file(&self, name: &str) -> PathBuf {
        self.folders.config.join(name)
    }

    #[cfg(test)]
    fn stops_at(&self, step: &'static str) -> bool {
        *self.stop_at.lock().unwrap() == Some(step)
    }
    /// A build for trying things out can be told to end, as a power cut would end it, at one step of a move
    /// (SWITCHBOARD_NODE_DIE_AT=packed | stepped_down | committing | committed). A release build has none of this.
    #[cfg(all(not(test), debug_assertions))]
    fn stops_at(&self, step: &'static str) -> bool {
        if std::env::var("SWITCHBOARD_NODE_DIE_AT").is_ok_and(|v| v == step) {
            log(format!("keys: ending here, at the step \"{step}\", because SWITCHBOARD_NODE_DIE_AT says so"));
            std::process::exit(86);
        }
        false
    }
    #[cfg(all(not(test), not(debug_assertions)))]
    fn stops_at(&self, _: &'static str) -> bool {
        false
    }
}

// ---- the note of a computer that is no longer home -------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoodDown {
    pub v: u32,
    /// `moving` (a move is under way), `moved`, or `superseded` (another computer answers as this home).
    pub why: String,
    pub at: u64,
    /// The home this computer was.
    #[serde(default)]
    pub home: String,
    #[serde(default)]
    pub epoch: u64,
    /// The restore this computer stepped back for, if it was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore: Option<Restore>,
    /// The move that took it away.
    #[serde(default)]
    pub move_id: String,
}

/// The note in `config`, if there is one. A note that is there and cannot be read still counts.
pub fn stood_down(config: &Path) -> Option<StoodDown> {
    let unreadable = || StoodDown {
        v: 1,
        why: "unreadable".into(),
        at: 0,
        home: String::new(),
        epoch: 0,
        restore: None,
        move_id: String::new(),
    };
    match std::fs::read(config.join(MARKER)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => Some(unreadable()),
        Ok(raw) => Some(serde_json::from_slice(&raw).unwrap_or_else(|_| unreadable())),
    }
}

fn write_marker(config: &Path, why: &str, home: &DeviceId, claim: Claim, move_id: &str) -> std::io::Result<()> {
    let Claim { restore, epoch, .. } = claim;
    let (home, move_id) = (home.to_string(), move_id.to_string());
    let note = StoodDown { v: 1, why: why.into(), at: unix_now(), home, epoch, restore, move_id };
    // (forced to the disk before the name exists: this is the step everything after it relies on)
    Store::new(config.join(MARKER)).private().put_json(&note, true)
}

fn clear_marker(config: &Path) {
    let _ = std::fs::remove_file(config.join(MARKER));
}

/// What a person is told on a computer that stood down.
pub fn stood_down_line(note: &StoodDown) -> String {
    match note.why.as_str() {
        "moving" => format!("{STOOD_DOWN} The move isn't finished: switchboard-node home move --resume"),
        "superseded" => format!(
            "{STOOD_DOWN} Another computer answers as the home computer now (it was moved there, or brought back \
             there from a backup). To use this computer again, pair it with the home computer: switchboard-node \
             pair <code or link>"
        ),
        _ => STOOD_DOWN.to_string(),
    }
}

// ---- small things ----------------------------------------------------------------------------------------------

fn hex(bytes: &[u8]) -> Zeroizing<String> {
    let mut out = Zeroizing::new(String::with_capacity(bytes.len() * 2));
    for b in bytes {
        out.push(char::from_digit(u32::from(b >> 4), 16).unwrap_or('0'));
        out.push(char::from_digit(u32::from(b & 15), 16).unwrap_or('0'));
    }
    out
}

fn unhex32(text: &str) -> Option<Zeroizing<[u8; 32]>> {
    let t = text.as_bytes();
    if t.len() != 64 {
        return None;
    }
    let mut out = Zeroizing::new([0u8; 32]);
    for (i, pair) in t.chunks(2).enumerate() {
        let hi = char::from(pair[0]).to_digit(16)?;
        let lo = char::from(pair[1]).to_digit(16)?;
        out[i] = (hi * 16 + lo) as u8;
    }
    Some(out)
}

/// Writes zeros over one of the key files this file makes, then removes it. Only those names, only in `dir`.
fn scrub(dir: &Path, name: &str) {
    const MINE: [&str; 6] = ["device.key", "device.key.bak", NEXT_KEY, ARRIVING_KEY, KEPT_KEY, BACKUP_KEY];
    if !MINE.contains(&name) {
        return;
    }
    let p = dir.join(name);
    if let Ok(meta) = std::fs::metadata(&p)
        && meta.is_file()
        && let Ok(mut f) = std::fs::OpenOptions::new().write(true).open(&p)
    {
        let _ = f.write_all(&vec![0u8; meta.len().min(4096) as usize]);
        let _ = f.sync_all();
    }
    let _ = std::fs::remove_file(&p);
}

/// A key file of this file's own: 32 bytes, for this user only, on the disk before the name exists.
fn put_key(path: &Path, key: &DeviceKey) -> std::io::Result<()> {
    Store::new(path).private().put(key.secret_bytes(), true)
}

fn read_key(path: &Path) -> Option<DeviceKey> {
    let mut raw = std::fs::read(path).ok()?;
    let key: Option<[u8; 32]> = raw.as_slice().try_into().ok();
    raw.zeroize();
    key.map(DeviceKey::from_bytes)
}

/// A folder of this file's own inside the state folder, for this user only.
fn private_dir(state: &Path, name: &str) -> std::io::Result<PathBuf> {
    let d = state.join(name);
    std::fs::create_dir_all(&d)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
    }
    Ok(d)
}

fn private_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
}

fn load<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    Store::new(path).private().load_json::<T>().0
}

/// A list in `WITNESS`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Witness {
    #[serde(flatten)]
    pub list: Envelope,
    /// The last home computer here that looked at it and took what counts for it. It isn't shown to that one again. It
    /// is to the next one: the same backup may be restored here once more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told: Option<Claim>,
}

/// The lists in `WITNESS`, the last one kept first. Versions before 0.9.24 kept one.
pub(super) fn witnesses(path: &Path) -> Vec<Witness> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum File {
        Many(Vec<Witness>),
        One(Witness),
    }
    match load(path) {
        Some(File::Many(l)) => l,
        Some(File::One(e)) => vec![e],
        None => vec![],
    }
}

/// The lists to keep of `held`, which this computer has just now, and `old`, which it kept before. Only the newest one
/// of each home computer: it says all that the ones before it say. Those that a home computer here has used are never
/// dropped. Of the others there are `WITNESSES_MAX`, and the ones kept longest go first.
pub(super) fn keep(home: &DeviceId, held: &[Arc<Roster>], old: Vec<Witness>) -> Vec<Witness> {
    let held = held.iter().map(|r| Witness { list: r.envelope.clone(), told: None });
    let mut out: Vec<(roster::Stamp, Witness)> = vec![];
    for w in held.chain(old) {
        let Ok(stamp) = roster::verify(&w.list, home, None).map(|r| r.stamp()) else { continue };
        // (versions before claims have an epoch only, which any of them may have raised)
        let named = stamp.restore.is_some() || stamp.turn != 0;
        let same = |s: &roster::Stamp| s.claim().same_home(&stamp.claim()) && (named || s.epoch == stamp.claim().epoch);
        match out.iter_mut().find(|(s, _)| same(s)) {
            Some((s, kept)) => {
                let told = kept.told.or(w.told);
                if stamp > *s {
                    (*s, *kept) = (stamp, w);
                }
                kept.told = told;
            }
            None => out.push((stamp, w)),
        }
    }
    let mut room = WITNESSES_MAX;
    out.retain(|(_, w)| {
        w.told.is_some() || {
            let fits = room > 0;
            room = room.saturating_sub(1);
            fits
        }
    });
    out.into_iter().map(|(_, w)| w).collect()
}

fn save<T: Serialize>(path: &Path, v: &T) -> Result<(), Refusal> {
    Store::new(path)
        .private()
        .put_json(v, true)
        .map_err(|e| Refusal::new("save", format!("{} couldn't be saved ({e}). Nothing was changed.", path.display())))
}

// ---- asking another computer -----------------------------------------------------------------------------------

/// One question to a computer's own surface over a tunnel to it.
async fn own_ask(
    tunnel: &Tunnel,
    method: &str,
    path: &str,
    body: Option<&[u8]>,
    secs: u64,
) -> Result<(u16, Value), String> {
    let asked = async {
        let mut s = tunnel.open().await?;
        sb_link::tunnel::write_header(&mut s, Target::Own).await?;
        sb_link::http1::ask(&mut s, method, path, body, 64 * 1024).await
    };
    let a = tokio::time::timeout(Duration::from_secs(secs), asked)
        .await
        .map_err(|_| "it didn't answer".to_string())?
        .map_err(|e| e.to_string())?;
    Ok((a.status, a.json().unwrap_or(Value::Null)))
}

/// Sends a file as the body of `home/receive`.
async fn own_send(tunnel: &Tunnel, path: &str, file: &Path, bytes: u64) -> Result<(u16, Value), String> {
    let sent = async {
        let mut s = tunnel.open().await?;
        sb_link::tunnel::write_header(&mut s, Target::Own).await?;
        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: own\r\nConnection: close\r\nContent-Type: application/octet-stream\r\n\
             Content-Length: {bytes}\r\n\r\n"
        );
        s.write_all(head.as_bytes()).await?;
        let mut f = tokio::fs::File::open(file).await?;
        tokio::io::copy(&mut f, &mut s).await?;
        s.flush().await?;
        let head = sb_link::http1::read_head(&mut s).await?;
        let body = sb_link::http1::read_body(&mut s, &head, 64 * 1024).await?;
        Ok::<_, std::io::Error>((head.status(), serde_json::from_slice(&body).unwrap_or(Value::Null)))
    };
    // (an hour: a home computer's state can be large, and the link slow)
    tokio::time::timeout(Duration::from_secs(3600), sent)
        .await
        .map_err(|_| "it took too long".to_string())?
        .map_err(|e| e.to_string())
}

/// Whether the computer that answers as `home` says that the move `move_id` made it home.
async fn says_it_holds(tunnel: &Tunnel, home: &DeviceId, move_id: &str) -> bool {
    let said = own_ask(tunnel, "GET", "/own/v1/home/holds", None, 15).await;
    !move_id.is_empty()
        && said.is_ok_and(|(status, v)| {
            status == 200
                && v["home"] == home.to_string()
                && v["moves"].as_array().is_some_and(|m| m.iter().any(|m| m == move_id))
        })
}

/// The new home took over and has not shown it yet.
fn unheard(j: &MoveJournal) -> Refusal {
    Refusal::new(
        "unsure",
        format!(
            "{} was given the key, but it hasn't answered as the home computer yet. This computer keeps the key until \
             it has, and keeps asking. If {0} is broken for good, restore a backup here: switchboard-node home \
             restore <file>",
            j.target.name
        ),
    )
}

/// Waits for a tunnel to connect. Err(true): the other side refused this computer; Err(false): not reached.
async fn wait_up(tunnel: &Tunnel, most: Duration) -> Result<(), bool> {
    let end = Instant::now() + most;
    loop {
        let s = tunnel.status();
        if s.connected {
            return Ok(());
        }
        if s.refused {
            return Err(true);
        }
        if Instant::now() >= end {
            return Err(false);
        }
        tokio::time::sleep(Duration::from_millis(if cfg!(test) { 10 } else { 50 })).await;
    }
}

/// An endpoint of its own for one errand, with a tunnel to one computer. It answers nobody.
struct Line {
    ep: Arc<LinkEndpoint>,
    tunnel: Arc<Tunnel>,
    task: JoinHandle<()>,
}

impl Line {
    async fn open(shared: &Shared, key: &DeviceKey, mut peer: Peer) -> Result<Line, String> {
        if let Some(cfg) = shared.config()
            && matches!(cfg.relay.as_deref(), Some("tailscale" | "same_network"))
        {
            peer.relay = None;
        }
        // (on a port of its own: the port this computer is known at is where the others look for home)
        let mut options = shared.options(&peer.relay, false, false);
        options.bind = options.bind.map(|a| SocketAddr::new(a.ip(), 0));
        let ep = LinkEndpoint::bind(key, options, Arc::new(Nobody))
            .await
            .map_err(|e| format!("the endpoint couldn't start ({e})"))?;
        let tunnel = Tunnel::new(ep.clone(), peer);
        let task = tokio::spawn(tunnel.clone().run());
        Ok(Line { ep, tunnel, task })
    }

    async fn close(self) {
        self.tunnel.close();
        self.task.abort();
        self.ep.close().await;
    }
}

/// A tunnel from an endpoint that is running anyway.
struct Borrowed {
    tunnel: Arc<Tunnel>,
    task: JoinHandle<()>,
}

impl Borrowed {
    fn open(ep: &Arc<LinkEndpoint>, peer: Peer) -> Borrowed {
        let tunnel = Tunnel::new(ep.clone(), peer);
        let task = tokio::spawn(tunnel.clone().run());
        Borrowed { tunnel, task }
    }
}

impl Drop for Borrowed {
    fn drop(&mut self) {
        self.tunnel.close();
        self.task.abort();
    }
}

// ---- what is written down ----------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TargetRow {
    id: DeviceId,
    name: String,
    #[serde(default)]
    machine: Option<String>,
    #[serde(default)]
    addrs: Vec<SocketAddr>,
    #[serde(default)]
    relay: Option<String>,
}

impl TargetRow {
    fn peer(&self) -> Peer {
        Peer { id: self.id, relay: self.relay.clone(), addrs: self.addrs.clone() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MoveJournal {
    v: u32,
    state: String,
    /// This move's own id, which the other computer writes down with what became of it.
    #[serde(default)]
    move_id: String,
    home: DeviceId,
    target: TargetRow,
    retire: bool,
    epoch: u64,
    started: u64,
    #[serde(default)]
    sha256: String,
    #[serde(default)]
    bytes: u64,
    /// When the server and the hub here were stopped, in milliseconds since 1970: where the gap starts.
    #[serde(default)]
    stopped_ms: u64,
    /// The id of the key this computer goes on with.
    #[serde(default)]
    next: Option<DeviceId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ArriveJournal {
    v: u32,
    /// `committing` until the key is this computer's own, then `keyed`.
    state: String,
    home: DeviceId,
    /// The epoch the list is signed with from here on.
    epoch: u64,
    /// The key this computer had, which the list of devices names and must not any more.
    #[serde(default)]
    was: Option<DeviceId>,
    #[serde(default)]
    old_id: Option<DeviceId>,
    #[serde(default)]
    old_name: String,
    #[serde(default)]
    old_machine: Option<String>,
    #[serde(default)]
    retire: bool,
    /// From a backup, and when.
    #[serde(default)]
    restored: Option<u64>,
    /// What makes the claim from here on (sb-link roster.rs `Claim`). A move brings the restore with the files.
    #[serde(default)]
    restore: Option<Restore>,
    #[serde(default)]
    turn: u64,
    #[serde(default)]
    move_id: String,
    /// The moves that made the computer before this one home.
    #[serde(default)]
    moves: Vec<String>,
}

/// What became of the last move to this computer (`home-taking.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Taking {
    v: u32,
    move_id: String,
    /// `started`, `committed` or `undone`.
    state: String,
    /// The moves that made this home computer home, wherever it was then: the newest is last.
    #[serde(default)]
    moves: Vec<String>,
    /// The computer that was home, when it is to leave the list for good.
    #[serde(default)]
    leaves: Option<DeviceId>,
}

/// Where the home computers before the one in use were, one entry for each list held of them, the last one first.
pub(super) fn homes_before(cache: &RosterCache) -> Vec<Vec<SocketAddr>> {
    let Some(now) = cache.stamp().map(|s| s.claim()) else { return vec![] };
    let mut places: Vec<Vec<SocketAddr>> = vec![];
    for l in cache.all().iter().rev().filter(|l| l.stamp().claim() < now) {
        let addrs = l.device(&cache.home()).map(|d| d.addrs.clone()).unwrap_or_default();
        if !addrs.is_empty() && !places.contains(&addrs) {
            places.push(addrs);
        }
    }
    places
}

/// What a computer that stepped back still has to show the one that is home now: that one may have been brought back
/// from a backup, and what was removed here since may be written nowhere else.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Owed {
    v: u32,
    home: String,
    list: Envelope,
    #[serde(default)]
    relay: Option<String>,
    #[serde(default)]
    addrs: Vec<SocketAddr>,
}

/// Another computer that may hold this home's key (`home-other.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Other {
    v: u32,
    /// The key the computer that was home goes on with, until it has been here with it: before that it may still
    /// not know that it isn't home, or may be brought back as home.
    #[serde(default)]
    old: Option<DeviceId>,
    /// Where it answered as home.
    #[serde(default)]
    addrs: Vec<SocketAddr>,
}

/// How many moves are remembered.
const MOVES_KEPT: usize = 50;

/// A move's id: nothing in it means anything.
fn new_move_id() -> String {
    DeviceKey::generate().id().to_string()
}

#[derive(Serialize, Deserialize)]
struct BackupKeyFile {
    v: u32,
    salt: String,
    key: String,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// What a move is asked to do.
#[derive(Debug, Clone)]
pub enum MoveAsk {
    To { id: DeviceId, retire: bool },
    Resume,
    ResumeConfirmed,
    Undo,
    UndoConfirmed,
    TakeBack,
}

// ---- the computer that is asked to take over --------------------------------------------------------------------

/// Answers the `home/` routes of this computer's own surface (own.rs), for the home computer it is paired with.
pub(super) struct Taker {
    pub shared: Weak<Shared>,
    pub home: DeviceId,
}

fn gone() -> own::MoveNo {
    (axum::http::StatusCode::SERVICE_UNAVAILABLE, "failed", "This computer's helper is stopping.".into())
}

fn conflict(r: Refusal) -> own::MoveNo {
    (axum::http::StatusCode::CONFLICT, r.kind, r.text)
}

/// Runs what the home computer asked for to its end, also when the connection it asked over is lost.
async fn on_its_own(
    work: impl Future<Output = Result<Value, own::MoveNo>> + Send + 'static,
) -> Result<Value, own::MoveNo> {
    tokio::spawn(work).await.unwrap_or_else(|e| {
        Err((axum::http::StatusCode::INTERNAL_SERVER_ERROR, "failed", format!("It stopped unexpectedly ({e}).")))
    })
}

impl own::Moves for Taker {
    fn home(&self) -> Option<DeviceId> {
        Some(self.home)
    }

    fn can_host(&self) -> bool {
        self.shared.upgrade().is_some_and(|s| s.kit.can_host())
    }

    fn status(&self) -> own::MoveFut<'_> {
        Box::pin(async move {
            let s = self.shared.upgrade().ok_or_else(gone)?;
            let can = s.kit.can_host();
            let st = if can { s.kit.mover.status(&s.kit.folders).await.map_err(conflict)? } else { Staged::default() };
            let state = match st.staged.is_some() {
                _ if s.has_taken_over(&self.home, "") => "committed",
                true => "staged",
                false => "idle",
            };
            Ok(json!({"ok": true, "state": state, "staged": st.staged, "held": st.held, "can_host": can,
                      "keeps_moves": true, "version": crate::VERSION}))
        })
    }

    fn receive(&self, sha256: String, move_id: String, body: axum::body::Body) -> own::MoveFut<'_> {
        Box::pin(async move {
            let s = self.shared.upgrade().ok_or_else(gone)?;
            on_its_own(
                async move { s.take_state(&sha256, &move_id, body, Duration::from_secs(60)).await.map_err(conflict) },
            )
            .await
        })
    }

    fn commit(&self, ask: Value) -> own::MoveFut<'_> {
        Box::pin(async move {
            let s = self.shared.upgrade().ok_or_else(gone)?;
            let bad = |why: &str| (axum::http::StatusCode::BAD_REQUEST, "bad_request", why.to_string());
            let staged = ask["staged"].as_str().ok_or_else(|| bad("The request doesn't say what is staged."))?;
            let epoch = ask["epoch"].as_u64().ok_or_else(|| bad("The request doesn't say which epoch."))?;
            let key = ask["key"].as_str().and_then(unhex32).ok_or_else(|| bad("The request carries no key."))?;
            let key = DeviceKey::from_bytes(*key);
            if key.id() != self.home {
                // (the caller is the home computer, so this is a mistake and not an attack; still nothing is done)
                return Err((
                    axum::http::StatusCode::FORBIDDEN,
                    "bad_key",
                    "That isn't the home computer's key.".into(),
                ));
            }
            let old = &ask["old"];
            let journal = ArriveJournal {
                v: 1,
                state: "committing".into(),
                home: self.home,
                epoch: epoch.saturating_add(1),
                was: None,
                old_id: old["id"].as_str().and_then(|s| s.parse::<DeviceId>().ok()).filter(DeviceId::is_key),
                old_name: old["name"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(64).collect(),
                old_machine: old["machine"].as_str().filter(|m| sb_hub::ticket::valid_machine(m)).map(str::to_string),
                retire: ask["retire"] == true,
                restored: None,
                restore: None,
                turn: roster::random_id(),
                move_id: ask["move"].as_str().unwrap_or("").to_string(),
                moves: ask["moves"].as_array().map_or(vec![], |a| {
                    a.iter().filter_map(|m| m.as_str()).take(MOVES_KEPT).map(str::to_string).collect()
                }),
            };
            let staged = staged.to_string();
            on_its_own(async move { s.arrive(&staged, journal, key).await.map_err(conflict) }).await
        })
    }

    fn discard(&self, move_id: String) -> own::MoveFut<'_> {
        Box::pin(async move {
            let s = self.shared.upgrade().ok_or_else(gone)?;
            let home = self.home;
            on_its_own(async move {
                let _one = s
                    .kit
                    .one
                    .try_lock()
                    .map_err(|_| conflict(Refusal::new("busy", "This computer is busy with it.")))?;
                let _files = s.kit.changing(TURN).await.map_err(conflict)?;
                // (also when it has the key and only still answers as the computer it was)
                if s.has_taken_over(&home, &move_id) {
                    return Err(conflict(Refusal::new("committed", "This computer has taken over already.")));
                }
                // On the disk before the answer: the key may still be on its way here, and it comes too late now.
                let before = s.kit.taking();
                if before.state == "started" && !move_id.is_empty() && before.move_id != move_id {
                    return Ok(json!({"ok": true})); // (nothing of that move is here: what is staged is a newer one's)
                }
                let undone = Taking { v: 1, move_id, state: "undone".into(), moves: before.moves, leaves: None };
                save(&s.kit.file(TAKING), &undone).map_err(conflict)?;
                if s.kit.mover.present() {
                    s.kit.mover.discard(&s.kit.folders).await.map_err(conflict)?;
                }
                log("keys: the home computer called its move off: what it had sent was thrown away");
                Ok(json!({"ok": true}))
            })
            .await
        })
    }
}

/// Answers the computers on this home computer's list about the moves that made it home (own.rs).
pub(super) struct Holder(pub Weak<Shared>);

impl own::Holds for Holder {
    fn holds(&self) -> Result<Value, own::MoveNo> {
        let s = self.0.upgrade().ok_or_else(gone)?;
        // (this is the proof the old home computer wipes its key on: the key and the files have to be on the disk)
        let kept = |id: &DeviceId| !s.kit.arriving() && read_key(&s.places.key).is_some_and(|k| k.id() == *id);
        let id = s.runtime().filter(|r| r.home.is_some() && kept(&r.id)).map(|r| r.id.to_string());
        Ok(json!({"ok": true, "home": id, "moves": s.kit.taking().moves}))
    }

    fn left(&self, caller: DeviceId) -> Result<Value, own::MoveNo> {
        let s = self.0.upgrade().ok_or_else(gone)?;
        let not = |why: &str| conflict(Refusal::new("nothing", why));
        if s.kit.taking().leaves != Some(caller) {
            return Err(not("This computer isn't leaving."));
        }
        let rt = s.runtime().ok_or_else(gone)?;
        let home = rt.home.as_ref().ok_or_else(|| not("This isn't the home computer."))?;
        home.paired.remove(&caller).map_err(|e| {
            conflict(Refusal::new("save", format!("The list of paired devices couldn't be saved ({e}).")))
        })?;
        log(format!("keys: the computer that was home before ({}) has left the list", caller.short()));
        let (s, rt) = (s.clone(), rt.clone());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(500)).await; // (the answer goes out first)
            rt.ep.cut(&caller);
            s.publish(&rt).await;
        });
        Ok(json!({"ok": true}))
    }
}

impl Kit {
    fn stop_is_due(&self) -> bool {
        self.down.lock().unwrap_or_else(|e| e.into_inner()).is_some()
            || (self.file(STOPPING).exists() && stood_down(&self.folders.config).is_some_and(|n| n.why == "superseded"))
    }

    fn taking(&self) -> Taking {
        load(&self.file(TAKING)).unwrap_or_default()
    }
}

impl Shared {
    /// Whether this computer has the home's key as its own, or is on its way there: a move can't be undone here then.
    fn has_taken_over(&self, home: &DeviceId, move_id: &str) -> bool {
        let t = self.kit.taking();
        self.kit.arriving()
            || (t.state == "committed" && !move_id.is_empty() && t.move_id == move_id)
            || read_key(&self.places.key).is_some_and(|k| k.id() == *home)
    }

    /// "keys" in the server's settings, as this helper acts on it: a computer that stood down, or that is half
    /// way through taking over, is not home whatever the settings say.
    pub fn mode(&self) -> Mode {
        if self.kit.stood_down().is_some() || self.kit.arriving() {
            return Mode::Off;
        }
        read_mode(&self.places.server_json)
    }

    /// The home computer's state arrives: written to a file of this computer's own, then staged and checked.
    pub(super) async fn take_state(
        &self,
        sha256: &str,
        move_id: &str,
        body: axum::body::Body,
        idle: Duration,
    ) -> Result<Value, Refusal> {
        use futures_util::StreamExt;
        if !self.kit.can_host() {
            return Err(Refusal::new(
                "no_parts",
                NO_PARTS.replace("That computer", "This computer").replace(" there", ""),
            ));
        }
        let _one = self.kit.one.try_lock().map_err(|_| Refusal::new("busy", "This computer is busy with it."))?;
        let _files = self.kit.changing(TURN).await?;
        if self.kit.arriving() {
            return Err(Refusal::new("committed", "This computer has taken over already."));
        }
        let before = self.kit.taking();
        if !move_id.is_empty() && before.move_id == move_id && before.state != "started" {
            return Err(Refusal::new("nothing", "That move was called off."));
        }
        let taking =
            Taking { v: 1, move_id: move_id.into(), state: "started".into(), moves: before.moves, leaves: None };
        save(&self.kit.file(TAKING), &taking)?;
        let failed = |e: std::io::Error| Refusal::new("failed", format!("The state couldn't be written here ({e})."));
        let dir = private_dir(&self.kit.folders.state, INCOMING).map_err(failed)?;
        let file = dir.join("state.tar");
        let received = async {
            let mut out = tokio::fs::File::from_std(private_file(&file)?);
            let mut stream = body.into_data_stream();
            let mut n = 0u64;
            let mut until = tokio::time::Instant::now() + idle;
            while let Some(chunk) = tokio::time::timeout_at(until, stream.next())
                .await
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "The transfer stalled."))?
            {
                let chunk = chunk.map_err(std::io::Error::other)?;
                if chunk.is_empty() {
                    continue;
                }
                until = tokio::time::Instant::now() + idle;
                n += chunk.len() as u64;
                out.write_all(&chunk).await?;
            }
            out.flush().await?;
            out.sync_all().await?;
            Ok::<u64, std::io::Error>(n)
        }
        .await;
        let staged = match received {
            Ok(_) => self.kit.mover.stage(&self.kit.folders, &file, Some(sha256)).await,
            Err(e) => Err(failed(e)),
        };
        let _ = std::fs::remove_file(&file);
        let p = staged?;
        log(format!(
            "keys: the home computer sent its state ({} bytes). It is staged and checked; nothing here has changed.",
            p.bytes
        ));
        Ok(json!({"ok": true, "staged": p.sha256, "bytes": p.bytes}))
    }

    /// This computer becomes the home computer: everything that has to be on disk is, before the answer goes out.
    async fn arrive(
        self: &Arc<Shared>,
        staged: &str,
        mut journal: ArriveJournal,
        key: DeviceKey,
    ) -> Result<Value, Refusal> {
        let _one = self.kit.one.try_lock().map_err(|_| Refusal::new("busy", "This computer is busy with it."))?;
        let _files = self.kit.changing(TURN).await?;
        let _busy = self.busy.lock().await;
        let taking = self.kit.taking();
        if taking.move_id != journal.move_id || taking.state == "undone" {
            return Err(Refusal::new("nothing", "That move was called off, so this computer doesn't take over."));
        }
        if self.has_taken_over(&journal.home, &journal.move_id) {
            return Err(Refusal::new("committed", "This computer has taken over already."));
        }
        let st = self.kit.mover.status(&self.kit.folders).await?;
        if st.staged.as_deref() != Some(staged) {
            return Err(Refusal::new("nothing", "What the home computer sent isn't staged on this computer any more."));
        }
        if st.held {
            return Err(Refusal::new(
                "held",
                "A Switchboard server is running on this computer. Stop it first: switchboard stop",
            ));
        }
        journal.was = self.runtime().map(|r| r.id).or_else(|| read_key(&self.places.key).map(|k| k.id()));
        let epoch = journal.epoch;
        save(&self.kit.file(ARRIVE_JOURNAL), &journal)?;
        if let Err(e) = put_key(&self.kit.file(ARRIVING_KEY), &key) {
            let _ = std::fs::remove_file(self.kit.file(ARRIVE_JOURNAL));
            return Err(Refusal::new("save", format!("The key couldn't be saved here ({e}). Nothing was changed.")));
        }
        drop(key);
        if !self.settle_locked().await? || read_key(&self.places.key).is_none_or(|k| k.id() != journal.home) {
            scrub(&self.kit.folders.config, ARRIVING_KEY);
            return Err(Refusal::new("failed", "This computer couldn't finish taking over."));
        }
        self.kit.arrived.store(true, Ordering::SeqCst);
        // The answer first; then this helper starts again as the home computer, and the server and the hub with it.
        self.kit.hold_for(Duration::from_millis(400));
        let me = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(450)).await;
            // (the port this computer answered on as an ordinary computer can take a moment to come free)
            for _ in 0..20 {
                me.tick().await;
                if me.over.load(Ordering::SeqCst) {
                    return;
                }
                if me.runtime().is_some_and(|rt| rt.home.is_some()) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            me.start_parts().await;
        });
        Ok(json!({"ok": true, "epoch": epoch, "id": journal.home.to_string()}))
    }

    pub(super) async fn start_parts(&self) {
        match self.kit.parts.run("start").await {
            Ok(()) => log("keys: started the server and the hub on this computer"),
            Err(e) => log(format!("keys: the server and the hub did not start ({e}). Start them: switchboard start")),
        }
    }

    /// Finishes taking over, if this computer was stopped half way through it. Called with `busy` and `changing` held.
    pub(super) async fn settle_locked(&self) -> Result<bool, Refusal> {
        let path = self.kit.file(ARRIVE_JOURNAL);
        let Some(mut j) = self.kit.arrival()? else { return Ok(false) };
        let config = &self.kit.folders.config;
        let arriving = self.kit.file(ARRIVING_KEY);
        if j.state == "committing" {
            let Some(key) = read_key(&arriving) else {
                if arriving.try_exists().unwrap_or(true) {
                    return Err(Refusal::new("unreadable", "The arriving home key can't be read. Try again later."));
                }
                // stopped before the key was on disk: nothing was changed, and the home computer still holds it
                let _ = std::fs::remove_file(&path);
                return Ok(false);
            };
            if key.id() != j.home {
                return Err(Refusal::new("damaged", "The arriving key does not match the home takeover record."));
            }
            if self.kit.mover.status(&self.kit.folders).await?.staged.is_some() {
                // the lists held here are shown to the home computer that comes in their place (`ask_witnesses`)
                let witness = self.kit.file(WITNESS);
                let held = RosterCache::load(&self.places.roster, j.home).all();
                let lists = keep(&j.home, &held, witnesses(&witness));
                if !lists.is_empty() {
                    save(&witness, &lists)?;
                }
                self.kit.mover.swap(&self.kit.folders).await?;
            }
            let no = |e: std::io::Error| Refusal::new("save", format!("The key couldn't be saved here ({e})."));
            DeviceKey::install(&self.places.key, &key).map_err(no)?;
            j.state = "keyed".into();
            save(&path, &j)?;
        }
        scrub(config, ARRIVING_KEY);
        scrub(config, KEPT_KEY); // (this computer was home before, and is again)
        if j.restored.is_none() {
            let mut moves = std::mem::take(&mut j.moves);
            moves.push(j.move_id.clone());
            moves.drain(..moves.len().saturating_sub(MOVES_KEPT));
            let leaves = j.old_id.filter(|_| j.retire);
            let taking = Taking { v: 1, move_id: j.move_id.clone(), state: "committed".into(), moves, leaves };
            save(&self.kit.file(TAKING), &taking)?;
        }
        // this computer is the hub's own machine now, and its link goes to the hub here
        let mut cfg = self.config().unwrap_or_default();
        // (where the home computer was until now: another one may still answer there, `ask_other_homes`)
        let mut addrs = cfg.home.take().map(|h| h.addrs).unwrap_or_else(|| self.kit.other().addrs);
        if j.restored.is_some() {
            addrs.extend(load::<MoveJournal>(&self.kit.file(MOVE_JOURNAL)).map(|m| m.target.addrs).unwrap_or_default());
        }
        save(&self.kit.file(OTHER), &Other { v: 1, old: j.old_id.filter(|_| j.restored.is_none()), addrs })?;
        cfg.home = None;
        cfg.hub = self.ports.hub_now().to_string();
        crate::save_to(&self.places.config, &cfg)
            .map_err(|e| Refusal::new("save", format!("The settings couldn't be saved ({e}).")))?;
        let paired = Paired::load(&self.places.paired);
        let listed =
            |e: std::io::Error| Refusal::new("save", format!("The list of paired devices couldn't be saved ({e})."));
        if let Some(was) = &j.was {
            paired.remove(was).map_err(listed)?;
        }
        paired.remove(&j.home).map_err(listed)?;
        // (one that retires is on the list until it has heard that this computer is home, and says so)
        if let Some(id) = j.old_id {
            let name = if j.old_name.trim().is_empty() {
                "the computer that was home".to_string()
            } else {
                j.old_name.clone()
            };
            paired
                .add(Device {
                    id,
                    name,
                    kind: Kind::Computer,
                    machine: j.old_machine.clone(),
                    paired: unix_now(),
                    via: Via::Upgrade,
                })
                .map_err(listed)?;
        }
        let store = Store::new(&self.places.roster_state).private().bak(Bak::Fresh);
        let mut c = store.load_json::<Counters>().0.unwrap_or_default();
        let held = RosterCache::load(&self.places.roster, j.home).stamp();
        c.upgrade(&paired).map_err(|why| Refusal::new("unreadable", why))?;
        c.restore = c.claim().restore;
        if let Some(at) = j.restored {
            // what is taken from the others from now on (`adopt`): what happened to that home after the backup
            let Claim { restore, epoch, turn } = c.claim();
            let seen = held.unwrap_or(roster::Stamp { restore, epoch, turn, seq: c.seq, at: 0 });
            let known = paired
                .read_list()
                .map_err(|why| Refusal::new("unreadable", why))?
                .iter()
                .map(|d| (d.id, d.paired))
                .collect();
            c.lines.retain(|l| l.seen.restore != seen.restore);
            c.lines.push(Lineage { seen, known });
            let over = c.lines.len().saturating_sub(LINES_MAX);
            c.lines.drain(..over);
            c.restored = Some(at);
            c.check = true;
        }
        if let Some(at) = j.restored {
            // (above the restore the backup itself comes from, whatever this computer's clock says)
            let r = j.restore.unwrap_or(Restore { at, id: 0 });
            if c.restore.is_none_or(|was| was.id != r.id) {
                let at = c.restore.map_or(r.at, |was| r.at.max(was.at.saturating_add(1)));
                c.restore = Some(Restore { at, id: r.id });
            }
        }
        (c.v, c.turn) = (1, j.turn);
        c.epoch = c.epoch.max(j.epoch).max(held.map_or(0, |s| s.epoch + 1));
        c.above = None;
        store
            .put_json(&c, true)
            .map_err(|e| Refusal::new("save", format!("The list's numbers couldn't be saved ({e}).")))?;
        if j.restored.is_some() {
            // a move that was under way here ended with the restore
            let _ = std::fs::remove_file(self.kit.file(MOVE_JOURNAL));
            scrub(config, NEXT_KEY);
            let _ = std::fs::remove_dir_all(self.kit.folders.state.join(OUTGOING));
        }
        clear_marker(config);
        *self.kit.down.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let _ = std::fs::remove_file(&path);
        log(match (&j.restored, j.old_name.is_empty()) {
            (Some(_), _) => {
                format!("keys: this computer is the home computer now ({}), brought back from a backup", j.home.short())
            }
            (None, true) => format!("keys: this computer is the home computer now ({})", j.home.short()),
            (None, false) => format!(
                "keys: this computer is the home computer now ({}), moved here from {}",
                j.home.short(),
                j.old_name
            ),
        });
        if j.retire
            && let Some(m) = &j.old_machine
        {
            log(format!(
                "keys: {m} was retired with the move: forget it at the hub when it runs (switchboard forget {m})"
            ));
        }
        Ok(true)
    }

    // ---- the computer that is home: what it is shown ---------------------------------------------------------

    /// A list of devices signed with this home computer's own key, shown to it by another device: whose it is
    /// decides who is home (`weigh`).
    pub(super) fn home_sees(self: &Arc<Shared>, envelope: &Envelope) -> Result<bool, RosterError> {
        self.home_sees_from(envelope, false)
    }

    /// `live`: it comes from the computer itself that answers as home with this list.
    fn home_sees_from(self: &Arc<Shared>, envelope: &Envelope, live: bool) -> Result<bool, RosterError> {
        // (stopping, or not started yet: nobody has looked at the list)
        let Some(rt) = self.runtime() else { return Err(RosterError::NotSaved) };
        // (its date doesn't matter here. A list that was signed while a clock was ahead says who is home and which
        // devices were removed as well as any other, and the clock here may be the wrong one. Phones are added by it
        // only in the first days after a restore, by the clock here.)
        let theirs = roster::verify(envelope, &rt.id, None)?;
        let seen: Vec<_> = theirs.device(&rt.id).map(|d| d.addrs.clone()).unwrap_or_default();
        self.weigh(&rt, theirs.stamp().claim(), Some(&theirs), (!live).then_some(seen))?;
        Ok(false)
    }

    /// Another computer answered as this home, or did once, with this claim. Of two claims the higher one is home
    /// (sb-link roster.rs `Claim`), whoever asked: this computer steps back, or it goes above the other's epoch, which
    /// is all that versions before claims look at. One that was brought back from a backup also takes what the other's
    /// list says (`adopt`), if that comes from the home the backup was made on. Err(NotSaved): it could not, and has to
    /// be shown the list again. Err(NotUsed): the list comes from another restore, and nothing was taken from it.
    ///
    /// `carried`: only its list got here, and that is where it was last seen. This computer never steps back for that
    /// alone: it asks there, and says that it was told so.
    ///
    /// Two can't both step back: a claim only ever rises, is on the disk before anybody is told, and stays as it is
    /// from the moment its computer steps back. All of that happens under `claiming`.
    fn weigh(
        self: &Arc<Shared>,
        rt: &Arc<Runtime>,
        theirs: Claim,
        list: Option<&Roster>,
        carried: Option<Vec<SocketAddr>>,
    ) -> Result<(), RosterError> {
        let Some(home) = &rt.home else { return Ok(()) };
        let _one = self.kit.claiming.lock().unwrap_or_else(|e| e.into_inner());
        if self.kit.stood_down().is_some() {
            return Ok(());
        }
        if rt.stopped.load(Ordering::SeqCst) {
            return Err(RosterError::NotSaved); // (the files are another one's by now)
        }
        let store = Store::new(&self.places.roster_state).private().bak(Bak::Fresh);
        let (c, how) = store.load_json::<Counters>();
        if how == sb_core::durable::Status::Broken && store.kept().is_none() {
            return Err(RosterError::NotSaved); // (there, and it will not open just now)
        }
        let mut c = c.unwrap_or_default();
        let mine = self.claim_now(rt);
        if theirs > mine {
            if let Some(addrs) = carried {
                let mut claimed = self.kit.claimed.lock().unwrap_or_else(|e| e.into_inner());
                let known = claimed.as_ref().map(|(c, _)| *c);
                if known == Some(theirs) && !addrs.is_empty() {
                    *claimed = Some((theirs, addrs)); // (it may have moved to another network since)
                } else if known.is_none_or(|c| theirs > c) {
                    *claimed = Some((theirs, addrs));
                    log(format!("keys: {CLAIMED}"));
                    let (me, r) = (self.clone(), rt.clone());
                    tokio::spawn(async move { me.ask_other_homes(&r).await });
                }
                return Err(RosterError::NotUsed);
            }
            // (the one that is home now shows its list, and a list names the places its home is at. What it hears from
            // here so far is a claim)
            if let (Some(l), Some(mine)) = (list, home.held.get()) {
                let addrs = l.device(&rt.id).map(|d| d.addrs.clone()).unwrap_or_default();
                self.owe(rt, &mine, addrs);
            }
            self.stand_down(&rt.id, theirs);
            return Ok(());
        }
        if theirs.same_home(&mine) {
            return Ok(()); // (a list this home signed itself)
        }
        c.upgrade(&home.paired).map_err(|_| RosterError::NotSaved)?;
        // (a restore that is still to come was noted with a wrong clock: then nobody is added)
        let days = |t: u64| t.saturating_sub(3600)..t.saturating_add(roster::HONOURED);
        let recent = c.restored.is_some_and(|t| days(t).contains(&self.clock.now()));
        let line = list.and_then(|l| c.lines.iter().position(|line| line.signed(&l.stamp())));
        let mut done = Ok(());
        if line.is_none() && list.is_some() && theirs.restore != mine.restore {
            done = Err(RosterError::NotUsed);
        }
        let newer = list.zip(line).filter(|(l, i)| l.stamp() > c.lines[*i].seen);
        // (a device that follows another restore is told in the first days that this one is home, and one that follows
        // a home this one was put above after that too: `home_shown`, which answers lists of the last seven days)
        // (its epoch only rises. Versions before claims have no other number, so a lower one may be a list from here)
        let over = c.over.iter().any(|o| o.same_home(&theirs) && o.epoch <= theirs.epoch);
        let tell = (over || (done.is_err() && recent)) && list.is_some_and(|l| Some(l.stamp()) != c.above);
        if newer.is_none() && !tell && theirs.epoch < mine.epoch {
            return done;
        }
        if let Some((l, i)) = newer {
            match self.adopt(rt, home, l, &mut c.lines[i], recent) {
                Ok(()) => c.lines[i].seen = l.stamp(),
                Err(e) => {
                    log(format!(
                        "keys: what it says could not all be saved ({e}): it is taken again when it is shown again"
                    ));
                    done = Err(RosterError::NotSaved);
                }
            }
        }
        c.above = list.map(|l| l.stamp()).or(c.above);
        (c.v, c.restore, c.turn) = (1, mine.restore, mine.turn);
        c.epoch = mine.epoch.max(theirs.epoch.saturating_add(1));
        if let Err(e) = store.put_json(&c, true) {
            log(format!("keys: {} could not be saved ({e})", self.places.roster_state.display()));
            done = Err(RosterError::NotSaved);
        }
        let (me, r) = (self.clone(), rt.clone());
        tokio::spawn(async move { me.publish(&r).await });
        done
    }

    /// A list shown by a device this home computer refuses (sb-link endpoint.rs `show`): the only way a list
    /// gets here from the devices of a home computer that replaced this one, since this one knows none of them.
    /// It is looked at as any list shown to this home is, which believes only what this home's own key signed.
    /// The caller gets an answer in one case: this home took its changes from that very list or went above it, or was
    /// put above the home that signed it (`home_stay`), so the caller is a device of the other home and can carry the
    /// list signed here back to it. Anybody else is told nothing.
    ///
    /// The list has to be from the last seven days: a home that is on signs every six hours, and what a device that
    /// was removed long ago holds is older. One with a time still to come gets no answer either. One that was removed
    /// since, and holds a list of the other home from these days, does get the answer: nothing here tells it from a
    /// device in use.
    ///
    /// Another computer that answers as this home (`ask_other_homes`) is told the claim here, signed: that names no
    /// device. One that would have to step back for it isn't told by a computer that is stepping back itself.
    ///
    /// `as_home` is no proof against a paired device that lies: it can send the list it holds with it.
    pub(super) fn home_shown(self: &Arc<Shared>, bytes: &[u8]) -> Option<Vec<u8>> {
        #[derive(Deserialize)]
        struct Shown {
            #[serde(flatten)]
            list: Envelope,
            #[serde(default)]
            as_home: bool,
        }
        let shown: Shown = serde_json::from_slice(bytes).ok()?;
        let seen = self.home_sees_from(&shown.list, shown.as_home);
        let rt = self.runtime()?;
        let home = rt.home.as_ref()?;
        let list = roster::verify(&shown.list, &rt.id, None).ok()?;
        let (theirs, mine) = (list.stamp(), self.claim_now(&rt));
        if shown.as_home {
            let tell = if mine > theirs.claim() { self.kit.stood_down().is_none() } else { mine != theirs.claim() };
            return tell.then(|| roster::sign_claim(&home.key, mine).ok()).flatten().and_then(|e| {
                // (what the list says couldn't be saved here just now: the other one shows it again)
                let later = matches!(seen, Err(RosterError::NotSaved));
                let mut v = serde_json::to_value(&e).ok()?;
                if later {
                    v["later"] = true.into();
                }
                serde_json::to_vec(&v).ok()
            });
        }
        let (now, at) = (self.clock.now(), list.body.at);
        let recent = !list.stale(now) && at <= now.saturating_add(roster::AHEAD_MAX);
        if !matches!(seen, Ok(_) | Err(RosterError::NotUsed)) || !recent {
            return None;
        }
        let c = Store::new(&self.places.roster_state).private().bak(Bak::Fresh).load_json::<Counters>().0?;
        if c.above != Some(theirs) || self.kit.stood_down().is_some() {
            return None;
        }
        let held = home.held.get()?;
        if held.stamp() <= theirs || held.stamp().claim() != mine {
            return None; // (the list that says what was taken is not signed yet: the device asks again)
        }
        serde_json::to_vec(&held.envelope).ok()
    }

    /// Takes what a list made after the backup says: devices from the backup that it no longer names are removed, at
    /// any time. Phones it names and that were never removed here are added, if it is `recent`. A computer paired
    /// after the backup has no link at the hub here, so it is named in the log and has to be paired again.
    /// Err: a change could not be saved. The others were made, and it can be called again.
    fn adopt(
        self: &Arc<Shared>,
        rt: &Arc<Runtime>,
        home: &HomeSide,
        theirs: &Roster,
        line: &mut Lineage,
        recent: bool,
    ) -> std::io::Result<()> {
        let mut done = Ok(());
        log(format!(
            "keys: another device holds a list of devices made after the backup (number {}), so this home computer \
             takes what it says",
            theirs.body.seq
        ));
        for d in home.paired.read_list().map_err(std::io::Error::other)? {
            if theirs.device(&d.id).is_some() {
                continue;
            }
            // paired here after this home computer was brought back: no older list knows it
            if !line.known.contains(&(d.id, d.paired)) {
                continue;
            }
            match self.kit.test_save("removal").and_then(|()| home.paired.expel(&d.id)) {
                Ok(_) => {
                    rt.ep.cut(&d.id);
                    log(format!("{} (it was removed after the backup was made)", removed_line(Some(&d), &d.id)));
                }
                Err(e) => done = Err(e),
            }
        }
        // (and the hub forgets the computers among them)
        let (me, r) = (self.clone(), rt.clone());
        tokio::spawn(async move { me.finish_removals(&r).await });
        rt.ep.sweep();
        for d in theirs.body.devices.iter().filter(|d| d.id != rt.id) {
            if !recent || home.paired.get(&d.id).is_some() || home.paired.gone(&d.id) {
                continue;
            }
            if d.kind == Kind::Phone {
                let device = Device {
                    id: d.id,
                    name: d.name.clone(),
                    kind: d.kind,
                    machine: None,
                    paired: unix_now(),
                    via: Via::Link,
                };
                let entry = (device.id, device.paired);
                match home.paired.add(device) {
                    Ok(()) => {
                        line.known.push(entry);
                        log(format!(
                            "keys: {} ({}) was paired after the backup was made, and is paired again",
                            d.name,
                            d.id.short()
                        ));
                    }
                    Err(e) => done = Err(e),
                }
            } else {
                log(format!(
                    "keys: the computer {} ({}) was paired after the backup was made. Pair it again: switchboard-node \
                     pair <code or link>",
                    d.name,
                    d.id.short()
                ));
            }
        }
        let now = home.paired.read_list().map_err(std::io::Error::other)?;
        line.known.retain(|k| now.iter().any(|d| (d.id, d.paired) == *k));
        done
    }

    /// Called with `claiming` held, once.
    fn stand_down(self: &Arc<Shared>, id: &DeviceId, theirs: Claim) {
        let config = &self.kit.folders.config;
        // Before the note, so that a helper that stops in between knows that the server is still to be stopped.
        if let Err(e) = save(&self.kit.file(STOPPING), &json!({"v": 1, "at": unix_now()})) {
            log(format!("keys: {}", e.text));
        }
        match write_marker(config, "superseded", id, theirs, "") {
            Ok(()) => log(format!(
                "keys: {STOOD_DOWN} Another computer has proven with the home computer's key that it is home now (epoch \
                 {}): the home computer was moved, or brought back from a backup, somewhere else.",
                theirs.epoch
            )),
            Err(e) => {
                log(format!("keys: {STOOD_DOWN} The note that says so could not be saved yet ({e})."));
                *self.kit.down.lock().unwrap_or_else(|e| e.into_inner()) = Some((*id, theirs));
            }
        }
        self.reload.notify_one();
        tokio::spawn(self.clone().stop_server());
        tokio::spawn(self.clone().tell_the_home_after());
    }

    /// Notes that the computer that is home now has to be shown `list`, the last one signed here.
    fn owe(&self, rt: &Runtime, list: &Roster, addrs: Vec<SocketAddr>) {
        let (home, relay) = (rt.id.to_string(), rt.relay.0.clone());
        let owed = Owed { v: 1, home, list: list.envelope.clone(), relay, addrs };
        if let Err(e) = save(&self.kit.file(OWED), &owed) {
            log(format!("keys: {}", e.text));
        }
    }

    /// On a computer that stepped back: shows the last list signed here to the computer that is home now, until that one
    /// has looked at it. The list only goes to whoever proves that it holds this home's key.
    async fn tell_the_home_after(self: Arc<Shared>) {
        if self.kit.telling.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut wait = if cfg!(test) { Duration::from_millis(500) } else { Duration::from_secs(5) };
        while let Some(owed) = load::<Owed>(&self.kit.file(OWED)) {
            if self.over.load(Ordering::SeqCst) {
                break;
            }
            // (home again: the list is among those it looks at itself)
            let done = self.kit.stood_down().is_none() && matches!(self.role(), Role::Home);
            if done || self.has_looked_at(&owed).await {
                let _ = std::fs::remove_file(self.kit.file(OWED));
                break;
            }
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(Duration::from_secs(600));
        }
        self.kit.telling.store(false, Ordering::SeqCst);
    }

    async fn has_looked_at(&self, owed: &Owed) -> bool {
        let Ok(id) = owed.home.parse::<DeviceId>() else { return true };
        let Ok(mine) = roster::verify(&owed.list, &id, None) else { return true };
        let e = &owed.list;
        let body = json!({"v": e.v, "body": e.body, "sig": e.sig, "as_home": true}).to_string();
        let peer = Peer { id, relay: owed.relay.clone(), addrs: owed.addrs.clone() };
        let Ok(line) = Line::open(self, &DeviceKey::generate(), peer.clone()).await else { return false };
        let said = tokio::time::timeout(Duration::from_secs(8), line.ep.show(&peer, body.as_bytes())).await;
        line.close().await;
        let Ok(Ok(said)) = said else { return false };
        let later = serde_json::from_slice::<Value>(&said).is_ok_and(|v| v["later"] == true);
        // (a version before claims says it with its list)
        let theirs = serde_json::from_slice::<Envelope>(&said).ok().and_then(|e| {
            roster::verify_claim(&e, &id).or_else(|_| roster::verify(&e, &id, None).map(|r| r.stamp().claim())).ok()
        });
        !later && theirs.is_some_and(|c| c > mine.stamp().claim())
    }

    /// Stops the server of a computer that stood down, and tries again until that worked.
    async fn stop_server(self: Arc<Shared>) {
        if self.kit.stopping.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut wait = if cfg!(test) { Duration::from_millis(500) } else { Duration::from_secs(5) };
        while let Err(e) = self.kit.parts.run("stop").await {
            log(format!(
                "keys: the server and the hub here could not be stopped ({e}). They do not answer as home while the note is there."
            ));
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(Duration::from_secs(300));
            if !self.kit.stop_is_due() {
                break; // (home again)
            }
        }
        let _ = std::fs::remove_file(self.kit.file(STOPPING));
        self.kit.stopping.store(false, Ordering::SeqCst);
    }

    /// At the start: a helper before this one stood down and was stopped before the server was.
    pub(super) fn finish_stop(self: &Arc<Shared>) {
        tokio::spawn(self.clone().tell_the_home_after());
        if self.kit.stop_is_due() {
            tokio::spawn(self.clone().stop_server());
        } else {
            let _ = std::fs::remove_file(self.kit.file(STOPPING));
        }
    }

    /// The home computer asks the computers on its list which list they hold, and so hears of a newer one made
    /// by another holder of its key. Run at the start, and now and then.
    /// True when one of them answered.
    pub(super) async fn ask_witnesses(self: &Arc<Shared>, rt: &Arc<Runtime>) -> bool {
        // the lists this computer held before it became the home computer
        let witness = self.kit.file(WITNESS);
        let mut lists = witnesses(&witness);
        let Some(home) = &rt.home else { return true };
        let mine = self.claim_now(rt);
        let mut changed = false;
        // (all of them are kept. One that was not used, because what it says couldn't be saved just now or it is for
        // another restore here, is looked at again)
        for w in lists.iter_mut().filter(|w| w.told.is_none_or(|t| !t.same_home(&mine))) {
            // (a home computer that has stepped back, or was stopped, takes nothing from any list)
            let used = self.home_sees(&w.list).is_ok() && self.kit.stood_down().is_none();
            if used && !rt.stopped.load(Ordering::SeqCst) {
                (w.told, changed) = (Some(mine), true);
            }
        }
        if changed {
            let _ = save(&witness, &lists);
        }
        let Some(held) = home.held.get() else { return false };
        let others: Vec<_> = held.body.devices.iter().filter(|d| d.id != rt.id && d.kind == Kind::Computer).collect();
        // (opening it compares the two lists, which is the whole point; the stream itself is not used)
        let wait = if cfg!(test) { Duration::from_millis(2500) } else { Duration::from_secs(8) };
        let asked = others.iter().map(|d| tokio::time::timeout(wait, home.witness.open(d)));
        let heard = futures_util::future::join_all(asked).await.iter().any(|r| matches!(r, Ok(Ok(_))));
        home.witness.drop_all();
        heard || others.is_empty()
    }

    /// Asks for another computer that answers as this home, wherever one of this home's computers or the home itself
    /// was last seen: it is shown the list this one holds, and answers with its claim. Both look at the two claims
    /// the same way (`weigh`).
    async fn ask_other_homes(self: &Arc<Shared>, rt: &Arc<Runtime>) {
        let Some(held) = rt.home.as_ref().and_then(|h| h.held.get()) else { return };
        let mine = rt.ep.addrs();
        let mut places: Vec<(Option<String>, Vec<SocketAddr>)> = vec![];
        let listed = held.body.devices.iter().filter(|d| d.kind == Kind::Computer).map(|d| d.addrs.clone());
        let claimed = self.kit.claimed.lock().unwrap_or_else(|e| e.into_inner()).clone().map(|(_, a)| a);
        for mut addrs in claimed.into_iter().chain([self.kit.other().addrs]).chain(listed) {
            addrs.retain(|a| !mine.contains(a) && !places.iter().any(|(_, p)| p.contains(a)));
            if !addrs.is_empty() && places.len() < 12 {
                places.push((None, addrs));
            }
        }
        if rt.relay.0.is_some() {
            places.push((rt.relay.0.clone(), vec![])); // (whichever of the two the relay knows by this id)
        }
        // (an older version sees a list like any other: it steps back for a higher epoch, and says nothing)
        let e = &held.envelope;
        let Ok(body) = serde_json::to_vec(&json!({"v": e.v, "body": e.body, "sig": e.sig, "as_home": true})) else {
            return;
        };
        let (held, mine_now) = (&*held, self.claim_now(rt));
        // (each on an endpoint of its own, with a key made for it: a computer can't call its own id)
        let ask = |(relay, addrs): (Option<String>, Vec<SocketAddr>)| {
            let body = &body;
            async move {
                let peer = Peer { id: rt.id, relay, addrs };
                let at = peer.addrs.clone();
                let line = Line::open(self, &DeviceKey::generate(), peer.clone()).await.ok()?;
                let wait = if cfg!(test) { Duration::from_millis(2500) } else { Duration::from_secs(5) };
                let said = tokio::time::timeout(wait, line.ep.show(&peer, body)).await;
                line.close().await;
                let said = said.ok()?.ok()?;
                let later = serde_json::from_slice::<Value>(&said).is_ok_and(|v| v["later"] == true);
                Some((serde_json::from_slice::<Envelope>(&said).ok()?, later, at))
            }
        };
        for (e, later, at) in futures_util::future::join_all(places.into_iter().map(ask)).await.into_iter().flatten() {
            match roster::verify_claim(&e, &rt.id) {
                Ok(theirs) => {
                    if later && theirs > mine_now {
                        self.owe(rt, held, at.clone()); // (it knows the list, and couldn't save what it says)
                    }
                    drop(self.weigh(rt, theirs, None, None))
                }
                Err(_) => drop(self.home_sees_from(&e, true)), // (an older version that took this one's changes sends its list)
            }
        }
    }

    /// On a device that follows a home computer that took another one's place: shows the list it holds where the one
    /// before was. That one may have been started again since, with some of the devices, on a network where only this
    /// device can reach both. It looks at the list as at any other, and says that it was told (`weigh`).
    /// This goes on after every move too, since the lists before are never dropped: a look every ten minutes.
    pub(super) async fn tell_homes_before(&self, rt: &Runtime) {
        let Some(m) = &rt.member else { return };
        for addrs in homes_before(&m.cache) {
            let Some(held) = m.cache.get() else { return };
            let Ok(body) = serde_json::to_vec(&held.envelope) else { return };
            // (each on an endpoint of its own: all of them have this id, so the first to answer would be the only one
            // told, and the tunnel to the home computer in use never learns of these places)
            let peer = Peer { id: m.home.id, relay: None, addrs };
            let Ok(line) = Line::open(self, &DeviceKey::generate(), peer.clone()).await else { continue };
            let said = tokio::time::timeout(Duration::from_secs(8), line.ep.show(&peer, &body)).await;
            line.close().await;
            // (it was put above the home in use, and says so with its own list. The home in use is shown that one next)
            if let Ok(Ok(said)) = said
                && let Ok(theirs) = serde_json::from_slice::<Envelope>(&said)
            {
                let _ = take_roster(&m.cache, &m.blocks, Some(&rt.ep), &theirs, self.clock.now());
            }
        }
    }

    /// Looks for a home computer that replaced this one, unless that was done less than `fresh` ago. True when one
    /// of this home's computers answered.
    ///
    /// The other one is shown the list held here. As long as that is not signed with the claim of now (right after a
    /// restore it is the one from the backup), it says nothing new there, so such a look doesn't count: the next one
    /// is made in full.
    pub(super) async fn look_around(self: &Arc<Shared>, rt: &Arc<Runtime>, fresh: Duration) -> bool {
        let Some(home) = &rt.home else { return true };
        let mut looked = home.looked.lock().await;
        if looked.is_some_and(|t| t.elapsed() < fresh) {
            return true;
        }
        let signed = home.held.get().is_some_and(|l| l.stamp().claim() == self.claim_now(rt));
        let (heard, ()) = tokio::join!(self.ask_witnesses(rt), self.ask_other_homes(rt));
        if signed {
            *looked = Some(Instant::now());
        }
        heard && signed
    }

    /// Whether the computer that was home before this one may still come back as home: it has not been here with its
    /// new key, and is still on the list.
    pub(super) fn in_doubt(&self, rt: &Runtime) -> bool {
        let mut other = self.kit.other();
        let (Some(home), Some(old)) = (&rt.home, other.old) else { return false };
        if home.paired.get(&old).is_some() && rt.ep.last_seen(&old).is_none() {
            return true;
        }
        other.old = None;
        let _ = save(&self.kit.file(OTHER), &other);
        false
    }

    /// Whether another home with a higher claim is known only from what somebody carried here.
    pub(super) fn other_claim(&self, rt: &Runtime) -> Option<Claim> {
        rt.home.as_ref()?;
        let (theirs, _) = self.kit.claimed.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
        Some(theirs).filter(|c| *c > self.claim_now(rt))
    }

    /// A person says that this computer stays home: its claim goes above the one it was told of, as a restore here
    /// would, and everything here stays as it is. The devices take its list again, and the other computer steps back
    /// when it comes back.
    pub async fn home_stay(self: &Arc<Shared>) -> Result<Value, Refusal> {
        self.stay_for(None).await
    }

    // Compare both claims, including their direction. A phone can reconnect
    // to the other home between reading the warning and confirming it.
    fn claim_pair(&self, rt: &Runtime, other: Claim) -> String {
        json!([self.claim_now(rt), other]).to_string()
    }

    pub async fn stay_for(self: &Arc<Shared>, expected: Option<&str>) -> Result<Value, Refusal> {
        if self.kit.frozen() {
            return Err(Refusal::new("moving", MOVING));
        }
        let rt = self.runtime().ok_or_else(|| self.idle())?;
        let home = Shared::home_of(&rt).map_err(|e| Refusal::new("not_home", e))?;
        // (a move that begins now would pack the old claim)
        let _one = self
            .kit
            .one
            .try_lock()
            .map_err(|_| Refusal::new("busy", "A move, a backup or a restore is under way here."))?;
        let _files = self.kit.changing(TURN).await?;
        {
            let _one = self.kit.claiming.lock().unwrap_or_else(|e| e.into_inner());
            if self.kit.stood_down().is_some() {
                return Err(self.idle());
            }
            let Some(theirs) = self.other_claim(&rt) else {
                return Err(Refusal::new("nothing", "No other computer says that it's the home computer."));
            };
            if expected.is_some_and(|pair| pair != self.claim_pair(&rt, theirs)) {
                return Err(Refusal::new("changed", "The home computers changed. Check the device list again."));
            }
            let store = Store::new(&self.places.roster_state).private().bak(Bak::Fresh);
            let (c, how) = store.load_json::<Counters>();
            if how == sb_core::durable::Status::Broken && store.kept().is_none() {
                return Err(Refusal::new("save", "The list's numbers can't be read right now. Try again in a moment."));
            }
            let (mut c, mine, now) = (c.unwrap_or_default(), self.claim_now(&rt), self.clock.now());
            c.upgrade(&home.paired).map_err(|why| Refusal::new("unreadable", why))?;
            // (no restore is later than either)
            let known = theirs.restore.max(mine.restore).map_or(0, |r| r.at.saturating_add(1));
            c.restore = Some(Restore { at: now.max(known), id: roster::random_id() });
            (c.v, c.turn, c.above) = (1, roster::random_id(), None);
            c.epoch = theirs.epoch.max(mine.epoch).saturating_add(1);
            c.over.retain(|o| !o.same_home(&theirs));
            c.over.push(theirs);
            c.over.drain(..c.over.len().saturating_sub(OVER_MAX));
            store
                .put_json(&c, true)
                .map_err(|e| Refusal::new("save", format!("The list's numbers couldn't be saved ({e}).")))?;
            *self.kit.claimed.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        log("keys: this computer stays the home computer, as asked here");
        self.publish(&rt).await;
        Ok(json!({"ok": true, "epoch": self.epoch_now(&rt)}))
    }

    // ---- the computer that is home: moving ---------------------------------------------------------------------

    pub(super) fn epoch_now(&self, rt: &Runtime) -> u64 {
        self.claim_now(rt).epoch
    }

    /// Whether this home computer was brought back from a backup and nobody has said since that they looked at its
    /// list of devices.
    pub fn to_check(&self) -> bool {
        Store::new(&self.places.roster_state)
            .private()
            .bak(Bak::Fresh)
            .load_json::<Counters>()
            .0
            .is_some_and(|c| c.check)
    }

    /// A person says that they looked at the list of devices after a restore. No clock ends that by itself.
    pub async fn home_checked(self: &Arc<Shared>) -> Result<Value, Refusal> {
        if self.kit.frozen() {
            return Err(Refusal::new("moving", MOVING));
        }
        let rt = self.runtime().ok_or_else(|| self.idle())?;
        Shared::home_of(&rt).map_err(|e| Refusal::new("not_home", e))?;
        // (a move that begins now would pack the old state)
        let _one = self
            .kit
            .one
            .try_lock()
            .map_err(|_| Refusal::new("busy", "A move, a backup or a restore is under way here."))?;
        let _files = self.kit.changing(TURN).await?;
        let _claim = self.kit.claiming.lock().unwrap_or_else(|e| e.into_inner());
        if self.kit.stood_down().is_some() {
            return Err(self.idle());
        }
        let store = Store::new(&self.places.roster_state).private().bak(Bak::Fresh);
        let (c, how) = store.load_json::<Counters>();
        if how == sb_core::durable::Status::Broken && store.kept().is_none() {
            return Err(Refusal::new("save", "The list's numbers can't be read right now. Try again in a moment."));
        }
        if let Some(mut c) = c.filter(|c| c.check) {
            c.check = false;
            store
                .put_json(&c, true)
                .map_err(|e| Refusal::new("save", format!("The list's numbers couldn't be saved ({e}).")))?;
            log("keys: the list of devices was checked after the restore, as said here");
        }
        Ok(json!({"ok": true}))
    }

    /// What this computer bases on that it is home.
    pub(super) fn claim_now(&self, rt: &Runtime) -> Claim {
        let c = Store::new(&self.places.roster_state)
            .private()
            .bak(Bak::Fresh)
            .load_json::<Counters>()
            .0
            .unwrap_or_default();
        let held = rt.home.as_ref().and_then(|h| h.held.get()).map(|r| r.stamp().claim());
        let claim = c.claim().max(held.unwrap_or_default());
        Claim { epoch: claim.epoch.max(1), ..claim }
    }

    /// Runs a move, a backup or a restore in a task of its own and watches it. Whoever asked can go away: the work
    /// goes on. While it runs, the same question (`same`; "" fits any of its kind) watches the running one, and
    /// any other is told what is under way.
    async fn watched(
        self: &Arc<Shared>,
        what: &'static str,
        same: String,
        work: impl Future<Output = Result<Value, Refusal>> + Send + 'static,
    ) -> Result<Value, Refusal> {
        let mut done = {
            let mut job = self.kit.job.lock().unwrap_or_else(|e| e.into_inner());
            match job.as_ref().filter(|j| j.running()) {
                Some(j) if j.what == what && (same.is_empty() || j.same == same) => j.done.clone(),
                Some(j) => return Err(j.busy()),
                None => {
                    let (tell, done) = tokio::sync::watch::channel(None);
                    *job = Some(Job { what, same, since: unix_now(), done: done.clone() });
                    *self.kit.unseen.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    let me = self.clone();
                    tokio::spawn(async move {
                        let r = work.await;
                        *me.kit.job.lock().unwrap_or_else(|e| e.into_inner()) = None;
                        if tell.receiver_count() == 0 {
                            me.nobody_saw(what, &r);
                        }
                        tell.send_replace(Some(r));
                    });
                    done
                }
            }
        };
        let r = done.wait_for(Option::is_some).await.ok().and_then(|r| r.clone());
        r.unwrap_or_else(|| Err(Refusal::new("internal", "It stopped unexpectedly. The helper's log says more.")))
    }

    /// It ended and whoever asked had gone: why it failed waits for `home status`, and a recovery code for the next
    /// backup.
    fn nobody_saw(&self, what: &'static str, r: &Result<Value, Refusal>) {
        match r {
            Ok(v) => {
                if let Some(code) = v["code"].as_str().and_then(RecoveryCode::parse) {
                    *self.kit.new_code.lock().unwrap_or_else(|e| e.into_inner()) = Some(code);
                }
            }
            Err(e) => {
                log(format!("keys: the {what} ended with nobody watching: {}", e.text));
                *self.kit.unseen.lock().unwrap_or_else(|e| e.into_inner()) = Some((what, e.text.clone()));
            }
        }
    }

    /// Goes on with a move that this helper, or the one before it, left half done. Before the key went out the move is
    /// finished or called off, so there is a home computer again. After that only the other computer knows
    /// whether it took over: it is asked until it answers.
    /// (A boxed future: this ends in `tick`, which starts it.)
    pub(super) fn recover(self: Arc<Shared>) -> Fut<'static, ()> {
        Box::pin(async move {
            if self.kit.recovering.swap(true, Ordering::SeqCst) {
                return;
            }
            let mut wait = if cfg!(test) { Duration::from_millis(500) } else { Duration::from_secs(5) };
            loop {
                drop(self.busy.lock().await); // (the look at the files that started this ends first)
                if !self.has_key() {
                    break; // the helper that has it now does this, or this one when it gets it again
                }
                let Some(j) = load::<MoveJournal>(&self.kit.file(MOVE_JOURNAL)) else { break };
                let early = matches!(j.state.as_str(), "packing" | "packed" | "sent" | "undone");
                log(format!(
                    "keys: a move of the home computer to {} stopped half way ({}): {}",
                    j.target.name,
                    j.state,
                    if early { "calling it off" } else { "going on with it" }
                ));
                let ask = if early { MoveAsk::Undo } else { MoveAsk::Resume };
                let mut r = self.home_move(ask).await;
                if let Err(e) = &r
                    && matches!(e.kind, "nothing" | "refused")
                    && self.kit.unfinished()
                {
                    // It answers and will not take over. (Refused unless it says that it has not.)
                    r = self.home_move(MoveAsk::Undo).await;
                }
                match r {
                    Err(e) if self.kit.unfinished() && e.kind != "key" => {
                        log(format!("keys: the move is not finished yet: {}", e.text))
                    }
                    // Nobody asked for this, so what came of it waits for `home status`.
                    Err(e) => {
                        self.nobody_saw("move", &Err(e));
                        break;
                    }
                    Ok(_) => {
                        if early {
                            let why = "The helper stopped before anything was handed over, so the move was called off.";
                            self.nobody_saw("move", &Err(Refusal::new("called_off", why)));
                        }
                        break;
                    }
                }
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(Duration::from_secs(300));
            }
            self.kit.recovering.store(false, Ordering::SeqCst);
        })
    }

    /// Moves the home computer, finishes a move that stopped, or calls one off. Ok: what happened, in a line.
    pub async fn home_move(self: &Arc<Shared>, ask: MoveAsk) -> Result<Value, Refusal> {
        let same = match &ask {
            MoveAsk::To { id, retire } => format!("to {id} {retire}"),
            MoveAsk::Resume => String::new(),
            MoveAsk::ResumeConfirmed => "resume-confirmed".into(),
            MoveAsk::Undo => "undo".into(),
            MoveAsk::UndoConfirmed => "undo-confirmed".into(),
            MoveAsk::TakeBack => "take-back".into(),
        };
        let me = self.clone();
        self.watched("move", same, async move { me.home_move_now(ask).await }).await
    }

    async fn home_move_now(self: Arc<Shared>, ask: MoveAsk) -> Result<Value, Refusal> {
        let _one = self
            .kit
            .one
            .try_lock()
            .map_err(|_| Refusal::new("busy", "A move, a backup or a restore is under way here."))?;
        let _files = self.kit.changing(TURN).await?;
        if self.kit.arriving() {
            return Err(Refusal::new("busy", "This computer is becoming the home computer."));
        }
        let path = self.kit.file(MOVE_JOURNAL);
        let journal = load::<MoveJournal>(&path);
        let undo = matches!(ask, MoveAsk::Undo | MoveAsk::UndoConfirmed | MoveAsk::TakeBack);
        let had = journal.is_some();
        let r = match (ask, journal) {
            (MoveAsk::To { .. } | MoveAsk::TakeBack, Some(j)) => Err(Refusal::new(
                "unfinished",
                format!(
                    "A move to {} was started and didn't finish. Finish it: switchboard-node home move --resume. Or \
                     call it off: switchboard-node home move --undo",
                    j.target.name
                ),
            )),
            (MoveAsk::To { id, retire }, None) => self.move_to(id, retire).await,
            (MoveAsk::TakeBack, None) => self.move_take_back().await,
            (MoveAsk::Resume | MoveAsk::ResumeConfirmed | MoveAsk::Undo | MoveAsk::UndoConfirmed, None) => {
                Err(Refusal::new("nothing", "No move is under way on this computer."))
            }
            (MoveAsk::Resume, Some(j)) => self.move_resume(j, false).await,
            (MoveAsk::ResumeConfirmed, Some(j)) => self.move_resume(j, true).await,
            (MoveAsk::Undo, Some(j)) => self.move_undo(j, false).await,
            (MoveAsk::UndoConfirmed, Some(j)) => self.move_undo(j, true).await,
        };
        let r = match r {
            // ("stopped" is a test's power cut, "unfinished" is about the move before this one)
            Err(why) if !undo && !matches!(why.kind, "stopped" | "unfinished") => self.call_off(why).await,
            r => r,
        };
        if !had && r.as_ref().is_err_and(|e| e.kind != "stopped") && self.kit.unfinished() {
            // The key may be out and the other computer did not say so: it is asked until it does.
            let me = self.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(5)).await;
                me.recover().await;
            });
        }
        if !self.kit.file(MOVE_JOURNAL).exists() {
            self.kit.frozen.store(false, Ordering::SeqCst);
        }
        self.reload.notify_one();
        r
    }

    /// A move failed. While the key has not left this computer it is put back as it was, whatever failed.
    async fn call_off(&self, why: Refusal) -> Result<Value, Refusal> {
        let Some(j) = load::<MoveJournal>(&self.kit.file(MOVE_JOURNAL)) else { return Err(why) };
        // ("unsure": the other computer may be home already, whatever is written down here)
        if !matches!(j.state.as_str(), "packing" | "packed" | "sent" | "stepped_down") || why.kind == "unsure" {
            return Err(why);
        }
        self.put_back().await?;
        let said = if why.text.starts_with(NOBODY_HOME) {
            format!("{} couldn't be reached to take over.", j.target.name)
        } else {
            why.text.trim_end_matches("Nothing was changed.").trim_end().to_string()
        };
        Err(Refusal::new(why.kind, format!("{said} The move was called off, and nothing was changed.")))
    }

    /// This computer is the home computer again, as before the move: only while its key has not left it.
    async fn put_back(&self) -> Result<(), Refusal> {
        let config = &self.kit.folders.config;
        // Written down first: from here on the move is undone, wherever this is cut off. (A full disk doesn't keep
        // nobody home, except when the key may have gone out: then the note is what says that it came back.)
        if let Some(mut j) = load::<MoveJournal>(&self.kit.file(MOVE_JOURNAL))
            && j.state != "undone"
        {
            let sent = j.state == "committing";
            j.state = "undone".into();
            if let Err(e) = self.kit.note(&j).await
                && sent
            {
                return Err(e);
            }
        }
        clear_marker(config);
        if stood_down(config).is_some() {
            return Err(Refusal::new(
                "failed",
                format!(
                    "The note that this computer stepped down couldn't be removed ({}). Remove that file, then run: \
                     switchboard-node home move --undo",
                    config.join(MARKER).display()
                ),
            ));
        }
        scrub(config, NEXT_KEY);
        let _ = std::fs::remove_dir_all(self.kit.folders.state.join(OUTGOING));
        // (the note of the move goes last: a helper that is stopped before that does this again when it starts)
        self.start_parts().await;
        let _ = std::fs::remove_file(self.kit.file(MOVE_JOURNAL));
        self.kit.frozen.store(false, Ordering::SeqCst);
        Ok(())
    }

    async fn move_to(self: &Arc<Shared>, id: DeviceId, retire: bool) -> Result<Value, Refusal> {
        let rt = self.runtime().ok_or_else(|| self.idle())?;
        let home = Shared::home_of(&rt).map_err(|e| Refusal::new("not_home", e))?;
        let device = home.paired.get(&id).filter(|d| d.kind == Kind::Computer).ok_or_else(|| {
            Refusal::new(
                "not_found",
                "No such computer is paired with this home computer. List them: switchboard-node devices",
            )
        })?;
        // where it is: where it connects from now, and where the last list said
        let mut addrs: Vec<SocketAddr> =
            rt.ep.peers().iter().find(|p| p.id == id).and_then(|p| p.remote).into_iter().collect();
        for a in home.held.get().as_ref().and_then(|r| r.device(&id)).map(|d| d.addrs.clone()).unwrap_or_default() {
            if !addrs.contains(&a) {
                addrs.push(a);
            }
        }
        let target = TargetRow {
            id,
            name: device.name.clone(),
            machine: device.machine.clone(),
            addrs,
            relay: rt.relay.0.clone(),
        };
        let journal = MoveJournal {
            v: 1,
            state: "packing".into(),
            move_id: new_move_id(),
            home: rt.id,
            target,
            retire,
            epoch: self.epoch_now(&rt),
            started: unix_now(),
            sha256: String::new(),
            bytes: 0,
            stopped_ms: 0,
            next: None,
        };
        self.move_run(rt, journal).await
    }

    /// Steps 1 to 3 with the endpoint that is running as home, then the rest.
    async fn move_run(self: &Arc<Shared>, rt: Arc<Runtime>, mut j: MoveJournal) -> Result<Value, Refusal> {
        let name = j.target.name.clone();
        let line = Borrowed::open(&rt.ep, j.target.peer());
        if wait_up(&line.tunnel, Duration::from_secs(15)).await.is_err() {
            return Err(Refusal::new(
                "unreachable",
                format!("{name} can't be reached from here right now. Nothing was changed."),
            ));
        }
        let (status, v) = own_ask(&line.tunnel, "GET", "/own/v1/home/status", None, 20)
            .await
            .map_err(|e| Refusal::new("unreachable", format!("{name} didn't answer ({e}). Nothing was changed.")))?;
        if status == 404 {
            return Err(Refusal::new(
                "version",
                format!("{name} needs an update before it can become the home computer. Nothing was changed."),
            ));
        }
        if status != 200 || v["ok"] != true {
            return Err(Refusal::new(
                "refused",
                format!(
                    "{name} didn't agree ({}). Nothing was changed.",
                    v["error"].as_str().unwrap_or("no reason given")
                ),
            ));
        }
        if v["keeps_moves"] != true {
            return Err(Refusal::new(
                "version",
                format!("{name} needs an update before it can become the home computer. Nothing was changed."),
            ));
        }
        if v["can_host"] != true {
            return Err(Refusal::new("no_parts", format!("{NO_PARTS} Nothing was changed.")));
        }
        if v["held"] == true {
            return Err(Refusal::new(
                "held",
                format!(
                    "A Switchboard server is running on {name}. Stop it there first: switchboard stop. Nothing was changed."
                ),
            ));
        }
        self.kit.frozen.store(true, Ordering::SeqCst);
        self.kit.note(&j).await?;
        log(format!(
            "keys: moving the home computer to {name} ({}). Pairing and removing wait until it is done.",
            j.target.id.short()
        ));

        // From here to the commit nothing is the home computer's server: this is where the gap starts.
        j.stopped_ms = now_ms();
        // Whatever fails before the key goes out is called off by `home_move_now`.
        if let Err(e) = self.kit.parts.run("stop").await {
            log(format!("keys: stopping the server and the hub said: {e}"));
        }
        let mut quiet = false;
        for _ in 0..150 {
            match self.kit.mover.status(&self.kit.folders).await {
                Ok(st) if !st.held => {
                    quiet = true;
                    break;
                }
                Ok(_) => tokio::time::sleep(Duration::from_millis(200)).await,
                Err(e) => return Err(e),
            }
        }
        if !quiet {
            return Err(Refusal::new("held", "The server on this computer didn't stop."));
        }
        let out = match private_dir(&self.kit.folders.state, OUTGOING) {
            Ok(d) => d.join("state.tar"),
            Err(e) => {
                return Err(Refusal::new("failed", format!("The state couldn't be packed ({e}).")));
            }
        };
        let packed = match self.kit.mover.pack(&self.kit.folders, &out).await {
            Ok(p) => p,
            Err(e) => return Err(e),
        };
        (j.state, j.sha256, j.bytes) = ("packed".into(), packed.sha256.clone(), packed.bytes);
        self.kit.note(&j).await?;
        if self.kit.stops_at("packed") {
            return Err(Refusal::new("stopped", "stopped by the test after packing"));
        }
        let sent = own_send(
            &line.tunnel,
            &format!("/own/v1/home/receive?sha256={}&move={}", j.sha256, j.move_id),
            &out,
            j.bytes,
        )
        .await;
        let _ = std::fs::remove_dir_all(self.kit.folders.state.join(OUTGOING));
        match sent {
            Ok((200, v)) if v["ok"] == true && v["staged"] == j.sha256.as_str() => {}
            Ok((_, v)) => {
                let why = v["error"].as_str().unwrap_or("it gave no reason").to_string();
                return Err(Refusal::new("refused", format!("{name} didn't take the state ({why}).")));
            }
            Err(e) => {
                return Err(Refusal::new("unreachable", format!("The state didn't reach {name} ({e}).")));
            }
        }
        j.state = "sent".into();
        self.kit.note(&j).await?;
        drop(line);

        // Step down, durably, before the key goes anywhere.
        // (one that retires uses its next key only to ask the new home whether it is home)
        let next = DeviceKey::generate();
        self.kit.test_full(NEXT_KEY)?;
        put_key(&self.kit.file(NEXT_KEY), &next)
            .map_err(|e| Refusal::new("save", format!("This computer's next key couldn't be saved ({e}).")))?;
        j.next = Some(next.id());
        self.kit.test_full(MARKER)?;
        write_marker(&self.kit.folders.config, "moving", &j.home, self.claim_now(&rt), &j.move_id).map_err(|e| {
            Refusal::new("save", format!("The note that this computer stepped down couldn't be saved ({e})."))
        })?;
        // (it may have risen since the move began, and from here on it doesn't)
        j.epoch = self.epoch_now(&rt);
        j.state = "stepped_down".into();
        self.kit.note(&j).await?;
        self.tick().await; // the note is there, so this stops the endpoint that answered as home
        if self.runtime().is_some_and(|r| r.home.is_some()) {
            return Err(Refusal::new("failed", "This computer couldn't stop answering as home."));
        }
        log(format!("keys: {STOOD_DOWN} The key goes to {name} now."));
        if self.kit.stops_at("stepped_down") {
            return Err(Refusal::new("stopped", "stopped by the test after stepping down"));
        }
        self.move_commit(j).await
    }

    /// Step 4: the key, sent with the key itself as the caller.
    async fn move_commit(self: &Arc<Shared>, mut j: MoveJournal) -> Result<Value, Refusal> {
        if stood_down(&self.kit.folders.config).is_none() || self.runtime().is_some_and(|r| r.home.is_some()) {
            // (a helper that was stopped while it put this computer back: the key stays)
            return Err(Refusal::new("failed", "This computer answers as home, so its key can't go anywhere."));
        }
        let key = read_key(&self.places.key).filter(|k| k.id() == j.home).ok_or_else(|| {
            Refusal::new(
                "key",
                "The home computer's key isn't on this computer any more, so the move can't be finished from here.",
            )
        })?;
        let line = Line::open(self, &key, j.target.peer())
            .await
            .map_err(|e| Refusal::new("endpoint", format!("{NOBODY_HOME} ({e})")))?;
        let done = async {
            if let Err(refused) = wait_up(&line.tunnel, Duration::from_secs(20)).await {
                return Err(if refused { "refused" } else { "unreachable" });
            }
            let cfg = self.config().unwrap_or_default();
            let old = json!({"id": j.next.map(|n| n.to_string()), "name": crate::hostname_label(),
                             "machine": Some(cfg.machine).filter(|m| !m.is_empty())});
            let body = Zeroizing::new(
                json!({"staged": j.sha256, "epoch": j.epoch, "key": hex(key.secret_bytes()).as_str(), "old": old, "retire": j.retire,
                       "move": j.move_id, "moves": self.kit.taking().moves})
                    .to_string()
                    .into_bytes(),
            );
            j.state = "committing".into();
            self.kit.note(&j).await.map_err(|_| "save")?;
            if self.kit.stops_at("committing") {
                return Err("stopped");
            }
            match own_ask(&line.tunnel, "POST", "/own/v1/home/commit", Some(&body), 120).await {
                Ok((200, v)) if v["ok"] == true => Ok(()),
                Ok((_, v)) => {
                    log(format!("keys: the other computer did not take over ({})", v["error"].as_str().unwrap_or("no reason given")));
                    Err("refused")
                }
                Err(_) => Err("no_answer"),
            }
        }
        .await;
        line.close().await;
        drop(key);
        match done {
            Ok(()) => {
                if self.kit.stops_at("committed") {
                    return Err(Refusal::new("stopped", "stopped by the test after the commit was answered"));
                }
                self.move_finish(j).await
            }
            Err("save") => Err(Refusal::new("save", "How far the move is couldn't be saved, so the key wasn't sent.")),
            Err(kind) => Err(Refusal::new(kind, NOBODY_HOME)),
        }
    }

    /// Step 5: this computer stops holding the home key and goes on as an ordinary computer, or as none.
    async fn move_finish(self: &Arc<Shared>, j: MoveJournal) -> Result<Value, Refusal> {
        self.move_finish_inner(j, false).await
    }

    async fn move_finish_inner(
        self: &Arc<Shared>,
        mut j: MoveJournal,
        confirmed_legacy_retire: bool,
    ) -> Result<Value, Refusal> {
        let path = self.kit.file(MOVE_JOURNAL);
        let config = self.kit.folders.config.clone();
        if j.state != "leaving" {
            j.state = "committed".into();
            self.kit.note(&j).await?;
        }
        // Only the other computer can say that it is home, with the files on its disk: its answer to the key alone is
        // not enough (except an older version's --retire move with no id and no next key, confirmed by the person).
        if !confirmed_legacy_retire && j.state != "leaving" && !self.proven(&j, Duration::from_secs(60)).await {
            return Err(self.unproven(&j));
        }
        if j.retire && !confirmed_legacy_retire {
            self.leave_list(&mut j).await?;
        }
        let gap_ms = if j.stopped_ms > 0 { now_ms().saturating_sub(j.stopped_ms) } else { 0 };
        {
            let _busy = self.busy.lock().await;
            self.stop().await;
            let key_dir = self.places.key.parent().map(Path::to_path_buf).unwrap_or_default();
            let mut cfg = self.config().unwrap_or_default();
            match (j.retire, read_key(&self.kit.file(NEXT_KEY))) {
                (false, Some(next)) => {
                    // (kept until the new home has proven that it is home: `drop_kept`)
                    if !j.move_id.is_empty()
                        && let Some(home) = read_key(&self.places.key).filter(|k| k.id() == j.home)
                    {
                        put_key(&self.kit.file(KEPT_KEY), &home).map_err(|e| {
                            Refusal::new("save", format!("The home computer's key couldn't be kept aside ({e})."))
                        })?;
                    }
                    DeviceKey::install(&self.places.key, &next)
                        .map_err(|e| Refusal::new("save", format!("This computer's new key couldn't be saved ({e}). Run: switchboard-node home move --resume")))?;
                    cfg.home = Some(HomeConfig {
                        id: j.home,
                        relay: j.target.relay.clone(),
                        name: j.target.name.clone(),
                        addrs: j.target.addrs.clone(),
                    });
                    cfg.hub = String::new();
                }
                (false, None) if read_key(&self.places.key).is_some_and(|k| k.id() != j.home) => {
                    // (finished up to here before: the new key is in place already)
                    cfg.home = Some(HomeConfig {
                        id: j.home,
                        relay: j.target.relay.clone(),
                        name: j.target.name.clone(),
                        addrs: j.target.addrs.clone(),
                    });
                    cfg.hub = String::new();
                }
                (false, None) => {
                    return Err(Refusal::new(
                        "unsure",
                        "The key this computer was to go on with is missing, so the home computer's key stays here.",
                    ));
                }
                (true, _) => {
                    // retired, and the new home has proven that it is home: this computer holds no key at all
                    for name in ["device.key", "device.key.bak"] {
                        if self.places.key.file_name().is_some_and(|n| n == "device.key") {
                            scrub(&key_dir, name);
                        }
                    }
                    cfg.home = None;
                    cfg.hub = String::new();
                    cfg.token = String::new();
                }
            }
            scrub(&config, NEXT_KEY);
            // (what seals the home computer's backups went with it: this computer is not the one to hold it)
            scrub(&config, BACKUP_KEY);
            crate::save_to(&self.places.config, &cfg).map_err(|e| {
                Refusal::new(
                    "save",
                    format!("The settings couldn't be saved ({e}). Run: switchboard-node home move --resume"),
                )
            })?;
            let _ = write_marker(&config, "moved", &j.home, Claim { epoch: j.epoch, ..Claim::default() }, &j.move_id);
            let _ = std::fs::remove_dir_all(self.kit.folders.state.join(OUTGOING));
            let _ = std::fs::remove_file(&path);
        }
        self.kit.frozen.store(false, Ordering::SeqCst);
        log(format!(
            "keys: {} is the home computer now. {}",
            j.target.name,
            if j.retire {
                "This computer was retired and has no key."
            } else {
                "This computer carries on as one of its computers."
            }
        ));
        Ok(json!({"ok": true, "state": "done", "home": {"id": j.home.to_string(), "name": j.target.name},
                  "retired": j.retire, "gap_ms": gap_ms, "epoch": j.epoch + 1}))
    }

    /// Whether a peer holding `home` answers at `relay`/`addrs` (either accepts or refuses `probe`: either proves it is up).
    async fn home_answers(
        &self,
        home: DeviceId,
        relay: Option<String>,
        addrs: Vec<SocketAddr>,
        probe: &DeviceKey,
    ) -> bool {
        let most = if relay.is_some() { Duration::from_secs(6) } else { Duration::from_secs(3) };
        let peer = Peer { id: home, relay, addrs };
        let Ok(line) = Line::open(self, probe, peer).await else { return false };
        let ans = !matches!(wait_up(&line.tunnel, self.kit.probe_wait(most)).await, Err(false));
        line.close().await;
        ans
    }

    /// Makes the old home computer home again from `device.key.kept` when the new home is gone for good.
    /// Refuses while the new home computer answers.
    async fn move_take_back(self: &Arc<Shared>) -> Result<Value, Refusal> {
        let Some(kept) = read_key(&self.kit.file(KEPT_KEY)) else {
            return Err(Refusal::new("nothing", "This computer doesn't hold a kept home key."));
        };
        if self.runtime().is_some_and(|r| r.home.is_some()) {
            return Err(Refusal::new("home", "This computer is already the home computer."));
        }
        if self.status().is_ok_and(|s| s.home.is_some_and(|h| h.connected)) {
            return Err(Refusal::new(
                "reachable",
                "The new home computer is answering, so this computer won't become home again. Never run two home computers.",
            ));
        }
        if let Some(h) = self.config().and_then(|c| c.home) {
            let probe = read_key(&self.places.key).unwrap_or_else(DeviceKey::generate);
            if self.home_answers(h.id, h.relay.clone(), h.addrs.clone(), &probe).await {
                return Err(Refusal::new(
                    "reachable",
                    format!(
                        "{} is answering as the home computer, so this computer won't become home again. Never run two home computers.",
                        h.name
                    ),
                ));
            }
        }
        {
            let _busy = self.busy.lock().await;
            self.stop().await;
            DeviceKey::install(&self.places.key, &kept)
                .map_err(|e| Refusal::new("save", format!("The home key couldn't be put back ({e}).")))?;
            scrub(&self.kit.folders.config, KEPT_KEY);
            clear_marker(&self.kit.folders.config);
            let mut cfg = self.config().unwrap_or_default();
            cfg.home = None;
            crate::save_to(&self.places.config, &cfg)
                .map_err(|e| Refusal::new("save", format!("The settings couldn't be saved ({e}).")))?;
        }
        self.start_parts().await;
        self.tick().await;
        log("keys: this computer took back the home key from device.key.kept and is the home computer again.");
        Ok(json!({"ok": true, "state": "taken_back"}))
    }

    async fn move_resume(self: &Arc<Shared>, j: MoveJournal, confirm: bool) -> Result<Value, Refusal> {
        self.kit.frozen.store(true, Ordering::SeqCst);
        match j.state.as_str() {
            "packing" | "packed" | "sent" => {
                // nothing irreversible happened: tidy up and go again from the top, as a move of its own
                self.put_back().await?;
                self.kit.frozen.store(true, Ordering::SeqCst);
                self.tick().await;
                let rt = self.runtime().ok_or_else(|| self.idle())?;
                let fresh = MoveJournal {
                    state: "packing".into(),
                    move_id: new_move_id(),
                    epoch: self.epoch_now(&rt),
                    sha256: String::new(),
                    bytes: 0,
                    stopped_ms: 0,
                    next: None,
                    ..j
                };
                self.move_run(rt, fresh).await
            }
            "committed" | "leaving" => self.move_finish(j).await,
            // (undone, or cut off while this computer was put back: there is nobody to ask about that)
            state
                if state == "undone" || (state == "stepped_down" && stood_down(&self.kit.folders.config).is_none()) =>
            {
                self.move_undone(&j, false).await
            }
            state => {
                // Stepped down. Once the key may have gone out: did the other computer take over? (Asked first, and
                // with a key that is not the home's: if it did, the home's key is never used from here again.) Else
                // it answers as the computer it was, and is asked to take over now.
                if state == "committing" && self.proven(&j, Duration::ZERO).await {
                    return self.move_finish(j).await.map_err(|e| Refusal::new("unsure", e.text));
                }
                if let Some(key) = read_key(&self.places.key).filter(|k| k.id() == j.home)
                    && let Ok(line) = Line::open(self, &key, j.target.peer()).await
                {
                    let up = wait_up(&line.tunnel, self.kit.probe_wait(Duration::from_secs(8))).await;
                    let st = match up {
                        Ok(()) => own_ask(&line.tunnel, "GET", "/own/v1/home/status", None, 15).await.ok(),
                        Err(_) => None,
                    };
                    line.close().await;
                    drop(key);
                    // (one that has taken over and still answers as the computer it was is asked again later)
                    if let Some((200, v)) = st.filter(|(_, v)| v["state"] != "committed") {
                        if v["staged"] == j.sha256.as_str() {
                            return self.move_commit(j).await;
                        }
                        return Err(Refusal::new(
                            "nothing",
                            format!(
                                "{} no longer holds the state this computer sent, so it can't take over.{}",
                                j.target.name,
                                match j.state.as_str() {
                                    "stepped_down" => "", // (called off right after this)
                                    _ => " Call the move off, then start again: switchboard-node home move --undo",
                                }
                            ),
                        ));
                    }
                }
                if j.state == "committing" && self.next_key(&j).is_none() {
                    if confirm && j.move_id.is_empty() && j.retire {
                        return self.move_finish_inner(j, true).await;
                    }
                    return Err(self.unproven(&j));
                }
                Err(Refusal::new("unreachable", NOBODY_HOME))
            }
        }
    }

    /// The key this computer goes on with after the move, before or after it took it.
    fn next_key(&self, j: &MoveJournal) -> Option<DeviceKey> {
        read_key(&self.kit.file(NEXT_KEY)).or_else(|| read_key(&self.places.key)).filter(|k| k.id() != j.home)
    }

    /// The new home has not proven that it is home.
    fn unproven(&self, j: &MoveJournal) -> Refusal {
        if self.next_key(j).is_some() {
            return unheard(j);
        }
        if j.move_id.is_empty() && j.retire {
            return Refusal::new(
                "unsure",
                format!(
                    "An older version of Switchboard started this --retire move, so this computer can't ask {0} \
                     whether it took over. If {0} is running as the home computer, finish retiring here: \
                     switchboard-node home move --resume --confirm. If {0} isn't home, call the move off here: \
                     switchboard-node home move --undo --confirm",
                    j.target.name
                ),
            );
        }
        Refusal::new(
            "unsure",
            format!(
                "An older version of Switchboard started this move, so this computer can't ask {0} whether it took \
                 over. If {0} works as the home computer, stop Switchboard here, delete {1} and start it again. If it \
                 doesn't, restore a backup here: switchboard-node home restore <file>",
                j.target.name,
                self.kit.file(MOVE_JOURNAL).display()
            ),
        )
    }

    /// Whether the other computer is home now: it answers as the home and says that this very move made it so. Asked
    /// for at least `most`, with a key that is not the home's.
    async fn proven(&self, j: &MoveJournal, most: Duration) -> bool {
        let Some(key) = self.next_key(j) else { return false };
        let end = Instant::now() + most;
        loop {
            let peer = Peer { id: j.home, relay: j.target.relay.clone(), addrs: j.target.addrs.clone() };
            if let Ok(line) = Line::open(self, &key, peer).await {
                let up = wait_up(&line.tunnel, self.kit.probe_wait(Duration::from_secs(10))).await.is_ok();
                // (A move from an older version has no id. Then this has to do: whoever has the home's key let this
                // computer in with the key it goes on with, which only the commit told anybody about.)
                let yes = up && (j.move_id.is_empty() || says_it_holds(&line.tunnel, &j.home, &j.move_id).await);
                line.close().await;
                if yes {
                    return true;
                }
            }
            if Instant::now() >= end {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// With `--retire`, once the new home has proven that it is home: leaves its list. Only after that is this
    /// computer's last key gone.
    async fn leave_list(&self, j: &mut MoveJournal) -> Result<(), Refusal> {
        if j.state != "leaving" {
            let mut now = j.clone();
            now.state = "leaving".into();
            self.kit.note(&now).await?;
            *j = now;
        }
        let Some(key) = self.next_key(j) else { return Ok(()) };
        let peer = Peer { id: j.home, relay: j.target.relay.clone(), addrs: j.target.addrs.clone() };
        let line = Line::open(self, &key, peer).await.map_err(|_| unheard(j))?;
        let left = match wait_up(&line.tunnel, Duration::from_secs(10)).await {
            Err(refused) => refused, // (off the list already: the answer to an earlier try was lost)
            Ok(()) => {
                matches!(own_ask(&line.tunnel, "POST", "/own/v1/home/left", Some(b"{}"), 20).await, Ok((200, _)))
            }
        };
        line.close().await;
        if left { Ok(()) } else { Err(unheard(j)) }
    }

    /// Wipes the home key this computer kept after a move, once the new home has proven that it is home.
    pub(super) async fn drop_kept(&self, tunnel: &Tunnel, home: &DeviceId) {
        let kept = self.kit.file(KEPT_KEY);
        if !kept.exists() {
            return;
        }
        let Some(note) = stood_down(&self.kit.folders.config) else { return };
        if note.why == "moved" && note.home == home.to_string() && says_it_holds(tunnel, home, &note.move_id).await {
            scrub(&self.kit.folders.config, KEPT_KEY);
            log("keys: the new home computer answers as home, so the home computer's key was wiped here");
        }
    }

    /// The end of an undo: this computer is home again. `told`: the other computer said that it wrote that down.
    async fn move_undone(self: &Arc<Shared>, j: &MoveJournal, told: bool) -> Result<Value, Refusal> {
        self.put_back().await?;
        self.tick().await;
        log(format!(
            "keys: the move to {} was called off. This computer is the home computer, as before.",
            j.target.name
        ));
        Ok(json!({"ok": true, "state": "undone", "told": told}))
    }

    async fn move_undo(self: &Arc<Shared>, j: MoveJournal, confirm: bool) -> Result<Value, Refusal> {
        let name = j.target.name.clone();
        let stepped = !matches!(j.state.as_str(), "packing" | "packed" | "sent");
        if matches!(j.state.as_str(), "committed" | "leaving") {
            return Err(Refusal::new(
                "committed",
                format!(
                    "{name} is the home computer now, so there's nothing to call off. Finish here: switchboard-node home move --resume"
                ),
            ));
        }
        if j.state == "undone" {
            return self.move_undone(&j, false).await;
        }
        let throw_away = json!({"move": j.move_id}).to_string().into_bytes();
        if !stepped {
            // Nothing left this computer but the state: it is home again first, and the other one hears of it then.
            self.put_back().await?;
            self.tick().await;
        }
        // The other computer is told to throw the state away. Once the key may have been sent, its answer is
        // the only thing that says the move can be called off.
        let key = read_key(&self.places.key).filter(|k| k.id() == j.home);
        let mut discarded = false;
        if let Some(key) = &key {
            let line = match (stepped, self.runtime().filter(|r| r.home.is_some())) {
                (false, Some(rt)) => {
                    let b = Borrowed::open(&rt.ep, j.target.peer());
                    if wait_up(&b.tunnel, self.kit.probe_wait(Duration::from_secs(8))).await.is_ok() {
                        discarded = matches!(
                            own_ask(&b.tunnel, "POST", "/own/v1/home/discard", Some(&throw_away), 20).await,
                            Ok((200, _))
                        );
                    }
                    None
                }
                _ => Line::open(self, key, j.target.peer()).await.ok(),
            };
            if let Some(line) = line {
                if wait_up(&line.tunnel, self.kit.probe_wait(Duration::from_secs(8))).await.is_ok() {
                    discarded = matches!(
                        own_ask(&line.tunnel, "POST", "/own/v1/home/discard", Some(&throw_away), 20).await,
                        Ok((200, _))
                    );
                }
                line.close().await;
            }
        }
        if j.state == "committing" && !discarded {
            let probe = self.next_key(&j).unwrap_or_else(DeviceKey::generate);
            if self.proven(&j, Duration::ZERO).await
                || self.home_answers(j.home, j.target.relay.clone(), j.target.addrs.clone(), &probe).await
            {
                return Err(Refusal::new(
                    "committed",
                    format!(
                        "{name} is the home computer now, so there's nothing to call off. Finish here: switchboard-node home move --resume"
                    ),
                ));
            }
        }
        if j.state == "committing" && !discarded && !(confirm && j.move_id.is_empty()) {
            if j.move_id.is_empty() {
                return Err(Refusal::new(
                    "unsure",
                    format!(
                        "An older version of Switchboard started this move, and {name} couldn't be reached to confirm \
                         it hasn't taken over. If {name} is NOT the home computer, call the move off here: \
                         switchboard-node home move --undo --confirm"
                    ),
                ));
            }
            return Err(Refusal::new(
                "unsure",
                format!(
                    "The key was on its way to {name} when the move stopped, and {name} doesn't say that it hasn't \
                     taken over. Calling the move off now could leave two home computers, so nothing was changed. \
                     When {name} can be reached, run: switchboard-node home move --resume. If it is broken for \
                     good, restore a backup here: switchboard-node home restore <file>"
                ),
            ));
        }
        if key.is_none() && stepped {
            return Err(Refusal::new(
                "key",
                "The home computer's key isn't on this computer any more, so the move can't be called off from here.",
            ));
        }
        if stepped {
            return self.move_undone(&j, discarded).await;
        }
        log(format!("keys: the move to {name} was called off. This computer is the home computer, as before."));
        Ok(json!({"ok": true, "state": "undone", "told": discarded}))
    }

    // ---- a copy --------------------------------------------------------------------------------------------------

    /// What seals this home computer's backups, and the recovery code when this call made it.
    async fn sealer(&self) -> Result<(Sealer, Option<RecoveryCode>), Refusal> {
        let path = self.kit.file(BACKUP_KEY);
        let (stored, status) = Store::new(&path).private().load_json::<BackupKeyFile>();
        if let Some(s) = stored.and_then(|f| Sealer::from_stored(&f.salt, &f.key)) {
            // (a code an earlier backup made and nobody was there to read)
            let code = self.kit.new_code.lock().unwrap_or_else(|e| e.into_inner()).clone();
            return Ok((s, code));
        }
        if status != sb_core::durable::Status::Absent {
            return Err(Refusal::new("unreadable", "The backup key can't be read. Check backup.key and try again."));
        }
        let code = RecoveryCode::generate();
        let c = code.clone();
        let sealer = tokio::task::spawn_blocking(move || Sealer::new(&c))
            .await
            .map_err(|e| Refusal::new("internal", e.to_string()))?;
        let (salt, key) = sealer.to_stored();
        save(&path, &BackupKeyFile { v: 1, salt, key: key.to_string() })?;
        *self.kit.new_code.lock().unwrap_or_else(|e| e.into_inner()) = Some(code.clone());
        Ok((sealer, Some(code)))
    }

    /// Writes a sealed copy of this home computer to `to`, or to its backup folder. The answer carries the
    /// recovery code only when this call made it: it is shown once and kept nowhere.
    pub async fn home_backup(self: &Arc<Shared>, to: Option<PathBuf>) -> Result<Value, Refusal> {
        let same = to.as_ref().map_or("here".into(), |p| format!("to {}", p.display()));
        let me = self.clone();
        self.watched("backup", same, async move { me.home_backup_now(to).await }).await
    }

    async fn home_backup_now(self: Arc<Shared>, to: Option<PathBuf>) -> Result<Value, Refusal> {
        let rt = self.runtime().ok_or_else(|| self.idle())?;
        Shared::home_of(&rt).map_err(|e| Refusal::new("not_home", e))?;
        let _one = self
            .kit
            .one
            .try_lock()
            .map_err(|_| Refusal::new("busy", "A move, a backup or a restore is under way here."))?;
        let _files = self.kit.changing(TURN).await?;
        if !self.kit.mover.present() {
            return Err(Refusal::new(
                "no_parts",
                "The tool that packs the home computer's state isn't on this computer.",
            ));
        }
        let key = read_key(&self.places.key)
            .filter(|k| k.id() == rt.id)
            .ok_or_else(|| Refusal::new("key", "This computer's key can't be read."))?;
        let failed = |e: std::io::Error| Refusal::new("failed", format!("The backup couldn't be written ({e})."));
        let out = match to {
            Some(p) => p,
            None => private_dir(&self.kit.folders.state, BACKUPS).map_err(failed)?.join(format!(
                "{}-{}.sbk",
                rt.id.short(),
                unix_now()
            )),
        };
        let scratch = private_dir(&self.kit.folders.state, OUTGOING).map_err(failed)?;
        let parent = out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        if parent.canonicalize().map_err(failed)?.starts_with(scratch.canonicalize().map_err(failed)?) {
            return Err(Refusal::new("destination", "Choose a folder outside the temporary backup folder."));
        }
        let tar = scratch.join("backup.tar");
        let (sealer, code) = self.sealer().await?;
        let packed = self.kit.mover.pack(&self.kit.folders, &tar).await;
        let about = backup::About {
            home: rt.id.to_string(),
            epoch: self.epoch_now(&rt),
            made: unix_now(),
            version: crate::VERSION.to_string(),
        };
        let epoch = about.epoch;
        let sealed = match packed {
            Err(e) => Err(e),
            Ok(_) => {
                let (tar, out) = (tar.clone(), out.clone());
                tokio::task::spawn_blocking(move || {
                    let part = out.with_extension(format!("{}.sbk.part", roster::random_id()));
                    let mut opts = std::fs::OpenOptions::new();
                    opts.write(true).create_new(true);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::OpenOptionsExt;
                        opts.mode(0o600);
                    }
                    let file = opts.open(&part)?;
                    let done = (|| {
                        let mut to = std::io::BufWriter::new(file);
                        let mut from = std::io::BufReader::new(std::fs::File::open(&tar)?);
                        backup::seal(&sealer, &about, &mut from, key.secret_bytes(), &mut to)
                            .map_err(std::io::Error::other)?;
                        let f = to.into_inner().map_err(|e| e.into_error())?;
                        f.sync_all()?;
                        std::fs::rename(&part, &out)?;
                        std::fs::metadata(&out).map(|m| m.len())
                    })();
                    if done.is_err() {
                        let _ = std::fs::remove_file(&part);
                    }
                    done
                })
                .await
                .map_err(|e| Refusal::new("internal", e.to_string()))
                .and_then(|r| r.map_err(failed))
            }
        };
        let _ = std::fs::remove_dir_all(self.kit.folders.state.join(OUTGOING));
        let bytes = sealed?;
        *self.kit.new_code.lock().unwrap_or_else(|e| e.into_inner()) = None; // (it goes out with this answer)
        log(format!("keys: a backup of this home computer was written to {}", out.display()));
        Ok(json!({"ok": true, "file": out.display().to_string(), "bytes": bytes, "epoch": epoch,
                  "code": code.map(|c| c.to_string())}))
    }

    /// Makes this computer the home computer from a backup and its recovery code.
    pub async fn home_restore(self: &Arc<Shared>, file: &Path, code: &str) -> Result<Value, Refusal> {
        let (me, file, code) = (self.clone(), file.to_path_buf(), Zeroizing::new(code.to_string()));
        let same = format!("from {}", file.display());
        // A move that waits for a computer that is broken for good is asked about again and again: the restore takes
        // its turn between two of those.
        let end = Instant::now() + Duration::from_secs(300);
        loop {
            let (me, file, code) = (me.clone(), file.clone(), code.clone());
            match self.watched("restore", same.clone(), async move { me.home_restore_now(&file, &code).await }).await {
                Err(e) if e.kind == "busy" && self.waits_for_other() && Instant::now() < end => {
                    tokio::time::sleep(Duration::from_millis(200)).await
                }
                r => return r,
            }
        }
    }

    /// A move is left half done here and `recover` is asking the other computer about it.
    fn waits_for_other(&self) -> bool {
        self.kit.recovering.load(Ordering::SeqCst) && self.kit.unfinished()
    }

    async fn home_restore_now(self: Arc<Shared>, file: &Path, code: &str) -> Result<Value, Refusal> {
        let code = RecoveryCode::parse(code).ok_or_else(|| {
            Refusal::new(
                "bad_code",
                "That isn't a recovery code. It's 26 letters and digits, shown when the first backup was made.",
            )
        })?;
        let _one = self
            .kit
            .one
            .try_lock()
            .map_err(|_| Refusal::new("busy", "A move, a backup or a restore is under way here."))?;
        let _files = self.kit.changing(TURN).await?;
        if !self.kit.can_host() {
            return Err(Refusal::new(
                "no_parts",
                NO_PARTS.replace("That computer", "This computer").replace(" there", ""),
            ));
        }
        let of = |e: BackupError| {
            let kind = match &e {
                BackupError::NotBackup => "not_backup",
                BackupError::Newer => "newer",
                BackupError::WrongCode => "wrong_code",
                BackupError::Damaged => "damaged",
                BackupError::Io(_) => "failed",
            };
            Refusal::new(kind, e.to_string())
        };
        let (header, _) = std::fs::File::open(file)
            .map_err(BackupError::Io)
            .and_then(|mut f| backup::read_header(&mut f))
            .map_err(of)?;
        let home: DeviceId =
            header.home.parse().ok().filter(DeviceId::is_key).ok_or_else(|| of(BackupError::Damaged))?;
        let _busy = self.busy.lock().await;
        let note = self.kit.stood_down();
        if read_mode(&self.places.server_json) != Mode::Off && note.is_none() {
            return Err(Refusal::new(
                "is_home",
                "This computer is a home computer already. A backup is restored on a computer that isn't one.",
            ));
        }
        let cfg = self.config().unwrap_or_default();
        if let Some(h) = cfg.home.as_ref().filter(|h| h.id != home) {
            return Err(other_home(h));
        }
        // A move that was left here ends with the restore. The other computer may have taken over with the epoch after
        // the move's: this one goes above that, so the other steps back if it comes back.
        let left = load::<MoveJournal>(&self.kit.file(MOVE_JOURNAL));
        if left.as_ref().is_some_and(|j| j.home != home) {
            return Err(Refusal::new(
                "unfinished",
                "A move of another home computer isn't finished here. Finish it first: switchboard-node home move \
                 --resume",
            ));
        }
        let above = [
            left.as_ref().map_or(0, |j| j.epoch.saturating_add(1)),
            note.as_ref().filter(|n| n.home == home.to_string()).map_or(0, |n| n.epoch.saturating_add(1)),
            self.kit.arrival()?.filter(|a| a.home == home).map_or(0, |a| a.epoch),
        ];
        let above = above.into_iter().max().unwrap_or(0);
        if self.kit.mover.status(&self.kit.folders).await?.held {
            return Err(Refusal::new(
                "held",
                "A Switchboard server is running on this computer. Stop it first: switchboard stop",
            ));
        }
        // what this computer held of the home's list, as one of its computers or as the home computer until it stepped
        // back: usually newer than the backup
        let held = RosterCache::load(&self.places.roster, home);
        let witness = held.get();
        // The restore outranks every other one this computer knows of, also when its clock is behind.
        let was = Store::new(&self.places.roster_state).private().bak(Bak::Fresh).load_json::<Counters>().0;
        let was = was.map(|c| [c.claim().restore, c.adopted.and_then(|s| s.restore), c.above.and_then(|s| s.restore)]);
        let lists = held.all().into_iter().map(|l| l.body.restore).chain([note.as_ref().and_then(|n| n.restore)]);
        let known = was.into_iter().flatten().chain(lists).flatten().map(|r| r.at).max().unwrap_or(0);
        let failed = |e: std::io::Error| Refusal::new("failed", format!("The backup couldn't be unpacked here ({e})."));
        let tar = private_dir(&self.kit.folders.state, INCOMING).map_err(failed)?.join("restore.tar");
        let (from, to) = (file.to_path_buf(), tar.clone());
        let opened = tokio::task::spawn_blocking(move || {
            let mut input = std::io::BufReader::new(std::fs::File::open(&from)?);
            let mut out = std::io::BufWriter::new(private_file(&to)?);
            let r = backup::open(&code, &mut input, &mut out)?;
            out.into_inner().map_err(|e| BackupError::Io(e.into_error()))?.sync_all()?;
            Ok::<_, BackupError>(r)
        })
        .await
        .map_err(|e| Refusal::new("internal", e.to_string()))?;
        let (header, key) = match opened {
            Ok(r) => r,
            Err(e) => {
                let _ = std::fs::remove_file(&tar);
                return Err(of(e));
            }
        };
        let key = DeviceKey::from_bytes(*key);
        if key.id() != home {
            let _ = std::fs::remove_file(&tar);
            return Err(of(BackupError::Damaged));
        }
        let staged = self.kit.mover.stage(&self.kit.folders, &tar, None).await;
        let _ = std::fs::remove_file(&tar);
        staged?;
        // Keep the existing role alive until both recovery files are durable.
        if !self.take_lock() {
            let _ = self.kit.mover.discard(&self.kit.folders).await;
            return Err(Refusal::new(
                "key_in_use",
                "Another switchboard-node on this computer is using its key. Stop it and try again.",
            ));
        }
        let now = self.clock.now();
        let restore = Restore { at: now.max(known.max(header.made).saturating_add(1)), id: roster::random_id() };
        let journal = ArriveJournal {
            v: 1,
            state: "committing".into(),
            home,
            epoch: header.epoch.max(witness.as_ref().map_or(0, |w| w.body.epoch)).max(above).saturating_add(1),
            was: read_key(&self.places.key).map(|k| k.id()),
            old_id: None,
            old_name: String::new(),
            old_machine: None,
            retire: false,
            restored: Some(now),
            restore: Some(restore),
            turn: roster::random_id(),
            move_id: String::new(),
            moves: vec![],
        };
        let epoch = journal.epoch;
        let saved = self.kit.test_full("restore journal").and_then(|()| save(&self.kit.file(ARRIVE_JOURNAL), &journal));
        if let Err(e) = saved {
            let _ = self.kit.mover.discard(&self.kit.folders).await;
            return Err(e);
        }
        if let Err(e) = self.kit.test_save("restore key").and_then(|()| put_key(&self.kit.file(ARRIVING_KEY), &key)) {
            let _ = std::fs::remove_file(self.kit.file(ARRIVE_JOURNAL));
            let _ = self.kit.mover.discard(&self.kit.folders).await;
            return Err(Refusal::new("save", format!("The key couldn't be saved here ({e}). Nothing was changed.")));
        }
        drop(key);
        self.stop().await;
        if !self.settle_locked().await? {
            return Err(Refusal::new("failed", "This computer couldn't finish becoming the home computer."));
        }
        self.kit.frozen.store(false, Ordering::SeqCst);
        let devices = Paired::load(&self.places.paired).list();
        drop(_busy);
        self.start_parts().await;
        self.reload.notify_one();
        Ok(json!({
            "ok": true, "home": home.to_string(), "epoch": epoch, "made": header.made, "version": header.version,
            "devices": devices.iter().map(|d| json!({"name": d.name, "kind": d.kind, "machine": d.machine})).collect::<Vec<_>>(),
        }))
    }

    /// Another computer (e.g. a trial restore) claims to be home and can't be reached (#572).
    pub fn claimed_home(&self) -> Option<Value> {
        self.runtime().and_then(|r| {
            let c = self.other_claim(&r)?;
            Some(json!({"restored": c.restore.map(|r| r.at), "line": CLAIMED, "pair": self.claim_pair(&r, c)}))
        })
    }

    /// Where this computer stands: home or not, a move under way, a note that it stood down.
    pub fn home_status(&self) -> Value {
        let note = self.kit.stood_down();
        let journal = load::<MoveJournal>(&self.kit.file(MOVE_JOURNAL));
        let rt = self.runtime();
        let role = match (&rt, self.role()) {
            (Some(r), _) if r.home.is_some() => "home",
            (_, Role::Member(_)) => "member",
            (_, Role::Home) => "home",
            _ => "off",
        };
        let running = self.kit.job.lock().unwrap_or_else(|e| e.into_inner());
        let running = running.as_ref().filter(|j| j.running()).map(|j| json!({"what": j.what, "since": j.since}));
        let failed = self.kit.unseen.lock().unwrap_or_else(|e| e.into_inner()).clone();
        json!({
            "ok": true, "running": running,
            "failed": failed.map(|(what, why)| json!({"what": what, "error": why})),
            "role": role, "can_host": self.kit.can_host(),
            "epoch": rt.as_ref().filter(|r| r.home.is_some()).map(|r| self.epoch_now(r)),
            "stood_down": note.as_ref().map(|n| json!({"why": n.why, "at": n.at, "line": stood_down_line(n)})),
            "claimed": rt.as_ref().and_then(|r| self.other_claim(r))
                .map(|c| json!({"restored": c.restore.map(|r| r.at), "line": CLAIMED})),
            "move": journal.map(|j| json!({"state": j.state, "to": j.target.name, "started": j.started, "retire": j.retire})),
            "arriving": self.kit.arriving(),
            "check": (role == "home" && self.to_check()).then(|| json!({"line": CHECK})),
            "backup": {
                "code_made": self.kit.file(BACKUP_KEY).exists(),
                "code_waits": self.kit.new_code.lock().unwrap_or_else(|e| e.into_inner()).is_some(),
            },
        })
    }

    /// A computer that stood down holds the home's key in its key file until it is paired again: it must never
    /// use it. Called before this computer's key is used to pair with a home computer.
    pub(super) fn drop_home_key(&self) {
        let Some(note) = stood_down(&self.kit.folders.config) else { return };
        if read_key(&self.places.key).is_some_and(|k| k.id().to_string() == note.home)
            && DeviceKey::replace(&self.places.key).is_ok()
        {
            log("keys: this computer was a home computer, so it made a new key of its own before pairing");
        }
    }
}
