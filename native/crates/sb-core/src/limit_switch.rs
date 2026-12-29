//! Switch account at a plan limit (#167).
//!
//! Offers the person's other accounts on the chat's computer with their current limits, reset times,
//! what comes along, what stays behind, and the estimated move cost. Only switches after explicit
//! user confirmation (`confirmed: true`); never automatic.

use serde::{Deserialize, Serialize};

use crate::accounts::{self, Agent, DEFAULT_ID};
use crate::api::{lenient_f64, lenient_opt};
use crate::fmt;
use crate::handover::{self, FEATURE};
use crate::model::{Session, Snapshot};

/// One candidate account the person can confirm switching to.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub auth: String,
    #[serde(default)]
    pub same_provider: bool,
    #[serde(default)]
    pub metered: bool,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub five_pct: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub five_reset: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub week_pct: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub week_reset: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub credits: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub plan_used: Option<f64>,
    #[serde(default, deserialize_with = "lenient_f64")]
    pub plan_reset: Option<f64>,
    #[serde(default)]
    pub at_limit: bool,
    #[serde(default)]
    pub available: bool,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub why: Option<String>,
    #[serde(default)]
    pub cost_note: String,
}

/// GET /api/limit-switch?machine=...&sid=...
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Options {
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub sid: String,
    #[serde(default)]
    pub current_agent: String,
    #[serde(default)]
    pub current_account: String,
    #[serde(default)]
    pub can_switch: bool,
    #[serde(default)]
    pub at_limit: bool,
    #[serde(deserialize_with = "candidate_rows")]
    pub candidates: Vec<Candidate>,
}

fn candidate_rows<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Candidate>, D::Error> {
    let items = Vec::<serde_json::Value>::deserialize(d)?;
    let empty = items.is_empty();
    let rows: Vec<_> = items
        .into_iter()
        .filter_map(|item| serde_json::from_value::<Candidate>(item).ok())
        .filter(|c| !c.id.trim().is_empty() && !c.agent.trim().is_empty())
        .collect();
    if !empty && rows.is_empty() {
        return Err(serde::de::Error::custom("Could not read the account list."));
    }
    Ok(rows)
}

/// POST /api/limit-switch {op: "confirm", confirmed: true, ...}
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConfirmRequest {
    pub op: &'static str,
    pub confirmed: bool,
    pub machine: String,
    pub sid: String,
    pub agent: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub say: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub trust: bool,
}

impl ConfirmRequest {
    pub fn confirmed(machine: String, sid: String, agent: String, account: Option<String>, say: String) -> Self {
        Self { op: "confirm", confirmed: true, machine, sid, agent, account, say, note: None, mode: None, trust: false }
    }
}

fn limit_hit_now(pct: Option<f64>, reset: Option<f64>, now: f64) -> bool {
    pct.is_some_and(|p| p >= 100.0) && reset.is_none_or(|r| r > now)
}

/// Whether the chat's limit card should show a "Switch account..." button.
pub fn can_offer(snap: &Snapshot, s: &Session, now: f64) -> bool {
    s.at_limit.is_some()
        && snap.machine(&s.machine).is_some_and(|m| m.features.iter().any(|f| f == FEATURE))
        && !candidates_from_snapshot(snap, s, now).is_empty()
}

/// Builds the other-account list immediately from the current snapshot (same sorting and rules as the server).
pub fn candidates_from_snapshot(snap: &Snapshot, s: &Session, now: f64) -> Vec<Candidate> {
    let Some(m) = snap.machine(&s.machine) else { return Vec::new() };
    let was = s.agent.as_deref().unwrap_or("claude");
    let mine = s.account.as_deref().unwrap_or(DEFAULT_ID);
    let mut out = Vec::new();
    for a in &m.accounts {
        let aid = if a.id.is_empty() { DEFAULT_ID } else { a.id.as_str() };
        let agent = a.agent.as_deref().unwrap_or("claude");
        if agent == was && aid == mine {
            continue;
        }
        let metered = a.metered == Some(true);
        let (five_pct, five_reset, week_pct, week_reset) = if metered {
            (None, None, None, None)
        } else if aid == DEFAULT_ID {
            (snap.plan.five_hour, snap.plan.five_hour_reset, snap.plan.week, snap.plan.week_reset)
        } else {
            let l = a.limits.as_ref();
            (
                l.and_then(|l| l.five_hour),
                l.and_then(|l| l.five_hour_reset),
                l.and_then(|l| l.seven_day),
                l.and_then(|l| l.seven_day_reset),
            )
        };
        let credits = a.balance.as_ref().and_then(|b| b.credits);
        let at_limit =
            !metered && (limit_hit_now(five_pct, five_reset, now) || limit_hit_now(week_pct, week_reset, now));
        let why = if a.installed == Some(false) {
            Some("Not installed on this computer.".into())
        } else if a.signed_in == Some(false) || a.method.as_deref() == Some("none") {
            Some("Signed out on this computer.".into())
        } else if a.key_ok == Some(false) {
            Some("API key was rejected.".into())
        } else if a.auth.as_deref() == Some("api_key") && a.has_key == Some(false) {
            Some("No API key saved.".into())
        } else if at_limit {
            Some("This account is also at its limit right now.".into())
        } else {
            None
        };
        let same_provider = agent == was;
        let cost_note = if metered {
            "Starts a new chat. Uses API credits."
        } else if same_provider {
            "Starts a new chat on this account. Uses this plan's tokens."
        } else {
            "Hands the chat over to another agent. Uses this plan's tokens."
        };
        out.push(Candidate {
            id: aid.to_string(),
            name: if a.name.is_empty() {
                if aid == DEFAULT_ID { "Default".into() } else { aid.to_string() }
            } else {
                a.name.clone()
            },
            agent: agent.to_string(),
            auth: a.auth.clone().unwrap_or_else(|| if metered { "api_key".into() } else { "plan".into() }),
            same_provider,
            metered,
            five_pct,
            five_reset,
            week_pct,
            week_reset,
            credits,
            plan_used: a.balance.as_ref().and_then(|b| b.plan_used),
            plan_reset: a.balance.as_ref().and_then(|b| b.plan_reset),
            at_limit,
            available: why.is_none(),
            why,
            cost_note: cost_note.into(),
        });
    }
    out.sort_by(|a, b| {
        (!a.available)
            .cmp(&(!b.available))
            .then_with(|| (!a.same_provider).cmp(&(!b.same_provider)))
            .then_with(|| {
                a.week_pct
                    .unwrap_or(999.0)
                    .partial_cmp(&b.week_pct.unwrap_or(999.0))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| {
                a.five_pct
                    .unwrap_or(999.0)
                    .partial_cmp(&b.five_pct.unwrap_or(999.0))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

fn used(p: f64) -> i64 {
    if p < 100. { (p.round() as i64).min(99) } else { 100 }
}

/// Readable limits + reset times for one candidate account.
pub fn limits_line(c: &Candidate, now: f64) -> String {
    if c.metered {
        return match c.credits {
            Some(dollars) => format!("${dollars:.2} credits left"),
            None => "API credits".into(),
        };
    }
    let mut parts = Vec::new();
    if let Some(p) = c.five_pct.filter(|_| c.five_reset.is_none_or(|r| r > now)) {
        let mut s = format!("5h {}%", used(p));
        if let Some(r) = c.five_reset.filter(|r| *r > now) {
            s.push_str(&format!(" (resets in {})", fmt::until(r - now)));
        }
        parts.push(s);
    }
    if let Some(p) = c.week_pct.filter(|_| c.week_reset.is_none_or(|r| r > now)) {
        let mut s = format!("Week {}%", used(p));
        if let Some(r) = c.week_reset.filter(|r| *r > now) {
            s.push_str(&format!(" (resets {})", fmt::when_exact(r, now)));
        }
        parts.push(s);
    }
    if let Some(p) = c.plan_used.filter(|_| parts.is_empty() && c.plan_reset.is_none_or(|r| r > now)) {
        let mut line = format!("Plan {}%", used(p));
        if let Some(reset) = c.plan_reset {
            line.push_str(&format!(" (resets {})", fmt::when_exact(reset, now)));
        }
        return line;
    }
    if parts.is_empty() { "Limits not reported yet".into() } else { parts.join(" · ") }
}

/// Human-readable provider name for a candidate.
pub fn agent_name(agent: &str) -> &'static str {
    accounts::Agent::known(Some(agent)).map(Agent::name).unwrap_or("Agent")
}

/// Exact preview line describing what reading the transcript costs on the target account.
pub fn cost_line(preview: &handover::Preview, c: &Candidate) -> String {
    preview.line(&c.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_explicit_empty_list_confirms_no_accounts() {
        let parse = serde_json::from_str::<Options>;
        assert!(parse("{}").is_err());
        assert!(parse(r#"{"candidates":null}"#).is_err());
        assert!(parse(r#"{"candidates":[null,{}]}"#).is_err());
        assert!(parse(r#"{"candidates":[]}"#).unwrap().candidates.is_empty());
        let mixed = parse(r#"{"candidates":[false,{"agent":"codex","id":"work"}]}"#).unwrap();
        assert_eq!(mixed.candidates.len(), 1);
        assert_eq!(mixed.candidates[0].id, "work");
    }

    fn snap_with_accounts(now: f64) -> Snapshot {
        let raw = serde_json::json!({
            "now": now,
            "summary": {"five_hour": 100.0, "five_hour_reset": now + 3600.0, "seven_day": 85.0},
            "machines": [{
                "name": "studio",
                "label": "Studio",
                "online": true,
                "features": ["handover", "accounts"],
                "accounts": [
                    {"id": "default", "name": "Personal", "agent": "claude", "signed_in": true},
                    {"id": "out", "method": "none", "name": "Other"},
                    {"id": "work", "name": "Work", "agent": "claude", "signed_in": true,
                     "limits": {"five_hour": 18.0, "five_hour_reset": now + 7200.0, "seven_day": 30.0, "seven_day_reset": now + 172800.0}},
                    {"id": "backup", "name": "Backup", "agent": "claude", "signed_in": true,
                     "limits": {"five_hour": 100.0, "five_hour_reset": now + 1800.0, "seven_day": 40.0}},
                    {"id": "silk", "name": "Silk", "agent": "claude", "metered": true, "signed_in": true, "has_key": true,
                     "balance": {"credits": 12.5}},
                    {"id": "codex-1", "name": "Codex", "agent": "codex", "signed_in": true,
                     "limits": {"five_hour": 10.0, "seven_day": 20.0}}
                ],
                "sessions": [{
                    "sid": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
                    "title": "Refactor API",
                    "kind": "background",
                    "status": "idle",
                    "agent": "claude",
                    "account": "default",
                    "active": now - 60.0,
                    "at_limit": {"window": "five", "at": now + 3600.0}
                }]
            }]
        });
        crate::model::normalize(&serde_json::from_value(raw).unwrap(), now)
    }

    #[test]
    fn candidates_exclude_current_sort_available_first_and_format_limits() {
        let now = 1_790_000_000.0;
        let snap = snap_with_accounts(now);
        let s = snap.session("studio:aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa").unwrap();
        assert!(can_offer(&snap, s, now));

        let cands = candidates_from_snapshot(&snap, s, now);
        assert!(!cands.iter().any(|c| c.id == "default"));
        assert!(!cands.iter().find(|c| c.id == "out").unwrap().available);
        assert_eq!(cands[0].id, "work");
        assert!(cands[0].available);
        assert!(limits_line(&cands[0], now).contains("5h 18%"));
        assert!(limits_line(&cands[0], now).contains("Week 30%"));

        let silk = cands.iter().find(|c| c.id == "silk").unwrap();
        assert!(silk.available);
        assert_eq!(limits_line(silk, now), "$12.50 credits left");

        let backup = cands.iter().find(|c| c.id == "backup").unwrap();
        assert!(!backup.available);
        assert!(backup.at_limit);
    }

    #[test]
    fn expired_windows_drop_out_of_the_switch_preview() {
        let mut c =
            Candidate { five_pct: Some(100.0), five_reset: Some(50.0), week_pct: Some(40.0), ..Default::default() };
        assert_eq!(limits_line(&c, 50.0), "Week 40%");
        c.week_reset = Some(51.0);
        assert_eq!(limits_line(&c, 52.0), "Limits not reported yet");
    }

    #[test]
    fn plan_only_candidate_includes_reset_until_it_expires() {
        let c: Candidate = serde_json::from_str(r#"{"plan_used":99.6,"plan_reset":1790007200}"#).unwrap();
        assert!(limits_line(&c, 1790000000.).starts_with("Plan 99% (resets "));
        assert_eq!(limits_line(&c, 1790007200.), "Limits not reported yet");
    }

    #[test]
    fn only_a_full_window_shows_full() {
        assert_eq!([99.6, 99.96, 100.].map(used), [99, 99, 100]);
    }

    #[test]
    fn confirm_request_always_carries_explicit_confirmed_true() {
        let req = ConfirmRequest::confirmed(
            "studio".into(),
            "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa".into(),
            "claude".into(),
            Some("work".into()),
            "Carry on where you left off.".into(),
        );
        let val = serde_json::to_value(&req).unwrap();
        assert_eq!(val["op"], "confirm");
        assert_eq!(val["confirmed"], true);
        assert_eq!(val["account"], "work");
    }
}
