//! A stopped chat comes back by itself. The server stops idle background chats to free memory; a stopped chat keeps
//! everything and a plain resume costs no tokens, so its tab never asks for a click. But only the tab in front does
//! it: the tab showing in the active window. A tab behind others, or in a window behind another app, waits until it
//! is looked at, since resuming chats nobody looks at would undo what stopping them saved.
//!
//! And only once each time the tab comes to the front. If the resume fails, or the chat is stopped again, the tab
//! shows its card and waits for the person: a key, a click, the card's button, or going away and coming back.

/// Whether the list lets a tab resume its chat by itself. Only on live data from the server, never on the list saved
/// at the last quit: the chat may have been started fresh, archived or resumed elsewhere since, and resuming the old
/// copy would start a chat nobody asked for. `listed`: the chat as the live list has it, (running, its computer is
/// offline); None when it is not listed (replaced, archived, gone). `server_said`: the server itself just answered
/// "not running" for this tab, which is fresher than a list that still has it as running; a tab that only shows what
/// the list said (reopened at launch as stopped) needs the list to say stopped.
pub fn confirmed(live: bool, listed: Option<(bool, bool)>, server_said: bool) -> bool {
    live && matches!(listed, Some((alive, false)) if !alive || server_said)
}

/// A key typed at a chat that is not running, or while it is brought back. Only what is plainly a message is kept
/// and typed into the chat once it is back: text. A control key, Escape or an arrow means something on the screen it
/// was pressed at, and sent later into another screen it does harm (Ctrl+C twice ends Claude Code).
pub fn is_text(bytes: &[u8], ctrl: bool, alt: bool) -> bool {
    !ctrl && !alt && !bytes.is_empty() && bytes.iter().all(|b| *b >= 0x20 && *b != 0x7f)
}

/// What is held while a stopped chat comes back: text, and Enter and Backspace typed with it.
pub fn is_held(bytes: &[u8], ctrl: bool, alt: bool) -> bool {
    is_text(bytes, ctrl, alt) || (!ctrl && !alt && (bytes == b"\r" || bytes == [0x7f]))
}

/// What becomes, when the chat attaches, of keys that waited for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flush {
    /// Sent at once (a dropped link that came back: the screen is the one they were typed at).
    Now,
    /// Sent once Claude Code has drawn its prompt (a stopped chat brought back).
    Settle,
    /// Thrown away: a reply from the answer card is on its way into this chat, and it goes in alone. Keys typed
    /// before it would otherwise land in the same prompt line and be sent as one message with it.
    Discard,
}

pub fn flush(revived: bool, reply_pending: bool) -> Flush {
    if reply_pending {
        Flush::Discard
    } else if revived {
        Flush::Settle
    } else {
        Flush::Now
    }
}

/// Where one tab stands on bringing its chat back by itself.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Revive {
    /// The tab is the one showing in the active window.
    front: bool,
    /// A resume has been started since it came to the front, or since the person last typed or clicked.
    tried: bool,
}

impl Revive {
    /// From each frame the tab draws: `front` is whether its window is the active one (a tab that draws is the one
    /// showing). Coming to the front allows one resume again, unless one is on its way (`busy`).
    pub fn shown(&mut self, front: bool, busy: bool) {
        if front && !self.front && !busy {
            self.tried = false;
        }
        self.front = front;
    }

    /// Another tab shows now. A hidden tab draws no frame to notice by itself.
    pub fn hidden(&mut self) {
        self.front = false;
    }

    /// The person typed or clicked in the tab, or asked for it from elsewhere: a resume may happen again.
    pub fn acted(&mut self) {
        self.tried = false;
    }

    /// A resume starts, whoever asked: that is this turn's one.
    pub fn resumed(&mut self) {
        self.tried = true;
    }

    pub fn front(&self) -> bool {
        self.front
    }

    /// The tab would bring its chat back by itself if it were in front (so its card need not ask).
    pub fn pending(&self, checking: bool) -> bool {
        !self.tried && !checking
    }

    /// The tab says its chat is not running (`stopped`): whether it resumes it by itself now. True once; the caller
    /// starts the resume. `checking`: the tab was reopened at launch on the saved list's word and the server has not
    /// yet said whether it stays, so it leaves the chat alone.
    pub fn due(&mut self, stopped: bool, checking: bool) -> bool {
        let due = stopped && self.front && self.pending(checking);
        if due {
            self.tried = true;
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_front_tab_resumes_by_itself_and_a_tab_behind_waits() {
        let mut behind = Revive::default();
        assert!(!behind.due(true, false), "restored behind other tabs: it waits");
        assert!(!behind.due(true, false));
        behind.shown(true, false);
        assert!(behind.due(true, false), "brought to the front: now");

        let mut front = Revive::default();
        front.shown(true, false);
        assert!(!front.due(false, false), "running: nothing to do");
        // the server stops the chat while its tab is in front
        assert!(front.due(true, false));
    }

    #[test]
    fn a_window_behind_another_app_waits_until_it_is_active() {
        let mut r = Revive::default();
        r.shown(false, false);
        assert!(!r.due(true, false));
        assert!(r.pending(false), "its card says it comes back when you are here");
        r.shown(true, false);
        assert!(r.due(true, false));
    }

    #[test]
    fn one_resume_each_time_it_comes_to_the_front() {
        let mut r = Revive::default();
        r.shown(true, false);
        assert!(r.due(true, false));
        // the resume failed, or the chat was stopped again: frames keep coming, nothing more happens by itself
        for _ in 0..100 {
            r.shown(true, false);
            assert!(!r.due(true, false));
        }
        assert!(!r.pending(false), "the card asks now");
        // away and back: once more
        r.hidden();
        assert!(!r.due(true, false));
        r.shown(true, false);
        assert!(r.due(true, false));
        assert!(!r.due(true, false));
        // the app behind another and back counts the same
        r.shown(false, false);
        r.shown(true, false);
        assert!(r.due(true, false));
    }

    #[test]
    fn a_key_or_a_click_allows_another() {
        let mut r = Revive::default();
        r.shown(true, false);
        assert!(r.due(true, false));
        assert!(!r.due(true, false));
        r.acted();
        assert!(r.due(true, false));
        assert!(!r.due(true, false));
    }

    #[test]
    fn a_resume_asked_for_counts_as_the_one() {
        // opened from the board with a resume: the tab is made, resumes, and only then draws its first frame
        let mut r = Revive::default();
        r.resumed();
        r.shown(true, true);
        assert!(!r.due(true, false), "the resume it started with failed: no second one by itself");
        // the card's button while in front
        let mut r = Revive::default();
        r.shown(true, false);
        assert!(r.due(true, false));
        r.acted();
        r.resumed();
        assert!(!r.due(true, false));
    }

    #[test]
    fn a_tab_restored_from_the_saved_list_never_resumes_on_its_word() {
        // Quit with a starred, stopped chat's tab in front; relaunch. The tab is rebuilt from the saved list and is
        // the tab showing in the active window on its first frame, before the server has answered.
        let mut r = Revive::default();
        r.shown(true, false);
        let saved_says_stopped = Some((false, false));
        assert!(!confirmed(false, saved_says_stopped, false), "the saved list is not the server's word");
        for _ in 0..50 {
            r.shown(true, false);
            assert!(!r.due(true, !confirmed(false, saved_says_stopped, false)));
        }
        // the server answers: it was started fresh from the phone meanwhile, so the old copy is not listed
        assert!(!confirmed(true, None, false));
        assert!(!r.due(true, !confirmed(true, None, false)), "the old copy stays stopped beside its replacement");
        // or it was resumed elsewhere and runs: nothing to bring back on the list's word
        assert!(!confirmed(true, Some((true, false)), false));
        // or its computer is offline
        assert!(!confirmed(true, Some((false, true)), false));
        // still listed, stopped and resumable: now it comes back, once
        assert!(confirmed(true, saved_says_stopped, false));
        assert!(r.due(true, !confirmed(true, saved_says_stopped, false)));
        assert!(!r.due(true, false));
    }

    #[test]
    fn the_servers_own_answer_beats_a_list_that_still_says_running() {
        // the ticket said "not running" while the live list has not caught up
        assert!(confirmed(true, Some((true, false)), true));
        assert!(!confirmed(false, Some((true, false)), true), "but never before live data");
        assert!(!confirmed(true, None, true), "nor for a chat that is not listed anymore");
        assert!(!confirmed(true, Some((true, true)), true));
    }

    #[test]
    fn only_text_starts_a_resume_or_waits_for_one() {
        assert!(is_text(b"h", false, false));
        assert!(is_text("é".as_bytes(), false, false));
        assert!(is_text(b" ", false, false));
        let keys: [(&str, &[u8]); 9] = [
            ("Escape", b"\x1b"),
            ("Up", b"\x1b[A"),
            ("Up in an app", b"\x1bOA"),
            ("Ctrl+C", b"\x03"),
            ("Ctrl+D", b"\x04"),
            ("Tab", b"\t"),
            ("Enter", b"\r"),
            ("Backspace", b"\x7f"),
            ("nothing", b""),
        ];
        for (what, bytes) in keys {
            assert!(!is_text(bytes, false, false), "{what} does not bring a chat back");
        }
        assert!(!is_text(b"c", true, false), "a control chord, however it is encoded");
        assert!(!is_text(b"b", false, true));
        // while it comes back, Enter and Backspace typed with the text wait too; nothing else
        assert!(is_held(b"y", false, false) && is_held(b"\r", false, false) && is_held(b"\x7f", false, false));
        for bytes in [&b"\x1b"[..], b"\x1b[A", b"\x03", b"\x04", b"\x1a", b"\t"] {
            assert!(!is_held(bytes, false, false), "{bytes:?} is never replayed into the chat");
        }
        assert!(!is_held(b"\r", true, false) && !is_held(b"c", true, false));
    }

    #[test]
    fn a_card_reply_goes_in_alone() {
        assert_eq!(flush(false, false), Flush::Now, "a dropped link that came back");
        assert_eq!(flush(true, false), Flush::Settle, "a resumed chat: after its prompt is drawn");
        assert_eq!(flush(true, true), Flush::Discard, "never \"hm\" + \"Yes\" as one message");
        assert_eq!(flush(false, true), Flush::Discard);
    }

    #[test]
    fn a_tab_still_being_checked_at_launch_leaves_its_chat_alone() {
        let mut r = Revive::default();
        r.shown(true, false);
        assert!(!r.due(true, true));
        assert!(!r.pending(true));
        // the server answered and the tab stays
        assert!(r.due(true, false));
    }
}
