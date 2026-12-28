//! The three TCP ports a home computer listens on: the server (8130), the downloads (8131) and the hub (8132). When
//! another program had one, the installer picked others and server/ports.py keeps them in ports.json in the settings
//! folder. This reads that file by the same rules: a port in the environment comes first, then the file as a whole, then
//! the usual ones.
//!
//! node-port.json (sb-node port.rs) is something else: the UDP port at which paired devices find this computer. Neither
//! file says anything about what is in the other.

use std::path::{Path, PathBuf};

pub const USUAL: [u16; 3] = [8130, 8131, 8132];
const NAMES: [&str; 3] = ["server", "downloads", "hub"];
const ENV: [&str; 3] = ["SWITCHBOARD_PORT", "SWITCHBOARD_DOWNLOADS_PORT", "SWITCHBOARD_HUB_PORT"];
/// The hub's listener for paired computers and switchboard-node's own.
const OWN: [u16; 2] = [8136, 8137];

/// What the ports.json in `dir` says. None: there is none, or it can't be used.
pub fn kept(dir: &Path) -> Option<[u16; 3]> {
    let d: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("ports.json")).ok()?).ok()?;
    let mut out = [0; 3];
    for (o, n) in out.iter_mut().zip(NAMES) {
        *o = d.get(n)?.as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p >= 1024 && !OWN.contains(p))?;
    }
    (out[0] != out[1] && out[1] != out[2] && out[0] != out[2]).then_some(out)
}

/// The server's, the downloads' and the hub's port, with the settings in `dir`.
pub fn read(dir: &Path, env: &dyn Fn(&str) -> Option<String>) -> [u16; 3] {
    let mut out = kept(dir).unwrap_or(USUAL);
    for (o, n) in out.iter_mut().zip(ENV) {
        if let Some(p) = env(n).and_then(|v| v.trim().parse().ok()).filter(|p| *p != 0) {
            *o = p;
        }
    }
    out
}

/// This computer's, for a program that isn't told where the settings are.
fn settings_dir() -> Option<PathBuf> {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    let home = if cfg!(windows) { env("USERPROFILE").or_else(|| env("HOME")) } else { env("HOME") };
    env("SWITCHBOARD_CONFIG_DIR").map(PathBuf::from).or_else(|| home.map(|h| Path::new(&h).join(".config/switchboard")))
}

/// No fallback when moving an existing connection. A missing file proves nothing changed.
pub fn installed_server_port() -> Option<u16> {
    if std::env::var_os(ENV[0]).is_some() {
        return None;
    }
    kept(&settings_dir()?).map(|ports| ports[0])
}

pub fn here() -> [u16; 3] {
    read(&settings_dir().unwrap_or_default(), &|k| std::env::var(k).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_rules_as_the_server() {
        let d = crate::testdir::path("ports");
        std::fs::create_dir(&d).unwrap();
        let none = |_: &str| None::<String>;
        assert_eq!(read(&d, &none), USUAL);
        std::fs::write(d.join("ports.json"), r#"{"server": 8140, "downloads": 8131, "hub": 8142}"#).unwrap();
        assert_eq!(read(&d, &none), [8140, 8131, 8142]);
        let env = |k: &str| (k == "SWITCHBOARD_HUB_PORT").then(|| "9000".to_string());
        assert_eq!(read(&d, &env), [8140, 8131, 9000]);
        for bad in [
            "",
            "[]",
            "{}",
            r#"{"server": 8140}"#,
            r#"{"server": "8140", "downloads": 8131, "hub": 8132}"#,
            r#"{"server": 8131, "downloads": 8131, "hub": 8132}"#,
            r#"{"server": 80, "downloads": 8131, "hub": 8132}"#,
            r#"{"server": 73666, "downloads": 8131, "hub": 8132}"#,
            r#"{"server": 8140, "downloads": 8131, "hub": 8136}"#,
        ] {
            std::fs::write(d.join("ports.json"), bad).unwrap();
            assert_eq!(read(&d, &none), USUAL, "{bad}");
        }
    }
}
