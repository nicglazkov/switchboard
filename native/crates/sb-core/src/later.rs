//! What waits to start (server/later.py): chats for a computer that is off, chats that carry on once a plan limit has
//! reset, and what became of them. The server says what each waits for and what can be done with it; the apps show
//! that as it is.

use serde::{Deserialize, Serialize};

use crate::api::{lenient_opt, lenient_strings, lenient_vec};

/// One item of GET /api/sessions `later`, in the order they start, then the ones that are over.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Item {
    #[serde(default)]
    pub dispatch: Option<String>,
    #[serde(default)]
    pub id: String,
    /// waiting | starting | started | failed | unclear | cancelled
    #[serde(default)]
    pub state: String,
    /// Distinguishes consecutive failures of the same task.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub over: Option<f64>,
    #[serde(default)]
    pub machine: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub label: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub prompt: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub folder: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub agent: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub account: Option<String>,
    /// What it waits for, in the server's words.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub waiting: Option<String>,
    /// Why it failed, or why nobody can tell.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub error: Option<String>,
    /// "trust": its folder needs the person's yes.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub need: Option<String>,
    /// "you", "claude", or "auto" (the setting for chats at a limit put it here).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub by: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub sender: Option<String>,
    /// The chat it goes on with. None: it starts a new one.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub chat: Option<String>,
    /// The chat it became.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub sid: Option<String>,
    #[serde(default, deserialize_with = "lenient_strings")]
    pub can: Vec<String>,
    /// What can't be changed about it, because another chat wrote it: "prompt", "name".
    #[serde(default, deserialize_with = "lenient_strings")]
    pub fixed: Vec<String>,
    /// `prompt` is only the start of it.
    #[serde(default)]
    pub prompt_cut: bool,
    /// Current start rule (`{kind: "on" | "at" | "reset", ...}`), when sent by the server.
    #[serde(default)]
    pub when: Option<serde_json::Value>,
}

impl Item {
    pub fn cancel_label(&self) -> &'static str {
        if self.sender.is_some() || self.by.as_deref() == Some("claude") { "Stop" } else { "Cancel" }
    }

    pub fn says_line(&self) -> String {
        match &self.sender {
            Some(who) => format!("{} From {who}.", self.says()),
            None if self.by.as_deref() == Some("claude") => format!("{} A chat sent this.", self.says()),
            None => self.says(),
        }
    }

    /// Not over yet.
    pub fn live(&self) -> bool {
        matches!(self.state.as_str(), "waiting" | "starting")
    }

    /// Nobody can tell whether it started.
    pub fn unsure(&self) -> bool {
        self.state == "unclear"
    }

    /// The person has to look at it.
    pub fn wants_look(&self) -> bool {
        self.unsure() || self.state == "failed"
    }

    pub fn can(&self, op: &str) -> bool {
        self.can.iter().any(|c| c == op)
    }

    pub fn can_reschedule(&self) -> bool {
        self.can("change") && self.chat.is_none() && !self.fixed.iter().any(|f| f == "when")
    }

    /// Initial timing kind for the "Change start" editor from the item's current `when` rule.
    pub fn when_kind(&self) -> &'static str {
        let Some(w) = self.when.as_ref() else { return "at" };
        match w.get("kind").and_then(|v| v.as_str()) {
            Some("on") => "on",
            Some("reset") => match w.get("window").and_then(|v| v.as_str()) {
                Some("week") => "week",
                _ => "five",
            },
            Some("now") => "now",
            _ => "at",
        }
    }

    /// Scheduled unix timestamp when `when` is `{"kind": "at", "at": ...}`.
    pub fn when_at(&self) -> Option<f64> {
        let w = self.when.as_ref()?;
        (w.get("kind").and_then(|v| v.as_str()) == Some("at"))
            .then(|| w.get("at").and_then(|v| v.as_f64()).filter(|t| t.is_finite()))
            .flatten()
    }

    /// Its text can be written anew.
    pub fn can_edit(&self) -> bool {
        self.can("change") && self.chat.is_none() && self.prompt.is_some() && !self.fixed.iter().any(|f| f == "prompt")
    }

    /// Its folder needs a yes before it can start.
    pub fn wants_trust(&self) -> bool {
        self.need.as_deref() == Some("trust") && self.can("retry")
    }

    /// Its name, else the start of what it is to do.
    pub fn title(&self) -> String {
        let one = |s: &Option<String>| {
            s.as_deref().and_then(|s| s.lines().map(str::trim).find(|l| !l.is_empty()).map(str::to_string))
        };
        one(&self.name).or_else(|| one(&self.prompt)).unwrap_or_else(|| "New chat".into())
    }

    pub fn on(&self) -> &str {
        self.label.as_deref().filter(|l| !l.trim().is_empty()).unwrap_or(&self.machine)
    }

    /// The chat to open: the one it goes on with, or the one it became.
    pub fn key(&self) -> Option<String> {
        let sid = self.sid.as_deref().or(self.chat.as_deref()).filter(|s| !s.is_empty())?;
        Some(format!("{}:{sid}", self.machine))
    }

    /// Where it stands, in one sentence: the server's own where it has one.
    pub fn says(&self) -> String {
        let of = |s: &Option<String>, or: &str| {
            s.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(or).to_string()
        };
        match self.state.as_str() {
            "waiting" => of(&self.waiting, "Waiting to start."),
            "starting" => of(&self.waiting, "Starting."),
            "unclear" => of(
                &self.error,
                "Switchboard couldn't confirm whether this started. Check the board before trying again.",
            ),
            "failed" => of(&self.error, "Couldn't start the chat. Check the task details and retry."),
            "started" if self.chat.is_some() => "Chat resumed.".into(),
            "started" => of(&self.waiting, "Started."),
            "cancelled" => "Cancelled.".into(),
            _ => of(&self.waiting, ""),
        }
    }
}

/// How the list shows them: what the person has to look at, what waits, then what is over. Each part keeps the server's order.
pub fn parts(items: &[Item]) -> (Vec<&Item>, Vec<&Item>, Vec<&Item>) {
    let (look, rest): (Vec<_>, Vec<_>) = items.iter().partition(|i| i.wants_look());
    let (live, over) = rest.into_iter().partition(|i| i.live());
    (look, live, over)
}

/// The item before which `id` goes when it moves up by one place, or None when it is the first.
pub fn above<'a>(items: &'a [Item], id: &str) -> Option<&'a str> {
    let l: Vec<&Item> = items.iter().filter(|i| i.state == "waiting").collect();
    let at = l.iter().position(|i| i.id == id)?;
    Some(l[at.checked_sub(1)?].id.as_str())
}

/// Move just past the next waiting item. A missing before ID means the end.
pub fn move_down(items: &[Item], id: &str) -> Option<serde_json::Value> {
    let mut waiting = items.iter().filter(|i| i.state == "waiting");
    waiting.find(|i| i.id == id)?;
    waiting.next()?;
    let before = waiting.next().map(|i| &i.id);
    Some(serde_json::json!({"op":"move", "id":id, "before":before}))
}

/// The button that opens the list: "3 waiting", "2 to check", "2 scheduled", or "Schedules" when connected.
pub fn button(items: &[Item]) -> Option<String> {
    let (look, live, _) = parts(items);
    match (look.len(), live.len()) {
        (0, 0) => None,
        (0, n) => Some(format!("{n} waiting")),
        (n, _) => Some(format!("{n} to check")),
    }
}

/// Button label taking both queued items and recurring/one-shot schedules into account.
pub fn button_with_schedules(items: &[Item], schedules: &[Schedule]) -> Option<String> {
    if let Some(w) = button(items) {
        return Some(w);
    }
    let active = schedules.iter().filter(|s| s.enabled).count();
    if active > 0 {
        return Some(format!("{active} scheduled"));
    }
    if !schedules.is_empty() {
        return Some("Schedules".into());
    }
    None
}

/// One run in a schedule's history (server/schedules.py).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ScheduleRun {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub at: f64,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub scheduled_for: Option<f64>,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub late: bool,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub reason: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub error: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub machine: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub sid: Option<String>,
}

impl ScheduleRun {
    pub fn key(&self, fallback_machine: &str) -> Option<String> {
        let sid = self.sid.as_deref().filter(|s| !s.is_empty())?;
        let m = self.machine.as_deref().filter(|m| !m.is_empty()).unwrap_or(fallback_machine);
        Some(format!("{m}:{sid}"))
    }

    pub fn says(&self) -> String {
        let detail = self.reason.as_deref().or(self.error.as_deref()).map(str::trim).filter(|s| !s.is_empty());
        let base = match self.state.as_str() {
            "started" if self.late => "Started late",
            "started" => "Started",
            "queued" => "Queued",
            "skipped" => "Skipped",
            "blocked" => "Blocked by budget",
            "failed" => "Failed",
            "unclear" => "Unclear",
            "cancelled" => "Cancelled",
            other => other,
        };
        match detail {
            Some(d) => format!("{base}: {d}"),
            None => base.to_string(),
        }
    }
}

/// One scheduled chat (server/schedules.py, #165).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Schedule {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub prompt_cut: bool,
    #[serde(default)]
    pub machine: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub label: Option<String>,
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub agent: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub model: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub account: Option<String>,
    #[serde(default)]
    pub rule: serde_json::Value,
    #[serde(default)]
    pub summary: String,
    /// "run" or "skip"
    #[serde(default)]
    pub missed: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub running: bool,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub hold_reason: Option<String>,
    #[serde(default)]
    pub blocked: bool,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub next_at: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub last_run: Option<f64>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub history: Vec<ScheduleRun>,
}

impl Schedule {
    pub fn title(&self) -> String {
        let name = self.name.trim();
        if !name.is_empty() {
            return name.to_string();
        }
        self.prompt
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| "Scheduled chat".into())
    }

    pub fn on(&self) -> &str {
        self.label.as_deref().filter(|l| !l.trim().is_empty()).unwrap_or(&self.machine)
    }

    pub fn missed_label(&self) -> &'static str {
        if self.missed == "run" { "Run late if missed" } else { "Skip if missed" }
    }
}

/// The answer of POST /api/schedules.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiSchedules {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub schedule: Option<Schedule>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub schedules: Vec<Schedule>,
}

/// The answer of GET /api/schedules/<id>: one schedule with its whole prompt.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiScheduleItem {
    #[serde(default)]
    pub schedule: Schedule,
}

/// `at_limit` on a chat's row: it stopped at a plan limit and can carry on once that has reset.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AtLimit {
    /// "5-hour", "weekly", "daily", or the name the plan gave it.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub limit: Option<String>,
    /// When it can go on, on the server's clock.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub at: Option<f64>,
    /// "day" is the hard limit of the person's own budget.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub window: Option<String>,
    /// The item that carries it on.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub later: Option<String>,
}

impl AtLimit {
    /// `at`: when it can go on, in words ("Tue 9pm"), when that is known.
    pub fn says(&self, at: Option<&str>) -> String {
        let limit = match self.limit.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
            _ if self.window.as_deref() == Some("day") => "your hard limit for the day".into(),
            Some(l) => format!("the {l} limit"),
            None => "a plan limit".into(),
        };
        match at {
            Some(at) => format!("This chat stopped at {limit}, which resets {at}."),
            None => format!("This chat stopped at {limit}."),
        }
    }
}

/// The answer of GET /api/later/<id>: the item with its whole text.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiItem {
    #[serde(default)]
    pub item: Item,
}

/// The answer of POST /api/later.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiDone {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub items: Vec<Item>,
}

/// A task can wait for approval before it ever has a Later item.
#[derive(Deserialize)]
pub struct DispatchList {
    #[serde(deserialize_with = "lenient_vec")]
    pub tasks: Vec<Dispatch>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Sender {
    pub title: Option<String>,
    pub label: Option<String>,
    pub sid: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Dispatch {
    pub id: String,
    pub state: String,
    pub name: Option<String>,
    pub task: Option<String>,
    pub machine: Option<String>,
    pub label: Option<String>,
    pub from: Sender,
    pub note: Option<String>,
    pub error: Option<String>,
    pub stopping: bool,
    pub later: Option<String>,
    pub can: Vec<String>,
}

impl Dispatch {
    pub fn can_stop(&self) -> bool {
        !self.stopping
            && !matches!(self.state.as_str(), "stopping" | "stopped" | "done" | "failed")
            && self.can.iter().any(|op| op == "stop")
    }

    pub fn visible(&self, items: &[Item]) -> bool {
        if matches!(self.state.as_str(), "stopped" | "failed" | "done") {
            return false;
        }
        self.stopping
            || self.state == "stopping"
            || !items.iter().any(|i| {
                i.can("cancel") && (i.dispatch.as_ref() == Some(&self.id) || self.later.as_ref() == Some(&i.id))
            })
    }

    pub fn status(&self) -> &'static str {
        match self.state.as_str() {
            "stopped" => "Stopped",
            "done" => "Finished",
            "failed" => "Failed",
            "stopping" => "Stopping",
            _ if self.stopping => "Stopping",
            "waiting" | "queued" => "Waiting",
            "starting" => "Starting",
            "asked" => "Needs an answer",
            "running" | "working" => "Working",
            _ => "Sent",
        }
    }

    pub fn sender(&self) -> String {
        let chat = self
            .from
            .title
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| self.from.sid.as_ref().map(|sid| format!("Chat {}", sid.chars().take(8).collect::<String>())))
            .unwrap_or_else(|| "Another chat".into());
        match &self.from.label {
            Some(label) => format!("{chat} on {label}"),
            None => chat,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_senders_prompt_stays_fixed_when_changing_time() {
        let mut item = Item {
            can: vec!["change".into()],
            fixed: vec!["prompt".into()],
            prompt: Some("Work".into()),
            ..Default::default()
        };
        assert!(item.can_reschedule() && !item.can_edit());
        item.fixed.push("when".into());
        assert!(!item.can_reschedule());
    }

    #[test]
    fn stopping_one_of_two_queued_tasks_keeps_the_other_actionable() {
        let mut rows: Vec<Dispatch> = serde_json::from_str(
            r#"[
            {"id":"a","state":"queued","can":["stop"],"from":{"title":"Build"},"note":"Waiting for a slot"},
            {"id":"b","state":"waiting","can":["stop"],"from":{"title":"Docs"},"note":"Offline"}
        ]"#,
        )
        .unwrap();
        assert!(rows.iter().all(Dispatch::can_stop));
        rows[0].state = "stopping".into();
        assert!(rows[0].visible(&[]) && !rows[0].can_stop());
        assert_eq!(rows[0].status(), "Stopping");
        assert_eq!(rows[1].sender(), "Docs");
        assert_eq!(rows[1].note.as_deref(), Some("Offline"));
        assert!(rows[1].can_stop());
        rows[0].state = "stopped".into();
        assert!(!rows[0].visible(&[]));
    }

    #[test]
    fn dispatch_overlap_and_stop_in_progress() {
        let mut task = Dispatch { id: "d-one".into(), state: "waiting".into(), ..Default::default() };
        let mut row = Item { dispatch: Some(task.id.clone()), ..Default::default() };
        assert!(task.visible(std::slice::from_ref(&row)));
        row.can.push("cancel".into());
        assert!(!task.visible(std::slice::from_ref(&row)));
        task.stopping = true;
        assert_eq!(task.status(), "Stopping");
        assert!(task.visible(&[row]));
        task.state = "stopped".into();
        assert!(!task.visible(&[]));
    }

    #[test]
    fn waiting_sender_and_stop() {
        let rows = items(serde_json::json!([{"state":"waiting","waiting":"Full.","sender":"Build on Desk"},{}]));
        assert_eq!(rows[0].says_line(), "Full. From Build on Desk.");
        assert_eq!(rows[0].cancel_label(), "Stop");
        assert_eq!(rows[1].cancel_label(), "Cancel");
    }

    fn items(v: serde_json::Value) -> Vec<Item> {
        serde_json::from_value::<ApiDone>(serde_json::json!({ "items": v })).unwrap().items
    }

    #[test]
    fn only_a_persons_own_waiting_task_can_be_written_anew() {
        let l = items(serde_json::json!([
            {"id": "a", "state": "waiting", "prompt": "Sort the notes", "can": ["cancel", "change"], "fixed": []},
            {"id": "b", "state": "waiting", "prompt": "Sort", "can": ["cancel", "change"], "fixed": ["prompt", "name"]},
            {"id": "c", "state": "waiting", "prompt": "Go on", "chat": "x", "can": ["cancel"]},
            {"id": "d", "state": "started", "prompt": "Sort the notes", "can": ["clear"]},
            {"id": "e", "state": "waiting", "prompt": "Sort the", "prompt_cut": true, "can": ["change"]},
        ]));
        assert_eq!(l.iter().map(Item::can_edit).collect::<Vec<_>>(), [true, false, false, false, true]);
    }

    #[test]
    fn what_needs_a_look_comes_first_and_names_the_button() {
        let l = items(serde_json::json!([
            {"id": "a", "state": "waiting", "machine": "studio", "label": "Studio", "waiting": "Waiting for Studio to come online."},
            {"id": "b", "state": "starting", "machine": "studio"},
            {"id": "c", "state": "unclear", "machine": "tower", "error": "No answer came back."},
            {"id": "d", "state": "started", "machine": "tower"},
            {"id": "e", "state": "failed", "machine": "tower"}
        ]));
        let ids = |l: Vec<&Item>| l.iter().map(|i| i.id.clone()).collect::<Vec<_>>();
        let (look, live, over) = parts(&l);
        assert_eq!(
            (ids(look), ids(live), ids(over)),
            (vec!["c".into(), "e".into()], vec!["a".into(), "b".into()], vec!["d".to_string()])
        );
        assert_eq!(button(&l).as_deref(), Some("2 to check"));
        assert_eq!(button(&l[..2]).as_deref(), Some("2 waiting"));
        assert_eq!(button(&l[3..4]), None);
        assert_eq!(l[0].says(), "Waiting for Studio to come online.");
        assert_eq!(l[4].says(), "Couldn't start the chat. Check the task details and retry.");
    }

    #[test]
    fn a_strange_item_is_left_out_and_the_rest_still_shows() {
        let l = items(serde_json::json!([7, {"id": "a", "state": "waiting", "can": ["cancel", 3], "waiting": 5}]));
        assert_eq!(l.len(), 1);
        assert!(l[0].can("cancel") && !l[0].can("retry"));
        assert_eq!(l[0].says(), "Waiting to start.");
        let started = items(serde_json::json!([{"id":"a","state":"started","waiting":"Reached the plan limit."}]));
        assert_eq!(started[0].says(), "Reached the plan limit.");
    }

    #[test]
    fn moving_up_goes_past_the_one_that_waits_before_it() {
        let l = items(serde_json::json!([
            {"id": "a", "state": "waiting"}, {"id": "b", "state": "starting"}, {"id": "c", "state": "waiting"}
        ]));
        assert_eq!(move_down(&l, "a").unwrap()["before"], serde_json::Value::Null);
        assert!(move_down(&l, "b").is_none());
        assert!(move_down(&l, "c").is_none());
        assert_eq!((above(&l, "a"), above(&l, "b"), above(&l, "c")), (None, None, Some("a")));
    }

    #[test]
    fn item_when_kind_and_timestamp_round_trip() {
        let l = items(serde_json::json!([
            {"id": "a", "state": "waiting", "when": {"kind": "on"}},
            {"id": "b", "state": "waiting", "when": {"kind": "reset", "window": "week", "at": 1791790000}},
            {"id": "c", "state": "waiting", "when": {"kind": "at", "at": 1791793600}},
            {"id": "d", "state": "waiting"}
        ]));
        assert_eq!(l[0].when_kind(), "on");
        assert_eq!(l[0].when_at(), None);
        assert_eq!(l[1].when_kind(), "week");
        assert_eq!(l[1].when_at(), None);
        assert_eq!(l[2].when_kind(), "at");
        assert_eq!(l[2].when_at(), Some(1791793600.0));
        assert_eq!(l[3].when_kind(), "at");
    }

    #[test]
    fn a_title_is_the_name_or_the_first_words() {
        let l = items(
            serde_json::json!([{"id": "a", "name": " "}, {"id": "b", "prompt": "\nFix it\nand more"}, {"id": "c", "name": "Shop"}]),
        );
        assert_eq!(l.iter().map(Item::title).collect::<Vec<_>>(), ["New chat", "Fix it", "Shop"]);
    }

    #[test]
    fn a_chat_at_a_limit_says_which_and_when() {
        let a = |v| serde_json::from_value::<AtLimit>(v).unwrap();
        assert_eq!(
            a(serde_json::json!({"limit": "weekly"})).says(Some("Tue 9pm")),
            "This chat stopped at the weekly limit, which resets Tue 9pm."
        );
        assert_eq!(
            a(serde_json::json!({"window": "day", "limit": "daily"})).says(None),
            "This chat stopped at your hard limit for the day."
        );
    }

    #[test]
    fn schedules_deserialize_and_label_button() {
        let got: ApiSchedules = serde_json::from_value(serde_json::json!({
            "schedules": [{
                "id": "sch-1", "name": "", "prompt": "Check tests\nMore details", "machine": "studio",
                "label": "Studio", "folder": "app", "summary": "Daily at 09:00", "missed": "run",
                "enabled": true, "running": true, "hold_reason": "Check Chats.",
                "history": [{"id": "r-1", "state": "started", "late": true, "sid": "abc"}]
            }]
        }))
        .unwrap();
        assert_eq!(got.schedules.len(), 1);
        let s = &got.schedules[0];
        assert_eq!(s.title(), "Check tests");
        assert_eq!(s.hold_reason.as_deref(), Some("Check Chats."));
        assert_eq!(s.missed_label(), "Run late if missed");
        assert_eq!(s.history[0].says(), "Started late");
        assert_eq!(s.history[0].key("studio").as_deref(), Some("studio:abc"));
        assert_eq!(button_with_schedules(&[], &got.schedules).as_deref(), Some("1 scheduled"));
    }
}
