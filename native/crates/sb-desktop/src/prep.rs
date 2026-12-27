//! Project preparation sheet (#226): inspect setup files read-only, show exact project-scoped commands,
//! report missing keys/accounts by name only, and run ONLY after an explicit click on "Approve and run".

use gpui::{
    AnyElement, ClickEvent, Context, Entity, EventEmitter, FontWeight, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Window, div, prelude::*, px, relative,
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
            running: false,
            plan: None,
            run_result: None,
            error: None,
        };
        me.load(cx);
        me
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
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.prep_plan(&m, &f, p.as_deref()) }).await;
            let _ = this.update(cx, |me, cx| {
                me.loading = false;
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

    fn approve_and_run(&mut self, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let Some(req) = self.plan.as_ref().and_then(|p| p.approval_request()) else {
            return;
        };
        self.running = true;
        self.error = None;
        cx.notify();
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.prep_run(&req) }).await;
            let _ = this.update(cx, |me, cx| {
                me.running = false;
                match res {
                    Ok(out) => {
                        if let Some(p) = me.plan.as_mut() {
                            p.ready = out.ready;
                            p.needs_approval = !out.ready;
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
            return body.child(ui::wrap(plan.note.clone()).text_size(px(13.)).text_color(t.dim)).into_any_element();
        }
        if let Some(src) = &plan.needs_copy_from {
            body = body.child(div().p(px(10.)).rounded(px(8.)).bg(well).text_size(px(12.5)).text_color(t.ink).child(
                format!(
                    "This project is not on {} yet. Inspected {} ({}) read-only.",
                    plan.label, src.label, src.folder
                ),
            ));
        }
        if plan.ready {
            body = body.child(
                div()
                    .p(px(10.))
                    .rounded(px(8.))
                    .bg(well)
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.warm)
                    .child(format!("{} is ready for this project. New chats start without waiting.", plan.label)),
            );
        }
        if !plan.setup_files.is_empty() {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(ui::lbl("Setup files found", t.faint))
                    .child(ui::wrap(plan.setup_files.join(", ")).text_size(px(12.5)).text_color(t.dim)),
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
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.ink)
                                .child(step.label.clone()),
                        )
                        .child(
                            ui::wrap(format!("{:?}", step.command))
                                .font_family(NUM)
                                .text_size(px(12.))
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
                list = list
                    .child(ui::wrap(format!("{} ({})", sk.display, sk.reason)).text_size(px(12.)).text_color(t.cold));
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
                    .child(ui::wrap(plan.missing_keys.join(", ")).text_size(px(12.5)).text_color(t.cold)),
            );
        }
        if !plan.missing_tools.is_empty() {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(ui::lbl("Missing tools on this computer", t.faint))
                    .child(ui::wrap(plan.missing_tools.join(", ")).text_size(px(12.5)).text_color(t.cold)),
            );
        }
        if !plan.missing_accounts.is_empty() {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(ui::lbl("Missing signed-in accounts", t.faint))
                    .child(ui::wrap(plan.missing_accounts.join(", ")).text_size(px(12.5)).text_color(t.cold)),
            );
        }
        body = body.child(ui::wrap(plan.note.clone()).text_size(px(12.)).text_color(t.faint));

        if let Some(res) = &self.run_result {
            let mut rbox = div().flex().flex_col().gap(px(4.)).child(ui::lbl("Run results", t.faint));
            for r in &res.results {
                let code = r.exit_code.map(|c| format!("exit {c}")).unwrap_or_else(|| "stopped".into());
                rbox = rbox.child(
                    div()
                        .p(px(6.))
                        .rounded(px(6.))
                        .bg(well)
                        .text_size(px(12.))
                        .text_color(if r.ok { t.warm } else { t.bad })
                        .child(format!("{} ({code})", r.display)),
                );
            }
            body = body.child(rbox);
        }

        let can_approve = plan.can_approve() && !self.running;
        let mut actions = div().pt(px(6.)).flex().items_center().justify_end().gap(px(8.));
        actions = actions.child(ui::ghost(t, "prep-refresh", Some("Refresh"), None).on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                if !this.running {
                    this.load(cx);
                }
            },
        )));
        if plan.can_approve() {
            let reviewed = plan.plan_hash.clone();
            actions = actions.child(
                ui::primary_btn(t, "prep-approve", 32.)
                    .when(!can_approve, |d| d.opacity(ui::OFF))
                    .child(if self.running { "Preparing..." } else { "Approve and run" })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if this.plan.as_ref().is_some_and(|p| p.plan_hash == reviewed) {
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

impl Render for PrepModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let well = if t.dark { t.bg2 } else { t.bg };
        let label = self.app.read(cx).snap.label_of(&self.machine).unwrap_or_else(|| self.machine.clone());
        let mut card = div().p(px(20.)).flex().flex_col().gap(px(12.)).bg(t.panel).text_color(t.ink).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(16.))
                                .line_height(relative(1.3))
                                .font_weight(FontWeight::BOLD)
                                .child(format!("Prepare {label}")),
                        )
                        .child(div().text_size(px(12.5)).text_color(t.faint).child(self.folder.clone())),
                )
                .child(
                    ui::icon_btn(&t, "prep-x", "close", 26.)
                        .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(PrepEvent::Close))),
                ),
        );

        if let Some(err) = &self.error {
            card = card.child(
                div().p(px(10.)).rounded(px(8.)).bg(well).text_size(px(12.5)).text_color(t.bad).child(err.clone()),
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
