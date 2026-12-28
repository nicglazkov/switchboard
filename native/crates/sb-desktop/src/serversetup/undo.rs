//! The reverse list contains acknowledged writes only. Never infer ownership from a
//! new row on the board: another client could have paired it or signed in.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum Change {
    Name { id: String, was: String, now: String },
    Switch { key: String, label: String, on: bool },
    Server { receipt: String },
}

impl Change {
    fn description(&self) -> String {
        match self {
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
        for step in s.undo.iter().rev() {
            panel = panel.child(ui::wrap(step.description()));
        }
        let action = |id: &'static str, label: &'static str, all: bool| {
            side_btn(&c.t, id, label).on_click(c.cx.listener(move |v, _: &ClickEvent, _, cx| {
                let Some(s) = v.setup.as_mut().filter(|s| !s.saving && s.page == Page::SoFar) else { return };
                if s.undo_ask == Some(all) {
                    s.undo_ask = None;
                    s.undo_notes.clear();
                    v.undo_next(all, cx);
                } else {
                    s.undo_ask = Some(all);
                    cx.notify();
                }
            }))
        };
        panel
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(action(
                        "undo-last",
                        if s.undo_ask == Some(false) { "Confirm first item" } else { "Undo first item" },
                        false,
                    ))
                    .child(action(
                        "undo-all",
                        if s.undo_ask == Some(true) { "Confirm listed changes" } else { "Undo listed changes" },
                        true,
                    )),
            )
            .into_any_element()
    }

    fn undo_next(&mut self, all: bool, cx: &mut Context<Self>) {
        let Some(s) = &mut self.setup else { return };
        let Some(change) = s.undo.last().cloned() else { return };
        if s.shot || cfg!(test) {
            return;
        }
        let app = self.app.read(cx);
        let core = app.core.clone();
        let base = s.base.clone();
        let here = app.notify_on();
        s.saving = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let job = change.clone();
            let ok = cx
                .background_executor()
                .spawn(async move {
                    match job {
                        Change::Server { .. } => false,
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
                let Some(s) = v.setup.as_mut().filter(|s| s.undo.last() == Some(&change)) else { return };
                s.saving = false;
                let desc = change.description();
                if ok {
                    s.undo.pop();
                    s.undo_notes.push(format!("Done. {desc}."));
                    match &change {
                        Change::Server { .. } => return,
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
                            s.choices = None;
                            if s.from == Page::Options {
                                s.from = Page::Again;
                            }
                        }
                        Change::Name { id, .. } => {
                            s.renamed.retain(|r| !matches!(&r.of, lists::Of::Computer(n) if n == id));
                            v.app.update(cx, |a, cx| a.refresh(cx));
                        }
                    }
                } else {
                    s.undo_notes
                        .push(format!("Couldn’t verify this step. {desc}. Check what remains before retrying."));
                }
                v.remember_setup(cx);
                cx.notify();
                if ok && all {
                    v.undo_next(true, cx);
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
