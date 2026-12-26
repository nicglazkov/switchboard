//! A tab that is not showing lets go of its terminal. The server stops idle chats to free memory, and only a
//! terminal attached on the hub tells it a chat is in use: a tab left open behind others used to keep its chat
//! running for good. So a chat's tab that has not been on screen for `PARK_AFTER` closes its connection and keeps
//! everything it shows (the last screen, the scrollback, its title). Shown again it connects at once; if its chat
//! was stopped meanwhile, the tab asks whether to start it, as any sleeping chat's does (asleep.rs).
//!
//! The tab showing in each window never lets go, so the chat in front is never stopped. A chat that is working
//! stays attached too, and is looked at again once it is quiet. A shell on this computer is never let go of.

use std::time::Duration;

/// How long a tab is off screen before it lets go.
pub const PARK_AFTER: Duration = Duration::from_secs(5 * 60);
/// A hidden tab that could not let go yet (its chat works, a reply is going in) looks again this often.
pub const PARK_LOOK: Duration = Duration::from_secs(30);

/// A tab that is not showing, as it stands now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hidden {
    /// How long it has been off screen. None: it is showing.
    pub hidden_for: Option<Duration>,
    /// A shell on this computer.
    pub local: bool,
    /// It holds a connection, or is getting one back after a drop.
    pub attached: bool,
    /// Its chat is working (the server says so, or the terminal shows output right now).
    pub working: bool,
    /// Something is on its way into the chat through this tab: a reply from the answer card, a file, keys that
    /// waited for a resume.
    pub busy: bool,
}

/// Whether the tab lets go of its connection now.
pub fn parks(h: &Hidden) -> bool {
    !h.local && h.attached && !h.working && !h.busy && h.hidden_for.is_some_and(|d| d >= PARK_AFTER)
}

/// Whether a chat that is not running was stopped by Switchboard itself, or by anything but the person here: its
/// tab then shows no "Process exited" and no "Detached", it becomes a stopped tab that comes back when it is in
/// front. `alive`: the server's list has it as running. `reaped_by`: who the server says stopped it ("auto" by
/// itself, "user" a click on the cleanup card), when it says. `stopped_here`: the person stopped it from this app
/// a moment ago (Stop, Dismiss, the cleanup card).
pub fn stopped_by_itself(alive: bool, reaped_by: Option<&str>, stopped_here: bool) -> bool {
    if alive {
        return false;
    }
    match reaped_by {
        Some("auto") => true,
        Some("user") => false,
        _ => !stopped_here,
    }
}

/// What a tab makes of the hub saying the process under it ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// Switchboard stopped the chat by itself: the stopped tab, no card that asks.
    Stopped,
    /// The list does not say yet: wait a moment for it before any card shows.
    Wait,
    /// As before: "Process exited" or "Detached", with its button.
    Ended,
}

/// `live`: the list is the server's own (not the one saved at the last quit). `listed`: the chat as the list has
/// it, (running, who stopped it); None when it is not listed. `stopped_here`: as for `stopped_by_itself`.
/// `waited`: the moment given to the list to catch up is over.
pub fn ending(live: bool, listed: Option<(bool, Option<&str>)>, stopped_here: bool, waited: bool) -> Ending {
    match listed {
        _ if stopped_here || !live => Ending::Ended,
        Some((alive, by)) if stopped_by_itself(alive, by, false) => Ending::Stopped,
        // still listed as running: the list is a moment behind the hub
        Some((true, _)) if !waited => Ending::Wait,
        _ => Ending::Ended,
    }
}

/// How long the list is given to say why a process ended before the tab shows its "ended" card.
pub const ENDING_WAIT: Duration = Duration::from_secs(8);

/// Whether a key pressed while the tab has no connection waits for it. A dropped link that is coming back holds
/// every key: the screen is the one it was typed at. A tab that let go and is connecting again may find its chat
/// stopped, and what it held then goes into the chat brought back, so it holds only a message (`message`: what
/// revive::is_held allows, text with Enter and Backspace). A control key, Escape or an arrow is dropped there, as
/// on a stopped tab: Ctrl+C twice replayed into a fresh Claude Code would end it.
pub fn holds_key(reconnecting: bool, waking: bool, message: bool) -> bool {
    message || (reconnecting && !waking)
}

/// Whether a parked tab that connects again starts counting toward letting go again: only while it is still off
/// screen (a reply from its card), since the loop that parked it has ended. One that is shown starts counting
/// when it is next hidden.
pub fn watches_again(hidden: bool, local: bool) -> bool {
    hidden && !local
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::revive;

    #[test]
    fn a_tab_connecting_again_holds_a_message_and_drops_control_keys() {
        let key = |bytes: &[u8], ctrl: bool, reconnecting: bool, waking: bool| {
            holds_key(reconnecting, waking, revive::is_held(bytes, ctrl, false))
        };
        // waking from parked: its chat may turn out stopped, and these would be replayed into the one brought back
        assert!(!key(&[0x03], true, true, true), "Ctrl+C");
        assert!(!key(&[0x1b], false, true, true), "Escape");
        assert!(!key(b"\x1b[A", false, true, true), "an arrow");
        assert!(key(b"h", false, true, true) && key(b"\r", false, true, true) && key(&[0x7f], false, true, true));
        // a dropped link of a running chat: every key waits, as before
        assert!(key(&[0x03], true, true, false) && key(b"\x1b[A", false, true, false));
        // a chat being brought back with no reconnect under way: only a message
        assert!(!key(&[0x03], true, false, false) && key(b"h", false, false, false));
    }

    #[test]
    fn a_tab_connected_again_while_hidden_counts_toward_letting_go_again() {
        assert!(watches_again(true, false), "a reply from its card: it parks again later");
        assert!(!watches_again(false, false), "shown: it counts from when it is next hidden");
        assert!(!watches_again(true, true), "a local terminal never parks");
    }

    fn hidden(mins: u64) -> Hidden {
        Hidden {
            hidden_for: Some(Duration::from_secs(mins * 60)),
            local: false,
            attached: true,
            working: false,
            busy: false,
        }
    }

    #[test]
    fn a_tab_off_screen_for_five_minutes_lets_go() {
        assert!(!parks(&hidden(0)));
        assert!(!parks(&hidden(4)));
        assert!(parks(&hidden(5)));
        assert!(parks(&hidden(600)));
    }

    #[test]
    fn the_tab_showing_never_lets_go() {
        // the front tab of a window, however long nobody touched it
        assert!(!parks(&Hidden { hidden_for: None, ..hidden(0) }));
    }

    #[test]
    fn a_working_chat_stays_attached_until_it_is_quiet() {
        let working = Hidden { working: true, ..hidden(30) };
        assert!(!parks(&working));
        // looked at again later, quiet now
        assert!(parks(&Hidden { working: false, ..working }));
    }

    #[test]
    fn a_shell_on_this_computer_is_never_let_go_of() {
        assert!(!parks(&Hidden { local: true, ..hidden(600) }));
    }

    #[test]
    fn a_tab_with_something_on_its_way_in_waits() {
        assert!(!parks(&Hidden { busy: true, ..hidden(30) }));
        // nothing to let go of: ended, stopped, still asking for its ticket
        assert!(!parks(&Hidden { attached: false, ..hidden(30) }));
    }

    #[test]
    fn a_stop_nobody_chose_makes_a_stopped_tab() {
        assert!(stopped_by_itself(false, Some("auto"), false));
        // the server's word beats this app's memory of a click on another chat's row
        assert!(stopped_by_itself(false, Some("auto"), true));
        // stopped, and nobody here did it (the phone, the chat itself, an older server that says nothing of who)
        assert!(stopped_by_itself(false, None, false));
        // a Stop the person pressed keeps the card it always had
        assert!(!stopped_by_itself(false, None, true));
        assert!(!stopped_by_itself(false, Some("user"), false));
        // running: nothing was stopped
        assert!(!stopped_by_itself(true, Some("auto"), false));
        assert!(!stopped_by_itself(true, None, false));
    }

    #[test]
    fn a_process_that_ends_under_an_attached_tab() {
        let stopped = Some((false, Some("auto")));
        assert_eq!(ending(true, stopped, false, false), Ending::Stopped, "no Process exited, no Detached");
        assert_eq!(ending(true, stopped, false, true), Ending::Stopped, "whenever the list says so");
        // the hub is ahead of the list: nothing is said for a moment, then the old card
        assert_eq!(ending(true, Some((true, None)), false, false), Ending::Wait);
        assert_eq!(ending(true, Some((true, None)), false, true), Ending::Ended);
        // the person pressed Stop here: today's card, at once
        assert_eq!(ending(true, Some((true, None)), true, false), Ending::Ended);
        assert_eq!(ending(true, Some((false, None)), true, false), Ending::Ended);
        assert_eq!(ending(true, Some((false, Some("user"))), false, false), Ending::Ended);
        // stopped from the phone, or it ended by itself: a stopped tab too
        assert_eq!(ending(true, Some((false, None)), false, false), Ending::Stopped);
        // never on the list saved at the last quit, and not for a chat that left the list
        assert_eq!(ending(false, stopped, false, false), Ending::Ended);
        assert_eq!(ending(true, None, false, false), Ending::Ended);
    }
}
