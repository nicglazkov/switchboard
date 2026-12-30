//! Making this computer the Switchboard server, from the empty board ("Run the server on this computer"). What the
//! guided setup checks first (is it a laptop, is Python 3 here, are the ports free, is there a server already), the
//! server kit the app carries (`Contents/Resources/server-kit` on a Mac: `server/`, `agent/sb.py`,
//! `scripts/install/` and the hub, laid out as the repository has them, so `install-server.sh` finds them), the
//! installer's command line, and its progress read from the `== <step>` lines it prints when its output is not a
//! terminal. The parsers and the decisions are plain functions with tests; only the `detect_*` and `find_*`
//! functions look at the machine.

pub mod rollback;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::api::{ApiSetupOption, ApiSetupOptions};
use crate::firstrun::Found;

/// The ports the server set up on this kind of computer listens on, or will: those in ports.json, else 8130 for the
/// server, 8131 for the downloads for Add a machine and 8132 for the hub.
pub fn ports(_os: Os) -> Vec<u16> {
    crate::ports::here().to_vec()
}

/// Where the installer puts the server, given the home folder (`%LOCALAPPDATA%` on Windows).
pub fn app_dir(os: Os, home: &Path) -> PathBuf {
    match os {
        Os::Windows => home.join("Switchboard").join("app"),
        _ => home.join(".local/share/switchboard/app"),
    }
}

/// Whether the `switchboard` command is where the installer puts it on a Mac or Linux. The desktop app was once saved
/// under the same name, and that one isn't a script.
pub fn has_command(home: &Path) -> bool {
    let mut two = [0; 2];
    let f = std::fs::File::open(home.join(".local/bin/switchboard"));
    f.and_then(|mut f| std::io::Read::read_exact(&mut f, &mut two)).is_ok() && two == *b"#!"
}

/// Whether an earlier setup already put the server on this computer (it may not be running).
pub fn server_installed(os: Os) -> bool {
    let home = match os {
        Os::Windows => std::env::var_os("LOCALAPPDATA"),
        _ => std::env::var_os("HOME"),
    };
    home.is_some_and(|h| app_dir(os, Path::new(&h)).is_dir())
}

/// Where the app connects once the server runs here.
pub fn local_url() -> String {
    format!("http://localhost:{}", crate::ports::here()[0])
}

/// The oldest Python the server runs on.
pub const PYTHON_MIN: (u32, u32) = (3, 9);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Mac,
    Windows,
    Linux,
}

impl Os {
    pub fn this() -> Os {
        if cfg!(target_os = "macos") {
            Os::Mac
        } else if cfg!(windows) {
            Os::Windows
        } else {
            Os::Linux
        }
    }

    /// "this Mac", "this PC", "this computer".
    pub fn this_one(self) -> &'static str {
        match self {
            Os::Mac => "this Mac",
            Os::Windows => "this PC",
            Os::Linux => "this computer",
        }
    }

    /// The installer's name for it (install-server.sh's `$OSN`).
    fn short(self) -> &'static str {
        match self {
            Os::Mac => "mac",
            Os::Windows => "windows",
            Os::Linux => "linux",
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Is it a laptop
// ---------------------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Power {
    /// It has a built-in battery or a laptop's model name: why we think so.
    Laptop(String),
    Desktop,
    /// Could not tell.
    Unknown,
}

/// What Apple's laptop model names start with, lowercased.
const LAPTOP_MODEL: &str = "macbook"; // leakscan: allow

/// A Mac, from `pmset -g batt` and `sysctl -n hw.model`. Apple silicon laptops have model names like "Mac14,2", so
/// the built-in battery is the main sign; a laptop model name is the other.
pub fn mac_power(pmset: &str, model: &str) -> Power {
    if pmset.lines().any(|l| l.contains("InternalBattery")) {
        return Power::Laptop("It has a built-in battery.".into());
    }
    if model.to_ascii_lowercase().contains(LAPTOP_MODEL) {
        return Power::Laptop(format!("It is a {}.", model.trim()));
    }
    if pmset.trim().is_empty() { Power::Unknown } else { Power::Desktop }
}

/// One entry of /sys/class/power_supply: its folder name, `type` and `scope`.
#[derive(Debug, Clone, Default)]
pub struct Supply {
    pub name: String,
    pub kind: String,
    pub scope: String,
}

/// Linux, from /sys/class/power_supply and /sys/class/dmi/id/chassis_type. A battery whose scope is "Device" is a
/// mouse's or a headset's, not the computer's.
pub fn linux_power(supplies: &[Supply], chassis: Option<u32>) -> Power {
    let own = supplies.iter().any(|s| {
        !s.scope.trim().eq_ignore_ascii_case("device")
            && (s.kind.trim().eq_ignore_ascii_case("battery") || s.name.starts_with("BAT"))
    });
    if own {
        return Power::Laptop("It has a built-in battery.".into());
    }
    // SMBIOS chassis types: portable, laptop, notebook, hand held, sub notebook, tablet, convertible, detachable.
    if chassis.is_some_and(|c| matches!(c, 8 | 9 | 10 | 11 | 14 | 30 | 31 | 32)) {
        return Power::Laptop("It's built as a laptop.".into());
    }
    if chassis.is_some() || !supplies.is_empty() { Power::Desktop } else { Power::Unknown }
}

/// Windows, from GetSystemPowerStatus's BatteryFlag: 128 is "no system battery", 255 "unknown".
pub fn windows_power(battery_flag: u8) -> Power {
    match battery_flag {
        128 => Power::Desktop,
        255 => Power::Unknown,
        _ => Power::Laptop("It has a built-in battery.".into()),
    }
}

/// Looks at this computer.
pub fn detect_power() -> Power {
    #[cfg(target_os = "macos")]
    {
        let pmset = run_out("/usr/bin/pmset", &["-g", "batt"]).unwrap_or_default();
        let model = run_out("/usr/sbin/sysctl", &["-n", "hw.model"]).unwrap_or_default();
        mac_power(&pmset, &model)
    }
    #[cfg(windows)]
    {
        windows_power(win::battery_flag().unwrap_or(255))
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let mut supplies = Vec::new();
        if let Ok(dir) = std::fs::read_dir("/sys/class/power_supply") {
            for e in dir.flatten() {
                let p = e.path();
                let read = |f: &str| std::fs::read_to_string(p.join(f)).unwrap_or_default();
                supplies.push(Supply {
                    name: e.file_name().to_string_lossy().into_owned(),
                    kind: read("type"),
                    scope: read("scope"),
                });
            }
        }
        let chassis =
            std::fs::read_to_string("/sys/class/dmi/id/chassis_type").ok().and_then(|s| s.trim().parse().ok());
        linux_power(&supplies, chassis)
    }
}

#[cfg(windows)]
mod win {
    #[repr(C)]
    #[derive(Default)]
    struct SystemPowerStatus {
        ac_line_status: u8,
        battery_flag: u8,
        battery_life_percent: u8,
        system_status_flag: u8,
        battery_life_time: u32,
        battery_full_life_time: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemPowerStatus(status: *mut SystemPowerStatus) -> i32;
    }

    pub fn battery_flag() -> Option<u8> {
        let mut s = SystemPowerStatus::default();
        // SAFETY: a plain out parameter of the documented layout.
        let ok = unsafe { GetSystemPowerStatus(&mut s) };
        (ok != 0).then_some(s.battery_flag)
    }
}

#[cfg(target_os = "macos")]
fn run_out(program: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new(program).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

// ---------------------------------------------------------------------------------------------------------------
// Python 3
// ---------------------------------------------------------------------------------------------------------------

/// "3.12.4" from what `python3 -c 'print(...)'` or `python3 --version` printed.
pub fn python_version(out: &str) -> Option<(u32, u32, u32)> {
    let v = out.trim().trim_start_matches("Python").trim();
    let mut it = v.split(['.', ' ', '+']).map(|p| p.trim_end_matches(|c: char| !c.is_ascii_digit()).parse::<u32>());
    let major = it.next()?.ok()?;
    let minor = it.next()?.ok()?;
    let patch = it.next().and_then(|p| p.ok()).unwrap_or(0);
    Some((major, minor, patch))
}

pub fn python_new_enough(v: (u32, u32, u32)) -> bool {
    (v.0, v.1) >= PYTHON_MIN
}

/// Python 3 on this computer: the program and its version, or why there is none, in plain words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Python {
    Found {
        path: PathBuf,
        version: String,
    },
    /// The kit carries Switchboard's own Python for this computer, so it needs none of its own.
    Own {
        version: String,
    },
    Missing(String),
    TooOld(String),
}

/// Where a Python 3 may be: Homebrew's first (an app started from the Dock has a short PATH), then PATH, then the
/// system's.
fn python_candidates(os: Os) -> Vec<PathBuf> {
    let exe = if os == Os::Windows { "python.exe" } else { "python3" };
    let mut dirs: Vec<PathBuf> = Vec::new();
    if os == Os::Mac {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    if os != Os::Windows {
        dirs.push(PathBuf::from("/usr/bin"));
    }
    let mut out: Vec<PathBuf> = Vec::new();
    for d in dirs {
        let p = d.join(exe);
        if p.is_file() && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// The names of the kinds of computer a kit may carry Python for here (scripts/install/python-pins.txt). A Mac's kit
/// carries both of its kinds, and install-server.sh picks the one for the chip.
pub fn python_kinds(os: Os, arch: &str) -> Vec<String> {
    let arch = match arch {
        "aarch64" | "arm64" => "arm64",
        "x86_64" | "amd64" => "x86_64",
        _ => return Vec::new(),
    };
    match os {
        Os::Mac => vec!["mac-arm64".into(), "mac-x86_64".into()],
        _ => vec![format!("{}-{arch}", os.short())],
    }
}

/// Python for this computer: the kit's own when it carries one (the installer uses that one first), else what
/// find_python finds on the computer.
pub fn python_for(os: Os, kit: Option<&Kit>) -> Python {
    match kit.and_then(|k| k.python(os, std::env::consts::ARCH)) {
        Some(version) => Python::Own { version },
        None => find_python(os),
    }
}

/// Finds Python 3. On a Mac, /usr/bin/python3 is only a stand-in until Apple's command line tools are installed
/// (running it then opens Apple's install dialog), so it counts only when `xcode-select -p` says they are.
pub fn find_python(os: Os) -> Python {
    let mut old = None;
    for p in python_candidates(os) {
        if os == Os::Mac && p == Path::new("/usr/bin/python3") && !mac_tools_installed() {
            continue;
        }
        let Ok(out) =
            crate::quiet::command(&p).args(["-c", "import sys; print('%d.%d.%d' % sys.version_info[:3])"]).output()
        else {
            continue;
        };
        let Some(v) = python_version(&String::from_utf8_lossy(&out.stdout)).filter(|_| out.status.success()) else {
            continue;
        };
        let shown = format!("{}.{}.{}", v.0, v.1, v.2);
        if python_new_enough(v) {
            return Python::Found { path: p, version: shown };
        }
        old.get_or_insert(shown);
    }
    match old {
        Some(v) => Python::TooOld(format!(
            "Python {v} is too old. Install Python {}.{} or newer, then choose Check again.",
            PYTHON_MIN.0, PYTHON_MIN.1
        )),
        None => Python::Missing(match os {
            Os::Mac => "Install Apple's command line tools, then choose Check again.".into(),
            Os::Windows => "Python 3 isn't installed. Get it from python.org, then check again.".into(),
            Os::Linux => "Python 3 isn't installed. Add it with your package manager, then check again.".into(),
        }),
    }
}

fn mac_tools_installed() -> bool {
    std::process::Command::new("/usr/bin/xcode-select")
        .arg("-p")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

// ---------------------------------------------------------------------------------------------------------------
// Ports
// ---------------------------------------------------------------------------------------------------------------

/// The ports something already listens on. A port counts as taken when it cannot be bound, or when something
/// answers on it (a program listening only on 127.0.0.1 does not stop a bind to every address on every system).
pub fn busy_ports(ports: &[u16]) -> Vec<u16> {
    use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
    ports
        .iter()
        .copied()
        .filter(|&p| {
            let bound = TcpListener::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, p))).is_ok();
            let answers =
                TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, p)), Duration::from_millis(300))
                    .is_ok();
            !bound || answers
        })
        .collect()
}

/// Who has each of the ports, in the installer's own words ("nginx already uses port 8130."). `python` runs the kit's
/// server/ports.py. Without one, or when it doesn't answer, the check says it without a name.
pub fn who_has(kit: &Kit, python: &Path, busy: &[u16]) -> Vec<String> {
    // (it takes three ports, and is told to skip the ones nothing was asked about)
    let three: Vec<u16> = (0..3).map(|i| busy.get(i).copied().unwrap_or(i as u16 + 1)).collect();
    let mut cmd = crate::quiet::command(python);
    cmd.arg("-B").arg(kit.root.join("server/ports.py")).arg("taken");
    cmd.arg(three.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(","));
    cmd.args(three.iter().skip(busy.len()).map(|p| format!("--skip={p}")));
    let Ok(out) = cmd.output() else { return Vec::new() };
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().filter_map(|l| l.split_once('\t')).map(|(_, said)| said.trim().to_string()).collect()
}

/// "8131", "8130 and 8132", "8130, 8131 and 8132".
pub fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [a] => a.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The check list
// ---------------------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// Still looking.
    Wait,
    Ok,
    /// Fine to go on, after reading it (the laptop warning needs a yes of its own).
    Warn,
    /// Has to be fixed first.
    Bad,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Kit,
    Laptop,
    Python,
    Ports,
    Others,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub key: Key,
    pub title: String,
    pub mark: Mark,
    pub detail: String,
}

/// What the checks found. None: still looking.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub power: Option<Power>,
    pub python: Option<Python>,
    pub busy: Option<Vec<u16>>,
    /// Who has those ports, a sentence each (`who_has`).
    pub who: Vec<String>,
    /// The user said to use other ports in their place.
    pub other_ports: bool,
    /// The search is still running.
    pub searching: bool,
    /// Servers on other computers.
    pub others: Vec<Found>,
    /// A server that already runs here.
    pub here: Option<Found>,
    /// The app carries the server kit.
    pub kit: bool,
    /// An earlier setup left the server's files here, so busy ports are its own services (a setup that failed at
    /// the last step and is tried again). The installer restarts them.
    pub installed: bool,
}

pub fn checks(os: Os, f: &Facts) -> Vec<Check> {
    let this = os.this_one();
    let mut out = Vec::new();
    #[cfg(windows)]
    if !f.kit && BUNDLE.get().is_some() {
        return vec![Check {
            key: Key::Kit,
            title: "Couldn't unpack the server".into(),
            mark: Mark::Bad,
            detail: "Check free space and Windows Security, then choose Check again.".into(),
        }];
    }
    if !f.kit {
        out.push(Check {
            key: Key::Kit,
            title: "The server comes with this app".into(),
            mark: Mark::Bad,
            detail: "This copy of the app doesn't include the server. Use the script in the setup guide \
                     instead."
                .into(),
        });
    }
    out.push(match &f.power {
        None => Check {
            key: Key::Laptop,
            title: "Checking the type of computer".into(),
            mark: Mark::Wait,
            detail: String::new(),
        },
        Some(Power::Laptop(why)) => Check {
            key: Key::Laptop,
            title: format!("{} looks like a laptop", capital(this)),
            mark: Mark::Warn,
            detail: format!(
                "{why} Closing the lid may put it to sleep. Taking it with you may disconnect your other devices. A \
                 computer you can leave on at home is usually a better choice."
            ),
        },
        Some(Power::Desktop) => Check {
            key: Key::Laptop,
            title: format!("{} appears to be a desktop computer", capital(this)),
            mark: Mark::Ok,
            detail: "Switchboard didn't find a built-in battery. Check that the computer can stay awake.".into(),
        },
        Some(Power::Unknown) => Check {
            key: Key::Laptop,
            title: format!("Check that {this} can stay awake"),
            mark: Mark::Ok,
            detail: "Switchboard couldn't tell whether it's a laptop. Use a computer you can leave plugged in and \
                     connected."
                .into(),
        },
    });
    out.push(match &f.python {
        None => {
            Check { key: Key::Python, title: "Looking for Python 3".into(), mark: Mark::Wait, detail: String::new() }
        }
        Some(Python::Found { version, .. }) => Check {
            key: Key::Python,
            title: format!("Python {version} is installed"),
            mark: Mark::Ok,
            detail: "This version can run the Switchboard server.".into(),
        },
        Some(Python::Own { version }) => Check {
            key: Key::Python,
            title: format!("Switchboard includes Python {version}"),
            mark: Mark::Ok,
            detail: "You don't need to install Python separately.".into(),
        },
        Some(Python::Missing(why)) => {
            Check { key: Key::Python, title: "Python 3 is missing".into(), mark: Mark::Bad, detail: why.clone() }
        }
        Some(Python::TooOld(why)) => {
            let (title, detail) = why.split_once(". ").map_or(("Python is too old", why.as_str()), |(t, d)| (t, d));
            Check { key: Key::Python, title: title.into(), mark: Mark::Bad, detail: detail.into() }
        }
    });
    let all = and_list(&ports(os).iter().map(|p| p.to_string()).collect::<Vec<_>>());
    out.push(match &f.busy {
        None => Check { key: Key::Ports, title: "Checking the ports".into(), mark: Mark::Wait, detail: String::new() },
        Some(b) if b.is_empty() => Check {
            key: Key::Ports,
            title: format!("Ports {all} are available"),
            mark: Mark::Ok,
            detail: "Switchboard uses separate ports for the server, downloads and the hub.".into(),
        },
        Some(b) => {
            let names: Vec<String> = b.iter().map(|p| p.to_string()).collect();
            let (one, verb) = if b.len() == 1 { ("Port", "is") } else { ("Ports", "are") };
            if f.installed {
                Check {
                    key: Key::Ports,
                    title: format!("Switchboard is already using {}", and_list(&names)),
                    mark: Mark::Ok,
                    detail: "Part of an earlier installation is running. Setup will restart it.".into(),
                }
            } else if f.other_ports {
                Check {
                    key: Key::Ports,
                    title: format!(
                        "Switchboard will choose {} instead of {}",
                        other_ports_words(b.len()),
                        and_list(&names)
                    ),
                    mark: Mark::Ok,
                    detail: "The other program will keep running. Switchboard will remember the new ports.".into(),
                }
            } else {
                let who = match f.who.as_slice() {
                    [] => format!("Another program on {this} is using {}.", and_list(&names)),
                    who => who.join(" "),
                };
                Check {
                    key: Key::Ports,
                    title: format!("{one} {} {verb} in use", and_list(&names)),
                    mark: Mark::Bad,
                    detail: format!(
                        "{who} Switchboard normally uses {all}. Close the other program and check again, or let \
                         Switchboard choose {}.",
                        other_ports_words(b.len())
                    ),
                }
            }
        }
    });
    out.push(if let Some(h) = &f.here {
        Check {
            key: Key::Others,
            title: format!("Switchboard is already running on {this}"),
            mark: Mark::Bad,
            detail: format!("Connect to {} to use the existing server.", h.shown()),
        }
    } else if f.searching {
        Check { key: Key::Others, title: "Looking for other servers".into(), mark: Mark::Wait, detail: String::new() }
    } else if f.others.is_empty() {
        Check {
            key: Key::Others,
            title: "No other Switchboard server found on this network".into(),
            mark: Mark::Ok,
            detail: "Your devices can connect to this one after setup.".into(),
        }
    } else {
        let names: Vec<String> = f.others.iter().map(|o| o.name.clone()).collect();
        Check {
            key: Key::Others,
            title: format!("Switchboard is already running on {}", and_list(&names)),
            mark: Mark::Warn,
            detail: "You can use that server or set up another one here. If your devices find both, they'll ask which \
                     one to use."
                .into(),
        }
    });
    out
}

/// "an available port" or "available ports", for so many that are in use.
pub fn other_ports_words(n: usize) -> &'static str {
    if n == 1 { "an available port" } else { "available ports" }
}

fn free_ones(n: usize) -> &'static str {
    if n == 1 { "a free port" } else { "free ports" }
}

/// The ports Switchboard will answer on, for the page before the installer runs: "8130, 8132 and a free port in place
/// of 8131". `taken` are the ones it was told to leave to another program.
pub fn ports_words(all: &[u16], taken: &[u16]) -> String {
    let words = |v: Vec<&u16>| v.iter().map(|p| p.to_string()).collect::<Vec<_>>();
    let mut out = words(all.iter().filter(|p| !taken.contains(p)).collect());
    if !taken.is_empty() {
        out.push(format!("{} in place of {}", free_ones(taken.len()), and_list(&words(taken.iter().collect()))));
    }
    and_list(&out)
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// A check is still running.
    Checking,
    /// Something has to be fixed first.
    Blocked,
    /// The laptop warning has to be answered first.
    NeedsYes,
    Go,
}

/// Whether the setup may go on. `laptop_yes`: the user said to use the laptop anyway.
pub fn verdict(checks: &[Check], laptop_yes: bool) -> Verdict {
    if checks.iter().any(|c| c.mark == Mark::Bad) {
        return Verdict::Blocked;
    }
    if checks.iter().any(|c| c.mark == Mark::Wait) {
        return Verdict::Checking;
    }
    if !laptop_yes && checks.iter().any(|c| c.key == Key::Laptop && c.mark == Mark::Warn) {
        return Verdict::NeedsYes;
    }
    Verdict::Go
}

// ---------------------------------------------------------------------------------------------------------------
// The server kit and the installer
// ---------------------------------------------------------------------------------------------------------------

/// The server and its installer, as the app carries them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kit {
    pub root: PathBuf,
    #[cfg(windows)]
    pub scratch: Option<std::sync::Arc<KitFolder>>,
}

#[cfg(windows)]
static BUNDLE: std::sync::OnceLock<&'static [u8]> = std::sync::OnceLock::new();

#[cfg(windows)]
#[derive(Debug, PartialEq, Eq)]
pub struct KitFolder(PathBuf);

#[cfg(windows)]
impl Drop for KitFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(windows)]
impl Kit {
    pub fn bundle(bytes: &'static [u8]) {
        let _ = BUNDLE.set(bytes);
    }

    // Never run files left by an interrupted extraction. Keep this directory alive until the installer exits.
    fn unpack(bytes: &[u8]) -> Option<Self> {
        use std::fs;
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
        let root = std::env::temp_dir().join(format!("sb-home-{}-{stamp}", std::process::id()));
        fs::create_dir(&root).ok()?;
        let folder = KitFolder(root.clone());
        let archive = root.join("kit.tar.gz");
        fs::write(&archive, bytes).ok()?;
        let tar = PathBuf::from(std::env::var_os("SystemRoot")?).join("System32/tar.exe");
        let result = crate::quiet::command(tar).current_dir(&root).args(["-xzf", "kit.tar.gz"]).output().ok()?;
        if !result.status.success() || !root.join("native/dist/switchboard-node.exe").is_file() {
            return None;
        }
        fs::remove_file(archive).ok()?;
        let mut kit = Self::at(&root)?;
        kit.hub(Os::Windows)?;
        kit.python(Os::Windows, "x86_64")?;
        kit.scratch = Some(std::sync::Arc::new(folder));
        Some(kit)
    }
}

impl Kit {
    pub fn new(root: PathBuf) -> Self {
        Kit {
            root,
            #[cfg(windows)]
            scratch: None,
        }
    }

    /// A kit at `root`, when everything the installer needs is there.
    pub fn at(root: &Path) -> Option<Kit> {
        let has = |p: &str| root.join(p).is_file();
        let script = has("scripts/install/install-server.sh") || has("scripts/install/install-server.ps1");
        (script && has("server/server.py") && has("agent/sb.py") && has("scripts/install/setup.py"))
            .then(|| Kit::new(root.to_path_buf()))
    }

    /// Where the app keeps it: SB_SERVER_KIT when set, else beside the app (a Mac's `Contents/Resources/server-kit`,
    /// elsewhere a `server-kit` folder next to the program).
    pub fn find() -> Option<Kit> {
        if let Some(p) = std::env::var_os("SB_SERVER_KIT") {
            return Kit::at(Path::new(&p));
        }
        #[cfg(windows)]
        if let Some(bytes) = BUNDLE.get() {
            return Self::unpack(bytes);
        }
        let exe = std::env::current_exe().ok()?;
        kit_places(&exe).iter().find_map(|p| Kit::at(p))
    }

    /// The hub built for this kind of computer, when the kit has one.
    pub fn hub(&self, os: Os) -> Option<PathBuf> {
        let name =
            if os == Os::Windows { "switchboard-hub.exe".into() } else { format!("switchboard-hub-{}", os.short()) };
        let p = self.root.join("native/dist").join(name);
        p.is_file().then_some(p)
    }

    /// The version of the Python the kit carries for this kind of computer, when it carries one: laid out as
    /// python/<kind>/ (a Mac's kit, so its programs can be signed) or as python/python-<kind>.tar.gz. "3" when the
    /// kit does not say which (python/VERSION).
    pub fn python(&self, os: Os, arch: &str) -> Option<String> {
        let dir = self.root.join("python");
        let exe = if os == Os::Windows { "python.exe" } else { "bin/python3" };
        let has = python_kinds(os, arch)
            .iter()
            .any(|k| dir.join(k).join(exe).is_file() || dir.join(format!("python-{k}.tar.gz")).is_file());
        has.then(|| {
            std::fs::read_to_string(dir.join("VERSION"))
                .ok()
                .and_then(|t| t.split_whitespace().next().map(str::to_string))
                .filter(|v| python_version(v).is_some())
                .unwrap_or_else(|| "3".into())
        })
    }

    /// The installer and its arguments, run as the user who runs the app (never with sudo). `other_ports`: it picks a
    /// free port in the place of each that another program has.
    pub fn command(&self, os: Os, other_ports: bool) -> (PathBuf, Vec<String>) {
        let script = |n: &str| self.root.join("scripts/install").join(n).display().to_string();
        let (prog, mut args) = match os {
            Os::Windows => (
                PathBuf::from("powershell.exe"),
                ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]
                    .iter()
                    .map(|s| s.to_string())
                    .chain([script("install-server.ps1"), "-NoSetup".into()])
                    .collect(),
            ),
            _ => (
                PathBuf::from("/bin/bash"),
                install_args(&script("install-server.sh"), self.hub(os).map(|h| h.display().to_string()).as_deref()),
            ),
        };
        if other_ports {
            args.push(if os == Os::Windows { "-OtherPorts" } else { "--other-ports" }.into());
        }
        (prog, args)
    }
}

/// Where a kit may sit for the program at `exe`.
pub fn kit_places(exe: &Path) -> Vec<PathBuf> {
    let Some(dir) = exe.parent() else { return Vec::new() };
    vec![dir.join("../Resources/server-kit"), dir.join("server-kit"), dir.join("../share/switchboard/server-kit")]
}

/// install-server.sh's arguments: nothing asked, no first-run setup (the app does that part), and the bundled hub,
/// or none (then there are no terminals and machines are added over ssh, not with a code).
pub fn install_args(script: &str, hub: Option<&str>) -> Vec<String> {
    let mut a = vec![script.to_string(), "--yes".into(), "--no-setup".into()];
    match hub {
        Some(h) => a.extend(["--hub-binary".into(), h.to_string()]),
        None => a.push("--no-hub".into()),
    }
    a
}

/// PATH for the installer: the folder of the Python the check found first, then Homebrew's and the usual ones,
/// then the app's own. An app started from the Dock has only the system's folders.
pub fn install_path(os: Os, python: Option<&Path>, inherited: &str) -> String {
    let sep = if os == Os::Windows { ';' } else { ':' };
    let mut parts: Vec<String> = Vec::new();
    if let Some(d) = python.and_then(|p| p.parent()) {
        parts.push(d.display().to_string());
    }
    if os == Os::Mac {
        parts.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(String::from));
    }
    parts.extend(inherited.split(sep).filter(|s| !s.is_empty()).map(String::from));
    if os != Os::Windows {
        parts.extend(["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(String::from));
    }
    let mut seen: Vec<String> = Vec::new();
    for p in parts {
        if !seen.contains(&p) {
            seen.push(p);
        }
    }
    seen.join(&sep.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepState {
    Todo,
    Now,
    Done,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// The installer's own words after "== ".
    pub raw: String,
    /// What the app shows.
    pub title: String,
    pub state: StepState,
}

/// The installer's progress, read line by line.
#[derive(Debug, Clone, Default)]
pub struct Install {
    pub steps: Vec<Step>,
    tail: Vec<String>,
    /// Some once it ended: whether it worked.
    pub ended: Option<bool>,
    /// The installer said it runs with nothing that starts it at login ("Running it (plain)").
    pub by_hand: bool,
}

/// The optional settings on the setup sheet. Switches only change what is picked here; `body` is what saving sends, so
/// closing the sheet halfway leaves the server as it was.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Choices {
    /// The server's settings, then this computer's own notifications. `on` is what is picked.
    pub rows: Vec<ApiSetupOption>,
    /// What is on now, on the server and here.
    saved: Vec<String>,
    /// The app would ask about these settings (an earlier install, #276): saving here is the answer.
    asked: bool,
}

/// The row that belongs to the app on this computer, not to the server.
pub const HERE: &str = "here";

impl Choices {
    /// `here`: whether this computer's own notifications are on now.
    pub fn new(got: ApiSetupOptions, here: bool) -> Choices {
        let asked = got.ask.is_some();
        let mut rows = got.options;
        rows.push(ApiSetupOption {
            key: HERE.into(),
            label: "Notifications on this computer".into(),
            does: "Show alerts when a chat needs you, a task needs an answer, or work finishes or fails. Some \
                   finished-chat alerts also depend on the Finished chats setting."
                .into(),
            sends: "Switchboard shows the chat name, computer name and relevant status on this computer. These alerts \
                    stay here. Your other devices don't receive them through this setting."
                .into(),
            usage: String::new(),
            on: here,
            place: "Settings > Notifications".into(),
        });
        let mut c = Choices { rows, saved: vec![], asked: false };
        c.keep();
        c.asked = asked;
        c
    }

    pub fn toggle(&mut self, key: &str) {
        if let Some(o) = self.rows.iter_mut().find(|o| o.key == key) {
            o.on = !o.on;
        }
    }

    /// A confirmed undo changes this row's starting point. Keep unrelated, unsaved choices.
    pub fn restored(&mut self, key: &str, on: bool) {
        if let Some(row) = self.rows.iter_mut().find(|o| o.key == key) {
            row.on = on;
            self.saved.retain(|k| k != key);
            if on {
                self.saved.push(key.to_string());
            }
        }
    }

    pub fn all_off(&mut self) {
        self.rows.iter_mut().for_each(|o| o.on = false);
    }

    pub fn any(&self) -> bool {
        self.rows.iter().any(|o| o.on)
    }

    /// Whether something is picked that isn't saved.
    pub fn changed(&self, key: &str) -> bool {
        self.rows.iter().any(|o| o.key == key && o.on != self.saved.contains(&o.key))
    }

    pub fn unsaved(&self) -> bool {
        self.rows.iter().any(|o| o.on != self.saved.contains(&o.key))
    }

    /// The names of the settings that are picked and weren't on before.
    pub fn turning_on(&self) -> Vec<String> {
        self.rows.iter().filter(|o| o.on && !self.saved.contains(&o.key)).map(|o| o.label.clone()).collect()
    }

    /// What is picked has been saved, which also answers the question about these settings.
    pub fn keep(&mut self) {
        self.asked = false;
        self.saved = self.rows.iter().filter(|o| o.on).map(|o| o.key.clone()).collect();
    }

    /// Whether this computer's own notifications are picked.
    pub fn here(&self) -> bool {
        self.rows.iter().any(|o| o.key == HERE && o.on)
    }

    /// The server's settings that differ from what it has: {"<key>": true|false}, and "answered" while it has a question
    /// about them.
    pub fn body(&self) -> serde_json::Value {
        let changed = self.rows.iter().filter(|o| o.key != HERE && o.on != self.saved.contains(&o.key));
        let answered = self.asked.then(|| ("answered".to_string(), true.into()));
        serde_json::Value::Object(changed.map(|o| (o.key.clone(), o.on.into())).chain(answered).collect())
    }

    /// The last page's lines: what is on, and where to change it later.
    pub fn summary(&self) -> String {
        if !self.any() {
            return "All optional settings are off. You can change them in Settings > AI and agent settings, Context \
                    window or Notifications."
                .into();
        }
        let on: Vec<String> = self
            .rows
            .iter()
            .filter(|o| o.on)
            .map(|o| format!("{} is on. Change it in {}.", o.label, o.place))
            .collect();
        on.join("\n")
    }
}

/// How many of the installer's last lines are kept, for an error.
const TAIL: usize = 14;

/// The steps the installer takes, in its words: install-server.sh's, or on Windows install-server.ps1's (which
/// names two of them differently and includes the hub in the server step). The hub step only when there is a hub.
pub fn plan(os: Os, hub: bool) -> Vec<&'static str> {
    if os == Os::Windows {
        return vec!["Checking this PC", "Putting the server in place", "Downloads for adding machines", "Running it"];
    }
    let mut p = vec!["Checking this machine", "Putting the server in place"];
    if hub {
        p.push("The hub");
    }
    p.extend(["Downloads for Add a machine", "Running it"]);
    p
}

/// The app's words for an installer step ("Running it (launchd)" is "Starting Switchboard").
pub fn step_title(raw: &str) -> String {
    let r = raw.trim();
    let known = [
        ("Checking this machine", "Checking this computer"),
        ("Checking this PC", "Checking this computer"),
        ("Putting the server in place", "Installing the server"),
        ("The hub", "Installing the hub for terminals and connection codes"),
        ("Downloads for Add a machine", "Getting downloads ready for your other computers"),
        ("Downloads for adding machines", "Getting downloads ready for your other computers"),
        ("Running it", "Starting the server"),
        ("Linking this PC", "Connecting this PC to the server"),
        ("Keys", "Setting up device keys"),
        ("This computer", "Connecting this computer to the server"),
        ("First-run setup", "First setup"),
    ];
    known.iter().find(|(k, _)| r.starts_with(k)).map(|(_, v)| v.to_string()).unwrap_or_else(|| r.to_string())
}

/// A line without terminal colors.
pub fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut it = line.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            if it.peek() == Some(&'[') {
                it.next();
                for d in it.by_ref() {
                    if d.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        if c != '\r' {
            out.push(c);
        }
    }
    out
}

impl Install {
    pub fn new(plan: &[&str]) -> Install {
        Install {
            steps: plan
                .iter()
                .map(|r| Step { raw: r.to_string(), title: step_title(r), state: StepState::Todo })
                .collect(),
            tail: Vec::new(),
            ended: None,
            by_hand: false,
        }
    }

    /// One line the installer printed.
    pub fn line(&mut self, raw: &str) {
        let l = plain(raw);
        let l = l.trim_end();
        if let Some(name) = l.strip_prefix("== ") {
            let name = name.trim();
            self.by_hand |= name == "Running it (plain)";
            for s in self.steps.iter_mut().filter(|s| s.state == StepState::Now) {
                s.state = StepState::Done;
            }
            let at = self.steps.iter().position(|s| s.state == StepState::Todo && name.starts_with(s.raw.as_str()));
            match at {
                Some(i) => {
                    // Steps it went past without a line of their own count as done.
                    for s in self.steps[..i].iter_mut().filter(|s| s.state == StepState::Todo) {
                        s.state = StepState::Done;
                    }
                    self.steps[i].state = StepState::Now;
                }
                None => {
                    let i = self.steps.iter().rposition(|s| s.state == StepState::Done).map_or(0, |i| i + 1);
                    self.steps
                        .insert(i, Step { raw: name.to_string(), title: step_title(name), state: StepState::Now });
                }
            }
        }
        if !l.trim().is_empty() {
            self.tail.push(l.to_string());
            let over = self.tail.len().saturating_sub(TAIL);
            self.tail.drain(..over);
        }
    }

    /// The installer ended.
    pub fn finish(&mut self, ok: bool) {
        self.ended = Some(ok);
        for s in &mut self.steps {
            s.state = match (ok, s.state) {
                (true, _) => StepState::Done,
                (false, StepState::Now) => StepState::Failed,
                (false, st) => st,
            };
        }
        if !ok
            && !self.steps.iter().any(|s| s.state == StepState::Failed)
            && let Some(s) = self.steps.iter_mut().find(|s| s.state == StepState::Todo)
        {
            s.state = StepState::Failed;
        }
    }

    /// It ended with the server that was here before not back in its place (what install-server.sh and .ps1 say then).
    pub fn not_back(&self) -> bool {
        self.ended == Some(false) && self.tail.iter().any(|l| l.contains("could not be put back"))
    }

    /// Its last lines, oldest first.
    pub fn tail(&self) -> &[String] {
        &self.tail
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The words for the last step
// ---------------------------------------------------------------------------------------------------------------

/// Only used on a first install. Updates leave the installed startup choice alone.
pub fn startup_flag(os: Os, on: bool) -> &'static str {
    match (os, on) {
        (Os::Windows, true) => "-Logon",
        (Os::Windows, false) => "-NoLogon",
        (_, true) => "--service",
        (_, false) => "--no-service",
    }
}

/// How to start the server by hand or turn off automatic startup.
pub fn login_tip(os: Os, by_hand: bool) -> String {
    if by_hand {
        return match os {
            Os::Windows => {
                r#"After a restart, open PowerShell and run
powershell -NoProfile -ExecutionPolicy Bypass -File "$env:LOCALAPPDATA\Switchboard\switchboard.ps1" start"#
            }
            Os::Mac | Os::Linux => {
                "After a restart, open a terminal and run
~/.local/bin/switchboard start"
            }
        }
        .into();
    }
    let flag = if os == Os::Windows { "-NoTasks" } else { "--no-service" };
    format!("To install without automatic startup, run the terminal installer with {flag}.")
}

/// How to keep the server awake: what to do, and the button that opens the right settings (label, link).
pub fn awake_tip(os: Os, laptop: bool) -> (String, Option<(&'static str, &'static str)>) {
    match (os, laptop) {
        (Os::Mac, false) => (
            "Open System Settings > Energy. Turn on \"Prevent automatic sleeping when the display is off\" and \
             \"Wake for network access\". To recover after a power cut, also turn on \"Start up automatically after a \
             power failure\"."
                .into(),
            Some(("Open Energy settings", "x-apple.systempreferences:com.apple.Energy-Saver-Settings.extension")),
        ),
        (Os::Mac, true) => (
            "Leave the laptop plugged in with the lid open. In System Settings > Battery > Options, turn on \"Prevent \
             automatic sleeping on power adapter when the display is off\" and \"Wake for network access\"."
                .into(),
            Some(("Open Battery settings", "x-apple.systempreferences:com.apple.Battery-Settings.extension")),
        ),
        (Os::Windows, _) => (
            "Open Settings > System > Power and set sleep to Never when plugged in.".into(),
            Some(("Open Power settings", "ms-settings:powersleep")),
        ),
        (Os::Linux, _) => {
            ("In your system's power settings, turn off automatic suspend while it's plugged in.".into(), None)
        }
    }
}

/// How to pair a phone or tablet with the new server.
pub fn find_tip(os: Os) -> String {
    let mut s = "Choose Open Devices, then Add a device. Open Switchboard on your phone or tablet and scan the QR \
                 code or paste the invitation link."
        .to_string();
    if os == Os::Mac {
        s.push_str(" If macOS asks whether Python may accept incoming network connections, choose Allow.");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAPTOP: &str = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=4653155)\t85%; discharging; \
                           4:12 remaining present: true\n";
    const MINI: &str = "Now drawing from 'AC Power'\n";
    const UPS: &str = "Now drawing from 'AC Power'\n -CyberPower UPS (id=1234)\t100%; charged; present: true\n";

    #[test]
    fn a_mac_with_a_battery_is_a_laptop() {
        assert!(matches!(mac_power(LAPTOP, "Mac14,2"), Power::Laptop(_)), "Apple silicon names say nothing");
        assert_eq!(mac_power(MINI, "Mac14,3"), Power::Desktop);
        assert_eq!(mac_power(UPS, "Macmini9,1"), Power::Desktop, "a UPS is not a built-in battery");
        assert!(matches!(mac_power(MINI, "MacBookPro18,3"), Power::Laptop(ref w) if w.contains("MacBookPro18,3")));
        assert_eq!(mac_power("", ""), Power::Unknown);
        assert_eq!(mac_power("", "Mac14,2"), Power::Unknown);
    }

    #[test]
    fn linux_and_windows_batteries() {
        let s = |n: &str, k: &str, sc: &str| Supply { name: n.into(), kind: k.into(), scope: sc.into() };
        assert!(matches!(linux_power(&[s("AC", "Mains\n", ""), s("BAT0", "Battery\n", "")], None), Power::Laptop(_)));
        assert_eq!(
            linux_power(&[s("hidpp_battery_0", "Battery\n", "Device\n")], Some(3)),
            Power::Desktop,
            "a mouse battery does not make a laptop"
        );
        assert!(matches!(linux_power(&[], Some(10)), Power::Laptop(_)));
        assert_eq!(linux_power(&[], None), Power::Unknown);
        assert_eq!(windows_power(128), Power::Desktop);
        assert_eq!(windows_power(255), Power::Unknown);
        assert!(matches!(windows_power(1), Power::Laptop(_)));
        assert!(matches!(windows_power(8), Power::Laptop(_)));
    }

    #[test]
    fn python_versions() {
        assert_eq!(python_version("3.12.4\n"), Some((3, 12, 4)));
        assert_eq!(python_version("Python 3.9.6"), Some((3, 9, 6)));
        assert_eq!(python_version("3.13.0rc1"), Some((3, 13, 0)));
        assert_eq!(python_version("nope"), None);
        assert!(python_new_enough((3, 9, 0)));
        assert!(!python_new_enough((3, 8, 18)));
        assert!(python_new_enough((4, 0, 0)));
    }

    #[test]
    fn a_kit_with_its_own_python_needs_none_on_the_computer() {
        let d = crate::testdir::path("sb-kit-python");
        std::fs::create_dir_all(d.join("python/mac-arm64/bin")).unwrap();
        let kit = Kit::new(d.clone());
        assert_eq!(kit.python(Os::Mac, "aarch64"), None, "a folder with no program in it is not a Python");
        std::fs::write(d.join("python/mac-arm64/bin/python3"), "").unwrap();
        // a Mac's kit carries both kinds, so either chip is served; other systems get nothing from it
        assert_eq!(kit.python(Os::Mac, "aarch64").as_deref(), Some("3"));
        assert_eq!(kit.python(Os::Mac, "x86_64").as_deref(), Some("3"));
        assert_eq!(kit.python(Os::Linux, "x86_64"), None);
        assert_eq!(kit.python(Os::Mac, "riscv64"), None);
        std::fs::write(d.join("python/VERSION"), "3.13.18 20261110\n").unwrap();
        assert_eq!(kit.python(Os::Mac, "aarch64").as_deref(), Some("3.13.18"));
        // elsewhere it is an archive, for this kind of computer only
        std::fs::write(d.join("python/python-linux-x86_64.tar.gz"), "").unwrap();
        assert_eq!(kit.python(Os::Linux, "x86_64").as_deref(), Some("3.13.18"));
        assert_eq!(kit.python(Os::Linux, "aarch64"), None);
        assert_eq!(python_kinds(Os::Windows, "x86_64"), vec!["windows-x86_64".to_string()]);
        let _ = std::fs::remove_dir_all(&d);

        let mut f = all_good();
        f.python = Some(Python::Own { version: "3.13.18".into() });
        let c = checks(Os::Mac, &f).into_iter().find(|c| c.key == Key::Python).unwrap();
        assert_eq!((c.mark, c.title.as_str()), (Mark::Ok, "Switchboard includes Python 3.13.18"));
        assert_eq!(step_title("This computer"), "Connecting this computer to the server");
    }

    fn all_good() -> Facts {
        Facts {
            power: Some(Power::Desktop),
            python: Some(Python::Found { path: "/usr/bin/python3".into(), version: "3.9.6".into() }),
            busy: Some(vec![]),
            who: vec![],
            other_ports: false,
            searching: false,
            others: vec![],
            here: None,
            kit: true,
            installed: false,
        }
    }

    #[test]
    fn the_check_list() {
        let c = checks(Os::Mac, &all_good());
        let keys: Vec<Key> = c.iter().map(|c| c.key).collect();
        assert_eq!(keys, vec![Key::Laptop, Key::Python, Key::Ports, Key::Others]);
        assert!(c.iter().all(|c| c.mark == Mark::Ok));
        assert_eq!(c[0].title, "This Mac appears to be a desktop computer");
        assert_eq!(verdict(&c, false), Verdict::Go);

        let c = checks(Os::Mac, &Facts::default());
        assert_eq!(c[0].key, Key::Kit, "no kit: said first");
        assert_eq!(verdict(&c, true), Verdict::Blocked);
        let c = checks(Os::Mac, &Facts { kit: true, searching: true, ..Default::default() });
        assert!(c.iter().all(|c| c.mark == Mark::Wait));
        assert_eq!(verdict(&c, false), Verdict::Checking);
    }

    #[test]
    fn a_laptop_needs_its_own_yes() {
        let f = Facts { power: Some(Power::Laptop("It has a built-in battery.".into())), ..all_good() };
        let c = checks(Os::Mac, &f);
        assert_eq!(c[0].mark, Mark::Warn);
        assert_eq!(c[0].title, "This Mac looks like a laptop");
        assert!(c[0].detail.contains("Closing the lid may put it to sleep"));
        assert_eq!(verdict(&c, false), Verdict::NeedsYes);
        assert_eq!(verdict(&c, true), Verdict::Go);
    }

    #[test]
    fn what_blocks_and_what_warns() {
        let c = checks(Os::Linux, &Facts { busy: Some(vec![8131]), ..all_good() });
        let p = c.iter().find(|c| c.key == Key::Ports).unwrap();
        assert_eq!((p.mark, p.title.as_str()), (Mark::Bad, "Port 8131 is in use"));
        let c = checks(Os::Linux, &Facts { busy: Some(vec![8130, 8132]), ..all_good() });
        assert_eq!(c.iter().find(|c| c.key == Key::Ports).unwrap().title, "Ports 8130 and 8132 are in use");
        assert_eq!(verdict(&c, true), Verdict::Blocked);
        // The program is named when that's known, and other ports are one yes away.
        let ports_of = |f: Facts| checks(Os::Linux, &f).into_iter().find(|c| c.key == Key::Ports).unwrap();
        let named = Facts { busy: Some(vec![8131]), who: vec!["nginx already uses port 8131.".into()], ..all_good() };
        let p = ports_of(named.clone());
        assert!(p.detail.starts_with("nginx already uses port 8131. Switchboard normally uses"), "{}", p.detail);
        assert!(p.detail.ends_with("or let Switchboard choose an available port."), "{}", p.detail);
        let p = ports_of(Facts { other_ports: true, ..named });
        assert_eq!((p.mark, p.title.as_str()), (Mark::Ok, "Switchboard will choose an available port instead of 8131"));
        assert_eq!(ports_words(&[8130, 8131, 8132], &[8131]), "8130, 8132 and a free port in place of 8131");
        assert_eq!(ports_words(&[9010, 9011, 9012], &[9010, 9012]), "9011 and free ports in place of 9010 and 9012");
        assert_eq!(ports_words(&[8130, 8131], &[8130, 8131]), "free ports in place of 8130 and 8131");
        assert_eq!(ports_words(&[8130, 8131, 8132], &[]), "8130, 8131 and 8132");
        // A setup that failed at its last step left its own services on the ports: trying again is not blocked.
        let c = checks(Os::Mac, &Facts { busy: Some(vec![8131, 8132]), installed: true, ..all_good() });
        let p = c.iter().find(|c| c.key == Key::Ports).unwrap();
        assert_eq!(p.mark, Mark::Ok);
        assert_eq!(p.title, "Switchboard is already using 8131 and 8132");
        assert_eq!(verdict(&c, true), Verdict::Go);
        assert_eq!(ports(Os::Windows), &crate::ports::USUAL);
        assert_eq!(ports(Os::Mac), &crate::ports::USUAL);
        let c = checks(Os::Windows, &all_good());
        assert_eq!(c.iter().find(|c| c.key == Key::Ports).unwrap().title, "Ports 8130, 8131 and 8132 are available");
        let c = checks(Os::Windows, &Facts { busy: Some(vec![8131]), ..all_good() });
        assert!(c.iter().find(|c| c.key == Key::Ports).unwrap().detail.contains("uses 8130, 8131 and 8132."));
        assert!(app_dir(Os::Mac, Path::new("/Users/you")).ends_with(".local/share/switchboard/app"));
        assert!(app_dir(Os::Windows, Path::new("AppData")).ends_with("Switchboard/app"));

        let c = checks(Os::Mac, &Facts { python: Some(Python::Missing("not here".into())), ..all_good() });
        assert_eq!(verdict(&c, true), Verdict::Blocked);

        let other = Found { name: "studio1".into(), url: "http://studio1.local:8130".into(), here: false };
        let c = checks(Os::Mac, &Facts { others: vec![other.clone()], ..all_good() });
        let o = c.iter().find(|c| c.key == Key::Others).unwrap();
        assert_eq!((o.mark, o.title.as_str()), (Mark::Warn, "Switchboard is already running on studio1"));
        assert_eq!(verdict(&c, false), Verdict::Go, "another server is a note, not a stop");

        let c = checks(Os::Mac, &Facts { here: Some(Found { here: true, ..other }), ..all_good() });
        assert_eq!(c.iter().find(|c| c.key == Key::Others).unwrap().mark, Mark::Bad);

        let c = checks(Os::Mac, &Facts { searching: true, ..all_good() });
        assert_eq!(verdict(&c, false), Verdict::Checking);
        for c in checks(Os::Mac, &Facts { power: Some(Power::Laptop("x".into())), ..all_good() }) {
            assert!(!c.title.contains('\u{2014}') && !c.detail.contains('\u{2014}'), "no em dashes");
        }
    }

    #[test]
    fn the_installer_command() {
        assert_eq!(
            install_args("/k/scripts/install/install-server.sh", Some("/k/native/dist/switchboard-hub-mac")),
            vec![
                "/k/scripts/install/install-server.sh",
                "--yes",
                "--no-setup",
                "--hub-binary",
                "/k/native/dist/switchboard-hub-mac"
            ]
        );
        assert_eq!(install_args("i.sh", None), vec!["i.sh", "--yes", "--no-setup", "--no-hub"]);
        assert!(!install_args("i.sh", None).iter().any(|a| a.contains("sudo")));
        let p = install_path(Os::Mac, Some(Path::new("/opt/homebrew/bin/python3")), "/usr/bin:/bin");
        assert_eq!(p, "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin");
        let places = kit_places(Path::new("/Applications/Switchboard.app/Contents/MacOS/Switchboard"));
        assert_eq!(places[0], Path::new("/Applications/Switchboard.app/Contents/MacOS/../Resources/server-kit"));
    }

    #[test]
    fn a_kit_needs_its_files_and_finds_its_hub() {
        let d = crate::testdir::path("sb-kit");
        assert_eq!(Kit::at(&d), None);
        std::fs::create_dir_all(d.join("server")).unwrap();
        std::fs::write(d.join("server/server.py"), "").unwrap();
        assert_eq!(Kit::at(&d), None, "half a kit is no kit");
        for f in ["agent/sb.py", "scripts/install/setup.py", "scripts/install/install-server.sh"] {
            std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            std::fs::write(d.join(f), "").unwrap();
        }
        let k = Kit::at(&d).unwrap();
        assert_eq!(k.hub(Os::Mac), None);
        assert_eq!(k.command(Os::Mac, false).1.last().map(String::as_str), Some("--no-hub"));
        std::fs::create_dir_all(d.join("native/dist")).unwrap();
        std::fs::write(d.join("native/dist/switchboard-hub-mac"), "").unwrap();
        assert_eq!(k.command(Os::Mac, true).1.last().map(String::as_str), Some("--other-ports"));
        assert!(k.hub(Os::Windows).is_none());
        let hub = d.join("native/dist/switchboard-hub.exe");
        std::fs::write(&hub, "").unwrap();
        assert_eq!(k.hub(Os::Windows), Some(hub));
        assert_eq!(k.command(Os::Windows, true).1.last().map(String::as_str), Some("-OtherPorts"));
        let (prog, args) = k.command(Os::Mac, false);
        assert_eq!(prog, Path::new("/bin/bash"));
        assert!(Path::new(&args[0]).ends_with("scripts/install/install-server.sh"));
        assert_eq!(args[3], "--hub-binary");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn progress_from_the_installer_lines() {
        // install-server.ps1's own step names fill the planned rows, with none added.
        let mut i = Install::new(&plan(Os::Windows, true));
        assert_eq!(i.steps.len(), 4);
        for l in ["== Checking this PC", "== Putting the server in place", "== Downloads for adding machines"] {
            i.line(l);
        }
        i.line("== Running it");
        assert_eq!(i.steps.len(), 4, "{:?}", i.steps);
        assert_eq!(i.steps[0].title, "Checking this computer");
        assert_eq!(i.steps[2].title, "Getting downloads ready for your other computers");
        assert_eq!((i.steps[2].state, i.steps[3].state), (StepState::Done, StepState::Now));

        let mut i = Install::new(&plan(Os::Mac, true));
        assert_eq!(i.steps.len(), 5);
        assert!(i.steps.iter().all(|s| s.state == StepState::Todo));
        for l in ["", "== Checking this machine", "Python 3.12.4 at /opt/homebrew/bin/python3", "Time zone UTC"] {
            i.line(l);
        }
        assert_eq!(i.steps[0].state, StepState::Now);
        assert_eq!(i.steps[0].title, "Checking this computer");
        i.line("\u{1b}[1m== Putting the server in place\u{1b}[0m");
        assert_eq!(i.steps[0].state, StepState::Done);
        assert_eq!(i.steps[1].state, StepState::Now);
        // It skipped the hub and went on: the hub counts as done.
        i.line("== Downloads for Add a machine");
        assert_eq!(i.steps[2].state, StepState::Done);
        i.line("== Running it (launchd)");
        assert_eq!(i.steps[4].state, StepState::Now);
        assert_eq!(i.steps[4].title, "Starting the server");
        i.line("install-server.sh: the server did not start. See: switchboard logs");
        i.finish(false);
        assert_eq!(i.steps[4].state, StepState::Failed);
        assert_eq!(i.tail().last().unwrap(), "install-server.sh: the server did not start. See: switchboard logs");
        assert!(!i.tail().iter().any(|l| l.is_empty()));

        let mut i = Install::new(&plan(Os::Linux, false));
        assert_eq!(i.steps.len(), 4);
        i.line("== Something new");
        assert_eq!(i.steps[0].title, "Something new", "a step it did not plan for still shows");
        i.finish(true);
        assert!(i.steps.iter().all(|s| s.state == StepState::Done));
        let mut i = Install::new(&plan(Os::Mac, false));
        i.finish(false);
        assert_eq!(i.steps[0].state, StepState::Failed, "a failure before any step marks the first");
    }

    /// Two of the server's settings as GET /api/setup/options has them.
    fn offered(on: &[&str]) -> ApiSetupOptions {
        let raw = r#"{"ok": true, "new": [], "options": [
            {"key": "ai_chat_names", "kind": "ai", "label": "Name new chats", "does": "Names a new chat.",
             "sends": "That message goes to Claude.", "usage": "Uses your Claude plan.", "off": "When off, no.",
             "explain": "x", "on": false, "where": "Settings, AI and your Claude setup"},
            {"key": "notifications", "kind": "notify", "label": "Phone notifications", "does": "Tells your phone.",
             "sends": "Through Apple.", "usage": "", "on": false, "where": "Settings, Notifications"}]}"#;
        let mut d: ApiSetupOptions = serde_json::from_str(raw).unwrap();
        d.options.iter_mut().for_each(|o| o.on = on.contains(&o.key.as_str()));
        d
    }

    #[test]
    fn choices_start_off_and_send_only_what_changed() {
        let mut c = Choices::new(offered(&[]), false);
        assert_eq!(c.rows.len(), 3);
        assert!(!c.any() && c.summary().starts_with("All optional settings are off."));
        assert_eq!(c.body(), serde_json::json!({}), "Enter on a new server changes nothing");
        c.toggle("ai_chat_names");
        c.toggle(HERE);
        assert_eq!(c.body(), serde_json::json!({"ai_chat_names": true}), "this computer's own row is not the server's");
        assert!(c.here());
        assert!(c.unsaved());
        let mut kept = c.clone();
        kept.keep();
        assert!(!kept.unsaved() && kept.body() == serde_json::json!({}));
        assert_eq!(kept.rows, c.rows);
        assert_eq!(
            c.summary(),
            "Name new chats is on. Change it in Settings, AI and your Claude setup.\n\
             Notifications on this computer is on. Change it in Settings > Notifications."
        );
        c.toggle("ai_chat_names");
        assert_eq!(c.body(), serde_json::json!({}));
    }

    #[test]
    fn setting_up_again_shows_what_is_on_and_can_turn_it_off() {
        // going back from the last page reads the server again, so what was saved is what shows
        let mut c = Choices::new(offered(&["notifications"]), false);
        assert!(c.any());
        assert_eq!(c.body(), serde_json::json!({}));
        c.all_off();
        assert_eq!(c.body(), serde_json::json!({"notifications": false}));
    }

    #[test]
    fn undo_does_not_clear_an_unrelated_pick() {
        let mut c = Choices::new(offered(&["notifications"]), false);
        c.toggle("ai_chat_names");
        c.restored("notifications", false);
        assert_eq!(c.body(), serde_json::json!({"ai_chat_names": true}));
        c.toggle("notifications");
        assert!(c.changed("notifications"));
    }

    #[test]
    fn saving_in_setup_answers_the_question_about_them() {
        let mut got = offered(&["ai_chat_names", "notifications"]);
        got.ask = Some(Default::default());
        let mut c = Choices::new(got, false);
        assert_eq!(c.body(), serde_json::json!({"answered": true}), "kept as they are");
        assert!(!c.unsaved(), "closing setup now loses nothing: the question stays");
        c.toggle("notifications");
        assert_eq!(c.body(), serde_json::json!({"notifications": false, "answered": true}));
    }

    #[test]
    fn the_tail_keeps_the_last_lines() {
        let mut i = Install::new(&plan(Os::Mac, false));
        for n in 0..40 {
            i.line(&format!("line {n}"));
        }
        assert_eq!(i.tail().len(), TAIL);
        assert_eq!(i.tail()[0], "line 26");
    }

    #[test]
    fn starting_at_login_is_said_as_it_is() {
        assert_eq!(startup_flag(Os::Windows, false), "-NoLogon");
        assert_eq!(startup_flag(Os::Windows, true), "-Logon");
        assert_eq!(startup_flag(Os::Mac, false), "--no-service");
        assert_eq!(startup_flag(Os::Linux, true), "--service");
        assert!(login_tip(Os::Mac, false).contains("without automatic startup"));
        assert!(login_tip(Os::Linux, false).ends_with("--no-service."));
        assert!(login_tip(Os::Windows, false).ends_with("-NoTasks."));
        for (line, by_hand) in [("== Running it (plain)", true), ("== Running it (systemd)", false)] {
            let mut i = Install::new(&plan(Os::Linux, false));
            i.line(line);
            assert_eq!(i.by_hand, by_hand);
        }
        for os in [Os::Mac, Os::Linux] {
            assert!(login_tip(os, true).ends_with("~/.local/bin/switchboard start"));
        }
        assert!(login_tip(Os::Windows, true).ends_with(r#""$env:LOCALAPPDATA\Switchboard\switchboard.ps1" start"#));
    }

    #[test]
    fn the_last_words() {
        let (t, b) = awake_tip(Os::Mac, false);
        assert!(t.contains("System Settings > Energy"));
        assert_eq!(b.unwrap().0, "Open Energy settings");
        assert!(awake_tip(Os::Mac, true).0.contains("Battery"));
        assert!(awake_tip(Os::Linux, false).1.is_none());
        assert!(find_tip(Os::Mac).contains("Allow"));
        assert!(!find_tip(Os::Linux).contains("Allow"));
        // The phone may be an iPhone or an Android phone: the tip names neither.
        for os in [Os::Mac, Os::Windows, Os::Linux] {
            assert!(find_tip(os).contains("Open Devices, then Add a device"));
            assert!(find_tip(os).contains("QR code or paste the invitation link"));
            assert!(!find_tip(os).contains("iPhone"));
        }
        assert_eq!(and_list(&["a".into(), "b".into(), "c".into()]), "a, b and c");
    }
}
