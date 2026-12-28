//! The reverse list contains acknowledged writes only. Never infer ownership from a
//! new row on the board: another client could have paired it or signed in.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum Change {
    Notify(sb_core::api::NotifyChange),
    Name { id: String, was: String, now: String },
    Switch { key: String, label: String, on: bool },
    Server { receipt: String },
}

impl Change {
    fn description(&self) -> String {
        match self {
            Self::Notify(change) => format!(
                "Restore phone notifications ({} kinds on before setup)",
                change.was.values().filter(|v| **v).count()
            ),
            Self::Name { was, now, .. } => format!("Change {now} back to {was}"),
            Self::Switch { label, on, .. } => format!("Turn {label} {}", if *on { "off" } else { "on" }),
            Self::Server { .. } => "Keep the server and its files".into(),
        }
    }
}

// The old receipt describes only a few files. The general uninstaller also removes
// whole directories, including files added after setup. Never replay that step.
pub(super) fn reversible(change: &Change) -> bool {
    !matches!(change, Change::Server { .. })
}

pub(super) fn server_matches(current: Option<&str>, base: &str) -> bool {
    current == Some(base)
}

#[test]
fn old_server_receipts_do_not_authorize_directory_removal() {
    assert!(!reversible(&Change::Server { receipt: "old".into() }));
    assert!(reversible(&Change::Switch { key: "here".into(), label: "Alerts".into(), on: true }));
    assert!(server_matches(Some("http://127.0.0.1:8130"), "http://127.0.0.1:8130"));
    assert!(!server_matches(Some("http://10.0.0.5:8130"), "http://127.0.0.1:8130"));
    assert!(!server_matches(None, "http://127.0.0.1:8130"));
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Target {
    One(usize, Change),
    All(Vec<Change>),
}

impl Target {
    fn index(&self, steps: &[Change]) -> Option<usize> {
        match self {
            Self::One(i, step) if steps.get(*i) == Some(step) => Some(*i),
            Self::All(list) if list.as_slice() == steps => steps.len().checked_sub(1),
            _ => None,
        }
    }
}

pub(super) fn record_notify(steps: &mut Vec<Change>, mut receipt: sb_core::api::NotifyChange) {
    if let Some(index) = steps.iter().position(|s| matches!(s, Change::Notify(_)))
        && let Change::Notify(old) = steps.remove(index)
        && old.now == receipt.was
    {
        receipt.was = old.was;
    }
    if receipt.was != receipt.now {
        steps.push(Change::Notify(receipt));
    }
}

// A successful POST to an older home can also mean the setting was
// already changed by someone else. Only offer undo for a confirmed write.
pub(super) fn acknowledged(key: &str, changed: Option<&[String]>, changed_here: bool) -> bool {
    if key == hostsetup::HERE {
        return changed_here;
    }
    changed.is_some_and(|keys| keys.iter().any(|k| k == key))
}

#[test]
fn old_home_and_unrelated_saves_give_no_undo_authority() {
    let keys = ["ai_chat_names".to_string()];
    assert!(!acknowledged("ai_chat_names", None, true));
    assert!(!acknowledged("ai_chat_names", Some(&[]), true));
    assert!(acknowledged("ai_chat_names", Some(&keys), false));
    assert!(!acknowledged(hostsetup::HERE, Some(&keys), false));
    assert!(acknowledged(hostsetup::HERE, None, true));
}

pub(super) fn record_switch(steps: &mut Vec<Change>, key: &str, label: &str, on: bool) {
    let mut restored = false;
    steps.retain(|step| {
        if let Change::Switch { key: old, on: was, .. } = step
            && old == key
        {
            restored |= *was != on;
            false
        } else {
            true
        }
    });
    if !restored {
        steps.push(Change::Switch { key: key.into(), label: label.into(), on });
    }
}

impl BoardView {
    pub(super) fn undo_panel(&self, c: &Ctx, s: &Setup) -> AnyElement {
        let mut panel = div().flex().flex_col().gap(px(8.)).text_color(c.t.ink);
        for line in &s.undo_notes {
            panel = panel.child(ui::wrap(line.clone()));
        }
        if s.saving {
            return panel.child("Undoing setup…").into_any_element();
        }
        if s.undo.is_empty() {
            return panel.into_any_element();
        }
        panel = panel
            .child(ui::wrap("Chats, folders, accounts and sign-ins stay. Review paired devices separately below."));
        let action = |id: String, label: &'static str, target: Target| {
            let confirm = s.undo_ask.as_ref() == Some(&target);
            named(
                ui::line_btn(&c.t, gpui::SharedString::from(id), 30.).px(px(12.)),
                if confirm { "Confirm undo" } else { label },
            )
            .on_click(c.cx.listener(move |v, _: &ClickEvent, _, cx| {
                let Some(s) = v.setup.as_mut().filter(|s| !s.saving && s.page == Page::SoFar) else { return };
                let Some(index) = target.index(&s.undo) else { return };
                if confirm && s.undo_ask.as_ref() == Some(&target) {
                    s.undo_ask = None;
                    s.undo_notes.clear();
                    v.remember_setup(cx);
                    v.undo_next(index, matches!(&target, Target::All(_)), cx);
                } else {
                    s.undo_ask = Some(target.clone());
                    cx.notify();
                }
            }))
        };
        for (i, step) in s.undo.iter().enumerate().rev() {
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().child(ui::wrap(step.description())))
                    .child(action(format!("undo-step-{i}"), "Undo", Target::One(i, step.clone()))),
            );
        }
        panel.child(action("undo-all".into(), "Undo listed changes", Target::All(s.undo.clone()))).into_any_element()
    }

    fn undo_next(&mut self, index: usize, all: bool, cx: &mut Context<Self>) {
        let Some(s) = &mut self.setup else { return };
        let Some(change) = s.undo.get(index).cloned() else { return };
        if s.shot || cfg!(test) {
            return;
        }
        let app = self.app.read(cx);
        let core = app.core.clone();
        let base = s.base.clone();
        let here = app.notify_on();
        let (session, pass) = (s.session.clone(), s.pass);
        s.saving = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let job = change.clone();
            let ok = cx
                .background_executor()
                .spawn(async move {
                    match job {
                        Change::Server { .. } => false,
                        Change::Notify(receipt) => {
                            let body = serde_json::json!({"restore_notify": receipt});
                            server_matches(core.server().as_deref(), &base)
                                && core.save_setup_options(&base, &body).is_ok()
                        }
                        Change::Name { id, was, now } => {
                            if !server_matches(core.server().as_deref(), &base) {
                                return false;
                            }
                            let body =
                                serde_json::json!({"op":"restore_label","machine":id,"expected":now,"label":was});
                            core.machines_edit_at(&base, &body)
                                .is_ok_and(|r| r.machines.iter().any(|m| m.name == id && m.label == was))
                        }
                        Change::Switch { key, on, .. } => {
                            if key == hostsetup::HERE {
                                return true;
                            }
                            if !server_matches(core.server().as_deref(), &base) {
                                return false;
                            }
                            let Ok(live) = core.setup_options(&base) else { return false };
                            let Some(row) = live.options.iter().find(|o| o.key == key) else { return false };
                            if row.on != on {
                                return true;
                            }
                            let body = serde_json::json!({(key.clone()): !on, "restore":on});
                            core.save_setup_options(&base, &body)
                                .is_ok_and(|r| r.options.iter().any(|o| o.key == key && o.on != on))
                        }
                    }
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                let Some(s) =
                    v.setup.as_mut().filter(|s| s.owns_save(&session, pass) && s.undo.get(index) == Some(&change))
                else {
                    return;
                };
                s.saving = false;
                let desc = change.description();
                if ok {
                    s.undo.remove(index);
                    s.undo_notes.push(format!("Done. {desc}."));
                    match &change {
                        Change::Server { .. } => return,
                        Change::Notify(receipt) => {
                            if let Some(row) =
                                s.choices.as_ref().and_then(|c| c.rows.iter().find(|o| o.key == "notifications"))
                            {
                                s.turned.retain(|l| l != &row.label);
                            }
                            if let Some(choices) = &mut s.choices {
                                choices.restored("notifications", receipt.was.values().any(|on| *on));
                            }
                        }
                        Change::Switch { key, on, label } => {
                            if key == hostsetup::HERE && here == *on {
                                v.app.update(cx, |a, _| {
                                    if a.notify_on() == *on {
                                        a.settings.notify = Some(!*on);
                                        a.save_settings();
                                    }
                                });
                            }
                            s.turned.retain(|l| l != label);
                            if let Some(choices) = &mut s.choices {
                                choices.restored(key, !*on);
                            }
                        }
                        Change::Name { id, .. } => {
                            s.renamed.retain(|r| !matches!(&r.of, lists::Of::Computer(n) if n == id));
                            v.app.update(cx, |a, cx| a.refresh(cx));
                        }
                    }
                } else {
                    s.undo_notes.push(format!(
                        "Couldn’t confirm this step. {desc}. Check the changes still listed, then choose Undo again."
                    ));
                }
                v.remember_setup(cx);
                cx.notify();
                if ok && all && index > 0 {
                    v.undo_next(index - 1, true, cx);
                }
            });
        })
        .detach();
    }
}

#[test]
fn undo_preview_reverses_both_switch_directions() {
    let change = |on| Change::Switch { key: "here".into(), label: "Alerts".into(), on };
    assert_eq!(change(true).description(), "Turn Alerts off");
    assert_eq!(change(false).description(), "Turn Alerts on");
}

#[test]
fn undo_selects_the_confirmed_item_and_rejects_a_changed_list() {
    let mut steps = vec![];
    record_switch(&mut steps, "a", "Alerts", true);
    record_switch(&mut steps, "b", "Updates", false);
    let one = Target::One(0, steps[0].clone());
    let all = Target::All(steps.clone());
    assert_eq!(one.index(&steps), Some(0));
    assert_eq!(all.index(&steps), Some(1));
    record_switch(&mut steps, "a", "Alerts", false);
    assert_eq!(steps.len(), 1);
    assert_eq!(one.index(&steps), None);
    assert_eq!(all.index(&steps), None);
    assert_eq!(steps[0].description(), "Turn Updates on");
}

#[test]
fn changing_phone_alerts_twice_keeps_the_original_mix() {
    use sb_core::api::NotifyChange;
    let alerts = |on| std::collections::BTreeMap::from([("held".to_string(), on)]);
    let mut steps = vec![];
    record_notify(&mut steps, NotifyChange { was: alerts(true), now: alerts(false) });
    assert_eq!(steps.len(), 1);
    record_notify(&mut steps, NotifyChange { was: alerts(false), now: alerts(true) });
    assert!(steps.is_empty());
}
