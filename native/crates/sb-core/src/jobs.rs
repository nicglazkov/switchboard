//! Jobs: Start fresh, New session, Resume, Continue and Handoff are taken by the server at once and finished there.
//! The app follows them with GET /api/job/server/<id> while they run. Same words and steps as the web app.

use serde::{Deserialize, Serialize};

use crate::api::ApiJob;
use crate::names;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobKind {
    Fresh,
    Start,
    Resume,
    Continue,
    Handoff,
    /// v2: a New session sent to "auto": Claude picks the machine when the job runs.
    Auto,
    /// v2: the same chat restarted with new launch flags (POST /api/relaunch); it carries on with its history.
    Relaunch,
    /// A History thread of several chats compacted into one fresh chat (POST /api/compact with confirm).
    Compact,
    /// A stop queued until the chat's own work ends (Stop on a working chat, or a closed tab).
    Stop,
    /// A copy of a chat with the same history (POST /api/action resume with fork); the chat itself stays as it is.
    Fork,
    /// The chat goes on with another provider's model in a new chat (POST /api/handover).
    Switch,
}

impl JobKind {
    pub fn label(self) -> &'static str {
        match self {
            JobKind::Fresh => "Start fresh",
            JobKind::Start => "New chat",
            JobKind::Resume => "Resume",
            JobKind::Continue => "Continue elsewhere",
            JobKind::Handoff => "Write a handoff",
            JobKind::Auto => "New chat",
            JobKind::Relaunch => "Relaunch",
            JobKind::Compact => "Compact the thread",
            JobKind::Stop => "Stop",
            JobKind::Fork => "Fork",
            JobKind::Switch => "Switch model",
        }
    }
    /// The headline while it waits for the chat's own work to end.
    pub fn queued(self) -> &'static str {
        match self {
            JobKind::Stop => "Stops when its work is done",
            JobKind::Fresh => "Starts fresh when its work is done",
            JobKind::Handoff => "Hands off when its work is done",
            JobKind::Continue => "Moves when its work is done",
            JobKind::Relaunch => "Relaunches when its work is done",
            JobKind::Switch => "Switches when its work is done",
            _ => "Waiting for its work to finish",
        }
    }
    /// The card's state word while it waits.
    pub fn queued_short(self) -> &'static str {
        match self {
            JobKind::Stop => "Stops after this work",
            JobKind::Fresh => "Fresh start queued",
            JobKind::Handoff => "Handoff queued",
            JobKind::Continue => "Move queued",
            JobKind::Relaunch => "Relaunch queued",
            JobKind::Switch => "Switch queued",
            _ => "Queued",
        }
    }
    pub fn doing(self) -> &'static str {
        match self {
            JobKind::Fresh => "Starting fresh",
            JobKind::Start => "Starting",
            JobKind::Resume => "Resuming",
            JobKind::Continue => "Moving",
            JobKind::Handoff => "Handing off",
            JobKind::Auto => "Starting",
            JobKind::Relaunch => "Relaunching",
            JobKind::Compact => "Compacting the thread",
            JobKind::Stop => "Stopping",
            JobKind::Fork => "Forking",
            JobKind::Switch => "Switching",
        }
    }
    pub fn ready(self) -> &'static str {
        match self {
            JobKind::Fresh => "The new chat is ready.",
            JobKind::Start => "The chat is ready.",
            JobKind::Resume => "Chat resumed.",
            JobKind::Continue => "The chat is running on that computer.",
            JobKind::Handoff => "The handoff is saved.",
            JobKind::Auto => "The chat is ready.",
            JobKind::Relaunch => "The chat restarted with the new options and resumed where it left off.",
            JobKind::Compact => "The new chat is ready.",
            JobKind::Stop => "Stopped.",
            JobKind::Fork => "The copy is ready. The original chat hasn't changed.",
            JobKind::Switch => "The new chat is ready. It has your note and can look up earlier messages.",
        }
    }
    /// The steps shown while it runs. `label` is the machine doing the work.
    pub fn steps(self, label: &str) -> Vec<String> {
        match self {
            JobKind::Fresh => vec![
                format!("Sent to {label}"),
                "Writing the handoff (about a minute)".into(),
                "Starting the new chat".into(),
                "Ready".into(),
            ],
            JobKind::Start => vec![format!("Sent to {label}"), "Naming and starting it".into(), "Ready".into()],
            JobKind::Resume => vec![format!("Sent to {label}"), "Opening the chat".into(), "Ready".into()],
            JobKind::Fork => vec![format!("Sent to {label}"), "Opening a copy of the chat".into(), "Ready".into()],
            JobKind::Switch => vec![
                format!("Sent to {label}"),
                "Writing out the transcript".into(),
                "Opening the chat with the new model".into(),
                "Ready".into(),
            ],
            JobKind::Continue => {
                vec!["Writing the handoff (about a minute)".into(), format!("Starting on {label}"), "Ready".into()]
            }
            JobKind::Handoff => {
                vec![format!("Sent to {label}"), "Writing the handoff (about a minute)".into(), "Saved".into()]
            }
            JobKind::Auto if label == AUTO => {
                vec![
                    "Auto is choosing a computer.".into(),
                    "Sent to that computer".into(),
                    "Naming and starting it".into(),
                    "Ready".into(),
                ]
            }
            JobKind::Auto => vec![
                format!("Auto chose {label}."),
                format!("Sent to {label}"),
                "Naming and starting it".into(),
                "Ready".into(),
            ],
            JobKind::Relaunch => vec![
                format!("Sent to {label}"),
                "Restarting Claude Code with the new flags".into(),
                "Chat continued".into(),
            ],
            JobKind::Compact => vec![
                "Gathering the thread's chats".into(),
                "Writing one summary of the whole thread (a minute or two)".into(),
                format!("Starting the new chat on {label}"),
                "Ready".into(),
            ],
            JobKind::Stop => vec![format!("Sent to {label}"), "Stopping it".into(), "Stopped".into()],
        }
    }
}

/// The label an Auto job has until the server says which machine it picked.
pub const AUTO: &str = "Auto";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobState {
    Queued,
    Running,
    Done,
    Error,
}

impl JobState {
    pub fn parse(s: &str) -> JobState {
        match s {
            "running" => JobState::Running,
            "done" => JobState::Done,
            "error" => JobState::Error,
            _ => JobState::Queued,
        }
    }
    pub fn finished(self) -> bool {
        matches!(self, JobState::Done | JobState::Error)
    }
}

/// One job this app started, as it is followed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    #[serde(default)]
    pub unchecked: bool,
    pub id: String,
    pub kind: JobKind,
    /// The chat it came from, if any ("<machine>:<sid>").
    pub key: Option<String>,
    /// The machine doing the work.
    pub label: String,
    /// The source machine (continue).
    pub src: String,
    /// The title of the chat it came from.
    pub from: Option<String>,
    /// The name the new chat will have, best guess until the server says.
    pub name: Option<String>,
    pub started: f64,
    pub state: JobState,
    pub step: Option<String>,
    pub error: Option<String>,
    #[serde(default)]
    pub need: Option<String>,
    pub url: Option<String>,
    /// The new chat, when the server reports it.
    pub new_sid: Option<String>,
    pub new_machine: Option<String>,
    /// The background id of the chat it started, when the server reports one (opens its terminal).
    #[serde(default)]
    pub new_bg: Option<String>,
    pub ended: Option<f64>,
    /// v2, Auto: why that machine ("Has Xcode 26 and your iPhone connected."), and who picked it ("claude" | "rules").
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub by: Option<String>,
    /// Queued until the chat's own work ends (a fresh start or a move of a busy chat): the server's words for
    /// what it waits on. None once it runs.
    #[serde(default)]
    pub waiting: Option<String>,
    /// Called off while it waited (Cancel, Keep running): nothing was changed, so the card is not an error.
    #[serde(default)]
    pub cancelled: bool,
    /// A switch that is done, but where something is left to know ("The old chat is still open in a terminal.").
    #[serde(default)]
    pub note: Option<String>,
    /// A failed switch that stopped the old chat's reply: that chat, to carry on there.
    #[serde(default)]
    pub stopped: Option<String>,
    /// True once a cross-computer Continue job runs whole-chat steps (`reading` / `transfer`).
    #[serde(default)]
    pub whole: bool,
    /// What came along when a move finished (`server/server.py` `_move_done_summary`).
    #[serde(default)]
    pub carried: Vec<String>,
    /// What stayed behind when a move finished (e.g. uncommitted files).
    #[serde(default)]
    pub not_carried: Vec<String>,
}

impl Job {
    #[allow(clippy::too_many_arguments)] // One argument per field a new job starts with; a struct would only repeat them.
    pub fn new(
        id: &str,
        kind: JobKind,
        key: Option<String>,
        label: &str,
        src: &str,
        from: Option<String>,
        name: Option<String>,
        now: f64,
    ) -> Job {
        Job {
            unchecked: false,
            id: id.into(),
            kind,
            key,
            label: label.into(),
            src: src.into(),
            from,
            name,
            started: now,
            state: JobState::Queued,
            step: Some("sent".into()),
            error: None,
            need: None,
            url: None,
            new_sid: None,
            new_machine: None,
            new_bg: None,
            ended: None,
            why: None,
            by: None,
            waiting: None,
            cancelled: false,
            note: None,
            stopped: None,
            whole: false,
            carried: Vec::new(),
            not_carried: Vec::new(),
        }
    }

    /// Takes one poll reply.
    pub fn update(&mut self, j: &ApiJob, now: f64) {
        if let Some(s) = &j.state {
            self.state = JobState::parse(s);
        }
        if j.step.is_some() {
            self.step = j.step.clone();
        }
        let waited = self.waiting.is_some();
        self.waiting = (self.state == JobState::Queued && self.step.as_deref() == Some("waiting")).then(|| {
            j.note.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "Waiting for its work to finish".into())
        });
        if waited && self.waiting.is_none() {
            self.started = now; // its own steps start now: the wait does not count toward them
        }
        if let Some(n) = &j.name {
            self.name = Some(n.clone());
        }
        if j.url.is_some() {
            self.url = j.url.clone();
        }
        if j.sid.is_some() {
            self.new_sid = j.sid.clone();
        }
        if j.machine.is_some() {
            self.new_machine = j.machine.clone();
        }
        if j.bg_id.is_some() {
            self.new_bg = j.bg_id.clone();
        }
        // Auto: once the server has picked, the job is that machine's ("Auto picked Laptop. Has Xcode 26.").
        if self.kind == JobKind::Auto {
            if let (Some(m), Some(l)) = (&j.machine, &j.label)
                && m != "auto"
                && !l.is_empty()
            {
                self.label = l.clone();
                self.src = l.clone();
            }
            if let Some(p) = &j.picked {
                let why = match p.strip_prefix("Auto picked ") {
                    Some(rest) => rest.split_once(". ").map(|(_, w)| w.to_string()).unwrap_or_default(),
                    None => p.clone(),
                };
                self.why = Some(why).filter(|w| !w.is_empty());
            }
            if j.by.is_some() {
                self.by = j.by.clone();
            }
        }
        if self.state == JobState::Error {
            self.need = j.need.clone();
            self.error = Some(j.error.clone().unwrap_or_else(|| {
                "The task didn't finish. Check its computer and open the task details before trying again.".into()
            }));
            if self.error.as_deref().is_some_and(|e| e.starts_with("Cancelled")) {
                self.cancelled = true;
            }
        }
        if matches!(self.kind, JobKind::Switch | JobKind::Continue) {
            if self.kind == JobKind::Continue && matches!(j.step.as_deref(), Some("reading" | "transfer")) {
                self.whole = true;
            }
            let said = j.note.clone().filter(|n| !n.trim().is_empty());
            self.note = said.filter(|_| self.state == JobState::Done);
            if self.kind == JobKind::Continue && self.state == JobState::Done {
                if !j.carried.is_empty() {
                    self.carried = j.carried.clone();
                }
                if !j.not_carried.is_empty() {
                    self.not_carried = j.not_carried.clone();
                }
            }
            if self.kind == JobKind::Switch {
                self.stopped = j.stopped.as_ref().and_then(|c| c.key()).filter(|_| self.state == JobState::Error);
            }
        }
        self.unchecked = self.state == JobState::Done && j.unchecked == Some(true);
        if self.unchecked {
            self.note = j.note.clone().or_else(|| Some("Check Chats before starting another chat.".into()));
        }
        if self.state.finished() && self.ended.is_none() {
            self.ended = Some(now);
        }
    }

    /// Called off by the user while it waited: nothing was changed.
    pub fn call_off(&mut self, now: f64) {
        self.fail("Cancelled. Nothing was changed.", now);
        self.cancelled = true;
        self.waiting = None;
    }

    /// A stop of chat `key` that has not started yet (it waits for the chat's reply to end): opening the chat again
    /// calls it off.
    pub fn stop_waits_for(&self, key: &str) -> bool {
        self.kind == JobKind::Stop
            && self.key.as_deref() == Some(key)
            && self.state == JobState::Queued
            && !self.cancelled
    }

    /// The topic of the chat it came from.
    fn source_topic(&self) -> Option<String> {
        self.from.as_deref().map(|f| names::split(f).0.to_string()).filter(|t| !t.is_empty())
    }

    /// The word on the chat's own card while it runs.
    pub fn state_word(&self) -> &'static str {
        if self.waiting.is_some() { self.kind.queued_short() } else { self.kind.doing() }
    }

    pub fn fail(&mut self, msg: &str, now: f64) {
        self.state = JobState::Error;
        self.error = Some(msg.into());
        self.ended = Some(now);
    }

    /// The steps shown while this job runs (4 steps when moving a whole chat, otherwise `kind.steps`).
    pub fn steps(&self) -> Vec<String> {
        if self.kind == JobKind::Continue && self.whole {
            return vec![
                "Reading the chat".into(),
                format!("Copying to {}", self.label),
                format!("Starting on {}", self.label),
                (if self.unchecked { "Started" } else { "Ready" }).into(),
            ];
        }
        let mut steps = self.kind.steps(&self.label);
        if let Some(last) = steps.last_mut().filter(|_| self.unchecked) {
            *last = "Started".into();
        }
        steps
    }

    /// Index of the current step.
    pub fn at(&self, now: f64) -> usize {
        let steps = self.steps();
        let last = steps.len() - 1;
        if self.state == JobState::Done {
            return last;
        }
        let el = now - self.started;
        let mut at = if self.waiting.is_some() {
            0
        } else if self.kind == JobKind::Auto {
            let picked = self.label != AUTO && self.step.as_deref() != Some("choosing");
            if !picked {
                0
            } else if self.state == JobState::Running {
                2
            } else {
                1
            }
        } else if self.kind == JobKind::Compact {
            match self.step.as_deref() {
                None | Some("sent") | Some("gather") | Some("retrying") => 0,
                Some("summary") => 1,
                _ => 2,
            }
        } else if self.kind == JobKind::Continue && self.whole {
            match self.step.as_deref() {
                None | Some("reading") | Some("copying_files") | Some("sent") => 0,
                Some("transfer") => 1,
                _ => 2,
            }
        } else if self.kind == JobKind::Continue {
            match self.step.as_deref() {
                None | Some("handoff") | Some("copying_files") | Some("sent") => 0,
                _ => 1,
            }
        } else if self.kind == JobKind::Switch {
            match self.step.as_deref() {
                None | Some("sent") => 0,
                Some("reading") => 1,
                _ => 2,
            }
        } else if self.kind == JobKind::Fresh && self.state == JobState::Running && el > 50.0 {
            2
        } else {
            1
        };
        if self.state == JobState::Error {
            at = at.min(last.saturating_sub(1));
        }
        at
    }

    /// v2, Auto: the pick for the job card, as (who, what): ("Claude picked", "Laptop. Has Xcode 26.").
    pub fn pick(&self) -> Option<(String, String)> {
        if self.kind != JobKind::Auto {
            return None;
        }
        if self.label == AUTO {
            return (!self.state.finished())
                .then(|| ("Auto".to_string(), "Checking which computer can run this task.".to_string()));
        }
        let who = if self.by.as_deref() == Some("rules") { "Chosen by rules" } else { "Chosen by Claude" };
        let what = match &self.why {
            Some(w) => format!("{}. {w}", self.label),
            None => self.label.clone(),
        };
        Some((who.to_string(), what))
    }

    /// Bold headline for the progress strip.
    pub fn headline(&self) -> String {
        match self.state {
            JobState::Error if self.cancelled && self.kind == JobKind::Stop => "Kept running".into(),
            JobState::Error if self.cancelled => format!("{} cancelled", self.kind.label()),
            JobState::Done if self.unchecked => "Started".into(),
            JobState::Done if self.kind == JobKind::Continue => format!("The chat is running on {}", self.label),
            JobState::Done => self.kind.ready().trim_end_matches('.').to_string(),
            JobState::Error => format!("{} didn't finish", self.kind.label()),
            _ if self.waiting.is_some() => self.kind.queued().to_string(),
            _ => self.kind.doing().to_string(),
        }
    }

    /// The line under it.
    pub fn detail(&self, now: f64) -> String {
        match self.state {
            JobState::Error if self.cancelled => match self.source_topic() {
                Some(t) => format!("{t}. Nothing was changed."),
                None => "Nothing was changed.".into(),
            },
            JobState::Error => self.error.clone().unwrap_or_else(|| {
                "The task didn't finish. Check its computer and open the task details before trying again.".into()
            }),
            JobState::Done if self.kind == JobKind::Stop => match self.source_topic() {
                Some(t) => format!("{t}, on {}. Open the chat to read it or resume it.", self.label),
                None => format!("On {}. Open the chat to read it or resume it.", self.label),
            },
            JobState::Done if self.note.is_some() => self.note.clone().unwrap_or_default(),
            JobState::Done if !self.carried.is_empty() || !self.not_carried.is_empty() => {
                self.carried.iter().chain(&self.not_carried).cloned().collect::<Vec<_>>().join(" ")
            }
            JobState::Done => {
                let topic = self.name.as_deref().map(|n| names::split(n).0);
                match topic {
                    Some(t) => format!("{t}, on {}", self.label),
                    None => format!("on {}", self.label),
                }
            }
            _ => {
                if let Some(w) = &self.waiting {
                    let w = w.trim_end_matches('.');
                    return match self.source_topic() {
                        Some(t) => format!("{t}. {w}."),
                        None => format!("{w}."),
                    };
                }
                if self.step.as_deref() == Some("retrying") {
                    let who = if self.kind == JobKind::Continue { &self.src } else { &self.label };
                    return format!("Waiting for {who} to respond. Switchboard is still trying.");
                }
                if self.kind == JobKind::Continue {
                    match self.step.as_deref() {
                        Some("reading") => return format!("Reading the chat on {}", self.src),
                        Some("copying_files") => return format!("Copying uncommitted files to {}", self.label),
                        Some("transfer") => return format!("Sending the chat to {}", self.label),
                        Some("starting") => return format!("Starting on {}", self.label),
                        _ => {}
                    }
                }
                let steps = self.steps();
                steps[self.at(now).min(steps.len() - 1)].clone()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_waiting_stop_of_that_chat_is_called_off_on_reopen() {
        let stop = |key: &str| Job::new("s-1", JobKind::Stop, Some(key.into()), "Studio", "Studio", None, None, 1000.0);
        assert!(stop("studio:a").stop_waits_for("studio:a"));
        assert!(!stop("studio:a").stop_waits_for("studio:b"), "another chat's stop stays");
        let mut running = stop("studio:a");
        running.update(&ApiJob { state: Some("running".into()), ..Default::default() }, 1001.0);
        assert!(!running.stop_waits_for("studio:a"), "a stop under way cannot be called off");
        let mut off = stop("studio:a");
        off.call_off(1001.0);
        assert!(!off.stop_waits_for("studio:a"));
        let fresh = Job::new("s-2", JobKind::Fresh, Some("studio:a".into()), "Studio", "Studio", None, None, 1000.0);
        assert!(!fresh.stop_waits_for("studio:a"), "only stops");
    }

    #[test]
    fn a_switch_says_what_is_left_to_know_and_which_chat_it_stopped() {
        let job = || Job::new("j1", JobKind::Switch, None, "Studio", "Studio", None, None, 1000.0);
        let mut j = job();
        let done =
            ApiJob { state: Some("done".into()), note: Some("Still open in a terminal.".into()), ..Default::default() };
        j.update(&done, 1001.0);
        assert_eq!(j.detail(1001.0), "Still open in a terminal.");
        let mut j = job();
        let v = serde_json::json!({"state": "error", "error": "It broke.", "need": "trust", "stopped": {"machine": "studio", "sid": "a1"}});
        j.update(&serde_json::from_value(v).unwrap(), 1001.0);
        assert_eq!(j.need.as_deref(), Some("trust"));
        assert_eq!((j.detail(1001.0).as_str(), j.stopped.as_deref()), ("It broke.", Some("studio:a1")));
    }

    #[test]
    fn an_unverified_start_is_finished_but_not_ready() {
        let mut j = Job::new("j", JobKind::Start, None, "Work", "Work", None, None, 0.);
        let reply = serde_json::json!({"state":"done","unchecked":true,"note":"Check Chats."});
        j.update(&serde_json::from_value(reply).unwrap(), 1.);
        assert!(j.state.finished());
        assert_eq!(j.headline(), "Started");
        assert_eq!(j.detail(1.), "Check Chats.");
        assert_eq!(j.steps().last().unwrap(), "Started");
    }

    #[test]
    fn a_failed_job_keeps_its_reason() {
        let why = "Claude is signed out on Studio.";
        for kind in [JobKind::Start, JobKind::Stop, JobKind::Fresh] {
            let mut j = Job::new("s-1", kind, None, "Studio", "Studio", None, None, 1000.0);
            let got = serde_json::json!({"state": "error", "error": why, "maybe_sent": true});
            j.update(&serde_json::from_value(got).unwrap(), 1001.0);
            assert_eq!(j.error.as_deref(), Some(why));
        }
        // only the start of an Antigravity chat adds what to do
        assert_eq!(crate::talk::start_failed(why, true), format!("{why} {}", crate::talk::MAYBE_STARTED));
        assert_eq!(crate::talk::start_failed(why, false), why);
    }

    #[test]
    fn compact_job_follows_the_servers_steps() {
        let mut j = Job::new(
            "s-0123456789ab",
            JobKind::Compact,
            Some("studio:x".into()),
            "Studio",
            "Studio",
            Some("Topic".into()),
            None,
            1000.0,
        );
        assert_eq!(j.detail(1001.0), "Gathering the thread's chats");
        j.update(&ApiJob { state: Some("running".into()), step: Some("summary".into()), ..Default::default() }, 1010.0);
        assert_eq!(j.detail(1010.0), "Writing one summary of the whole thread (a minute or two)");
        j.update(&ApiJob { state: Some("running".into()), step: Some("running".into()), ..Default::default() }, 1080.0);
        assert_eq!(j.detail(1080.0), "Starting the new chat on Studio");
        j.update(
            &ApiJob { state: Some("done".into()), name: Some("Topic (compacted)".into()), ..Default::default() },
            1090.0,
        );
        assert_eq!(j.headline(), "The new chat is ready");
    }

    #[test]
    fn fresh_job_on_a_busy_chat_says_it_is_waiting() {
        let mut j = Job::new(
            "s-0123456789ab",
            JobKind::Fresh,
            Some("studio:x".into()),
            "Studio",
            "Studio",
            Some("Topic".into()),
            None,
            1000.0,
        );
        let wait = |note: Option<&str>| ApiJob {
            state: Some("queued".into()),
            step: Some("waiting".into()),
            note: note.map(Into::into),
            ..Default::default()
        };
        j.update(&wait(Some("Claude is replying")), 1100.0);
        assert_eq!(j.detail(1300.0), "Topic. Claude is replying.");
        assert_eq!(j.headline(), "Starts fresh when its work is done");
        assert_eq!(j.at(1300.0), 0);
        j.update(&wait(None), 1310.0);
        assert_eq!(j.detail(1310.0), "Topic. Waiting for its work to finish.");
        j.update(&ApiJob { state: Some("running".into()), step: Some("summary".into()), ..Default::default() }, 1320.0);
        assert_eq!(j.waiting, None);
        assert_eq!(j.detail(1320.0), "Writing the handoff (about a minute)");
        j.update(
            &ApiJob {
                state: Some("error".into()),
                error: Some("Cancelled. Nothing was changed.".into()),
                ..Default::default()
            },
            1330.0,
        );
        assert_eq!(j.waiting, None);
        assert_eq!(j.detail(1330.0), "Topic. Nothing was changed.");
        assert_eq!(j.headline(), "Start fresh cancelled");
    }

    #[test]
    fn queued_stop_waits_then_stops_or_keeps_running() {
        let mut j = Job::new(
            "s-0123456789ab",
            JobKind::Stop,
            Some("studio:x".into()),
            "Studio",
            "Studio",
            Some("Soap (2)".into()),
            None,
            1000.0,
        );
        j.update(
            &ApiJob {
                state: Some("queued".into()),
                step: Some("waiting".into()),
                note: Some("Claude is replying".into()),
                ..Default::default()
            },
            1001.0,
        );
        assert_eq!(j.headline(), "Stops when its work is done");
        assert_eq!(j.state_word(), "Stops after this work");
        let mut kept = j.clone();
        j.update(&ApiJob { state: Some("done".into()), ..Default::default() }, 1050.0);
        assert_eq!(j.headline(), "Stopped");
        assert_eq!(j.detail(1050.0), "Soap, on Studio. Open the chat to read it or resume it.");
        kept.call_off(1010.0);
        assert!(kept.cancelled);
        assert_eq!(kept.headline(), "Kept running");
    }

    #[test]
    fn fresh_job_walks_its_steps() {
        let mut j = Job::new(
            "s-0123456789ab",
            JobKind::Fresh,
            Some("studio:x".into()),
            "Studio",
            "Studio",
            Some("Topic".into()),
            Some("Topic (fresh)".into()),
            1000.0,
        );
        assert_eq!(j.detail(1001.0), "Writing the handoff (about a minute)");
        j.update(&ApiJob { state: Some("running".into()), ..Default::default() }, 1060.0);
        assert_eq!(j.detail(1060.0), "Starting the new chat");
        j.update(
            &ApiJob {
                state: Some("done".into()),
                name: Some("Oct 11 3:40p Topic (fresh)".into()),
                sid: Some("y".into()),
                machine: Some("studio".into()),
                ..Default::default()
            },
            1090.0,
        );
        assert_eq!(j.headline(), "The new chat is ready");
        assert_eq!(j.detail(1090.0), "Topic, on Studio");
        assert_eq!(j.ended, Some(1090.0));
    }

    #[test]
    fn continue_and_errors() {
        let mut j = Job::new("s-1", JobKind::Continue, None, "Laptop", "Studio", None, None, 0.0);
        assert_eq!(j.detail(1.0), "Writing the handoff (about a minute)");
        j.update(&ApiJob { state: Some("running".into()), step: Some("start".into()), ..Default::default() }, 2.0);
        assert_eq!(j.detail(2.0), "Starting on Laptop");
        j.update(&ApiJob { state: Some("running".into()), step: Some("retrying".into()), ..Default::default() }, 3.0);
        assert_eq!(j.detail(3.0), "Waiting for Studio to respond. Switchboard is still trying.");
        j.update(
            &ApiJob { state: Some("error".into()), error: Some("Laptop is offline".into()), ..Default::default() },
            4.0,
        );
        assert_eq!(j.headline(), "Continue elsewhere didn't finish");
        assert_eq!(j.detail(4.0), "Laptop is offline");
    }

    #[test]
    fn whole_chat_continue_advances_steps_and_reports_carried_summary() {
        let mut j = Job::new("s-9", JobKind::Continue, None, "Tower", "Studio", None, None, 0.0);
        j.update(&ApiJob { state: Some("running".into()), step: Some("reading".into()), ..Default::default() }, 1.0);
        assert_eq!(j.steps().len(), 4);
        assert_eq!(j.at(1.0), 0);
        assert_eq!(j.detail(1.0), "Reading the chat on Studio");
        j.update(
            &ApiJob { state: Some("running".into()), step: Some("copying_files".into()), ..Default::default() },
            2.0,
        );
        assert_eq!(j.detail(2.0), "Copying uncommitted files to Tower");
        j.update(&ApiJob { state: Some("running".into()), step: Some("transfer".into()), ..Default::default() }, 3.0);
        assert_eq!(j.at(3.0), 1);
        assert_eq!(j.detail(3.0), "Sending the chat to Tower");
        j.update(&ApiJob { state: Some("running".into()), step: Some("starting".into()), ..Default::default() }, 4.0);
        assert_eq!(j.at(4.0), 2);
        j.update(
            &ApiJob {
                state: Some("done".into()),
                carried: vec!["The chat's own file moved to Tower.".into()],
                not_carried: vec!["2 uncommitted files stayed on Studio.".into()],
                ..Default::default()
            },
            5.0,
        );
        assert_eq!(j.at(5.0), 3);
        assert_eq!(j.carried, ["The chat's own file moved to Tower."]);
        assert_eq!(j.not_carried, ["2 uncommitted files stayed on Studio."]);
        assert_eq!(j.detail(5.0), "The chat's own file moved to Tower. 2 uncommitted files stayed on Studio.");
    }

    #[test]
    fn auto_job_follows_the_pick() {
        let mut j = Job::new("s-2", JobKind::Auto, None, AUTO, AUTO, None, Some("Topic".into()), 0.0);
        assert_eq!(j.detail(1.0), "Auto is choosing a computer.");
        assert_eq!(j.pick(), Some(("Auto".into(), "Checking which computer can run this task.".into())));
        j.update(
            &ApiJob {
                state: Some("queued".into()),
                step: Some("choosing".into()),
                machine: Some("auto".into()),
                label: Some("auto".into()),
                ..Default::default()
            },
            2.0,
        );
        assert_eq!(j.label, AUTO);
        j.update(
            &ApiJob {
                state: Some("queued".into()),
                step: Some("sent".into()),
                machine: Some("laptop".into()),
                label: Some("Laptop".into()),
                picked: Some("Auto picked Laptop. Has Xcode 26 and your iPhone connected.".into()),
                by: Some("claude".into()),
                ..Default::default()
            },
            3.0,
        );
        assert_eq!(j.detail(3.0), "Sent to Laptop");
        assert_eq!(
            j.pick(),
            Some(("Chosen by Claude".into(), "Laptop. Has Xcode 26 and your iPhone connected.".into()))
        );
        j.update(&ApiJob { state: Some("running".into()), by: Some("rules".into()), ..Default::default() }, 4.0);
        assert_eq!(j.detail(4.0), "Naming and starting it");
        assert_eq!(j.pick().unwrap().0, "Chosen by rules");
        j.update(
            &ApiJob {
                state: Some("done".into()),
                name: Some("Topic".into()),
                sid: Some("y".into()),
                machine: Some("laptop".into()),
                label: Some("Laptop".into()),
                ..Default::default()
            },
            5.0,
        );
        assert_eq!(j.detail(5.0), "Topic, on Laptop");
    }
}
