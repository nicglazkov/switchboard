//! "exit" in a terminal tab leaves the chat. A tab runs `claude attach`, where /exit only goes back to the agent
//! view; Ctrl+Z ends the attach cleanly and the chat keeps running. So the tab follows what was typed since the
//! last Enter, and when that line is exactly a leave word, Enter becomes: clear the input box, then Ctrl+Z.
//!
//! The line is only trusted when every key since the last Enter was plain typing or Backspace. Arrows, escape
//! sequences, Ctrl keys, a paste or a click into the terminal could have moved the cursor or changed the box in ways
//! this cannot see, so the line is unknown until the next Enter (and Enter then works as always).

/// What a leave sends instead of Enter: one Backspace per typed character, then Ctrl+Z.
pub fn leave_bytes(typed: usize) -> Vec<u8> {
    let mut b = vec![0x7f; typed];
    b.push(0x1a);
    b
}

/// Ctrl+U takes a line this short away whole. A longer one may be on two rows, and then its start stays.
const SHORT: usize = 40;

const WORDS: [&str; 4] = ["exit", "/exit", "quit", "/quit"];

#[derive(Debug, Clone)]
pub struct ExitLine {
    buf: String,
    known: bool,
    /// Something is in the box that was not sent, as far as the keys tell.
    draft: Draft,
    /// The last key was Escape: a second one may empty the box.
    esc: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Draft {
    No,
    /// It may have been deleted.
    Maybe,
    Yes,
}

impl Default for ExitLine {
    fn default() -> Self {
        ExitLine { buf: String::new(), known: true, draft: Draft::No, esc: false }
    }
}

impl ExitLine {
    /// Text typed (the input method's characters): plain characters extend the line, anything else spoils it.
    pub fn text(&mut self, text: &str) {
        self.esc = false;
        if text.chars().any(|c| !c.is_control()) {
            self.draft = Draft::Yes;
        }
        if !self.known {
            return;
        }
        if text.chars().all(|c| !c.is_control()) {
            self.buf.push_str(text);
        } else {
            self.unknown();
        }
    }

    /// The bytes a key sent (Enter is handled by `enter`): Backspace takes a character off, one printable byte adds
    /// it, and anything else (arrows, escape sequences, Ctrl keys) makes the line unknown.
    pub fn key(&mut self, bytes: &[u8]) {
        let again = std::mem::replace(&mut self.esc, bytes == [0x1b]) && self.esc;
        match bytes {
            [0x03] => self.draft = Draft::No, // (Ctrl+C empties the box)
            [0x15] if self.known && self.buf.chars().count() <= SHORT => {
                self.buf.clear();
                self.draft = Draft::No;
                return;
            }
            [0x15] => self.doubt(),
            [0x1b] if again => self.doubt(),
            [b] if (0x20..0x7f).contains(b) => self.draft = Draft::Yes,
            [b, ..] if *b >= 0x80 => self.draft = Draft::Yes,
            _ => {}
        }
        if !self.known {
            return;
        }
        match bytes {
            [0x7f] | [0x08] => {
                self.buf.pop();
                if self.buf.is_empty() {
                    self.draft = Draft::No;
                }
            }
            [b] if (0x20..0x7f).contains(b) => self.buf.push(*b as char),
            _ => self.unknown(),
        }
    }

    /// A paste, a click into the terminal or an editing shortcut: the line can no longer be followed.
    pub fn unknown(&mut self) {
        self.known = false;
        self.buf.clear();
    }

    /// Text pasted into the box: a draft, and a line that can't be followed.
    pub fn pasted(&mut self) {
        self.unknown();
        self.esc = false;
        self.draft = Draft::Yes;
    }

    /// What is in the box may have been deleted.
    pub fn doubt(&mut self) {
        if self.draft == Draft::Yes {
            self.draft = Draft::Maybe;
        }
    }

    pub fn draft(&self) -> bool {
        self.draft != Draft::No
    }

    pub fn maybe(&self) -> bool {
        self.draft == Draft::Maybe
    }

    /// Enter: when the line is a leave word, how many characters to erase first. The line starts over either way.
    pub fn enter(&mut self) -> Option<usize> {
        let hit = self.known && WORDS.contains(&self.buf.trim().to_lowercase().as_str());
        let n = self.buf.chars().count();
        *self = ExitLine::default();
        hit.then_some(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(s: &str) -> ExitLine {
        let mut l = ExitLine::default();
        for c in s.chars() {
            l.text(&c.to_string());
        }
        l
    }

    #[test]
    fn leave_words_match_and_count_what_to_erase() {
        assert_eq!(typed("exit").enter(), Some(4));
        assert_eq!(typed(" /EXIT ").enter(), Some(7));
        assert_eq!(typed("quit").enter(), Some(4));
        assert_eq!(typed("/quit").enter(), Some(5));
    }

    #[test]
    fn other_lines_are_left_alone() {
        assert_eq!(typed("exit now").enter(), None);
        assert_eq!(typed("exits").enter(), None);
        assert_eq!(typed("").enter(), None);
    }

    #[test]
    fn a_draft_is_what_was_typed_and_not_sent() {
        let mut l = ExitLine::default();
        l.key(b"\x1b[A");
        l.unknown();
        assert!(!l.draft(), "an arrow or a click types nothing");
        l.key(b"h");
        assert!(l.draft());
        l.enter();
        assert!(!l.draft(), "sent");
        l.text("h");
        l.key(&[0x7f]);
        assert!(!l.draft(), "taken back");
        l.pasted();
        l.key(b"\x1b\r");
        assert!(l.draft(), "a new line in the box sends nothing");
        l.key(&[0x03]);
        assert!(!l.draft());
    }

    #[test]
    fn deleted_text_is_no_draft_or_only_maybe_one() {
        let mut l = typed("hello");
        l.key(&[0x15]);
        assert!(!l.draft(), "Ctrl+U on a short line");
        let mut l = typed(&"x".repeat(SHORT + 1));
        l.key(&[0x15]);
        assert!(l.draft() && l.maybe(), "it may have been on two rows");
        l.text("more");
        assert!(l.draft() && !l.maybe());
        // Escape once closes a menu; twice may empty the box
        let mut l = typed("hello");
        l.key(b"\x1b");
        assert!(l.draft() && !l.maybe());
        l.key(b"\x1b");
        assert!(l.maybe());
        l.enter();
        assert!(!l.draft());
        l.key(b"\x1b");
        l.key(b"\x1b");
        assert!(!l.draft(), "nothing was there");
        // not one after the other
        let mut l = typed("hello");
        l.key(b"\x1b");
        l.text("x");
        l.key(b"\x1b");
        assert!(!l.maybe());
    }

    #[test]
    fn backspace_edits_the_line() {
        let mut l = typed("exot");
        l.key(&[0x7f]);
        l.key(&[0x7f]);
        l.text("it");
        assert_eq!(l.enter(), Some(4));
        let mut l = typed("exit");
        l.key(&[0x7f]);
        assert_eq!(l.enter(), None, "exi");
    }

    #[test]
    fn arrows_ctrl_keys_and_paste_make_it_unknown_until_enter() {
        let mut l = typed("exit");
        l.key(b"\x1b[D");
        assert_eq!(l.enter(), None);
        let mut l = typed("ex");
        l.key(&[0x01]);
        l.text("it");
        assert_eq!(l.enter(), None);
        let mut l = typed("ex");
        l.unknown();
        l.text("it");
        assert_eq!(l.enter(), None);
        // and the next line is followed again
        assert_eq!(typed("exit").enter(), Some(4));
        let mut l = ExitLine::default();
        l.unknown();
        assert_eq!(l.enter(), None);
        l.text("exit");
        assert_eq!(l.enter(), Some(4));
    }

    #[test]
    fn typed_keys_as_bytes_count_too() {
        let mut l = ExitLine::default();
        for b in b"/exit" {
            l.key(&[*b]);
        }
        assert_eq!(l.enter(), Some(5));
    }

    #[test]
    fn leaving_erases_then_sends_ctrl_z() {
        assert_eq!(leave_bytes(4), vec![0x7f, 0x7f, 0x7f, 0x7f, 0x1a]);
    }
}
