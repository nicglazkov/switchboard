//! A chat without a terminal (Antigravity #95, OpenCode #715, GitHub Copilot #716): its messages as the server gives them, what it asks,
//! and what is on its way to it. No drawing and no network here, only what the chat page of every window shows and
//! may do.
//!
//! What may be said about a message is kept strict: it is "sent" only when the server says so, a new try of one that
//! may have arrived carries the same id (the server takes an id once), and nothing here ever picks an answer.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hasher};

use serde::{Deserialize, Serialize};

use crate::CoreError;
use crate::accounts::Agent;
use crate::api::{lenient_opt, lenient_vec};

/// The agents' names in rows and requests.
pub const ANTIGRAVITY: &str = "antigravity";
pub const OPENCODE: &str = "opencode";
pub const COPILOT: &str = "copilot";
/// The longest message the server takes.
pub const SAY_MAX: usize = 20_000;

/// 32 hex digits nobody else has: a message's id, or a request's (X-Request-Id).
pub fn new_id() -> String {
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    let half = |salt: u64| {
        let mut h = std::hash::RandomState::new().build_hasher();
        h.write_u64(at ^ salt);
        h.finish()
    };
    format!("{:016x}{:016x}", half(1), half(2))
}

// ---------- a computer's Antigravity, OpenCode or GitHub Copilot ----------

/// `machines[].antigravity`, `.opencode` and `.copilot`. Missing while the setting is off, and from a helper that can't do it yet.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAcp {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub state: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub version: Option<String>,
    /// None: nobody has looked yet.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub signed_in: Option<bool>,
    /// The oldest version that works.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub need: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub install: Option<ApiInstall>,
    /// False: a Windows computer reached over SSH, where Windows can't save a sign-in. A missing field is true.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub can_sign_in: Option<bool>,
    /// With "unknown": what somebody has to do there first.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub why: Option<String>,
    /// Why there is no list of its models, and what to do about it.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub models_note: Option<String>,
    /// Antigravity's own usage report (limits per model group, with `at` and `error`).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub usage: Option<crate::api::ApiAccount>,
}

/// Whether Windows computers are offered for Antigravity. The real one has been tried there (#603). With false the apps
/// don't offer it, and their words follow.
pub const AGY_ON_WINDOWS: bool = true;

/// Antigravity isn't offered on a computer with this system.
pub fn agy_held_back(os: Option<&str>) -> bool {
    os == Some("windows") && !AGY_ON_WINDOWS
}

/// The same for any agent. OpenCode (#715) and GitHub Copilot (#716) chats don't run on Windows yet.
pub fn held_back(agent: Agent, os: Option<&str>) -> bool {
    match agent {
        Agent::Antigravity => agy_held_back(os),
        Agent::OpenCode | Agent::Copilot => os == Some("windows"),
        _ => false,
    }
}

/// Said when nobody can tell whether a start arrived.
pub const MAYBE_STARTED: &str = "The chat may already have started. Check the board before trying again.";

/// Why a job that starts an Antigravity chat failed: the server's reason, and what to do when it may have worked.
pub fn start_failed(why: &str, maybe: bool) -> String {
    if maybe { format!("{} {MAYBE_STARTED}", why.trim()).trim().to_string() } else { why.to_string() }
}

/// Said in place of Sign in, and before a chat starts, where that can't work (`can_sign_in`).
pub const NO_SIGN_IN: &str =
    "Antigravity can't sign in over SSH on Windows. Connect this computer with the Switchboard helper first.";

/// What runs in a terminal tab for such an agent on one computer, only ever after a press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgyRun {
    SignIn,
    Install,
    Update,
}

/// The maker's own way to install it, for the person to run.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiInstall {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub command: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub page: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgyState {
    Ready,
    SignedOut,
    Missing,
    Old,
    /// A word this version doesn't know: nothing starts there.
    Unknown,
}

impl ApiAcp {
    pub fn state(&self) -> AgyState {
        match self.state.as_deref() {
            // (over SSH on Windows nobody can tell, and an older server calls that ok)
            Some("ok") if !self.may_sign_in() && self.signed_in != Some(true) => AgyState::SignedOut,
            Some("ok") => AgyState::Ready,
            Some("signed_out") => AgyState::SignedOut,
            Some("missing") => AgyState::Missing,
            Some("old") => AgyState::Old,
            _ => AgyState::Unknown,
        }
    }

    pub fn may_sign_in(&self) -> bool {
        self.can_sign_in != Some(false)
    }

    /// The button that would make it work there, and what it runs when that is the maker's installer. None: there is
    /// nothing to press.
    pub fn fix(&self) -> Option<(AgyRun, &'static str, Option<&str>)> {
        let cmd = self.install.as_ref().and_then(|i| i.command.as_deref()).filter(|c| !c.trim().is_empty());
        match self.state() {
            AgyState::SignedOut if self.may_sign_in() => Some((AgyRun::SignIn, "Sign in", None)),
            AgyState::Missing => cmd.map(|c| (AgyRun::Install, "Install", Some(c))),
            AgyState::Old => cmd.map(|c| (AgyRun::Update, "Update", Some(c))),
            // (one that is there and never answers)
            AgyState::Unknown if self.state.as_deref() == Some("unknown") => {
                cmd.map(|c| (AgyRun::Install, "Install", Some(c)))
            }
            _ => None,
        }
    }

    /// Why no chat of `agent` can start on `label`, in a sentence. None when one can.
    pub fn why_not(&self, agent: Agent, label: &str) -> Option<String> {
        let name = agent.name();
        Some(match self.state() {
            AgyState::Ready => return None,
            AgyState::SignedOut if !self.may_sign_in() => {
                format!(
                    "Switchboard couldn't verify that {name} can run on {label}. Check the agent in Settings > Computers."
                )
            }
            AgyState::SignedOut => format!("Sign in to {name} on {label}."),
            AgyState::Missing => format!("Install {name} on {label}."),
            AgyState::Old => match (&self.version, &self.need) {
                (Some(v), Some(n)) => format!("Update {name} on {label} to {n} or newer. You have {v}."),
                _ => format!("Update {name} on {label}."),
            },
            AgyState::Unknown if self.why.is_some() => self.why.clone()?,
            AgyState::Unknown => {
                format!(
                    "Switchboard couldn't verify that {name} can run on {label}. Check the agent in Settings > Computers."
                )
            }
        })
    }
}

// ---------- what the server sends ----------

/// GET /api/transcript/<machine>/<sid>
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct ApiTranscript {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub items: Vec<ApiItem>,
    #[serde(default)]
    pub start: u64,
    #[serde(default)]
    pub end: u64,
    #[serde(default)]
    pub more: bool,
    #[serde(default)]
    pub reset: bool,
    /// There is more after `end`: read on right away.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub newer: Option<bool>,
    /// Text was looked for, and a part of a very long one was not looked through.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub left_out: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub working: Option<bool>,
    /// Typed since `after` while Claude works: the chat has it, and says it once its turn comes.
    #[serde(default, deserialize_with = "lenient_vec")]
    pub queued: Vec<ApiItem>,
}

/// One message, tool call, result or note. `k` says which.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct ApiItem {
    pub k: String,
    /// Where its record starts in the chat, and when it was written.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub o: Option<u64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub ts: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub id: Option<String>,
    /// The originating send, distinct from the transcript item's own id.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub request_id: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub text: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub verb: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub arg: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub path: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub cmd: Option<String>,
    /// What the person pasted, apart from what they typed.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub paste: Option<String>,
    /// A result: what the tool printed.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub out: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub err: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub stopped: Option<bool>,
    /// A note: what happened ("stopped", "error").
    #[serde(default, deserialize_with = "lenient_opt")]
    pub what: Option<String>,
    /// A note the app can help with: "sign_in", "agy_answers", "opencode_answers", "copilot_answers".
    #[serde(default, deserialize_with = "lenient_opt")]
    pub code: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub plan: Option<String>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub todos: Vec<ChatTask>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub todo: Option<ChatTask>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub questions: Vec<ChatQuestion>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub patch: Vec<(String, i64, i64, String)>,
    #[serde(default, alias = "patchLeft", deserialize_with = "lenient_opt")]
    pub patch_left: Option<usize>,
    /// Set during normalization when this result holds a code change diff (`patch`, `add`, or `cut`).
    #[serde(skip)]
    pub has_diff: bool,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub add: Option<usize>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub cut: Option<usize>,
    #[serde(skip)]
    pub details: String,
    #[serde(skip)]
    pub described: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct ChatTask {
    pub t: Option<String>,
    pub s: Option<String>,
    pub n: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct ChatQuestion {
    pub q: String,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub options: Vec<String>,
}

impl ApiItem {
    fn describe(&mut self) {
        if let Some(plan) = self.plan.take() {
            self.details = plan;
        }
        for task in self.todos.iter().chain(self.todo.iter()) {
            let status = match task.s.as_deref() {
                Some("completed") => "Done",
                Some("in_progress") => "Working",
                Some("pending") => "To do",
                _ => "Task",
            };
            let title = task.t.as_ref().filter(|t| !t.is_empty()).or(task.n.as_ref());
            if let Some(title) = title {
                self.details.push_str(&format!("{status}  {title}\n"));
            }
        }
        for q in &self.questions {
            self.details.push_str(&format!("{}\n{}\n", q.q, q.options.join(" / ")));
        }
        if !self.patch.is_empty() || self.patch_left.is_some() || self.add.is_some() || self.cut.is_some() {
            self.has_diff = true;
            let out = self.out.get_or_insert_with(String::new);
            if !out.is_empty() {
                out.push('\n');
            }
            if let (Some(add), Some(cut)) = (self.add, self.cut) {
                out.push_str(&format!("+{add} -{cut}\n"));
            } else if let Some(add) = self.add {
                out.push_str(&format!("+{add}\n"));
            }
            for (kind, old, new, text) in self.patch.drain(..) {
                if old == 0 && new == 0 && kind != "gap" {
                    let sign = match kind.as_str() {
                        "a" => "+",
                        "d" => "-",
                        _ => " ",
                    };
                    out.push_str(&format!("{sign}  {text}\n"));
                    continue;
                }
                match kind.as_str() {
                    "a" => out.push_str(&format!("+ {new}  {text}\n")),
                    "d" => out.push_str(&format!("- {old}  {text}\n")),
                    "gap" => out.push_str("…\n"),
                    _ => out.push_str(&format!("  {new}  {text}\n")),
                }
            }
            if let Some(n) = self.patch_left.filter(|n| *n > 0) {
                out.push_str(&format!("{n} more lines not shown"));
            }
        }
    }
}

/// GET /api/asks/<machine>/<sid>
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct ApiRequests {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub asks: Vec<ApiRequest>,
    /// Why it can't be answered from here, when it can't: a word, and a sentence for a person.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub why: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub says: Option<String>,
}

/// One thing an agent asked, in full (docs/specs/2026-12-24-feature-push/answering.md).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiRequest {
    pub id: String,
    /// "switchboard": the server's own question about a sub-chat, which has its own card (startask.rs).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub by: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub line: Option<String>,
    /// None when the server left it out: then there is nothing to say yes to.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub detail: Option<Vec<ApiDetail>>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub choices: Vec<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub cut: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub hidden: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub note: Option<String>,
    /// "permission", "question" or "plan"
    #[serde(default, deserialize_with = "lenient_opt")]
    pub kind: Option<String>,
    /// `line` isn't all of it.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub more: Option<bool>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub questions: Vec<crate::request::ApiAsked>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub review: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiDetail {
    pub name: String,
    pub value: String,
}

// ---------- answering ----------

/// An answer the app can put on a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Choice {
    Allow,
    Deny,
    /// A plan.
    Approve,
    Keep,
    /// A question, with its answers.
    Answer,
}

impl Choice {
    pub fn key(self) -> &'static str {
        match self {
            Choice::Allow => "allow",
            Choice::Deny => "deny",
            Choice::Approve => "approve",
            Choice::Keep => "keep",
            Choice::Answer => "answer",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Choice::Allow => "Allow once",
            Choice::Deny => "Don't allow",
            Choice::Approve => "Approve the plan",
            Choice::Keep => "Keep planning",
            Choice::Answer => "Send answer",
        }
    }
}

impl ApiRequest {
    /// The buttons, exactly what was offered and in that order. A yes needs its whole text on the card, so one
    /// without it, cut short or with characters that don't show loses the yes here too, whatever `choices` says.
    /// A choice this version doesn't know gets no button.
    pub fn buttons(&self) -> Vec<Choice> {
        let whole =
            self.detail.as_ref().is_some_and(|d| !d.is_empty()) && self.cut != Some(true) && self.hidden != Some(true);
        let mut out = Vec::new();
        for c in &self.choices {
            let c = match c.as_str() {
                "allow" if whole => Choice::Allow,
                "deny" => Choice::Deny,
                _ => continue,
            };
            if !out.contains(&c) {
                out.push(c);
            }
        }
        out
    }
}

/// What became of a call that must not happen twice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// The server said no, in its words: nothing happened.
    Refused(String),
    /// Nobody knows. Only the same id may go again.
    Unsure,
}

pub fn outcome<T>(res: &Result<T, CoreError>) -> Outcome {
    match res {
        Ok(_) => Outcome::Done,
        Err(CoreError::Unreachable | CoreError::Timeout | CoreError::Bad(_)) => Outcome::Unsure,
        // (a server that broke in the middle may have done it)
        Err(CoreError::Server { status: 408 | 500.., .. }) => Outcome::Unsure,
        Err(e) => Outcome::Refused(e.to_string()),
    }
}

/// A guarded message is only safe to put back when the job rules out delivery.
pub fn waiting_job_outcome(j: &crate::api::ApiJob) -> Option<Outcome> {
    if j.state.as_deref() == Some("error") && j.maybe_sent.is_none() {
        return Some(Outcome::Unsure);
    }
    job_outcome(j)
}

/// How a message's job stands. None: it is still on its way.
pub fn job_outcome(j: &crate::api::ApiJob) -> Option<Outcome> {
    match j.state.as_deref() {
        Some("done") => Some(Outcome::Done),
        Some("error") if j.maybe_sent != Some(false) => Some(Outcome::Unsure),
        Some("error") => Some(Outcome::Refused(
            j.error.clone().unwrap_or_else(|| "Your message wasn't sent. Check the chat and try again.".into()),
        )),
        _ => None,
    }
}

// ---------- the page ----------

/// A message on its way from this window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sending {
    pub id: String,
    pub text: String,
    pub state: SendState,
    /// The chat shows the same text since it went out, so it isn't drawn twice. Only its own job settles it.
    pub seen: bool,
    confirmed: bool,
    echo: Option<String>,
    /// Where the chat ended just before this was typed into its terminal. The same words from there on are this message.
    pub from: Option<u64>,
}

/// The helper's mark for a middle it left out.
const CUT: &str = "\n[...]\n";

/// Whether this message of the chat is the one that was sent. Claude Code writes a paste of several lines down apart
/// from what was typed, and tabs as spaces, so blanks count as one.
pub fn holds(item: &ApiItem, sent: &str) -> bool {
    let plain = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let (typed, paste) = (item.text.as_deref().unwrap_or("").trim(), item.paste.as_deref().unwrap_or("").trim());
    let said = match (typed.is_empty(), paste.is_empty()) {
        (false, true) => typed,
        (true, false) => paste,
        _ => return false,
    };
    let sent = plain(sent);
    match said.split_once(CUT) {
        _ if plain(said) == sent => true,
        Some((a, b)) => {
            let (a, b) = (plain(a), plain(b));
            sent.len() > a.len() + b.len() && sent.starts_with(&a) && sent.ends_with(&b)
        }
        None => false,
    }
}

/// Looks for a message typed into a chat's terminal in what the chat wrote since. A terminal gives no receipt, and the
/// hub's answer says only that the bytes got there: the chat's own words are the proof.
#[derive(Debug, Clone)]
pub struct Arrival {
    text: String,
    from: u64,
    /// Where to read on.
    pub after: u64,
    /// Earlier messages with the same words that the chat doesn't show yet: those come first.
    pub earlier: usize,
}

impl Arrival {
    pub fn new(text: &str, from: u64) -> Self {
        Self { text: text.into(), from, after: from, earlier: 0 }
    }

    /// Whether it is in this slice. None: this is another file by now, and nobody can tell from it.
    pub fn look(&mut self, t: &ApiTranscript) -> Option<bool> {
        if t.reset || t.end < self.after {
            return None;
        }
        self.after = t.end;
        let from = self.from;
        let mine = |i: &&ApiItem| {
            i.request_id.as_deref().is_none_or(str::is_empty) && i.o.is_some_and(|o| o >= from) && holds(i, &self.text)
        };
        let shown = t.items.iter().filter(|i| i.k == "user").filter(mine).count();
        let found = shown > self.earlier || t.queued.iter().any(|i| mine(&i));
        self.earlier = self.earlier.saturating_sub(shown);
        Some(found)
    }
}

/// How long a message in doubt may go again under its id. A chat's computer knows an id for a day.
pub const SAME_MESSAGE: f64 = 23. * 3600.;

/// Said when that time is over.
pub const TOO_OLD: &str = "Your message may have arrived. Check the chat before sending it again.";

/// A message nobody can call sent or refused yet, kept with its id outside the page: a closed tab or app must not
/// turn it into a new message.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Unsent {
    /// "<machine>:<sid>"
    pub chat: String,
    #[serde(serialize_with = "save_unsent_id", deserialize_with = "load_unsent_id")]
    pub id: String,
    pub text: String,
    /// When it first went out.
    pub at: f64,
    /// `Sending::from`, for one that was typed into a terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<u64>,
    /// It was refused while no page was open to say so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

// Older desktops offer a manual retry without the waiting rule. Their tty- prefix
// keeps the text available for recovery but disables retry. Only use it on disk.
fn save_unsent_id<S: serde::Serializer>(id: &str, serializer: S) -> Result<S::Ok, S::Error> {
    if id.starts_with("wait-") { serializer.serialize_str(&format!("tty-{id}")) } else { serializer.serialize_str(id) }
}

fn load_unsent_id<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<String, D::Error> {
    let id = String::deserialize(decoder)?;
    Ok(if id.starts_with("tty-wait-") { id[4..].to_owned() } else { id })
}

/// A start nobody knows the end of: what was asked, and the id it went out under.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UnsureStart {
    pub body: String,
    pub id: String,
    pub at: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendState {
    /// On its way to the chat's computer.
    Going,
    /// The computer has it. It shows here until the chat itself does.
    Taken,
    /// Nobody knows if it arrived.
    Unsure,
}

/// One chat's uploads, shared by all windows until the last file is accounted for.
#[derive(Default)]
pub struct Attachments {
    pub pending: usize,
    pub failed: Vec<String>,
}

impl Attachments {
    pub fn finish(&mut self, draft: &str, result: Result<String, String>) -> Option<String> {
        self.pending = self.pending.saturating_sub(1);
        match result {
            Ok(path) => {
                let sep = if draft.is_empty() || draft.ends_with(char::is_whitespace) { "" } else { " " };
                let path = if path.contains(' ') { format!("\"{path}\"") } else { path };
                Some(format!("{draft}{sep}{path} "))
            }
            Err(why) => {
                self.failed.push(why);
                None
            }
        }
    }

    pub fn ready(&self) -> bool {
        self.pending == 0 && self.failed.is_empty()
    }
}

/// One chat's messages as far as they are read, and what is on its way.
#[derive(Debug, Clone, Default)]
pub struct Page {
    items: Vec<ApiItem>,
    rows: Vec<(usize, bool)>,
    results: HashMap<String, usize>,
    item_ids: HashMap<(String, String), usize>,
    last_answers: Option<usize>,
    start: u64,
    end: u64,
    more: bool,
    pub working: bool,
    /// It was read at least once.
    pub loaded: bool,
    out: Vec<Sending>,
}

/// A row of the page.
#[derive(Debug, Clone, PartialEq)]
pub enum Row<'a> {
    You(&'a str),
    /// What the person pasted into the message written at `o`. It follows what they typed.
    Pasted {
        o: Option<u64>,
        text: &'a str,
    },
    Said(&'a str),
    Thought(&'a str),
    Tool {
        id: Option<&'a str>,
        verb: &'a str,
        what: &'a str,
        cmd: Option<&'a str>,
        out: Option<&'a str>,
        add: Option<usize>,
        cut: Option<usize>,
        has_diff: bool,
        state: ToolState,
    },
    Note {
        text: &'a str,
        sign_in: bool,
        /// Answering that agent's questions is off for that computer: its page in Settings has the switch.
        answers: bool,
        /// True when the note marks where the chat's model or effort changed (#176).
        model_change: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolState {
    Going,
    Done,
    /// The chat went on without saying what came of it (one that was turned down, for example).
    NoResult,
    Failed,
    Stopped,
}

impl Page {
    /// Where to read on from: what was written after what is here. None: read the newest.
    pub fn after(&self) -> Option<u64> {
        self.loaded.then_some(self.end)
    }

    /// Where older messages end, when there are any.
    pub fn before(&self) -> Option<u64> {
        (self.loaded && self.more).then_some(self.start)
    }

    pub(crate) fn row_offset(&self, n: usize) -> Option<u64> {
        self.items[self.rows.get(n)?.0].o
    }

    /// What of the chat is here: from where, to where, and how many things. The same again: nothing new was read.
    pub fn span(&self) -> (u64, u64, usize) {
        (self.start, self.end, self.items.len())
    }

    /// What came for `after` (None: the newest). An answer for another place than the page is at now is old: dropped.
    pub fn take(&mut self, asked: Option<u64>, t: ApiTranscript) {
        if asked != self.after() || (!t.reset && asked.is_some_and(|o| t.end < o)) {
            return;
        }
        let fresh = asked.is_none() || t.reset;
        if t.reset {
            // (another file: its places say nothing about a message typed before)
            self.out.iter_mut().for_each(|s| s.from = None);
        }
        let mut rebuild = false;
        let new = if fresh {
            // A replacement transcript may no longer contain the terminal echo.
            for s in &mut self.out {
                if s.id.starts_with("tty-") {
                    s.seen = s.echo.as_ref().is_some_and(|id| {
                        t.items.iter().any(|i| {
                            i.k == "user"
                                && i.id.as_ref() == Some(id)
                                && i.text.as_deref().is_some_and(|text| text.trim() == s.text)
                                && i.request_id.as_deref().is_none_or(|r| r.is_empty() || r == s.id)
                        })
                    });
                }
            }
            self.start = t.start;
            self.more = t.more;
            self.loaded = true;
            self.items = t.items;
            0
        } else {
            let at = self.items.len();
            rebuild = self.join(t.items);
            at
        };
        self.index(if rebuild { 0 } else { new });
        self.end = t.end;
        if let Some(w) = t.working {
            self.working = w;
        }
        // Its own copy is here, or the chat says it was not sent: the one on its way has done its job. Read from the
        // start, the same words may be an old message's, so that settles nothing.
        for i in &self.items[new..] {
            if !matches!(i.k.as_str(), "user" | "note") {
                continue;
            }
            let text = i.text.as_deref().unwrap_or("").trim();
            let request = i.request_id.as_deref().filter(|id| !id.is_empty());
            let at = self.out.iter().position(|s| {
                if let Some(id) = request {
                    return s.id == id && (i.k == "user" || text.ends_with(&format!("Not sent: {}", s.text)));
                }
                Self::proves(s, i, fresh)
                    || !fresh
                        && !s.seen
                        && (s.state != SendState::Unsure || (s.id.starts_with("tty-") && i.k == "user"))
                        && match i.k.as_str() {
                            "user" => holds(i, &s.text),
                            _ => text.ends_with(&format!("Not sent: {}", s.text)),
                        }
            });
            if let Some(at) = at
                && Self::proves(&self.out[at], i, fresh)
            {
                self.out.remove(at);
                continue;
            }
            if let Some(index) = at
                && i.k == "user"
                && request.is_none()
                && self.out[index].id.starts_with("tty-")
            {
                self.out[index].echo = i.id.clone().filter(|id| !id.is_empty());
            }
            match at {
                // Terminal echoes affect presentation only, even if they arrive after the timeout.
                Some(at) if self.out[at].state == SendState::Unsure && request.is_none() => {
                    self.out[at].seen = true;
                }
                Some(at) if self.out[at].state == SendState::Going => {
                    self.out[at].seen = true;
                    self.out[at].confirmed |= request.is_some();
                }
                Some(at) => {
                    self.out.remove(at);
                }
                None => {}
            }
        }
        for i in t.queued.iter().filter(|_| !fresh) {
            if let Some(s) = self.out.iter_mut().find(|s| s.state != SendState::Taken && Self::proves(s, i, fresh)) {
                s.state = SendState::Taken;
                s.seen = false;
            }
        }
    }

    /// The chat wrote these words after this was typed into its terminal: it arrived.
    fn proves(s: &Sending, i: &ApiItem, fresh: bool) -> bool {
        !fresh
            && matches!(i.k.as_str(), "user" | "queued")
            && i.request_id.as_deref().is_none_or(str::is_empty)
            && s.from.zip(i.o).is_some_and(|(from, o)| o >= from)
            && holds(i, &s.text)
    }

    /// This was typed into the chat's terminal, and `from` is where the chat ended before. What to look for now.
    pub fn typed_from(&mut self, id: &str, from: u64) -> Option<Arrival> {
        let at = self.out.iter().position(|s| s.id == id)?;
        self.out[at].from = Some(from);
        let text = self.out[at].text.clone();
        let earlier = self.out[..at].iter().filter(|s| s.text == text).count();
        Some(Arrival { earlier, ..Arrival::new(&text, from) })
    }

    /// Older messages, read back from `asked`.
    pub fn take_older(&mut self, asked: u64, t: ApiTranscript) {
        if self.before() != Some(asked) || t.start >= asked {
            return;
        }
        let mut items = t.items;
        items.append(&mut self.items);
        self.items = items;
        self.index(0);
        self.start = t.start;
        self.more = t.more;
    }

    fn join(&mut self, new: Vec<ApiItem>) -> bool {
        let mut rebuild = false;
        for item in new {
            if let Some(id) = &item.id {
                let key = (item.k.clone(), id.clone());
                if let Some(&at) = self.item_ids.get(&key) {
                    // A later snapshot can extend the same reply. A delayed
                    // shorter snapshot must never take those words back.
                    if item.k == "text" {
                        let old = self.items[at].text.as_deref().unwrap_or_default();
                        if item.text.as_deref().is_some_and(|t| t.len() > old.len() && t.starts_with(old)) {
                            rebuild |= old.trim().is_empty();
                            self.items[at].text = item.text;
                        }
                    }
                    continue;
                }
                self.item_ids.insert(key, self.items.len());
            }
            self.items.push(item);
        }
        rebuild
    }

    /// What is on its way, oldest first.
    pub fn out(&self) -> &[Sending] {
        &self.out
    }

    /// A message can go now: none is on its way, and none is in doubt.
    pub fn can_send(&self) -> bool {
        self.out.iter().all(|s| s.state == SendState::Taken)
    }

    /// Start sending `text`. None while another is on its way or in doubt, or with nothing to send.
    pub fn send(&mut self, text: &str) -> Option<Sending> {
        if !self.can_send() {
            return None;
        }
        self.send_next(text)
    }

    /// Separately receipted messages may follow a POST that is still in progress.
    pub fn send_next(&mut self, text: &str) -> Option<Sending> {
        let text = text.trim();
        if self.out.iter().any(|s| s.state == SendState::Unsure) || text.is_empty() {
            return None;
        }
        let s = Sending {
            id: new_id(),
            text: text.to_string(),
            state: SendState::Going,
            seen: false,
            confirmed: false,
            echo: None,
            from: None,
        };
        self.out.push(s.clone());
        Some(s)
    }

    /// One that was in doubt when its page closed is back, still in doubt.
    pub fn hold(&mut self, id: &str, text: &str) {
        if self.out.iter().all(|s| s.id != id) {
            self.out.push(Sending {
                id: id.into(),
                text: text.into(),
                state: SendState::Unsure,
                seen: false,
                confirmed: false,
                echo: None,
                from: None,
            });
        }
    }

    /// Keep the delivery rule on the saved message, including a manual retry after reopening.
    pub fn wait_send(&mut self, text: &str) -> Option<Sending> {
        self.send(text)?;
        let s = self.out.last_mut()?;
        s.id.insert_str(0, "wait-");
        Some(s.clone())
    }

    /// A terminal has no request IDs. Keep this distinction even when the page is reopened.
    pub fn terminal_send(&mut self, text: &str) -> Option<Sending> {
        self.send(text)?;
        let s = self.out.last_mut()?;
        s.id.insert_str(0, "tty-");
        Some(s.clone())
    }

    /// Try the one again that may not have arrived: the same id, so the server takes it once.
    pub fn send_again(&mut self) -> Option<Sending> {
        let s = self.out.iter_mut().find(|s| s.state == SendState::Unsure && !s.id.starts_with("tty-"))?;
        s.state = SendState::Going;
        Some(s.clone())
    }

    /// How sending `id` went. Refused: the text comes back for the box, and why.
    pub fn sent(&mut self, id: &str, how: Outcome) -> Option<(String, String)> {
        let at = self.out.iter().position(|s| s.id == id)?;
        match how {
            Outcome::Refused(why) => return Some((self.out.remove(at).text, why)),
            _ if self.out[at].confirmed || (self.out[at].seen && matches!(how, Outcome::Done)) => {
                self.out.remove(at);
            }
            Outcome::Done => self.out[at].state = SendState::Taken,
            // (the chat has said so meanwhile)
            Outcome::Unsure if self.out[at].from.is_some() && self.out[at].state == SendState::Taken => {}
            Outcome::Unsure => {
                self.out[at].seen &= id.starts_with("tty-");
                self.out[at].state = SendState::Unsure;
            }
        }
        None
    }

    /// Another window settled `id`, one way or the other: it leaves this page, which says neither.
    pub fn settled_elsewhere(&mut self, id: &str) {
        self.out.retain(|s| s.id != id);
    }

    /// The person gives up on the one that may not have arrived. Its text, for the box.
    pub fn forget(&mut self) -> Option<String> {
        let at = self.out.iter().position(|s| s.state == SendState::Unsure)?;
        Some(self.out.remove(at).text)
    }

    /// Nothing waits on the computer and nothing runs: what it took is in the chat, however the chat wrote it down.
    pub fn quiet(&mut self) {
        self.out.retain(|s| s.state != SendState::Taken);
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.out.is_empty()
    }

    /// Index new items once. Drawing a row needs one lookup even in a long transcript.
    fn index(&mut self, start: usize) {
        if start == 0 {
            self.rows.clear();
            self.results.clear();
            self.item_ids.clear();
            self.last_answers = None;
        }
        for n in start..self.items.len() {
            let i = &mut self.items[n];
            if start == 0
                && let Some(id) = &i.id
            {
                self.item_ids.insert((i.k.clone(), id.clone()), n);
            }
            if !i.described {
                i.describe();
                i.described = true;
            }
            if i.k == "result" {
                if let Some(id) = &i.id {
                    self.results.insert(id.clone(), n);
                }
                continue;
            }
            let paste = i.k == "user" && i.paste.as_ref().is_some_and(|t| !t.trim().is_empty());
            if let Some(row) = self.item_row(n) {
                if matches!(row, Row::Note { answers: true, .. }) {
                    self.last_answers = Some(self.rows.len());
                }
                self.rows.push((n, false));
            }
            if paste {
                self.rows.push((n, true));
            }
        }
    }

    pub fn latest_answers(&self, n: usize) -> bool {
        self.last_answers == Some(n)
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// Transcript item id for row `n`, when present (keeps in-chat find anchored to the right message, #950).
    pub fn row_item_id(&self, n: usize) -> Option<&str> {
        let &(item, _) = self.rows.get(n)?;
        self.items[item].id.as_deref().filter(|id| !id.is_empty())
    }

    /// An offset can be reused after a transcript is trimmed. Check the original text as well.
    pub fn reminder_row(&self, id: &str, source: Option<&crate::todo::ReplySource>) -> Option<usize> {
        use sha2::{Digest, Sha256};
        (0..self.row_count()).find(|&n| {
            if self.row_item_id(n) != Some(id) {
                return false;
            }
            let Some(Row::Said(text)) = self.row(n) else { return false };
            source.is_none_or(|s| {
                self.row_offset(n) == Some(s.at) && format!("{:x}", Sha256::digest(text.as_bytes())) == s.digest
            })
        })
    }

    pub fn rows(&self) -> Vec<Row<'_>> {
        (0..self.row_count()).filter_map(|n| self.row(n)).collect()
    }

    pub fn row(&self, n: usize) -> Option<Row<'_>> {
        let &(item, paste) = self.rows.get(n)?;
        let i = &self.items[item];
        if paste {
            return Some(Row::Pasted { o: i.o, text: i.paste.as_deref()? });
        }
        self.item_row(item)
    }

    fn item_row(&self, n: usize) -> Option<Row<'_>> {
        let i = &self.items[n];
        let text = i.text.as_deref().filter(|t| !t.trim().is_empty());

        match (i.k.as_str(), text) {
            ("user", Some(t)) => Some(Row::You(t)),
            ("text", Some(t)) => Some(Row::Said(t)),
            ("think", Some(t)) => Some(Row::Thought(t)),
            ("note", Some(text)) => {
                let code = |c| i.code.as_deref() == Some(c);
                Some(Row::Note {
                    text,
                    sign_in: code("sign_in"),
                    answers: Agent::ACP.iter().any(|a| code(a.answers())),
                    model_change: i.what.as_deref() == Some("model"),
                })
            }
            // (these come with no words of their own)
            ("note", None) if i.what.as_deref() == Some("stopped") => {
                Some(Row::Note { text: "Stopped.", sign_in: false, answers: false, model_change: false })
            }
            ("note", None) if i.what.as_deref() == Some("compacted") => {
                Some(Row::Note { text: "Conversation compacted.", sign_in: false, answers: false, model_change: false })
            }
            ("tool", _) => {
                let res = i.id.as_deref().and_then(|id| self.results.get(id).map(|n| &self.items[*n]));
                let state = match res {
                    Some(r) if r.stopped == Some(true) => ToolState::Stopped,
                    Some(r) if r.err == Some(true) => ToolState::Failed,
                    None if self.working => ToolState::Going,
                    None => ToolState::NoResult,
                    Some(_) => ToolState::Done,
                };
                let what = [&i.arg, &i.path, &i.name].into_iter().flatten().find(|s| !s.trim().is_empty());
                Some(Row::Tool {
                    id: i.id.as_deref(),
                    verb: i.verb.as_deref().unwrap_or("Used"),
                    what: what.map_or("a tool", |s| s.as_str()),
                    cmd: i.cmd.as_deref().or(Some(i.details.as_str())).filter(|c| !c.trim().is_empty()),
                    out: res.and_then(|r| r.out.as_deref()).filter(|o| !o.trim().is_empty()),
                    add: res.and_then(|r| r.add),
                    cut: res.and_then(|r| r.cut),
                    has_diff: res.is_some_and(|r| r.has_diff),
                    state,
                })
            }
            _ => None,
        }
    }
}

/// Said when nothing can be read or sent because the home computer is out of reach.
pub const AWAY: &str = "Can't reach your home computer. Check its connection before sending another message.";

/// Said when the chat's own computer is out of reach.
pub fn computer_away(label: &str) -> String {
    format!("{label} is offline. You can send messages when it reconnects.")
}

#[derive(Deserialize)]
pub struct Subagents {
    pub agents: Vec<Subagent>,
    pub more: usize,
}

#[derive(Deserialize)]
pub struct Subagent {
    pub id: String,
    pub name: String,
    pub state: String,
    pub parent: Option<String>,
    pub asked: Option<String>,
    pub elapsed: Option<u64>,
    pub tokens: Option<u64>,
    pub result: Option<String>,
    pub error: Option<String>,
}

impl Subagent {
    pub fn details(&self) -> String {
        let mut parts = Vec::new();
        if let Some(s) = self.elapsed {
            parts.push(if s < 60 { format!("{s}s") } else { format!("{}m {}s", s / 60, s % 60) });
        }
        if let Some(n) = self.tokens {
            parts.push(format!("{n} tokens in last reply"));
        }
        parts.join(" · ")
    }
}

#[test]
fn subagent_reports_last_reply_and_keeps_unknowns_out() {
    let a: Subagent = serde_json::from_str(
        r#"{"id":"a","name":"A","state":"running","asked":"Find bugs","elapsed":61,"tokens":123}"#,
    )
    .unwrap();
    assert_eq!(a.asked.as_deref(), Some("Find bugs"));
    assert_eq!(a.details(), "1m 1s · 123 tokens in last reply");
    let old: Subagent = serde_json::from_str(r#"{"id":"b","name":"B","state":"failed"}"#).unwrap();
    assert!(old.details().is_empty());
}

impl Subagents {
    pub fn tree(&self) -> Vec<(usize, &Subagent)> {
        let mut children = HashMap::<&str, Vec<&Subagent>>::new();
        let ids: HashSet<_> = self.agents.iter().map(|a| a.id.as_str()).collect();
        for a in &self.agents {
            if let Some(parent) = a.parent.as_deref() {
                children.entry(parent).or_default().push(a);
            }
        }
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        let roots = self.agents.iter().filter(|a| a.parent.as_deref().is_none_or(|p| !ids.contains(p)));
        for root in roots.chain(&self.agents) {
            let mut stack = vec![(0, root)];
            while let Some((depth, a)) = stack.pop() {
                if seen.insert(&a.id) {
                    out.push((depth, a));
                    if let Some(kids) = children.get(a.id.as_str()) {
                        stack.extend(kids.iter().rev().map(|&kid| (depth + 1, kid)));
                    }
                }
            }
        }
        out
    }
}

#[test]
fn a_hundred_subagents_keep_their_parent_state_and_report() {
    let agents: Vec<_> = (0..100)
        .rev()
        .map(|n| {
            serde_json::json!({
                "id": n.to_string(), "name": format!("Worker {n}"),
                "parent": (n != 0).then(|| ((n-1)/4).to_string()),
                "state": (["running", "finished", "failed", "stopped"][n % 4]),
                "asked": "Inspect changes", "elapsed": 62, "tokens": n,
                "result": (n % 4 == 1).then(|| format!("Report {n}"))
            })
        })
        .collect();
    let list: Subagents = serde_json::from_value(serde_json::json!({"agents":agents,"more":0})).unwrap();
    let tree = list.tree();
    assert_eq!(tree.len(), 100);
    let mut seen = HashMap::new();
    for (depth, a) in tree {
        if let Some(parent) = &a.parent {
            assert_eq!(seen.get(parent), Some(&(depth - 1)));
        }
        assert!(seen.insert(a.id.clone(), depth).is_none());
        assert_eq!(a.asked.as_deref(), Some("Inspect changes"));
        assert!(a.details().starts_with("1m 2s"));
        assert_eq!(a.result.is_some(), a.state == "finished");
    }
}

#[test]
fn subagents_include_orphans_and_cycles_once() {
    let list: Subagents = serde_json::from_str(
        r#"{"more":0,"agents":[
        {"id":"b","name":"B","parent":"a","state":"failed"},
        {"id":"a","name":"A","parent":"b","state":"running"},
        {"id":"c","name":"C","parent":"gone","state":"finished","result":"Done"}
    ]}"#,
    )
    .unwrap();
    let rows = list.tree();
    assert_eq!(rows.iter().map(|(d, a)| (*d, a.id.as_str())).collect::<Vec<_>>(), [(0, "c"), (0, "b"), (1, "a")]);
    assert_eq!(rows[0].1.result.as_deref(), Some("Done"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slice(v: serde_json::Value) -> ApiTranscript {
        serde_json::from_value(v).unwrap()
    }
    fn said(k: &str, id: &str, text: &str) -> serde_json::Value {
        serde_json::json!({"k": k, "id": id, "o": 1, "text": text})
    }
    fn page() -> Page {
        let mut p = Page::default();
        p.take(None, slice(serde_json::json!({"items": [said("user", "0.0", "hello")], "start": 0, "end": 40})));
        p
    }

    #[test]
    fn files_join_the_latest_draft_and_a_failure_holds_the_message() {
        let mut a = Attachments { pending: 3, ..Default::default() };
        let first = a.finish("Look", Ok("one".into())).unwrap();
        assert!(!a.ready());
        assert_eq!(a.finish(&first, Err("missing".into())), None);
        let last = a.finish(&format!("{first}and"), Ok("two words".into())).unwrap();
        assert_eq!(last, "Look one and \"two words\" ");
        assert!(!a.ready());
        a.failed.clear();
        assert!(a.ready());
    }

    #[test]
    fn a_delta_cannot_rewind_or_repeat_an_item() {
        let mut p = page();
        let item = said("text", "40.0", "answer");
        p.take(Some(40), slice(serde_json::json!({"end": 10, "items": [item]})));
        assert_eq!(p.span(), (0, 40, 1));
        p.take(Some(40), slice(serde_json::json!({"end": 50, "items": [item, item]})));
        assert_eq!(p.span(), (0, 50, 2));
        p.take(Some(50), slice(serde_json::json!({"reset": true, "end": 10, "items": []})));
        assert_eq!(p.after(), Some(10));
    }

    #[test]
    fn uncertainty_needs_the_request_id_even_when_text_arrives_first() {
        let mut p = page();
        let s = p.send("yes").unwrap();
        p.take(Some(40), slice(serde_json::json!({"end":50,"items":[said("user","a","yes")]})));
        p.sent(&s.id, Outcome::Unsure);
        assert!(!p.out()[0].seen);
        for (end, id) in [(60, "other"), (70, s.id.as_str())] {
            let row = serde_json::json!({"k":"user","text":"yes","request_id":id});
            p.take(p.after(), slice(serde_json::json!({"end":end,"items":[row]})));
            assert_eq!(p.can_send(), end == 70);
        }
    }

    #[test]
    fn terminal_echo_hides_only_the_extra_copy_on_either_side_of_timeout() {
        for early in [true, false] {
            let mut p = page();
            let s = p.terminal_send("go on").unwrap();
            let echo = slice(serde_json::json!({"end":50,"items":[said("user","1","go on")]}));
            if early {
                p.take(Some(40), echo.clone());
            }
            p.sent(&s.id, Outcome::Unsure);
            if !early {
                p.take(Some(40), echo);
            }
            assert!(p.out()[0].seen);
            assert_eq!(p.out()[0].state, SendState::Unsure);
            assert!(!p.can_send());
            assert!(p.send_again().is_none());
            for id in ["1", "another"] {
                p.take(Some(50), slice(serde_json::json!({"reset":true,"end":50,"items":[said("user",id,"go on")]})));
                assert_eq!(p.out()[0].seen, id == "1");
                assert_eq!(p.out()[0].state, SendState::Unsure);
                assert!(p.send_again().is_none());
            }
            p.take(Some(50), slice(serde_json::json!({"reset":true,"end":0,"items":[]})));
            assert!(!p.out()[0].seen);
            assert_eq!(p.forget().as_deref(), Some("go on"));
        }
    }

    #[test]
    fn a_terminal_message_in_the_chat_settles_itself() {
        let at = |o: u64, extra: serde_json::Value| {
            let mut v = serde_json::json!({"k": "user", "id": o.to_string(), "o": o});
            v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            v
        };
        // while it is still being looked for, and after it was given up on
        for doubt in [false, true] {
            let mut p = page();
            let s = p.terminal_send("go on").unwrap();
            p.typed_from(&s.id, 50).unwrap();
            if doubt {
                p.sent(&s.id, Outcome::Unsure);
            }
            // the same words from before it was typed, other words, and another device's message say nothing
            let other = [
                at(45, serde_json::json!({"text": "go on"})),
                at(55, serde_json::json!({"text": "go on then"})),
                at(56, serde_json::json!({"text": "go on", "request_id": "from-a-phone"})),
            ];
            p.take(Some(40), slice(serde_json::json!({"end": 60, "items": other})));
            assert!(!p.can_send());
            p.take(
                Some(60),
                slice(serde_json::json!({"end": 70, "items": [at(60, serde_json::json!({"text": "go on"}))]})),
            );
            assert!(p.out().is_empty() && p.can_send());
            assert_eq!(p.sent(&s.id, Outcome::Unsure), None, "a late end of the look changes nothing");
            assert!(p.can_send());
        }
        // typed while Claude works: the chat has it, and shows it later
        let mut p = page();
        let s = p.terminal_send("and\n\tthis").unwrap();
        p.typed_from(&s.id, 40).unwrap();
        let waits = serde_json::json!({"k": "queued", "o": 40, "text": "", "paste": "and\n    this"});
        p.take(Some(40), slice(serde_json::json!({"end": 60, "items": [], "queued": [waits]})));
        p.sent(&s.id, Outcome::Unsure);
        assert_eq!(p.out()[0].state, SendState::Taken);
        assert!(p.can_send());
        // the same again behind it, which doesn't get there: the first one's turn is not its proof
        let b = p.terminal_send("and\n\tthis").unwrap();
        let mut find = p.typed_from(&b.id, 60).unwrap();
        assert_eq!(find.earlier, 1);
        let first = slice(serde_json::json!({"end": 90, "items": [at(70, serde_json::json!({"text": "and this"}))]}));
        assert_eq!(find.look(&first), Some(false));
        p.take(Some(60), first);
        p.sent(&b.id, Outcome::Unsure);
        assert_eq!(p.out().iter().map(|s| (&s.id, s.state)).collect::<Vec<_>>(), [(&b.id, SendState::Unsure)]);
        // the chat's file was replaced: nobody can tell any more, whatever is in it
        p.take(Some(90), slice(serde_json::json!({"reset": true, "end": 95, "items": [at(92, serde_json::json!({"text": "and this"}))]})));
        p.take(
            Some(95),
            slice(serde_json::json!({"end": 99, "items": [at(96, serde_json::json!({"text": "and this"}))]})),
        );
        assert!(!p.can_send() && p.send_again().is_none());
    }

    #[test]
    fn looking_for_a_terminal_message() {
        let mut find = Arrival::new("go on", 40);
        let got = |end: u64, items: serde_json::Value| slice(serde_json::json!({"end": end, "items": items}));
        assert_eq!(find.look(&got(60, serde_json::json!([{"k": "text", "o": 41, "text": "go on"}]))), Some(false));
        assert_eq!(find.after, 60);
        assert_eq!(
            find.clone().look(&got(70, serde_json::json!([{"k": "user", "o": 61, "text": "go on"}]))),
            Some(true)
        );
        let waits = serde_json::json!({"end": 70, "items": [], "queued": [{"k": "queued", "o": 61, "text": "go on"}]});
        assert_eq!(find.clone().look(&slice(waits)), Some(true));
        assert_eq!(find.look(&slice(serde_json::json!({"reset": true, "end": 90, "items": []}))), None);
        // a long paste comes with its middle left out
        let long: String = (0..900).map(|n| format!("line {n}\n")).collect();
        let cut = format!("{}\n[...]\n{}", &long[..4000], &long[long.len() - 2000..]);
        let said = |paste: &str| ApiItem { paste: Some(paste.into()), ..Default::default() };
        assert!(holds(&said(&cut), &long) && holds(&said(long.trim()), &long));
        assert!(!holds(&said(&cut), &long.replace("line 899", "line 898")));
        assert!(!holds(&ApiItem::default(), "go on"));
    }

    #[test]
    fn a_terminal_message_cannot_be_replayed_even_after_reopening() {
        let mut p = page();
        let s = p.terminal_send("hello").unwrap();
        p.sent(&s.id, Outcome::Unsure);
        assert!(p.send_again().is_none());
        let mut reopened = page();
        reopened.hold(&s.id, &s.text);
        assert!(reopened.send_again().is_none());
        assert_eq!(reopened.forget().as_deref(), Some("hello"));
        p.take(Some(40), slice(serde_json::json!({"start":40,"end":50,"items":[said("user","1","hello")]})));
        assert!(!p.can_send(), "another device can send the same words");
        p.settled_elsewhere(&s.id);
        assert!(p.can_send());
    }

    #[test]
    fn paging_cannot_duplicate_a_nonadvancing_slice() {
        let mut p = Page::default();
        let t = slice(serde_json::json!({"start":10,"more":true,"end":20,"items":[said("text","1","hi")]}));
        p.take(None, t.clone());
        p.take_older(10, t);
        assert_eq!(p.row_count(), 1);
    }

    #[test]
    fn indexed_rows_join_late_results_and_survive_paging() {
        let mut p = Page::default();
        p.take(
            None,
            slice(serde_json::json!({"start":10,"more":true,"end":20,"items":[
                {"k":"tool","id":"edit","path":"example.rs"},
                {"k":"tool","id":"list","todos":[{"t":"Read","s":"completed"}]},
                {"k":"tool","id":"plan","plan":"Check the result"}
            ]})),
        );
        p.take(
            Some(20),
            slice(serde_json::json!({"start":20,"end":30,"items":[
                {"k":"result","id":"edit","patch":[["d",1,0,"old"],["a",0,1,"new"]],"patch_left":2}
            ]})),
        );
        p.take_older(
            10,
            slice(serde_json::json!({"start":0,"end":10,"items":[
                {"k":"user","text":"edit","paste":"example"}
            ]})),
        );
        assert_eq!(p.row_count(), 5);
        assert!(matches!(p.row(1), Some(Row::Pasted { text: "example", .. })));
        assert!(matches!(p.row(2), Some(Row::Tool { out: Some(s), .. })
            if s.contains("- 1  old\n+ 1  new") && s.contains("2 more")));
        assert!(matches!(p.row(3), Some(Row::Tool { cmd: Some("Done  Read\n"), .. })));
        assert!(matches!(p.row(4), Some(Row::Tool { cmd: Some("Check the result"), .. })));
    }

    #[test]
    fn ids_are_32_hex_digits_and_never_the_same() {
        let ids: HashSet<String> = (0..500).map(|_| new_id()).collect();
        assert_eq!(ids.len(), 500);
        assert!(ids.iter().all(|i| i.len() == 32 && i.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))));
    }

    #[test]
    fn only_the_offered_answers_get_a_button() {
        let r = |choices: &[&str], extra: serde_json::Value| {
            let mut v = serde_json::json!({"id": "q-1", "choices": choices,
                "detail": [{"name": "command", "value": "rm notes.txt"}]});
            v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            serde_json::from_value::<ApiRequest>(v).unwrap().buttons()
        };
        let none = serde_json::json!({});
        assert_eq!(r(&["allow", "deny"], none.clone()), [Choice::Allow, Choice::Deny]);
        assert_eq!(r(&["deny"], none.clone()), [Choice::Deny]);
        assert_eq!(r(&["deny", "always", "deny"], none.clone()), [Choice::Deny], "an unknown answer is not guessed");
        assert!(r(&[], none).is_empty());
        // without the whole text there is no yes, whatever the server lists
        for e in [
            serde_json::json!({"cut": true}),
            serde_json::json!({"hidden": true}),
            serde_json::json!({"detail": null}),
            serde_json::json!({"detail": []}),
        ] {
            assert_eq!(r(&["allow", "deny"], e.clone()), [Choice::Deny], "{e}");
        }
    }

    #[test]
    fn a_message_goes_once_and_a_new_try_keeps_its_id() {
        let mut p = page();
        assert!(p.send("  ").is_none());
        let a = p.send(" and now? ").unwrap();
        assert_eq!(a.text, "and now?");
        assert!(p.send("and now?").is_none(), "a second press while it goes sends nothing");
        assert!(p.send_again().is_none());
        assert_eq!(p.sent(&a.id, Outcome::Unsure), None);
        assert!(p.send("something else").is_none(), "nothing else goes until it is known or given up");
        assert_eq!(p.send_again().unwrap().id, a.id);
        assert!(p.send_again().is_none());
        p.sent(&a.id, Outcome::Done);
        // it waits on the computer, and another one can go
        let b = p.send("and now?").unwrap();
        assert_ne!(b.id, a.id, "a new message has a new id");
        p.sent(&b.id, Outcome::Done);
        assert_eq!(p.out().len(), 2);
        // the chat has the first now: it is there once, and the other still waits
        p.take(Some(40), slice(serde_json::json!({"items": [said("user", "40.0", "and now?")], "end": 80})));
        assert_eq!(p.out().iter().map(|s| &s.id).collect::<Vec<_>>(), [&b.id]);
        assert_eq!(p.rows(), [Row::You("hello"), Row::You("and now?")]);
        p.quiet();
        assert!(p.out().is_empty());
    }

    #[test]
    fn a_message_taken_into_the_turn_that_was_going_is_there_once() {
        let mut p = page();
        p.take(
            Some(40),
            slice(serde_json::json!({"items": [said("text", "40.0", "Looking")], "end": 60, "working": true})),
        );
        let a = p.send("and the footer").unwrap();
        p.sent(&a.id, Outcome::Done);
        let mut joined = said("user", "60.0", "and the footer");
        joined["mid"] = true.into();
        p.take(Some(60), slice(serde_json::json!({"items": [joined], "end": 90})));
        assert!(p.out().is_empty());
        assert_eq!(p.rows(), [Row::You("hello"), Row::Said("Looking"), Row::You("and the footer")]);
        assert!(p.working);
    }

    #[test]
    fn downgraded_desktop_cannot_retry_a_waiting_message_as_an_ordinary_one() {
        for id in ["wait-123", "tty-123", "123"] {
            let pending = Unsent { id: id.into(), text: "Later".into(), ..Default::default() };
            let disk = serde_json::to_value(&pending).unwrap();
            let mut old = Page::default();
            old.hold(disk["id"].as_str().unwrap(), disk["text"].as_str().unwrap());
            assert_eq!(old.send_again().is_some(), id == "123");
            assert_eq!(serde_json::from_value::<Unsent>(disk).unwrap(), pending);
        }
    }

    #[test]
    fn waiting_message_keeps_its_rule_after_reopening() {
        let mut page = Page::default();
        let sent = page.wait_send("Later").unwrap();
        assert!(sent.id.starts_with("wait-"));
        let mut reopened = Page::default();
        reopened.hold(&sent.id, &sent.text);
        assert_eq!(reopened.send_again().unwrap().id, sent.id);
        assert!(reopened.send_again().is_none());
    }

    #[test]
    fn a_refused_message_comes_back_to_the_box() {
        let mut p = page();
        let a = p.send("go on").unwrap();
        let back = p.sent(&a.id, Outcome::Refused("Answer its question first.".into()));
        assert_eq!(back, Some(("go on".into(), "Answer its question first.".into())));
        let b = p.send("go on").unwrap();
        assert_ne!(a.id, b.id);
        assert_eq!(p.sent(&a.id, Outcome::Done), None, "a late answer about the old one changes nothing");
        assert_eq!(p.out()[0].state, SendState::Going);
        p.quiet();
        assert_eq!(p.out().len(), 1, "one on its way stays");
        p.sent(&b.id, Outcome::Unsure);
        assert_eq!(p.forget().as_deref(), Some("go on"));
    }

    #[test]
    fn an_older_message_with_the_same_words_is_not_the_new_one() {
        let old = |end: u64, reset: bool| {
            let items = [said("user", "0.0", "go on"), said("text", "20.0", "Done")];
            slice(serde_json::json!({"items": items, "start": 0, "end": end, "reset": reset}))
        };
        let no = || Outcome::Refused("No.".into());
        // sent before the chat was read, and while its file was replaced
        for (mut p, asked) in [(Page::default(), None), (page(), Some(40))] {
            let a = p.send("go on").unwrap();
            p.take(asked, old(40, asked.is_some()));
            assert_eq!(p.out().len(), 1);
            assert_eq!(p.sent(&a.id, no()), Some(("go on".into(), "No.".into())));
            // in doubt, or taken: the same
            for how in [Outcome::Unsure, Outcome::Done] {
                let b = p.send("go on").unwrap();
                p.sent(&b.id, how);
                p.take(Some(40), old(40, true));
                assert_eq!(p.out().len(), 1);
                p.forget();
            }
        }
        // the same words arrive while it is on its way: drawn once, and still its job's to settle
        let mut p = page();
        let a = p.send("go on").unwrap();
        let came = serde_json::json!({"items": [said("user", "40.0", "go on")], "end": 80});
        p.take(Some(40), slice(came));
        assert!(p.out()[0].seen);
        assert_eq!(p.clone().sent(&a.id, no()), Some(("go on".into(), "No.".into())));
        p.sent(&a.id, Outcome::Done);
        assert!(p.out().is_empty());
    }

    #[test]
    fn the_chat_saying_it_was_not_sent_ends_the_wait() {
        let mut p = page();
        let a = p.send("go on").unwrap();
        p.sent(&a.id, Outcome::Done);
        let note = serde_json::json!({"k": "note", "id": "40.0", "what": "error", "code": "sign_in",
            "text": "Antigravity is signed out on this computer. Not sent: go on"});
        p.take(Some(40), slice(serde_json::json!({"items": [note], "end": 80})));
        assert!(p.out().is_empty());
        assert!(matches!(p.rows()[1], Row::Note { sign_in: true, answers: false, .. }));
        let off = serde_json::json!({"k": "note", "id": "80.0", "what": "error", "code": "agy_answers", "text": "It is off."});
        p.take(Some(80), slice(serde_json::json!({"items": [off], "end": 90})));
        assert!(matches!(p.rows()[2], Row::Note { sign_in: false, answers: true, .. }));
    }

    #[test]
    fn growing_reply_keeps_its_row_and_ignores_a_shorter_replay() {
        let mut p = page();
        for (end, text) in [(50, "Hi"), (60, "Hi there"), (70, "Hi")] {
            p.take(p.after(), slice(serde_json::json!({"items": [said("text", "reply", text)], "end": end})));
        }
        assert_eq!(p.rows(), [Row::You("hello"), Row::Said("Hi there")]);
    }

    #[test]
    fn slices_join_without_doubles_and_an_old_answer_is_dropped() {
        let mut p = page();
        let next = serde_json::json!({"items": [said("text", "40.0", "Hi")], "start": 40, "end": 70, "working": true});
        p.take(Some(40), slice(next.clone()));
        p.take(Some(40), slice(next)); // the same look twice (the second was on its way already)
        assert_eq!(p.rows(), [Row::You("hello"), Row::Said("Hi")]);
        assert!(p.working);
        // what does not say leaves it, what says it is over ends it
        p.take(Some(70), slice(serde_json::json!({"items": [], "end": 70})));
        assert!(p.working);
        p.take(Some(70), slice(serde_json::json!({"items": [], "end": 70, "working": false})));
        assert!(!p.working);
        let reset = serde_json::json!({"items": [said("text", "9.0", "New file")], "end": 30, "reset": true});
        p.take(Some(70), slice(reset));
        assert_eq!(p.rows(), [Row::Said("New file")]);
        assert_eq!(p.after(), Some(30));
    }

    #[test]
    fn older_messages_go_in_front() {
        let mut p = Page::default();
        let newest = serde_json::json!({"items": [said("text", "90.0", "b")], "start": 90, "end": 99, "more": true});
        p.take(None, slice(newest));
        assert_eq!(p.before(), Some(90));
        let older = slice(serde_json::json!({"items": [said("user", "0.0", "a")], "start": 0, "end": 90}));
        p.take_older(90, older.clone());
        p.take_older(90, older);
        assert_eq!(p.rows(), [Row::You("a"), Row::Said("b")]);
        assert_eq!((p.before(), p.after()), (None, Some(99)));
    }

    #[test]
    fn a_tool_and_its_result_are_one_row() {
        let mut p = Page::default();
        let all = serde_json::json!({"end": 9, "working": true, "items": [
            {"k": "tool", "id": "1", "verb": "Ran", "arg": "List files", "cmd": "ls"},
            {"k": "result", "id": "1", "out": "notes.txt"},
            {"k": "tool", "id": "2", "verb": "Ran", "arg": "make"},
            {"k": "result", "id": "2", "err": true},
            {"k": "tool", "id": "3", "verb": "Read", "path": "notes.txt"},
            {"k": "note", "what": "stopped"},
            {"k": "note", "what": "turn"},
            {"k": "later", "text": "a kind from a newer server"}]});
        p.take(None, slice(all));
        let rows = p.rows();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[3], Row::Note { text: "Stopped.", sign_in: false, answers: false, model_change: false });
        let (verb, what, state) = ("Ran", "List files", ToolState::Done);
        let Row::Tool { id: rows_id, .. } = rows[0] else { panic!() };
        assert!(rows_id.is_some());
        assert_eq!(
            rows[0],
            Row::Tool {
                id: rows_id,
                verb,
                what,
                cmd: Some("ls"),
                out: Some("notes.txt"),
                add: None,
                cut: None,
                has_diff: false,
                state,
            }
        );
        assert!(matches!(rows[1], Row::Tool { state: ToolState::Failed, .. }));
        assert!(matches!(rows[2], Row::Tool { state: ToolState::Going, what: "notes.txt", .. }));
        p.working = false;
        assert!(matches!(p.rows()[2], Row::Tool { state: ToolState::NoResult, .. }), "never as if it had run");
    }

    #[test]
    fn what_may_have_happened_is_never_called_refused() {
        let e = |e| outcome::<()>(&Err(e));
        assert_eq!(e(CoreError::Timeout), Outcome::Unsure);
        assert_eq!(e(CoreError::Unreachable), Outcome::Unsure);
        assert_eq!(e(CoreError::Server { status: 408, message: "Timed out".into() }), Outcome::Unsure);
        assert_eq!(e(CoreError::Server { status: 502, message: "x".into() }), Outcome::Unsure);
        assert_eq!(e(CoreError::Server { status: 409, message: "No.".into() }), Outcome::Refused("No.".into()));
    }

    #[test]
    fn a_question_that_cannot_be_shown_says_why_in_a_sentence() {
        let r: ApiRequests =
            serde_json::from_value(serde_json::json!({"why": "unshown", "says": "Its disk is full."})).unwrap();
        assert_eq!((r.why.as_deref(), r.says.as_deref()), (Some("unshown"), Some("Its disk is full.")));
    }

    #[test]
    fn only_what_can_work_is_offered() {
        let a = |v: serde_json::Value| serde_json::from_value::<ApiAcp>(v).unwrap();
        let out = a(serde_json::json!({"state": "signed_out"}));
        assert_eq!(out.fix(), Some((AgyRun::SignIn, "Sign in", None)));
        assert_eq!(a(serde_json::json!({"state": "signed_out", "can_sign_in": false})).fix(), None);
        let far = a(serde_json::json!({"state": "ok", "can_sign_in": false}));
        assert_eq!((far.state(), far.fix()), (AgyState::SignedOut, None));
        assert_eq!(
            far.why_not(Agent::Antigravity, "Tower").as_deref(),
            Some(
                "Switchboard couldn't verify that Antigravity can run on Tower. Check the agent in Settings > Computers."
            )
        );
        assert_eq!(
            a(serde_json::json!({"state": "ok", "can_sign_in": false, "signed_in": true})).state(),
            AgyState::Ready
        );
        let gone = a(serde_json::json!({"state": "missing", "can_sign_in": false, "install": {"command": "get it"}}));
        assert_eq!(gone.fix(), Some((AgyRun::Install, "Install", Some("get it"))));
        // without the command nobody could see what runs
        assert_eq!(a(serde_json::json!({"state": "old"})).fix(), None);
        assert_eq!(a(serde_json::json!({"state": "ok"})).fix(), None);
    }

    #[test]
    fn waiting_job_needs_a_definite_refusal_to_return_the_draft() {
        let mut page = Page::default();
        let send = page.wait_send("Later").unwrap();
        let mut job: crate::api::ApiJob =
            serde_json::from_value(serde_json::json!({"state":"error","error":"Timed out"})).unwrap();
        assert_eq!(waiting_job_outcome(&job), Some(Outcome::Unsure));
        job.maybe_sent = Some(false);
        let back = page.sent(&send.id, waiting_job_outcome(&job).unwrap());
        assert_eq!(back, Some(("Later".into(), "Timed out".into())));
    }

    #[test]
    fn a_failed_job_says_if_the_message_may_be_there() {
        let j = |v: serde_json::Value| job_outcome(&serde_json::from_value(v).unwrap());
        assert_eq!(j(serde_json::json!({"state": "running"})), None);
        assert_eq!(j(serde_json::json!({"state": "done"})), Some(Outcome::Done));
        let failed = |maybe: bool| j(serde_json::json!({"state": "error", "error": "Away.", "maybe_sent": maybe}));
        assert_eq!(failed(true), Some(Outcome::Unsure));
        assert_eq!(j(serde_json::json!({"state": "error"})), Some(Outcome::Unsure));
        assert_eq!(failed(false), Some(Outcome::Refused("Away.".into())));
    }

    #[test]
    fn a_computer_says_why_nothing_can_start_there() {
        let a =
            |v: serde_json::Value| serde_json::from_value::<ApiAcp>(v).unwrap().why_not(Agent::Antigravity, "Studio");
        assert_eq!(a(serde_json::json!({"state": "ok", "signed_in": null})), None);
        assert_eq!(a(serde_json::json!({"state": "signed_out"})).unwrap(), "Sign in to Antigravity on Studio.");
        assert_eq!(a(serde_json::json!({"state": "missing"})).unwrap(), "Install Antigravity on Studio.");
        assert_eq!(
            a(serde_json::json!({"state": "old", "version": "1.5.0", "need": "1.5.28"})).unwrap(),
            "Update Antigravity on Studio to 1.5.28 or newer. You have 1.5.0."
        );
        assert_eq!(a(serde_json::json!({"state": "unknown", "why": "Run agy once."})).unwrap(), "Run agy once.");
        assert!(a(serde_json::json!({"state": "later"})).is_some() && a(serde_json::json!({})).is_some());
    }

    #[test]
    fn model_change_stays_between_replies_after_paging() {
        let mut p = Page::default();
        p.take(
            None,
            slice(serde_json::json!({"start":20,"end":40,"more":true,"items":[
                {"k":"note","what":"model","text":"Changed model and effort","o":20},
                {"k":"text","text":"Second","o":30}
            ]})),
        );
        p.take_older(
            20,
            slice(serde_json::json!({"start":0,"end":20,"items":[
                {"k":"text","text":"First","o":10}
            ]})),
        );
        assert_eq!(p.row_count(), 3);
        assert!(matches!(p.row(1), Some(Row::Note { model_change: true, .. })));
    }

    #[test]
    fn codex_tools_and_code_changes_surface_diff_counts_and_compacted_note() {
        let mut p = Page::default();
        p.take(
            None,
            slice(serde_json::json!({
                "items": [
                    {"k": "tool", "id": "p1", "o": 10, "verb": "Edited", "path": "src/app.py"},
                    {"k": "result", "id": "p1", "o": 20, "add": 3, "cut": 1, "patch": [["d", 5, 0, "old()"], ["a", 0, 5, "new()"]]},
                    {"k": "note", "id": "30.0", "o": 30, "what": "compacted"}
                ],
                "start": 0,
                "end": 100
            })),
        );
        let rows = p.rows();
        assert_eq!(rows.len(), 2);
        assert!(matches!(
            rows[0],
            Row::Tool {
                verb: "Edited",
                what: "src/app.py",
                add: Some(3),
                cut: Some(1),
                has_diff: true,
                state: ToolState::Done,
                ..
            }
        ));
        assert!(matches!(rows[1], Row::Note { text: "Conversation compacted.", model_change: false, .. }));
    }

    #[test]
    fn model_change_note_is_marked_for_chat_page_divider() {
        let mut p = page();
        let update = serde_json::json!({"start":40, "end":80, "items":[
            {"k":"note","id":"41.0","o":41,"what":"model","text":"Model changed to Gemini 4 Neon (high)."},
            {"k":"text","id":"60.0","o":60,"text":"Here it is"}
        ]});
        p.take(Some(40), slice(update.clone()));
        p.take(Some(40), slice(update));
        let rows = p.rows();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0], Row::You("hello"));
        assert!(matches!(
            rows[1],
            Row::Note { text: "Model changed to Gemini 4 Neon (high).", model_change: true, .. }
        ));
        assert_eq!(rows[2], Row::Said("Here it is"));
    }
}
