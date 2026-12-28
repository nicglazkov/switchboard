//! What a person typed into a chat's text box and hasn't sent (chatpage.rs). It is kept for the chat it was typed in,
//! also when the tab is closed or the app quits, until it was sent or emptied, and for 30 days at most.
//!
//! It stays on this computer, in a file only this user can read. Nothing here goes to the server, a log or a crash
//! report, so none of these types can be printed.

use std::collections::BTreeMap;
use std::path::PathBuf;

use sb_core::durable;
use serde::{Deserialize, Serialize};

/// The most that is written down for one chat, in bytes. The box takes more and says at once that it isn't kept.
pub const MAX: usize = 1024 * 1024;
const KEEP_S: f64 = 30.0 * 86400.0;

#[derive(Clone, Serialize, Deserialize)]
struct Text {
    text: String,
    // A draft written in Chat must not be pasted into Terminal on reconnect.
    #[serde(default)]
    in_chat: bool,
    /// When it last changed.
    at: f64,
}

#[derive(Default)]
pub struct Typed {
    path: Option<PathBuf>,
    by: BTreeMap<String, Text>,
    /// How many were too old to stay in the file when that was last looked at.
    stale: usize,
    /// Something was typed since the file was last written.
    behind: bool,
}

fn fresh(t: &Text, now: f64) -> bool {
    now - t.at < KEEP_S
}

/// Beside the settings. On Windows those may follow the person to another computer, so there it is with the cache.
pub fn path(settings: &std::path::Path) -> PathBuf {
    let here = if cfg!(windows) && std::env::var_os("SB_SETTINGS").is_none() {
        sb_core::cache::default_dir().and_then(|d| d.parent().map(PathBuf::from))
    } else {
        None
    };
    here.or_else(|| settings.parent().map(PathBuf::from)).unwrap_or_default().join("typed.json")
}

impl Typed {
    pub fn load(path: Option<PathBuf>, now: f64) -> Typed {
        let Some(p) = path else { return Typed::default() };
        let (by, _) = durable::Store::new(&p).private().load_json::<BTreeMap<String, Text>>();
        // (a damaged one is put aside by the store, and nobody would ever clear that up)
        for bad in durable::bads(&p) {
            let _ = std::fs::remove_file(p.with_file_name(bad));
        }
        let mut t = Typed { path: Some(p), by: by.unwrap_or_default(), stale: 0, behind: false };
        let had = t.by.len();
        t.by.retain(|_, x| fresh(x, now));
        if t.by.len() != had {
            t.save(now);
        }
        t
    }

    pub fn adopt_legacy(&mut self) {
        let old: Vec<_> = self.by.keys().filter(|k| !k.contains('\0')).cloned().collect();
        for key in old {
            if let Some(text) = self.by.remove(&key) {
                self.by.entry(format!("\0{key}")).or_insert(text);
                self.behind = true;
            }
        }
    }

    /// A crash can leave the previous draft beside its already durable outgoing message.
    pub fn reconcile(&mut self, pending: &[sb_core::talk::Unsent], now: f64) {
        let mut changed = false;
        for u in pending {
            if self.by.get(&u.chat).is_some_and(|t| t.at <= u.at && t.text.trim() == u.text) {
                self.by.remove(&u.chat);
                changed = true;
            }
        }
        if changed {
            self.save(now);
        }
    }

    pub fn get(&self, chat: &str) -> Option<&str> {
        self.by.get(chat).map(|t| t.text.as_str())
    }

    /// What is in the box of `chat` now. Nothing but blanks: nothing is kept, and that is written down at once. Text
    /// waits for `flush`, after a pause in typing or as the app quits.
    pub fn put(&mut self, chat: &str, text: &str, now: f64) {
        if text.trim().is_empty() {
            if self.by.remove(chat).is_none() {
                return;
            }
            self.save(now);
        } else {
            self.by.insert(chat.to_string(), Text { text: text.to_string(), at: now, in_chat: false });
            self.behind = true;
        }
    }

    /// `text` is in the terminal. What was written after it since is still to go.
    pub fn taken(&mut self, chat: &str, text: &str, now: f64) {
        if let Some(rest) = self.get(chat).and_then(|t| t.strip_prefix(text)).map(str::to_string) {
            let in_chat = self.in_chat(chat);
            self.put(chat, &rest, now);
            if in_chat {
                self.keep_in_chat(chat);
            }
        }
    }

    pub fn keep_in_chat(&mut self, chat: &str) {
        if let Some(t) = self.by.get_mut(chat) {
            t.in_chat = true;
            self.behind = true;
        }
    }

    pub fn in_chat(&self, chat: &str) -> bool {
        self.by.get(chat).is_some_and(|t| t.in_chat)
    }

    pub fn flush(&mut self, now: f64) {
        if self.behind {
            self.save(now);
        }
    }

    /// The text of `from` belongs to `to` from now on (a summary's new chat), after what is there already.
    pub fn carry(&mut self, from: &str, to: &str, now: f64) {
        if from == to {
            return;
        }
        let Some(t) = self.by.remove(from) else { return };
        match self.by.get_mut(to) {
            Some(has) => {
                has.text = format!("{}\n\n{}", has.text, t.text);
                has.at = now;
                has.in_chat |= t.in_chat;
            }
            None => {
                self.by.insert(to.to_string(), t);
            }
        }
        self.save(now);
    }

    /// Takes what has become too old out of the file. (A box that is still open keeps its text.)
    pub fn tidy(&mut self, now: f64) {
        let stale = self.by.values().filter(|t| !fresh(t, now)).count();
        if stale > self.stale {
            self.save(now);
        }
        self.stale = stale;
    }

    fn save(&mut self, now: f64) {
        self.behind = false;
        let Some(path) = &self.path else { return };
        // (all of a text or none of it: half of one would look like all of it)
        let kept: BTreeMap<&String, &Text> =
            self.by.iter().filter(|(_, t)| fresh(t, now) && t.text.len() <= MAX).collect();
        let bytes = if kept.is_empty() { None } else { serde_json::to_vec(&kept).ok() };
        crate::save::save(crate::save::Write {
            path: path.clone(),
            bytes,
            bak: durable::Bak::None,
            // (what was typed counts more than a file that couldn't be read)
            force: true,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn on_disk() {
        crate::save::wait(Duration::from_secs(20));
    }

    #[test]
    fn a_pending_send_supersedes_only_its_original_draft() {
        let mut t = Typed::default();
        let u = sb_core::talk::Unsent { chat: "a".into(), text: "yes".into(), at: 2., ..Default::default() };
        for (text, at, keep) in [(" yes ", 1., false), ("yes", 3., true), ("more", 1., true)] {
            t.put("a", text, at);
            t.reconcile(std::slice::from_ref(&u), 4.);
            assert_eq!(t.get("a"), keep.then_some(text));
        }
    }

    #[test]
    fn late_paste_ack_leaves_new_chat_text_in_chat() {
        let mut drafts = Typed::default();
        drafts.put("a", "oldnew", 1.);
        drafts.keep_in_chat("a");
        drafts.taken("a", "old", 2.);
        assert_eq!(drafts.get("a"), Some("new"));
        assert!(drafts.in_chat("a"));
    }

    #[test]
    fn a_chat_draft_stays_out_of_the_terminal_after_reopening() {
        let path = crate::testdir::path("sb-chat-draft").join("typed.json");
        let mut drafts = Typed::load(Some(path.clone()), 1000.);
        drafts.put("a:1", "draft", 1000.);
        drafts.keep_in_chat("a:1");
        drafts.put("b:1", "other", 1000.);
        drafts.flush(1000.);
        on_disk();
        let mut saved = Typed::load(Some(path), 1001.);
        assert!(saved.in_chat("a:1"));
        assert!(!saved.in_chat("b:1"));
        saved.put("a:1", "", 1002.);
        assert!(!saved.in_chat("a:1"));
    }

    #[test]
    fn it_outlives_the_app_and_goes_when_sent() {
        let p = crate::testdir::path("sb-typed").join("typed.json");
        let mut t = Typed::load(Some(p.clone()), 1000.);
        t.put("studio:a", "first\nsecond", 1000.);
        t.put("studio:b", "other", 1000.);
        on_disk();
        assert!(!p.exists(), "not on every key");
        t.flush(1000.);
        on_disk();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600, "only this user reads it");
        }
        let mut t = Typed::load(Some(p.clone()), 2000.);
        assert!(t.get("studio:a") == Some("first\nsecond"));
        t.put("studio:a", "", 2000.);
        on_disk();
        assert!(!std::fs::read_to_string(&p).unwrap().contains("first"));
        t.put("studio:b", " \n", 2000.);
        on_disk();
        assert!(!p.exists(), "the last one leaves no file");
    }

    #[test]
    fn it_goes_after_30_days() {
        let p = crate::testdir::path("sb-typed-old").join("typed.json");
        let mut t = Typed::load(Some(p.clone()), 1000.);
        t.put("studio:a", "old", 1000.);
        t.put("studio:b", "newer", 1000. + KEEP_S / 2.);
        t.flush(1000. + KEEP_S / 2.);
        on_disk();
        // while the app runs
        t.tidy(1000. + KEEP_S);
        on_disk();
        let raw = std::fs::read_to_string(&p).unwrap();
        assert!(!raw.contains("old") && raw.contains("newer"));
        assert!(t.get("studio:a").is_some(), "an open box keeps its text");
        // and at the next start
        let t = Typed::load(Some(p.clone()), 1000. + KEEP_S * 2.);
        assert!(t.get("studio:b").is_none());
        on_disk();
        assert!(!p.exists());
    }

    #[test]
    fn a_text_is_written_whole_or_not_at_all() {
        let p = crate::testdir::path("sb-typed-big").join("typed.json");
        let long = "x".repeat(MAX);
        let mut t = Typed::load(Some(p.clone()), 1000.);
        t.put("studio:a", &long, 1000.);
        t.flush(1000.);
        on_disk();
        assert!(Typed::load(Some(p.clone()), 1000.).get("studio:a") == Some(long.as_str()));
        let long = long + "x";
        t.put("studio:a", &long, 1000.);
        t.flush(1000.);
        on_disk();
        assert!(t.get("studio:a") == Some(long.as_str()), "the open app has all of it");
        assert!(Typed::load(Some(p), 1000.).get("studio:a").is_none(), "no earlier part of it either");
    }

    #[test]
    fn a_damaged_file_leaves_no_copy() {
        let dir = crate::testdir::path("sb-typed-bad");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("typed.json");
        std::fs::write(&p, b"{\"studio:a\": {\"text\": \"half").unwrap();
        let mut t = Typed::load(Some(p.clone()), 1000.);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        t.put("studio:a", "again", 1000.);
        t.flush(1000.);
        on_disk();
        assert!(Typed::load(Some(p), 1000.).get("studio:a") == Some("again"));
    }
}
