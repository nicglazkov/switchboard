//! Unmarked rows describe existing chats only. Never infer upload support from "attach".
use super::*;

#[derive(Clone, Default, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Extra {
    pub key: String,
    pub choices: HashMap<String, String>,
}

fn values(row: &[String], field: &str) -> Vec<String> {
    let prefix = format!("new_{field}=");
    let mut seen = HashSet::new();
    row.iter()
        .filter_map(|s| s.strip_prefix(&prefix))
        .filter(|v| !v.is_empty() && seen.insert(*v))
        .map(str::to_owned)
        .collect()
}

fn offers(row: &[String], field: &str) -> bool {
    let token = format!("new_{field}");
    !row.iter().any(|s| s == "new_chat") || row.contains(&token) || !values(row, field).is_empty()
}

pub(super) fn accepts_files(m: &sb_core::Machine, key: &str) -> bool {
    m.agent_features.get(key).is_none_or(|row| offers(row, "attachments"))
}

pub(super) fn additional(key: &str, row: &[String]) -> bool {
    !matches!(
        key.to_ascii_lowercase().as_str(),
        "" | "claude" | "codex" | "silk" | "antigravity" | "opencode" | "copilot" | "grok" | "cursor"
    ) && row.iter().any(|s| s == "start")
}

impl Extra {
    pub fn ready(&self, m: &sb_core::Machine) -> bool {
        m.agent_features.get(&self.key).is_some_and(|row| additional(&self.key, row))
    }

    pub fn quick_label(&self, row: &[String]) -> String {
        let name = row.iter().find_map(|v| v.strip_prefix("new_name=")).unwrap_or(&self.key);
        match self.choices.get("account").filter(|a| values(row, "account").contains(a)) {
            Some(account) => format!("{name}, {account}"),
            None => name.to_owned(),
        }
    }

    pub fn apply(&self, req: &mut NewRequest, row: &[String]) {
        let get = |field: &str| self.choices.get(field).filter(|v| values(row, field).contains(v)).cloned();
        req.agent = Some(self.key.clone());
        req.model = get("model");
        req.effort = get("effort");
        req.account = get("account");
        req.mode = get("mode").unwrap_or_else(|| "normal".into());
        if self.choices.contains_key("worktree") && row.iter().any(|s| s == "new_worktree") {
            req.flags.push(vec!["--worktree".into()]);
        }
    }
}

impl NewSheet {
    pub(super) fn start_fields<'a>(&'a self, cx: &'a App) -> &'a [String] {
        let key = self.extra.as_ref().map(|x| x.key.as_str()).unwrap_or_else(|| self.selected_agent(cx).key());
        self.app
            .read(cx)
            .snap
            .machine(&self.machine)
            .and_then(|m| m.agent_features.get(key))
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub(super) fn offers(&self, field: &str, cx: &App) -> bool {
        let row = self.start_fields(cx);
        if self.extra.is_some() && field == "attachments" {
            return row.iter().any(|s| s == "new_attachments");
        }
        offers(row, field)
    }

    pub(super) fn extra_fields(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let selected = self.extra.as_ref()?;
        let row = self.start_fields(cx);
        let mut body = div().flex().flex_col().gap(px(6.));
        for field in ["account", "model", "effort", "mode", "worktree"] {
            let mut options = values(row, field);
            if field == "worktree" && row.iter().any(|s| s == "new_worktree") {
                options = vec!["New worktree".into()];
            }
            if options.is_empty() {
                continue;
            }
            let mut line = ui::seg_box(t).flex_wrap();
            for (index, value) in std::iter::once(String::new()).chain(options).enumerate() {
                let on = selected.choices.get(field).map(String::as_str).unwrap_or("") == value;
                let name = if value.is_empty() { "Default".to_string() } else { value.clone() };
                line = line.child(
                    ui::seg_btn(t, SharedString::from(format!("extra-{field}-{index}")), on, false)
                        .child(name)
                        .on_click(cx.listener(move |s, _: &ClickEvent, _, cx| {
                            if let Some(extra) = s.extra.as_mut() {
                                if value.is_empty() {
                                    extra.choices.remove(field);
                                } else {
                                    extra.choices.insert(field.into(), value.clone());
                                }
                                cx.notify();
                            }
                        })),
                );
            }
            let title = match field {
                "model" => "Model",
                "effort" => "Effort",
                "account" => "Account",
                "mode" => "Mode",
                _ => "Worktree",
            };
            body = body.child(Self::field(t, title, line));
        }
        Some(body.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_actions_are_not_start_options() {
        for row in [vec![], vec!["start".into(), "attach".into()]] {
            for field in ["model", "effort", "mode", "account", "attachments", "worktree"] {
                assert!(offers(&row, field));
                assert!(!offers(&["new_chat".into()], field));
                assert!(offers(&["new_chat".into(), format!("new_{field}")], field));
            }
        }
    }

    #[gpui::test]
    fn reported_agent_survives_draft_restore_and_yields_to_a_new_pick(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::new(app, None, window, cx));
        w.update(cx, |s, _, cx| {
            let original = Extra { key: "sample".into(), choices: HashMap::from([("mode".into(), "plan".into())]) };
            s.extra = Some(original.clone());
            let bytes = serde_json::to_vec(&s.draft_choice()).unwrap();
            s.restore_choice(Default::default());
            s.restore_choice(serde_json::from_slice(&bytes).unwrap());
            assert_eq!(s.extra.as_ref(), Some(&original));
            assert!(!s.can_start(cx));
            s.pick_agent(sb_core::accounts::Agent::Claude, cx);
            assert!(s.extra.is_none());
        })
        .unwrap();
    }

    #[test]
    fn future_agent_keeps_only_this_computers_choices() {
        let row = ["start", "new_chat", "new_model=small", "new_effort=low", "new_worktree"].map(String::from);
        assert!(additional("sample", &row));
        for key in ["copilot", "opencode", "cursor", "grok", "claude"] {
            assert!(!additional(key, &row));
        }
        let mut req = NewRequest::default();
        Extra {
            key: "sample".into(),
            choices: HashMap::from([
                ("account".into(), "old".into()),
                ("model".into(), "small".into()),
                ("effort".into(), "low".into()),
                ("worktree".into(), "yes".into()),
            ]),
        }
        .apply(&mut req, &row);
        assert_eq!(req.agent.as_deref(), Some("sample"));
        assert_eq!(req.model.as_deref(), Some("small"));
        assert_eq!(req.effort.as_deref(), Some("low"));
        assert_eq!(req.account, None);
        assert_eq!(req.flags, vec![vec!["--worktree"]]);
    }
}
