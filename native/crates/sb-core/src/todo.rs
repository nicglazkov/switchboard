//! What an agent still needs from the person while it works on (#652): the server's items, and the rules the apps
//! share for showing them. Every text in an item was written by an agent, so it is only ever shown as plain text. A
//! command is copied, never run, and a link says where it really goes.

use serde::{Deserialize, Serialize};

use crate::api::{lenient_opt, lenient_vec};

/// The counts on a chat's row. A chat without them has none, and an older server sends none at all.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Count {
    #[serde(default, deserialize_with = "number")]
    pub open: u32,
    /// Of the open ones, those the agent can't go on without.
    #[serde(default, deserialize_with = "number")]
    pub blocking: u32,
    /// Ticked, answered or dismissed, and the agent hasn't been told yet.
    #[serde(default, deserialize_with = "number")]
    pub unsent: u32,
    /// Moves when anything in the list does.
    #[serde(default)]
    pub rev: serde_json::Value,
}

impl Count {
    pub fn any(&self) -> bool {
        self.open > 0 || self.unsent > 0
    }

    pub fn plus(&self, o: &Count) -> Count {
        Count {
            open: self.open + o.open,
            blocking: self.blocking + o.blocking,
            unsent: self.unsent + o.unsent,
            rev: serde_json::Value::Null,
        }
    }
}

fn number<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_f64().unwrap_or(0.).clamp(0., 999.) as u32)
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ReplySource {
    pub machine: String,
    pub sid: String,
    pub at: u64,
    pub digest: String,
}

impl ReplySource {
    pub fn read(&self, id: &str, page: &crate::talk::ApiTranscript) -> Option<String> {
        use sha2::{Digest, Sha256};
        let row = page.items.iter().find(|r| r.k == "text" && r.o == Some(self.at) && r.id.as_deref() == Some(id))?;
        let text = row.text.as_deref()?;
        (format!("{:x}", Sha256::digest(text.as_bytes())) == self.digest).then(|| text.to_owned())
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ApiItem {
    pub id: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub text: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub command: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub command_cut: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub link: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub answer: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub blocks: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub at: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub reply: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub source: Option<ReplySource>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub state: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub said: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub sent: Option<bool>,
    /// Moves when the agent changes what the item says. (Nothing from an older server.)
    #[serde(default)]
    pub rev: serde_json::Value,
}

/// GET /api/todo/<machine>/<sid>. Its sub-chats' items come along too, but each chat here loads its own: that way
/// an item is only ever in one place.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ApiList {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub items: Vec<ApiItem>,
}

/// POST /api/todo
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ApiDone {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub item: Option<ApiItem>,
    /// Nothing was done: the agent changed the item since it was shown, and `item` is what it says now.
    #[serde(skip)]
    pub changed: bool,
}

/// POST /api/todo/send
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct ApiSent {
    /// "sent" (follow the job), "next" (with the next message) or "none".
    #[serde(default, deserialize_with = "lenient_opt")]
    pub state: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub job: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Open,
    Done,
    Answered,
    Dismissed,
    /// The agent took it back.
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    YesNo,
    Text,
}

/// What a person does with an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    Done,
    Answer(String),
    Dismiss,
    Reopen,
}

impl Act {
    /// `rev` is that of the item as the person saw it: a yes to it is never one to something else.
    pub fn body(&self, machine: &str, sid: &str, id: &str, rev: &serde_json::Value) -> serde_json::Value {
        let (what, said) = match self {
            Act::Done => ("done", None),
            Act::Answer(a) => ("answer", Some(a)),
            Act::Dismiss => ("dismiss", None),
            Act::Reopen => ("reopen", None),
        };
        let mut b = serde_json::json!({"machine": machine, "sid": sid, "id": id, "do": what});
        if let Some(a) = said {
            b["answer"] = serde_json::json!(a);
        }
        if *self != Act::Reopen && !rev.is_null() {
            b["rev"] = rev.clone();
        }
        b
    }
}

/// The longest answer a person can type here.
pub const ANSWER_MAX: usize = 500;

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// The chat it belongs to ("<machine>:<sid>").
    pub key: String,
    pub id: String,
    pub text: String,
    pub command: Option<String>,
    /// The command isn't whole, or has something in it that can't be seen: it can't be copied.
    pub no_copy: Option<&'static str>,
    pub link: Option<Link>,
    pub answer: Option<Answer>,
    pub blocks: bool,
    pub at: f64,
    /// The message it came up in.
    pub reply: Option<String>,
    pub source: Option<ReplySource>,
    pub state: State,
    pub said: Option<String>,
    pub sent: bool,
    pub rev: serde_json::Value,
}

pub const CUT: &str =
    "Switchboard removed a secret from this command. Follow the steps in the chat instead of copying it.";
pub const UNSEEN: &str =
    "This command contains hidden characters. Switchboard won't copy it. Review the original reply.";

impl Item {
    /// None for one this app can't make sense of: no text, or a state it doesn't know.
    pub fn from_api(key: &str, i: &ApiItem) -> Option<Item> {
        let text = i.text.as_deref().map(one_line).filter(|t| !t.is_empty())?;
        let state = match i.state.as_deref() {
            None | Some("open") => State::Open,
            Some("done") => State::Done,
            Some("answered") => State::Answered,
            Some("dismissed") => State::Dismissed,
            Some("closed") => State::Closed,
            Some(_) => return None,
        };
        let answer = match i.answer.as_deref() {
            None => None,
            Some("yesno") => Some(Answer::YesNo),
            // (a kind that's new here can still be answered in words)
            Some(_) => Some(Answer::Text),
        };
        // (without the line end: pasted into a terminal, that would run it)
        let command = i.command.as_deref().map(|c| c.trim_end().to_string()).filter(|c| !c.is_empty());
        let no_copy = match &command {
            Some(_) if i.command_cut == Some(true) => Some(CUT),
            Some(c) if c.chars().any(unseen) => Some(UNSEEN),
            _ => None,
        };
        Some(Item {
            key: key.to_string(),
            id: i.id.clone(),
            text,
            command,
            no_copy,
            link: i.link.as_deref().and_then(Link::parse),
            answer,
            blocks: i.blocks == Some(true),
            at: i.at.unwrap_or(0.),
            reply: i.reply.clone().filter(|r| !r.is_empty()),
            source: i.source.clone(),
            state,
            said: i.said.as_deref().map(one_line).filter(|s| !s.is_empty()),
            sent: i.sent == Some(true),
            rev: i.rev.clone(),
        })
    }

    pub fn open(&self) -> bool {
        self.state == State::Open
    }

    /// Ticked, answered or dismissed, and the agent doesn't know yet: it can still be undone.
    pub fn waits_to_go(&self) -> bool {
        !self.sent && matches!(self.state, State::Done | State::Answered | State::Dismissed)
    }

    /// What it looks like right after `act`, before the server said so.
    pub fn after(&self, act: &Act) -> Item {
        let (state, said) = match act {
            Act::Done => (State::Done, None),
            Act::Answer(a) => (State::Answered, Some(one_line(a))),
            Act::Dismiss => (State::Dismissed, None),
            Act::Reopen => (State::Open, None),
        };
        Item { state, said, sent: false, ..self.clone() }
    }

    /// The line under one that's done with.
    pub fn result(&self) -> String {
        match (self.state, &self.said) {
            (State::Answered, Some(a)) if self.answer == Some(Answer::YesNo) => {
                format!("Your answer: {}", if a == "yes" { "Yes" } else { "No" })
            }
            (State::Answered, Some(a)) => format!("Your answer: {a}"),
            (State::Answered, None) => "Answered".into(),
            (State::Dismissed, _) => "Dismissed".into(),
            (State::Closed, _) => "The agent doesn't need this anymore".into(),
            _ => "Done".into(),
        }
    }
}

/// Blocking ones first, then the oldest. One that's done with keeps its place until it's sent.
pub fn order(a: &Item, b: &Item) -> std::cmp::Ordering {
    b.blocks.cmp(&a.blocks).then(a.at.total_cmp(&b.at)).then_with(|| a.id.cmp(&b.id))
}

pub fn count(items: &[Item]) -> Count {
    let n = |f: &dyn Fn(&Item) -> bool| items.iter().filter(|i| f(i)).count() as u32;
    Count {
        open: n(&|i| i.open()),
        blocking: n(&|i| i.open() && i.blocks),
        unsent: n(&|i| i.waits_to_go()),
        rev: serde_json::Value::Null,
    }
}

fn one_line(s: &str) -> String {
    let s: String = s.chars().filter(|c| c.is_whitespace() || !unseen(*c)).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A character that can change what a line says without being seen: controls, and the marks that turn text around or
/// take no room.
fn unseen(c: char) -> bool {
    (c.is_control() && !matches!(c, '\n' | '\t'))
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}

/// A web address the app may open, and how it is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub url: String,
    /// With "http://" in front when it isn't encrypted.
    pub host: String,
    /// The host and what comes after it.
    pub shown: String,
}

impl Link {
    /// None for anything that isn't a plain web address, or that could look like another one than it is: a name
    /// before an @, a backslash, spaces, or letters other than the usual ones in the host.
    pub fn parse(url: &str) -> Option<Link> {
        let url = url.trim();
        let (scheme, rest) = url.split_once("://")?;
        let lock = match scheme.to_ascii_lowercase().as_str() {
            "https" => "",
            "http" => "http://",
            _ => return None,
        };
        if rest.contains('\\') || rest.chars().any(|c| c.is_whitespace() || unseen(c)) {
            return None;
        }
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (host, path) = rest.split_at(end);
        let ok = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']');
        if host.is_empty() || !host.chars().all(ok) || !host.chars().any(|c| c.is_ascii_alphanumeric()) {
            return None;
        }
        let host = format!("{lock}{}", host.to_ascii_lowercase());
        let shown = format!("{host}{}", if path == "/" { "" } else { path });
        Some(Link { url: url.to_string(), host, shown })
    }

    /// The address for a button: the host always whole, what follows cut at `max` characters.
    pub fn label(&self, max: usize) -> String {
        if self.shown.chars().count() <= max {
            return self.shown.clone();
        }
        let keep = max.saturating_sub(1).max(self.host.chars().count());
        format!("{}\u{2026}", self.shown.chars().take(keep).collect::<String>())
    }

    /// Only the host. A long one loses its beginning: its end says whose it is.
    pub fn short(&self, max: usize) -> String {
        let n = self.host.chars().count();
        if n <= max {
            return self.host.clone();
        }
        format!("\u{2026}{}", self.host.chars().skip(n + 1 - max).collect::<String>())
    }
}

/// The button's words: "6 for you", or "2 to send" once nothing is open. `tight`: only the number.
pub fn button(c: &Count, tight: bool) -> String {
    match (c.open, tight) {
        (0, true) => c.unsent.to_string(),
        (0, false) => format!("{} to send", c.unsent),
        (n, true) => n.to_string(),
        (n, false) => format!("{n} for you"),
    }
}

fn things(n: u32) -> String {
    if n == 1 { "1 thing".into() } else { format!("{n} things") }
}

/// The button's name for a screen reader, whatever fits on it.
pub fn button_name(c: &Count, all: bool) -> String {
    if c.open == 0 {
        return if c.unsent == 1 { "1 answer to send".into() } else { format!("{} answers to send", c.unsent) };
    }
    let waits = match (c.blocking, all) {
        (0, _) => String::new(),
        (n, false) => format!(", the agent waits for {n}"),
        (n, true) => format!(", your agents wait for {n}"),
    };
    format!("{} for you{waits}", things(c.open))
}

/// The foot of the list, and how one goes to the agent.
pub fn goes(unsent: u32) -> String {
    if unsent == 1 { "1 goes with your next message.".into() } else { format!("{unsent} go with your next message.") }
}

/// Above the box a message is typed in.
pub fn along(unsent: u32) -> Option<String> {
    match unsent {
        0 => None,
        1 => Some("1 thing from your list goes along with this.".into()),
        n => Some(format!("{n} things from your list go along with this.")),
    }
}

/// What's left, read out after each one.
pub fn left(open: u32) -> String {
    if open == 0 { "Nothing left.".into() } else { format!("{open} left.") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(j: serde_json::Value) -> Option<Item> {
        Item::from_api("studio:a1", &serde_json::from_value(j).unwrap())
    }

    #[test]
    fn a_trimmed_transcript_cannot_show_a_different_reply() {
        let i = item(serde_json::json!({"id":"t", "text":"Check", "reply":"3.0",
            "source":{"machine":"desk", "sid":"old", "at":3,
                "digest":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}}))
        .unwrap();
        let source = i.source.unwrap();
        let mut page: crate::talk::ApiTranscript = serde_json::from_value(serde_json::json!({
            "items":[{"k":"text", "o":3, "id":"3.0", "text":"abc"}]
        }))
        .unwrap();
        assert_eq!(source.read("3.0", &page).as_deref(), Some("abc"));
        assert!(source.read("3.1", &page).is_none());
        page.items[0].text = Some("other".into());
        assert!(source.read("3.0", &page).is_none());
    }

    #[test]
    fn a_link_opens_only_as_the_address_it_shows() {
        let l = Link::parse("https://Store.example.com/admin?x=1").unwrap();
        assert_eq!((l.host.as_str(), l.shown.as_str()), ("store.example.com", "store.example.com/admin?x=1"));
        assert_eq!(Link::parse("http://store.example.com/").unwrap().shown, "http://store.example.com");
        for bad in [
            "javascript:alert(1)",
            "file:///etc/hosts",
            "claude://x",
            "ssh://tower.example",
            "store.example.com",
            "https://",
            "https:///x",
            "https://store.example.com@evil.example/x",
            "https://store.example.com\\@evil.example",
            "https://st\u{43e}re.example.com",
            "https://store.example.com/a b",
            "https://store.example.com/\u{202e}moc",
        ] {
            assert_eq!(Link::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_long_address_never_hides_whose_it_is() {
        let l = Link::parse("https://store.example.com.login.very-long-name.evil.example/account/settings").unwrap();
        assert!(l.label(30).starts_with(&l.host));
        let short = l.short(24);
        assert!(short.starts_with('\u{2026}') && short.ends_with("evil.example"));
        assert_eq!(short.chars().count(), 24);
    }

    #[test]
    fn a_command_is_kept_as_it_is_and_copied_only_when_all_of_it_shows() {
        let c = "cd ~/shop\n  ./import --dry-run \"a  b\"\n";
        let i = item(serde_json::json!({"id": "1", "text": "Run it", "command": c})).unwrap();
        assert_eq!(
            (i.command.as_deref(), i.no_copy),
            (Some(c.trim_end()), None),
            "a line end would run it when pasted"
        );
        let i = item(serde_json::json!({"id": "1", "text": "Run it", "command": c, "command_cut": true})).unwrap();
        assert_eq!(i.no_copy, Some(CUT));
        for hidden in ["ls \u{202e}fr mr", "ls\u{200b}", "ls \u{1b}[8m; rm x", "ls\rrm x"] {
            let i = item(serde_json::json!({"id": "1", "text": "Run it", "command": hidden})).unwrap();
            assert_eq!(i.no_copy, Some(UNSEEN), "{hidden:?}");
        }
    }

    #[test]
    fn odd_fields_never_lose_the_rest() {
        let l: ApiList = serde_json::from_value(serde_json::json!({"items": [
            {"id": "1", "text": "A", "at": "soon", "blocks": 3, "link": ["x"]},
            {"text": "no id"},
            {"id": "2", "text": "  "},
            {"id": "3", "text": "B", "state": "asleep"},
            {"id": "4", "text": "C\nD", "answer": "color", "state": "answered", "said": "blue"}]}))
        .unwrap();
        let items: Vec<Item> = l.items.iter().filter_map(|i| Item::from_api("studio:a1", i)).collect();
        assert_eq!(items.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), ["A", "C D"]);
        assert_eq!((items[1].answer, items[1].result().as_str()), (Some(Answer::Text), "Your answer: blue"));
        let c: Count = serde_json::from_value(serde_json::json!({"open": 2, "blocking": null, "rev": "a7"})).unwrap();
        assert_eq!((c.open, c.blocking, c.unsent, c.rev.as_str()), (2, 0, 0, Some("a7")));
    }

    #[test]
    fn what_blocks_is_first_and_a_finished_one_keeps_its_place() {
        let mk = |id: &str, at: f64, blocks: bool| {
            item(serde_json::json!({"id": id, "text": id, "at": at, "blocks": blocks})).unwrap()
        };
        let mut l = vec![mk("new", 9., false), mk("old", 1., false), mk("stuck", 5., true)];
        l.sort_by(order);
        assert_eq!(l.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["stuck", "old", "new"]);
        l[0] = l[0].after(&Act::Done);
        l.sort_by(order);
        assert_eq!(l[0].id, "stuck");
        let c = count(&l);
        assert_eq!((c.open, c.blocking, c.unsent), (2, 0, 1));
        l[0].sent = true;
        assert!(!l[0].waits_to_go());
    }

    #[test]
    fn the_words() {
        let c = |open, blocking, unsent| Count { open, blocking, unsent, ..Default::default() };
        assert_eq!(button(&c(6, 1, 1), false), "6 for you");
        assert_eq!(button(&c(6, 1, 1), true), "6");
        assert_eq!(button(&c(0, 0, 2), false), "2 to send");
        assert_eq!(button_name(&c(6, 1, 1), false), "6 things for you, the agent waits for 1");
        assert_eq!(button_name(&c(1, 0, 0), true), "1 thing for you");
        assert_eq!(button_name(&c(0, 0, 1), false), "1 answer to send");
        assert_eq!((goes(1).as_str(), along(0)), ("1 goes with your next message.", None));
        let rev = serde_json::json!(3);
        let b = Act::Answer("no".into()).body("studio", "a1", "t-1", &rev);
        assert_eq!((&b["answer"], &b["rev"]), (&serde_json::json!("no"), &rev));
        let b = Act::Reopen.body("studio", "a1", "t-1", &rev);
        assert_eq!((b.get("answer"), b.get("rev")), (None, None));
        assert_eq!(Act::Done.body("studio", "a1", "t-1", &serde_json::Value::Null).get("rev"), None, "an older server");
    }
}
