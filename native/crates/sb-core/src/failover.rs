//! Carry on somewhere else when a computer goes to sleep (#227): wire shapes and state rules.
//!
//! Off by default on every computer until a person turns it on in Settings. Checkpoints are saved
//! between steps only. When a sleeping computer wakes up after a copy ran elsewhere, both copies
//! are kept and pushing/deploying stays blocked until the person chooses which copy to keep.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CheckpointSummary {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub sid: String,
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub at: f64,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub file_count: usize,
    #[serde(default)]
    pub excluded_secrets: Vec<String>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub progress: String,
    #[serde(default)]
    pub safe_to_repeat: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ForkSummary {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub orig_machine: String,
    #[serde(default)]
    pub orig_label: String,
    #[serde(default)]
    pub orig_sid: String,
    #[serde(default)]
    pub orig_folder: String,
    #[serde(default)]
    pub dst_machine: String,
    #[serde(default)]
    pub dst_label: String,
    #[serde(default)]
    pub dst_sid: String,
    #[serde(default)]
    pub dst_folder: String,
    #[serde(default)]
    pub snap_id: String,
    #[serde(default)]
    pub checkpoint_at: f64,
    #[serde(default)]
    pub created_at: f64,
    #[serde(default)]
    pub woke_at: Option<f64>,
    #[serde(default)]
    pub orig_woke: bool,
    /// "active" (sleeping computer still offline), "diverged" (woke up, both copies kept), or "resolved".
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub push_blocked_orig: bool,
    #[serde(default)]
    pub push_blocked_dst: bool,
    #[serde(default)]
    pub warning: String,
    #[serde(default)]
    pub resolution: Option<String>,
    #[serde(default)]
    pub auto: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FailoverSnapshot {
    #[serde(default)]
    pub enabled_machines: BTreeMap<String, bool>,
    #[serde(default)]
    pub safe_to_repeat: Vec<String>,
    #[serde(default)]
    pub reply_saves: Vec<String>,
    #[serde(default)]
    pub pending_saves: Vec<String>,
    #[serde(default)]
    pub large_saves: Vec<String>,
    #[serde(default)]
    pub checkpoints: Vec<CheckpointSummary>,
    #[serde(default)]
    pub forks: Vec<ForkSummary>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ForkReply {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub fork: ForkSummary,
}

impl FailoverSnapshot {
    pub fn is_enabled(&self, machine: &str) -> bool {
        self.enabled_machines.get(machine).copied().unwrap_or(false)
    }

    pub fn is_safe_to_repeat(&self, key: &str) -> bool {
        self.safe_to_repeat.iter().any(|k| k == key)
    }

    pub fn checkpoint_for(&self, key: &str) -> Option<&CheckpointSummary> {
        self.checkpoints.iter().find(|c| c.key == key)
    }

    pub fn unresolved_fork_for(&self, machine: &str, sid: &str) -> Option<&ForkSummary> {
        self.forks.iter().find(|f| {
            f.state != "resolved"
                && ((f.orig_machine == machine && f.orig_sid == sid) || (f.dst_machine == machine && f.dst_sid == sid))
        })
    }

    /// Forks where the sleeping computer woke back up and both copies are kept waiting for a choice.
    pub fn diverged_forks(&self) -> Vec<&ForkSummary> {
        self.forks.iter().filter(|f| f.state == "diverged").collect()
    }

    /// True when a chat on an offline computer has a saved checkpoint and no unresolved failover copy yet.
    pub fn can_carry_on(&self, machine: &str, sid: &str, machine_offline: bool) -> bool {
        if !machine_offline {
            return false;
        }
        let key = format!("{machine}:{sid}");
        self.checkpoint_for(&key).is_some() && self.unresolved_fork_for(machine, sid).is_none()
    }

    /// True when pushing or deploying is currently paused for this chat copy.
    pub fn push_blocked_for(&self, machine: &str, sid: &str) -> bool {
        self.forks.iter().any(|f| {
            (f.orig_machine == machine && f.orig_sid == sid && f.push_blocked_orig)
                || (f.dst_machine == machine && f.dst_sid == sid && f.push_blocked_dst)
        })
    }
}

/// Build the POST /api/failover mark_safe request body for per-chat automatic failover permission.
pub fn mark_safe_body(machine: &str, sid: &str, safe: bool) -> serde_json::Value {
    serde_json::json!({"op": "mark_safe", "machine": machine, "sid": sid, "safe": safe})
}

/// Build the POST /api/failover resolve request body, including `primary` when choosing which copy may push.
pub fn resolve_body(fork_id: &str, choice: &str, primary: Option<&str>) -> serde_json::Value {
    let mut body = serde_json::json!({"op": "resolve", "fork_id": fork_id, "choice": choice});
    if let Some(p) = primary.filter(|p| matches!(*p, "moved" | "original")) {
        body["primary"] = serde_json::json!(p);
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_and_blocks_push_on_both_copies_until_resolved() {
        let empty = FailoverSnapshot::default();
        assert!(!empty.is_enabled("laptop"));
        assert!(!empty.can_carry_on("laptop", "s1", true));

        let mut snap = FailoverSnapshot::default();
        snap.checkpoints.push(CheckpointSummary {
            key: "laptop:s1".into(),
            machine: "laptop".into(),
            sid: "s1".into(),
            folder: "app".into(),
            at: 100.0,
            ..Default::default()
        });
        assert!(!snap.can_carry_on("laptop", "s1", false));
        assert!(snap.can_carry_on("laptop", "s1", true));

        snap.forks.push(ForkSummary {
            id: "f-123456789abc".into(),
            orig_machine: "laptop".into(),
            orig_label: "Laptop".into(),
            orig_sid: "s1".into(),
            dst_machine: "studio".into(),
            dst_label: "Studio".into(),
            dst_sid: "s2".into(),
            state: "diverged".into(),
            orig_woke: true,
            push_blocked_orig: true,
            push_blocked_dst: true,
            ..Default::default()
        });
        // Already forked -> cannot carry on twice
        assert!(!snap.can_carry_on("laptop", "s1", true));
        assert_eq!(snap.diverged_forks().len(), 1);
        assert!(snap.push_blocked_for("laptop", "s1"));
        assert!(snap.push_blocked_for("studio", "s2"));

        // After resolving keep_moved, only Studio may push; Laptop stays blocked
        snap.forks[0].state = "resolved".into();
        snap.forks[0].resolution = Some("keep_moved".into());
        snap.forks[0].push_blocked_dst = false;
        assert!(snap.diverged_forks().is_empty());
        assert!(!snap.push_blocked_for("studio", "s2"));
        assert!(snap.push_blocked_for("laptop", "s1"));
    }

    #[test]
    fn resolve_body_includes_primary_for_keep_both() {
        let moved = resolve_body("fk-1", "keep_both", Some("moved"));
        assert_eq!(moved["choice"], "keep_both");
        assert_eq!(moved["primary"], "moved");

        let orig = resolve_body("fk-1", "keep_both", Some("original"));
        assert_eq!(orig["primary"], "original");

        let plain = resolve_body("fk-1", "keep_moved", None);
        assert!(plain.get("primary").is_none());
    }

    #[test]
    fn mark_safe_body_and_snapshot_track_per_chat_permission() {
        let on = mark_safe_body("laptop", "s1", true);
        assert_eq!(on, serde_json::json!({"op": "mark_safe", "machine": "laptop", "sid": "s1", "safe": true}));
        let off = mark_safe_body("laptop", "s1", false);
        assert_eq!(off["safe"], false);

        let mut snap: FailoverSnapshot =
            serde_json::from_str(r#"{"reply_saves":["laptop:s1"],"large_saves":["laptop:s1"]}"#).unwrap();
        assert_eq!(snap.reply_saves, vec!["laptop:s1"]);
        assert_eq!(snap.large_saves, snap.reply_saves);
        assert!(!snap.is_safe_to_repeat("laptop:s1"));
        snap.safe_to_repeat.push("laptop:s1".into());
        assert!(snap.is_safe_to_repeat("laptop:s1"));
    }
}
