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
    pub local_text: Option<String>,
    pub local_truncated: bool,
    pub truncated: bool,
    pub mtime: Option<f64>,
    pub refused: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ApiProjectNoteSkip {
    pub machine: String,
    pub label: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ApiProjectNotes {
    pub revision: Option<String>,
    pub ok: bool,
    pub project: String,
    pub notes: Vec<ApiProjectNote>,
    pub offline: Vec<ApiProjectNoteSkip>,
    pub unsupported: Vec<ApiProjectNoteSkip>,
}

#[cfg(test)]
mod tests {
    use super::*;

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
