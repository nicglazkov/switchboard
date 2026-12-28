//! Get a computer ready for a project by itself (#226): wire shapes and approval rules.
//!
//! Planning (`GET /api/prep` or `POST /api/prep` with `op: "plan"`) is strictly read-only.
//! Running (`POST /api/prep` with `op: "run"`) always carries explicit `approved: true`, the exact
//! `plan_hash` reviewed by the person, and the exact `approved_commands` list shown on screen.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct PrepStep {
    pub id: String,
    pub label: String,
    pub file: String,
    pub command: Vec<String>,
    pub display: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct PrepSkipped {
    pub file: String,
    pub display: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct PrepCopySource {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub included_ignored: Vec<String>,
    pub machine: String,
    pub label: String,
    pub folder: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PrepPlan {
    #[serde(default)]
    pub ok: bool,
    #[serde(default = "default_true")]
    pub supported: bool,
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub setup_files: Vec<String>,
    #[serde(default)]
    pub steps: Vec<PrepStep>,
    #[serde(default)]
    pub skipped_commands: Vec<PrepSkipped>,
    #[serde(default)]
    pub missing_tools: Vec<String>,
    #[serde(default)]
    pub missing_keys: Vec<String>,
    #[serde(default)]
    pub missing_accounts: Vec<String>,
    #[serde(default)]
    pub plan_hash: String,
    #[serde(default)]
    pub ready: bool,
    #[serde(default)]
    pub ready_at: Option<f64>,
    #[serde(default)]
    pub needs_approval: bool,
    #[serde(default)]
    pub needs_copy_from: Option<PrepCopySource>,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub note: String,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PrepRunRequest {
    pub op: String,
    pub machine: String,
    pub folder: String,
    pub approved: bool,
    pub plan_hash: String,
    pub approved_commands: Vec<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copy_from: Option<PrepCopySource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PrepStepResult {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub display: String,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub output: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PrepRunResult {
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub ready: bool,
    #[serde(default)]
    pub ready_at: Option<f64>,
    #[serde(default)]
    pub plan_hash: String,
    #[serde(default)]
    pub results: Vec<PrepStepResult>,
    #[serde(default)]
    pub missing_keys: Vec<String>,
    #[serde(default)]
    pub missing_tools: Vec<String>,
    #[serde(default)]
    pub missing_accounts: Vec<String>,
}

impl PrepPlan {
    /// True only when there are reviewed project-scoped steps to run on this computer and it is not already ready.
    pub fn can_approve(&self) -> bool {
        self.ok
            && self.supported
            && self.scope == "project"
            && !self.ready
            && self.needs_approval
            && (!self.steps.is_empty() || self.needs_copy_from.is_some())
            && self.plan_hash.len() == 64
    }

    /// Build an explicit person-approved run request from the exact plan shown on screen,
    /// carrying `copy_from` when the project will be copied to this computer first (#226).
    pub fn approval_request(&self) -> Option<PrepRunRequest> {
        if !self.can_approve() {
            return None;
        }
        Some(PrepRunRequest {
            op: "run".into(),
            machine: self.machine.clone(),
            folder: self.folder.clone(),
            approved: true,
            plan_hash: self.plan_hash.clone(),
            approved_commands: self.steps.iter().map(|s| s.command.clone()).collect(),
            copy_from: self.needs_copy_from.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_plan(ready: bool, needs_approval: bool) -> PrepPlan {
        PrepPlan {
            ok: true,
            supported: true,
            machine: "studio".into(),
            label: "Studio".into(),
            folder: "web".into(),
            setup_files: vec!["package-lock.json".into(), ".env.example".into()],
            steps: vec![PrepStep {
                id: "npm-ci".into(),
                label: "Install Node packages (npm)".into(),
                file: "package-lock.json".into(),
                command: vec!["npm".into(), "ci".into()],
                display: "npm ci".into(),
            }],
            skipped_commands: vec![],
            missing_tools: vec![],
            missing_keys: vec!["STRIPE_KEY".into()],
            missing_accounts: vec![],
            plan_hash: "a".repeat(64),
            ready,
            ready_at: None,
            needs_approval,
            needs_copy_from: None,
            scope: "project".into(),
            note: "Nothing outside this project folder will be changed.".into(),
        }
    }

    #[test]
    fn approval_request_carries_exact_hash_and_commands() {
        let p = sample_plan(false, true);
        assert!(p.can_approve());
        let req = p.approval_request().expect("should build request");
        assert_eq!(req.op, "run");
        assert!(req.approved);
        assert_eq!(req.plan_hash, "a".repeat(64));
        assert_eq!(req.approved_commands, vec![vec!["npm".to_string(), "ci".to_string()]]);
    }

    #[test]
    fn failed_or_unscoped_plans_cannot_be_approved() {
        let mut p = sample_plan(false, true);
        p.ok = false;
        assert!(p.approval_request().is_none());
        p.ok = true;
        p.scope.clear();
        assert!(p.approval_request().is_none());
    }

    #[test]
    fn copying_without_install_commands_still_needs_approval() {
        let mut plan = sample_plan(false, true);
        plan.steps.clear();
        assert!(!plan.can_approve());
        plan.needs_copy_from = Some(PrepCopySource {
            machine: "personal".into(),
            label: "Personal".into(),
            folder: "app".into(),
            included_ignored: vec![],
        });
        assert!(plan.approval_request().unwrap().approved_commands.is_empty());
    }

    #[test]
    fn ready_plan_cannot_run_and_copy_plan_carries_copy_from() {
        let ready = sample_plan(true, false);
        assert!(!ready.can_approve());
        assert!(ready.approval_request().is_none());

        let mut needs_copy = sample_plan(false, true);
        needs_copy.needs_copy_from = Some(PrepCopySource {
            machine: "laptop".into(),
            label: "Laptop".into(),
            folder: "web".into(),
            included_ignored: vec!["auto.cache".into()],
        });
        assert!(needs_copy.can_approve());
        let req = needs_copy.approval_request().expect("copy-and-prepare should build approval request");
        assert!(req.approved);
        assert_eq!(req.copy_from.as_ref().map(|c| c.machine.as_str()), Some("laptop"));
        assert_eq!(req.copy_from.as_ref().unwrap().included_ignored, ["auto.cache"]);
        needs_copy.machine = "work".into();
        assert_ne!(needs_copy.approval_request().as_ref(), Some(&req));
        let reply: PrepRunResult = serde_json::from_str(r#"{"ok":true,"folder":"snap:s-0123456789ab"}"#).unwrap();
        assert_eq!(reply.folder, "snap:s-0123456789ab");
        assert_eq!(req.approved_commands, vec![vec!["npm".to_string(), "ci".to_string()]]);
    }

    #[test]
    fn deserializes_wire_reply_with_missing_keys_by_name_only() {
        let raw = serde_json::json!({
            "ok": true,
            "supported": true,
            "machine": "studio",
            "label": "Studio",
            "folder": "api",
            "setup_files": ["uv.lock", ".env.example"],
            "steps": [{"id": "uv-sync", "label": "Sync Python environment (uv)", "file": "uv.lock", "command": ["uv", "sync", "--frozen"], "display": "uv sync --frozen"}],
            "missing_keys": ["DATABASE_URL"],
            "plan_hash": "b".repeat(64),
            "ready": false,
            "needs_approval": true,
            "scope": "project",
            "note": "Nothing outside this project folder will be changed."
        });
        let p: PrepPlan = serde_json::from_value(raw).unwrap();
        assert_eq!(p.missing_keys, vec!["DATABASE_URL"]);
        assert!(p.can_approve());
    }
}
