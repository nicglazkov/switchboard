//! The reverse list contains acknowledged writes only. Never infer ownership from a
//! new row on the board: another client could have paired it or signed in.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum Change {
    Notify(sb_core::api::NotifyChange),
    Name {
        id: String,
        was: String,
        now: String,
    },
    Switch {
        key: String,
        label: String,
        on: bool,
    },
    Server {
        receipt: String,
    },
    Install(hostsetup::rollback::Receipt),
    Pair {
        tag: u64,
        name: String,
        kind: String,
        #[serde(default)]
        paired: u64,
    },
}

fn pairing_label(name: &str, kind: &str, tag: u64, paired: u64) -> String {
    let time = sb_core::fmt::time(paired as f64);
    format!("{name} ({kind}, paired at {time}, #{:06X})", tag & 0xffffff)
}

impl Change {
    pub(super) fn can_undo(&self) -> bool {
        !matches!(self, Self::Server { .. } | Self::Install(_))
    }

    fn local_notification(&self) -> Option<bool> {
        match self {
            Self::Switch { key, on, .. } if key == hostsetup::HERE => Some(!*on),
            _ => None,
        }
    }

    fn last_install(&self, steps: &[Change]) -> bool {
        matches!(self, Self::Install(r) if r.checked_services()) && steps.len() == 1 && steps.first() == Some(self)
    }

    fn description(&self) -> String {
        match self {
            Self::Notify(change) => format!(
                "Restore phone notifications ({} kinds on before setup)",
                change.was.values().filter(|v| **v).count()
            ),
            Self::Name { was, now, .. } => format!("Change {now} back to {was}"),
            Self::Switch { label, on, .. } => format!("Turn {label} {}", if *on { "off" } else { "on" }),
            Self::Install(r) if r.checked_services() => r.preview(),
            Self::Install(_) => {
                "Setup installed the home server. Its files and login services stay so other devices keep working."
                    .into()
            }
            Self::Pair { tag, name, kind, paired } => format!(
                "Disconnect {}. Its key stops working. Files on it stay. A computer linked only by key leaves the board.",
                pairing_label(name, kind, *tag, *paired)
            ),
            Self::Server { .. } => "Keep the server and its files".into(),
        }
    }
}

// The old receipt describes only a few files. The general uninstaller also removes
// whole directories, including files added after setup. Never replay that step.
pub(super) fn reversible(change: &Change) -> bool {
    match change {
        Change::Server { .. } | Change::Pair { paired: 0, .. } => false,
        Change::Install(receipt) => receipt.checked_services(),
        _ => true,
    }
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
    Pairs(Vec<Change>),
}

fn undo_label(steps: &[Change]) -> &'static str {
    if steps.iter().any(|s| matches!(s, Change::Install(_) | Change::Server { .. })) {
        "Undo changes and keep server running"
    } else {
        "Undo listed changes"
    }
}

fn last_pair(steps: &[Change]) -> Option<usize> {
    steps.iter().rposition(|step| matches!(step, Change::Pair { .. }))
}

impl Target {
    fn confirmed(&self, index: usize, change: &Change) -> bool {
        match self {
            Self::One(i, step) => {
                *i == index
                    && step == change
                    && (step.can_undo() || (*i == 0 && matches!(step, Change::Install(r) if r.checked_services())))
            }
            Self::All(list) => list.get(index) == Some(change) && change.can_undo(),
            Self::Pairs(list) => list.get(index) == Some(change) && matches!(change, Change::Pair { .. }),
        }
    }

    fn next(&self, before: usize) -> Option<usize> {
        match self {
            Self::One(..) => None,
            Self::All(list) => list[..before].iter().rposition(Change::can_undo),
            Self::Pairs(list) => last_pair(&list[..before]),
        }
    }

    fn index(&self, steps: &[Change]) -> Option<usize> {
        match self {
            Self::One(i, step) if (step.can_undo() || step.last_install(steps)) && steps.get(*i) == Some(step) => {
                Some(*i)
            }
            Self::All(list) if list.as_slice() == steps => steps.iter().rposition(Change::can_undo),
            Self::Pairs(list) if list.as_slice() == steps => last_pair(steps),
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

fn can_unpair(
    device: &keys::Device,
    old: Option<&[u64]>,
    local: Option<&keys::NodeStatus>,
    after: Option<u64>,
    paired: u64,
) -> bool {
    let own_id = local.and_then(|n| n.id.as_deref()).filter(|id| !id.is_empty());
    let here = local.and_then(|n| n.machine.as_deref()).filter(|m| !m.is_empty());
    old.is_some_and(|ids| !ids.contains(&setup_tag(&device.id)))
        && after.is_some_and(|start| paired > start)
        && device.paired == paired as f64
        && matches!(device.via.as_str(), "code" | "link")
        && own_id != Some(device.id.as_str())
        && (device.kind == "phone"
            || (device.kind == "computer"
                && own_id.is_some()
                && (here.is_some() || local.is_some_and(|n| n.role == keys::Role::Home))
                && device.machine.as_deref().is_some_and(|m| !m.is_empty() && Some(m) != here)))
}

#[test]
fn pairing_undo_requires_a_new_unchanged_pairing() {
    let mut rows = keys::read_devices(&serde_json::json!({"devices":[
        {"id":"one","name":"Tablet","kind":"phone","paired":10,"via":"code"}
    ]}))
    .unwrap();
    let p = &mut rows[0];
    assert!(can_unpair(p, Some(&[]), None, Some(5), 10));
    assert!(!can_unpair(p, None, None, Some(5), 10));
    assert!(!can_unpair(p, Some(&[setup_tag("one")]), None, Some(5), 10));
    assert!(!can_unpair(p, Some(&[]), None, Some(5), 11));
    assert!(!can_unpair(p, Some(&[]), None, Some(12), 10));
    let own = keys::NodeStatus { id: Some("one".into()), machine: Some("local".into()), ..Default::default() };
    assert!(!can_unpair(p, Some(&[]), Some(&own), Some(5), 10));
    p.kind = "computer".into();
    p.machine = Some("other".into());
    assert!(!can_unpair(p, Some(&[]), None, Some(5), 10));
    assert!(!can_unpair(p, Some(&[]), Some(&own), Some(5), 10));
    p.id = "two".into();
    assert!(can_unpair(p, Some(&[]), Some(&own), Some(5), 10));
    p.machine = own.machine.clone();
    assert!(!can_unpair(p, Some(&[]), Some(&own), Some(5), 10));
    p.kind = "phone".into();
    p.via.clear();
    assert!(!can_unpair(p, Some(&[]), None, Some(5), 10));
    p.via = "upgrade".into();
    assert!(!can_unpair(p, Some(&[]), None, Some(5), 10));
}

fn selected<'a>(devices: &'a [keys::Device], tag: u64, name: &str, kind: &str) -> Result<Option<&'a str>, ()> {
    let mut found = devices.iter().filter(|p| setup_tag(&p.id) == tag);
    let Some(p) = found.next() else { return Ok(None) };
    if found.next().is_some() || p.name != name || p.kind != kind {
        return Err(());
    }
    Ok(Some(&p.id))
}

#[test]
fn undo_pair_uses_the_selected_device_and_recognizes_an_already_removed_key() {
    let rows = keys::read_devices(&serde_json::json!({"devices":[
        {"id":"one","name":"Tablet","kind":"phone"},
        {"id":"two","name":"Tablet","kind":"phone"}
    ]}))
    .unwrap();
    let tag = setup_tag("two");
    assert_ne!(pairing_label("Tablet", "phone", tag, 10), pairing_label("Tablet", "phone", setup_tag("one"), 10));
    assert_eq!(selected(&rows, tag, "Tablet", "phone"), Ok(Some("two")));
    assert_eq!(selected(&rows[..1], tag, "Tablet", "phone"), Ok(None));
    assert!(selected(&rows, tag, "Changed", "phone").is_err());
    assert!(selected(&rows, tag, "Tablet", "computer").is_err());
}

pub(super) fn candidate(s: &Setup, p: &keys::Device, local: Option<&keys::NodeStatus>) -> bool {
    let tag = setup_tag(&p.id);
    can_unpair(p, s.old_keys.as_deref(), local, s.paired_after, p.paired as u64)
        && !s.undo.iter().any(|item| matches!(item, Change::Pair { tag: t, .. } if *t == tag))
        && matches!(selected(&s.paired, tag, &p.name, &p.kind), Ok(Some(_)))
}

impl BoardView {
    pub(super) fn undo_panel(&self, c: &Ctx, s: &Setup) -> AnyElement {
        let mut panel = div().flex().flex_col().gap(px(8.)).text_color(c.t.ink);
        if let Some(last) = s.undo_notes.last() {
            panel = panel.child(ui::spoken("undo-result", last.clone()));
        }
        for line in &s.undo_notes {
            panel = panel.child(ui::wrap(line.clone()));
        }
        if s.saving {
            return panel.child("Undoing setup…").into_any_element();
        }
        for p in &s.paired {
            let tag = setup_tag(&p.id);
            let paired = p.paired as u64;
            if !candidate(s, p, c.app.keys.node.as_ref()) {
                continue;
            }
            let step = Change::Pair { tag, name: p.name.clone(), kind: p.kind.clone(), paired };
            let label = "Include in undo";
            let device = pairing_label(&p.name, &p.kind, tag, paired);
            let id = gpui::SharedString::from(format!("setup-paired-{tag}-{paired}"));
            let button = named(ui::line_btn(&c.t, id, 30.).px(px(12.)), label)
                .aria_label(format!("{label}, {device}"))
                .on_click(c.cx.listener(move |v, _: &ClickEvent, _, cx| {
                    let Some(s) = v.setup.as_mut().filter(|s| !s.saving && s.page == Page::SoFar) else { return };
                    if !s.undo.iter().any(|item| matches!(item, Change::Pair { tag: t, .. } if *t == tag)) {
                        let at = s.undo.iter().take_while(|item| matches!(item, Change::Install(_))).count();
                        s.undo.insert(at, step.clone());
                    }
                    s.undo_ask = None;
                    v.remember_setup(cx);
                    cx.notify();
                }));
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().child(ui::wrap(format!("New pairing: {device}"))))
                    .child(button),
            );
        }
        if s.undo.is_empty() {
            return panel.into_any_element();
        }
        panel = panel
            .child(ui::wrap("Undo keeps chats, folders, accounts and sign-ins. Only the devices you select lose access. Undo other changes before stopping a new home server."));
        let action = |id: String, label: &'static str, target: Target| {
            let confirm = s.undo_ask.as_ref() == Some(&target);
            let caption = if !confirm {
                label
            } else if matches!(&target, Target::Pairs(_)) {
                "Confirm unpairing"
            } else if matches!(&target, Target::One(_, Change::Install(_))) {
                "Confirm stop and back up"
            } else {
                "Confirm undo"
            };
            let spoken = match &target {
                Target::One(i, step) if step.can_undo() => format!("{caption}, step {}. {}", i + 1, step.description()),
                Target::All(list) if confirm => format!("Confirm. {}", undo_label(list)),
                _ => caption.to_string(),
            };
            ui::line_btn(&c.t, gpui::SharedString::from(id), 30.)
                .px(px(12.))
                .role(gpui::Role::Button)
                .aria_label(spoken)
                .child(caption)
                .on_click(c.cx.listener(move |v, _: &ClickEvent, _, cx| {
                    let Some(s) = v.setup.as_mut().filter(|s| !s.saving && s.page == Page::SoFar) else { return };
                    let Some(index) = target.index(&s.undo) else { return };
                    if confirm && s.undo_ask.as_ref() == Some(&target) {
                        s.undo_ask = None;
                        s.undo_notes.clear();
                        v.remember_setup(cx);
                        v.undo_next(index, target.clone(), cx);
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
                    .when(matches!(step, Change::Pair { .. }), |d| {
                        let Change::Pair { name, kind, tag, paired } = step else { return d };
                        let device = pairing_label(name, kind, *tag, *paired);
                        let saved = step.clone();
                        let id = gpui::SharedString::from(format!("keep-paired-{i}"));
                        d.child(
                            named(ui::line_btn(&c.t, id, 30.).px(px(12.)), "Keep paired")
                                .aria_label(format!("Keep paired, {device}"))
                                .on_click(c.cx.listener(move |v, _: &ClickEvent, _, cx| {
                                    let Some(s) = v.setup.as_mut().filter(|s| !s.saving && s.page == Page::SoFar)
                                    else {
                                        return;
                                    };
                                    if s.undo.get(i) != Some(&saved) {
                                        return;
                                    }
                                    s.undo.remove(i);
                                    s.undo_ask = None;
                                    v.remember_setup(cx);
                                    cx.notify();
                                })),
                        )
                    })
                    .when(!s.again && step.last_install(&s.undo), |d| {
                        d.child(action("undo-install".into(), "Stop and back up server", Target::One(i, step.clone())))
                    })
                    .when(step.can_undo(), |d| {
                        d.child(action(format!("undo-step-{i}"), "Undo", Target::One(i, step.clone())))
                    }),
            );
        }
        let pairs = s.undo.iter().filter(|step| matches!(step, Change::Pair { .. })).count();
        let changes = s.undo.iter().filter(|step| step.can_undo()).count();
        if changes <= 1 {
            return panel.into_any_element();
        }
        if pairs > 1 {
            panel = panel.child(action("undo-pairs".into(), "Unpair selected devices", Target::Pairs(s.undo.clone())));
            if pairs == changes {
                return panel.into_any_element();
            }
        }
        panel.child(action("undo-all".into(), undo_label(&s.undo), Target::All(s.undo.clone()))).into_any_element()
    }

    fn undo_next(&mut self, index: usize, target: Target, cx: &mut Context<Self>) {
        let Some(s) = &mut self.setup else { return };
        let Some(change) = s.undo.get(index).cloned() else { return };
        if !target.confirmed(index, &change)
            || (matches!(&change, Change::Install(_)) && (s.again || !change.last_install(&s.undo)))
        {
            s.undo_notes.push("The list changed. Review it before undoing more changes.".into());
            cx.notify();
            return;
        }
        if s.shot || cfg!(test) {
            return;
        }
        let app = self.app.read(cx);
        let core = app.core.clone();
        let base = s.base.clone();
        let old_keys = s.old_keys.clone();
        let after = s.paired_after;
        let node = app.node.clone();
        let known = app.keys.node.clone();
        let (session, pass) = (s.session.clone(), s.pass);
        // Keep the undo step until the local setting reaches disk. On retry
        // the in-memory value may already be right after a failed write.
        let local = change.local_notification().and_then(|restore| {
            self.app.update(cx, |a, cx| {
                a.settings.notify = Some(restore);
                cx.notify();
                a.track_settings()
            })
        });
        s.saving = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let job = change.clone();
            let ok = cx
                .background_executor()
                .spawn(async move {
                    match job {
                        Change::Server { .. } => false,
                        Change::Install(receipt) => receipt.undo(Os::this()),
                        Change::Pair { tag, name, kind, paired } => {
                            if !server_matches(core.server().as_deref(), &base) {
                                return false;
                            }
                            let local = if kind == "computer" { node.status().ok() } else { known };
                            let Ok(rows) = core.setup_devices_at(&base) else { return false };
                            match selected(&rows, tag, &name, &kind) {
                                Ok(None) => true,
                                Err(()) => false,
                                Ok(Some(id)) => {
                                    if !rows.iter().any(|p| {
                                        p.id == id && can_unpair(p, old_keys.as_deref(), local.as_ref(), after, paired)
                                    }) {
                                        return false;
                                    }
                                    if !server_matches(core.server().as_deref(), &base) {
                                        return false;
                                    }
                                    let _ = core.remove_device_at(&base, id);
                                    core.setup_devices_at(&base)
                                        .is_ok_and(|after| !after.iter().any(|p| setup_tag(&p.id) == tag))
                                }
                            }
                        }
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
                                return local_saved(local);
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
            let left = match &change {
                Change::Install(receipt) if !ok => {
                    let receipt = receipt.clone();
                    Some(cx.background_executor().spawn(async move { receipt.remaining(Os::this()) }).await)
                }
                _ => None,
            };
            let _ = this.update(cx, |v, cx| {
                let Some(s) = v.setup.as_mut().filter(|s| s.owns_save(&session, pass)) else { return };
                s.saving = false;
                if s.undo.get(index) != Some(&change) {
                    s.undo_notes.push("The list changed. Check what was undone before trying again.".into());
                    cx.notify();
                    return;
                }
                let desc = change.description();
                if ok {
                    s.undo.remove(index);
                    s.undo_notes.push(format!("Done. {desc}."));
                    match &change {
                        Change::Server { .. } => return,
                        Change::Install(_) => {
                            s.installed = false;
                            s.from = Page::Checks;
                            s.restore = None;
                            s.choices = None;
                            s.install = Install::new(&hostsetup::plan(s.os, s.hub()));
                            s.undo_notes.clear();
                            s.undo_notes.push(
                                "Home server stopped. We added .setup-backup to each listed file or folder name."
                                    .into(),
                            );
                        }
                        Change::Pair { tag, .. } => {
                            s.pair_revision += 1;
                            s.phones.retain(|p| setup_tag(&p.id) != *tag);
                            s.paired.retain(|p| setup_tag(&p.id) != *tag);
                            v.app.update(cx, |a, cx| a.refresh(cx));
                        }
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
                } else if let Some(left) = left {
                    s.undo_notes.push(left);
                } else if matches!(&target, Target::Pairs(_)) {
                    s.undo_notes.push(format!("Couldn’t confirm this change. {desc}. Check Devices before retrying."));
                } else {
                    s.undo_notes.push(format!(
                        "Couldn’t confirm this step. {desc}. Check the changes still listed, then choose Undo again."
                    ));
                }
                v.remember_setup(cx);
                cx.notify();
                if let Some(next) = target.next(index).filter(|_| ok || matches!(&target, Target::Pairs(_))) {
                    v.undo_next(next, target, cx);
                }
            });
        })
        .detach();
    }
}

fn local_saved(receipt: Option<crate::save::Receipt>) -> bool {
    receipt.is_some_and(|r| crate::save::before_send([r]).is_ok())
}

#[test]
fn local_undo_requires_a_successful_settings_write() {
    let switch = |key: &str, on| Change::Switch { key: key.into(), label: "Alerts".into(), on };
    assert_eq!(switch(hostsetup::HERE, true).local_notification(), Some(false));
    assert_eq!(switch(hostsetup::HERE, false).local_notification(), Some(true));
    assert_eq!(switch("notifications", true).local_notification(), None);
    assert!(!local_saved(None));
    assert!(!local_saved(Some(crate::save::Receipt::failed())));
}

#[test]
fn undo_preview_reverses_both_switch_directions() {
    let change = |on| Change::Switch { key: "here".into(), label: "Alerts".into(), on };
    assert_eq!(change(true).description(), "Turn Alerts off");
    assert_eq!(change(false).description(), "Turn Alerts on");
}

#[test]
fn only_a_separate_final_confirmation_can_stop_a_new_server() {
    let receipt = serde_json::from_str(r#"[["service","v4-test"]]"#).unwrap();
    let install = Change::Install(receipt);
    let mut steps = vec![install.clone()];
    let stop = Target::One(0, install);
    assert_eq!(undo_label(&steps), "Undo changes and keep server running");
    assert_eq!(undo_label(&[]), "Undo listed changes");
    assert_eq!(stop.index(&steps), Some(0));
    assert_eq!(Target::All(steps.clone()).index(&steps), None);
    record_switch(&mut steps, "a", "Alerts", true);
    assert_eq!(stop.index(&steps), None);
    let all = Target::All(steps.clone());
    assert_eq!(all.index(&steps), Some(1));
    assert!(!all.confirmed(0, &steps[0]));
    assert!(all.confirmed(1, &steps[1]));
    assert_eq!(all.next(1), None);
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
    assert!(all.confirmed(0, &steps[0]));
    assert!(!all.confirmed(0, &steps[1]));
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

#[test]
fn unpair_selected_skips_settings_and_does_not_repeat_failed_steps() {
    let pair = |tag| Change::Pair { tag, name: "Tablet".into(), kind: "phone".into(), paired: 10 };
    let option = Change::Switch { key: "here".into(), label: "Alerts".into(), on: true };
    let mut steps = vec![option.clone(), pair(1), option.clone(), pair(2), option.clone()];
    let target = Target::Pairs(steps.clone());
    assert_eq!(target.index(&steps), Some(3));
    assert_eq!(target.next(3), Some(1));
    assert_eq!(target.next(1), None);
    steps.remove(1);
    assert_eq!(target.index(&steps), None);
    let retry = Target::Pairs(steps.clone());
    assert_eq!(retry.index(&steps), Some(2));
    steps.remove(2);
    assert_eq!(Target::Pairs(steps.clone()).index(&steps), None);
    assert_eq!(steps, vec![option.clone(), option.clone(), option]);
}
