use super::*;
use crate::keys::home::{Folders, Fut, Kit, Packed, Parts, Staged, StateMover};

/// What travels with the home computer in these tests: the files of a home computer that are in its folder.
const STATE: [&str; 6] = ["server.json", "paired.json", "roster.json", "roster-state.json", "backup.key", "data.txt"];

/// 64 hex digits that change when the bytes do. (The real one is SHA-256, worked out by homestate.py.)
fn digest(bytes: &[u8]) -> String {
    use std::hash::{Hash, Hasher};
    (0u8..4)
        .map(|i| {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (i, bytes).hash(&mut h);
            format!("{:016x}", h.finish())
        })
        .collect()
}

/// Packs and unpacks as homestate.py does, in a few lines: a staging folder, a hash that is checked, and a swap.
#[derive(Default)]
struct FakeMover {
    held: AtomicBool,
    status_fails: bool,
}

fn damaged() -> Refusal {
    Refusal::new("damaged", "The file is damaged. Nothing was changed.")
}

impl StateMover for FakeMover {
    fn present(&self) -> bool {
        true
    }

    fn pack<'a>(&'a self, f: &'a Folders, out: &'a Path) -> Fut<'a, Result<Packed, Refusal>> {
        Box::pin(async move {
            let mut files = serde_json::Map::new();
            for name in STATE {
                if let Ok(text) = std::fs::read_to_string(f.state.join(name)) {
                    files.insert(name.into(), json!(text));
                }
            }
            let bytes = Value::Object(files).to_string().into_bytes();
            std::fs::write(out, &bytes).unwrap();
            Ok(Packed { sha256: digest(&bytes), bytes: bytes.len() as u64 })
        })
    }

    fn stage<'a>(
        &'a self,
        f: &'a Folders,
        archive: &'a Path,
        sha256: Option<&'a str>,
    ) -> Fut<'a, Result<Packed, Refusal>> {
        Box::pin(async move {
            let bytes = std::fs::read(archive).map_err(|_| damaged())?;
            let sha = digest(&bytes);
            if sha256.is_some_and(|s| s != sha) {
                return Err(damaged());
            }
            let files: serde_json::Map<String, Value> = serde_json::from_slice(&bytes).map_err(|_| damaged())?;
            let staging = f.state.join(".home-staging");
            let _ = std::fs::remove_dir_all(&staging);
            std::fs::create_dir_all(&staging).unwrap();
            for (name, text) in &files {
                if !STATE.contains(&name.as_str()) {
                    return Err(damaged());
                }
                std::fs::write(staging.join(name), text.as_str().ok_or_else(damaged)?).unwrap();
            }
            std::fs::write(staging.join("note"), &sha).unwrap();
            Ok(Packed { sha256: sha, bytes: bytes.len() as u64 })
        })
    }

    fn swap<'a>(&'a self, f: &'a Folders) -> Fut<'a, Result<(), Refusal>> {
        Box::pin(async move {
            let staging = f.state.join(".home-staging");
            for name in STATE {
                let _ = std::fs::remove_file(f.state.join(name));
                let _ = std::fs::remove_file(f.state.join(format!("{name}.bak")));
                let _ = std::fs::rename(staging.join(name), f.state.join(name));
            }
            let _ = std::fs::remove_dir_all(&staging);
            Ok(())
        })
    }

    fn discard<'a>(&'a self, f: &'a Folders) -> Fut<'a, Result<(), Refusal>> {
        Box::pin(async move {
            let _ = std::fs::remove_dir_all(f.state.join(".home-staging"));
            Ok(())
        })
    }

    fn status<'a>(&'a self, f: &'a Folders) -> Fut<'a, Result<Staged, Refusal>> {
        Box::pin(async move {
            if self.status_fails {
                return Err(damaged());
            }
            Ok(Staged {
                staged: std::fs::read_to_string(f.state.join(".home-staging/note")).ok(),
                held: self.held.load(Ordering::SeqCst),
            })
        })
    }
}

/// The server and the hub on a computer: what they were told, in order.
#[derive(Default)]
struct FakeParts {
    said: Mutex<Vec<String>>,
}

impl Parts for FakeParts {
    fn present(&self) -> bool {
        true
    }

    fn run<'a>(&'a self, verb: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(async move {
            self.said.lock().unwrap().push(verb.to_string());
            Ok(())
        })
    }
}

/// A computer with the parts a home computer needs, as far as these tests go.
async fn able(dir: &Path, hub: SocketAddr, server: SocketAddr, bind: SocketAddr) -> (Arc<Shared>, Arc<FakeParts>) {
    let parts = Arc::new(FakeParts::default());
    let folders = Folders { config: dir.to_path_buf(), state: dir.to_path_buf() };
    let mut kit = Kit::with(folders, Arc::new(FakeMover::default()), parts.clone());
    kit.one_machine = true;
    (computer_at(dir, hub, server, bind).await.with_kit(kit), parts)
}

fn key_id(dir: &Path) -> Option<DeviceId> {
    DeviceKey::load(&dir.join("device.key")).ok().flatten().map(|(k, _)| k.id())
}

fn note_why(dir: &Path) -> Option<String> {
    home::stood_down(dir).map(|n| n.why)
}

async fn ask_long(k: &Shared, path: &str, body: Value) -> (u16, Value) {
    crate::http_json(&k.ports.control.to_string(), "POST", path, Some(&body), Duration::from_secs(90)).await.unwrap()
}

/// A loaded test machine can take over 40 seconds to make the first connection, so the wait is long.
/// Looks at the files of each computer, as its helper does every few seconds, until `f` holds.
async fn looking(what: &str, ks: &[&Arc<Shared>], mut f: impl FnMut() -> bool) {
    let end = std::time::Instant::now() + Duration::from_secs(150);
    let mut pause = Duration::from_millis(20);
    loop {
        for k in ks {
            k.tick().await;
        }
        if f() {
            return;
        }
        assert!(std::time::Instant::now() < end, "never happened: {what}");
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(Duration::from_millis(100));
    }
}

fn reaches_home(k: &Shared) -> bool {
    k.status().is_ok_and(|s| s.home.is_some_and(|h| h.connected))
}

fn is_home(k: &Shared) -> bool {
    k.status().is_ok_and(|s| s.role == "home")
}

fn epoch_of(k: &Shared) -> u64 {
    k.roster().map_or(0, |r| r.body.epoch)
}

/// One question to `to`'s own surface, asked from `from`'s endpoint.
async fn own_call(from: &Shared, to: Peer, method: &str, path: &str, body: Option<&[u8]>) -> (u16, Value) {
    let ep = from.runtime().unwrap().ep.clone();
    let tunnel = Tunnel::new(ep, to);
    let task = tokio::spawn(tunnel.clone().run());
    until("the two are connected", || tunnel.status().connected).await;
    let mut s = tunnel.open().await.unwrap();
    sb_link::tunnel::write_header(&mut s, Target::Own).await.unwrap();
    let a = sb_link::http1::ask(&mut s, method, path, body, 64 * 1024).await.unwrap();
    tunnel.close();
    task.abort();
    (a.status, a.json().unwrap_or(Value::Null))
}

struct Three {
    hd: PathBuf,
    td: PathBuf,
    home: Arc<Shared>,
    home_parts: Arc<FakeParts>,
    tower: Arc<Shared>,
    tower_parts: Arc<FakeParts>,
    laptop: Arc<Shared>,
    id: DeviceId,
    tower_id: DeviceId,
    hub: SocketAddr,
    server: SocketAddr,
    binds: (SocketAddr, SocketAddr),
}

// Each fixture starts several link endpoints. On macOS keep different homes from
// overlapping in the same process, including the previous runtime's teardown.
// Called on the test thread only. Workers within a test still run in parallel.
#[cfg(target_os = "macos")]
fn reserve_home_runtime() {
    static HOME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    thread_local! {
        static HELD: std::sync::MutexGuard<'static, ()> = HOME.lock().unwrap_or_else(|e| e.into_inner());
    }
    HELD.with(|_| {});
}

/// A home computer with something to lose, a tower that could take over, and a laptop that only watches.
async fn three() -> Three {
    #[cfg(target_os = "macos")]
    reserve_home_runtime();
    let (_fake, hub) = fake_hub().await;
    let server = fake_server("hello from home").await;
    let (hd, td, ld) = (scratch("home"), scratch("tower"), scratch("laptop"));
    let binds = (free_port().await, free_port().await);
    linked(&hd, "homebox");
    keys_on(&hd);
    std::fs::write(hd.join("data.txt"), "everything the home computer knows").unwrap();
    let (home, home_parts) = able(&hd, hub, server, binds.0).await;
    home.tick().await;
    let (_, v) = control(&home, "POST", "/pair/new", Some(json!({}))).await;
    let (tower, tower_parts) = able(&td, hub, server, binds.1).await;
    tower.join(v["link"].as_str().unwrap(), Some("Tower".into()), home.addrs(), false).await.unwrap();
    let (_, v) = control(&home, "POST", "/pair/new", Some(json!({}))).await;
    // (a port of its own, as port.rs keeps one: an endpoint that is made again is found where it was)
    let laptop = computer_at(&ld, hub, server, free_port().await).await;
    laptop.join(v["link"].as_str().unwrap(), Some("Laptop".into()), home.addrs(), false).await.unwrap();
    tower.tick().await;
    laptop.tick().await;
    until("both reach home", || reaches_home(&tower) && reaches_home(&laptop)).await;
    until("home sees both", || home.devices().unwrap().iter().all(|d| d.path.is_some())).await;
    home.publish_now().await;
    let now = home.roster().unwrap();
    assert_eq!((now.body.epoch, now.body.devices.len()), (1, 3));
    let seq = now.body.seq;
    let pull = |m: Arc<Shared>| async move {
        for _ in 0..50 {
            if m.pull_now().await.is_ok() && seq_of(&m) == seq {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(seq_of(&m), seq);
    };
    tokio::join!(pull(tower.clone()), pull(laptop.clone()));
    // (the list every computer holds says where the tower is: that is how the laptop finds the home computer
    // again once it has moved there, in a lab with no relay)
    assert!(!now.device(&tower.status().unwrap().id).unwrap().addrs.is_empty());
    let (id, tower_id) = (home.status().unwrap().id, tower.status().unwrap().id);
    Three { hd, td, home, home_parts, tower, tower_parts, laptop, id, tower_id, hub, server, binds }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_home_computer_moves_to_another_computer_and_back_and_the_others_follow() {
    let t = three().await;
    std::fs::write(t.hd.join("backup.key"), "what seals this home computer's backups").unwrap();
    let (status, v) = ask_long(&t.home, "/home/move", json!({"to": t.tower_id.to_string()})).await;
    assert_eq!((status, v["state"].as_str(), v["retired"].as_bool()), (200, Some("done"), Some(false)), "{v}");
    assert!(!t.hd.join("backup.key").exists(), "what seals the backups does not stay on the old computer");
    assert_eq!(v["home"]["id"], t.id.to_string(), "the home computer is who it was");

    // the computer that was home: stopped its server, holds a new key of its own, and has a home now
    assert_eq!(*t.home_parts.said.lock().unwrap(), ["stop"]);
    let new_id = key_id(&t.hd).unwrap();
    assert_ne!(new_id, t.id, "the home's key is not on the old computer any more");
    assert!(!t.hd.join("device.key.next").exists() && !t.hd.join("home-move.json").exists());
    assert_eq!(note_why(&t.hd).as_deref(), Some("moved"));
    let cfg = crate::load_raw(&t.hd.join("node.json")).unwrap();
    assert_eq!((cfg.home.as_ref().map(|h| h.id), cfg.hub.as_str(), cfg.machine.as_str()), (Some(t.id), "", "homebox"));

    // the computer that took over: the key, the state, and its server started
    assert_eq!(key_id(&t.td), Some(t.id));
    assert_eq!(std::fs::read_to_string(t.td.join("data.txt")).unwrap(), "everything the home computer knows");
    assert!(!t.td.join("device.key.home").exists() && !t.td.join("home-arrive.json").exists());
    looking("the tower answers as home", &[&t.tower], || is_home(&t.tower)).await;
    until("its server was started", || *t.tower_parts.said.lock().unwrap() == ["start"]).await;
    let cfg = crate::load_raw(&t.td.join("node.json")).unwrap();
    assert!(cfg.home.is_none() && cfg.hub == t.hub.to_string());

    // the list: a higher epoch, the old home computer on it under its machine name, the tower's old key gone
    until("the list is signed with a higher epoch", || epoch_of(&t.tower) == 2).await;
    let list = t.tower.roster().unwrap();
    assert!(list.device(&t.tower_id).is_none(), "the key the tower had is on no list");
    assert_eq!(list.device(&new_id).and_then(|d| d.machine.clone()).as_deref(), Some("homebox"));
    assert_eq!(list.body.devices.len(), 3);

    // the laptop was told nothing: it finds the home computer where the tower was, and takes the new list
    looking("the laptop follows", &[&t.laptop, &t.home], || reaches_home(&t.laptop) && epoch_of(&t.laptop) == 2).await;
    looking("the old home computer is one of its computers", &[&t.home], || reaches_home(&t.home)).await;
    assert_eq!(t.home.status().unwrap().role, "member");
    until("the old home computer wipes the key it kept", || !t.hd.join("device.key.kept").exists()).await;
    until("home sees both", || t.tower.devices().unwrap().iter().all(|d| d.path.is_some())).await;

    // and back again
    t.tower.publish_now().await;
    let (status, v) = ask_long(&t.tower, "/home/move", json!({"to": new_id.to_string()})).await;
    assert_eq!((status, v["state"].as_str()), (200, Some("done")), "{v}");
    assert_eq!(key_id(&t.hd), Some(t.id));
    assert_eq!(note_why(&t.hd), None, "it is the home computer again, so the note is gone");
    assert_eq!(note_why(&t.td).as_deref(), Some("moved"));
    looking("the first computer answers as home again", &[&t.home], || is_home(&t.home) && epoch_of(&t.home) == 3)
        .await;
    looking("the others follow again", &[&t.laptop, &t.tower], || {
        reaches_home(&t.laptop) && reaches_home(&t.tower) && epoch_of(&t.laptop) == 3
    })
    .await;
    assert_eq!(std::fs::read_to_string(t.hd.join("data.txt")).unwrap(), "everything the home computer knows");
    for k in [&t.home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_move_that_stops_after_stepping_down_leaves_nobody_home_and_resume_finishes_it() {
    let t = three().await;
    *t.home.kit.stop_at.lock().unwrap() = Some("stepped_down");
    let (status, v) = ask_long(&t.home, "/home/move", json!({"to": t.tower_id.to_string()})).await;
    assert_eq!((status, v["kind"].as_str()), (409, Some("stopped")), "{v}");

    // nobody is home: the old one says so and holds the key; the other holds the state, staged, and no key
    assert_eq!(note_why(&t.hd).as_deref(), Some("moving"));
    assert_eq!(key_id(&t.hd), Some(t.id));
    let (status, v) = control(&t.home, "GET", "/status", None).await;
    assert_eq!((status, v["kind"].as_str()), (503, Some("stood_down")), "{v}");
    assert!(v["error"].as_str().unwrap().contains("home move --resume"), "{v}");
    assert_eq!(t.home.role(), Role::Off);
    assert_eq!(key_id(&t.td), Some(t.tower_id));
    assert!(t.td.join(".home-staging/note").exists() && !t.td.join("data.txt").exists());
    assert_eq!(t.tower.status().unwrap().role, "member");
    assert!(t.tower_parts.said.lock().unwrap().is_empty());

    // still nobody at the next looks, pairing is held back, and no second move starts
    let home = t.home;
    home.tick().await;
    home.tick().await;
    assert!(home.status().is_err() && home.role() == Role::Off);
    let (status, v) = control(&home, "POST", "/pair/new", Some(json!({}))).await;
    assert_eq!((status, v["kind"].as_str()), (409, Some("moving")), "{v}");
    let (status, v) = ask_long(&home, "/home/move", json!({"to": t.tower_id.to_string()})).await;
    assert_eq!((status, v["kind"].as_str()), (409, Some("unfinished")), "{v}");
    let (_, v) = control(&home, "GET", "/home/status", None).await;
    assert_eq!((v["move"]["state"].as_str(), v["role"].as_str()), (Some("stepped_down"), Some("off")), "{v}");

    // --resume finishes it
    let (status, v) = ask_long(&home, "/home/move", json!({"resume": true})).await;
    assert_eq!((status, v["state"].as_str()), (200, Some("done")), "{v}");
    assert_eq!(key_id(&t.td), Some(t.id));
    assert_ne!(key_id(&t.hd), Some(t.id));
    looking("the tower answers as home", &[&t.tower], || is_home(&t.tower)).await;
    looking("the old home computer is one of its computers", &[&home], || reaches_home(&home)).await;
    let (status, v) = control(&t.tower, "POST", "/pair/new", Some(json!({}))).await;
    assert_eq!(status, 200, "pairing works again, at the new home computer: {v}");
    for k in [&home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_move_that_stops_before_stepping_down_is_called_off_and_one_after_it_is_undone() {
    let t = three().await;
    // stopped after packing: nothing has changed anywhere, and --undo says so
    *t.home.kit.stop_at.lock().unwrap() = Some("packed");
    let (status, v) = ask_long(&t.home, "/home/move", json!({"to": t.tower_id.to_string()})).await;
    assert_eq!((status, v["kind"].as_str()), (409, Some("stopped")), "{v}");
    assert!(is_home(&t.home) && note_why(&t.hd).is_none());
    let (status, v) = ask_long(&t.home, "/home/move", json!({"undo": true})).await;
    assert_eq!((status, v["state"].as_str()), (200, Some("undone")), "{v}");
    assert!(!t.hd.join("home-move.json").exists());
    assert_eq!(*t.home_parts.said.lock().unwrap(), ["stop", "start"]);

    // stopped after stepping down: --undo puts the home computer back, and the other throws the state away
    *t.home.kit.stop_at.lock().unwrap() = Some("stepped_down");
    let (status, _) = ask_long(&t.home, "/home/move", json!({"to": t.tower_id.to_string()})).await;
    assert_eq!(status, 409);
    assert!(t.td.join(".home-staging/note").exists());
    *t.home.kit.stop_at.lock().unwrap() = None;
    let (status, v) = ask_long(&t.home, "/home/move", json!({"undo": true})).await;
    assert_eq!((status, v["state"].as_str(), v["told"].as_bool()), (200, Some("undone"), Some(true)), "{v}");
    assert!(!t.td.join(".home-staging").exists(), "the tower threw away what it was sent");
    assert_eq!((note_why(&t.hd), key_id(&t.hd)), (None, Some(t.id)));
    assert!(!t.hd.join("device.key.next").exists());
    looking("it answers as home again", &[&t.home, &t.tower, &t.laptop], || {
        is_home(&t.home) && reaches_home(&t.tower) && reaches_home(&t.laptop)
    })
    .await;
    assert_eq!(epoch_of(&t.home), 1, "nothing moved, so the epoch is what it was");
    for k in [&t.home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn when_the_answer_to_the_commit_is_lost_undo_is_refused_and_resume_finds_out() {
    let t = three().await;
    *t.home.kit.stop_at.lock().unwrap() = Some("committed");
    let (status, v) = ask_long(&t.home, "/home/move", json!({"to": t.tower_id.to_string()})).await;
    assert_eq!((status, v["kind"].as_str()), (409, Some("stopped")), "{v}");
    looking("the tower answers as home", &[&t.tower], || is_home(&t.tower)).await;
    assert_eq!((key_id(&t.td), key_id(&t.hd)), (Some(t.id), Some(t.id)), "the old one does not know yet");
    assert!(t.home.status().is_err(), "but it stepped down before it sent the key, so there is one home computer");
    *t.home.kit.stop_at.lock().unwrap() = None;

    // calling it off now would make two home computers: refused, nothing changed. (The tower
    // proves that it is home: it answers as the home and names this very move. Without that it is "unsure".)
    let (status, v) = ask_long(&t.home, "/home/move", json!({"undo": true})).await;
    assert_eq!((status, v["kind"].as_str()), (409, Some("committed")), "{v}");
    assert_eq!(note_why(&t.hd).as_deref(), Some("moving"));
    t.home.tick().await;
    assert!(t.home.status().is_err());

    // --resume asks who answers as home, and finishes here
    let (status, v) = ask_long(&t.home, "/home/move", json!({"resume": true})).await;
    assert_eq!((status, v["state"].as_str()), (200, Some("done")), "{v}");
    assert_ne!(key_id(&t.hd), Some(t.id));
    looking("the old home computer is one of its computers", &[&t.home], || reaches_home(&t.home)).await;
    let (status, v) = ask_long(&t.home, "/home/move", json!({"undo": true})).await;
    assert_eq!((status, v["kind"].as_str()), (409, Some("nothing")), "{v}");
    for k in [&t.home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_its_home_computer_can_ask_a_computer_to_take_over_and_only_with_the_right_things() {
    let t = three().await;
    let tower = Peer { id: t.tower_id, relay: None, addrs: vec![t.binds.1] };
    let key = hex_of(DeviceKey::generate().secret_bytes());
    let commit =
        json!({"staged": "0".repeat(64), "epoch": 1, "key": key, "old": {"id": null, "name": "x"}}).to_string();

    // another paired computer: refused whatever it asks, and nothing is looked at
    for (method, path, body) in [
        ("GET", "/own/v1/home/status".to_string(), None),
        ("POST", format!("/own/v1/home/receive?sha256={}", "0".repeat(64)), Some(b"{}".as_slice())),
        ("POST", "/own/v1/home/commit".to_string(), Some(commit.as_bytes())),
        ("POST", "/own/v1/home/discard".to_string(), Some(b"{}".as_slice())),
    ] {
        let (status, v) = own_call(&t.laptop, tower.clone(), method, &path, body).await;
        assert_eq!((status, v["kind"].as_str()), (403, Some("not_home")), "{path}: {v}");
    }
    let (_, v) = own_call(&t.laptop, tower.clone(), "GET", "/own/v1/hello", None).await;
    assert_eq!(v["can_host"], true, "{v}");

    // the home computer itself: a file that is not what it says is not staged, a key that is not the home's is
    // not taken, and a commit of something that is not staged changes nothing
    let (status, v) = own_call(&t.home, tower.clone(), "GET", "/own/v1/home/status", None).await;
    assert_eq!((status, v["state"].as_str(), v["can_host"].as_bool()), (200, Some("idle"), Some(true)), "{v}");
    let path = format!("/own/v1/home/receive?sha256={}", "0".repeat(64));
    let (status, v) = own_call(&t.home, tower.clone(), "POST", &path, Some(b"{}")).await;
    assert_eq!((status, v["kind"].as_str()), (409, Some("damaged")), "{v}");
    let (status, v) = own_call(&t.home, tower.clone(), "POST", "/own/v1/home/commit", Some(commit.as_bytes())).await;
    assert_eq!((status, v["kind"].as_str()), (403, Some("bad_key")), "{v}");
    let mine = hex_of(DeviceKey::load(&t.hd.join("device.key")).unwrap().unwrap().0.secret_bytes());
    let commit = json!({"staged": "0".repeat(64), "epoch": 1, "key": mine, "old": {"id": null}}).to_string();
    let (status, v) = own_call(&t.home, tower.clone(), "POST", "/own/v1/home/commit", Some(commit.as_bytes())).await;
    assert_eq!((status, v["kind"].as_str()), (409, Some("nothing")), "{v}");
    assert_eq!(key_id(&t.td), Some(t.tower_id));
    assert!(!t.td.join(".home-staging").exists() && !t.td.join("home-arrive.json").exists());
    assert!(!t.td.join("device.key.home").exists() && !t.td.join("home-incoming/state.tar").exists());
    assert_eq!(t.tower.status().unwrap().role, "member");

    // a computer without the parts a home computer needs is not moved to, and nothing is stopped for it
    let laptop_id = t.laptop.status().unwrap().id;
    let (status, v) = ask_long(&t.home, "/home/move", json!({"to": laptop_id.to_string()})).await;
    assert_eq!((status, v["kind"].as_str()), (409, Some("no_parts")), "{v}");
    assert!(v["error"].as_str().unwrap().contains("--standby"), "{v}");
    let (status, v) = ask_long(&t.home, "/home/move", json!({"to": DeviceKey::generate().id().to_string()})).await;
    assert_eq!((status, v["kind"].as_str()), (409, Some("not_found")), "{v}");
    assert!(t.home_parts.said.lock().unwrap().is_empty() && is_home(&t.home) && !t.hd.join("home-move.json").exists());
    let (status, v) = ask_long(&t.tower, "/home/move", json!({"to": laptop_id.to_string()})).await;
    assert_eq!((status, v["kind"].as_str()), (409, Some("not_home")), "{v}");
    for k in [&t.home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

/// Asks for a move and hangs up as soon as the move has got to `step`, as a closed terminal does.
async fn ask_and_hang_up(k: &Arc<Shared>, dir: &Path, body: Value, step: &'static str) {
    *k.kit.hold_at.lock().unwrap() = Some(step);
    let at = k.ports.control.to_string();
    let asking =
        tokio::spawn(
            async move { crate::http_json(&at, "POST", "/home/move", Some(&body), Duration::from_secs(90)).await },
        );
    let written = |step: &str| {
        let text = std::fs::read(dir.join("home-move.json")).unwrap_or_default();
        serde_json::from_slice::<Value>(&text).is_ok_and(|v| v["state"] == step)
    };
    until(step, || written(step)).await;
    asking.abort();
    let _ = asking.await;
    tokio::time::sleep(Duration::from_millis(200)).await; // (the helper sees the closed connection)
    let (_, v) = control(k, "GET", "/home/status", None).await;
    assert_eq!((v["running"]["what"].as_str(), v["move"]["state"].as_str()), (Some("move"), Some(step)), "{v}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_move_goes_on_when_the_command_that_asked_for_it_is_closed_at_any_step() {
    // there and back again, three times: once for each step
    let t = three().await;
    let (a, b) = ((&t.home, &t.hd), (&t.tower, &t.td));
    let steps = ["packing", "packed", "sent", "stepped_down", "committing", "committed"];
    for (i, step) in steps.into_iter().enumerate() {
        let ((from, dir), (to, to_dir)) = if i % 2 == 0 { (a, b) } else { (b, a) };
        let body = json!({"to": key_id(to_dir).unwrap().to_string()});
        ask_and_hang_up(from, dir, body.clone(), step).await;
        // another move is not started over it, and asking the same thing again watches the running one
        let other = json!({"to": DeviceKey::generate().id().to_string()});
        let (status, v) = ask_long(from, "/home/move", other).await;
        assert_eq!((status, v["kind"].as_str()), (409, Some("busy")), "{step}: {v}");
        let (k, again) = (from.clone(), body);
        let again = tokio::spawn(async move { ask_long(&k, "/home/move", again).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        *from.kit.hold_at.lock().unwrap() = None;
        let (status, v) = again.await.unwrap();
        assert_eq!((status, v["state"].as_str()), (200, Some("done")), "{step}: {v}");
        assert_eq!(key_id(to_dir), Some(t.id), "{step}");
        assert_ne!(key_id(dir), Some(t.id), "{step}: never two");
        looking("the other one answers as home", &[to, from], || is_home(to) && reaches_home(from)).await;
        until("home sees it", || to.devices().unwrap().iter().any(|d| Some(d.id) == key_id(dir) && d.path.is_some()))
            .await;
        to.publish_now().await;
    }
    for k in [&t.home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_save_that_fails_before_the_key_goes_out_puts_the_home_computer_back() {
    let t = three().await;
    let body = json!({"to": t.tower_id.to_string()});
    for (i, step) in ["packed", "sent", "device.key.next", "home-stepdown.json", "stepped_down", "committing"]
        .into_iter()
        .enumerate()
    {
        *t.home.kit.full_at.lock().unwrap() = Some(step);
        let (status, v) = ask_long(&t.home, "/home/move", body.clone()).await;
        assert_eq!(status, 409, "{step}: {v}");
        assert!(v["error"].as_str().unwrap().ends_with("The move was called off, and nothing was changed."), "{v}");
        let said = t.home_parts.said.lock().unwrap().clone();
        assert_eq!(said, ["stop", "start"].repeat(i + 1), "{step}: the server and the hub run again");
        assert!(!t.hd.join("home-move.json").exists() && !t.hd.join("device.key.next").exists(), "{step}");
        assert!(!t.hd.join("home-outgoing").exists(), "{step}");
        assert_eq!((note_why(&t.hd), key_id(&t.hd)), (None, Some(t.id)), "{step}");
        assert_eq!(key_id(&t.td), Some(t.tower_id), "{step}: the key never left");
        looking("it answers as home", &[&t.home, &t.tower], || is_home(&t.home) && reaches_home(&t.tower)).await;
        until("home sees the tower", || {
            t.home.devices().unwrap().iter().any(|d| d.id == t.tower_id && d.path.is_some())
        })
        .await;
        let (status, v) = control(&t.home, "POST", "/pair/new", Some(json!({}))).await;
        assert_eq!(status, 200, "{step}: pairing works again: {v}");
    }
    // the first of all: nothing was stopped for it
    *t.home.kit.full_at.lock().unwrap() = Some("packing");
    let (status, v) = ask_long(&t.home, "/home/move", body.clone()).await;
    assert_eq!((status, v["kind"].as_str()), (409, Some("save")), "{v}");
    assert_eq!(t.home_parts.said.lock().unwrap().len(), 12);
    // and with room on the disk it moves
    *t.home.kit.full_at.lock().unwrap() = None;
    let (status, v) = ask_long(&t.home, "/home/move", body).await;
    assert_eq!((status, v["state"].as_str()), (200, Some("done")), "{v}");
    for k in [&t.home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_helper_that_was_stopped_in_a_move_finishes_it_or_calls_it_off_when_it_starts() {
    for (step, moved) in [("packed", false), ("stepped_down", true), ("committing", true), ("committed", true)] {
        let t = three().await;
        *t.home.kit.stop_at.lock().unwrap() = Some(step);
        let (status, v) = ask_long(&t.home, "/home/move", json!({"to": t.tower_id.to_string()})).await;
        assert_eq!((status, v["ok"].as_bool()), (409, Some(false)), "{step}: {v}");
        t.home.shutdown().await;
        // (nobody types anything from here on)
        let (home, parts) = able(&t.hd, t.hub, t.server, t.binds.0).await;
        if moved {
            looking("the move is finished", &[&home, &t.tower], || {
                is_home(&t.tower) && reaches_home(&home) && !t.hd.join("home-move.json").exists()
            })
            .await;
            assert_eq!(key_id(&t.td), Some(t.id), "{step}");
            assert_ne!(key_id(&t.hd), Some(t.id), "{step}: never two");
            assert!(parts.said.lock().unwrap().is_empty(), "{step}: the server here stays stopped");
        } else {
            looking("the move is called off", &[&home, &t.tower], || {
                is_home(&home) && reaches_home(&t.tower) && !t.hd.join("home-move.json").exists()
            })
            .await;
            assert_eq!(*parts.said.lock().unwrap(), ["start"], "{step}: the server runs again");
            until("it says so", || {
                home.home_status()["failed"]["error"].as_str().is_some_and(|w| w.contains("called off"))
            })
            .await;
            assert_eq!((key_id(&t.hd), key_id(&t.td)), (Some(t.id), Some(t.tower_id)), "{step}");
        }
        for k in [&home, &t.tower, &t.laptop] {
            k.shutdown().await;
        }
    }
}

/// Never finishes starting, or stopping, the server: for a helper that is stopped while it waits for that.
struct Never(&'static str, Arc<AtomicBool>);

impl Parts for Never {
    fn present(&self) -> bool {
        true
    }
    fn run<'a>(&'a self, verb: &'a str) -> Fut<'a, Result<(), String>> {
        Box::pin(async move {
            if verb == self.0 {
                self.1.store(true, std::sync::atomic::Ordering::SeqCst);
                std::future::pending::<()>().await;
            }
            Ok(())
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_undo_that_is_cut_off_while_the_server_starts_is_finished_and_the_key_stays() {
    let t = three().await;
    t.home.shutdown().await;
    let folders = Folders { config: t.hd.clone(), state: t.hd.clone() };
    let entered = Arc::new(AtomicBool::new(false));
    let kit = Kit::with(folders, Arc::new(FakeMover::default()), Arc::new(Never("start", entered.clone())));
    let one = computer_at(&t.hd, t.hub, t.server, t.binds.0).await.with_kit(kit);
    looking("home", &[&one, &t.tower], || is_home(&one) && reaches_home(&t.tower)).await;
    *one.kit.stop_at.lock().unwrap() = Some("stepped_down");
    let r = one.home_move(home::MoveAsk::To { id: t.tower_id, retire: false }).await;
    assert_eq!(r.unwrap_err().kind, "stopped");
    let k = one.clone();
    let undo = tokio::spawn(async move { k.home_move(home::MoveAsk::Undo).await });
    until("the note is gone", || note_why(&t.hd).is_none()).await;
    until("starting", || entered.load(std::sync::atomic::Ordering::SeqCst)).await;
    undo.abort();
    assert!(undo.await.unwrap_err().is_cancelled());
    one.shutdown().await;
    // (the lock of a process that ended is gone with it)
    std::fs::remove_file(t.hd.join("home-change.lock")).unwrap();
    // (stands in for a relay, through which this computer can reach itself by the home's id)
    let path = t.hd.join("home-move.json");
    let mut j: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    j["target"]["addrs"].as_array_mut().unwrap().push(json!(t.binds.0.to_string()));
    std::fs::write(&path, serde_json::to_vec(&j).unwrap()).unwrap();
    let (home, parts) = able(&t.hd, t.hub, t.server, t.binds.0).await;
    looking("the undo is finished", &[&home, &t.tower], || is_home(&home) && reaches_home(&t.tower) && !path.exists())
        .await;
    assert_eq!((key_id(&t.hd), key_id(&t.td)), (Some(t.id), Some(t.tower_id)));
    assert_eq!((note_why(&t.hd), parts.said.lock().unwrap().join(" ").as_str()), (None, "start"));
    for k in [&home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_undo_right_after_a_lost_answer_never_makes_two_home_computers() {
    let t = three().await;
    *t.home.kit.stop_at.lock().unwrap() = Some("committed");
    let r = t.home.home_move(home::MoveAsk::To { id: t.tower_id, retire: false }).await;
    assert_eq!(r.unwrap_err().kind, "stopped");
    *t.home.kit.stop_at.lock().unwrap() = None;
    let r = t.home.home_move(home::MoveAsk::Undo).await;
    assert!(r.is_err(), "the tower has taken over: {r:?}");
    let end = std::time::Instant::now() + Duration::from_secs(90);
    while t.home.home_move(home::MoveAsk::Resume).await.is_err() {
        assert!(!(is_home(&t.home) && is_home(&t.tower)), "two home computers");
        assert!(std::time::Instant::now() < end, "never finished");
        t.home.tick().await;
        t.tower.tick().await;
    }
    looking("the old home computer is one of its computers", &[&t.home], || reaches_home(&t.home)).await;
    assert!(is_home(&t.tower) && key_id(&t.td) == Some(t.id) && key_id(&t.hd) != Some(t.id));
    for k in [&t.home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_that_arrives_after_the_move_was_undone_is_not_taken() {
    let t = three().await;
    *t.home.kit.stop_at.lock().unwrap() = Some("committing");
    let r = t.home.home_move(home::MoveAsk::To { id: t.tower_id, retire: false }).await;
    assert_eq!(r.unwrap_err().kind, "stopped");
    let j: Value = serde_json::from_slice(&std::fs::read(t.hd.join("home-move.json")).unwrap()).unwrap();
    let r = t.home.home_move(home::MoveAsk::Undo).await.unwrap();
    assert_eq!((r["state"].as_str(), r["told"].as_bool()), (Some("undone"), Some(true)));
    looking("home again", &[&t.home, &t.tower], || is_home(&t.home) && reaches_home(&t.tower)).await;
    let key = hex_of(DeviceKey::load(&t.hd.join("device.key")).unwrap().unwrap().0.secret_bytes());
    let late = json!({"staged": j["sha256"], "epoch": 1, "key": key, "old": {"id": null}, "move": j["move_id"]});
    let tower = Peer { id: t.tower_id, relay: None, addrs: vec![t.binds.1] };
    let (status, v) = own_call(&t.home, tower, "POST", "/own/v1/home/commit", Some(late.to_string().as_bytes())).await;
    assert_eq!((status, v["kind"].as_str()), (409, Some("nothing")), "{v}");
    assert_eq!(key_id(&t.td), Some(t.tower_id));
    for k in [&t.home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_key_is_kept_until_the_new_home_computer_answers_as_home() {
    for retire in [false, true] {
        let t = three().await;
        *t.home.kit.stop_at.lock().unwrap() = Some("committed");
        let r = t.home.home_move(home::MoveAsk::To { id: t.tower_id, retire }).await;
        assert_eq!(r.unwrap_err().kind, "stopped");
        *t.home.kit.stop_at.lock().unwrap() = None;
        // the new home computer took over and is gone: nothing says that it works, so the key stays
        looking("the tower answers as home", &[&t.tower], || is_home(&t.tower)).await;
        t.tower.shutdown().await;
        // The peer stays down for both calls. Still open real tunnels and require the refusal.
        t.home.kit.short_probes.store(true, Ordering::SeqCst);
        let r = t.home.home_move(home::MoveAsk::Undo).await;
        assert_eq!(r.unwrap_err().kind, "unsure", "nobody proved anything");
        assert!(t.home.home_move(home::MoveAsk::Resume).await.is_err());
        assert_eq!(key_id(&t.hd), Some(t.id), "{retire}");
        t.home.kit.short_probes.store(false, Ordering::SeqCst);
        // it is back
        let (tower, _parts) = able(&t.td, t.hub, t.server, t.binds.1).await;
        looking("it is home again", &[&tower], || is_home(&tower)).await;
        t.home.home_move(home::MoveAsk::Resume).await.unwrap();
        if retire {
            assert_eq!(key_id(&t.hd), None, "a retired computer keeps no key");
            let old = ["device.key.bak", "device.key.next", "device.key.kept", "home-move.json"];
            assert!(old.iter().all(|f| !t.hd.join(f).exists()));
            assert_eq!(tower.devices().unwrap().len(), 1, "only the laptop is on the list");
        } else {
            looking("it follows and wipes the key", &[&t.home], || {
                reaches_home(&t.home) && !t.hd.join("device.key.kept").exists()
            })
            .await;
            assert_ne!(key_id(&t.hd), Some(t.id));
        }
        for k in [&t.home, &tower, &t.laptop] {
            k.shutdown().await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_helper_that_waited_for_another_one_looks_after_the_move_when_that_one_leaves() {
    let t = three().await;
    *t.home.kit.stop_at.lock().unwrap() = Some("packed");
    let r = t.home.home_move(home::MoveAsk::To { id: t.tower_id, retire: false }).await;
    assert_eq!(r.unwrap_err().kind, "stopped");
    let (new, parts) = able(&t.hd, t.hub, t.server, t.binds.0).await;
    new.tick().await;
    assert!(new.held_elsewhere() && t.hd.join("home-move.json").exists());
    t.home.shutdown().await;
    looking("the move is called off", &[&new], || is_home(&new) && !t.hd.join("home-move.json").exists()).await;
    assert_eq!(*parts.said.lock().unwrap(), ["start"]);
    for k in [&new, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_helper_that_waits_for_the_key_looks_after_a_move_once_it_has_it() {
    // As after an update on Windows: the new helper starts while the old one still runs.
    for (step, moved) in [("packed", false), ("stepped_down", true)] {
        let t = three().await;
        *t.home.kit.stop_at.lock().unwrap() = Some(step);
        let (status, _) = ask_long(&t.home, "/home/move", json!({"to": t.tower_id.to_string()})).await;
        assert_eq!(status, 409);
        let (home, _parts) = able(&t.hd, t.hub, t.server, t.binds.0).await;
        for _ in 0..10 {
            t.home.tick().await;
            home.tick().await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(t.hd.join("home-move.json").exists(), "{step}: the move is the other helper's");
        t.home.shutdown().await;
        looking("the move is finished or called off", &[&home, &t.tower], || {
            !t.hd.join("home-move.json").exists() && is_home(if moved { &t.tower } else { &home })
        })
        .await;
        assert_eq!(key_id(if moved { &t.td } else { &t.hd }), Some(t.id), "{step}");
        for k in [&home, &t.tower, &t.laptop] {
            k.shutdown().await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_helper_that_starts_with_the_other_computer_gone_is_the_home_computer_again_if_its_key_never_left() {
    let t = three().await;
    *t.home.kit.stop_at.lock().unwrap() = Some("stepped_down");
    let (status, _) = ask_long(&t.home, "/home/move", json!({"to": t.tower_id.to_string()})).await;
    assert_eq!(status, 409);
    t.home.shutdown().await;
    t.tower.shutdown().await;
    let (home, parts) = able(&t.hd, t.hub, t.server, t.binds.0).await;
    home.kit.short_probes.store(true, Ordering::SeqCst);
    looking("it is home again", &[&home], || is_home(&home) && !t.hd.join("home-move.json").exists()).await;
    assert_eq!(*parts.said.lock().unwrap(), ["start"]);
    assert_eq!((note_why(&t.hd), key_id(&t.hd)), (None, Some(t.id)));
    // `home status` says what became of the move, since nobody was watching
    let (_, v) = control(&home, "GET", "/home/status", None).await;
    assert!(v["failed"]["error"].as_str().unwrap().contains("called off"), "{v}");
    for k in [&home, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_backup_goes_on_without_its_command_and_its_recovery_code_is_not_lost() {
    #[cfg(target_os = "macos")]
    reserve_home_runtime();
    let (_hub, hub) = fake_hub().await;
    let server = fake_server("home").await;
    let hd = scratch("home");
    linked(&hd, "homebox");
    keys_on(&hd);
    let (home, _parts) = able(&hd, hub, server, free_port().await).await;
    home.tick().await;
    let (to, at) = (hd.join("first.sbk"), home.ports.control.to_string());
    let body = json!({"to": to});
    let asking = tokio::spawn(async move {
        crate::http_json(&at, "POST", "/home/backup", Some(&body), Duration::from_secs(90)).await
    });
    // (making the code is slow on purpose, so there is time to hang up)
    until("it runs", || home.home_status()["running"]["what"] == "backup").await;
    asking.abort();
    let _ = asking.await;
    until("it ends", || home.home_status()["running"].is_null()).await;
    assert!(to.exists() && !hd.join("home-outgoing").exists());
    assert_eq!(home.home_status()["backup"]["code_waits"], true);
    let (status, v) = ask_long(&home, "/home/backup", json!({"to": hd.join("second.sbk")})).await;
    let code = v["code"].as_str().unwrap().to_string();
    assert_eq!((status, home.home_status()["backup"]["code_waits"].as_bool()), (200, Some(false)), "{v}");
    let (_, v) = ask_long(&home, "/home/backup", json!({"to": hd.join("third.sbk")})).await;
    assert!(v["code"].is_null(), "shown once");
    // it opens the first one, on another computer
    let nd = scratch("new");
    let (new, _parts) = able(&nd, hub, server, free_port().await).await;
    new.tick().await;
    new.home_restore(&to, &code).await.unwrap();
    assert_eq!(key_id(&nd), key_id(&hd));
    home.shutdown().await;
    new.shutdown().await;
}

fn hex_of(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The same list as `k` holds, signed again by the key in `dir` with a higher epoch: what another holder of the
/// home computer's key would sign.
fn a_newer_list(k: &Shared, dir: &Path) -> Envelope {
    let key = DeviceKey::load(&dir.join("device.key")).unwrap().unwrap().0;
    let held = k.roster().unwrap();
    let body = Body { epoch: held.body.epoch + 1, at: held.body.at + 1, ..held.body.clone() };
    roster::sign(&key, body).unwrap().envelope
}

/// The computer that signed this list answers as home, and shows it to `k` itself.
fn answers_as_home(k: &Arc<Shared>, e: &Envelope) {
    k.home_shown(json!({"v": e.v, "body": e.body, "sig": e.sig, "as_home": true}).to_string().as_bytes());
}

fn claimed(k: &Shared) -> bool {
    k.home_status()["claimed"]["line"] == home::CLAIMED
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_home_computer_that_was_replaced_stands_down_once_the_new_one_answers_and_not_for_its_list() {
    let t = three().await;
    // somewhere else, the home computer's key signed a list with a higher epoch, and the laptop holds it
    let newer = a_newer_list(&t.home, &t.hd);
    t.home.shutdown().await;
    assert_eq!(t.laptop.node_roster(&json!({"roster": newer}))["took"], true);
    assert_eq!(epoch_of(&t.laptop), 2);

    // the old home computer starts again, as a disk put back from a backup would
    let (home, parts) = able(&t.hd, t.hub, t.server, t.binds.0).await;
    home.tick().await;
    // (it is looked at too: a port just let go of is not always there to take again at once, on Windows)
    looking("it hears of the other home", &[&home, &t.laptop], || claimed(&home)).await;
    assert!(is_home(&home) && note_why(&t.hd).is_none(), "nobody has reached that one");
    answers_as_home(&home, &newer);
    assert_eq!(note_why(&t.hd).as_deref(), Some("superseded"));
    home.tick().await;
    assert!(home.status().is_err() && home.role() == Role::Off, "keys are on in its settings, and it is not home");
    let (status, v) = control(&home, "GET", "/status", None).await;
    assert_eq!((status, v["kind"].as_str()), (503, Some("stood_down")), "{v}");
    assert!(v["error"].as_str().unwrap().contains("Another computer answers as the home computer now"), "{v}");
    until("its server was stopped", || *parts.said.lock().unwrap() == ["stop"]).await;
    assert_eq!(key_id(&t.hd), Some(t.id));
    // it never pairs with the key it held as home
    let (status, v) = control(&home, "POST", "/pair/join", Some(json!({"input": "sb1:nonsense"}))).await;
    assert_eq!(status, 400, "{v}");
    for k in [&home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_devices_that_show_the_newer_list_at_once_stop_the_server_once() {
    let t = three().await;
    let newer = a_newer_list(&t.home, &t.hd);
    let together = Arc::new(std::sync::Barrier::new(2));
    let shown: Vec<_> = (0..2)
        .map(|_| {
            let (home, newer, together) = (t.home.clone(), newer.clone(), together.clone());
            tokio::task::spawn_blocking(move || {
                together.wait();
                answers_as_home(&home, &newer);
            })
        })
        .collect();
    for s in shown {
        s.await.unwrap();
    }
    assert_eq!(note_why(&t.hd).as_deref(), Some("superseded"));
    until("its server was stopped", || !t.home_parts.said.lock().unwrap().is_empty()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(*t.home_parts.said.lock().unwrap(), ["stop"]);
    for k in [&t.home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_that_was_still_to_be_stopped_is_stopped_after_a_restart() {
    let t = three().await;
    let newer = a_newer_list(&t.home, &t.hd);
    t.home.shutdown().await;
    let folders = Folders { config: t.hd.clone(), state: t.hd.clone() };
    let entered = Arc::new(AtomicBool::new(false));
    let kit = Kit::with(folders, Arc::new(FakeMover::default()), Arc::new(Never("stop", entered.clone())));
    let one = computer_at(&t.hd, t.hub, t.server, t.binds.0).await.with_kit(kit);
    looking("home", &[&one], || is_home(&one)).await;
    answers_as_home(&one, &newer);
    assert_eq!(note_why(&t.hd).as_deref(), Some("superseded"));
    until("stopping", || entered.load(std::sync::atomic::Ordering::SeqCst)).await;
    one.shutdown().await;
    // the next one stops it, and the one after that has nothing to stop
    for said in [vec!["stop"], vec![]] {
        let (home, parts) = able(&t.hd, t.hub, t.server, t.binds.0).await;
        home.tick().await;
        until("the server is stopped", || *parts.said.lock().unwrap() == said).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(*parts.said.lock().unwrap(), said);
        home.shutdown().await;
    }
    for k in [&t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_home_computer_that_knows_none_of_the_devices_hears_of_the_newer_list_from_one_it_refuses() {
    let t = three().await;
    let newer = a_newer_list(&t.home, &t.hd);
    t.home.shutdown().await;
    t.tower.shutdown().await;
    assert_eq!(t.laptop.node_roster(&json!({"roster": newer}))["took"], true);

    // the old home computer starts again knowing no device, as one brought back from a backup made before
    // every one of them was paired would: it refuses the laptop, and has nobody to ask
    let paired = Paired::load(&t.hd.join("paired.json"));
    for d in paired.list() {
        paired.remove(&d.id).unwrap();
    }
    assert!(Paired::load(&t.hd.join("paired.json")).list().is_empty());
    let (home, parts) = able(&t.hd, t.hub, t.server, t.binds.0).await;
    home.tick().await;
    // (it is looked at too: a port just let go of is not always there to take again at once, on Windows)
    looking("it hears of the other home", &[&home, &t.laptop], || claimed(&home)).await;
    assert!(is_home(&home) && note_why(&t.hd).is_none(), "nobody has reached that one");
    answers_as_home(&home, &newer);
    assert_eq!(note_why(&t.hd).as_deref(), Some("superseded"));
    until("its server was stopped", || *parts.said.lock().unwrap() == ["stop"]).await;
    for k in [&home, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_backup_never_uses_an_existing_sibling_as_scratch() {
    let t = three().await;
    let out = t.hd.join("manual.sbk");
    let sibling = out.with_extension("sbk.part");
    std::fs::write(&sibling, b"keep").unwrap();
    t.home.home_backup(Some(out.clone())).await.unwrap();
    assert!(out.is_file());
    assert_eq!(std::fs::read(sibling).unwrap(), b"keep");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_backup_opens_with_its_code_only_and_the_restored_home_takes_removals_made_after_it() {
    let t = three().await;
    // the first backup makes the recovery code, and says it once
    let (status, v) = ask_long(&t.home, "/home/backup", json!({})).await;
    assert_eq!(status, 200, "{v}");
    let code = v["code"].as_str().unwrap().to_string();
    assert_eq!((code.len(), code.matches('-').count()), (31, 5), "five groups of five and one more");
    let file = PathBuf::from(v["file"].as_str().unwrap());
    assert!(file.starts_with(t.hd.join("home-backup")) && file.extension().is_some_and(|e| e == "sbk"));
    let sealed = std::fs::read(&file).unwrap();
    assert!(sealed.starts_with(b"SBHOME1\n"));
    let plain = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).any(|w| w == needle);
    assert!(!plain(&sealed, b"everything the home computer knows"), "the state is sealed");
    let key = DeviceKey::load(&t.hd.join("device.key")).unwrap().unwrap().0;
    assert!(!plain(&sealed, key.secret_bytes()), "and so is the key");
    // the code is in no file on the home computer
    let bare = code.replace('-', "");
    for entry in std::fs::read_dir(&t.hd).unwrap().flatten().filter(|e| e.path().is_file()) {
        // (a lock file held open cannot be read on Windows, and is empty)
        let Ok(bytes) = std::fs::read(entry.path()) else { continue };
        assert!(!plain(&bytes, code.as_bytes()) && !plain(&bytes, bare.as_bytes()), "{:?}", entry.path());
    }
    let (status, v) = ask_long(&t.home, "/home/backup", json!({"to": t.hd.join("second.sbk")})).await;
    assert_eq!((status, v["code"].is_null(), t.hd.join("second.sbk").exists()), (200, true, true), "{v}");
    let (status, v) = ask_long(&t.tower, "/home/backup", json!({})).await;
    assert_eq!((status, v["kind"].as_str()), (409, Some("not_home")), "{v}");

    let at_backup = t.home.roster().unwrap().envelope.clone();
    // after the backup the tower is removed, and the laptop hears of it
    let (status, _) = control(&t.home, "POST", "/devices/remove", Some(json!({"id": t.tower_id.to_string()}))).await;
    assert_eq!(status, 200);
    let before = t.home.roster().unwrap().body.seq;
    until("the list is signed without it", || t.home.roster().is_some_and(|r| r.device(&t.tower_id).is_none())).await;
    let after = t.home.roster().unwrap().body.seq;
    assert!(after > before || t.home.roster().unwrap().device(&t.tower_id).is_none());
    for _ in 0..50 {
        if t.laptop.pull_now().await.is_ok() && seq_of(&t.laptop) == after {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(seq_of(&t.laptop), after);
    let after_removal = t.laptop.roster().unwrap();
    std::fs::write(t.hd.join("data.txt"), "written after the backup").unwrap();

    // the home computer is gone for good
    t.home.shutdown().await;
    t.tower.shutdown().await;

    // a new computer: the wrong code, a damaged file and a cut file change nothing there
    let nd = scratch("new");
    let (new, new_parts) = able(&nd, t.hub, t.server, t.binds.0).await;
    new.tick().await;
    let untouched =
        || !nd.join("device.key").exists() && !nd.join("data.txt").exists() && !nd.join(".home-staging").exists();
    let wrong = "AAAAA-AAAAA-AAAAA-AAAAA-AAAAA-A";
    let e = new.home_restore(&file, wrong).await.unwrap_err();
    assert_eq!(e.kind, "wrong_code", "{e}");
    let e = new.home_restore(&file, "not a code").await.unwrap_err();
    assert_eq!(e.kind, "bad_code", "{e}");
    let mut bent = sealed.clone();
    let at = bent.len() - 40;
    bent[at] ^= 1;
    std::fs::write(nd.join("bent.sbk"), &bent).unwrap();
    let e = new.home_restore(&nd.join("bent.sbk"), &code).await.unwrap_err();
    // (a changed byte and a wrong code look the same to the seal: neither opens it, and the sentence says both)
    assert!(matches!(e.kind, "damaged" | "wrong_code"), "{e}");
    std::fs::write(nd.join("cut.sbk"), &sealed[..sealed.len() - 10]).unwrap();
    let e = new.home_restore(&nd.join("cut.sbk"), &code).await.unwrap_err();
    // (a changed byte and a wrong code look the same to the seal: neither opens it, and the sentence says both)
    assert!(matches!(e.kind, "damaged" | "wrong_code"), "{e}");
    assert!(untouched());
    assert!(new_parts.said.lock().unwrap().is_empty());

    // the right code: this computer is the home computer as it was when the backup was made
    let (status, v) = ask_long(&new, "/home/restore", json!({"file": file, "code": code.to_lowercase()})).await;
    assert_eq!(
        (status, v["home"].as_str(), v["epoch"].as_u64()),
        (200, Some(t.id.to_string().as_str()), Some(2)),
        "{v}"
    );
    assert_eq!(v["devices"].as_array().unwrap().len(), 2, "as the backup knew them: {v}");
    assert_eq!(key_id(&nd), Some(t.id));
    assert_eq!(std::fs::read_to_string(nd.join("data.txt")).unwrap(), "everything the home computer knows");
    assert_eq!(*new_parts.said.lock().unwrap(), ["start"]);
    assert!(!nd.join("home-incoming/restore.tar").exists() && !nd.join("device.key.home").exists());
    looking("it answers as home", &[&new], || is_home(&new) && epoch_of(&new) == 2).await;
    let e = new.home_restore(&file, &code).await.unwrap_err();
    assert_eq!(e.kind, "is_home", "{e}");

    // the laptop reaches it and shows the list it holds: the tower, removed after the backup, is removed again
    // Reconnect and reconciliation can finish on different ticks. A roster change can
    // itself reopen the connection. Check both milestones without requiring simultaneity.
    looking("the laptop reconnects after restore", &[&new, &t.laptop], || reaches_home(&t.laptop)).await;
    looking("the removal is taken from the laptop", &[&new, &t.laptop], || {
        new.devices().is_ok_and(|d| d.iter().all(|d| d.id != t.tower_id))
    })
    .await;
    new.publish_now().await;
    until("the new list is without it", || new.roster().is_some_and(|r| r.device(&t.tower_id).is_none())).await;
    assert_eq!(epoch_of(&new), 2);
    looking("the laptop takes the new home's list", &[&t.laptop], || epoch_of(&t.laptop) == 2).await;
    // A device the restored home refused would have shown that list outside the tunnel. It is answered with
    // the list signed here since, to carry to the home computer it came from; whoever shows any other list,
    // a device that was removed among them, is told nothing.
    let shown = |e: &Envelope| new.home_shown(&serde_json::to_vec(e).unwrap());
    let answer: Envelope = serde_json::from_slice(&shown(&after_removal.envelope).unwrap()).unwrap();
    assert!(roster::verify(&answer, &t.id, None).unwrap().stamp() > after_removal.stamp());
    assert!(shown(&at_backup).is_none() && new.home_shown(b"not a list").is_none());
    assert!(is_home(&new));

    // the old home computer is started again after all: it asks the computers on its list, hears of the newer
    // list from the laptop, and stands down
    let (old, old_parts) = able(&t.hd, t.hub, t.server, free_port().await).await;
    old.tick().await;
    // (it is looked at too: a port just let go of is not always there to take again at once, on Windows)
    looking("the old home computer stands down", &[&old, &t.laptop], || note_why(&t.hd).is_some()).await;
    assert_eq!(note_why(&t.hd).as_deref(), Some("superseded"));
    old.tick().await;
    assert!(old.status().is_err());
    until("its server was stopped", || *old_parts.said.lock().unwrap() == ["stop"]).await;
    assert!(is_home(&new), "and the new one goes on");
    for k in [&old, &new, &t.laptop] {
        k.shutdown().await;
    }
}

#[test]
fn a_note_that_cannot_be_read_still_means_this_computer_is_not_home() {
    let d = scratch("note");
    assert!(home::stood_down(&d).is_none());
    std::fs::write(d.join("home-stepdown.json"), b"{ not json").unwrap();
    assert_eq!(home::stood_down(&d).unwrap().why, "unreadable");
    std::fs::write(d.join("home-stepdown.json"), br#"{"v":1,"why":"moved","at":5}"#).unwrap();
    let note = home::stood_down(&d).unwrap();
    assert_eq!((note.why.as_str(), note.at), ("moved", 5));
    assert!(home::stood_down_line(&note).starts_with(home::STOOD_DOWN));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_helper_that_looks_all_the_time_does_not_lose_the_home_computer_on_its_way() {
    let t = three().await;
    // (as after an update on Windows: the old helper has the key, the new one waits for it)
    let (second, _parts) = able(&t.td, t.hub, t.server, free_port().await).await;
    let looks = {
        let second = second.clone();
        tokio::spawn(async move {
            loop {
                second.tick().await;
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
    };
    let done = t.home.home_move(home::MoveAsk::To { id: t.tower_id, retire: false }).await;
    if done.is_ok() {
        assert_eq!(key_id(&t.td), Some(t.id), "done is said only once the tower has the key");
        assert_eq!(std::fs::read_to_string(t.td.join("data.txt")).unwrap(), "everything the home computer knows");
    }
    looking("the tower is home, and the old one is one of its computers", &[&t.home, &t.tower], || {
        (is_home(&t.tower) || is_home(&second)) && reaches_home(&t.home) && !t.hd.join("home-move.json").exists()
    })
    .await;
    assert!(!is_home(&t.home) && key_id(&t.hd) != Some(t.id));
    let left = ["home-arrive.json", "device.key.home", ".home-staging"];
    assert!(left.iter().all(|f| !t.td.join(f).exists()));
    looks.abort();
    let _ = looks.await;
    for k in [&t.home, &t.tower, &second, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_computer_that_takes_over_keeps_the_key_while_its_port_is_not_free_yet() {
    // (the port has to be taken in the moment between two uses of it, which can be missed on a busy computer)
    for _ in 0..10 {
        if takes_over_while_its_port_is_taken().await {
            return;
        }
    }
    panic!("the port was never taken in between");
}

/// False: the port was not taken in time.
async fn takes_over_while_its_port_is_taken() -> bool {
    let t = three().await;
    let (second, _parts) = able(&t.td, t.hub, t.server, free_port().await).await;
    second.tick().await;
    // the port the tower answers on is taken the moment it lets go of it, and comes free a little later
    let port = t.binds.1;
    let held = Arc::new(AtomicBool::new(false));
    let (over, stop) = std::sync::mpsc::channel::<()>();
    let has = held.clone();
    let taker = std::thread::spawn(move || {
        while matches!(stop.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)) {
            if let Ok(_mine) = std::net::UdpSocket::bind(port) {
                has.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_secs(3));
                return;
            }
            std::thread::yield_now();
        }
    });
    let looks = {
        let second = second.clone();
        tokio::spawn(async move {
            loop {
                second.tick().await;
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
    };
    let _ = t.home.home_move(home::MoveAsk::To { id: t.tower_id, retire: false }).await;
    // (the old home computer knows the address of the tower's own helper only)
    looking("the tower is home, and the old one reaches it", &[&t.home, &t.tower], || {
        is_home(&t.tower) && reaches_home(&t.home) && !t.hd.join("home-move.json").exists()
    })
    .await;
    drop(over);
    assert!(!is_home(&second) && !is_home(&t.home));
    looks.abort();
    let _ = looks.await;
    taker.join().unwrap();
    for k in [&t.home, &t.tower, &second, &t.laptop] {
        k.shutdown().await;
    }
    held.load(Ordering::SeqCst)
}

/// The commit was answered and the answer was lost: the tower has taken over, and the old home does not know.
async fn answer_lost(t: &Three) {
    *t.home.kit.stop_at.lock().unwrap() = Some("committed");
    let r = t.home.home_move(home::MoveAsk::To { id: t.tower_id, retire: false }).await;
    assert_eq!(r.unwrap_err().kind, "stopped");
    *t.home.kit.stop_at.lock().unwrap() = None;
    looking("the tower answers as home", &[&t.tower], || is_home(&t.tower)).await;
    until("its list is signed", || epoch_of(&t.tower) == 2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_helper_that_was_shut_down_does_not_start_again() {
    // (the computer that takes over looks again and again until its port is free; one of those looks came after the
    // end, and the helper after it found its key in use)
    let t = three().await;
    t.tower.shutdown().await;
    t.tower.tick().await;
    assert!(t.tower.runtime().is_none());
    let (next, _parts) = able(&t.td, t.hub, t.server, t.binds.1).await;
    looking("the next one reaches home", &[&next], || reaches_home(&next)).await;
    for k in [&t.home, &next, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restore_ends_the_move_that_was_left_and_the_other_computer_steps_back_when_it_returns() {
    let t = three().await;
    let backup = t.home.home_backup(None).await.unwrap();
    answer_lost(&t).await;
    // the tower breaks, and the home computer is brought back from its backup, on the computer it was on
    t.tower.shutdown().await;
    let (file, code) = (PathBuf::from(backup["file"].as_str().unwrap()), backup["code"].as_str().unwrap());
    let r = t.home.home_restore(&file, code).await.unwrap();
    assert_eq!(r["epoch"], 3, "above what the tower took over with");
    let left = ["home-move.json", "home-stepdown.json", "device.key.next", "device.key.kept", "home-arrive.json"];
    assert!(left.iter().all(|f| !t.hd.join(f).exists()));
    looking("it is home", &[&t.home], || is_home(&t.home) && epoch_of(&t.home) == 3).await;
    // devices are paired again, and there is no move left to finish or call off
    let (status, v) = control(&t.home, "POST", "/pair/new", Some(json!({}))).await;
    assert_eq!(status, 200, "{v}");
    for ask in [home::MoveAsk::Resume, home::MoveAsk::Undo] {
        assert_eq!(t.home.home_move(ask).await.unwrap_err().kind, "nothing");
    }

    // the tower works again after all, and no other computer is on to tell it: it takes no new device and steps back
    t.laptop.shutdown().await;
    let (tower, parts) = able(&t.td, t.hub, t.server, t.binds.1).await;
    let end = std::time::Instant::now() + Duration::from_secs(90);
    while note_why(&t.td).is_none() {
        assert!(std::time::Instant::now() < end, "it never stepped back");
        tower.tick().await;
        assert!(tower.pair_new().await.is_err(), "it may not be the home computer any more");
    }
    assert_eq!(note_why(&t.td).as_deref(), Some("superseded"));
    until("its server was stopped", || *parts.said.lock().unwrap() == ["stop"]).await;
    t.home.tick().await;
    tower.tick().await;
    assert!(is_home(&t.home) && !is_home(&tower) && note_why(&t.hd).is_none());
    for k in [&t.home, &tower] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_home_computer_pairs_nobody_until_the_old_one_has_stepped_back_or_is_taken_off_the_list() {
    for comes_back in [true, false] {
        let t = three().await;
        answer_lost(&t).await;
        t.home.shutdown().await;
        assert_eq!(t.tower.pair_new().await.err().map(|e| e.kind), Some("unsure"));
        if comes_back {
            let (home, _parts) = able(&t.hd, t.hub, t.server, t.binds.0).await;
            looking("the old one follows", &[&home, &t.tower], || reaches_home(&home)).await;
            t.tower.pair_new().await.unwrap();
            home.shutdown().await;
        } else {
            let old = t.tower.devices().unwrap().into_iter().find(|d| d.machine.as_deref() == Some("homebox"));
            t.tower.remove(&old.unwrap().id).await.unwrap();
            t.tower.pair_new().await.unwrap();
        }
        for k in [&t.tower, &t.laptop] {
            k.shutdown().await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_move_from_an_older_version_is_finished_once_the_other_computer_answers_as_home() {
    let t = three().await;
    answer_lost(&t).await;
    let path = t.hd.join("home-move.json");
    let mut j: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    j.as_object_mut().unwrap().remove("move_id");
    std::fs::write(&path, serde_json::to_vec(&j).unwrap()).unwrap();
    let r = t.home.home_move(home::MoveAsk::Resume).await.unwrap();
    assert_eq!(r["state"], "done");
    assert!(!t.hd.join("device.key.kept").exists() && key_id(&t.hd) != Some(t.id));
    looking("it follows", &[&t.home], || reaches_home(&t.home)).await;
    for k in [&t.home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn take_back_from_kept_key_refuses_while_new_home_answers_and_succeeds_when_gone() {
    let t = three().await;
    let kept_bytes = std::fs::read(t.hd.join("device.key")).unwrap();
    let r = t.home.home_move(home::MoveAsk::To { id: t.tower_id, retire: false }).await.unwrap();
    assert_eq!(r["state"], "done");
    looking("tower is home", &[&t.tower], || is_home(&t.tower)).await;
    // Keep device.key.kept in place (as when the new home died before drop_kept ran)
    std::fs::write(t.hd.join(home::KEPT_KEY), &kept_bytes).unwrap();
    let refused = t.home.home_move(home::MoveAsk::TakeBack).await.unwrap_err();
    assert_eq!(refused.kind, "reachable", "must refuse while new home answers: {refused:?}");
    assert!(!is_home(&t.home));
    // Now the new home is gone for good
    t.tower.shutdown().await;
    t.home.kit.short_probes.store(true, Ordering::SeqCst);
    std::fs::write(t.hd.join(home::KEPT_KEY), &kept_bytes).unwrap();
    let ok = t.home.home_move(home::MoveAsk::TakeBack).await.unwrap();
    assert_eq!(ok["state"], "taken_back");
    assert!(!t.hd.join(home::KEPT_KEY).exists());
    assert_eq!(key_id(&t.hd), Some(t.id));
    looking("old home is home again", &[&t.home], || is_home(&t.home)).await;
    for k in [&t.home, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn legacy_retire_move_without_id_can_be_finished_after_confirm_and_never_makes_two_homes() {
    let t = three().await;
    *t.home.kit.stop_at.lock().unwrap() = Some("committed");
    let r = t.home.home_move(home::MoveAsk::To { id: t.tower_id, retire: true }).await;
    assert_eq!(r.unwrap_err().kind, "stopped");
    *t.home.kit.stop_at.lock().unwrap() = None;
    looking("tower is home", &[&t.tower], || is_home(&t.tower)).await;
    // Simulate older version: no move_id and no next key on a --retire move
    let path = t.hd.join("home-move.json");
    let mut j: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    j.as_object_mut().unwrap().remove("move_id");
    std::fs::write(&path, serde_json::to_vec(&j).unwrap()).unwrap();
    let _ = std::fs::remove_file(t.hd.join("device.key.next"));
    // Unconfirmed resume asks for confirmation
    let err = t.home.home_move(home::MoveAsk::Resume).await.unwrap_err();
    assert_eq!(err.kind, "unsure");
    assert!(err.text.contains("--resume --confirm"), "{}", err.text);
    // Confirmed undo MUST refuse while tower answers as home (never two homes)
    let undo_err = t.home.home_move(home::MoveAsk::UndoConfirmed).await.unwrap_err();
    assert_eq!(undo_err.kind, "committed", "{undo_err:?}");
    // Confirmed resume finishes retiring this computer
    let ok = t.home.home_move(home::MoveAsk::ResumeConfirmed).await.unwrap();
    assert_eq!((ok["state"].as_str(), ok["retired"].as_bool()), (Some("done"), Some(true)));
    assert!(!t.hd.join("device.key").exists());
    for k in [&t.home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn legacy_move_without_id_can_be_called_off_after_confirm_when_other_is_not_home() {
    let t = three().await;
    *t.home.kit.stop_at.lock().unwrap() = Some("committing");
    let r = t.home.home_move(home::MoveAsk::To { id: t.tower_id, retire: false }).await;
    assert_eq!(r.unwrap_err().kind, "stopped");
    *t.home.kit.stop_at.lock().unwrap() = None;
    // Other computer is gone/unreachable and did not become home
    t.tower.shutdown().await;
    t.home.kit.short_probes.store(true, Ordering::SeqCst);
    let path = t.hd.join("home-move.json");
    let mut j: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    j.as_object_mut().unwrap().remove("move_id");
    std::fs::write(&path, serde_json::to_vec(&j).unwrap()).unwrap();
    let err = t.home.home_move(home::MoveAsk::Undo).await.unwrap_err();
    assert_eq!(err.kind, "unsure");
    assert!(err.text.contains("--undo --confirm"), "{}", err.text);
    let ok = t.home.home_move(home::MoveAsk::UndoConfirmed).await.unwrap();
    assert_eq!(ok["state"], "undone");
    looking("old home is home again", &[&t.home], || is_home(&t.home)).await;
    for k in [&t.home, &t.laptop] {
        k.shutdown().await;
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_home_computer_that_cannot_save_that_it_stood_down_stops_once_and_does_not_answer_as_home() {
    use std::os::unix::fs::PermissionsExt;
    let t = three().await;
    let newer = a_newer_list(&t.home, &t.hd);
    let may = |mode| std::fs::set_permissions(&t.hd, std::fs::Permissions::from_mode(mode)).unwrap();
    may(0o555);
    for _ in 0..4 {
        answers_as_home(&t.home, &newer);
        t.home.tick().await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let (note, home) = (note_why(&t.hd), is_home(&t.home));
    may(0o755);
    assert_eq!((note, home), (None, false));
    assert_eq!(*t.home_parts.said.lock().unwrap(), ["stop"]);
    // the note is written as soon as it can be
    t.home.tick().await;
    assert_eq!(note_why(&t.hd).as_deref(), Some("superseded"));
    for k in [&t.home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_old_trial_restore_does_not_stop_a_healthy_home_and_a_person_can_say_that_it_stays() {
    let t = three().await;
    let backup = t.home.home_backup(None).await.unwrap();
    let (file, code) = (PathBuf::from(backup["file"].as_str().unwrap()), backup["code"].as_str().unwrap());
    assert_eq!(t.home.home_stay().await.unwrap_err().kind, "nothing");
    // somebody tries the backup out while the home computer is off, and the laptop gets that list
    t.home.shutdown().await;
    t.tower.shutdown().await;
    let (nd, bind) = (scratch("trial"), free_port().await);
    let (trial, _) = able(&nd, t.hub, t.server, bind).await;
    trial.home_restore(&file, code).await.unwrap();
    looking("the trial is home", &[&trial], || is_home(&trial)).await;
    trial.publish_now().await;
    let list = trial.roster().unwrap().envelope.clone();
    trial.shutdown().await;
    // (the trial may have shown it to the laptop itself already)
    assert_eq!(t.laptop.node_roster(&json!({"roster": list}))["ok"], true);
    assert_eq!(t.laptop.roster().unwrap().envelope, list);

    // the home computer hears of it from the laptop, and goes on
    let (home, parts) = able(&t.hd, t.hub, t.server, t.binds.0).await;
    home.tick().await;
    looking("it hears of the trial", &[&home, &t.laptop], || claimed(&home)).await;
    for _ in 0..3 {
        look(&home).await;
    }
    assert!(is_home(&home) && note_why(&t.hd).is_none() && parts.said.lock().unwrap().is_empty());
    assert!(home.status().unwrap().problems.iter().any(|p| p == home::CLAIMED));
    assert_eq!(home.pair_new().await.unwrap_err().kind, "unsure");

    // Read the same warning and pair as Devices, then take the checked route.
    let (_, devices) = control(&home, "GET", "/devices", None).await;
    let warning = sb_core::keys::ListNotes::read(&devices);
    assert!(warning.claimed.is_some());
    let choice = json!({"pair": warning.claim_pair.unwrap()});
    let route = "/home/stay-checked";
    assert_eq!(control(&home, "POST", route, Some(json!({"pair": "obsolete"}))).await.0, 409);
    assert!(claimed(&home) && is_home(&home));
    let (status, v) = control(&home, "POST", route, Some(choice.clone())).await;
    assert_eq!(control(&home, "POST", route, Some(choice)).await.0, 409);
    let (_, settled) = control(&home, "GET", "/devices", None).await;
    let notes = sb_core::keys::ListNotes::read(&settled);
    assert!(notes.claim_pair.is_none() && notes.claimed.is_none() && is_home(&home));
    assert_eq!(status, 200, "{v}");
    assert!(!claimed(&home) && home.pair_new().await.is_ok());
    let claim = home.roster().unwrap().stamp().claim();
    looking("the laptop takes its list", &[&home, &t.laptop], || {
        t.laptop.roster().is_some_and(|r| r.stamp().claim().same_home(&claim))
    })
    .await;
    assert_eq!(home.devices().unwrap().len(), 2, "nothing was taken from the trial");
    // and the trial's computer steps back once it is on again
    let (trial, _) = able(&nd, t.hub, t.server, bind).await;
    let end = std::time::Instant::now() + Duration::from_secs(60);
    while note_why(&nd).is_none() {
        assert!(std::time::Instant::now() < end, "it never stepped back");
        look(&trial).await;
        look(&home).await;
    }
    assert!(is_home(&home) && note_why(&t.hd).is_none());
    for k in [&home, &trial, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn while_another_home_is_claimed_an_older_link_adds_nobody_and_a_removal_waits_for_it_to_be_settled() {
    let t = three().await;
    let link = t.home.pair_new().await.unwrap().link;
    let newer = a_newer_list(&t.home, &t.hd);
    assert_eq!(t.laptop.node_roster(&json!({"roster": newer}))["took"], true);
    assert_eq!(t.home.home_sees(&newer), Err(RosterError::NotUsed));
    assert!(claimed(&t.home));

    let phone = computer(&scratch("late"), t.hub, t.server).await;
    let no = phone.join(&link, Some("Late".into()), t.home.addrs(), false).await;
    assert!(no.is_err() && t.home.devices().unwrap().len() == 2, "the link was made before");
    t.home.remove(&t.tower_id).await.unwrap();
    for _ in 0..5 {
        t.home.publish_now().await;
        let _ = t.laptop.pull_now().await;
    }
    assert!(t.laptop.roster().unwrap().device(&t.tower_id).is_some(), "it follows the other list");

    // nothing is settled while a move or a backup has the files
    let one = t.home.kit.one.try_lock().unwrap();
    assert_eq!(t.home.home_stay().await.unwrap_err().kind, "busy");
    drop(one);
    let warning = t.home.claimed_home().unwrap();
    assert_eq!(t.home.stay_for(Some("obsolete")).await.unwrap_err().kind, "changed");
    assert_eq!(t.home.claimed_home().unwrap(), warning);
    t.home.stay_for(Some(warning["pair"].as_str().unwrap())).await.unwrap();
    assert_eq!(t.home.stay_for(Some(warning["pair"].as_str().unwrap())).await.unwrap_err().kind, "nothing");
    for _ in 0..100 {
        let _ = t.laptop.pull_now().await;
        if t.laptop.roster().unwrap().device(&t.tower_id).is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(t.laptop.roster().unwrap().device(&t.tower_id).is_none());
    let link = t.home.pair_new().await.unwrap().link;
    phone.join(&link, Some("Late".into()), t.home.addrs(), false).await.unwrap();
    for k in [&t.home, &t.tower, &t.laptop, &phone] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_that_follows_the_newer_home_tells_the_one_before_and_hears_that_it_stays() {
    let t = three().await;
    // the other home is somewhere else, where only the laptop gets to
    let there: SocketAddr = "192.0.2.7:7".parse().unwrap();
    let key = DeviceKey::load(&t.hd.join("device.key")).unwrap().unwrap().0;
    let mut body = roster::verify(&a_newer_list(&t.home, &t.hd), &t.id, None).unwrap().body.clone();
    body.devices.iter_mut().find(|d| d.id == t.id).unwrap().addrs = vec![there];
    let newer = roster::sign(&key, body.clone()).unwrap().envelope;
    let own = t.home.roster().unwrap().body.clone();
    let rt = t.laptop.runtime().unwrap();
    let cache = &rt.member.as_ref().unwrap().cache;
    // (nothing else on the laptop talks to this home from here on, as when its tunnel leads to the other one)
    rt.tasks.lock().unwrap().iter().for_each(|t| t.abort());
    t.laptop.tell_homes_before(&rt).await;
    assert!(home::homes_before(cache).is_empty() && !claimed(&t.home), "there was no home before this one");
    assert!(take_roster(cache, &rt.member.as_ref().unwrap().blocks, None, &newer, unix_now()).unwrap());
    t.laptop.tell_homes_before(&rt).await;
    assert!(claimed(&t.home));
    assert_eq!(epoch_of(&t.laptop), 2, "nothing is settled yet, so it is told nothing");

    // settled here: the laptop hears it from this home itself, also with a list the other one signed again since
    t.home.home_stay().await.unwrap();
    let shown =
        |b: &Body| t.home.home_shown(&serde_json::to_vec(&roster::sign(&key, b.clone()).unwrap().envelope).unwrap());
    for at in 1..4 {
        let again = Body { at: body.at + at, ..body.clone() };
        assert!(shown(&again).is_some(), "signed again, {at}");
    }
    let (now, day) = (unix_now(), 24 * 3600);
    let dated = |at: u64| Body { at, ..body.clone() };
    assert!(shown(&dated(now - 6 * day)).is_some());
    assert!(shown(&dated(now - 8 * day)).is_none(), "what a device removed long ago holds");
    assert!(shown(&dated(now + 60)).is_some(), "a clock that is a little ahead");
    assert!(shown(&dated(now + 3600)).is_none() && shown(&dated(now + 30 * day)).is_none(), "a time still to come");
    // this home's own lists from before, whose claim has nothing but an epoch, as the other one's here
    assert!(shown(&Body { at: now - 30 * day, ..own.clone() }).is_none());
    assert!(shown(&own).is_none(), "not a new one either");
    let third = Body { turn: 77, ..body.clone() };
    assert!(shown(&third).is_none(), "nobody put this home above that one");
    assert_eq!(epoch_of(&t.laptop), 2);
    t.laptop.tell_homes_before(&rt).await;
    assert_eq!(epoch_of(&t.laptop), 3);
    assert!(!claimed(&t.home));
    // each home before is asked on its own, the last one first
    let before = home::homes_before(cache);
    assert_eq!((before.len(), &before[0]), (2, &vec![there]));
    for k in [&t.home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

// ---- two computers that hold the home's key ----------------------------------------------------------------------

/// A copy of what a computer keeps, as its disk is, in a folder of its own. It holds no list and knows no other
/// computer, so it has nobody to ask but whoever answers as home at `knows`.
fn disk(from: &Path, tag: &str, knows: &[SocketAddr]) -> PathBuf {
    let to = scratch(tag);
    for f in std::fs::read_dir(from).unwrap().map(|f| f.unwrap()) {
        let held = f.file_name().to_string_lossy().starts_with("roster.json");
        if f.file_type().unwrap().is_file() && !held {
            std::fs::copy(f.path(), to.join(f.file_name())).unwrap();
        }
    }
    let paired = Paired::load(&to.join("paired.json"));
    for d in paired.list() {
        paired.remove(&d.id).unwrap();
    }
    std::fs::write(to.join("home-other.json"), json!({"v": 1, "addrs": knows}).to_string()).unwrap();
    to
}

/// Changes one number of the claim in `dir`.
fn bend(dir: &Path, f: impl Fn(&mut Value)) {
    let path = dir.join("roster-state.json");
    let mut v: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    f(&mut v);
    std::fs::write(&path, v.to_string()).unwrap();
    let _ = std::fs::remove_file(dir.join("roster-state.json.bak"));
}

async fn look(k: &Arc<Shared>) {
    k.tick().await;
    if let Some(rt) = k.runtime().filter(|rt| rt.home.is_some()) {
        k.look_around(&rt, Duration::ZERO).await;
    }
}

/// Starts each of `disks` as home and lets them find each other in every way: exactly the first one is home at the end.
async fn one_stays(what: &str, disks: &[&Path], hub: SocketAddr, server: SocketAddr) {
    let hows = ["the higher asks", "a lower asks", "all ask at once", "the higher comes later", "the lower come later"];
    futures_util::future::join_all(hows.map(|how| they_meet(what, how, disks, hub, server))).await;
}

async fn they_meet(what: &str, how: &str, disks: &[&Path], hub: SocketAddr, server: SocketAddr) {
    let mut binds = vec![];
    for _ in disks {
        binds.push(free_port().await);
    }
    let asks = |i: usize| match how {
        "the higher asks" => i == 0,
        "a lower asks" => i > 0,
        _ => true,
    };
    let mut dirs = vec![];
    for (i, d) in disks.iter().enumerate() {
        let others: Vec<_> = binds.iter().copied().filter(|b| *b != binds[i] && asks(i)).collect();
        dirs.push(disk(d, "one-of-two", &others));
    }
    let late = |i: usize| (how == "the higher comes later" && i == 0) || (how == "the lower come later" && i > 0);
    let mut ks: Vec<Option<Arc<Shared>>> = vec![None; disks.len()];
    for second in [false, true] {
        for i in (0..disks.len()).filter(|i| late(*i) == second) {
            ks[i] = Some(able(&dirs[i], hub, server, binds[i]).await.0);
        }
        // (those that are on look for the others, who may not be there yet)
        futures_util::future::join_all(ks.iter().flatten().map(look)).await;
    }
    let ks: Vec<_> = ks.into_iter().flatten().collect();
    let end = std::time::Instant::now() + Duration::from_secs(120);
    let settled = || is_home(&ks[0]) && (1..ks.len()).all(|i| !is_home(&ks[i]) && note_why(&dirs[i]).is_some());
    while !settled() {
        assert!(
            std::time::Instant::now() < end,
            "{what}, {how}: {:?}",
            ks.iter().zip(&dirs).map(|(k, d)| (is_home(k), epoch_of(k), note_why(d))).collect::<Vec<_>>()
        );
        assert_eq!(note_why(&dirs[0]), None, "{what}, {how}: the higher one stepped back");
        futures_util::future::join_all(ks.iter().map(look)).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // and it stays that way
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(settled() && note_why(&dirs[0]).is_none(), "{what}, {how}: it did not last");
    for k in &ks {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_computers_that_answer_as_one_home_exactly_one_stays_whoever_asks_and_whenever() {
    let t = three().await;
    let backup = t.home.home_backup(None).await.unwrap();
    let (file, code) = (PathBuf::from(backup["file"].as_str().unwrap()), backup["code"].as_str().unwrap());
    let before = disk(&t.hd, "before", &[]);
    answer_lost(&t).await;
    t.tower.shutdown().await;
    let moved = t.td.clone();
    let claim = |d: &Path| {
        let v: Value = serde_json::from_slice(&std::fs::read(d.join("roster-state.json")).unwrap()).unwrap();
        (v["epoch"].as_u64().unwrap(), v["restore"]["at"].as_u64())
    };

    // on a third computer, which knows nothing of the move
    let cd = scratch("third");
    let (third, _) = able(&cd, t.hub, t.server, free_port().await).await;
    third.home_restore(&file, code).await.unwrap();
    third.shutdown().await;
    assert_eq!((claim(&cd).0, claim(&moved).0), (2, 2), "the epoch alone can't tell them apart");
    // and on the computer it was on, which knows nothing of the third
    t.home.home_restore(&file, code).await.unwrap();
    t.home.shutdown().await;
    let (old, third) = (t.hd.clone(), cd);
    for (d, at) in [(&third, 1000), (&old, 2000)] {
        bend(d, |v| v["restore"]["at"] = at.into());
    }

    let (hub, server) = (t.hub, t.server);
    one_stays("moved", &[&moved, &before], hub, server).await;
    one_stays("restored on the old computer", &[&old, &moved], hub, server).await;
    one_stays("restored on a third one", &[&third, &moved], hub, server).await;
    one_stays("restored twice", &[&old, &third, &moved], hub, server).await;
    // the second restore was made by a clock that was behind: the other one stays, and only that one
    bend(&old, |v| v["restore"]["at"] = 400.into());
    one_stays("restored twice, a clock behind", &[&third, &old, &moved], hub, server).await;
    // in the same second
    bend(&old, |v| v["restore"] = json!({"at": 1000, "id": 7}));
    bend(&third, |v| v["restore"]["id"] = 8.into());
    one_stays("restored twice at once", &[&third, &old], hub, server).await;
    // an old disk was started and moved as well: the same epoch, and no restore on either
    let twin = disk(&moved, "twin", &[]);
    bend(&moved, |v| v["turn"] = 5.into());
    bend(&twin, |v| v["turn"] = 4.into());
    one_stays("moved twice", &[&moved, &twin], hub, server).await;
    t.laptop.shutdown().await;
}

/// Another restore of the same home, long before the others here.
const TRIAL: roster::Restore = roster::Restore { at: 1_700_000_000, id: 7 };

fn listed(id: DeviceId, kind: Kind) -> RosterDevice {
    RosterDevice { id, name: "Another".into(), kind, machine: None, ver: None, own: None, addrs: vec![] }
}

fn a_phone(id: DeviceId, paired: u64) -> Device {
    Device { id, name: "Phone".into(), kind: Kind::Phone, machine: None, paired, via: Via::Link }
}

/// A backup, then the tower is removed, and every computer is off. The list with the removal, and a new computer the
/// backup was restored on, which has not started yet.
async fn removed_after_the_backup(t: &Three) -> (PathBuf, Arc<Shared>, Arc<Roster>) {
    let (file, code, removal) = backup_and_removal(t).await;
    let nd = scratch("new");
    let (new, _) = able(&nd, t.hub, t.server, t.binds.0).await;
    new.home_restore(&file, &code).await.unwrap();
    (nd, new, removal)
}

/// The first half of it: the backup, its code, and the list without the tower, which the laptop holds.
async fn backup_and_removal(t: &Three) -> (PathBuf, String, Arc<Roster>) {
    let backup = t.home.home_backup(None).await.unwrap();
    let (file, code) = (PathBuf::from(backup["file"].as_str().unwrap()), backup["code"].as_str().unwrap());
    t.home.remove(&t.tower_id).await.unwrap();
    until("the list is signed without it", || t.home.roster().is_some_and(|r| r.device(&t.tower_id).is_none())).await;
    let removal = t.home.roster().unwrap();
    for _ in 0..50 {
        if t.laptop.pull_now().await.is_ok() && seq_of(&t.laptop) == removal.body.seq {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(seq_of(&t.laptop), removal.body.seq);
    t.home.shutdown().await;
    t.tower.shutdown().await;
    (file, code.into(), removal)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_code_asked_for_before_a_restored_home_has_signed_does_not_put_off_its_look_for_the_old_one() {
    #[cfg(target_os = "macos")]
    reserve_home_runtime();
    let (_fake, hub) = fake_hub().await;
    let server = fake_server("hello from home").await;
    let (hd, nd, at) = (scratch("home"), scratch("new"), free_port().await);
    linked(&hd, "homebox");
    keys_on(&hd);
    let (old, _) = able(&hd, hub, server, at).await;
    old.tick().await;
    old.publish_now().await;
    let backup = old.home_backup(None).await.unwrap();
    let (file, code) = (PathBuf::from(backup["file"].as_str().unwrap()), backup["code"].as_str().unwrap());

    // restored on another computer, which knows where the old one is, while the hub there is still starting
    std::fs::write(nd.join("home-other.json"), json!({"v": 1, "addrs": [at]}).to_string()).unwrap();
    let (slow, hub) = fake_hub().await;
    slow.slow.store(true, Ordering::SeqCst);
    let (new, _) = able(&nd, hub, server, free_port().await).await;
    new.home_restore(&file, code).await.unwrap();
    looking("it is home", &[&new], || is_home(&new)).await;
    new.pair_new().await.unwrap();
    assert!(new.roster().is_none_or(|r| r.body.restore.is_none()), "its own list is not signed yet");
    assert!(is_home(&old), "the list from the backup says nothing new");

    // (the look after this one is ten minutes later)
    slow.slow.store(false, Ordering::SeqCst);
    looking("the old one steps back", &[&new, &old], || is_home(&new) && !is_home(&old)).await;
    for k in [&new, &old] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_backup_restored_once_more_takes_the_removal_again() {
    let t = three().await;
    let (file, code, removal) = backup_and_removal(&t).await;
    for time in ["first", "second"] {
        let nd = scratch(time);
        let (new, _) = able(&nd, t.hub, t.server, t.binds.0).await;
        new.home_restore(&file, &code).await.unwrap();
        looking(&format!("the removal is taken the {time} time"), &[&new, &t.laptop], || {
            is_home(&new) && new.devices().is_ok_and(|d| d.iter().all(|d| d.id != t.tower_id))
        })
        .await;
        let claim = |k: &Shared| k.roster().map(|r| r.stamp().claim());
        let told = |b: &Value| {
            let by = serde_json::from_value::<Claim>(b["told"].clone());
            by.is_ok_and(|c| claim(&new).is_some_and(|n| n.same_home(&c)))
        };
        looking("the laptop holds its list, and showed it the ones before", &[&new, &t.laptop], || {
            // (not the list that came with the backup, which the laptop's claim is equal to at first)
            if new.roster().is_none_or(|r| r.body.restore.is_none()) {
                return false;
            }
            let v = std::fs::read(&t.laptop.places.roster).unwrap_or_default();
            let v: Value = serde_json::from_slice(&v).unwrap_or_default();
            claim(&new) == claim(&t.laptop) && v["before"].as_array().is_none_or(|l| l.iter().all(told))
        })
        .await;

        // a home part that stops says to nobody that it has looked, and keeps what is still to be looked at
        let rt = new.runtime().unwrap();
        new.shutdown().await;
        let witness = nd.join("home-witness.json");
        std::fs::write(&witness, serde_json::to_vec(&[&removal.envelope]).unwrap()).unwrap();
        assert_eq!(new.home_sees(&removal.envelope), Err(RosterError::NotSaved));
        new.ask_witnesses(&rt).await;
        assert_eq!(lists_in(&witness), std::slice::from_ref(&removal.envelope));
        assert!(home::witnesses(&witness)[0].told.is_none());
        let gone = HomeLists(rt.home.as_ref().unwrap().held.clone(), std::sync::Weak::new());
        assert_eq!(own::Lists::offer(&gone, &removal.envelope), Err(RosterError::NotSaved));
    }
    t.laptop.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removal_the_restored_home_did_not_hear_of_at_first_is_shown_to_it_again() {
    let t = three().await;
    let (nd, new, removal) = removed_after_the_backup(&t).await;
    // the laptop gets the restored home's list, which still has the tower on it, before it could show its own: its
    // offer was lost on the way, or the hub or another computer was faster
    let c: Value = serde_json::from_slice(&std::fs::read(nd.join("roster-state.json")).unwrap()).unwrap();
    let key = DeviceKey::load(&nd.join("device.key")).unwrap().unwrap().0;
    let mut body = removal.body.clone();
    body.devices.push(RosterDevice {
        id: t.tower_id,
        name: "Tower".into(),
        kind: Kind::Computer,
        machine: Some("tower".into()),
        ver: None,
        own: None,
        addrs: vec![],
    });
    body.restore = serde_json::from_value(c["restore"].clone()).unwrap();
    (body.epoch, body.turn, body.seq) = (c["epoch"].as_u64().unwrap(), c["turn"].as_u64().unwrap(), 1);
    // (and before that the list of another restore of the same home, which had the tower too)
    let trial = roster::sign(&key, Body { restore: Some(TRIAL), epoch: 2, turn: 9, ..body.clone() }).unwrap();
    let a = t.laptop.node_roster(&json!({"verb": "node.roster", "roster": trial.envelope}));
    assert_eq!(a["ok"], true, "{a}");
    let theirs = roster::sign(&key, body).unwrap();
    let a = t.laptop.node_roster(&json!({"verb": "node.roster", "roster": theirs.envelope}));
    assert_eq!(a["ok"], true, "{a}");
    assert!(t.laptop.roster().unwrap().device(&t.tower_id).is_some(), "it holds the restored home's list now");

    looking("the removal is taken from the laptop", &[&new, &t.laptop], || {
        is_home(&new) && new.devices().is_ok_and(|d| d.iter().all(|d| d.id != t.tower_id))
    })
    .await;
    // and the laptop, which asks once a minute by itself, refuses it again too
    until("the list is signed without it", || new.roster().is_some_and(|r| r.device(&t.tower_id).is_none())).await;
    for _ in 0..50 {
        if t.laptop.pull_now().await.is_ok() && t.laptop.roster().unwrap().device(&t.tower_id).is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(t.laptop.roster().unwrap().device(&t.tower_id).is_none());
    // both are kept for another home, and this one isn't asked again
    let ld = t.laptop.places.roster.clone();
    let kept = || {
        let v: Value = serde_json::from_slice(&std::fs::read(&ld).unwrap()).unwrap();
        v["before"].as_array().cloned().unwrap_or_default()
    };
    let told = |list: &Envelope| {
        let of = |b: &Value| serde_json::from_value::<Envelope>(b["list"].clone()).unwrap() == *list;
        kept().iter().any(|b| of(b) && b["told"].is_object())
    };
    until("both were looked at", || told(&removal.envelope) && told(&trial.envelope)).await;
    for k in [&new, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_restored_home_takes_hangs_on_no_clock_and_is_not_lost_when_it_cannot_be_saved() {
    let t = three().await;
    let (nd, new, removal) = removed_after_the_backup(&t).await;
    t.laptop.shutdown().await;
    let key = DeviceKey::load(&nd.join("device.key")).unwrap().unwrap().0;
    // the clock was years behind when the backup was restored and when a phone was paired after that, and is right now
    bend(&nd, |v| v["restored"] = 1000.into());
    let here = DeviceKey::generate().id();
    Paired::load(&nd.join("paired.json")).add(a_phone(here, 1)).unwrap();
    new.tick().await;
    looking("it is home", &[&new], || is_home(&new)).await;
    let has = |id: &DeviceId| new.devices().unwrap().iter().any(|d| d.id == *id);
    assert!(has(&t.tower_id) && has(&here));

    // the disk refuses the removal: the one who showed the list is told, and it is taken the next time
    *new.kit.full_at.lock().unwrap() = Some("removal");
    assert_eq!(new.home_sees(&removal.envelope), Err(RosterError::NotSaved));
    assert!(has(&t.tower_id));
    *new.kit.full_at.lock().unwrap() = None;
    // (the clock of the home that signed it was a day ahead)
    let ahead = Body { at: unix_now() + 86_400, ..removal.body.clone() };
    assert_eq!(new.home_sees(&roster::sign(&key, ahead).unwrap().envelope), Ok(false));
    assert!(!has(&t.tower_id), "removed after the backup");
    assert!(has(&here), "paired after the restore, which that list can't know");

    // a phone paired after the backup comes back in the first week. Once it is removed here, no such list brings it back
    let rt = new.runtime().unwrap();
    new.shutdown().await;
    bend(&nd, |v| v["restored"] = unix_now().into());
    rt.home.as_ref().unwrap().paired.add(a_phone(DeviceKey::generate().id(), 1)).unwrap();
    // a list that the stopped one still had to sign writes nothing any more
    let state = std::fs::read_to_string(nd.join("roster-state.json")).unwrap();
    new.publish(&rt).await;
    assert_eq!(std::fs::read_to_string(nd.join("roster-state.json")).unwrap(), state);
    let (new, _) = able(&nd, t.hub, t.server, free_port().await).await;
    looking("it is home again", &[&new], || is_home(&new)).await;
    let has = |id: &DeviceId| new.devices().unwrap().iter().any(|d| d.id == *id);
    let later = DeviceKey::generate().id();
    let list = |seq: u64| {
        let mut body = removal.body.clone();
        body.seq = seq;
        let entry = |id| RosterDevice {
            id,
            name: "Phone".into(),
            kind: Kind::Phone,
            machine: None,
            ver: None,
            own: None,
            addrs: vec![],
        };
        body.devices.push(entry(later));
        roster::sign(&key, body).unwrap().envelope
    };
    new.home_sees(&list(removal.body.seq + 1)).unwrap();
    assert!(has(&later));
    new.remove(&later).await.unwrap();
    new.home_sees(&list(removal.body.seq + 2)).unwrap();
    assert!(!has(&later), "it was removed here since");
    new.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_list_from_another_restore_changes_nothing_and_does_not_hide_the_one_that_counts() {
    for days in [0, 30] {
        let t = three().await;
        let (nd, new, removal) = removed_after_the_backup(&t).await;
        t.laptop.shutdown().await;
        bend(&nd, |v| v["restored"] = (unix_now() - days * 86_400).into());
        new.tick().await;
        looking("it is home", &[&new], || is_home(&new)).await;
        let ids = || {
            let mut l: Vec<_> = new.devices().unwrap().iter().map(|d| d.id.to_string()).collect();
            l.sort();
            l
        };
        let was = ids();
        assert_eq!(was.len(), 2);
        // a trial restore from a time when only a phone was paired, which was lost since. The second one is by a
        // version that raises the epoch and says nothing else
        let key = DeviceKey::load(&nd.join("device.key")).unwrap().unwrap().0;
        let lost = DeviceKey::generate().id();
        for (restore, epoch) in [(Some(TRIAL), 2), (Some(TRIAL), 40), (None, 2)] {
            let mut body = removal.body.clone();
            body.devices = vec![listed(t.id, Kind::Computer), listed(lost, Kind::Phone)];
            (body.restore, body.epoch, body.seq) = (restore, epoch, 900);
            let list = roster::sign(&key, body).unwrap().envelope;
            assert_eq!(new.home_sees(&list), Err(RosterError::NotUsed), "{days} {restore:?} {epoch}");
            assert_eq!(ids(), was, "{days} {restore:?} {epoch}");
            // (nor when a device this home refuses shows it)
            new.home_shown(&serde_json::to_vec(&list).unwrap());
            assert_eq!(ids(), was);
        }
        // the removal counts after that as before, and the clock has no say in it
        assert_eq!(new.home_sees(&removal.envelope), Ok(false));
        assert!(new.devices().unwrap().iter().all(|d| d.id != t.tower_id) && ids().len() == 1);
        new.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_was_removed_on_a_restored_home_stays_removed_also_after_a_move() {
    let t = three().await;
    let (nd, new, removal) = removed_after_the_backup(&t).await;
    t.laptop.shutdown().await;
    new.tick().await;
    looking("it is home", &[&new], || is_home(&new)).await;
    // a phone from after the backup is paired here again by hand, and removed
    let phone = DeviceKey::generate().id();
    let rt = new.runtime().unwrap();
    rt.home.as_ref().unwrap().paired.add(a_phone(phone, unix_now())).unwrap();
    new.remove(&phone).await.unwrap();
    let key = DeviceKey::load(&nd.join("device.key")).unwrap().unwrap().0;
    let old = |seq: u64, tower: bool| {
        let mut body = removal.body.clone();
        body.seq = seq;
        body.devices.push(listed(phone, Kind::Phone));
        if tower {
            body.devices.push(listed(t.tower_id, Kind::Computer));
        }
        roster::sign(&key, body).unwrap().envelope
    };
    assert_eq!(new.home_sees(&old(removal.body.seq + 1, true)), Ok(false));
    let has = |k: &Shared, id: &DeviceId| k.devices().unwrap().iter().any(|d| d.id == *id);
    assert!(!has(&new, &phone) && has(&new, &t.tower_id));

    // the home computer moves on before anybody has shown it that the tower was removed
    let (_, v) = control(&new, "POST", "/pair/new", Some(json!({}))).await;
    let sd = scratch("studio");
    let (studio, _) = able(&sd, t.hub, t.server, free_port().await).await;
    studio.join(v["link"].as_str().unwrap(), Some("Studio".into()), new.addrs(), false).await.unwrap();
    studio.tick().await;
    until("it reaches home", || reaches_home(&studio)).await;
    let to = studio.status().unwrap().id;
    until("home sees it", || new.devices().unwrap().iter().any(|d| d.id == to && d.path.is_some())).await;
    new.publish_now().await;
    studio.pull_now().await.unwrap(); // (without a list it lets nobody in)
    let (status, v) = ask_long(&new, "/home/move", json!({"to": to.to_string()})).await;
    assert_eq!((status, v["state"].as_str()), (200, Some("done")), "{v}");
    looking("the studio is home", &[&studio], || is_home(&studio)).await;
    assert!(studio.to_check(), "nobody has looked at the list since the restore");
    assert!(has(&studio, &t.tower_id));
    assert_eq!(studio.home_sees(&old(removal.body.seq + 2, false)), Ok(false));
    assert!(!has(&studio, &t.tower_id), "removed after the backup");
    assert!(!has(&studio, &phone), "removed after the restore");
    // pairing it by hand does count
    let rt = studio.runtime().unwrap();
    rt.home.as_ref().unwrap().paired.add(a_phone(phone, unix_now())).unwrap();
    assert_eq!(studio.home_sees(&old(removal.body.seq + 3, false)), Ok(false));
    assert!(has(&studio, &phone));
    for k in [&studio, &new] {
        k.shutdown().await;
    }
}

fn lists_in(path: &Path) -> Vec<Envelope> {
    home::witnesses(path).into_iter().map(|w| w.list).collect()
}

/// What `k` does with the home computer's list as it is now. True: it holds that one.
async fn holds_the_list_of(k: &Arc<Shared>, home: &Shared) -> bool {
    let _ = k.pull_now().await;
    k.roster().map(|r| r.stamp()) == home.roster().map(|r| r.stamp())
}

fn blocked_on(k: &Shared, id: &DeviceId) -> bool {
    let v = k.roster_rows().unwrap();
    v["devices"].as_array().unwrap().iter().any(|d| d["id"] == id.to_string() && d["blocked"] == true)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_local_device_block_can_be_lifted_without_pairing_again() {
    let t = three().await;
    assert!(!blocked_on(&t.laptop, &t.tower_id));
    t.laptop.block(&t.tower_id).unwrap();
    assert!(blocked_on(&t.laptop, &t.tower_id));
    assert!(t.home.roster().unwrap().device(&t.tower_id).is_some());
    assert!(t.laptop.unblock(&t.tower_id).unwrap());
    assert!(!blocked_on(&t.laptop, &t.tower_id));
    assert!(!t.laptop.unblock(&t.tower_id).unwrap());
    assert!(t.laptop.roster().unwrap().device(&t.tower_id).is_some());
}

fn set_clock(k: &Shared, off: i64) {
    k.clock.0.store(off, Ordering::SeqCst);
}

const DAY: i64 = 86_400;

/// Waits until `k` holds the list of `home` as it is now.
async fn takes_it(what: &str, k: &Arc<Shared>, home: &Shared) {
    for _ in 0..100 {
        if holds_the_list_of(k, home).await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("never happened: {what}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_list_signed_while_the_clock_was_ahead_is_replaced_once_it_is_right() {
    let t = three().await;
    let rt = t.home.runtime().unwrap();
    let paired = &rt.home.as_ref().unwrap().paired;
    let phone = || paired.add(a_phone(DeviceKey::generate().id(), 1)).unwrap();
    let list = || t.home.roster().unwrap().body.clone();
    let first = list();

    // a removal while the clock of the home computer is a day ahead: the laptop can't take the list, and doesn't
    // answer the tower any more all the same
    set_clock(&t.home, DAY);
    t.home.remove(&t.tower_id).await.unwrap();
    until("the list is signed without it", || list().devices.len() == 2).await;
    assert!(list().at > unix_now() + 80_000 && list().seq == first.seq + 1);
    let _ = t.laptop.pull_now().await;
    until("the tower is blocked on the laptop", || blocked_on(&t.laptop, &t.tower_id)).await;
    assert_eq!(seq_of(&t.laptop), first.seq);

    // the clock is right, and nothing changes: the list is signed again after a while, and says since when it holds
    set_clock(&t.home, 0);
    t.home.publish_now().await;
    assert_eq!(list().seq, first.seq + 1, "a clock that has said so for a moment only may be the wrong one");
    tokio::time::sleep(REDATE_AFTER).await;
    t.home.publish_now().await;
    assert_eq!((list().seq, list().since), (first.seq + 2, Some(first.seq + 1)));
    assert!(list().at <= unix_now());
    takes_it("the laptop takes it", &t.laptop, &t.home).await;
    assert!(!t.laptop.roster().unwrap().lists(&t.tower_id));
    assert!(t.laptop.runtime().unwrap().member.as_ref().unwrap().blocks.list().is_empty());
    t.home.publish_now().await;
    assert_eq!(list().seq, first.seq + 2, "once");

    // with a change it doesn't wait
    set_clock(&t.home, DAY);
    phone();
    t.home.publish_now().await;
    assert!(!holds_the_list_of(&t.laptop, &t.home).await);
    set_clock(&t.home, 0);
    phone();
    t.home.publish_now().await;
    assert_eq!((list().seq, list().since), (first.seq + 4, None));
    assert!(list().at <= unix_now());
    takes_it("the laptop takes that one too", &t.laptop, &t.home).await;
    assert_eq!(t.laptop.roster().unwrap().body.devices.len(), 4);
    for k in [&t.home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

/// Where a backup is restored, and what the laptop knows of a removal after it.
#[derive(Clone, Copy, PartialEq)]
enum At {
    SamePlace,
    NewComputer,
    PairedComputer,
}

#[derive(Clone, Copy, PartialEq)]
enum Heard {
    TookTheList,
    DatedAhead,
    /// Its own clock is behind, until the restored home has taken the removal.
    ClockBehind,
    Nothing,
}

/// A backup, then the tower is removed, then the backup is restored: the tower is out again, whoever knows of it.
async fn a_removal_and_a_restore(at: At, heard: Heard, tower_on: bool) {
    let t = three().await;
    let ld = t.laptop.places.roster.parent().unwrap().to_path_buf();
    let backup = t.home.home_backup(None).await.unwrap();
    let (file, code) = (PathBuf::from(backup["file"].as_str().unwrap()), backup["code"].as_str().unwrap());
    if !tower_on {
        t.tower.shutdown().await;
    }
    let was = seq_of(&t.laptop);
    match heard {
        Heard::TookTheList => {}
        Heard::DatedAhead => set_clock(&t.home, DAY),
        Heard::ClockBehind => set_clock(&t.laptop, -DAY),
        Heard::Nothing => t.laptop.shutdown().await,
    }
    t.home.remove(&t.tower_id).await.unwrap();
    until("the list is signed without it", || t.home.roster().is_some_and(|r| r.device(&t.tower_id).is_none())).await;
    match heard {
        Heard::TookTheList => takes_it("the laptop takes it", &t.laptop, &t.home).await,
        Heard::DatedAhead | Heard::ClockBehind => {
            let _ = t.laptop.pull_now().await;
            until("the tower is blocked on the laptop", || blocked_on(&t.laptop, &t.tower_id)).await;
            assert_eq!(seq_of(&t.laptop), was);
        }
        Heard::Nothing => {}
    }

    let mut laptop = Some(t.laptop.clone());
    let new = match at {
        At::SamePlace => {
            // a trial restore elsewhere made this one step back
            let key = DeviceKey::load(&t.hd.join("device.key")).unwrap().unwrap().0;
            let mut body = t.home.roster().unwrap().body.clone();
            (body.restore, body.epoch) = (Some(TRIAL), 2);
            answers_as_home(&t.home, &roster::sign(&key, body).unwrap().envelope);
            looking("it stopped", &[&t.home], || !is_home(&t.home)).await;
            set_clock(&t.home, 0);
            t.home.clone()
        }
        At::NewComputer => {
            t.home.shutdown().await;
            able(&scratch("new"), t.hub, t.server, t.binds.0).await.0
        }
        At::PairedComputer => {
            t.home.shutdown().await;
            laptop.take().unwrap().shutdown().await;
            able(&ld, t.hub, t.server, t.binds.0).await.0
        }
    };
    if let Some(l) = laptop.as_mut().filter(|_| heard == Heard::Nothing) {
        *l = computer(&ld, t.hub, t.server).await;
    }
    if at == At::PairedComputer && heard == Heard::ClockBehind {
        set_clock(&new, -DAY);
    }
    new.home_restore(&file, code).await.unwrap();
    let mut on: Vec<&Arc<Shared>> = vec![&new];
    on.extend(laptop.as_ref());
    on.extend(tower_on.then_some(&t.tower));
    let listed = |k: &Shared| k.roster().is_none_or(|r| r.lists(&t.tower_id));
    let old;
    if heard == Heard::Nothing && at != At::SamePlace {
        // nobody can tell it so far, and it says that the devices have to be looked at. The old home computer can
        // (the list that came with the backup is there at once, and the old one takes no notice of that)
        looking("it is home", &on, || is_home(&new) && new.roster().is_some_and(|r| r.body.restore.is_some())).await;
        assert!(listed(&new) && new.status().unwrap().problems.iter().any(|p| p == home::CHECK));
        old = able(&t.hd, t.hub, t.server, free_port().await).await.0;
        on.push(&old);
        looking("the old one is home too", &on, || is_home(&old)).await;
        // (nothing in this lab knows where both are, as a relay does: the restored one asks it)
        answers_as_home(&old, &new.roster().unwrap().envelope);
    }
    let removed = |k: &Shared| k.devices().is_ok_and(|d| d.iter().all(|d| d.id != t.tower_id));
    looking("the removal is taken", &on, || is_home(&new) && removed(&new) && !listed(&new)).await;
    if heard == Heard::ClockBehind {
        // (what was asked for is there while the clock is still wrong)
        set_clock(laptop.as_ref().unwrap_or(&new), 0);
    }
    if let Some(l) = &laptop {
        let (mut last, of_new) = (None, |k: &Shared| k.roster().and_then(|r| r.body.restore));
        looking("the laptop holds the list without it", &on, || {
            if last.is_none_or(|t: std::time::Instant| t.elapsed() > Duration::from_secs(1)) {
                last = Some(std::time::Instant::now());
                let l = l.clone();
                tokio::spawn(async move { l.pull_now().await });
            }
            !listed(l) && of_new(l).is_some() && of_new(l) == of_new(&new)
        })
        .await;
    }
    if tower_on {
        looking("the tower is cut off", &on, || !reaches_home(&t.tower)).await;
    }
    assert!(is_home(&new) && removed(&new));
    for k in on {
        k.shutdown().await;
    }
}

macro_rules! removals_and_restores {
    ($($name:ident: $at:ident, $heard:ident, $on:literal;)*) => {$(
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn $name() {
            a_removal_and_a_restore(At::$at, Heard::$heard, $on).await;
        }
    )*};
}

removals_and_restores! {
    removal_taken_then_restored_in_place_tower_off: SamePlace, TookTheList, false;
    removal_taken_then_restored_in_place_tower_on: SamePlace, TookTheList, true;
    removal_dated_ahead_then_restored_in_place_tower_off: SamePlace, DatedAhead, false;
    removal_dated_ahead_then_restored_in_place_tower_on: SamePlace, DatedAhead, true;
    removal_heard_with_the_clock_behind_then_restored_in_place_tower_off: SamePlace, ClockBehind, false;
    removal_heard_with_the_clock_behind_then_restored_in_place_tower_on: SamePlace, ClockBehind, true;
    removal_heard_with_the_clock_behind_then_restored_on_a_new_computer_tower_off: NewComputer, ClockBehind, false;
    removal_heard_with_the_clock_behind_then_restored_on_a_new_computer_tower_on: NewComputer, ClockBehind, true;
    removal_heard_with_the_clock_behind_then_restored_on_a_paired_computer_tower_off: PairedComputer, ClockBehind, false;
    removal_heard_with_the_clock_behind_then_restored_on_a_paired_computer_tower_on: PairedComputer, ClockBehind, true;
    removal_unheard_of_then_restored_in_place_tower_off: SamePlace, Nothing, false;
    removal_unheard_of_then_restored_in_place_tower_on: SamePlace, Nothing, true;
    removal_taken_then_restored_on_a_new_computer_tower_off: NewComputer, TookTheList, false;
    removal_taken_then_restored_on_a_new_computer_tower_on: NewComputer, TookTheList, true;
    removal_dated_ahead_then_restored_on_a_new_computer_tower_off: NewComputer, DatedAhead, false;
    removal_dated_ahead_then_restored_on_a_new_computer_tower_on: NewComputer, DatedAhead, true;
    removal_unheard_of_then_restored_on_a_new_computer_tower_off: NewComputer, Nothing, false;
    removal_unheard_of_then_restored_on_a_new_computer_tower_on: NewComputer, Nothing, true;
    removal_taken_then_restored_on_a_paired_computer_tower_off: PairedComputer, TookTheList, false;
    removal_taken_then_restored_on_a_paired_computer_tower_on: PairedComputer, TookTheList, true;
    removal_dated_ahead_then_restored_on_a_paired_computer_tower_off: PairedComputer, DatedAhead, false;
    removal_dated_ahead_then_restored_on_a_paired_computer_tower_on: PairedComputer, DatedAhead, true;
    removal_unheard_of_then_restored_on_a_paired_computer_tower_off: PairedComputer, Nothing, false;
    removal_unheard_of_then_restored_on_a_paired_computer_tower_on: PairedComputer, Nothing, true;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_home_that_steps_back_for_a_restored_one_shows_it_its_last_list_until_that_one_could_save_it() {
    let t = three().await;
    let backup = t.home.home_backup(None).await.unwrap();
    let (file, code) = (PathBuf::from(backup["file"].as_str().unwrap()), backup["code"].as_str().unwrap());
    t.laptop.shutdown().await;
    t.tower.shutdown().await;
    t.home.remove(&t.tower_id).await.unwrap();
    until("the list is signed without it", || t.home.roster().is_some_and(|r| r.device(&t.tower_id).is_none())).await;
    // (the old one is on all the time and asks nobody just now: it hears of the restored one from that one's own list)
    let (new, _) = able(&scratch("new-first"), t.hub, t.server, free_port().await).await;
    *new.kit.full_at.lock().unwrap() = Some("removal");
    new.home_restore(&file, code).await.unwrap();
    looking("it is home", &[&new], || is_home(&new) && new.roster().is_some_and(|r| r.body.restore.is_some())).await;
    let listed = || new.devices().unwrap().iter().any(|d| d.id == t.tower_id);
    answers_as_home(&t.home, &new.roster().unwrap().envelope);
    looking("the old one steps back", &[&t.home], || !is_home(&t.home)).await;
    let owed = t.hd.join("home-owed.json");
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(owed.exists() && listed(), "the disk there is full");

    // also after a restart
    t.home.shutdown().await;
    *new.kit.full_at.lock().unwrap() = None;
    assert!(listed());
    let (old, _) = able(&t.hd, t.hub, t.server, t.binds.0).await;
    looking("the removal is taken from the old one", &[&new, &old], || !listed() && !owed.exists()).await;
    for k in [&new, &old] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_the_restored_home_refuses_shows_it_a_removal_dated_ahead_too() {
    a_refused_device_shows_the_removal(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_the_restored_home_refuses_shows_it_a_removal_also_when_its_own_clock_is_behind() {
    a_refused_device_shows_the_removal(true).await;
}

async fn a_refused_device_shows_the_removal(own_clock: bool) {
    let t = three().await;
    let backup = t.home.home_backup(None).await.unwrap();
    let (file, code) = (PathBuf::from(backup["file"].as_str().unwrap()), backup["code"].as_str().unwrap());
    t.laptop.shutdown().await;
    // paired after the backup, and the only one that hears of the removal
    let (_, v) = control(&t.home, "POST", "/pair/new", Some(json!({}))).await;
    let desk = computer(&scratch("desk"), t.hub, t.server).await;
    desk.join(v["link"].as_str().unwrap(), Some("Desk".into()), t.home.addrs(), false).await.unwrap();
    desk.tick().await;
    until("it reaches home", || reaches_home(&desk)).await;
    t.home.publish_now().await;
    takes_it("it holds the list", &desk, &t.home).await;
    if own_clock {
        set_clock(&desk, -DAY)
    } else {
        set_clock(&t.home, DAY)
    }
    t.home.remove(&t.tower_id).await.unwrap();
    until("the list is signed without it", || t.home.roster().is_some_and(|r| r.device(&t.tower_id).is_none())).await;
    let _ = desk.pull_now().await;
    until("the tower is blocked there", || blocked_on(&desk, &t.tower_id)).await;
    t.home.shutdown().await;
    t.tower.shutdown().await;

    let (new, _) = able(&scratch("new-refuses"), t.hub, t.server, t.binds.0).await;
    new.home_restore(&file, code).await.unwrap();
    looking("the removal is taken", &[&new, &desk], || {
        is_home(&new) && new.devices().is_ok_and(|d| d.iter().all(|d| d.id != t.tower_id))
    })
    .await;
    for k in [&new, &desk] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removal_reaches_the_others_also_when_a_clock_is_behind() {
    let t = three().await;
    let rt = t.home.runtime().unwrap();
    let old = |k: &Shared| k.status().unwrap().problems.iter().any(|p| p.contains("more than 7 days old"));

    // the laptop's clock: the list has a time still to come there
    set_clock(&t.laptop, -DAY);
    let was = seq_of(&t.laptop);
    t.home.remove(&t.tower_id).await.unwrap();
    until("the list is signed without it", || t.home.roster().unwrap().device(&t.tower_id).is_none()).await;
    let _ = t.laptop.pull_now().await;
    until("the tower is blocked on the laptop", || blocked_on(&t.laptop, &t.tower_id)).await;
    assert_eq!(seq_of(&t.laptop), was);
    set_clock(&t.laptop, 0);
    takes_it("the laptop takes it", &t.laptop, &t.home).await;
    assert!(!t.laptop.roster().unwrap().lists(&t.tower_id));

    // the home computer's clock, a month behind: a change is taken by its number, and the list counts as too old
    // until the clock is right
    let device = DeviceKey::generate().id();
    set_clock(&t.home, -30 * DAY);
    rt.home.as_ref().unwrap().paired.add(a_phone(device, 1)).unwrap();
    t.home.publish_now().await;
    takes_it("the laptop takes the change", &t.laptop, &t.home).await;
    assert!(t.laptop.roster().unwrap().lists(&device) && old(&t.laptop));
    set_clock(&t.home, 0);
    t.home.publish_now().await;
    takes_it("the laptop takes it with today's date", &t.laptop, &t.home).await;
    assert!(!old(&t.laptop));
    for k in [&t.home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

#[test]
fn the_lists_a_home_has_used_are_kept_and_of_the_others_the_newest_of_each_home() {
    let key = DeviceKey::generate();
    let signed = |restore: Option<u64>, epoch: u64, seq: u64| {
        let body = Body {
            home: key.id(),
            home_name: "Home".into(),
            restore: restore.map(|id| roster::Restore { at: 1_700_000_000, id }),
            epoch,
            turn: 0,
            seq,
            since: None,
            at: 1_700_000_000,
            relay: None,
            devices: vec![],
        };
        Arc::new(roster::sign(&key, body).unwrap())
    };
    let kept = |r: &Arc<Roster>, told| home::Witness { list: r.envelope.clone(), told };
    let told = Some(Claim { restore: None, epoch: 3, turn: 9 });
    // 20 used ones, and 20 that no home here had a use for
    let mut old: Vec<_> = (100..120).map(|id| kept(&signed(Some(id), 1, 5), None)).collect();
    old.extend((200..220).map(|id| kept(&signed(Some(id), 1, 5), told)));
    let out = home::keep(&key.id(), &[signed(Some(1), 2, 1)], old.clone());
    assert_eq!(out.iter().filter(|w| w.told.is_some()).count(), 20);
    let unused: Vec<_> = out.iter().filter(|w| w.told.is_none()).cloned().collect();
    assert_eq!(unused.len(), 16);
    assert_eq!(unused[0], kept(&signed(Some(1), 2, 1), None), "what is held now comes first");
    assert_eq!(unused[1..], old[..15], "and what was kept longest goes");

    // a newer list of a home whose last one was used takes its place, and an older one doesn't
    let newer = signed(Some(200), 1, 6);
    let out = home::keep(&key.id(), std::slice::from_ref(&newer), vec![old[20].clone()]);
    assert_eq!(out, [kept(&newer, told)]);
    let out = home::keep(&key.id(), &[signed(Some(200), 1, 4)], vec![old[20].clone()]);
    assert_eq!(out, [old[20].clone()]);
    // versions before claims say nothing but the epoch: two of those may be two homes
    assert_eq!(home::keep(&key.id(), &[signed(None, 2, 9), signed(None, 1, 7), signed(None, 1, 8)], vec![]).len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_home_that_is_restored_where_it_was_takes_the_removals_from_its_own_last_list() {
    let t = three().await;
    let backup = t.home.home_backup(None).await.unwrap();
    let (file, code) = (PathBuf::from(backup["file"].as_str().unwrap()), backup["code"].as_str().unwrap());
    t.tower.shutdown().await;
    t.laptop.shutdown().await;
    t.home.remove(&t.tower_id).await.unwrap();
    until("the list is signed without it", || t.home.roster().is_some_and(|r| r.device(&t.tower_id).is_none())).await;
    // a trial restore elsewhere made this one step back
    let key = DeviceKey::load(&t.hd.join("device.key")).unwrap().unwrap().0;
    let mut body = t.home.roster().unwrap().body.clone();
    (body.restore, body.epoch) = (Some(TRIAL), 2);
    let trial = roster::sign(&key, body).unwrap().envelope;
    answers_as_home(&t.home, &trial);
    looking("it stopped", &[&t.home], || !is_home(&t.home)).await;
    t.home.home_restore(&file, code).await.unwrap();
    looking("the removal is taken", &[&t.home], || {
        is_home(&t.home) && t.home.devices().is_ok_and(|d| d.len() == 1 && d[0].id != t.tower_id)
    })
    .await;
    let kept = t.hd.join("home-witness.json");
    until("it is noted that the list was used", || home::witnesses(&kept).iter().any(|w| w.told.is_some())).await;

    // nobody has looked at the list of devices since: the status, home status and the apps say so until somebody has
    let says = || t.home.status().unwrap().problems.iter().any(|p| p == home::CHECK);
    assert!(says());
    let (_, v) = control(&t.home, "GET", "/home/status", None).await;
    assert_eq!(v["check"]["line"], home::CHECK);
    assert_eq!(control(&t.home, "GET", "/devices", None).await.1["check"], true);
    let (status, v) = control(&t.home, "POST", "/home/checked", Some(json!({}))).await;
    assert_eq!((status, &v["ok"]), (200, &json!(true)), "{v}");
    assert!(!says());
    assert_eq!(control(&t.home, "GET", "/devices", None).await.1["check"], false);
    assert!(control(&t.home, "GET", "/home/status", None).await.1["check"].is_null());

    // the same backup once more, in the same place. More lists than are kept came by in between, none of them used
    let used: Vec<_> = home::witnesses(&kept).into_iter().filter(|w| w.told.is_some()).collect();
    let mut body = t.home.roster().unwrap().body.clone();
    let at = body.restore.unwrap().at;
    let list = |b: &Body| roster::sign(&key, b.clone()).unwrap().envelope;
    let many = (100..120).map(|id| {
        let restore = Some(roster::Restore { at: 1_700_000_000, id });
        home::Witness { list: list(&Body { restore, ..body.clone() }), told: None }
    });
    let lists: Vec<_> = many.chain(used).collect();
    std::fs::write(&kept, serde_json::to_vec(&lists).unwrap()).unwrap();
    body.restore = Some(roster::Restore { at: at + 1, id: 1 });
    answers_as_home(&t.home, &list(&body));
    looking("it stopped again", &[&t.home], || !is_home(&t.home)).await;
    let before = Paired::load(&t.hd.join("paired.json")).list().len();
    t.home.home_restore(&file, code).await.unwrap();
    looking("the removal is taken once more", &[&t.home], || {
        is_home(&t.home) && t.home.devices().is_ok_and(|d| d.len() == before && d.iter().all(|d| d.id != t.tower_id))
    })
    .await;
    assert!(says(), "and the list is to be looked at again");

    // what an older version kept is one list, and one of today is read by it
    let read: Vec<Envelope> = serde_json::from_slice(&std::fs::read(&kept).unwrap()).unwrap();
    assert_eq!(read, lists_in(&kept));
    std::fs::write(&kept, serde_json::to_vec(&trial).unwrap()).unwrap();
    assert_eq!(lists_in(&kept), [trial]);
    t.home.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restored_home_goes_above_whatever_an_older_version_answers_with_and_restoring_again_goes_above_that() {
    let t = three().await;
    let backup = t.home.home_backup(None).await.unwrap();
    let (file, code) = (PathBuf::from(backup["file"].as_str().unwrap()), backup["code"].as_str().unwrap());
    let key = DeviceKey::load(&t.hd.join("device.key")).unwrap().unwrap().0;
    let body = t.home.roster().unwrap().body.clone();
    let list = |b: Body| roster::sign(&key, b).unwrap().envelope;
    let nd = scratch("new");
    let bind = free_port().await;
    let (new, _) = able(&nd, t.hub, t.server, bind).await;
    new.home_restore(&file, code).await.unwrap();
    new.shutdown().await;
    // (the week in which it takes changes is over)
    bend(&nd, |v| v["restored"] = 1000.into());
    let (new, _) = able(&nd, t.hub, t.server, bind).await;
    looking("it is home", &[&new], || is_home(&new) && epoch_of(&new) == 2).await;

    // an older version knows epochs only
    let older = list(Body { epoch: 5, ..body.clone() });
    assert_eq!(new.home_sees(&older), Err(RosterError::NotUsed));
    until("its list has a higher epoch", || epoch_of(&new) == 6).await;
    assert!(is_home(&new) && note_why(&nd).is_none());
    assert_eq!(new.devices().unwrap().len(), 2, "nothing else is taken from that list any more");
    // a computer that carries that list gets the one from here for it, and nobody else does
    let shown = |e: &Envelope| new.home_shown(&serde_json::to_vec(e).unwrap());
    let answer: Envelope = serde_json::from_slice(&shown(&older).unwrap()).unwrap();
    assert_eq!(roster::verify(&answer, &t.id, None).unwrap().body.epoch, 6);
    assert!(shown(&list(body.clone())).is_none());
    // another home is told the claim here and no device
    let as_home = |e: &Envelope| {
        let ask = json!({"v": e.v, "body": e.body, "sig": e.sig, "as_home": true});
        new.home_shown(ask.to_string().as_bytes())
    };
    let answer: Envelope = serde_json::from_slice(&as_home(&older).unwrap()).unwrap();
    let mine = roster::verify_claim(&answer, &t.id).unwrap();
    assert!(mine.epoch == 6 && mine.restore.is_some());

    // a later restore, by a clock that is two hours ahead: its list isn't taken, but it is home
    let restore = Some(roster::Restore { at: unix_now() + 7200, id: 1 });
    let ahead = list(Body { restore, epoch: 2, at: unix_now() + 7200, ..body.clone() });
    assert_eq!(new.home_sees(&ahead), Err(RosterError::NotUsed));
    assert!(note_why(&nd).is_none() && claimed(&new), "somebody only carried it here");
    let _ = as_home(&ahead);
    assert_eq!(note_why(&nd).as_deref(), Some("superseded"));
    // it says nothing while it steps back that would make another one step back
    assert!(as_home(&older).is_none() && shown(&older).is_none());

    // a person who wants this one restores here again: that is above what it stepped back for
    looking("it stopped", &[&new], || !is_home(&new)).await;
    new.home_restore(&file, code).await.unwrap();
    looking("it is home again", &[&new], || is_home(&new)).await;
    let _ = new.home_sees(&ahead);
    assert!(is_home(&new) && note_why(&nd).is_none());
    for k in [&new, &t.home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backup_rejects_a_destination_under_scratch() {
    let t = three().await;
    let folder = t.hd.join("home-outgoing/nested");
    std::fs::create_dir_all(&folder).unwrap();
    let out = folder.join("keep.sbk");
    std::fs::write(&out, b"keep").unwrap();
    assert!(t.home.home_backup(Some(out.clone())).await.is_err());
    assert_eq!(std::fs::read(out).unwrap(), b"keep");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restore_write_failures_leave_the_running_role_alone() {
    let t = three().await;
    let backup = t.home.home_backup(None).await.unwrap();
    let file = PathBuf::from(backup["file"].as_str().unwrap());
    let code = backup["code"].as_str().unwrap();
    for step in ["restore journal", "restore key"] {
        *t.tower.kit.full_at.lock().unwrap() = Some(step);
        let before = t.tower.runtime().unwrap();
        let error = t.tower.home_restore(&file, code).await.unwrap_err();
        assert!(error.text.contains("disk is full"));
        assert!(Arc::ptr_eq(&before, &t.tower.runtime().unwrap()));
        assert_eq!(key_id(&t.td), Some(t.tower_id));
        assert!(!t.td.join("home-arrive.json").exists());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stalled_move_releases_the_archive_and_lock() {
    let t = three().await;
    let body = axum::body::Body::from_stream(futures_util::stream::pending::<Result<Vec<u8>, std::io::Error>>());
    let receive = t.tower.take_state("", "", body, Duration::from_millis(10));
    let error = tokio::time::timeout(Duration::from_secs(3), receive).await.unwrap().unwrap_err();
    assert!(error.text.contains("stalled"));
    assert!(!t.td.join("home-incoming/state.tar").exists());
    assert!(t.tower.kit.one.try_lock().is_ok());
}

#[tokio::test]
async fn a_failed_status_check_does_not_report_an_idle_destination() {
    let dir = scratch("status");
    let folders = Folders { config: dir.clone(), state: dir.clone() };
    let mover = FakeMover { status_fails: true, ..FakeMover::default() };
    let kit = Kit::with(folders, Arc::new(mover), Arc::new(FakeParts::default()));
    let shared = computer(&dir, free_port().await, free_port().await).await.with_kit(kit);
    let taker = home::Taker { shared: Arc::downgrade(&shared), home: DeviceKey::generate().id() };
    assert_eq!(own::Moves::status(&taker).await.unwrap_err().1, "damaged");
    shared.shutdown().await;
}

#[tokio::test]
async fn an_unreadable_arrival_record_or_key_keeps_the_takeover_pending() {
    let dir = scratch("arrival");
    let (shared, _) = able(&dir, free_port().await, free_port().await, free_port().await).await;
    let path = dir.join("home-arrive.json");
    std::fs::write(&path, b"{").unwrap();
    assert_eq!(shared.settle_locked().await.unwrap_err().kind, "damaged");
    assert!(shared.kit.arriving());

    let record = json!({"v": 1, "state": "committing", "home": DeviceKey::generate().id(), "epoch": 2});
    for (field, value) in [("state", json!("unknown")), ("v", json!(2))] {
        let mut newer = record.clone();
        newer[field] = value;
        std::fs::write(&path, newer.to_string()).unwrap();
        assert_eq!(shared.settle_locked().await.unwrap_err().kind, "damaged");
        assert!(shared.kit.arriving());
    }
    std::fs::write(&path, record.to_string()).unwrap();
    let key = dir.join("device.key.home");
    let other = DeviceKey::generate();
    std::fs::write(&key, other.secret_bytes()).unwrap();
    assert_eq!(shared.settle_locked().await.unwrap_err().kind, "damaged");
    assert_eq!(std::fs::read(&key).unwrap().as_slice(), other.secret_bytes().as_slice());
    assert!(shared.kit.arriving());
    std::fs::write(&key, b"short").unwrap();
    assert_eq!(shared.settle_locked().await.unwrap_err().kind, "unreadable");
    assert!(shared.kit.arriving());
    std::fs::remove_file(key).unwrap();
    assert!(!shared.settle_locked().await.unwrap());
    assert!(!shared.kit.arriving());
    shared.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_damaged_backup_key_is_not_replaced_with_a_new_code() {
    let t = three().await;
    let path = t.hd.join("backup.key");
    let damaged = json!({"v": 1, "salt": "short", "key": "short"}).to_string();
    std::fs::write(&path, &damaged).unwrap();
    assert_eq!(t.home.home_backup(None).await.unwrap_err().kind, "unreadable");
    assert_eq!(std::fs::read_to_string(path).unwrap(), damaged);
    assert_eq!(t.home.home_status()["backup"]["code_waits"], false);
    for k in [&t.home, &t.tower, &t.laptop] {
        k.shutdown().await;
    }
}
