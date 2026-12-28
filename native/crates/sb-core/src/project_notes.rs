//! Read-only project notes from other computers (#223): wire types for GET /api/project_notes.

use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ApiProjectNote {
    pub note_id: Option<String>,
    pub scope: Option<String>,
    pub machine: String,
    pub label: String,
    pub agent: String,
    pub agent_label: String,
    pub name: String,
    pub title: String,
    pub text: Option<String>,
    pub conflicts: Vec<ApiNoteVersion>,
    pub local_text: Option<String>,
    pub local_truncated: bool,
    pub truncated: bool,
    pub mtime: Option<f64>,
    pub refused: Option<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ApiNoteVersion {
    pub note_id: String,
    pub label: String,
    pub text: String,
    pub saved: bool,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ApiProjectNoteSkip {
    pub machine: String,
    pub label: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct ApiProjectNotes {
    pub revision: Option<String>,
    #[serde(deserialize_with = "confirmed")]
    pub ok: bool,
    #[serde(default)]
    pub project: String,
    pub notes: Vec<ApiProjectNote>,
    #[serde(default)]
    pub offline: Vec<ApiProjectNoteSkip>,
    #[serde(default)]
    pub unsupported: Vec<ApiProjectNoteSkip>,
}

fn confirmed<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    if bool::deserialize(d)? { Ok(true) } else { Err(serde::de::Error::custom("Could not confirm the notes.")) }
}

impl ApiProjectNotes {
    pub fn incomplete(&self) -> bool {
        !self.offline.is_empty() || !self.unsupported.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_notes_are_not_an_empty_list() {
        let parse = |raw: &str| serde_json::from_str::<ApiProjectNotes>(raw);
        assert!(parse(r#"{"ok":true}"#).is_err());
        assert!(parse(r#"{"ok":false,"notes":[]}"#).is_err());
        assert!(!parse(r#"{"ok":true,"notes":[]}"#).unwrap().incomplete());
        assert!(parse(r#"{"ok":true,"notes":[],"unsupported":[{}]}"#).unwrap().incomplete());
    }

    #[test]
    fn keeps_the_reviewed_pair_and_revision() {
        let notes: ApiProjectNotes = serde_json::from_value(serde_json::json!({
            "ok": true, "revision": "r1",
            "notes": [{"note_id": "a", "text": "first", "conflicts": [
                {"note_id": "b", "label": "Desk", "text": "second", "saved": true}
            ]}]
        }))
        .unwrap();
        let first = &notes.notes[0];
        let other = &first.conflicts[0];
        assert_eq!(notes.revision.as_deref(), Some("r1"));
        assert_eq!(first.note_id.as_deref(), Some("a"));
        assert_eq!(first.text.as_deref(), Some("first"));
        assert_eq!(other.note_id, "b");
        assert_eq!(other.text, "second");
        assert!(other.saved);
    }

    #[test]
    fn parses_project_notes_response() {
        let raw = serde_json::json!({
            "ok": true,
            "project": "switchboard",
            "notes": [{
                "machine": "laptop",
                "label": "Laptop",
                "agent": "claude",
                "agent_label": "Claude Code",
                "name": "MEMORY.md",
                "title": "Build notes",
                "text": "# Build notes\nUse cargo --locked.\n",
                "truncated": false,
                "mtime": 1700000000.0
            }],
            "offline": [{"machine": "tower", "label": "Tower", "reason": "Offline"}],
            "unsupported": []
        });
        let parsed: ApiProjectNotes = serde_json::from_value(raw).unwrap();
        assert_eq!(parsed.project, "switchboard");
        assert_eq!(parsed.notes.len(), 1);
        assert_eq!(parsed.notes[0].label, "Laptop");
        assert_eq!(parsed.notes[0].agent_label, "Claude Code");
        assert_eq!(parsed.offline.len(), 1);
    }
}
