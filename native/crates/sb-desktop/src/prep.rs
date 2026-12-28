//! Project preparation sheet (#226): inspect setup files read-only, show exact project-scoped commands,
//! report missing keys/accounts by name only, and run ONLY after an explicit click on "Approve and run".

use gpui::{
    AnyElement, ClickEvent, Context, Entity, EventEmitter, FontWeight, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::*, px, relative,
};
use sb_core::prep::{PrepPlan, PrepRunResult};

use crate::state::AppState;
use crate::theme::{NUM, Theme};
use crate::ui;

pub enum PrepEvent {
    Close,
}

pub struct PrepModal {
    app: Entity<AppState>,
    machine: String,
    folder: String,
    project: Option<String>,
    loading: bool,
    load_id: u64,
    running: bool,
    plan: Option<PrepPlan>,
    run_result: Option<PrepRunResult>,
    error: Option<String>,
}

impl EventEmitter<PrepEvent> for PrepModal {}

impl PrepModal {
    pub fn new(
        app: Entity<AppState>,
        machine: String,
        folder: String,
        project: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut me = Self {
            app,
            machine,
            folder,
            project,
            loading: false,
            load_id: 0,
            running: false,
            plan: None,
            run_result: None,
            error: None,
        };
        me.load(cx);
        me
    }

    pub fn select_copy(&mut self, machine: String, folder: String, cx: &mut Context<Self>) {
        if self.running || (self.machine == machine && self.folder == folder) {
            return;
        }
        self.machine = machine;
        self.folder = folder;
        self.loading = false;
        self.load(cx);
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.running {
            return;
        }
        self.plan = None;
        self.run_result = None;
        self.loading = true;
        self.error = None;
        cx.notify();
        let core = self.app.read(cx).core.clone();
        let m = self.machine.clone();
        let f = self.folder.clone();
        let p = self.project.clone();
        self.load_id += 1;
        let id = self.load_id;
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.prep_plan(&m, &f, p.as_deref()) }).await;
            let _ = this.update(cx, |me, cx| {
                if !me.finish_load(id) {
                    return;
                }
                match res {
                    Ok(plan) => {
                        me.plan = Some(plan);
                        me.error = None;
                    }
                    Err(e) => me.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // Switching away and back can leave two replies for the same folder in flight.
    fn finish_load(&mut self, id: u64) -> bool {
        if self.load_id != id || !self.loading {
            return false;
        }
        self.loading = false;
        true
    }

    fn approve_and_run(&mut self, cx: &mut Context<Self>) {
        if self.running || self.error.is_some() {
            return;
        }
        let Some(req) = self.plan.as_ref().and_then(|p| p.approval_request()) else {
            return;
        };
        let app = self.app.clone();
        let key = format!("prep:{:?}", (&req.machine, &req.folder));
        let Some(id) = app.update(cx, |a, _| a.retry_id(&key, serde_json::json!(req))) else {
            self.error = Some("A previous setup may have run. Check the destination before approving again.".into());
            cx.notify();
            return;
        };
        self.running = true;
        self.run_result = None;
        self.error = None;
        cx.notify();
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let receipt = id.clone();
            let res = cx.background_executor().spawn(async move { core.prep_run(&req, &receipt) }).await;
            if !matches!(sb_core::talk::outcome(&res), sb_core::talk::Outcome::Unsure) {
                app.update(cx, |a, _| a.finish_retry(&key, &id));
            }
            let _ = this.update(cx, |me, cx| {
                me.running = false;
                match res {
                    Ok(out) => {
                        if let Some(p) = me.plan.as_mut() {
                            if p.needs_copy_from.is_some() && !out.folder.is_empty() {
                                me.folder = out.folder.clone();
                                p.folder = out.folder.clone();
                                p.needs_copy_from = None;
                            }
                            p.ready = out.ready;
                            p.needs_approval = false;
                            p.missing_keys = out.missing_keys.clone();
                            p.missing_tools = out.missing_tools.clone();
                            p.missing_accounts = out.missing_accounts.clone();
                        }
                        me.run_result = Some(out);
                        me.error = None;
                    }
                    Err(e) => {
                        me.error = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_plan(&self, t: &Theme, plan: &PrepPlan, cx: &mut Context<Self>) -> AnyElement {
        let well = if t.dark { t.bg2 } else { t.bg };
        let mut body = div().flex().flex_col().gap(px(12.));
        if !plan.supported {
            return body
                .child(ui::wrap(plan.note.clone()).text_size(crate::ui::font(13.)).text_color(t.dim))
                .into_any_element();
        }
        let state = prep_state(
            self.running,
            plan.needs_copy_from.is_some(),
            self.error.is_some(),
            plan.ready,
            self.run_result.is_some(),
        );
        let mut destination = if plan.label.is_empty() { self.machine.clone() } else { plan.label.clone() };
        if !plan.folder.is_empty() {
            destination.push_str(&format!(" ({})", plan.folder));
        }
        body =
            body.child(ui::wrap(format!("{state}: {destination}")).text_size(crate::ui::font(13.)).text_color(t.ink));
        if let Some(src) = &plan.needs_copy_from {
            body = body.child(
                div().p(px(10.)).rounded(px(8.)).bg(well).text_size(crate::ui::font(12.5)).text_color(t.ink).child(
                    format!(
                        "Copy to {} from {} ({}). The source was checked without changing it.",
                        plan.label, src.label, src.folder
                    ),
                ),
            );
            if !src.included_ignored.is_empty() {
                body = body.child(ui::wrap(format!("Ignored files included when copying: {:?}", src.included_ignored)));
            }
        }
        if plan.ready {
            body = body.child(
                div()
                    .p(px(10.))
                    .rounded(px(8.))
                    .bg(well)
                    .text_size(crate::ui::font(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.warm)
                    .child(format!("Prepared {} on {}.", plan.folder, plan.label)),
            );
        }
        if !plan.setup_files.is_empty() {
            body =
                body.child(
                    div().flex().flex_col().gap(px(4.)).child(ui::lbl("Setup files found", t.faint)).child(
                        ui::wrap(plan.setup_files.join(", ")).text_size(crate::ui::font(12.5)).text_color(t.dim),
                    ),
                );
        }
        if !plan.steps.is_empty() {
            let mut list = div().flex().flex_col().gap(px(6.)).child(ui::lbl("Exact commands to run", t.faint));
            for step in &plan.steps {
                list = list.child(
                    div()
                        .p(px(8.))
                        .rounded(px(6.))
                        .bg(well)
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(crate::ui::font(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.ink)
                                .child(step.label.clone()),
                        )
                        .child(
                            ui::wrap(format!("{:?}", step.command))
                                .font_family(NUM)
                                .text_size(crate::ui::font(12.))
                                .text_color(t.dim),
                        ),
                );
            }
            body = body.child(list);
        }
        if !plan.skipped_commands.is_empty() {
            let mut list =
                div().flex().flex_col().gap(px(4.)).child(ui::lbl("Skipped (not run automatically)", t.faint));
            for sk in &plan.skipped_commands {
                list = list.child(
                    ui::wrap(format!("{} ({})", sk.display, sk.reason))
                        .text_size(crate::ui::font(12.))
                        .text_color(t.cold),
                );
            }
            body = body.child(list);
        }
        if !plan.missing_keys.is_empty() {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(ui::lbl("Missing environment keys (names only)", t.faint))
                    .child(ui::wrap(plan.missing_keys.join(", ")).text_size(crate::ui::font(12.5)).text_color(t.cold)),
            );
        }
        if !plan.missing_tools.is_empty() {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(ui::lbl("Missing tools on this computer", t.faint))
                    .child(ui::wrap(plan.missing_tools.join(", ")).text_size(crate::ui::font(12.5)).text_color(t.cold)),
            );
        }
        if !plan.missing_accounts.is_empty() {
            body = body.child(
                div().flex().flex_col().gap(px(4.)).child(ui::lbl("Missing signed-in accounts", t.faint)).child(
                    ui::wrap(plan.missing_accounts.join(", ")).text_size(crate::ui::font(12.5)).text_color(t.cold),
                ),
            );
        }
        body = body.child(ui::wrap(plan.note.clone()).text_size(crate::ui::font(12.)).text_color(t.faint));

        if let Some(res) = &self.run_result {
            let mut rbox = div().flex().flex_col().gap(px(4.)).child(ui::lbl("Run results", t.faint));
            for r in &res.results {
                let code = r.exit_code.map(|c| format!("exit {c}")).unwrap_or_else(|| "stopped".into());
                rbox = rbox.child(
                    div()
                        .p(px(6.))
                        .rounded(px(6.))
                        .bg(well)
                        .text_size(crate::ui::font(12.))
                        .text_color(if r.ok { t.warm } else { t.bad })
                        .child(format!("{} ({code})", r.display)),
                );
            }
            body = body.child(rbox);
        }

        let can_approve = plan.can_approve() && !self.running && self.error.is_none();
        let mut actions = div().pt(px(6.)).flex().flex_wrap().items_center().justify_end().gap(px(8.));
        actions = actions.child(
            ui::ghost(t, "prep-refresh", Some(if self.error.is_some() { "Check again" } else { "Refresh" }), None)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    if !this.running {
                        this.load(cx);
                    }
                })),
        );
        if plan.can_approve() && self.error.is_none() {
            let reviewed = plan.approval_request();
            let approve_label = if self.running {
                "Preparing..."
            } else if plan.needs_copy_from.is_some() && plan.steps.is_empty() {
                "Approve and copy"
            } else if plan.needs_copy_from.is_some() {
                "Approve, copy, and run"
            } else {
                "Approve and run"
            };
            actions = actions.child(
                ui::primary_btn(t, "prep-approve", 32.)
                    .when(!can_approve, |d| d.opacity(ui::OFF))
                    .child(approve_label)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if this.plan.as_ref().and_then(PrepPlan::approval_request) == reviewed {
                            this.approve_and_run(cx);
                        }
                    })),
            );
        }
        actions = actions.child(
            ui::ghost(t, "prep-close", Some("Close"), None)
                .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(PrepEvent::Close))),
        );
        body.child(actions).into_any_element()
    }
}

#[cfg(test)]
#[gpui::test]
fn returning_to_a_copy_ignores_its_first_plan(cx: &mut gpui::TestAppContext) {
    let app = cx.update(crate::state::init_for_test);
    let w = cx.add_window(|_, cx| PrepModal::new(app.clone(), "first".into(), "work".into(), None, cx));
    w.update(cx, |me, _, cx| {
        let first = me.load_id;
        me.select_copy("other".into(), "work".into(), cx);
        me.select_copy("first".into(), "work".into(), cx);
        assert!(!me.finish_load(first));
        assert!(me.loading);
        assert!(me.finish_load(me.load_id));
        assert!(!me.finish_load(first));
    })
    .unwrap();
}

fn prep_state(running: bool, copy: bool, error: bool, ready: bool, attempted: bool) -> &'static str {
    if running {
        if copy { "Copying and preparing" } else { "Preparing" }
    } else if error {
        "Could not confirm setup. Check again before retrying"
    } else if ready {
        "Ready"
    } else if attempted {
        "Setup incomplete"
    } else {
        "Review setup"
    }
}

#[test]
fn copy_progress_waits_for_confirmation() {
    assert_eq!(prep_state(true, true, false, false, false), "Copying and preparing");
    assert!(prep_state(false, true, true, false, false).contains("Check again"));
    assert_eq!(prep_state(false, false, false, false, true), "Setup incomplete");
    assert_eq!(prep_state(false, false, false, true, true), "Ready");
}

fn prep_supported(features: &[String], first_copy: bool) -> bool {
    features.iter().any(|f| f == "project_prep")
        && (!first_copy || ["workspace_snap", "prep_copy"].iter().all(|w| features.iter().any(|f| f == w)))
}

#[test]
fn a_first_copy_needs_both_capabilities() {
    assert!(!prep_supported(&[], false));
    assert!(prep_supported(&["project_prep".into()], false));
    assert!(!prep_supported(&["project_prep".into()], true));
    assert!(!prep_supported(&["project_prep".into(), "workspace_snap".into()], true));
    assert!(prep_supported(&["project_prep".into(), "workspace_snap".into(), "prep_copy".into()], true));
}

fn show_copy_picker(copies: usize, other_targets: usize) -> bool {
    copies > 1 || (copies > 0 && other_targets > 0)
}

#[test]
fn copy_picker_shows_existing_copy_when_another_computer_is_offered() {
    assert!(!show_copy_picker(0, 0));
    assert!(!show_copy_picker(0, 2));
    assert!(!show_copy_picker(1, 0));
    assert!(show_copy_picker(1, 1));
    assert!(show_copy_picker(2, 0));
}

impl Render for PrepModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let well = if t.dark { t.bg2 } else { t.bg };
        let (label, copies, other_targets) = {
            let snap = &self.app.read(cx).snap;
            let copies = snap.project_copies(self.project.as_deref(), &self.machine, &self.folder);
            let others: Vec<(String, String, bool)> = if self.project.is_some() {
                snap.machines
                    .iter()
                    .filter(|m| !m.is_offline() && !copies.iter().any(|c| c.machine == m.name))
                    .map(|m| (m.name.clone(), m.label.clone(), prep_supported(&m.features, true)))
                    .collect()
            } else {
                Vec::new()
            };
            (snap.label_of(&self.machine).unwrap_or_else(|| self.machine.clone()), copies, others)
        };
        let mut card = div().p(px(20.)).flex().flex_col().gap(px(12.)).bg(t.panel).text_color(t.ink).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(crate::ui::font(16.))
                                .line_height(relative(1.3))
                                .font_weight(FontWeight::BOLD)
                                .child(format!("Prepare {label}")),
                        )
                        .child(div().text_size(crate::ui::font(12.5)).text_color(t.faint).child(self.folder.clone())),
                )
                .child(
                    ui::icon_btn(&t, "prep-x", "close", 26.)
                        .aria_label("Close preparation")
                        .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(PrepEvent::Close))),
                ),
        );

        if show_copy_picker(copies.len(), other_targets.len()) {
            let mut row = div().flex().flex_wrap().items_center().gap(px(6.));
            for (i, cp) in copies.into_iter().enumerate() {
                let selected = cp.machine == self.machine && cp.folder == self.folder;
                let cm = cp.machine.clone();
                let cf = cp.folder.clone();
                let state = self.app.read(cx).snap.machine(&cm);
                let why = match state {
                    Some(m) if !m.is_offline() && !prep_supported(&m.features, false) => {
                        Some("Update Switchboard to prepare this copy")
                    }
                    Some(m) if !m.is_offline() => None,
                    _ => Some("Offline"),
                };
                if let Some(why) = why {
                    row = row.child(
                        ui::wrap(format!("{}: {why}", cp.label)).text_size(crate::ui::font(12.)).text_color(t.dim),
                    );
                    continue;
                }
                let caption = format!("{}: {}", cp.label, cp.folder);
                row = row.child(
                    ui::ghost(&t, SharedString::from(format!("prep-copy-{i}")), None, None)
                        .h(crate::ui::font(26.))
                        .text_size(crate::ui::font(12.))
                        .when(selected, |d| d.bg(t.press))
                        .when(self.running && !selected, |d| d.opacity(ui::OFF))
                        .child(ui::machine_icon(&cm, 14., t.dim))
                        .max_w_full()
                        .aria_label(caption.clone())
                        .tooltip(ui::tip_text(caption.clone()))
                        .child(ui::line(caption))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.select_copy(cm.clone(), cf.clone(), cx);
                        })),
                );
            }
            card =
                card.child(div().flex().flex_col().gap(px(4.)).child(ui::lbl("Copy to prepare", t.faint)).child(row));
        }
        if !other_targets.is_empty() {
            let mut row = div().flex().flex_wrap().items_center().gap(px(6.));
            for (i, (om, olabel, supported)) in other_targets.into_iter().enumerate() {
                if !supported {
                    row = row.child(
                        ui::wrap(format!("{olabel}: Update Switchboard to copy here"))
                            .text_size(crate::ui::font(12.))
                            .text_color(t.dim),
                    );
                    continue;
                }
                let selected = om == self.machine && self.folder.is_empty();
                row = row.child(
                    ui::ghost(&t, SharedString::from(format!("prep-other-{i}")), None, None)
                        .h(crate::ui::font(26.))
                        .text_size(crate::ui::font(12.))
                        .when(selected, |d| d.bg(t.press))
                        .when(self.running && !selected, |d| d.opacity(ui::OFF))
                        .child(ui::machine_icon(&om, 14., t.dim))
                        .max_w_full()
                        .aria_label(format!("Copy to {olabel}"))
                        .tooltip(ui::tip_text(format!("Copy to {olabel}")))
                        .child(ui::line(format!("Copy to {olabel}")))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.select_copy(om.clone(), String::new(), cx);
                        })),
                );
            }
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(ui::lbl("Copy and prepare on another computer", t.faint))
                    .child(row),
            );
        }

        if let Some(err) = &self.error {
            card = card.child(
                div()
                    .p(px(10.))
                    .rounded(px(8.))
                    .bg(well)
                    .text_size(crate::ui::font(12.5))
                    .text_color(t.bad)
                    .child(err.clone()),
            );
        }

        if self.loading {
            card = card.child(ui::loading(&t, "prep-load", "Checking project setup files..."));
        } else if let Some(plan) = &self.plan {
            card = card.child(self.render_plan(&t, plan, cx));
        } else {
            card = card.child(
                div().flex().justify_end().child(
                    ui::ghost(&t, "prep-retry", Some("Try again"), None)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.load(cx))),
                ),
            );
        }
        card
    }
}
