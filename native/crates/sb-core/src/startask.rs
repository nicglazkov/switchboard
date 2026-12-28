//! What the server asks the person before a chat may start another chat, or write to one that may do more than it may
//! (#627, "Questions the server asks" in docs/specs/2026-12-24-feature-push/answering.md). No drawing here, only what
//! the card says.
//!
//! The question comes whole with the chat's row, so it shows and goes on every device with the list. Nothing here
//! picks an answer. A question without `about` (or with one that lacks a reason) isn't shown as one: there would be
//! nothing to say yes to, and the row's own line then says where to answer.

use serde::{Deserialize, Serialize};

use crate::accounts::Agent;
use crate::api::{lenient_opt, lenient_vec};

/// One of a row's `asks`, as far as this card needs it. The chat's own questions are in there too.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiQuestion {
    #[serde(default)]
    pub id: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub by: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub asked: Option<f64>,
    /// What the row's `needs` says for apps that can't show the question.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub hint: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub about: Option<ApiAbout>,
    // The chat's own question, in its short form (request.rs).
    #[serde(default, deserialize_with = "lenient_opt")]
    pub kind: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub line: Option<String>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub choices: Vec<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub more: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub cut: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub hidden: Option<bool>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub review: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ApiAbout {
    /// "start" or "tell"
    #[serde(rename = "do", default)]
    pub what: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub agent: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub model: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub on: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub folder: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub task: Option<String>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub why: Vec<Why>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub yes: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub no: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub lasts: Option<bool>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub also: Vec<String>,
}

/// A reason, and what it lists: the rules that don't go along.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Why {
    pub text: String,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub items: Vec<String>,
}

/// This many of a reason's items show before "Show all".
pub const SHOWN: usize = 3;

impl Why {
    /// The items that show, and how many are folded. One left over is shown: its own line is no longer than "Show all".
    pub fn shown(&self, all: bool) -> (&[String], usize) {
        if all || self.items.len() <= SHOWN + 1 {
            (&self.items, 0)
        } else {
            (&self.items[..SHOWN], self.items.len() - SHOWN)
        }
    }
}

/// How an answer stands, from the click until the question is gone from the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sent {
    Going,
    /// The server has it.
    Done,
    /// It may have arrived. The same answer again counts once.
    Unsure,
    Refused(String),
}

/// One question, ready to draw.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StartAsk {
    pub id: String,
    /// It's about a message to a chat that is there already.
    pub tell: bool,
    pub agent: String,
    pub model: Option<String>,
    pub on: String,
    pub folder: String,
    pub name: Option<String>,
    pub task: Option<String>,
    pub why: Vec<Why>,
    pub yes: String,
    pub no: String,
    pub lasts: bool,
    pub also: Vec<String>,
    /// When it was asked, by this computer's clock (0: not known).
    pub asked: f64,
}

fn text(v: Option<&str>) -> Option<String> {
    v.map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|s| !s.is_empty())
}

impl StartAsk {
    /// `offset`: this computer's clock less the server's.
    pub fn from_api(q: &ApiQuestion, offset: f64) -> Option<StartAsk> {
        let a = q.about.as_ref().filter(|_| q.by.as_deref() == Some("switchboard") && !q.id.is_empty())?;
        let tell = match a.what.as_str() {
            "start" => false,
            "tell" => true,
            _ => return None,
        };
        if a.why.is_empty() || a.why.iter().any(|w| w.text.trim().is_empty()) {
            return None;
        }
        let word = |v: &Option<String>, other: &str| text(v.as_deref()).unwrap_or_else(|| other.to_string());
        let lasts = a.lasts.unwrap_or(true);
        Some(StartAsk {
            id: q.id.clone(),
            tell,
            agent: word(&a.agent, "claude"),
            model: text(a.model.as_deref()),
            on: word(&a.on, "another computer"),
            folder: a.folder.clone().unwrap_or_default().trim().to_string(),
            name: text(a.name.as_deref()),
            task: text(a.task.as_deref()),
            why: a.why.clone(),
            yes: word(
                &a.yes,
                if tell {
                    "Allow message"
                } else if lasts {
                    "Allow matching sub-chats"
                } else {
                    "Allow sub-chat"
                },
            ),
            no: word(
                &a.no,
                if tell {
                    "Don't send"
                } else if lasts {
                    "Decline matching sub-chats"
                } else {
                    "Don't start sub-chat"
                },
            ),
            lasts,
            also: a.also.iter().filter_map(|n| text(Some(n))).collect(),
            asked: q.asked.filter(|t| *t > 0.0).map(|t| t + offset).unwrap_or(0.0),
        })
    }

    pub fn agent(&self) -> Agent {
        Agent::parse(Some(&self.agent))
    }

    fn agent_word(&self) -> &'static str {
        match self.agent() {
            Agent::Codex => "Codex",
            a => a.name(),
        }
    }

    /// "Wants to start a sub-chat with Codex", under the name of the chat that wants it.
    pub fn title(&self) -> String {
        if self.tell {
            return match &self.name {
                Some(n) => format!("Wants to send a message to “{n}”"),
                None => "Wants to send a message to another chat".into(),
            };
        }
        format!("Wants to start a sub-chat with {}", self.agent_word())
    }

    /// "GPT-5.5", or "Default model". None for a message: that chat has its model.
    pub fn model_line(&self) -> Option<String> {
        match &self.model {
            Some(m) if m.to_lowercase().starts_with("gpt-") => Some(format!("GPT-{}", &m[4..])),
            Some(m) => Some(crate::actions::model_word(m)),
            None if self.tell => None,
            None => Some("Default model".into()),
        }
    }

    /// "work/site on Tower"
    pub fn place(&self) -> String {
        let f = if self.folder.is_empty() { "Default chat folder" } else { &self.folder };
        format!("{f} on {}", self.on)
    }

    /// How long the answer counts.
    pub fn counts(&self) -> String {
        if self.lasts {
            format!(
                "Switchboard will remember your answer for this chat's requests to start {} sub-chats with the same rules and folder. If those change, it will ask again.",
                self.agent_word()
            )
        } else {
            "Your answer applies only to this message.".into()
        }
    }

    /// The other chats the same answer is for.
    pub fn others(&self) -> Option<String> {
        let names: Vec<String> = self.also.iter().map(|n| format!("“{n}”")).collect();
        let (last, rest) = names.split_last()?;
        let list = if rest.is_empty() { last.clone() } else { format!("{} and {last}", rest.join(", ")) };
        Some(format!("Your answer also applies to {list}."))
    }

    /// All of it in one go, for a screen reader.
    pub fn say(&self) -> String {
        let mut v = vec![format!("{}.", self.title())];
        v.extend(self.task.as_ref().map(|t| format!("{}: {t}", if self.tell { "Message" } else { "Task" })));
        v.extend(self.model_line().map(|m| format!("Model: {m}.")));
        v.push(format!("Folder: {}.", self.place()));
        for w in &self.why {
            v.push(w.text.clone());
            v.extend(w.items.iter().map(|i| format!("{i}.")));
        }
        v.extend(self.others());
        v.push(self.counts());
        v.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> serde_json::Value {
        serde_json::json!({"id": "q-1", "by": "switchboard", "asked": 100.0, "kind": "question", "more": true,
            "hint": "Wants to start a Codex chat. To answer, open the newest Switchboard app on a computer.",
            "about": {"do": "start", "agent": "codex", "model": "gpt-5.5", "machine": "tower", "on": "Tower",
                "folder": "work/site", "name": "Review the diff", "task": "Review the diff.", "lasts": true, "also": [],
                "yes": "Start it anyway", "no": "Don't start",
                "why": [{"text": "This chat has rules that Codex won't follow:", "items": ["Bash(git push:*)", "Read(.env)"]},
                        {"text": "It would work in work/site on Tower, outside this chat's folder.", "items": []}]}})
    }

    fn ask(v: serde_json::Value) -> Option<StartAsk> {
        StartAsk::from_api(&serde_json::from_value(v).unwrap(), 5.0)
    }

    #[test]
    fn says_who_what_where_and_how_long() {
        let a = ask(row()).unwrap();
        assert_eq!(a.title(), "Wants to start a sub-chat with Codex");
        assert_eq!((a.model_line().as_deref(), a.place().as_str()), (Some("GPT-5.5"), "work/site on Tower"));
        assert_eq!((a.asked, a.lasts), (105.0, true));
        assert!(a.say().contains("Bash(git push:*)") && a.say().contains(&a.counts()));
        let mut v = row();
        v["about"]["agent"] = "antigravity".into();
        v["about"]["model"] = serde_json::Value::Null;
        v["about"]["folder"] = "".into();
        v["about"]["also"] = serde_json::json!(["One", "Two", "Three"]);
        let a = ask(v).unwrap();
        assert_eq!(a.title(), "Wants to start a sub-chat with Antigravity");
        assert_eq!(a.model_line().as_deref(), Some("Default model"));
        assert_eq!(a.place(), "Default chat folder on Tower");
        assert_eq!(a.others().unwrap(), "Your answer also applies to “One”, “Two” and “Three”.");
    }

    #[test]
    fn a_message_counts_once() {
        let mut v = row();
        v["about"]["do"] = "tell".into();
        v["about"]["lasts"] = false.into();
        v["about"]["model"] = serde_json::Value::Null;
        let a = ask(v).unwrap();
        assert_eq!(a.title(), "Wants to send a message to “Review the diff”");
        assert_eq!((a.model_line(), a.counts().as_str()), (None, "Your answer applies only to this message."));
    }

    #[test]
    fn nothing_to_agree_to_is_no_question() {
        for (k, x) in [("why", serde_json::json!([])), ("do", "burn".into())] {
            let mut v = row();
            v["about"][k] = x;
            assert_eq!(ask(v), None, "{k}");
        }
        let mut own = row(); // one of the chat's own
        own["by"] = serde_json::Value::Null;
        assert_eq!(ask(own), None);
        let mut old = row();
        old.as_object_mut().unwrap().remove("about");
        assert_eq!(ask(old), None);
    }

    #[test]
    fn a_long_list_folds_and_never_for_one_line() {
        let w = |n: usize| Why { text: "x".into(), items: (0..n).map(|i| i.to_string()).collect() };
        assert_eq!((w(4).shown(false).0.len(), w(4).shown(false).1), (4, 0));
        assert_eq!((w(9).shown(false).0.len(), w(9).shown(false).1), (3, 6));
        assert_eq!(w(9).shown(true).1, 0);
    }
}
