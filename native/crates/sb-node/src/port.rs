//! The UDP port this computer's endpoint listens on, kept from one start to the next in node-port.json beside
//! node.json. Its devices know this computer by its last address and port. Without a relay they have nothing else, so a
//! new port at each start would leave them asking at the old one.
//!
//! If another program has the port, the one from the last time that happened is taken, and only then any. So a port
//! that is taken for good doesn't mean another one at each start, and one that is free again is used again.

use super::*;
use serde::{Deserialize, Serialize};
use std::io;

/// The IPv4 port and the IPv6 one. 0: any.
pub type Pair = (u16, u16);

/// A helper that stops, for an update or for changed settings, may let go of the port a moment after the next start.
pub const LET_GO_IN: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Kept {
    v: u32,
    usual: Pair,
    /// What was taken instead, the last time `usual` was in use.
    #[serde(default)]
    instead: Pair,
}

/// Listens with `bind`, which gets the ports to take and says which it got. With it comes the usual port, if that one
/// is in use.
pub async fn take<T, F: Future<Output = io::Result<(T, Pair)>>>(
    path: &Path,
    wait: Duration,
    bind: impl Fn(Pair) -> F,
) -> io::Result<(T, Option<u16>)> {
    let store = Store::new(path).private();
    let was: Kept = store.load_json().0.unwrap_or_default();
    let end = tokio::time::Instant::now() + wait;
    let mut got = None;
    if was.usual.0 != 0 {
        got = these(&bind, was.usual).await;
        while got.is_none() && tokio::time::Instant::now() < end {
            tokio::time::sleep(Duration::from_millis(100)).await;
            got = these(&bind, was.usual).await;
        }
    }
    if got.is_none() && was.instead.0 != 0 {
        got = these(&bind, was.instead).await;
    }
    let (ep, now) = match got {
        Some(g) => g,
        None => bind((0, 0)).await?,
    };
    let mut kept = Kept { v: 1, ..was.clone() };
    if was.usual.0 == 0 {
        kept.usual = now;
    } else if now.0 != was.usual.0 {
        kept.instead = now;
    } else if was.usual.1 == 0 {
        kept.usual.1 = now.1;
    }
    if kept != was
        && let Err(e) = store.put_json(&kept, true)
    {
        log(format!("keys: {} couldn't be saved ({e}), so the next start may use another port", path.display()));
    }
    Ok((ep, (was.usual.0 != 0 && now.0 != was.usual.0).then_some(was.usual.0)))
}

/// These ports. An IPv6 one that can't be had, on a network without it for example, is no reason to give up the other.
async fn these<T, F: Future<Output = io::Result<(T, Pair)>>>(bind: &impl Fn(Pair) -> F, p: Pair) -> Option<(T, Pair)> {
    match bind(p).await {
        Err(_) if p.1 != 0 => bind((p.0, 0)).await.ok(),
        r => r.ok(),
    }
}

/// What `status` says while another program has the usual port.
pub fn taken_line(usual: u16, now: u16) -> String {
    format!(
        "Another program uses UDP port {usual}, where this computer's devices look for it, so it listens on {now} \
         instead. If a device can't find it, stop that program and start Switchboard again on this computer."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::atomic::AtomicU64;

    /// Ports on a made-up computer: those in use, and the next one the system gives out.
    #[derive(Default)]
    struct System {
        used: Mutex<HashSet<u16>>,
        next: AtomicU64,
    }

    impl System {
        fn bind(&self, p: Pair) -> io::Result<(Pair, Pair)> {
            let used = self.used.lock().unwrap();
            if used.contains(&p.0) || used.contains(&p.1) {
                return Err(io::ErrorKind::AddrInUse.into());
            }
            let any = |p: u16| if p == 0 { 20000 + self.next.fetch_add(1, Ordering::SeqCst) as u16 } else { p };
            let got = (any(p.0), any(p.1));
            Ok((got, got))
        }

        /// One start: the ports it listens on, and the usual one if that is in use.
        async fn start(&self, path: &Path) -> (Pair, Option<u16>) {
            take(path, Duration::from_millis(300), |p| std::future::ready(self.bind(p))).await.unwrap()
        }
    }

    fn file(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sb-port-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("node-port.json")
    }

    #[tokio::test]
    async fn a_start_takes_the_last_port_and_another_one_only_while_that_is_in_use() {
        let (s, path) = (System::default(), file("kept"));
        let usual = s.start(&path).await;
        assert_eq!(usual, ((20000, 20001), None));
        assert_eq!(s.start(&path).await, usual);

        // in use for good: another one, the same at each start
        s.used.lock().unwrap().insert(20000);
        let instead = s.start(&path).await;
        assert!(instead.0.0 != 20000 && instead.1 == Some(20000), "{instead:?}");
        assert_eq!(s.start(&path).await, instead);
        // that one too
        s.used.lock().unwrap().insert(instead.0.0);
        let third = s.start(&path).await;
        assert!(third.0.0 != instead.0.0 && third.1 == Some(20000), "{third:?}");
        assert_eq!(s.start(&path).await, third);
        // free again
        s.used.lock().unwrap().clear();
        assert_eq!(s.start(&path).await, usual);

        // only the IPv6 port is in use: the one everybody knows stays
        s.used.lock().unwrap().insert(20001);
        let (now, taken) = s.start(&path).await;
        assert!(now.0 == 20000 && now.1 != 20001 && taken.is_none(), "{now:?}");
        s.used.lock().unwrap().clear();
        assert_eq!(s.start(&path).await, usual);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn a_port_that_the_helper_before_lets_go_of_a_moment_later_is_waited_for() {
        let (s, path) = (System::default(), file("later"));
        let usual = s.start(&path).await;
        s.used.lock().unwrap().insert(20000);
        let old = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            s.used.lock().unwrap().clear();
        };
        assert_eq!(tokio::join!(s.start(&path), old).0, usual);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn overlapping_listeners_keep_the_same_udp_port() {
        let path = file("udp-overlap");
        let bind = |p: Pair| async move {
            let socket = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, p.0))?;
            let port = socket.local_addr()?.port();
            Ok((socket, (port, 0)))
        };
        let (old, _) = take(&path, LET_GO_IN, bind).await.unwrap();
        let addr = old.local_addr().unwrap();
        let release = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            drop(old);
        };
        let (result, ()) = tokio::join!(biased; take(&path, LET_GO_IN, bind), release);
        let (new, conflict) = result.unwrap();
        assert_eq!(conflict, None);
        assert_eq!(new.local_addr().unwrap(), addr);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn two_helpers_with_the_same_file_from_a_copied_folder_both_listen() {
        let (s, a, b) = (System::default(), file("a"), file("b"));
        let first = s.start(&a).await;
        std::fs::copy(&a, &b).unwrap();
        s.used.lock().unwrap().extend([first.0.0, first.0.1]);
        let second = s.start(&b).await;
        assert!(second.0.0 != first.0.0 && second.1 == Some(first.0.0), "{second:?}");
        assert_eq!(s.start(&b).await, second);
        for p in [a, b] {
            std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
        }
    }
}
