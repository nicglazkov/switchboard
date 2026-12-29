//! A chat's code changes, its branch and its pull request (#168), as server/changes.py gives them, and the words the
//! apps share for them. Branch names, file names, titles and code come from the project: they are only ever shown as
//! plain text, and the only links are GitHub's own https ones.

use serde::{Deserialize, Serialize};

use crate::accounts::thousands;
use crate::api::{lenient_opt, lenient_vec};

/// What a computer's `features` has when its helper can read code changes.
pub const FEATURE: &str = "changes";

/// `git` on a chat's row: what is known without asking its computer again.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Git {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub branch: Option<String>,
    /// How many other running chats work in the same folder.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub shared: Option<u32>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub pr: Option<RowPr>,
}

/// The pull request on a row: as `Pr`, with one word for its checks.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RowPr {
    pub number: u64,
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub review: String,
    #[serde(default)]
    pub conflicts: bool,
    #[serde(default)]
    pub checks: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Pr {
    pub number: u64,
    pub url: String,
    #[serde(default)]
    pub title: String,
    /// open | merged | closed
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub draft: bool,
    /// approved | changes | needed | none
    #[serde(default)]
    pub review: String,
    #[serde(default)]
    pub conflicts: bool,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub base: Option<String>,
    #[serde(default)]
    pub checks: Checks,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Checks {
    /// failed | running | passed | none | unknown
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub passed: u32,
    #[serde(default)]
    pub failed: u32,
    #[serde(default)]
    pub running: u32,
    #[serde(default)]
    pub skipped: u32,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub items: Vec<Check>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Check {
    pub name: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub group: Option<String>,
    #[serde(default)]
    pub state: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub url: Option<String>,
}

/// How something on a pull request stands, for its color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Good,
    Busy,
    Bad,
    Plain,
}

impl RowPr {
    /// GitHub's own address, or nothing to open.
    pub fn link(&self) -> Option<&str> {
        github(&self.url)
    }

    /// What to say about it, the most pressing first: "Checks failed", "Needs review". Never empty.
    pub fn words(&self) -> Vec<(&'static str, Tone)> {
        match self.state.as_str() {
            "merged" => return vec![("Merged", Tone::Good)],
            "closed" => return vec![("Closed", Tone::Plain)],
            _ => {}
        }
        let checks = match self.checks.as_str() {
            "failed" => Some(("Checks failed", Tone::Bad)),
            "running" => Some(("Checks running", Tone::Busy)),
            "passed" => Some(("Checks passed", Tone::Good)),
            _ => None,
        };
        let review = match self.review.as_str() {
            "changes" => Some(("Changes requested", Tone::Bad)),
            "needed" => Some(("Needs review", Tone::Plain)),
            "approved" => Some(("Approved", Tone::Good)),
            _ => None,
        };
        let conflicts = self.conflicts.then_some(("Has conflicts", Tone::Bad));
        let draft = self.draft.then_some(("Draft", Tone::Plain));
        let mut out: Vec<_> = [conflicts, checks, review, draft].into_iter().flatten().collect();
        out.sort_by_key(|(_, t)| *t != Tone::Bad);
        if out.is_empty() {
            out.push(("Open", Tone::Plain));
        }
        out
    }
}

impl From<&Pr> for RowPr {
    fn from(p: &Pr) -> RowPr {
        RowPr {
            number: p.number,
            url: p.url.clone(),
            title: p.title.clone(),
            state: p.state.clone(),
            draft: p.draft,
            review: p.review.clone(),
            conflicts: p.conflicts,
            checks: p.checks.state.clone(),
        }
    }
}

/// Only GitHub's own pages are opened from here.
pub fn github(url: &str) -> Option<&str> {
    url.starts_with("https://github.com/").then_some(url)
}

/// GET /api/changes/<machine>/<sid>
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Changes {
    #[serde(default)]
    pub repo: bool,
    /// Without a repository: none | gone | home | no_git | privacy | broken, and `text` in words.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub why: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub text: Option<String>,
    /// The folder, as it's shown.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub shown: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub branch: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub head: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub base: Option<String>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub files: Vec<File>,
    #[serde(default)]
    pub count: u32,
    /// Some files are missing from `files`, and `count` may be too low.
    #[serde(default)]
    pub more: bool,
    #[serde(default)]
    pub add: u64,
    #[serde(default)]
    pub del: u64,
    #[serde(default)]
    pub uncommitted: u32,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub notes: Vec<String>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub shared: Vec<Other>,
}

/// Another running chat in the same folder. A hidden one has no name here.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Other {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub sid: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub title: Option<String>,
    #[serde(default)]
    pub hidden: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct File {
    pub path: String,
    /// new | changed | deleted | renamed | conflict
    #[serde(default)]
    pub state: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub old: Option<String>,
    /// None: not counted.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub add: Option<u64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub del: Option<u64>,
    #[serde(default)]
    pub binary: bool,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub project: bool,
    #[serde(default)]
    pub uncommitted: bool,
}

impl Changes {
    /// "3 files", "300+ files", "No changes".
    pub fn files_word(&self) -> String {
        match (self.count, self.more) {
            (0, false) => "No changes".into(),
            (1, false) => "1 file".into(),
            (n, more) => format!("{}{} files", thousands(n as i64), if more { "+" } else { "" }),
        }
    }

    /// The numbers are only part of the story.
    pub fn short(&self) -> bool {
        self.more || self.notes.iter().any(|n| n == "counts_skipped" || n == "new_skipped")
    }
}

/// GET /api/changes/<machine>/<sid>/file
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Diff {
    pub path: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub state: Option<String>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub patch: Vec<Row>,
    /// Lines that are left out at the end.
    #[serde(default)]
    pub left: u64,
    /// The file was too big to read to its end, so there may be more than `left`.
    #[serde(default)]
    pub more: bool,
    #[serde(default)]
    pub binary: bool,
    #[serde(default)]
    pub secret: bool,
    /// Its permissions before and after ("100644", "100755").
    #[serde(default, deserialize_with = "lenient_opt")]
    pub mode: Option<(String, String)>,
    /// The line break at its end came or went.
    #[serde(default)]
    pub eof: bool,
}

/// a (added), d (deleted), c (the same) or gap, then the line's number before and after (0: none), then its text.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Row(pub String, pub u32, pub u32, pub String);

impl Diff {
    /// What to say instead of lines, or None when there are lines.
    pub fn instead(&self) -> Option<&'static str> {
        if self.secret {
            return Some("This file may contain a key or password. Switchboard has hidden its contents.");
        }
        if self.binary {
            return Some("This file has no text preview.");
        }
        if !self.patch.is_empty() {
            return None;
        }
        Some(match (self.state.as_deref(), self.mode_word()) {
            _ if self.left > 0 || self.more => "This change is too big to show here.",
            (_, Some(w)) => w,
            _ if self.eof => EOF,
            (Some("renamed"), _) => "Only its name changed.",
            (Some("new"), _) => "This is a new, empty file.",
            (Some("deleted"), _) => "This was an empty file.",
            _ => "No changes to show for this file.",
        })
    }

    fn mode_word(&self) -> Option<&'static str> {
        match self.mode.as_ref().map(|(a, b)| (a.ends_with("755"), b.ends_with("755")))? {
            (false, true) => Some("It can be run as a program now."),
            (true, false) => Some("This file is no longer executable."),
            _ => Some("The kind of file changed."),
        }
    }

    /// What to say under the lines.
    pub fn after(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.patch.is_empty() {
            return out;
        }
        match (self.left, self.more) {
            (0, false) => {}
            (0, true) => out.push("This preview shows only part of the file.".into()),
            (1, false) => out.push("1 more line isn't shown here.".into()),
            (n, more) => {
                let least = if more { "At least " } else { "" };
                out.push(format!("{least}{} more lines aren't shown here.", thousands(n as i64)))
            }
        }
        out.extend(self.mode_word().map(str::to_string));
        out.extend(self.eof.then(|| EOF.to_string()));
        out
    }
}

const EOF: &str = "The line break at the end of the file changed.";

/// A line of code as it's drawn: tabs as spaces, and nothing that could move or hide the text around it.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut col = 0;
    for c in text.chars() {
        match c {
            '\t' => {
                let n = 4 - col % 4;
                out.extend(std::iter::repeat_n(' ', n));
                col += n;
                continue;
            }
            '\r' => continue,
            // (the marks that turn text around can make code read as something else)
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' => out.push('\u{fffd}'),
            c if c.is_control() => out.push('\u{fffd}'),
            c => out.push(c),
        }
        col += 1;
    }
    out
}

/// "Another chat works in this folder", for the ones that do. None: only this chat.
pub fn shared_word(n: usize) -> Option<String> {
    match n {
        0 => None,
        1 => Some("Another chat is in this folder".into()),
        n => Some(format!("{n} other chats are in this folder")),
    }
}

/// The same with their names, where they have any.
pub fn shared_names(others: &[Other]) -> Option<String> {
    let names: Vec<_> = others.iter().filter_map(|o| o.title.as_deref()).filter(|t| !t.trim().is_empty()).collect();
    let hidden = others.len() - names.len();
    let list = match (names.as_slice(), hidden) {
        ([], 0) => return None,
        ([], n) => return shared_word(n),
        (l, 0) => l.join(", "),
        (l, 1) => format!("{}, and a hidden chat", l.join(", ")),
        (l, n) => format!("{}, and {n} hidden chats", l.join(", ")),
    };
    Some(format!("Also working in this folder: {list}. They can change the same files."))
}

/// GET /api/pr/<machine>/<sid>
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Pull {
    pub watch_status: Option<String>,
    #[serde(default)]
    pub watching: bool,
    #[serde(default)]
    pub watch_events: Vec<WatchEvent>,
    #[serde(default)]
    pub repo: bool,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub branch: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub github: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub from: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub base: Option<String>,
    #[serde(default)]
    pub default: bool,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub head: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub sent: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub account: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub confirm: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub gh: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub error: Option<String>,
    /// yes | no | behind
    #[serde(default, deserialize_with = "lenient_opt")]
    pub pushed: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub pr: Option<Pr>,
}

impl Pull {
    /// It is open on GitHub now.
    pub fn open(&self) -> bool {
        self.pr.as_ref().is_some_and(|p| p.state == "open")
    }

    /// One can be opened from here: everything the person has to be shown first is known.
    pub fn ready(&self) -> bool {
        let said = |s: &Option<String>| s.as_ref().is_some_and(|s| !s.is_empty());
        let all = [&self.github, &self.from, &self.branch, &self.base, &self.head, &self.account, &self.confirm];
        self.repo && !self.default && !self.open() && self.gh.as_deref() == Some("ok") && all.into_iter().all(said)
    }

    /// What POST /api/pr gets: all of it as this answer, the one on screen, has it. None: nothing can be opened. When
    /// the newest commits aren't on GitHub, this opens it without them, which the button then says.
    pub fn request(&self, m: &str, sid: &str, title: &str, body: &str, draft: bool) -> Option<serde_json::Value> {
        let pushed = self.pushed.as_deref()?;
        if !self.ready() || !matches!(pushed, "yes" | "behind") {
            return None;
        }
        let mut v = serde_json::json!({"machine": m, "sid": sid, "title": title.trim(), "body": body, "draft": draft,
            "github": self.github, "from": self.from, "branch": self.branch, "base": self.base, "head": self.head,
            "account": self.account});
        if pushed == "behind" {
            v["partial"] = true.into();
            v["sent"] = self.sent.clone()?.into();
        }
        Some(v)
    }
}

/// Why a pull request can't be sent like this. The server's own limits.
pub fn title_wrong(title: &str) -> Option<&'static str> {
    match title.trim() {
        "" => Some("Give it a title."),
        t if t.chars().count() > 256 => Some("The title can be up to 256 characters."),
        t if t.chars().any(char::is_control) => Some("The title has to be one line."),
        _ => None,
    }
}

pub fn text_wrong(text: &str) -> Option<&'static str> {
    (text.chars().count() > 60_000).then_some("The description can be up to 60,000 characters.")
}

/// What POST /api/pr did.
#[derive(Debug, Clone, PartialEq)]
pub enum Opened {
    /// `existed`: the branch had one already.
    Pr { pr: Pr, existed: bool },
    /// Nothing was opened, because something isn't as the person saw it. Look again, and ask again.
    Look(String),
}

#[derive(Debug, Clone, Deserialize)]
pub struct WatchEvent {
    pub destination: Option<String>,
    pub source: Option<String>,
    pub id: String,
    pub label: String,
    pub preview: String,
    pub result: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_pull_request_is_sent_as_it_was_shown_or_not_at_all() {
        let mut all = json!({"repo": true, "branch": "fix", "github": "ada/shop", "from": "ada/shop:fix", "base": "main",
            "head": "c1", "sent": "c0", "account": "ada", "confirm": "This opens it.", "gh": "ok", "pushed": "yes"});
        let p = |v: &serde_json::Value| serde_json::from_value::<Pull>(v.clone()).unwrap();
        let ask = |p: &Pull| p.request("studio", "a1", " Round down ", "Why", false);
        let sent = ask(&p(&all)).unwrap();
        for k in ["github", "from", "branch", "base", "head", "account"] {
            assert_eq!(sent[k], all[k]);
        }
        assert_eq!((&sent["title"], &sent["draft"]), (&json!("Round down"), &json!(false)));
        assert!(sent.get("partial").is_none());
        all["pushed"] = "behind".into();
        let part = ask(&p(&all)).unwrap();
        assert_eq!((&part["partial"], &part["sent"]), (&json!(true), &json!("c0")));
        all["pushed"] = "no".into();
        assert!(p(&all).ready() && ask(&p(&all)).is_none(), "the form shows, and says what's missing");
        all["pushed"] = "yes".into();
        for (k, v) in
            [("confirm", json!(null)), ("account", json!("")), ("gh", json!("limit")), ("default", json!(true))]
        {
            let mut less = all.clone();
            less[k] = v;
            assert!(!p(&less).ready() && ask(&p(&less)).is_none(), "{k}");
        }
        for (state, ready) in [("open", false), ("merged", true)] {
            all["pr"] = json!({"number": 4, "url": "https://github.com/ada/shop/pull/4", "state": state});
            assert_eq!(p(&all).ready(), ready);
        }
        assert!(
            title_wrong("  ").is_some() && title_wrong("a\nb").is_some() && title_wrong(&"x".repeat(257)).is_some()
        );
        assert!(title_wrong("Round down").is_none() && text_wrong("a\nb").is_none());
    }

    fn pr(v: serde_json::Value) -> Vec<&'static str> {
        let mut o = json!({"number": 4, "url": "https://github.com/ada/shop/pull/4", "state": "open"});
        o.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
        let p: RowPr = serde_json::from_value(o).unwrap();
        p.words().into_iter().map(|w| w.0).collect()
    }

    #[test]
    fn a_pull_request_says_what_is_wrong_first() {
        assert_eq!(pr(json!({"checks": "passed", "review": "approved"})), ["Checks passed", "Approved"]);
        assert_eq!(pr(json!({"checks": "passed", "review": "changes"})), ["Changes requested", "Checks passed"]);
        assert_eq!(pr(json!({"checks": "failed", "conflicts": true})), ["Has conflicts", "Checks failed"]);
        assert_eq!(pr(json!({"checks": "none", "review": "none", "draft": true})), ["Draft"]);
        assert_eq!(pr(json!({"checks": "unknown"})), ["Open"]);
        assert_eq!(pr(json!({"state": "merged", "checks": "failed"})), ["Merged"]);
        assert_eq!(pr(json!({"state": "closed", "review": "changes"})), ["Closed"]);
    }

    #[test]
    fn a_file_says_why_it_has_no_lines_and_what_is_missing() {
        let d = |v: serde_json::Value| {
            let mut o = json!({"ok": true, "path": "a", "patch": []});
            o.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
            serde_json::from_value::<Diff>(o).unwrap()
        };
        assert!(d(json!({"secret": true})).instead().unwrap().contains("password"));
        assert_eq!(d(json!({"state": "renamed", "old": "b"})).instead(), Some("Only its name changed."));
        assert_eq!(d(json!({"mode": ["100644", "100755"]})).instead(), Some("It can be run as a program now."));
        assert_eq!(d(json!({"left": 9})).instead(), Some("This change is too big to show here."));
        let long = d(json!({"patch": [["a", 0, 1, "x"], ["gap", 0, 0, ""], ["odd"]], "left": 6300, "eof": true}));
        assert_eq!((long.patch.len(), long.instead()), (2, None));
        assert_eq!(long.after(), ["6,300 more lines aren't shown here.", EOF]);
        assert!(d(json!({"patch": [["a", 0, 1, "x"]]})).after().is_empty());
    }

    #[test]
    fn code_is_drawn_as_it_reads() {
        assert_eq!(plain("\tif x:\r"), "    if x:");
        assert_eq!(plain("ab\tc"), "ab  c");
        assert_eq!(plain("ok \u{202e}evil\u{1b}[0m"), "ok \u{fffd}evil\u{fffd}[0m");
        assert_eq!(plain("caf\u{e9} \u{65e5}\u{672c}"), "caf\u{e9} \u{65e5}\u{672c}");
    }

    #[test]
    fn only_githubs_own_pages_open() {
        assert!(github("https://github.com/ada/shop/pull/4").is_some());
        for bad in ["http://github.com/a", "https://github.com.example.com/a", "file:///etc", "javascript:x", ""] {
            assert!(github(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn forecasts_stay_with_their_provider_and_pool() {
        let sample = |account: &str, provider: &str, group: &str| crate::api::Forecast {
            account: account.into(),
            provider: provider.into(),
            group: group.into(),
            window: "week".into(),
            last: 1000.,
            at: 1500.,
            reset: 1800.,
            ..Default::default()
        };
        let rows = [
            sample("a", "codex", "Models"),
            sample("a", "codex", "Other"),
            sample("a", "claude", ""),
            sample("a", "", ""),
            sample("b", "codex", "Models"),
        ];
        let pools: Vec<_> =
            rows.iter().filter(|f| f.applies("a", "codex", false, 1000.)).map(|f| f.group.as_str()).collect();
        assert_eq!(pools, vec!["Models", "Other"]);
        assert!(!rows[0].applies("a", "codex", true, 1000.));
        assert!(rows[2].applies("a", "claude", true, 1000.));
        assert!(!rows[2].applies("a", "claude", true, 1500.));
        assert!(!rows[2].applies("a", "claude", true, 1601.));
        let old = sample("default", "", "");
        assert!(old.applies("default", "claude", true, 1000.));
        assert!(!old.applies("default", "codex", true, 1000.));
    }

    #[test]
    fn review_and_forecast_keep_server_identities() {
        let summary: crate::api::ApiSummary = serde_json::from_value(serde_json::json!({
            "forecasts":[{"account":"a","provider":"codex","group":"Models","window":"five","first":10,"last":1000,"at":1500,"reset":1800,"reached":false}],
            "matching":[[{"id":"q1","machine":"a","sid":"s","title":"Chat","folder":"/work","command":"make","review":"scope"}]]
        })).unwrap();
        assert_eq!(summary.forecasts[0].at, 1500.);
        assert_eq!(summary.forecasts[0].provider, "codex");
        assert_eq!(summary.forecasts[0].group, "Models");
        assert_eq!(summary.matching[0][0].review, "scope");
        let pull: Pull = serde_json::from_value(serde_json::json!({
            "watching":true,"watch_events":[{"id":"e","destination":"new","source":"https://github.com/example/shop/runs/2","label":"Failed","preview":"Review","result":"Ready"}]
        }))
        .unwrap();
        assert!(pull.watching);
        assert_eq!(pull.watch_events[0].id, "e");
        assert_eq!(pull.watch_events[0].destination.as_deref(), Some("new"));
        assert_eq!(pull.watch_events[0].source.as_deref(), Some("https://github.com/example/shop/runs/2"));
    }

    #[test]
    fn the_servers_answers_are_read_and_odd_fields_are_left_out() {
        let c: Changes = serde_json::from_value(json!({"ok": true, "repo": true, "branch": "fix/cart", "count": 2,
            "add": 12, "del": 3, "files": [{"path": "a.py", "state": "changed", "add": 12, "del": 3},
                {"path": "b.png", "state": "new", "binary": true}, {"no": "path"}],
            "shared": [{"sid": "b1", "title": "Icons", "status": "idle"}, {"hidden": true}]}))
        .unwrap();
        assert_eq!((c.files.len(), c.files[1].add, c.files_word()), (2, None, "2 files".into()));
        assert_eq!(
            shared_names(&c.shared).unwrap(),
            "Also working in this folder: Icons, and a hidden chat. They can change the same files."
        );
        let none: Changes =
            serde_json::from_value(json!({"ok": true, "repo": false, "why": "none", "text": "x"})).unwrap();
        assert!(!none.repo && none.files_word() == "No changes");
        assert_eq!(Changes { count: 300, more: true, ..Default::default() }.files_word(), "300+ files");
        let g: Git = serde_json::from_value(json!({"branch": "main", "shared": "x", "pr": {"number": "x"}})).unwrap();
        assert_eq!(g, Git { branch: Some("main".into()), ..Default::default() });
    }
}
