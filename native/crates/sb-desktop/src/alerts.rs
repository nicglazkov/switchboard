//! Notifications from the server's list of alerts (#158): a chat asks something, or finished a long turn. The server
//! decides what is news, so every device agrees on it. This keeps what was told here and what may still be on screen.

use sb_core::api::ApiAlert;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::Duration;

#[derive(Default)]
pub struct Alerts {
    /// The ids that are no news any more. None until the first list: what is open then was there before the app.
    told: Option<HashSet<String>>,
    /// What may still be on screen: the chat (a notification's tag) and its alert's id. No id yet: the app told of it by
    /// itself.
    shown: HashMap<String, String>,
    /// Chats the app told of by itself that the server hasn't listed yet: it takes some seconds, or until quiet hours end.
    early: HashSet<String>,
    /// The chats that wait and are no news any more, for when the app has to go on by itself.
    heard: HashSet<String>,
}

/// What one list changes: notifications to take back (by tag), then the ones to post.
#[derive(Debug, Default, PartialEq)]
pub struct Step {
    pub gone: Vec<String>,
    pub new: Vec<ApiAlert>,
}

impl Alerts {
    /// `asks`: questions are told from this list; else the app sees them for itself, and only the rest is news here.
    /// `own`: chats this app told of by its own comparison while there was no list (the home computer was away).
    /// `waits`: the chats that wait for the person now.
    pub fn step(
        &mut self,
        list: &[ApiAlert],
        asks: bool,
        own: Option<HashSet<String>>,
        waits: &HashSet<String>,
    ) -> Step {
        let first = self.told.is_none();
        let told = self.told.get_or_insert_default();
        let mut out = Step::default();
        let continuing = own.is_some();
        if first && !continuing {
            self.heard.extend(waits.iter().cloned());
        }
        for k in own.into_iter().flatten() {
            self.shown.insert(k.clone(), String::new());
            self.heard.insert(k.clone());
            self.early.insert(k);
        }
        for a in list {
            let (key, ask) = (a.key(), a.kind == "ask");
            let known = ask && self.early.remove(&key);
            if known {
                self.shown.insert(key.clone(), a.id.clone());
            }
            // The list and board can change on different polls. An answered chat
            // stays quiet. If the list arrived first, its ID is still new next poll.
            if ask && asks && !first && !known && !waits.contains(&key) {
                continue;
            }
            if ask {
                self.heard.insert(key);
            }
            // A first server list after local polling is not the first board.
            let news = !first || (continuing && ask && waits.contains(&a.key()));
            if told.insert(a.id.clone()) && news && !known && (asks || !ask) {
                out.new.push(a.clone());
            }
        }
        self.early.retain(|k| waits.contains(k));
        self.heard.retain(|k| waits.contains(k));
        let open: HashSet<&str> = list.iter().map(|a| a.id.as_str()).collect();
        let early = &self.early;
        self.shown.retain(|key, id| {
            let stays = open.contains(id.as_str()) || (id.is_empty() && early.contains(key));
            if !stays {
                out.gone.push(key.clone());
            }
            stays
        });
        out
    }

    /// The chats a person was told of that still wait: where the app's own way starts when the list goes.
    pub fn heard(&self) -> HashSet<String> {
        self.heard.clone()
    }

    // An alert can arrive one poll before its chat. Let the next list offer it again
    // only if it is still open. Keep the first-load and local handoff rules in step.
    pub fn defer_alert(&mut self, a: &ApiAlert) {
        if let Some(told) = &mut self.told {
            told.remove(&a.id);
        }
        if a.kind == "ask" {
            self.heard.remove(&a.key());
        }
    }

    pub fn posted(&mut self, a: &ApiAlert) {
        self.shown.insert(a.key(), a.id.clone());
    }
}

/// A chat can report completion to its sender. Only a real prompt can need a person then.
pub fn for_person(kind: &str, sent: bool, needs: bool) -> bool {
    match kind {
        "ask" => !sent || needs,
        "finished" => !sent,
        _ => false,
    }
}

pub fn session_link(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let (scheme, rest) = trimmed.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("switchboard") {
        return None;
    }
    // Board destinations have no colon, so they cannot collide with a chat key.
    if rest.strip_suffix('/').unwrap_or(rest).eq_ignore_ascii_case("needs") {
        return Some("needs".into());
    }
    let (host, path) = rest.split_once('/')?;
    if !host.eq_ignore_ascii_case("session") {
        return None;
    }
    let (machine, sid) = path.split_once('/')?;
    if [machine, sid].iter().any(|part| {
        part.is_empty()
            || part.len() > 128
            || !part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    }) {
        return None;
    }
    Some(format!("{machine}:{sid}"))
}

/// A notification with hidden text omits the computer. Never guess between copies.
pub fn resolve_chat<'a>(key: &str, keys: impl Iterator<Item = &'a str>, complete: bool) -> Option<String> {
    let Some(sid) = key.strip_prefix("-:") else { return Some(key.to_owned()) };
    if !complete {
        return None;
    }
    let mut matches = keys.filter(|k| k.split_once(':').is_some_and(|(_, id)| id == sid));
    let first = matches.next()?;
    matches.next().is_none().then(|| first.to_owned())
}

#[test]
fn hidden_chat_links_require_one_match() {
    let keys = ["desk:one", "server:one", "server:two"];
    assert_eq!(resolve_chat("-:two", keys.into_iter(), true).as_deref(), Some("server:two"));
    assert_eq!(resolve_chat("-:two", keys.into_iter(), false), None);
    assert_eq!(resolve_chat("server:two", keys.into_iter(), false).as_deref(), Some("server:two"));
    assert_eq!(resolve_chat("-:one", keys.into_iter(), true), None);
    assert_eq!(resolve_chat("-:none", keys.into_iter(), true), None);
    assert_eq!(resolve_chat("desk:one", keys.into_iter(), true).as_deref(), Some("desk:one"));
}

/// Keeps the single-instance session-link port file clean when the app exits (#208).
#[cfg_attr(target_os = "macos", allow(dead_code))] // (macOS hands links to the app that runs already)
pub struct LinkGuard {
    path: PathBuf,
    content: String,
    addr: SocketAddr,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for LinkGuard {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(100));
        if std::fs::read_to_string(&self.path).ok().as_deref() == Some(self.content.as_str()) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

// A plain Windows launch must also work during setup, before chat links
// can be processed. This internal request is never a public session URL.
#[cfg(any(windows, test))]
pub static ACTIVATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(any(windows, test))]
pub fn try_activate(port_file: &Path, args: &[String]) -> bool {
    args.is_empty() && forward(port_file, "activate")
}

/// Forward a `switchboard://session/...` URL to an already-running desktop instance on loopback (#208).
/// Returns true only when the running instance verified our token and acknowledged the handoff.
#[cfg_attr(target_os = "macos", allow(dead_code))] // (macOS hands links to the app that runs already)
pub fn try_forward_link(port_file: &Path, url: &str) -> bool {
    if session_link(url).is_none() {
        return false;
    }
    forward(port_file, url)
}

fn forward(port_file: &Path, url: &str) -> bool {
    let Ok(raw) = std::fs::read_to_string(port_file) else {
        return false;
    };
    let mut parts = raw.split_whitespace();
    let Some(port) = parts.next().and_then(|s| s.parse::<u16>().ok()).filter(|p| *p > 0) else {
        return false;
    };
    let Some(token) = parts.next().filter(|t| !t.is_empty() && t.len() <= 128) else {
        return false;
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(250)) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    if writeln!(stream, "{token} {url}").is_err() || stream.flush().is_err() {
        return false;
    }
    let mut reply = String::new();
    let mut reader = BufReader::new(stream.take(32));
    reader.read_line(&mut reply).is_ok() && reply.trim() == "OK"
}

/// Listen on loopback for `switchboard://session/...` links forwarded by another launch on Windows/Linux (#208).
#[cfg_attr(target_os = "macos", allow(dead_code))] // (macOS hands links to the app that runs already)
pub fn start_link_listener(port_file: PathBuf, tx: Sender<String>) -> Option<LinkGuard> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
    let addr = listener.local_addr().ok()?;
    let port = addr.port();
    let token = sb_core::talk::new_id();
    let content = format!("{port} {token}\n");
    if let Some(parent) = port_file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if std::fs::symlink_metadata(&port_file).is_ok_and(|m| m.file_type().is_symlink()) {
        return None;
    }
    let tmp = port_file.with_extension(format!("tmp-{}", sb_core::talk::new_id()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).ok()?;
        if f.write_all(content.as_bytes()).is_err() || f.sync_all().is_err() {
            let _ = std::fs::remove_file(&tmp);
            return None;
        }
    }
    #[cfg(not(unix))]
    {
        if std::fs::write(&tmp, content.as_bytes()).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return None;
        }
    }
    if std::fs::rename(&tmp, &port_file).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    let guard = LinkGuard { path: port_file, content, addr, stop: Default::default() };
    let stop = guard.stop.clone();
    let want = token.clone();
    std::thread::Builder::new()
        .name("sb-link-ipc".into())
        .spawn(move || {
            for incoming in listener.incoming() {
                if stop.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                let Ok(stream) = incoming else {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                let Ok(mut reply) = stream.try_clone() else {
                    continue;
                };
                let mut line = String::new();
                let mut reader = BufReader::new(stream.take(512));
                if reader.read_line(&mut line).is_err() {
                    continue;
                }
                let mut parts = line.trim().splitn(2, ' ');
                let tok = parts.next().unwrap_or("");
                let url = parts.next().unwrap_or("");
                if tok != want {
                    continue;
                }
                #[cfg(any(windows, test))]
                if url == "activate" {
                    ACTIVATE.store(true, std::sync::atomic::Ordering::Release);
                    let _ = reply.write_all(b"OK\n");
                    continue;
                }
                let Some(key) = session_link(url) else {
                    continue;
                };
                if tx.send(key).is_ok() {
                    let _ = reply.write_all(b"OK\n");
                }
            }
        })
        .ok()?;
    Some(guard)
}

#[cfg(test)]
#[test]
fn messages_between_chats_stay_quiet() {
    assert!(!for_person("finished", true, false));
    assert!(!for_person("ask", true, false));
    assert!(!for_person("message", false, true));
    assert!(for_person("ask", true, true));
    assert!(for_person("finished", false, false));
}

#[cfg(test)]
#[test]
fn only_chat_links_target_a_tab() {
    let sid = "00000000-0000-0000-0000-000000000001";
    assert_eq!(session_link(&format!("switchboard://session/a/{sid}")), Some(format!("a:{sid}")));
    assert_eq!(session_link(&format!("  SWITCHBOARD://session/a/{sid}\n")), Some(format!("a:{sid}")));
    assert_eq!(session_link("switchboard://session/work-1/s_2"), Some("work-1:s_2".into()));
    assert_eq!(session_link("switchboard://session/work/../x"), None);
    assert_eq!(session_link("switchboard://session/work/x?resume=1"), None);
    assert_eq!(session_link("switchboard://pair/1"), None);
    assert_eq!(session_link("switchboard://SESSION/-/x").as_deref(), Some("-:x"));
    assert_eq!(session_link("switchboard://needs").as_deref(), Some("needs"));
    assert_eq!(session_link("switchboard://NEEDS/").as_deref(), Some("needs"));
    assert_eq!(session_link("switchboard://needs?run=1"), None);
    assert_eq!(session_link(&format!("switchboard://session/a/{sid}/more")), None);
}

#[cfg(test)]
#[test]
fn link_listener_forwards_valid_session_links_and_rejects_bad_ones() {
    let dir = std::env::temp_dir().join(format!("sb-link-test-{}", sb_core::talk::new_id()));
    let port_file = dir.join("link-port");
    // Missing port file falls back cleanly
    assert!(!try_forward_link(&port_file, "switchboard://session/studio/s1"));

    let (tx, rx) = std::sync::mpsc::channel();
    let guard = start_link_listener(port_file.clone(), tx).expect("listener starts");
    assert!(try_forward_link(&port_file, "switchboard://session/studio/s1"));
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).ok().as_deref(), Some("studio:s1"));
    assert!(try_forward_link(&port_file, "switchboard://needs"));
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).ok().as_deref(), Some("needs"));
    // Opening from Start raises the existing window without queuing a chat.
    assert!(!try_forward_link(&port_file, "activate"));
    assert!(try_activate(&port_file, &[]));
    assert!(ACTIVATE.swap(false, std::sync::atomic::Ordering::Acquire));
    // Pairing links are rejected without forwarding
    assert!(!try_forward_link(&port_file, "switchboard://pair/1"));
    assert!(rx.try_recv().is_err());

    drop(guard);
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Err(std::sync::mpsc::RecvTimeoutError::Disconnected));
    #[cfg(unix)]
    {
        let target = dir.join("other");
        let _ = std::fs::write(&target, b"keep");
        let sym = dir.join("sym-port");
        let _ = std::os::unix::fs::symlink(&target, &sym);
        let (tx2, _rx2) = std::sync::mpsc::channel();
        assert!(start_link_listener(sym, tx2).is_none());
        assert_eq!(std::fs::read(&target).unwrap(), b"keep");
    }
    assert!(!port_file.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(id: &str, sid: &str) -> ApiAlert {
        ApiAlert { id: id.into(), machine: "studio".into(), sid: sid.into(), kind: "ask".into(), ..Default::default() }
    }

    fn chats(sids: &[&str]) -> HashSet<String> {
        sids.iter().map(|s| format!("studio:{s}")).collect()
    }

    /// A list in which every chat of `waits` waits: the ids of what is new, and the chats whose notification goes.
    fn step(al: &mut Alerts, list: &[ApiAlert], own: Option<&[&str]>, waits: &[&str]) -> (Vec<String>, Vec<String>) {
        let s = al.step(list, true, own.map(chats), &chats(waits));
        s.new.iter().for_each(|a| al.posted(a));
        let mut gone = s.gone;
        gone.sort();
        (s.new.into_iter().map(|a| a.id).collect(), gone)
    }

    fn is(new: &[&str], gone: &[&str]) -> (Vec<String>, Vec<String>) {
        (new.iter().map(|s| s.to_string()).collect(), gone.iter().map(|s| format!("studio:{s}")).collect())
    }

    #[test]
    fn a_late_chat_can_still_notify_once_while_the_question_is_open() {
        let mut al = Alerts::default();
        step(&mut al, &[], None, &[]);
        let list = [a("1", "x")];
        let late = al.step(&list, true, None, &chats(&["x"]));
        al.defer_alert(&late.new[0]);
        assert!(al.heard().is_empty());
        assert_eq!(step(&mut al, &list, None, &["x"]), is(&["1"], &[]));
        assert_eq!(step(&mut al, &list, None, &["x"]), is(&[], &[]));
    }

    #[test]
    fn a_question_needs_both_the_alert_and_a_waiting_chat() {
        let mut al = Alerts::default();
        step(&mut al, &[], None, &[]);
        let list = [a("1", "x")];
        assert_eq!(step(&mut al, &list, None, &[]), is(&[], &[]));
        assert_eq!(step(&mut al, &list, None, &["x"]), is(&["1"], &[]));
        assert_eq!(step(&mut al, &list, None, &["x"]), is(&[], &[]));
    }

    #[test]
    fn first_server_list_honors_the_previous_local_board() {
        let mut al = Alerts::default();
        let list = [a("1", "x"), a("2", "y"), ApiAlert { kind: "finished".into(), ..a("3", "z") }];
        assert_eq!(step(&mut al, &list, Some(&["x"]), &["x", "y"]), is(&["2"], &[]));
        assert_eq!(step(&mut al, &list, None, &["x", "y"]), is(&[], &[]));
    }

    #[test]
    fn completion_can_arrive_before_the_chat() {
        let mut al = Alerts::default();
        step(&mut al, &[], None, &[]);
        let list = [ApiAlert { kind: "finished".into(), ..a("1", "x") }];
        let first = al.step(&list, true, None, &chats(&[]));
        al.defer_alert(&first.new[0]);
        assert_eq!(step(&mut al, &list, None, &[]), is(&["1"], &[]));
        assert_eq!(step(&mut al, &list, None, &[]), is(&[], &[]));
    }

    #[test]
    fn remote_dismissal_clears_both_desktops_without_replaying_on_reconnect() {
        let mut clients = [Alerts::default(), Alerts::default()];
        for client in &mut clients {
            step(client, &[], None, &[]);
            assert_eq!(step(client, &[a("1", "x")], None, &["x"]), is(&["1"], &[]));
            assert_eq!(step(client, &[], None, &["x"]), is(&[], &["x"]));
            assert_eq!(step(client, &[a("1", "x")], None, &["x"]), is(&[], &[]));
            assert_eq!(step(client, &[a("2", "x")], None, &["x"]), is(&["2"], &[]));
        }
    }

    #[test]
    fn each_alert_is_told_once_and_taken_back_when_it_leaves() {
        let mut al = Alerts::default();
        assert_eq!(step(&mut al, &[a("1", "x")], None, &["x"]), is(&[], &[]), "it was open before the app");
        assert_eq!(step(&mut al, &[a("2", "y"), a("1", "x")], None, &["x", "y"]), is(&["2"], &[]));
        let mut worded = a("2", "y");
        worded.text = "Other words".into();
        assert_eq!(step(&mut al, &[worded], None, &["y"]), is(&[], &[]), "the same question");
        assert_eq!(step(&mut al, &[], None, &[]), is(&[], &["y"]), "answered on another device");
        assert_eq!(step(&mut al, &[a("2", "y")], None, &["y"]), is(&[], &[]), "back again is no news");
    }

    #[test]
    fn a_question_the_app_tells_of_itself_is_not_told_from_the_list_too() {
        let mut al = Alerts::default();
        let list = [a("1", "x"), ApiAlert { kind: "finished".into(), ..a("2", "y") }];
        al.step(&[], false, None, &chats(&[]));
        let s = al.step(&list, false, None, &chats(&["x"]));
        assert_eq!(s.new, [list[1].clone()]);
        assert_eq!(al.step(&list, true, None, &chats(&["x"])).new, [], "nor later");
    }

    #[test]
    fn a_chats_next_question_takes_the_place_of_the_last() {
        let mut al = Alerts::default();
        step(&mut al, &[], None, &[]);
        step(&mut al, &[a("1", "x")], None, &["x"]);
        assert_eq!(step(&mut al, &[a("2", "x")], None, &["x"]), is(&["2"], &["x"]));
    }

    #[test]
    fn what_was_told_while_the_home_computer_was_away_is_not_told_again() {
        let mut al = Alerts::default();
        step(&mut al, &[], None, &[]);
        let back = step(&mut al, &[a("1", "x"), a("2", "y")], Some(&["x", "z", "late"]), &["x", "y", "late"]);
        assert_eq!(back, is(&["2"], &["z"]), "z was answered meanwhile");
        // the server lists a question only after some seconds
        assert_eq!(step(&mut al, &[a("3", "late")], None, &["late"]), is(&[], &["x", "y"]));
        assert_eq!(step(&mut al, &[a("4", "late")], None, &["late"]), is(&["4"], &["late"]), "its next one is news");
    }

    #[test]
    fn when_the_list_goes_only_what_was_told_counts_as_told() {
        let mut al = Alerts::default();
        step(&mut al, &[], None, &["old"]);
        step(&mut al, &[a("1", "x")], None, &["old", "x", "young"]);
        assert_eq!(al.heard(), chats(&["old", "x"]), "young wasn't listed yet: the app still has to tell of it");
        step(&mut al, &[], None, &["x", "young"]);
        assert_eq!(al.heard(), chats(&["x"]), "dismissed is told, answered is over");
    }
}

#[test]
fn update_restart_bypasses_the_exiting_window() {
    let dir = std::env::temp_dir().join(format!("sb-relaunch-{}", sb_core::talk::new_id()));
    let port = dir.join("link-port");
    let (tx, _rx) = std::sync::mpsc::channel();
    let guard = start_link_listener(port.clone(), tx).unwrap();
    assert!(!try_activate(&port, &["--after-update".into()]));
    drop(guard);
    std::fs::remove_dir_all(dir).unwrap();
}
