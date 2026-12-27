//! Activity history (#171): one quiet, synced list of what happened across all chats.

use serde::{Deserialize, Serialize};

use crate::api::{lenient_f64, lenient_opt, lenient_vec};

/// One entry in the cross-device activity feed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ActivityItem {
    #[serde(default)]
    pub id: String,
    /// ask | finished | done | failed | limit | sent
    #[serde(default)]
    pub kind: String,
    /// ok | info | bad
    #[serde(default)]
    pub tone: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub text: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub machine: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub label: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub sid: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub url: Option<String>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub at: Option<f64>,
    #[serde(default)]
    pub read: bool,
}

impl ActivityItem {
    /// Key of the chat this entry opens ("machine:sid"), when it belongs to one.
    pub fn chat_key(&self) -> Option<String> {
        let m = self.machine.as_deref().filter(|s| !s.is_empty())?;
        let s = self.sid.as_deref().filter(|s| !s.is_empty())?;
        Some(format!("{m}:{s}"))
    }

    /// Plain-English label for the kind of event.
    pub fn kind_label(&self) -> &'static str {
        match self.kind.as_str() {
            "ask" => "Question",
            "finished" => "Finished",
            "done" => "Done",
            "failed" => "Failed",
            "limit" => "Limit",
            "sent" => "Sent task",
            _ => "Activity",
        }
    }
}

/// Synced activity summary carried in GET /api/sessions and GET/POST /api/activity.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ActivityFeed {
    #[serde(default)]
    pub unread: usize,
    #[serde(default)]
    pub keep_days: u32,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub items: Vec<ActivityItem>,
}

impl ActivityFeed {
    /// Recomputes unread count from local items after an optimistic update.
    pub fn recount(&mut self) {
        self.unread = self.items.iter().filter(|it| !it.read).count();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_feed_deserializes_and_builds_chat_keys() {
        let raw = serde_json::json!({
            "unread": 1,
            "keep_days": 14,
            "items": [
                {
                    "id": "act-000000000001",
                    "kind": "ask",
                    "tone": "info",
                    "title": "Fix build",
                    "text": "Run tests?",
                    "machine": "studio",
                    "label": "Studio",
                    "sid": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
                    "at": 1790000000.0,
                    "read": false
                },
                {
                    "id": "act-000000000002",
                    "kind": "limit",
                    "tone": "bad",
                    "title": "Hard limit hit",
                    "text": "Stopped 1 chat.",
                    "at": 1789999000.0,
                    "read": true
                }
            ]
        });
        let mut feed: ActivityFeed = serde_json::from_value(raw).unwrap();
        assert_eq!(feed.unread, 1);
        assert_eq!(feed.keep_days, 14);
        assert_eq!(feed.items.len(), 2);
        assert_eq!(feed.items[0].chat_key().as_deref(), Some("studio:aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"));
        assert_eq!(feed.items[0].kind_label(), "Question");
        assert_eq!(feed.items[1].chat_key(), None);
        assert_eq!(feed.items[1].kind_label(), "Limit");

        feed.items[0].read = true;
        feed.recount();
        assert_eq!(feed.unread, 0);
    }

    #[test]
    fn older_server_without_activity_defaults_empty() {
        let raw = serde_json::json!({"now": 1790000000, "machines": []});
        let snap = crate::model::normalize(&serde_json::from_value(raw).unwrap(), 1790000000.);
        assert_eq!(snap.activity.unread, 0);
        assert!(snap.activity.items.is_empty());
    }
}
