//! Shared instruction and rule files across computers (#222): wire types for GET /api/shared_files and
//! POST /api/shared_files/{mode,diff,apply,undo}.

use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ApiSharedMachine {
    pub name: String,
    pub label: String,
    pub online: bool,
    pub supported: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ApiSharedCopy {
    pub machine: String,
    pub label: String,
    pub online: bool,
    pub supported: bool,
    pub exists: Option<bool>,
    pub sha256: Option<String>,
    pub size: u64,
    pub mtime: Option<f64>,
    pub refused: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ApiSharedRefused {
    pub machine: String,
    pub label: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ApiSharedLastApply {
    pub batch_id: String,
    pub at: f64,
    pub source: String,
    pub targets: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ApiSharedFile {
    pub id: String,
    pub path_shown: String,
    pub agent: String,
    pub group: String,
    /// "only_here" or "shared"
    pub mode: String,
    pub source: Option<String>,
    /// "same", "different", "only_on_one", "refused", "empty", or "unknown"
    pub status: String,
    pub refused: Vec<ApiSharedRefused>,
    pub copies: Vec<ApiSharedCopy>,
    pub can_undo: bool,
    pub last_apply: Option<ApiSharedLastApply>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ApiSharedFiles {
    pub ok: bool,
    pub machines: Vec<ApiSharedMachine>,
    pub files: Vec<ApiSharedFile>,
    pub attention: std::collections::BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ApiSharedTargetDiff {
    pub machine: String,
    pub label: String,
    pub changed: bool,
    pub target_exists: bool,
    pub changed_since_share: bool,
    pub target_sha256: Option<String>,
    pub refused: Option<String>,
    pub diff: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ApiSharedDiff {
    pub ok: bool,
    pub id: String,
    pub path_shown: String,
    pub source: String,
    pub source_label: String,
    pub source_sha256: String,
    pub diffs: Vec<ApiSharedTargetDiff>,
    pub skipped_offline: Vec<ApiSharedRefused>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ApiSharedApply {
    pub ok: bool,
    pub id: String,
    pub path_shown: String,
    pub batch_id: String,
    pub written: Vec<String>,
    pub unchanged: Vec<String>,
    pub refused: Vec<ApiSharedRefused>,
    pub offline: Vec<ApiSharedRefused>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ApiSharedUndo {
    pub ok: bool,
    pub id: String,
    pub path_shown: String,
    pub restored: Vec<String>,
    pub offline: Vec<ApiSharedRefused>,
    pub errors: Vec<ApiSharedRefused>,
}

impl ApiSharedFile {
    pub fn is_shared(&self) -> bool {
        self.mode == "shared"
    }

    pub fn status_words(&self) -> &'static str {
        match self.status.as_str() {
            "same" => "Same everywhere",
            "different" => "Differs across computers",
            "only_on_one" => "Only on one computer",
            "refused" => "Some copies are protected",
            "empty" => "Not created yet",
            _ => "Can't check right now",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_shared_files_response() {
        let raw = serde_json::json!({
            "ok": true,
            "machines": [{"name": "studio", "label": "Studio", "online": true, "supported": true}],
            "files": [{
                "id": "claude:CLAUDE.md",
                "path_shown": "~/.claude/CLAUDE.md",
                "agent": "claude",
                "group": "Instructions",
                "mode": "shared",
                "source": "studio",
                "status": "different",
                "can_undo": true,
                "copies": [{"machine": "studio", "label": "Studio", "online": true, "supported": true, "exists": true, "sha256": "abc"}]
            }]
        });
        let parsed: ApiSharedFiles = serde_json::from_value(raw).unwrap();
        assert_eq!(parsed.files.len(), 1);
        assert!(parsed.files[0].is_shared());
        assert_eq!(parsed.files[0].status_words(), "Differs across computers");
        assert!(parsed.files[0].can_undo);
    }
}
