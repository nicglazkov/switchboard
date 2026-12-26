//! What is typed while a sleeping chat starts: what may wait for it, and what becomes of that when it is up. A chat
//! starts only when the person says so or writes to it (asleep.rs).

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_text_waits_for_a_chat_that_starts() {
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
            assert!(!is_text(bytes, false, false), "{what} is no text");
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
}
