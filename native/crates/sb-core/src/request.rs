//! What a Claude chat asks itself: a permission, a question or a plan, answered without its terminal (#231,
//! docs/specs/2026-12-24-feature-push/answering.md). No drawing here, only what may be offered and what an answer is.
//!
//! The chat's row has each request in short, which opens and closes the card on every device. The full text comes from
//! GET /api/asks. Nothing here picks an answer, and a yes is offered only next to everything it is a yes to.

use serde::{Deserialize, Serialize};

use crate::api::{lenient_opt, lenient_vec};
use crate::model::Session;
use crate::startask::ApiQuestion;
use crate::talk::{ApiRequest, Choice};

/// One question of a request.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAsked {
    #[serde(default)]
    pub question: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub header: Option<String>,
    /// It takes several answers.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub multi: Option<bool>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub options: Vec<ApiOption>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiOption {
    pub label: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub description: Option<String>,
}

/// The answer to one question.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pick {
    pub pick: Vec<usize>,
    pub text: String,
}

/// A whole answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub choice: Choice,
    /// What Claude reads with a no.
    pub message: Option<String>,
    pub answers: Option<Vec<Pick>>,
}

impl Reply {
    pub fn matches_note(&self, words: &str) -> bool {
        self.message.as_deref().unwrap_or("") == words.trim()
    }

    pub fn has_text(&self) -> bool {
        self.message.as_ref().is_some_and(|s| !s.trim().is_empty())
            || self.answers.iter().flatten().any(|a| !a.text.trim().is_empty())
    }

    pub fn just(choice: Choice) -> Reply {
        Reply { choice, message: None, answers: None }
    }
}

/// The most characters the chat's computer takes as a message or a typed answer.
pub const SAY_MAX: usize = 4_000;
pub const TOO_LONG: &str = "Shorten your answer to 4,000 characters or fewer.";

/// One of a row's `asks`, when it is the chat's own.
pub fn short(q: &ApiQuestion) -> Option<ApiRequest> {
    (q.by.as_deref() != Some("switchboard") && !q.id.is_empty()).then(|| ApiRequest {
        id: q.id.clone(),
        kind: q.kind.clone(),
        title: q.title.clone(),
        line: q.line.clone(),
        choices: q.choices.clone(),
        more: q.more,
        cut: q.cut,
        hidden: q.hidden,
        review: q.review.clone(),
        ..Default::default()
    })
}

impl ApiRequest {
    /// The answers that may be offered beside what this holds, in the order it lists them. For the short form that is a
    /// yes only when its line is everything; a question needs its options. An unknown choice is left out.
    pub fn offers(&self) -> Vec<Choice> {
        let read = match &self.detail {
            Some(d) => !d.is_empty(),
            None => self.more != Some(true) && self.line.as_deref().is_some_and(|l| !l.trim().is_empty()),
        };
        let yes = read && self.cut != Some(true) && self.hidden != Some(true);
        let mut out = Vec::new();
        for c in &self.choices {
            let c = match c.as_str() {
                "allow" if yes => Choice::Allow,
                "approve" if yes => Choice::Approve,
                "deny" => Choice::Deny,
                "keep" => Choice::Keep,
                "answer" if !self.questions.is_empty() => Choice::Answer,
                _ => continue,
            };
            if !out.contains(&c) {
                out.push(c);
            }
        }
        out
    }

    /// Whether this answer fits what is asked, by the same rules as the chat's computer.
    pub fn fits(&self, r: &Reply) -> bool {
        let short = |t: &str| t.chars().count() <= SAY_MAX;
        if !self.offers().contains(&r.choice)
            || r.message.as_ref().is_some_and(|m| !matches!(r.choice, Choice::Deny | Choice::Keep) || !short(m))
        {
            return false;
        }
        match (&r.answers, r.choice == Choice::Answer) {
            (None, false) => true,
            (Some(a), true) => {
                a.len() == self.questions.len()
                    && self.questions.iter().zip(a).all(|(q, a)| {
                        let n = a.pick.len() + usize::from(!a.text.trim().is_empty());
                        n > 0
                            && (n == 1 || q.multi == Some(true))
                            && short(&a.text)
                            && a.pick.iter().all(|i| *i < q.options.len())
                    })
            }
            _ => false,
        }
    }

    /// The answer to its questions from what was picked and typed. None while one of them has none. Where one answer is
    /// the most, words typed take the place of a pick.
    pub fn answered(&self, picks: &[Vec<usize>], typed: &[String]) -> Option<Reply> {
        let answers = self
            .questions
            .iter()
            .enumerate()
            .map(|(i, q)| {
                let text = typed.get(i).map(|t| t.trim().to_string()).unwrap_or_default();
                let mut pick = picks.get(i).cloned().unwrap_or_default();
                if q.multi != Some(true) && !text.is_empty() {
                    pick.clear();
                }
                pick.sort_unstable();
                Pick { pick, text }
            })
            .collect();
        let r = Reply { choice: Choice::Answer, message: None, answers: Some(answers) };
        self.fits(&r).then_some(r)
    }

    /// A typed note goes only with a refusal. No button can silently discard it.
    pub fn with_note(&self, choice: Choice, words: &str) -> Option<Reply> {
        let words = words.trim();
        let message = (!words.is_empty()).then(|| words.to_string());
        let reply = Reply { message, ..Reply::just(choice) };
        self.fits(&reply).then_some(reply)
    }

    /// What it's called on the card.
    pub fn heading(&self) -> String {
        let said = self.title.as_deref().map(str::trim).filter(|t| !t.is_empty());
        said.unwrap_or("The chat needs your answer").to_string()
    }

    /// Why there is no yes although it would have one. None: there is one, or nothing to say.
    pub fn no_yes(&self) -> Option<&'static str> {
        if self.kind.as_deref() == Some("question") {
            return (self.hidden == Some(true)).then_some("This text contains hidden characters.");
        }
        if self.cut == Some(true) {
            Some(
                "The full request is too long to display here. You can decline it here. To approve it, review the complete request in the chat's terminal.",
            )
        } else if self.hidden == Some(true) {
            Some(
                "This request contains hidden characters. You can decline it here. Review it in the chat's terminal before approving it.",
            )
        } else {
            None
        }
    }
}

/// A tool's input in a person's words. One that isn't known keeps its own name.
pub fn input_name(name: &str) -> &str {
    match name {
        "command" => "Command",
        "description" => "Agent's description",
        "file_path" | "notebook_path" | "path" => "File",
        "old_string" => "Remove",
        "new_string" => "Replace with",
        "replace_all" => "Replace every match",
        "content" => "File contents",
        "plan" => "Plan",
        "url" => "Address",
        n => n,
    }
}

/// How a chat that stands at a prompt can be answered.
#[derive(Debug, Clone, PartialEq)]
pub enum Prompt<'a> {
    /// With this card.
    Card(&'a ApiRequest),
    /// Not from here: why, and whether its terminal can be opened from the app.
    Terminal { why: String, open: bool },
}

impl Session {
    /// What it stands at. `answers`: its computer can take answers without the terminal (the helper's `answer`). None:
    /// no prompt, or a computer too old for it, where the card that types into the terminal is all there is.
    pub fn prompt(&self, answers: bool) -> Option<Prompt<'_>> {
        if self.held || self.is_acp() {
            return None;
        }
        if let Some(r) = self.requests.first() {
            return Some(Prompt::Card(r));
        }
        if (!answers && !self.is_codex()) || self.status.as_deref() != Some("waiting") || !self.asked() {
            return None;
        }
        let on = &self.machine_label;
        let own = self.asks_why.as_deref() == Some("terminal");
        let why = match self.asks_why.as_deref() {
            _ if self.is_codex() => "Answer this Codex question in the chat's terminal.".into(),
            Some("terminal") => format!("This chat is open in a terminal on {on}. Answer it there."),
            Some("off") => {
                format!(
                    "Answering Claude Code questions is off on {on}. Use the chat's terminal or enable answers for that computer."
                )
            }
            Some("version") => "This chat's Claude Code is older than 2.1.358. Answer in the terminal.".into(),
            Some("unshown") => {
                "Switchboard couldn't display the question. Open the chat's terminal to read and answer it.".into()
            }
            _ => "This can only be answered in the chat's terminal.".into(),
        };
        Some(Prompt::Terminal { why, open: !own && self.background() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn req(v: serde_json::Value) -> ApiRequest {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn a_yes_needs_everything_it_is_a_yes_to() {
        let base = json!({"id": "q-1", "kind": "permission", "line": "ls", "choices": ["allow", "deny", "always"]});
        let with = |x: serde_json::Value| {
            let mut v = base.clone();
            v.as_object_mut().unwrap().extend(x.as_object().unwrap().clone());
            req(v).offers()
        };
        let both = [Choice::Allow, Choice::Deny];
        assert_eq!(with(json!({})), both, "the line is all of it");
        assert_eq!(with(json!({"detail": [{"name": "command", "value": "ls"}], "more": true})), both);
        for x in [
            json!({"more": true}),
            json!({"line": " "}),
            json!({"hidden": true}),
            json!({"cut": true, "detail": [{"name": "command", "value": "ls"}]}),
            json!({"hidden": true, "detail": [{"name": "command", "value": "ls"}]}),
            json!({"detail": []}),
        ] {
            assert_eq!(with(x.clone()), [Choice::Deny], "{x}");
        }
        let plan =
            req(json!({"id": "q", "choices": ["approve", "keep"], "detail": [{"name": "plan", "value": "# Do it"}]}));
        assert_eq!(plan.offers(), [Choice::Approve, Choice::Keep]);
    }

    #[test]
    fn a_question_goes_only_with_an_answer_to_each() {
        let q = req(json!({"id": "q", "kind": "question", "choices": ["answer"], "detail": [], "questions": [
            {"question": "Which?", "multi": false, "options": [{"label": "A"}, {"label": "B"}]},
            {"question": "What else?", "multi": true, "options": [{"label": "C"}, {"label": "D"}]}]}));
        let s = |x: &str| x.to_string();
        let say = |p: [Vec<usize>; 2], t: [&str; 2]| q.answered(&p, &t.map(s)).map(|r| r.answers.unwrap());
        let pick = |p: &[usize], t: &str| Pick { pick: p.to_vec(), text: s(t) };
        assert_eq!(say([vec![], vec![]], ["", ""]), None);
        assert_eq!(say([vec![1], vec![]], ["", "  "]), None);
        assert_eq!(say([vec![1], vec![1, 0]], ["", "more"]), Some(vec![pick(&[1], ""), pick(&[0, 1], "more")]));
        assert_eq!(say([vec![1], vec![0]], ["neither", ""]), Some(vec![pick(&[], "neither"), pick(&[0], "")]));
        assert_eq!(say([vec![2], vec![0]], ["", ""]), None, "no such option");
        assert_eq!(q.answered(&[vec![0], vec![0]], &[s(""), "x".repeat(SAY_MAX + 1)]), None);
        assert!(!q.fits(&Reply::just(Choice::Answer)) && !q.fits(&Reply::just(Choice::Allow)));
        // the list's own form has no options, so there is nothing to answer with yet
        assert!(
            req(json!({"id": "q", "kind": "question", "line": "Which?", "choices": ["answer"]})).offers().is_empty()
        );
    }

    #[test]
    fn words_go_only_with_a_no() {
        let r = req(json!({"id": "q", "line": "ls", "choices": ["allow", "deny"]}));
        let say = |choice, m: &str| Reply { choice, message: Some(m.into()), answers: None };
        assert!(!Reply::just(Choice::Deny).has_text());
        assert!(say(Choice::Deny, "use git").has_text());
        assert!(say(Choice::Deny, "use git").matches_note(" use git "));
        assert!(!say(Choice::Deny, "use git").matches_note("use git status"));
        assert!(!Reply::just(Choice::Allow).matches_note("stop"));
        assert_eq!(r.with_note(Choice::Allow, "use git"), None);
        assert_eq!(r.with_note(Choice::Deny, " use git "), Some(say(Choice::Deny, "use git")));
        assert!(r.fits(&say(Choice::Deny, "use git")) && !r.fits(&say(Choice::Allow, "use git")));
        assert!(!r.fits(&say(Choice::Deny, &"x".repeat(SAY_MAX + 1))));
    }

    fn chat(more: serde_json::Value) -> Session {
        let mut s = json!({"sid": "a", "title": "One", "kind": "background", "status": "waiting", "activity": "needs",
            "active": 1791782300});
        s.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let raw = json!({"machines": [{"name": "studio", "label": "Studio", "online": true, "sessions": [s]}]});
        let snap = crate::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
        snap.sessions()[0].clone()
    }

    #[test]
    fn at_a_prompt_nothing_is_typed_unless_the_computer_is_too_old() {
        let ask = json!([{"id": "q-9", "by": "switchboard"}, {"id": "q-1", "kind": "permission", "title": "Run a command",
            "line": "ls", "choices": ["allow", "deny"]}]);
        let s = chat(json!({"asks": ask}));
        assert!(matches!(s.prompt(true), Some(Prompt::Card(r)) if r.id == "q-1" && r.offers().len() == 2));
        assert_eq!(chat(json!({})).prompt(false), None, "an older helper");
        let why = |v| match chat(v).prompt(true) {
            Some(Prompt::Terminal { why, open }) => (why, open),
            p => panic!("{p:?}"),
        };
        assert!(why(json!({"asks_why": "version"})).0.contains("older than 2.1.358"));
        let off = why(json!({"asks_why": "off"}));
        assert!(off.0.contains("off on Studio") && off.1);
        assert!(!why(json!({"asks_why": "terminal", "kind": "interactive"})).1, "somebody's own terminal");
        assert!(why(json!({"agent": "codex"})).0.contains("Codex"));
        assert!(matches!(chat(json!({"agent": "codex"})).prompt(false), Some(Prompt::Terminal { open: true, .. })));
        assert_eq!(chat(json!({"agent": "antigravity", "asks": ask})).prompt(true), None, "it has its own page");
        assert_eq!(chat(json!({"status": "idle"})).prompt(true), None, "a turn that ended with a question");
    }
}
