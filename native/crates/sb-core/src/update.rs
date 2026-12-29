//! Updates (docs/architecture.md, Updates). The download page has latest.json, the list of builds, and
//! latest.json.sig, an Ed25519 signature of its exact bytes. The app gets both from the server (GET /api/app) or,
//! when the build names one, straight from a feed URL. It checks the signature with the public key compiled in
//! (SB_UPDATE_PUBKEY, see build.rs), offers a build only when it is newer in version and build, downloads it on a
//! click (resuming a .partial file), and checks its size and SHA-256 from the signed list. A build made without a
//! key never offers updates. Nothing here installs or restarts anything; sb-desktop's update.rs does, when the user
//! says so, and the rollback rules for that are the pure functions at the bottom.

use std::cmp::Ordering as Cmp;
use std::collections::HashMap;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::net::CoreError;

/// What GET /api/app answers. `latest` is the parsed list, kept for older apps; this one reads only `feed`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiApp {
    #[serde(default)]
    pub latest: Option<Latest>,
    /// The download page ("http://host:port/app").
    #[serde(default)]
    pub base: Option<String>,
    /// latest.json as the page has it, byte for byte, and its signature.
    #[serde(default)]
    pub feed: Option<Feed>,
    /// The release's page, for What's new (the server sends the GitHub release it read).
    #[serde(default)]
    pub page: Option<String>,
    /// Why the server couldn't look (GitHub or the download page didn't answer).
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Feed {
    /// The text of latest.json, exactly as signed.
    pub manifest: String,
    /// latest.json.sig: the base64 Ed25519 signature of `manifest`.
    #[serde(default)]
    pub sig: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Latest {
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub built: Option<f64>,
    #[serde(default)]
    pub files: HashMap<String, LatestFile>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LatestFile {
    /// Empty when an entry leaves it out: that entry is never offered, and the rest of the list still reads.
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub sha256: String,
    /// The build id (UTC yyyymmddHHMMSS) the build scripts stamp into the app as SB_BUILD.
    #[serde(default)]
    pub build: String,
    /// Bytes.
    #[serde(default)]
    pub size: u64,
}

/// A newer build, ready to download.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    /// The version running now, for "from 0.8.4 to 0.9.0".
    pub from: String,
    pub version: String,
    pub build: String,
    pub built: Option<f64>,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub file: String,
    /// The download page, for "see what's new" and for platforms that install by hand.
    pub page: String,
}

/// "mac", "windows" or "linux": the key in latest.json's files.
pub fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "mac"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

/// This build's id, when the build scripts stamped one (a development build has none and is never offered updates).
pub fn this_build() -> Option<&'static str> {
    option_env!("SB_BUILD").filter(|b| !b.is_empty())
}

/// The public key the feed must be signed with (base64, 32 bytes; build.rs checked it).
const PUBKEY: Option<&str> = option_env!("SB_UPDATE_PUBKEY");
/// A feed URL from the build environment. Without one the app asks its server where the download page is.
const FEED: Option<&str> = option_env!("SB_UPDATE_FEED");

/// The compiled-in key, if this build has one.
pub fn key() -> Option<VerifyingKey> {
    PUBKEY.filter(|k| !k.is_empty()).and_then(parse_key)
}

/// The feed URL from the build environment, if any.
pub fn feed_url() -> Option<&'static str> {
    FEED.filter(|f| !f.is_empty())
}

/// A base64 public key, as update-key.sh prints it.
pub fn parse_key(b64: &str) -> Option<VerifyingKey> {
    let raw = base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()?;
    VerifyingKey::from_bytes(&raw.try_into().ok()?).ok()
}

/// Why this build never offers updates, in words for Settings, or None when it does.
pub fn off_reason() -> Option<&'static str> {
    #[cfg(target_os = "linux")]
    if std::env::current_exe().is_ok_and(|p| p.starts_with("/usr/lib/switchboard")) {
        return Some("Use your package manager to update Switchboard.");
    } else if cfg!(target_arch = "aarch64") {
        return Some("Install the latest ARM64 package to update Switchboard.");
    }
    if key().is_none() {
        Some("This build can't verify updates. Install a signed release to enable them.")
    } else if this_build().is_none() {
        Some("This development build has no build number. Install a release to enable updates.")
    } else {
        None
    }
}

/// Checks `sig` (base64) against `manifest` and reads the list. Anything that does not check out is an error, so a
/// tampered or unsigned list is never offered.
pub fn verify(key: &VerifyingKey, manifest: &str, sig: Option<&str>) -> Result<Latest, String> {
    let sig = sig
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("Couldn't verify the update list (missing signature). Nothing was installed. Check again later.")?;
    let raw = base64::engine::general_purpose::STANDARD.decode(sig).map_err(
        |_| "Couldn't verify the update list (unreadable signature). Nothing was installed. Check again later.",
    )?;
    let sig = Signature::from_slice(&raw).map_err(
        |_| "Couldn't verify the update list (unreadable signature). Nothing was installed. Check again later.",
    )?;
    key.verify_strict(manifest.as_bytes(), &sig).map_err(
        |_| "Couldn't verify the update list (signature mismatch). Nothing was installed. Check again later.",
    )?;
    serde_json::from_str(manifest).map_err(|e| format!("The update list is unreadable: {e}"))
}

/// A semantic version: 1.2.3, 1.2.3-rc.1 (build metadata after "+" is ignored, as semver says).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ver {
    pub nums: [u64; 3],
    pub pre: Vec<String>,
}

impl Ver {
    pub fn parse(s: &str) -> Option<Ver> {
        let s = s.trim().trim_start_matches('v');
        let s = s.split('+').next()?;
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, p.split('.').map(str::to_string).collect::<Vec<_>>()),
            None => (s, Vec::new()),
        };
        let mut it = core.split('.');
        let mut nums = [0u64; 3];
        for n in &mut nums {
            *n = it.next()?.parse().ok()?;
        }
        if it.next().is_some() || pre.iter().any(|p| p.is_empty()) {
            return None;
        }
        Some(Ver { nums, pre })
    }
}

impl PartialOrd for Ver {
    fn partial_cmp(&self, o: &Ver) -> Option<Cmp> {
        Some(self.cmp(o))
    }
}

impl Ord for Ver {
    fn cmp(&self, o: &Ver) -> Cmp {
        self.nums.cmp(&o.nums).then_with(|| match (self.pre.is_empty(), o.pre.is_empty()) {
            (true, true) => Cmp::Equal,
            (true, false) => Cmp::Greater, // 1.0.0 is after 1.0.0-rc.1
            (false, true) => Cmp::Less,
            (false, false) => {
                for (a, b) in self.pre.iter().zip(&o.pre) {
                    let c = match (a.parse::<u64>(), b.parse::<u64>()) {
                        (Ok(x), Ok(y)) => x.cmp(&y),
                        (Ok(_), Err(_)) => Cmp::Less,
                        (Err(_), Ok(_)) => Cmp::Greater,
                        (Err(_), Err(_)) => a.cmp(b),
                    };
                    if c != Cmp::Equal {
                        return c;
                    }
                }
                self.pre.len().cmp(&o.pre.len())
            }
        })
    }
}

/// A build id: 14 digits, UTC yyyymmddHHMMSS, so a plain comparison orders them.
fn build_id(b: &str) -> bool {
    b.len() == 14 && b.bytes().all(|c| c.is_ascii_digit())
}

/// Whether `(ver, build)` is newer than what runs now. The version may not go back, and the build must move
/// forward, so neither an older version with a newer build nor the same build again is ever installed.
pub fn is_newer(mine_ver: &str, mine_build: &str, ver: &str, build: &str) -> bool {
    let (Some(a), Some(b)) = (Ver::parse(mine_ver), Ver::parse(ver)) else { return false };
    build_id(mine_build) && build_id(build) && b >= a && build > mine_build
}

/// The offer for `plat` in a signed list, when it is newer than this build and not the one that was rolled back.
pub fn offer_from(
    latest: &Latest,
    base: &str,
    plat: &str,
    mine_ver: &str,
    mine_build: &str,
    bad_build: Option<&str>,
) -> Option<Offer> {
    let f = latest.files.get(plat)?;
    let base = base.trim_end_matches('/');
    let plain = |n: &str| {
        !n.is_empty() && !n.contains(['/', '\\']) && !n.starts_with('.') && n.bytes().all(|c| c.is_ascii_graphic())
    };
    if !is_newer(mine_ver, mine_build, &latest.version, &f.build)
        || bad_build == Some(f.build.as_str())
        || f.sha256.len() != 64
        || !f.sha256.bytes().all(|c| c.is_ascii_hexdigit())
        || f.size == 0
        || !plain(&f.file)
        || base.is_empty()
    {
        return None;
    }
    Some(Offer {
        from: mine_ver.to_string(),
        version: latest.version.clone(),
        build: f.build.clone(),
        built: latest.built,
        url: format!("{base}/{}", f.file),
        sha256: f.sha256.to_ascii_lowercase(),
        size: f.size,
        file: f.file.clone(),
        page: format!("{base}/"),
    })
}

/// The offer in a GET /api/app answer: the signature first, then the version rules.
pub fn offer(
    app: &ApiApp,
    key: &VerifyingKey,
    plat: &str,
    mine_build: &str,
    bad_build: Option<&str>,
) -> Result<Option<Offer>, CoreError> {
    let Some(feed) = app.feed.as_ref() else {
        return match &app.error {
            Some(e) => Err(CoreError::Bad(e.clone())),
            None => Ok(None),
        };
    };
    // A list with nowhere to download from is not "up to date": say the look failed.
    let Some(base) = app.base.as_deref().map(str::trim).filter(|b| !b.is_empty()) else {
        return Err(CoreError::Bad("No download address was reported. Check the server and try again.".into()));
    };
    let latest = verify(key, &feed.manifest, feed.sig.as_deref()).map_err(CoreError::Bad)?;
    let page = app.page.as_ref().filter(|p| p.starts_with("https://") && !p.contains(char::is_whitespace));
    Ok(offer_from(&latest, base, plat, crate::version(), mine_build, bad_build).map(|o| match page {
        Some(p) => Offer { page: p.clone(), ..o },
        None => o,
    }))
}

/// A newer server kit in the signed list: what Settings > Server offers to install on the server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerOffer {
    pub version: String,
    pub sha256: String,
    pub size: u64,
    /// The release's page, for What's new.
    pub page: Option<String>,
}

/// The server kit in a GET /api/app answer, checked against the signature, when it is newer than `server_ver` (or
/// the server can't say its version). None when the list has no kit (releases before 0.8.11).
pub fn server_offer(app: &ApiApp, key: &VerifyingKey, server_ver: &str) -> Result<Option<ServerOffer>, CoreError> {
    let Some(feed) = app.feed.as_ref() else {
        return match &app.error {
            Some(e) => Err(CoreError::Bad(e.clone())),
            None => Ok(None),
        };
    };
    let latest = verify(key, &feed.manifest, feed.sig.as_deref()).map_err(CoreError::Bad)?;
    Ok(server_offer_from(&latest, server_ver, app.page.as_deref()))
}

pub fn server_offer_from(latest: &Latest, server_ver: &str, page: Option<&str>) -> Option<ServerOffer> {
    let f = latest.files.get("server")?;
    let new = Ver::parse(&latest.version)?;
    if Ver::parse(server_ver).is_some_and(|v| v >= new)
        || f.sha256.len() != 64
        || !f.sha256.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return None;
    }
    Some(ServerOffer {
        version: latest.version.clone(),
        sha256: f.sha256.to_ascii_lowercase(),
        size: f.size,
        page: page.filter(|p| p.starts_with("https://") && !p.contains(char::is_whitespace)).map(str::to_string),
    })
}

fn agent(user_agent: &str, secs: u64) -> ureq::Agent {
    let cfg = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(secs)))
        .timeout_connect(Some(std::time::Duration::from_secs(8)))
        .http_status_as_error(false)
        .user_agent(user_agent)
        .build();
    ureq::Agent::new_with_config(cfg)
}

/// Reads latest.json and latest.json.sig straight from a feed URL (a build with SB_UPDATE_FEED), in the shape the
/// server's /api/app has.
pub fn fetch_feed(base: &str, user_agent: &str) -> Result<ApiApp, CoreError> {
    let base = base.trim_end_matches('/');
    let a = agent(user_agent, 20);
    let get = |name: &str| -> Result<Option<String>, CoreError> {
        let mut r = a.get(&format!("{base}/{name}")).call().map_err(|_| CoreError::Unreachable)?;
        match r.status().as_u16() {
            200 => {
                r.body_mut().with_config().limit(200_000).read_to_string().map(Some).map_err(|_| CoreError::Unreachable)
            }
            404 => Ok(None),
            s => Err(CoreError::Bad(format!("Update check failed ({s}). Try again later."))),
        }
    };
    let Some(manifest) = get("latest.json")? else { return Ok(ApiApp::default()) };
    let sig = get("latest.json.sig")?;
    Ok(ApiApp { base: Some(base.to_string()), feed: Some(Feed { manifest, sig }), ..Default::default() })
}

/// Whether the file at `path` is the offer's: its size, then its SHA-256.
pub fn matches(o: &Offer, path: &Path) -> std::io::Result<bool> {
    let mut f = std::fs::File::open(path)?;
    if f.metadata()?.len() != o.size {
        return Ok(false);
    }
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h)?;
    Ok(hex(&h.finalize()) == o.sha256)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// The file a download of `o` collects into. Its name carries the build's SHA-256, so a stopped download of one build
/// is never resumed with another build's bytes.
fn partial(o: &Offer, dir: &Path) -> PathBuf {
    dir.join(format!("{}.{}.partial", o.file, o.sha256.get(..16).unwrap_or(&o.sha256)))
}

/// Downloads the offer into `dir`, counting bytes into `got` (and the size into `total`). A download that stops
/// part way stays in `<file>.<hash>.partial` and the next try asks only for the rest (HTTP Range); a page that ignores
/// Range sends it all again. The finished file must have the signed size and SHA-256, or it is deleted.
pub fn download(
    o: &Offer,
    dir: &Path,
    got: &AtomicU64,
    total: &AtomicU64,
    user_agent: &str,
) -> Result<PathBuf, CoreError> {
    let save =
        |e: std::io::Error| CoreError::Bad(format!("Couldn't save the update. {e} Check disk space and permissions."));
    let unreachable = || CoreError::Bad("Couldn't reach the download page. Try again later.".into());
    let mismatch =
        || CoreError::Bad("The download failed verification. Nothing was installed. Download it again.".into());
    total.store(o.size, Ordering::Relaxed);
    std::fs::create_dir_all(dir).map_err(save)?;
    let path = dir.join(&o.file);
    let part = partial(o, dir);
    for file in [&path, &part] {
        match file.symlink_metadata() {
            Ok(meta) if meta.is_file() => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(CoreError::Bad("Check the update files in the download folder.".into())),
        }
    }
    if path.is_file() {
        if matches(o, &path).map_err(save)? {
            got.store(o.size, Ordering::Relaxed);
            return Ok(path);
        }
        let _ = std::fs::remove_file(&path);
    }
    // What other builds left part way is of no use now.
    if let Ok(entries) = std::fs::read_dir(dir) {
        let (start, own) = (format!("{}.", o.file), part.file_name());
        for e in entries.flatten() {
            let name = e.file_name();
            let n = name.to_string_lossy();
            let Some(rest) = n.strip_prefix(start.as_str()) else { continue };
            let hash = rest.strip_suffix(".partial").unwrap_or_default();
            let ours = rest == "partial" || (hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()));
            if ours && Some(name.as_os_str()) != own && e.file_type().is_ok_and(|kind| kind.is_file()) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let mut have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if have > o.size {
        let _ = std::fs::remove_file(&part);
        have = 0;
    }
    // An hour for the whole file: a slow link gets there, and what came before a cut is kept for the next try.
    let a = agent(user_agent, 3600);
    // Two tries at most: the second starts over when the page refused the range.
    for _ in 0..2 {
        if have == o.size {
            break;
        }
        let mut req = a.get(&o.url);
        if have > 0 {
            req = req.header("Range", &format!("bytes={have}-"));
        }
        let mut r = req.call().map_err(|_| unreachable())?;
        let resumed = match r.status().as_u16() {
            206 => {
                let from = r.headers().get("content-range").and_then(|v| v.to_str().ok()).and_then(range_start);
                if from != Some(have) {
                    return Err(CoreError::Bad("The download was incomplete. Try downloading it again.".into()));
                }
                true
            }
            200 => false,
            416 if have > 0 => {
                let _ = std::fs::remove_file(&part);
                have = 0;
                continue;
            }
            s => return Err(CoreError::Bad(format!("Download failed ({s}). Try again later."))),
        };
        let mut out = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(&part).map_err(save)?;
        if !resumed {
            out.set_len(0).map_err(save)?;
            have = 0;
        }
        out.seek(std::io::SeekFrom::Start(have)).map_err(save)?;
        got.store(have, Ordering::Relaxed);
        // One byte past the size is enough to know the file is too long.
        let mut body = r.body_mut().with_config().limit(o.size - have + 1).reader();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = match body.read(&mut buf) {
                Ok(n) => n,
                Err(_) => {
                    let _ = out.flush();
                    return Err(unreachable()); // what came is kept for the next try
                }
            };
            if n == 0 {
                break;
            }
            if have + n as u64 > o.size {
                drop(out);
                let _ = std::fs::remove_file(&part);
                return Err(mismatch());
            }
            out.write_all(&buf[..n]).map_err(save)?;
            have += n as u64;
            got.store(have, Ordering::Relaxed);
        }
        out.flush().map_err(save)?;
        break;
    }
    if have != o.size || !matches(o, &part).map_err(save)? {
        // A short file is kept to resume; a full one that does not match is not.
        if have >= o.size {
            let _ = std::fs::remove_file(&part);
            return Err(mismatch());
        }
        return Err(unreachable());
    }
    std::fs::rename(&part, &path).map_err(save)?;
    Ok(path)
}

/// "bytes 100-199/200" -> 100.
fn range_start(v: &str) -> Option<u64> {
    v.trim().strip_prefix("bytes ")?.split('-').next()?.trim().parse().ok()
}

// ---- Checks: once a little after launch, then once a day, one at a time.

/// The first check after launch.
pub const SOON: f64 = 90.;
/// Then once a day.
pub const EVERY: f64 = 24. * 3600.;

/// After a check that failed: again this soon, then twice as long after each one that fails too, up to `EVERY`.
pub const RETRY: f64 = 5. * 60.;

/// Whether to look for a newer build now. `last` is when the last check began (None: not yet since launch), and
/// `failed` how many have failed in a row, the last one included.
pub fn check_due(now: f64, started: f64, last: Option<f64>, failed: u32, busy: bool) -> bool {
    !busy
        && match last {
            None => now - started >= SOON,
            Some(t) if failed > 0 => now - t >= (RETRY * 2f64.powi(failed.min(20) as i32 - 1)).min(EVERY),
            Some(t) => now - t >= EVERY,
        }
}

// ---- Rollback: the old build is kept until the new one has started once and reported healthy.

/// update.json in the settings folder: an install waiting to prove itself, and the build that was rolled back.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdState {
    #[serde(default)]
    pub pending: Option<Pending>,
    /// A Windows program that could still be running when it was retired.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retired: Option<(PathBuf, String)>,
    /// A build that failed its first run; it is not offered again (until the user asks to try it again).
    #[serde(default)]
    pub bad_build: Option<String>,
    /// That build's version, for "Version 0.9.0 didn't start here".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bad_version: Option<String>,
    /// The app has said once that it put the previous version back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bad_told: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    /// What was replaced: the .app bundle on a Mac, the program elsewhere.
    pub target: PathBuf,
    /// The previous build, kept beside it.
    pub old: PathBuf,
    pub from_build: String,
    pub to_build: String,
    #[serde(default)]
    pub from_version: String,
    #[serde(default)]
    pub to_version: String,
    /// Times the new build has started without reporting healthy.
    #[serde(default)]
    pub starts: u32,
    /// The process that is the new build's first start. While it is still running, another start of the app (a
    /// double click, a login item racing a manual open) is not a crash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial_pid: Option<u32>,
}

/// What a starting app does about a pending install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    /// Nothing pending.
    Nothing,
    /// The new build's first start: count it, and report healthy once it has run a while.
    Trial,
    /// The new build's first start is still running: this is a second window of it, not a crash. Change nothing.
    Second,
    /// The new build started before and that start ended without reporting healthy (it crashed or would not
    /// start): put the old one back and open it.
    RollBack,
    /// Forget the record and keep whatever is there (the old build is running, or there is nothing to go back to).
    Forget,
    /// Something else was installed since: the kept old build is stale, so delete it and forget the record.
    DropOld,
}

/// `trial_alive`: the process noted as the new build's first start is still running (and is not this one).
pub fn on_launch(p: Option<&Pending>, running: Option<&str>, old_exists: bool, trial_alive: bool) -> Launch {
    let Some(p) = p else { return Launch::Nothing };
    match running {
        Some(b) if b == p.to_build => match (p.starts, old_exists) {
            (0, _) => Launch::Trial,
            _ if trial_alive => Launch::Second,
            (_, true) => Launch::RollBack,
            (_, false) => Launch::Forget,
        },
        Some(b) if b == p.from_build => Launch::Forget,
        _ if old_exists => Launch::DropOld,
        _ => Launch::Forget,
    }
}

/// When the running build reports healthy: true when it is the pending one, so the old copy can go.
pub fn healthy_drops_old(p: Option<&Pending>, running: Option<&str>) -> bool {
    p.is_some_and(|p| running == Some(p.to_build.as_str()))
}

// Denied access and other inconclusive probes must not trigger rollback.
#[cfg(any(unix, windows, test))]
fn may_be_running(error: Option<i32>, missing: i32) -> bool {
    error != Some(missing)
}

/// Whether process `pid` is running now. A number the system gave to some other program since (after a restart,
/// say) also counts, so this errs towards not rolling back.
pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        const ESRCH: i32 = 3;
        i32::try_from(pid).is_ok_and(|p| {
            // SAFETY: signal 0 sends nothing and the PID is positive.
            p > 0
                && (unsafe { kill(p, 0) } == 0 || may_be_running(std::io::Error::last_os_error().raw_os_error(), ESRCH))
        })
    }
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
            fn WaitForSingleObject(handle: *mut std::ffi::c_void, ms: u32) -> u32;
            fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
        }
        const SYNCHRONIZE: u32 = 0x0010_0000;
        const ERROR_INVALID_PARAMETER: i32 = 87;
        const WAIT_OBJECT_0: u32 = 0;
        // SAFETY: the handle is checked, used for one wait of no time, and closed.
        unsafe {
            let h = OpenProcess(SYNCHRONIZE, 0, pid);
            if h.is_null() {
                return may_be_running(std::io::Error::last_os_error().raw_os_error(), ERROR_INVALID_PARAMETER);
            }
            let running = WaitForSingleObject(h, 0) != WAIT_OBJECT_0;
            CloseHandle(h);
            running
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        false
    }
}

/// Where update.json lives.
pub fn state_path() -> Option<PathBuf> {
    crate::cache::settings_dir().map(|d| d.join("update.json"))
}

/// Reads update.json. One that does not read (cut short, edited by hand) counts as nothing noted, as before, but
/// the file as it was is copied to update.json.bad first and the log says so: the next save writes over it, and
/// with it would go which build was rolled back and is not to be offered again.
pub fn load_state(path: &Path) -> UpdState {
    let Ok(bytes) = std::fs::read(path) else { return UpdState::default() };
    match serde_json::from_slice(&bytes) {
        Ok(s) => s,
        Err(e) => {
            let mut bad = path.as_os_str().to_owned();
            bad.push(".bad");
            // (it is read many times before anything saves over it: kept and said once)
            if std::fs::read(&bad).ok().as_deref() != Some(&bytes[..]) {
                match std::fs::write(&bad, &bytes) {
                    Ok(()) => log::warn!(
                        "{} does not read ({e}): starting from nothing noted; it is kept as {}",
                        path.display(),
                        Path::new(&bad).display()
                    ),
                    Err(w) => {
                        log::warn!("{} does not read ({e}), and no copy of it could be kept: {w}", path.display())
                    }
                }
            }
            UpdState::default()
        }
    }
}

pub fn save_state(path: &Path, s: &UpdState) -> std::io::Result<()> {
    if *s == UpdState::default() {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let bytes = serde_json::to_vec_pretty(s).map_err(std::io::Error::other)?;
    crate::cache::write_atomic(path, &bytes)
}

// ---- The swap. Only the app itself, a copy of the old one beside it and update.json are touched: never the
// settings, the cache or anything the first run set up.

/// What is being replaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A Mac .app bundle (a folder): swapped with the new one in one rename.
    Bundle,
    /// The Windows program, which can be renamed but not overwritten while it runs.
    Exe,
    /// The Linux binary: the new one is renamed over it.
    Bin,
}

pub fn kind() -> Kind {
    if cfg!(target_os = "macos") {
        Kind::Bundle
    } else if cfg!(windows) {
        Kind::Exe
    } else {
        Kind::Bin
    }
}

/// Where the old build is kept until the new one reports healthy: .Switchboard-old.app beside the bundle,
/// Switchboard.old.exe, Switchboard.old.
pub fn old_path(kind: Kind, target: &Path) -> PathBuf {
    match kind {
        Kind::Bundle => {
            let name = target.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            target.with_file_name(format!(".{name}-old.app"))
        }
        Kind::Exe => target.with_extension("old.exe"),
        Kind::Bin => target.with_extension("old"),
    }
}

/// Deletes a file or folder, if it is there.
pub fn remove_any(p: &Path) {
    if p.is_dir() && !p.is_symlink() {
        let _ = std::fs::remove_dir_all(p);
    } else {
        let _ = std::fs::remove_file(p);
    }
}

/// Swaps two paths in one step (macOS renamex_np with RENAME_SWAP). Elsewhere, and on file systems that can't,
/// it answers Unsupported and the caller uses two renames.
fn exchange(a: &Path, b: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        unsafe extern "C" {
            fn renamex_np(from: *const std::ffi::c_char, to: *const std::ffi::c_char, flags: u32) -> i32;
        }
        const RENAME_SWAP: u32 = 0x2;
        let ca = std::ffi::CString::new(a.as_os_str().as_bytes())?;
        let cb = std::ffi::CString::new(b.as_os_str().as_bytes())?;
        // SAFETY: two NUL-terminated paths that live for the call.
        if unsafe { renamex_np(ca.as_ptr(), cb.as_ptr(), RENAME_SWAP) } == 0 {
            return Ok(());
        }
        Err(std::io::Error::last_os_error())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (a, b);
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

// Keep earlier copies where they are, including copies left by older installers.
fn vacant(base: &Path) -> std::io::Result<PathBuf> {
    let mut path = base.to_owned();
    for i in 1u64.. {
        match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(path),
            Err(e) if i > 1 => return Err(e),
            _ => path = base.to_owned(),
        }
        path.as_mut_os_string().push(format!(".sb-{i}"));
    }
    unreachable!()
}

fn original_name(path: &Path) -> PathBuf {
    if let Some((base, number)) = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.rsplit_once(".sb-"))
        && number.parse::<u64>().is_ok_and(|n| n > 0 && n.to_string() == number)
    {
        return path.with_file_name(base);
    }
    path.to_owned()
}

fn put_in(kind: Kind, new: &Path, target: &Path, old: &Path) -> std::io::Result<PathBuf> {
    let backup = vacant(old)?;
    move_in(kind, new, target, &backup)?;
    Ok(backup)
}

fn move_in(kind: Kind, new: &Path, target: &Path, old: &Path) -> std::io::Result<()> {
    match kind {
        Kind::Bundle => {
            if exchange(new, target).is_ok() {
                // `new` now holds the old bundle. If it can't be renamed, keep it there.
                return match std::fs::rename(new, old) {
                    Ok(()) => Ok(()),
                    Err(e) => {
                        let _ = exchange(new, target);
                        Err(e)
                    }
                };
            }
            std::fs::rename(target, old)?;
            std::fs::rename(new, target).inspect_err(|_| {
                let _ = std::fs::rename(old, target);
            })
        }
        Kind::Exe => {
            std::fs::rename(target, old)?;
            std::fs::rename(new, target).inspect_err(|_| {
                let _ = std::fs::rename(old, target);
            })
        }
        Kind::Bin => {
            // A second name for the running binary (or a copy), then one rename over it.
            if std::fs::hard_link(target, old).is_err() {
                std::fs::copy(target, old)?;
            }
            std::fs::rename(new, target).inspect_err(|_| remove_any(old))
        }
    }
}

fn exe_receipt(path: &Path) -> Option<(PathBuf, String)> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash).ok()?;
    Some((path.to_owned(), hex(&hash.finalize())))
}

/// Called under the update lock. True means retry after the other process exits.
pub fn sweep_retired(state: &Path, exe: &Path) -> bool {
    let mut st = load_state(state);
    let Some((path, digest)) = st.retired.take() else { return false };
    let base = original_name(&path);
    if st.pending.is_some() || (base != exe.with_extension("failed.exe") && base != exe.with_extension("old.exe")) {
        return false;
    }
    match exe_receipt(&path) {
        Some((_, actual)) if actual == digest => {
            if std::fs::remove_file(path).is_err() {
                return true;
            }
        }
        None if !matches!(path.try_exists(), Ok(false)) => return true,
        _ => {}
    }
    let _ = save_state(state, &st);
    false
}

/// Installs `new` (unpacked and checked) in place of `target` and records it in update.json at `state`, so the
/// next start can tell whether it worked. If the record can't be written the swap is undone, so there is never an
/// install that could not be rolled back.
pub fn swap_in(kind: Kind, new: &Path, target: &Path, state: &Path, o: &Offer, from_build: &str) -> Result<(), String> {
    let old = old_path(kind, target);
    if kind == Kind::Exe {
        sweep_retired(state, target);
    }
    let old = put_in(kind, new, target, &old)
        .map_err(|e| format!("Couldn't install the new version. {e} Check your permissions and try again."))?;
    let p = Pending {
        target: target.to_path_buf(),
        old,
        from_build: from_build.to_string(),
        to_build: o.build.clone(),
        from_version: o.from.clone(),
        to_version: o.version.clone(),
        starts: 0,
        trial_pid: None,
    };
    let mut st = load_state(state);
    st.retired = if kind == Kind::Exe { exe_receipt(&p.old) } else { None };
    st.pending = Some(p.clone());
    if let Err(e) = save_state(state, &st) {
        if let Err(why) = put_back(kind, &p) {
            return Err(format!("Couldn't save the update record. {e} {why}"));
        }
        return Err(format!("Couldn't save the update record. The update was reversed. {e}"));
    }
    Ok(())
}

/// Puts the old build back where the new one is. The new one is deleted, except a running Windows program, which
/// is left as Switchboard.failed.exe for the next start to sweep.
pub fn put_back(kind: Kind, p: &Pending) -> Result<(), String> {
    restore(kind, p).map(|_| ())
}

fn restore(kind: Kind, p: &Pending) -> Result<Option<PathBuf>, String> {
    let err = |e: std::io::Error| format!("Couldn't restore the previous version. {e} Reinstall Switchboard.");
    if !p.old.exists() {
        return Err("The previous version is missing. Reinstall Switchboard.".into());
    }
    match kind {
        Kind::Bundle => {
            if exchange(&p.old, &p.target).is_ok() {
                remove_any(&p.old);
                return Ok(None);
            }
            let failed = vacant(&p.target.with_extension("failed")).map_err(err)?;
            std::fs::rename(&p.target, &failed).map_err(err)?;
            std::fs::rename(&p.old, &p.target)
                .inspect_err(|_| {
                    let _ = std::fs::rename(&failed, &p.target);
                })
                .map_err(err)?;
            remove_any(&failed);
        }
        Kind::Exe => {
            let failed = vacant(&p.target.with_extension("failed.exe")).map_err(err)?;
            std::fs::rename(&p.target, &failed).map_err(err)?;
            std::fs::rename(&p.old, &p.target)
                .inspect_err(|_| {
                    let _ = std::fs::rename(&failed, &p.target);
                })
                .map_err(err)?;
            return Ok(Some(failed));
        }
        Kind::Bin => std::fs::rename(&p.old, &p.target).map_err(err)?,
    }
    Ok(None)
}

/// What the app does with update.json as it starts, before any window: count the new build's first start, put the
/// old build back after a start that never reported healthy, or tidy up. Answers the app to open instead of this
/// one when it rolled back.
pub fn at_launch(kind: Kind, state: &Path, running: Option<&str>) -> Option<PathBuf> {
    let me = std::process::id();
    at_launch_as(kind, state, running, me, &|pid| pid != me && pid_alive(pid))
}

/// `at_launch` for process `me`, with `alive` saying whether another process is still running.
fn at_launch_as(
    kind: Kind,
    state: &Path,
    running: Option<&str>,
    me: u32,
    alive: &dyn Fn(u32) -> bool,
) -> Option<PathBuf> {
    let mut st = load_state(state);
    let p = st.pending.clone()?;
    let running = running?;
    let old_exists = p.old.try_exists().ok()?;
    match on_launch(Some(&p), Some(running), old_exists, p.trial_pid.is_some_and(alive)) {
        Launch::Nothing => {}
        Launch::Trial => st.pending = Some(Pending { starts: p.starts + 1, trial_pid: Some(me), ..p }),
        Launch::Second => return None,
        Launch::RollBack => {
            let failed = match restore(kind, &p) {
                Ok(path) => path,
                Err(e) => {
                    log::error!("update: {e}");
                    return None;
                }
            };
            st.pending = None;
            st.retired = failed.as_deref().and_then(exe_receipt);
            log::warn!("update: {} did not start cleanly, so {} is back", p.to_version, p.from_version);
            st.bad_build = Some(p.to_build.clone());
            st.bad_version = Some(p.to_version.clone()).filter(|v| !v.is_empty());
            st.bad_told = false;
            let _ = save_state(state, &st);
            return Some(p.target);
        }
        Launch::Forget => st.pending = None,
        Launch::DropOld => {
            discard_backup(&mut st, &p);
            st.pending = None;
        }
    }
    let _ = save_state(state, &st);
    None
}

fn discard_backup(st: &mut UpdState, p: &Pending) {
    let base = original_name(&p.old);
    if base == old_path(Kind::Exe, &p.target) {
        if st.retired.is_some() && exe_receipt(&p.old) == st.retired && std::fs::remove_file(&p.old).is_ok() {
            st.retired = None;
        }
    } else if base == old_path(Kind::Bin, &p.target) || base == old_path(Kind::Bundle, &p.target) {
        remove_any(&p.old);
    }
}

/// The new build has run a while (or quit cleanly): the old copy can go.
pub fn report_healthy(state: &Path, running: Option<&str>) {
    let mut st = load_state(state);
    if !healthy_drops_old(st.pending.as_ref(), running) {
        return;
    }
    if let Some(p) = st.pending.take() {
        discard_backup(&mut st, &p);
    }
    let _ = save_state(state, &st);
}

/// The version that was rolled back and not yet mentioned ("" when an older app noted only its build), marking
/// it mentioned. The app says so once, at its next start.
pub fn take_rollback_news(state: &Path) -> Option<String> {
    let mut st = load_state(state);
    if st.bad_build.is_none() || st.bad_told {
        return None;
    }
    st.bad_told = true;
    let _ = save_state(state, &st);
    Some(st.bad_version.unwrap_or_default())
}

/// "Try it again": the build that was rolled back may be offered once more.
pub fn forget_bad(state: &Path) -> std::io::Result<()> {
    let mut st = load_state(state);
    st.bad_build = None;
    st.bad_version = None;
    st.bad_told = false;
    save_state(state, &st)
}

/// The app that the kept copy `old` stands in for: the inverse of `old_path`.
fn target_of_old(kind: Kind, old: &Path) -> Option<PathBuf> {
    let old = original_name(old);
    let name = old.file_name()?.to_str()?;
    let (stem, ext) = match kind {
        Kind::Bundle => (name.strip_prefix('.')?.strip_suffix("-old.app")?, ".app"),
        Kind::Exe => (name.strip_suffix(".old.exe")?, ".exe"),
        Kind::Bin => (name.strip_suffix(".old")?, ""),
    };
    (!stem.is_empty() && !stem.starts_with('.')).then(|| old.with_file_name(format!("{stem}{ext}")))
}

/// A swap that died between its two renames leaves the app under its kept-copy name and nothing under its own.
/// When `running` (this app: the bundle on a Mac, the program elsewhere) is such a copy, it gets its own name
/// back. Answers the restored path.
pub fn restore_if_stranded(kind: Kind, running: &Path) -> Option<PathBuf> {
    let target = target_of_old(kind, running)?;
    if !matches!(target.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return None;
    }
    match std::fs::rename(running, &target) {
        Ok(()) => {
            log::warn!("update: an interrupted update left no app at {}; put it back", target.display());
            Some(target)
        }
        Err(e) => {
            log::error!("update: couldn't put the app back at {}: {e}", target.display());
            None
        }
    }
}

/// Informational only. App installs still require a verified Offer.
#[derive(Clone, Deserialize)]
pub struct ComputerUpdate {
    pub needs_code: Option<bool>,
    pub id: String,
    pub target: String,
    pub kind: String,
    pub label: String,
    pub want: Option<String>,
    pub error: Option<String>,
    pub notes: Option<String>,
    pub restarts: Vec<String>,
    pub chats: usize,
    pub chats_keep: Option<bool>,
    pub later: bool,
    pub state: String,
}

#[derive(Deserialize)]
pub struct PendingList {
    pub error: Option<String>,
    pub updates: Vec<ComputerUpdate>,
}

impl ComputerUpdate {
    pub fn helper_guide(&self) -> Option<String> {
        (self.kind == "helper").then(|| crate::brand::docs("updates/#update-the-helper-on-a-computer"))
    }

    pub fn description(&self) -> String {
        let what = if self.kind == "server" { "Home server" } else { "Helper" };
        let mut text = format!("{what} on {}", self.label);
        if let Some(version) = &self.want {
            text.push_str(&format!(" to {version}"));
        }
        if self.state == "off" {
            text.push_str(". Offline. Reconnect before updating");
        } else if self.state == "running" {
            text.push_str(". Updating");
        } else if self.state == "failed" {
            text.push_str(". Update failed. Check Server settings before trying again");
        } else if self.kind == "server" {
            text.push_str(". See server settings");
        } else {
            text.push_str(". Open Update instructions and follow the steps on that computer");
            if self.needs_code == Some(true) {
                text.push_str(". Get a new code from the home computer to update the link too");
            }
        }
        if !self.restarts.is_empty() {
            text.push_str(&format!(". Restarts {}", self.restarts.join(", ")));
        } else {
            text.push_str(". Nothing restarts");
        }
        if self.chats > 0 {
            let status = if self.chats_keep == Some(true) { "Running chats stay open" } else { "Running chats" };
            text.push_str(&format!(". {status} ({})", self.chats));
        }
        text
    }
}

#[test]
fn helper_update_points_to_instructions_and_explains_when_a_code_is_needed() {
    let mut item: ComputerUpdate = serde_json::from_str(
        r#"{"id":"helper:work","target":"2+3","kind":"helper","needs_code":true,
        "label":"Work","state":"ready","restarts":["link"],"chats":0,"later":false}"#,
    )
    .unwrap();
    assert!(item.helper_guide().unwrap().ends_with("#update-the-helper-on-a-computer"));
    assert!(item.description().contains("new code"));
    item.needs_code = Some(false);
    assert!(!item.description().contains("new code"));
    assert!(item.description().contains("Open Update instructions"));
    item.kind = "server".into();
    assert!(item.helper_guide().is_none());
}

#[test]
fn helper_notice_keeps_the_target_and_names_the_restart() {
    let mut item: ComputerUpdate = serde_json::from_str(
        r#"{"id":"helper:work","target":"2+3","kind":"helper",
        "label":"Work","want":"2","state":"off","restarts":["link"],"chats":2,"later":false}"#,
    )
    .unwrap();
    let text = item.description();
    assert!(!text.contains("stay open"));
    item.chats_keep = Some(true);
    item.restarts.clear();
    assert!(item.description().contains("Nothing restarts. Running chats stay open"));
    assert!(text.contains("Work") && text.contains("Offline") && text.contains("link") && text.contains("(2)"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use std::io::BufRead;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    fn signer() -> SigningKey {
        SigningKey::from_bytes(&[7u8; 32])
    }

    fn b64(b: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(b)
    }

    fn manifest(build: &str, version: &str) -> String {
        format!(
            r#"{{"version": "{version}", "built": 1.0, "files": {{"mac": {{"file": "Switchboard-mac.zip", "sha256": "{}", "build": "{build}", "size": 10}}}}}}"#,
            "AB".repeat(32)
        )
    }

    #[test]
    fn a_signed_list_is_read_and_anything_else_is_refused() {
        let k = signer();
        let m = manifest("20261013120000", "0.9.0");
        let sig = b64(&k.sign(m.as_bytes()).to_bytes());
        let latest = verify(&k.verifying_key(), &m, Some(&sig)).unwrap();
        assert_eq!(latest.version, "0.9.0");
        assert_eq!(latest.files["mac"].size, 10);

        assert!(verify(&k.verifying_key(), &m, None).is_err(), "unsigned");
        assert!(verify(&k.verifying_key(), &m, Some("not base64!")).is_err(), "garbage");
        let tampered = m.replace("0.9.0", "9.9.9");
        assert!(verify(&k.verifying_key(), &tampered, Some(&sig)).is_err(), "a changed list");
        let other = SigningKey::from_bytes(&[8u8; 32]);
        let theirs = b64(&other.sign(m.as_bytes()).to_bytes());
        assert!(verify(&k.verifying_key(), &m, Some(&theirs)).is_err(), "someone else's key");
        // The key as update-key.sh prints it.
        assert_eq!(parse_key(&b64(k.verifying_key().as_bytes())), Some(k.verifying_key()));
        assert!(parse_key("AAAA").is_none());
    }

    #[test]
    fn the_server_kit_is_offered_only_when_signed_and_newer() {
        let k = signer();
        let m = format!(
            r#"{{"version": "0.8.11", "files": {{"server": {{"file": "switchboard-server-kit.tar.gz", "sha256": "{}", "size": 9}}}}}}"#,
            "CD".repeat(32)
        );
        let sig = b64(&k.sign(m.as_bytes()).to_bytes());
        let app = ApiApp {
            feed: Some(Feed { manifest: m.clone(), sig: Some(sig.clone()) }),
            page: Some("https://github.com/acme/board/releases/tag/v0.8.11".into()),
            ..Default::default()
        };
        let o = server_offer(&app, &k.verifying_key(), "0.8.10").unwrap().unwrap();
        assert_eq!((o.version.as_str(), o.sha256.as_str()), ("0.8.11", "cd".repeat(32).as_str()));
        assert!(o.page.is_some());
        assert!(server_offer(&app, &k.verifying_key(), "0.8.11").unwrap().is_none(), "already there");
        assert!(server_offer(&app, &k.verifying_key(), "").unwrap().is_some(), "a server that can't say");
        let forged =
            ApiApp { feed: Some(Feed { manifest: m.replace("0.8.11", "0.9.0"), sig: Some(sig) }), ..app.clone() };
        assert!(server_offer(&forged, &k.verifying_key(), "0.8.10").is_err(), "the signature covers the kit");
        let none = manifest("20261013120000", "0.9.0");
        let sig = b64(&k.sign(none.as_bytes()).to_bytes());
        let old = ApiApp { feed: Some(Feed { manifest: none, sig: Some(sig) }), ..Default::default() };
        assert!(server_offer(&old, &k.verifying_key(), "0.8.10").unwrap().is_none(), "a list without a kit");
    }

    #[test]
    fn a_list_signed_by_publish_sh_checks_out() {
        // Made with a throwaway key the way update-key.sh and publish_render.py sign (OpenSSL 3).
        let pubkey = "bzsRWowIVYPmMWiumtwIf+qTIgmTqvyQObx+yEdMAuU=";
        let sig = "jXDqs9GRrVEqPN7z8qdfEePzUvz4UcaMmwyEqMvAtJaKwAtAJ0Ck1wbPeeAOoQmqpO9uM23RX3lVqlX4Bo/aDQ==\n";
        let m = "{\"version\": \"0.9.0\", \"files\": {}}\n";
        let k = parse_key(pubkey).unwrap();
        assert_eq!(verify(&k, m, Some(sig)).unwrap().version, "0.9.0");
        assert!(verify(&k, &m.replace("0.9.0", "0.9.1"), Some(sig)).is_err());
    }

    #[test]
    fn versions_order_like_semver() {
        let v = |s| Ver::parse(s).unwrap();
        assert!(v("0.9.0") > v("0.8.4"));
        assert!(v("0.10.0") > v("0.9.9"), "numbers, not text");
        assert!(v("1.0.0") > v("1.0.0-rc.2"));
        assert!(v("1.0.0-rc.10") > v("1.0.0-rc.2"));
        assert!(v("1.0.0-rc.1") > v("1.0.0-beta"));
        assert!(v("1.0.0-alpha.1") > v("1.0.0-alpha"));
        assert_eq!(v("1.2.3+abc"), v("1.2.3"));
        assert!(Ver::parse("1.2").is_none() && Ver::parse("1.2.3.4").is_none() && Ver::parse("x").is_none());
    }

    #[test]
    fn only_a_newer_version_and_build_is_offered() {
        assert!(is_newer("0.8.4", "20261012090000", "0.9.0", "20261013120000"));
        assert!(is_newer("0.8.4", "20261012090000", "0.8.4", "20261013120000"), "a rebuild of the same version");
        assert!(!is_newer("0.8.4", "20261013120000", "0.8.4", "20261013120000"), "the same build");
        assert!(!is_newer("0.8.4", "20261013120000", "0.9.0", "20261011120000"), "an older build");
        assert!(!is_newer("0.9.0", "20261012090000", "0.8.4", "20261013120000"), "an older version, newer build");
        assert!(!is_newer("0.8.4", "", "0.9.0", "20261013120000"), "no build id here");
        assert!(!is_newer("0.8.4", "20261012090000", "0.9.0", ""), "no build id there");
        assert!(!is_newer("0.8.4", "20261012090000", "nine", "20261013120000"));
    }

    #[test]
    fn the_offer_follows_the_signed_list() {
        let latest: Latest = serde_json::from_str(&manifest("20261013120000", "0.9.0")).unwrap();
        let base = "http://10.0.0.5:8131/app/";
        let o = offer_from(&latest, base, "mac", "0.8.4", "20261012090000", None).unwrap();
        assert_eq!(o.url, "http://10.0.0.5:8131/app/Switchboard-mac.zip");
        assert_eq!(o.sha256, "ab".repeat(32));
        assert_eq!((o.from.as_str(), o.version.as_str(), o.size), ("0.8.4", "0.9.0", 10));
        assert!(offer_from(&latest, base, "linux", "0.8.4", "20261012090000", None).is_none(), "nothing for linux");
        assert!(offer_from(&latest, base, "mac", "0.9.0", "20261013120000", None).is_none(), "the same build");
        assert!(
            offer_from(&latest, base, "mac", "0.8.4", "20261012090000", Some("20261013120000")).is_none(),
            "the build that was rolled back"
        );
        let mut bad = latest.clone();
        bad.files.get_mut("mac").unwrap().file = "../evil".into();
        assert!(offer_from(&bad, base, "mac", "0.8.4", "20261012090000", None).is_none(), "a path in the name");

        // Through /api/app: the signature decides first.
        let k = signer();
        let m = manifest("20261013120000", "99.0.0");
        let app = |sig: Option<String>| ApiApp {
            latest: None,
            base: Some(base.into()),
            feed: Some(Feed { manifest: m.clone(), sig }),
            ..Default::default()
        };
        let good = app(Some(b64(&k.sign(m.as_bytes()).to_bytes())));
        assert!(offer(&good, &k.verifying_key(), "mac", "20261012090000", None).unwrap().is_some());
        assert!(offer(&app(None), &k.verifying_key(), "mac", "20261012090000", None).is_err());
        assert_eq!(offer(&ApiApp::default(), &k.verifying_key(), "mac", "20261012090000", None).unwrap(), None);
        // A list with no download page is a failed look, not "this is the newest version".
        let nowhere = ApiApp { base: None, ..good.clone() };
        assert!(offer(&nowhere, &k.verifying_key(), "mac", "20261012090000", None).is_err());

        // From GitHub: What's new opens the release page; a look that failed says why instead of "up to date".
        let gh = ApiApp { page: Some("https://github.com/acme/board/releases/tag/v99.0.0".into()), ..good.clone() };
        let o = offer(&gh, &k.verifying_key(), "mac", "20261012090000", None).unwrap().unwrap();
        assert_eq!(o.page, "https://github.com/acme/board/releases/tag/v99.0.0");
        let odd = ApiApp { page: Some("javascript:alert(1)".into()), ..good.clone() };
        assert_eq!(offer(&odd, &k.verifying_key(), "mac", "20261012090000", None).unwrap().unwrap().page, base);
        let down = ApiApp { error: Some("GitHub didn't answer (timed out).".into()), ..Default::default() };
        let e = offer(&down, &k.verifying_key(), "mac", "20261012090000", None).unwrap_err();
        assert_eq!(e.to_string(), "GitHub didn't answer (timed out).");
    }

    #[test]
    fn an_unreadable_trial_process_does_not_trigger_rollback() {
        assert!(may_be_running(Some(5), 87));
        assert!(may_be_running(Some(1), 3));
        assert!(may_be_running(None, 3));
        assert!(!may_be_running(Some(87), 87));
        assert!(!may_be_running(Some(3), 3));
    }

    #[test]
    fn checks_run_soon_after_launch_then_daily_and_one_at_a_time() {
        assert!(!check_due(100., 100., None, 0, false), "not at launch");
        assert!(check_due(100. + SOON, 100., None, 0, false), "a little after");
        assert!(!check_due(100. + SOON, 100., None, 0, true), "never two at once");
        assert!(!check_due(5000., 0., Some(4000.), 0, false), "not again the same day");
        assert!(check_due(4000. + EVERY, 0., Some(4000.), 0, false), "a day later");
    }

    #[test]
    fn a_failed_check_is_tried_again_the_same_day_then_less_and_less_often() {
        // It fails at 1000, works five minutes later, and the next one is a day after that.
        assert!(!check_due(1000. + RETRY - 1., 0., Some(1000.), 1, false), "not at once");
        assert!(check_due(1000. + RETRY, 0., Some(1000.), 1, false));
        assert!(!check_due(1000. + RETRY, 0., Some(1000.), 1, true));
        let worked = 1000. + RETRY;
        assert!(!check_due(worked + 3600., 0., Some(worked), 0, false));
        assert!(check_due(worked + EVERY, 0., Some(worked), 0, false));
        // Failing all day: each wait is twice the one before, and never over a day.
        let waits: Vec<f64> = (1..=40)
            .map(|n| (1..=1440).map(|m| f64::from(m) * 60.).find(|w| check_due(*w, 0., Some(0.), n, false)).unwrap())
            .collect();
        assert_eq!(waits[..4], [RETRY, 2. * RETRY, 4. * RETRY, 8. * RETRY]);
        assert!(waits.is_sorted() && waits.iter().all(|w| *w <= EVERY));
        assert_eq!(waits[39], EVERY);
    }

    #[test]
    fn rollback_decisions() {
        let p = Pending {
            target: "/A/Switchboard.app".into(),
            old: "/A/.Switchboard-old.app".into(),
            from_build: "20261012090000".into(),
            to_build: "20261013120000".into(),
            from_version: "0.8.4".into(),
            to_version: "0.9.0".into(),
            starts: 0,
            trial_pid: None,
        };
        let new = Some("20261013120000");
        let old = Some("20261012090000");
        assert_eq!(on_launch(None, new, true, false), Launch::Nothing);
        assert_eq!(on_launch(Some(&p), new, true, false), Launch::Trial, "the first start of the new build");
        let crashed = Pending { starts: 1, trial_pid: Some(41), ..p.clone() };
        assert_eq!(on_launch(Some(&crashed), new, true, false), Launch::RollBack, "started before, never healthy");
        assert_eq!(on_launch(Some(&crashed), new, false, false), Launch::Forget, "nothing to go back to");
        assert_eq!(on_launch(Some(&crashed), new, true, true), Launch::Second, "the first start is still running");
        assert_eq!(on_launch(Some(&crashed), new, false, true), Launch::Second);
        assert_eq!(on_launch(Some(&p), old, true, false), Launch::Forget, "the old build is the one running");
        assert_eq!(on_launch(Some(&p), old, true, true), Launch::Forget);
        assert_eq!(
            on_launch(Some(&p), Some("20261020000000"), true, false),
            Launch::DropOld,
            "installed by hand since"
        );
        assert_eq!(on_launch(Some(&p), None, false, false), Launch::Forget);
        assert!(healthy_drops_old(Some(&p), new));
        assert!(!healthy_drops_old(Some(&p), old));
        assert!(!healthy_drops_old(None, new));
    }

    #[test]
    fn state_file_round_trips_and_an_empty_one_is_removed() {
        let dir = crate::testdir::path("sb-upd-state");
        let path = dir.join("update.json");
        let s = UpdState { bad_build: Some("20261013120000".into()), ..Default::default() };
        save_state(&path, &s).unwrap();
        assert_eq!(load_state(&path), s);
        save_state(&path, &UpdState::default()).unwrap();
        assert!(!path.exists());
        assert_eq!(load_state(&path), UpdState::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_state_file_that_does_not_read_is_kept_as_bad_before_it_counts_as_empty() {
        let dir = crate::testdir::path("sb-upd-bad");
        let path = dir.join("update.json");
        let bad = dir.join("update.json.bad");
        assert_eq!(load_state(&path), UpdState::default());
        assert!(!bad.exists(), "a missing file is not a bad one");
        // one cut short reads as nothing noted, and what was in it is kept beside it
        let s = UpdState { bad_build: Some("20261013120000".into()), ..Default::default() };
        save_state(&path, &s).unwrap();
        let whole = std::fs::read(&path).unwrap();
        let cut = &whole[..whole.len() / 2];
        std::fs::write(&path, cut).unwrap();
        assert_eq!(load_state(&path), UpdState::default());
        assert_eq!(std::fs::read(&bad).unwrap(), cut);
        assert_eq!(std::fs::read(&path).unwrap(), cut, "the file itself is left for the next save");
        // read again, the copy is not written again
        std::fs::remove_file(&bad).unwrap();
        std::fs::write(&bad, cut).unwrap();
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        std::fs::File::options().write(true).open(&bad).unwrap().set_modified(old).unwrap();
        let first = std::fs::metadata(&bad).unwrap().modified().unwrap();
        assert_eq!(load_state(&path), UpdState::default());
        assert_eq!(std::fs::metadata(&bad).unwrap().modified().unwrap(), first);
        // and a good file after it reads as it always did, with the copy still there
        save_state(&path, &s).unwrap();
        assert_eq!(load_state(&path), s);
        assert_eq!(std::fs::read(&bad).unwrap(), cut);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- Downloads against a tiny local page.

    /// Serves `body` for every request; honours Range unless `ranges` is false. Records each Range header.
    fn page(body: Vec<u8>, ranges: bool, cut_after: Option<usize>) -> (String, Arc<Mutex<Vec<Option<String>>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/Switchboard-mac.zip", l.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        std::thread::spawn(move || {
            for (i, s) in l.incoming().enumerate() {
                let Ok(mut s) = s else { continue };
                let mut r = std::io::BufReader::new(s.try_clone().unwrap());
                let mut range = None;
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        range = Some(v.trim().trim_end_matches('-').to_string());
                    }
                }
                seen2.lock().unwrap().push(range.clone());
                let from = range.filter(|_| ranges).and_then(|v| v.parse::<usize>().ok());
                let (head, part) = match from {
                    Some(f) => (
                        format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {f}-{}/{}\r\nContent-Length: {}\r\n",
                            body.len() - 1,
                            body.len(),
                            body.len() - f
                        ),
                        &body[f..],
                    ),
                    None => (format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n", body.len()), &body[..]),
                };
                let _ = s.write_all(format!("{head}Connection: close\r\n\r\n").as_bytes());
                // The first answer stops part way when asked to, like a dropped connection.
                let part = match cut_after {
                    Some(n) if i == 0 => &part[..n.min(part.len())],
                    _ => part,
                };
                let _ = s.write_all(part);
            }
        });
        (url, seen)
    }

    fn offer_for(body: &[u8], url: String) -> Offer {
        Offer {
            from: "0.8.4".into(),
            version: "0.9.0".into(),
            build: "20261013120000".into(),
            built: None,
            url,
            sha256: hex(&Sha256::digest(body)),
            size: body.len() as u64,
            file: "Switchboard-mac.zip".into(),
            page: String::new(),
        }
    }

    fn tmp(name: &str) -> PathBuf {
        crate::testdir::path(&format!("sb-upd-{name}"))
    }

    fn body() -> Vec<u8> {
        (0..300_000u32).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn a_download_that_stops_resumes_from_the_partial_file() {
        let b = body();
        let (url, seen) = page(b.clone(), true, Some(100_000));
        let o = offer_for(&b, url);
        let dir = tmp("resume");
        let (got, total) = (AtomicU64::new(0), AtomicU64::new(0));
        assert!(download(&o, &dir, &got, &total, "t").is_err(), "the connection dropped");
        let part = partial(&o, &dir);
        assert_eq!(std::fs::metadata(&part).unwrap().len(), 100_000, "what came is kept");
        let file = download(&o, &dir, &got, &total, "t").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b);
        assert!(!part.exists());
        assert_eq!(seen.lock().unwrap().as_slice(), &[None, Some("100000".into())], "asked only for the rest");
        assert_eq!((got.load(Ordering::Relaxed), total.load(Ordering::Relaxed)), (b.len() as u64, b.len() as u64));
        // Done already: no second download.
        download(&o, &dir, &got, &total, "t").unwrap();
        assert_eq!(seen.lock().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_page_without_range_sends_it_all_again() {
        let b = body();
        let (url, seen) = page(b.clone(), false, None);
        let o = offer_for(&b, url);
        let dir = tmp("norange");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(partial(&o, &dir), &b[..5000]).unwrap();
        let file = download(&o, &dir, &AtomicU64::new(0), &AtomicU64::new(0), "t").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b);
        assert_eq!(seen.lock().unwrap().as_slice(), &[Some("5000".into())]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_partial_file_of_another_build_is_not_resumed() {
        let b = body();
        let (url, seen) = page(b.clone(), true, None);
        let o = offer_for(&b, url);
        let dir = tmp("otherbuild");
        std::fs::create_dir_all(&dir).unwrap();
        let mut older = b[..5000].to_vec();
        older[10] ^= 1;
        let other = partial(&offer_for(&older, String::new()), &dir);
        std::fs::write(&other, &older).unwrap();
        let personal = dir.join("Switchboard-mac.zip.notes.partial");
        std::fs::write(&personal, "keep").unwrap();
        std::fs::write(dir.join("Switchboard-mac.zip.partial"), &older).unwrap();
        let file = download(&o, &dir, &AtomicU64::new(0), &AtomicU64::new(0), "t").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b);
        assert_eq!(seen.lock().unwrap().as_slice(), &[None], "started from the first byte");
        assert!(!other.exists() && !dir.join("Switchboard-mac.zip.partial").exists(), "the old partial files are gone");
        assert_eq!(std::fs::read_to_string(personal).unwrap(), "keep");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tampered_file_is_deleted_and_never_returned() {
        let b = body();
        let mut evil = b.clone();
        evil[1234] ^= 1;
        let (url, _) = page(evil, true, None);
        let o = offer_for(&b, url);
        let dir = tmp("tampered");
        let err = download(&o, &dir, &AtomicU64::new(0), &AtomicU64::new(0), "t").unwrap_err();
        assert!(err.to_string().contains("failed verification"), "{err}");
        assert!(!dir.join("Switchboard-mac.zip").exists() && !partial(&o, &dir).exists());

        // A partial file whose start was changed is caught at the end too.
        let (url, _) = page(b.clone(), true, None);
        let o = offer_for(&b, url);
        std::fs::write(partial(&o, &dir), vec![0u8; 1000]).unwrap();
        assert!(download(&o, &dir, &AtomicU64::new(0), &AtomicU64::new(0), "t").is_err());
        assert!(!partial(&o, &dir).exists());
        // A longer file than the list says is refused as it comes in.
        let mut long = b.clone();
        long.extend_from_slice(b"more");
        let (url, _) = page(long, true, None);
        let o = offer_for(&b, url);
        assert!(download(&o, &dir, &AtomicU64::new(0), &AtomicU64::new(0), "t").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- The swap, in throwaway folders standing in for /Applications and the settings folder.

    /// Writes an app that says `what`: a bundle folder or a single file.
    fn app_at(kind: Kind, p: &Path, what: &str) {
        if kind == Kind::Bundle {
            std::fs::create_dir_all(p.join("Contents")).unwrap();
            std::fs::write(p.join("Contents/v"), what).unwrap();
        } else {
            std::fs::write(p, what).unwrap();
        }
    }

    fn says(kind: Kind, p: &Path) -> String {
        std::fs::read_to_string(if kind == Kind::Bundle { p.join("Contents/v") } else { p.to_path_buf() })
            .unwrap_or_default()
    }

    #[test]
    fn the_swap_keeps_the_old_build_and_rolls_back_after_a_failed_first_run() {
        for kind in [Kind::Bundle, Kind::Exe, Kind::Bin] {
            let root = tmp(&format!("swap-{kind:?}"));
            let apps = root.join("Applications");
            let conf = root.join("settings");
            std::fs::create_dir_all(&apps).unwrap();
            std::fs::create_dir_all(&conf).unwrap();
            let settings = conf.join("settings.json");
            std::fs::write(&settings, r#"{"theme": "dark", "first_run": "done"}"#).unwrap();
            let state = conf.join("update.json");
            let name = match kind {
                Kind::Bundle => "Switchboard.app",
                Kind::Exe => "Switchboard.exe",
                Kind::Bin => "Switchboard",
            };
            let target = apps.join(name);
            let o = offer_for(b"x", String::new());
            let (from, to) = ("20261012090000", o.build.clone());

            // Install, then a first run that crashes: the next start puts the old one back.
            app_at(kind, &target, "old");
            let new = apps.join(".Switchboard-update").join(name);
            std::fs::create_dir_all(new.parent().unwrap()).unwrap();
            app_at(kind, &new, "new");
            swap_in(kind, &new, &target, &state, &o, from).unwrap();
            assert_eq!(says(kind, &target), "new", "{kind:?}");
            assert_eq!(says(kind, &old_path(kind, &target)), "old", "{kind:?}: the old build is kept");
            assert_eq!(at_launch(kind, &state, Some(&to)), None, "{kind:?}: the first start goes on");
            assert_eq!(load_state(&state).pending.unwrap().starts, 1);
            assert_eq!(at_launch(kind, &state, Some(&to)), Some(target.clone()), "{kind:?}: it never said healthy");
            assert_eq!(says(kind, &target), "old", "{kind:?}: the old one is back");
            assert!(!old_path(kind, &target).exists());
            let st = load_state(&state);
            assert_eq!((st.pending, st.bad_build.as_deref()), (None, Some(to.as_str())));
            assert_eq!(at_launch(kind, &state, Some(from)), None, "{kind:?}: and then it starts as usual");
            // The app says so once, and "Try it again" lets the build be offered again.
            assert_eq!(take_rollback_news(&state).as_deref(), Some("0.9.0"));
            assert_eq!(take_rollback_news(&state), None, "{kind:?}: said once");
            assert_eq!(load_state(&state).bad_build.as_deref(), Some(to.as_str()), "still not offered");
            if kind == Kind::Exe {
                let failed = target.with_extension("failed.exe");
                assert!(st.retired.is_some());
                std::fs::write(&failed, "replacement").unwrap();
                assert!(!sweep_retired(&state, &target));
                assert_eq!(says(kind, &failed), "replacement");
                assert!(load_state(&state).retired.is_none());
                std::fs::write(&failed, "new").unwrap();
                assert!(!sweep_retired(&state, &target));
                assert!(failed.exists());
            }
            forget_bad(&state).unwrap();
            assert_eq!(load_state(&state).bad_build, None);

            // Install again, and this time it reports healthy: the old copy goes and nothing is left pending.
            std::fs::create_dir_all(new.parent().unwrap()).unwrap();
            app_at(kind, &new, "new");
            remove_any(&target.with_extension("failed.exe"));
            swap_in(kind, &new, &target, &state, &o, from).unwrap();
            assert_eq!(at_launch(kind, &state, Some(&to)), None);
            report_healthy(&state, Some(&to));
            assert_eq!(says(kind, &target), "new");
            assert!(!old_path(kind, &target).exists(), "{kind:?}: the old copy is gone once healthy");
            assert_eq!(load_state(&state).pending, None);
            assert_eq!(at_launch(kind, &state, Some(&to)), None);
            assert_eq!(says(kind, &target), "new", "{kind:?}: a healthy install stays");

            // An update never touches the settings or first-run choices.
            assert_eq!(std::fs::read_to_string(&settings).unwrap(), r#"{"theme": "dark", "first_run": "done"}"#);
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn a_second_launch_while_the_first_start_still_runs_is_not_a_crash() {
        let kind = Kind::Bin;
        let root = tmp("swap-second");
        std::fs::create_dir_all(&root).unwrap();
        let (target, new, state) = (root.join("Switchboard"), root.join("Switchboard.new"), root.join("update.json"));
        app_at(kind, &target, "old");
        app_at(kind, &new, "new");
        let o = offer_for(b"x", String::new());
        swap_in(kind, &new, &target, &state, &o, "20261012090000").unwrap();
        let to = Some(o.build.as_str());
        // Process 500 is the first start; 501 is a double click while 500 is still open.
        assert_eq!(at_launch_as(kind, &state, to, 500, &|_| false), None);
        let noted = load_state(&state);
        assert_eq!(noted.pending.as_ref().map(|p| (p.starts, p.trial_pid)), Some((1, Some(500))));
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let mut invalid = noted.clone();
            invalid.pending.as_mut().unwrap().target = root.join(std::ffi::OsStr::from_bytes(b"app-\xff"));
            assert!(save_state(&state, &invalid).is_err());
            assert_eq!(load_state(&state), noted);
        }
        assert_eq!(at_launch_as(kind, &state, to, 501, &|pid| pid == 500), None);
        assert_eq!(at_launch_as(kind, &state, None, 501, &|_| false), None);
        assert_eq!(load_state(&state), noted, "nothing is touched");
        assert_eq!(says(kind, &target), "new");
        assert!(old_path(kind, &target).exists(), "the old build is still kept until one reports healthy");
        // 500 died without reporting healthy: the next start puts the old build back.
        std::fs::remove_file(&target).unwrap();
        std::fs::create_dir(&target).unwrap();
        assert_eq!(at_launch_as(kind, &state, to, 502, &|_| false), None);
        assert_eq!(load_state(&state), noted, "a failed restore can be retried");
        std::fs::remove_dir(&target).unwrap();
        app_at(kind, &target, "new");
        assert_eq!(at_launch_as(kind, &state, to, 502, &|_| false), Some(target.clone()));
        assert_eq!(says(kind, &target), "old");
        assert_eq!(load_state(&state).bad_build.as_deref(), to);
        // This very process is running; nothing has pid 0 for us to ask about.
        assert!(pid_alive(std::process::id()));
        assert!(!pid_alive(0));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn an_app_at_the_old_linux_name_updates_there_then_moves_and_updates_at_its_own() {
        use crate::linuxname::{NEW, OLD, settle};
        let home = tmp("swap-linuxname");
        let bin = home.join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let (old, new, state) = (bin.join(OLD), bin.join(NEW), home.join("update.json"));
        let o = offer_for(b"x", String::new());
        let update = |target: &Path, says: &str| {
            let got = target.with_extension("new");
            app_at(Kind::Bin, &got, says);
            swap_in(Kind::Bin, &got, target, &state, &o, "20261012090000").unwrap();
            assert_eq!(at_launch(Kind::Bin, &state, Some(&o.build)), None);
            report_healthy(&state, Some(&o.build));
            assert!(load_state(&state).pending.is_none());
        };
        app_at(Kind::Bin, &old, "one");
        update(&old, "two"); // by the app that is out there now, which knows only the old name
        assert_eq!(settle(&home, &old, &std::fs::metadata(&old).unwrap()), Some(new.clone()));
        assert_eq!((says(Kind::Bin, &new), says(Kind::Bin, &old)), ("two".into(), "two".into()));
        // the server's command takes the old name, and the next update leaves it alone
        std::fs::remove_file(&old).unwrap();
        std::fs::write(&old, "#!/bin/sh").unwrap();
        update(&new, "three");
        assert_eq!(says(Kind::Bin, &new), "three");
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "#!/bin/sh");
        assert_eq!(bin.read_dir().unwrap().count(), 2, "no copies are left");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_swap_cut_between_its_renames_gets_the_app_back_under_its_name() {
        for kind in [Kind::Bundle, Kind::Exe] {
            let root = tmp(&format!("swap-stranded-{kind:?}"));
            std::fs::create_dir_all(&root).unwrap();
            let target = root.join(if kind == Kind::Bundle { "Switchboard.app" } else { "Switchboard.exe" });
            let old = old_path(kind, &target);
            assert_eq!(target_of_old(kind, &old).as_deref(), Some(target.as_path()), "{kind:?}");
            assert_eq!(target_of_old(kind, &target), None, "{kind:?}: the app itself isn't a kept copy");
            // Only the kept copy is there, and it is the one running.
            app_at(kind, &old, "old");
            assert_eq!(restore_if_stranded(kind, &old), Some(target.clone()), "{kind:?}");
            assert_eq!(says(kind, &target), "old");
            assert!(!old.exists());
            // With the app in place a kept copy is left alone.
            app_at(kind, &old, "older");
            assert_eq!(restore_if_stranded(kind, &old), None);
            assert_eq!((says(kind, &target), says(kind, &old)), ("old".to_string(), "older".to_string()));
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn an_entry_without_a_file_name_does_not_sink_the_list() {
        let m = format!(
            r#"{{"version": "0.9.0", "files": {{"plan9": {{"sha256": "x"}}, "mac": {{"file": "Switchboard-mac.zip", "sha256": "{}", "build": "20261013120000", "size": 10}}}}}}"#,
            "AB".repeat(32)
        );
        let latest: Latest = serde_json::from_str(&m).unwrap();
        assert!(offer_from(&latest, "http://10.0.0.5:8131/app", "mac", "0.8.4", "20261012090000", None).is_some());
        assert!(offer_from(&latest, "http://10.0.0.5:8131/app", "plan9", "0.8.4", "20261012090000", None).is_none());
    }

    #[test]
    fn windows_legacy_copies_survive_install_and_rollback() {
        let root = tmp("legacy-exe");
        std::fs::create_dir_all(&root).unwrap();
        let target = root.join("Switchboard.exe");
        let state = root.join("update.json");
        let new = root.join("new");
        let offer = offer_for(b"x", String::new());
        for ext in ["old.exe", "old.exe.prev", "failed.exe"] {
            std::fs::write(target.with_extension(ext), "keep").unwrap();
        }
        app_at(Kind::Exe, &target, "current");
        app_at(Kind::Exe, &new, "updated");
        swap_in(Kind::Exe, &new, &target, &state, &offer, "previous").unwrap();
        let pending = load_state(&state).pending.unwrap();
        assert_eq!(target_of_old(Kind::Exe, &pending.old).as_ref(), Some(&target));
        assert_eq!(at_launch(Kind::Exe, &state, Some(&offer.build)), None);
        assert_eq!(at_launch(Kind::Exe, &state, Some(&offer.build)), Some(target.clone()));
        let failed = load_state(&state).retired.unwrap().0;
        assert!(!sweep_retired(&state, &target));
        assert!(!failed.exists());
        assert_eq!(says(Kind::Exe, &target), "current");
        for ext in ["old.exe", "old.exe.prev", "failed.exe"] {
            assert_eq!(says(Kind::Exe, &target.with_extension(ext)), "keep");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_swap_that_fails_keeps_the_copy_an_earlier_update_left() {
        for kind in [Kind::Bundle, Kind::Exe, Kind::Bin] {
            let root = tmp(&format!("swap-fails-{kind:?}"));
            std::fs::create_dir_all(&root).unwrap();
            let target = root.join(if kind == Kind::Bundle { "Switchboard.app" } else { "Switchboard" });
            let old = old_path(kind, &target);
            app_at(kind, &target, "current");
            app_at(kind, &old, "earlier");
            // The new build is not there, so the swap can't finish.
            assert!(put_in(kind, &root.join("missing"), &target, &old).is_err(), "{kind:?}");
            assert_eq!(says(kind, &target), "current", "{kind:?}: the app is untouched");
            assert_eq!(says(kind, &old), "earlier", "{kind:?}: the earlier copy is still there");

            let new = root.join("new");
            app_at(kind, &new, "new");
            let backup = put_in(kind, &new, &target, &old).unwrap();
            assert_eq!(says(kind, &target), "new", "{kind:?}");
            assert_eq!(says(kind, &old), "earlier");
            assert_eq!(says(kind, &backup), "current");
            assert!(root.read_dir().unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".prev")));
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_reversal_never_claims_the_old_build_is_back() {
        let root = tmp("swap-no-restore");
        std::fs::create_dir_all(&root).unwrap();
        let target = root.join("Switchboard.exe");
        let new = root.join("Switchboard.new");
        // The old entry can be renamed but its backing file is gone when restoration checks it.
        std::os::unix::fs::symlink(root.join("gone"), &target).unwrap();
        app_at(Kind::Exe, &new, "new");
        std::fs::write(root.join("conf"), "").unwrap();
        let offer = offer_for(b"x", String::new());
        let err = swap_in(Kind::Exe, &new, &target, &root.join("conf/update.json"), &offer, "1").unwrap_err();
        assert_eq!(says(Kind::Exe, &target), "new");
        assert!(err.contains("previous version is missing"), "{err}");
        assert!(!err.contains("was reversed"), "{err}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_swap_that_can_not_be_recorded_is_undone() {
        let root = tmp("swap-norecord");
        std::fs::create_dir_all(&root).unwrap();
        let target = root.join("Switchboard");
        let new = root.join("Switchboard.new");
        app_at(Kind::Bin, &target, "old");
        app_at(Kind::Bin, &new, "new");
        // update.json's folder is a file, so the record can't be written.
        std::fs::write(root.join("conf"), "").unwrap();
        let err =
            swap_in(Kind::Bin, &new, &target, &root.join("conf/update.json"), &offer_for(b"x", String::new()), "1");
        assert!(err.is_err());
        assert_eq!(says(Kind::Bin, &target), "old");
        let _ = std::fs::remove_dir_all(&root);
    }
}
