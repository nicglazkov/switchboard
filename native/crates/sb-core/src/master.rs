//! Master job summaries travel with the board. Reports are read only on demand.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub id: String,
    pub title: String,
    pub state: String,
    pub workers_total: usize,
    pub workers_done: usize,
    pub master: Chat,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Chat {
    pub machine: Option<String>,
    pub sid: Option<String>,
}

impl Chat {
    pub fn matches(&self, key: &str) -> bool {
        key.split_once(':').is_some_and(|(m, s)| self.machine.as_deref() == Some(m) && self.sid.as_deref() == Some(s))
    }

    pub fn key(&self) -> Option<String> {
        let (m, s) = (self.machine.as_deref()?, self.sid.as_deref()?);
        (!m.is_empty() && !s.is_empty() && !m.contains(':') && !s.contains(':')).then(|| format!("{m}:{s}"))
    }
}

pub fn valid(id: &str) -> bool {
    id.len() == 14 && id.starts_with("m-") && id[2..].bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn text<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or("").trim()
}

pub fn rows<'a>(job: &'a Value, key: &str) -> &'a [Value] {
    job[key].as_array().map(Vec::as_slice).unwrap_or_default()
}

pub fn reason(w: &Value) -> String {
    let state = text(w, "state");
    let message = [text(w, "error"), text(&w["question"], "text"), text(&w["check"], "reason"), text(w, "note")]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or(match state {
            "asked" => "Open the chat to answer.",
            "failed" => "The worker failed. Check the chat.",
            "conflict" => "Resolve the merge conflict.",
            "queued" => "Waiting for a place to start.",
            _ => "",
        });
    message.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub const GROUPS: [&str; 6] = ["Needs attention", "Working", "Merging", "Starting", "Queued", "Finished"];

pub fn groups(job: &Value, offline: impl Fn(&str) -> bool) -> [Vec<&Value>; 6] {
    let mut groups: [Vec<&Value>; 6] = Default::default();
    for w in rows(job, "workers") {
        let i = match text(w, "state") {
            _ if !text(w, "error").is_empty() => 0,
            "working" | "starting" | "merging" if offline(text(w, "machine")) => 0,
            "done" if w["check"]["status"] == "checking" => 1,
            "done" if !w["check"].is_null() && w["check"]["status"] != "passed" => 0,
            "working" => 1,
            "merging" => 2,
            "starting" => 3,
            "queued" => 4,
            "done" | "merged" | "stopped" => 5,
            _ => 0,
        };
        groups[i].push(w);
    }
    groups
}

pub fn limit_body(old: &Value, input: Option<&str>) -> Result<Value, &'static str> {
    let mut next = old.as_object().ok_or("Reload the job to see its limits.")?.clone();
    if let Some(input) = input {
        let n = input.trim().parse::<u64>().ok().filter(|n| *n > 0).ok_or("Enter a whole number above zero.")?;
        next.insert("max_workers".into(), n.into());
    } else {
        next.remove("max_workers");
    }
    Ok(json!({"limits": next, "expected_limits": old}))
}

pub const JOB_LIMITS: [(&str, &str); 5] = [
    ("batch_size", "Workers per batch"),
    ("usage_tokens", "Token limit"),
    ("time_s", "Time limit in seconds"),
    ("min_free_mem_mb", "Minimum free memory in MB"),
    ("min_free_disk_mb", "Minimum free disk space in MB"),
];

pub fn job_plan(
    goal: &str,
    folder: &str,
    branch: &str,
    tasks: &str,
    concurrent: &str,
    total: &str,
    extra: [&str; 5],
) -> Result<Value, &'static str> {
    let (goal, folder, branch) = (goal.trim(), folder.trim(), branch.trim());
    if goal.is_empty() || folder.is_empty() || branch.is_empty() || branch.eq_ignore_ascii_case("main") {
        return Err("Enter a goal, a project folder and an integration branch other than main.");
    }
    let mut limits = json!({});
    let additional = JOB_LIMITS.into_iter().zip(extra).map(|((key, _), value)| (key, value));
    for (key, value) in [("max_workers", concurrent), ("total_workers", total)].into_iter().chain(additional) {
        if !value.trim().is_empty() {
            let n = value.trim().parse::<u64>().ok().filter(|n| *n > 0).ok_or("Enter a whole number above zero.")?;
            limits[key] = n.into();
        }
    }
    let tasks: Vec<_> = tasks.split(',').map(str::trim).filter(|t| !t.is_empty()).collect();
    if tasks.iter().any(|t| t.chars().count() > 200) {
        return Err("Keep each task under 201 characters.");
    }
    Ok(json!({"goal":goal,"folder":folder,"base_branch":branch,"limits":limits,
              "tasks":tasks,"fixed_plan":!tasks.is_empty(),"request_id":crate::talk::new_id()}))
}

pub fn issue_pick(repo: &str, selection: &str, label: bool, comments: bool) -> Result<Value, &'static str> {
    let mut body = json!({"action":"issues", "github":repo.trim(), "comments":comments});
    if selection.trim().is_empty() {
        return Err("Enter a label or issue numbers.");
    }
    if label {
        body["label"] = selection.trim().into();
    } else {
        let numbers = selection
            .split(',')
            .map(|n| n.trim().parse::<u64>().ok().filter(|n| *n > 0))
            .collect::<Option<Vec<_>>>()
            .ok_or("Separate issue numbers with commas.")?;
        body["numbers"] = json!(numbers);
    }
    Ok(body)
}

pub fn picture_text(bytes: &[u8]) -> Option<String> {
    use base64::Engine;
    if bytes.len() > 192_000 || bytes.len() < 33 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    for n in [16, 20] {
        if !(1..=4096).contains(&u32::from_be_bytes(bytes[n..n + 4].try_into().ok()?)) {
            return None;
        }
    }
    Some(base64::engine::general_purpose::STANDARD.encode(bytes))
}

pub fn picture_bytes(encoded: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    if encoded.len() > 256_000 {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).ok()?;
    picture_text(&bytes)?;
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_has_no_implicit_limits_and_freezes_named_tasks() {
        let plain = job_plan("Goal", "repo", "stage", "", "", "", [""; 5]).unwrap();
        assert_eq!(plain["limits"], json!({}));
        let plan = job_plan("Goal", "repo", "stage", "One, Two", "2", "10", [""; 5]).unwrap();
        assert_eq!(plan["tasks"], json!(["One", "Two"]));
        assert_eq!(plan["fixed_plan"], true);
        assert_eq!(plan["limits"], json!({"total_workers":10,"max_workers":2}));
        assert_ne!(plain["request_id"], plan["request_id"]);
        assert!(job_plan("Goal", "repo", "Main", "", "", "", [""; 5]).is_err());
    }

    #[test]
    fn job_budgets_are_optional_and_positive() {
        let plan = job_plan("Goal", "repo", "stage", "", "", "", ["2", "500", "90", "40", "80"]).unwrap();
        assert_eq!(
            plan["limits"],
            json!({"batch_size":2,"usage_tokens":500,"time_s":90,
            "min_free_mem_mb":40,"min_free_disk_mb":80})
        );
        assert!(job_plan("Goal", "repo", "stage", "", "", "", ["", "", "0", "", ""]).is_err());
    }

    #[test]
    fn report_pictures_are_inline_and_bounded() {
        let picture = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        assert_eq!(picture_text(&picture_bytes(picture).unwrap()).unwrap(), picture);
        assert!(picture_bytes("file:///picture").is_none());
        assert!(picture_text(&[0; 33]).is_none());
    }

    #[test]
    fn no_limit_keeps_placement_and_total() {
        let old = json!({"machines":{"work":2},"total_workers":300});
        let body = limit_body(&old, Some(" 120 ")).unwrap();
        assert_eq!(body["expected_limits"], old);
        assert_eq!(body["limits"]["max_workers"], 120);
        assert_eq!(limit_body(&body["limits"], None).unwrap()["limits"], old);
        for bad in ["", "0", "-1", "1.5"] {
            assert!(limit_body(&old, Some(bad)).is_err());
        }
    }

    #[test]
    fn all_workers_once_and_problems_first() {
        let mut workers = vec![json!({"state":"done"}); 100];
        workers[0] = json!({"state":"working"});
        workers[1] = json!({"state":"asked","question":{"text":"Which\n branch?"}});
        workers[2] = json!({"state":"merging","error":"Check the merge."});
        let job = json!({"workers":workers});
        let g = groups(&job, |_| false);
        assert_eq!(reason(g[0][0]), "Which branch?");
        assert_eq!(groups(&job, |_| true)[0].len(), 3);
        assert_eq!(g.map(|v| v.len()), [2, 1, 0, 0, 0, 97]);
    }

    #[test]
    fn summaries_come_from_the_board_without_reports() {
        let raw: crate::api::ApiSessions = serde_json::from_value(json!({
            "master_jobs": [null, {"id":"m-012345abcdef", "title":"Work", "state":"running",
                "master":{"machine":"work", "sid":"a"}, "workers_total":30, "workers_done":5}]
        }))
        .unwrap();
        let snap = crate::model::normalize(&raw, 1.);
        assert_eq!(snap.master_jobs.len(), 1);
        assert!(snap.master_jobs[0].master.matches("work:a"));
        assert!(!snap.master_jobs[0].master.matches("personal:a"));
        assert!(crate::model::Snapshot::empty().master_jobs.is_empty());
    }

    #[test]
    fn issues_require_a_deliberate_selection() {
        assert!(issue_pick("work/app", "4,other", false, false).is_err());
        let pick = issue_pick("work/app", "4, 7", false, false).unwrap();
        assert_eq!(pick["numbers"], json!([4, 7]));
        assert_eq!(pick["comments"], false);
        assert_eq!(issue_pick("work/app", "4", true, false).unwrap()["label"], "4");
    }

    #[test]
    fn job_and_chat_routes() {
        assert!(valid("m-012345abcdef"));
        assert!(!valid("m-012345/stop"));
        assert_eq!(Chat::default().key(), None);
        let chat = Chat { machine: Some("work".into()), sid: Some("a".into()) };
        assert_eq!(chat.key().as_deref(), Some("work:a"));
    }
}
