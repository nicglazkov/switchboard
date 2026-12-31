//! Requests still waiting for a definite answer. Only a person's click can retry one.
use super::*;
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Work {
    pub id: String,
    pub home: String,
    pub action: String,
    pub label: String,
    pub body: Value,
    at: f64,
    #[serde(skip)]
    pub active: bool,
    #[serde(skip)]
    file: Option<Arc<Vec<u8>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uploaded: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<crate::sheet::Draft>,
}

fn exact<T: serde::de::DeserializeOwned + Serialize>(body: &Value) -> Option<T> {
    let req: T = serde_json::from_value(body.clone()).ok()?;
    (serde_json::to_value(&req).ok()? == *body).then_some(req)
}

// A quick send already has feedback in the chat or sheet. Surface slow work on
// the next redraw, and an uncertain outcome immediately.
fn visible(active: bool, age: f64) -> bool {
    !active || age >= 5.0
}

fn chat_agent(action: &str, body: &Value) -> Option<Agent> {
    if matches!(action, "Start" | "Hand over" | "Switch account") {
        Agent::known(body["agent"].as_str()).filter(|a| a.is_acp())
    } else {
        None
    }
}

impl Work {
    pub fn retryable(&self, now: f64) -> bool {
        // The server ignores malformed ids and forgets completed answers after 15 minutes.
        !self.active
            && self.id.len() == 32
            && self.id.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            && self.uploaded.is_none()
            && (self.action != "Upload" || self.file.is_some())
            && !self.body.is_null()
            && (0.0..840.0).contains(&(now - self.at))
    }

    fn retry(&self, core: &Core) -> Result<Option<String>, CoreError> {
        let bad = || CoreError::Bad("Check the original request. Nothing was sent.".into());
        if !self.retryable(AppState::now()) {
            return Err(bad());
        }
        let b = &self.body;
        let job = match self.action.as_str() {
            "Rename" if b["verb"] == "rename" => {
                core.desktop_action(b, &self.id)?;
                return Ok(None);
            }
            "Stop" if b["verb"] == "stop" => return core.desktop_action(b, &self.id),
            "Schedule" => {
                let req: NewRequest = exact(&b["request"]).ok_or_else(bad)?;
                let when = &b["when"];
                if !matches!(when["kind"].as_str(), Some("on" | "at" | "reset")) {
                    return Err(bad());
                }
                core.queue_start(&req, when.clone(), &self.id)?;
                return Ok(None);
            }
            "Start" => return core.start_once(exact(b).ok_or_else(bad)?, &self.id),
            "Move" => {
                let mut req: ContinueRequest = exact(b).ok_or_else(bad)?;
                req.request_id = Some(self.id.clone());
                return core.continue_on(req);
            }
            "Switch account" => {
                let word = |k: &str| b[k].as_str().unwrap_or_default().to_owned();
                let mut req = sb_core::limit_switch::ConfirmRequest::confirmed(
                    word("machine"),
                    word("sid"),
                    word("agent"),
                    Some(word("account")),
                    word("say"),
                );
                req.mode = b["mode"].as_str().map(str::to_owned);
                if serde_json::json!(req) != *b {
                    return Err(bad());
                }
                core.limit_switch_confirm(&req, &self.id)?
            }
            "Change model" | "Hand over" => core.handover(&exact(b).ok_or_else(bad)?, &self.id)?,
            "Restart" => {
                let mut change = b["change"].clone();
                if !change.is_object() {
                    return Err(bad());
                }
                change["_request_id"] = self.id.clone().into();
                core.relaunch(
                    b["machine"].as_str().ok_or_else(bad)?,
                    b["sid"].as_str().ok_or_else(bad)?,
                    &change,
                    b["when"].as_str(),
                )?
                .job
            }
            _ => return Err(bad()),
        };
        job.filter(|id| !id.is_empty())
            .map(Some)
            .ok_or_else(|| CoreError::Bad("No job was confirmed. Check the chat.".into()))
    }
}

impl AppState {
    pub(crate) fn upload_result(&mut self, id: &str, failed: Option<(String, Vec<u8>)>, cx: &mut Context<Self>) {
        let Some((machine, data)) = failed else {
            return self.settle_work(id, false, cx);
        };
        if let Some(w) = self.settings.outstanding.iter_mut().find(|w| w.id == id) {
            w.body = serde_json::json!({"machine":machine});
            w.file = Some(Arc::new(data));
        }
        self.settle_work(id, true, cx);
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(840)).await;
            let _ = this.update(cx, |s, cx| {
                if let Some(w) = s.settings.outstanding.iter_mut().find(|w| w.id == id) {
                    w.file = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn work_notice(&mut self, action: &str, label: String, cx: &mut Context<Self>) -> String {
        let id = talk::new_id();
        self.remember_work(action, label, Value::Null, &id);
        self.save_settings();
        cx.notify();
        id
    }

    pub(crate) fn waiting_messages(&self) -> impl Iterator<Item = (&talk::Unsent, &str)> {
        let now = Self::now();
        self.settings.unsent.iter().filter_map(move |u| {
            if !visible(self.delivering.contains(&u.id), now - u.at) {
                return None;
            }
            let (home, key) = u.chat.split_once('\0')?;
            (home == self.settings.chat_scope).then_some((u, key))
        })
    }

    pub(crate) fn outstanding(&self) -> impl Iterator<Item = &Work> {
        self.settings.outstanding.iter().filter(|w| w.home == self.settings.chat_scope)
    }

    // A quiet board may have no other redraw when a request first becomes
    // visible, or when the server receipt is too old for Retry.
    pub(super) fn waiting_changed(&self, before: f64, now: f64) -> bool {
        self.outstanding().any(|w| {
            visible(w.active, before - w.at) != visible(w.active, now - w.at) || w.retryable(before) != w.retryable(now)
        }) || self.settings.unsent.iter().any(|u| {
            self.delivering.contains(&u.id)
                && u.chat.split_once('\0').is_some_and(|(h, _)| h == self.settings.chat_scope)
                && visible(true, before - u.at) != visible(true, now - u.at)
        })
    }

    pub(crate) fn waiting_work(&self) -> impl Iterator<Item = &Work> {
        let now = Self::now();
        self.outstanding().filter(move |w| visible(w.active, now - w.at))
    }

    pub(crate) fn work_id(&self, action: &str, body: &Value, proposed: String) -> String {
        if let Some(w) = self.outstanding().find(|w| {
            w.action == action && w.body == *body && !body.is_null() && (w.active || w.retryable(Self::now()))
        }) {
            return w.id.clone();
        }
        if self
            .settings
            .outstanding
            .iter()
            .any(|w| w.id == proposed && (w.home != self.settings.chat_scope || w.action != action || w.body != *body))
        {
            return talk::new_id();
        }
        proposed
    }

    pub(crate) fn remember_work(&mut self, action: &str, label: String, body: Value, id: &str) {
        if let Some(w) = self.settings.outstanding.iter_mut().find(|w| w.id == id) {
            w.active = true;
        } else {
            let home = self.chat_home();
            // Bound old notices per home. Never evict live requests, retryable
            // receipts, or the only copy of a recovered upload path.
            let now = Self::now();
            let expired = |w: &Work| w.home == home && !w.active && w.uploaded.is_none() && now - w.at >= 840.;
            let mut excess = self.settings.outstanding.iter().filter(|w| expired(w)).count().saturating_sub(32);
            self.settings.outstanding.retain_mut(|w| {
                if !expired(w) {
                    return true;
                }
                if excess > 0 {
                    excess -= 1;
                    return false;
                }
                w.body = Value::Null;
                w.draft = None;
                w.file = None;
                true
            });
            self.settings.outstanding.push(Work {
                home,
                id: id.into(),
                action: action.into(),
                label,
                body,
                at: Self::now(),
                active: true,
                file: None,
                uploaded: None,
                draft: None,
            });
        }
    }

    pub(crate) fn settle_work(&mut self, id: &str, unsure: bool, cx: &mut Context<Self>) {
        if unsure {
            if let Some(w) = self.settings.outstanding.iter_mut().find(|w| w.id == id) {
                w.active = false;
            }
        } else {
            self.retry_ids.retain(|_, entry| entry.1 != id);
            self.settings.outstanding.retain(|w| w.id != id);
            self.settings.unsure_start.take_if(|u| u.id == id);
            self.settings.other_starts.retain(|_, u| u.id != id);
        }
        self.save_settings();
        cx.notify();
    }

    pub(crate) fn revisit(&mut self, id: &str, retry: bool, cx: &mut Context<Self>) {
        let Some(w) = self.outstanding().find(|w| w.id == id && !w.active).cloned() else { return };
        if !retry {
            self.settle_work(id, false, cx);
            return;
        }
        if !w.retryable(Self::now()) {
            return cx.notify();
        }
        self.settings.outstanding.iter_mut().find(|r| r.id == id).unwrap().active = true;
        cx.notify();
        let page = self.page_core.clone();
        if let Some(data) = w.file.clone() {
            let sent = w.id.clone();
            self.call(
                cx,
                move |_| {
                    page.upload_once(
                        w.body["machine"].as_str().unwrap_or_default(),
                        &w.label,
                        &data,
                        &std::sync::atomic::AtomicU64::new(0),
                        &sent,
                    )
                },
                move |s, result, cx| match result {
                    Ok(file) => {
                        if let Some(row) = s.settings.outstanding.iter_mut().find(|r| r.id == w.id) {
                            row.file = None;
                            row.uploaded = Some(file.path);
                        }
                        s.settle_work(&w.id, true, cx);
                    }
                    Err(e) => {
                        s.settle_work(&w.id, true, cx);
                        if s.chat_home() == w.home {
                            s.toast(e.to_string(), None, true, cx);
                        }
                    }
                },
            );
            return;
        }
        let path = self.draft_path();
        let request = w.clone();
        self.call(
            cx,
            move |_| {
                let result = request.retry(&page);
                if result.is_ok()
                    && let (Some(draft), Some(path)) = (request.draft.as_ref(), path)
                {
                    crate::save::remove_if(&path, || draft.is_current(&path));
                }
                result
            },
            move |s, res, cx| {
                s.track_start_draft(&w.id, &res);
                s.settle_work(&w.id, matches!(talk::outcome(&res), Outcome::Unsure), cx);
                if w.home != s.chat_home() {
                    return;
                }
                match res {
                    Ok(job) => {
                        if let Some(job) = job {
                            let b = &w.body;
                            let key = b["machine"].as_str().zip(b["sid"].as_str()).map(|(m, sid)| format!("{m}:{sid}"));
                            let kind = match w.action.as_str() {
                                "Stop" => JobKind::Stop,
                                "Move" => JobKind::Continue,
                                "Start" if b["machine"] == "auto" => JobKind::Auto,
                                "Start" => JobKind::Start,
                                "Hand over" | "Switch account" => JobKind::Switch,
                                _ => JobKind::Relaunch,
                            };
                            if let Some(agent) = chat_agent(&w.action, b) {
                                s.talk_jobs.insert(job.clone(), agent);
                            }
                            s.start_job(&job, kind, key, &w.label, &w.label, None, None, cx);
                        }
                        s.refresh(cx);
                        s.toast(format!("Confirmed: {}", w.label), None, false, cx);
                    }
                    Err(e) => s.toast(e.to_string(), None, true, cx),
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[gpui::test]
    fn short_sends_stay_quiet_and_expired_history_is_bounded(cx: &mut gpui::TestAppContext) {
        assert!(!visible(true, 2.));
        assert!(visible(true, 5.));
        assert!(visible(false, 1.));
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |a, _| {
            let body = json!({"prompt":"hello"});
            let id = talk::new_id();
            a.remember_work("Start", "Test".into(), body.clone(), &id);
            assert!(a.waiting_work().next().is_none());
            let at = a.settings.outstanding[0].at;
            assert!(!a.waiting_changed(at, at + 4.));
            assert!(a.waiting_changed(at + 4., at + 5.));
            assert!(!a.waiting_changed(at + 5., at + 6.));
            assert_eq!(a.work_id("Start", &body, talk::new_id()), id);
            for _ in 0..40 {
                a.remember_work("Schedule", "Test".into(), body.clone(), &talk::new_id());
                let last = a.settings.outstanding.last_mut().unwrap();
                last.active = false;
                last.at -= 900.;
            }
            a.remember_work("Stop", "Test".into(), Value::Null, &talk::new_id());
            assert_eq!(a.waiting_work().count(), 32);
            assert!(a.waiting_work().all(|w| w.body.is_null()));
            assert_eq!(a.work_id("Start", &body, talk::new_id()), id);
        });
    }

    #[gpui::test]
    fn restart_keeps_one_receipt_per_home_and_request(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |a, cx| {
            a.settings.chat_scope = "desk".into();
            let chat = a.storage_key("mac:a");
            a.settings.unsent.push(talk::Unsent {
                chat,
                id: talk::new_id(),
                text: "review".into(),
                at: AppState::now(),
                from: None,
                why: None,
            });
            let sending = a.settings.unsent.last().unwrap().id.clone();
            a.delivering.insert(sending.clone());
            assert!(a.waiting_messages().next().is_none());
            a.delivering.remove(&sending);
            assert_eq!(a.waiting_messages().next().unwrap().1, "mac:a");
            let body = json!({"machine":"mac","prompt":"review"});
            a.remember_work("Start", "Review".into(), body.clone(), "0123456789abcdef0123456789abcdef");
            assert!(!a.outstanding().next().unwrap().retryable(AppState::now()));
            a.settings.outstanding = serde_json::from_value(json!(a.settings.outstanding)).unwrap();
            let w = a.outstanding().next().unwrap();
            assert!(!w.active);
            assert!(w.retryable(w.at + 839.));
            assert!(!w.retryable(w.at + 840.));
            assert!(a.waiting_changed(w.at + 839., w.at + 840.));
            assert!(!w.retryable(w.at - 1.));
            assert_eq!(a.work_id("Start", &body, "new".into()), "0123456789abcdef0123456789abcdef");
            assert_eq!(a.work_id("Start", &json!({"prompt":"edit"}), "new".into()), "new");
            a.settings.chat_scope = "other".into();
            assert_eq!(a.waiting_messages().count(), 0);
            assert_eq!(a.work_id("Start", &body, "new".into()), "new");
            a.revisit("0123456789abcdef0123456789abcdef", false, cx);
            a.settings.chat_scope = "desk".into();
            a.settle_work("0123456789abcdef0123456789abcdef", true, cx);
            assert_eq!(a.outstanding().count(), 1);
            a.revisit("0123456789abcdef0123456789abcdef", false, cx);
            assert_eq!(a.outstanding().count(), 0);
        });
    }

    #[gpui::test]
    fn uploads_keep_bytes_only_in_memory_and_notices_never_replay(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |a, cx| {
            let id = a.work_notice("Upload", "file".into(), cx);
            a.upload_result(&id, Some(("desk".into(), vec![11, 22, 33])), cx);
            let row = a.outstanding().next().unwrap();
            assert!(row.retryable(row.at + 1.));
            let saved = json!(row);
            assert!(saved.get("file").is_none());
            let restored: Work = serde_json::from_value(saved).unwrap();
            assert!(!restored.retryable(restored.at + 1.));
            a.settle_work(&id, false, cx);
            for action in ["Account change", "Stop reply"] {
                let id = a.work_notice(action, "desk".into(), cx);
                a.settle_work(&id, true, cx);
                assert!(!a.outstanding().next().unwrap().retryable(AppState::now()));
                a.settle_work(&id, false, cx);
                assert_eq!(a.outstanding().count(), 0);
            }
        });
    }

    #[test]
    fn account_switch_retry_keeps_the_chat_view() {
        let body = json!({"agent": "opencode"});
        assert_eq!(chat_agent("Switch account", &body), Some(Agent::OpenCode));
        assert_eq!(chat_agent("Switch account", &json!({"agent":"codex"})), None);
        assert_eq!(chat_agent("Stop", &body), None);
    }

    #[test]
    fn replay_requires_lossless_requests() {
        for tools in [json!("auto"), json!(["one", "two"])] {
            let mut body = json!(NewRequest::default());
            body["tools"] = tools;
            assert!(exact::<NewRequest>(&body).is_some());
            body["unknown_option"] = json!(true);
            assert!(exact::<NewRequest>(&body).is_none());
        }
        let moved = ContinueRequest { mode: Some("whole".into()), ..Default::default() };
        assert!(exact::<ContinueRequest>(&json!(moved)).is_some());
        let model =
            sb_core::handover::HandoverRequest { same_only: true, effort: Some("high".into()), ..Default::default() };
        assert!(exact::<sb_core::handover::HandoverRequest>(&json!(model)).unwrap().same_only);
    }
}
