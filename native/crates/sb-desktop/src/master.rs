//! One job, refreshed only with a new board snapshot while its sheet is open.
use gpui::{
    AnyElement, AppContext, ClickEvent, Context, Entity, EventEmitter, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::*, px,
};
use gpui_base::input::{Input, InputState};
use sb_core::master::{self, GROUPS, rows, text};
use serde_json::{Value, json};

use crate::{changes, changes_view, state::AppState, theme::Theme, ui};

pub enum Event {
    Close,
    Chat(String, String),
}

impl EventEmitter<Event> for Page {}

pub struct Page {
    app: Entity<AppState>,
    home: Option<String>,
    scope: String,
    id: String,
    job: std::sync::Arc<Value>,
    comparison: Option<String>,
    pictures: Vec<std::sync::Arc<gpui::RenderImage>>,
    history: Vec<(String, std::sync::Arc<gpui::RenderImage>)>,
    show_history: bool,
    visible: [usize; 6],
    seq: u64,
    pending: Option<&'static str>,
    error: Option<String>,
    invalid: Option<&'static str>,
    confirm: bool,
    plan: bool,
    editing_plan: Option<String>,
    folded: [bool; 6],
    expanded: Option<String>,
    number: Entity<InputState>,
    retries: Entity<InputState>,
    repo: Entity<InputState>,
    selection: Entity<InputState>,
    tasks: Entity<InputState>,
    command: Entity<InputState>,
    comments: bool,
    creating: bool,
    goal: Entity<InputState>,
    folder: Entity<InputState>,
    branch: Entity<InputState>,
    total: Entity<InputState>,
    concurrent: Entity<InputState>,
    budgets: [Entity<InputState>; 5],
    plan_tasks: Entity<InputState>,
    computer: String,
    agent: &'static str,
    allow_home: bool,
    one_machine: bool,
    github: bool,
    proposed: Value,
    estimate: Value,
    submitted: bool,
    scroll: ScrollHandle,
    changes: Option<(Entity<changes_view::View>, Subscription)>,
    _board: Subscription,
}

fn clear_create_draft(creating: &mut bool, submitted: &mut bool, proposed: &mut Value, estimate: &mut Value) {
    *creating = false;
    *submitted = false;
    *proposed = Value::Null;
    *estimate = Value::Null;
}

impl Page {
    pub fn new(app: Entity<AppState>, id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let board = cx.subscribe(&app, |this: &mut Self, _, _: &crate::state::BoardFetched, cx| {
            if this.changes.is_none() && this.error.is_none() {
                this.request("", json!({}), cx);
            }
            cx.notify();
        });
        let home = app.read(cx).core.server();
        let scope = app.read(cx).chat_home();
        let number = cx.new(|cx| InputState::new(window, cx).placeholder("Number"));
        let mut page = Self {
            app,
            home,
            scope,
            id,
            job: std::sync::Arc::new(Value::Null),
            comparison: None,
            pictures: Vec::new(),
            history: Vec::new(),
            show_history: false,
            visible: [10; 6],
            seq: 0,
            pending: None,
            error: None,
            invalid: None,
            confirm: false,
            plan: false,
            editing_plan: None,
            folded: [false, false, false, false, false, true],
            expanded: None,
            comments: false,
            creating: false,
            goal: cx.new(|cx| InputState::new(window, cx).placeholder("Goal")),
            folder: cx.new(|cx| InputState::new(window, cx).placeholder("Project in the shared folder")),
            branch: cx.new(|cx| InputState::new(window, cx).placeholder("Integration branch")),
            total: cx.new(|cx| InputState::new(window, cx).placeholder("Total workers")),
            concurrent: cx.new(|cx| InputState::new(window, cx).placeholder("Workers at once")),
            budgets: master::JOB_LIMITS.map(|_| cx.new(|cx| InputState::new(window, cx).placeholder("No limit"))),
            plan_tasks: cx.new(|cx| InputState::new(window, cx).placeholder("Optional tasks separated by commas")),
            computer: String::new(),
            agent: "",
            allow_home: false,
            one_machine: false,
            github: false,
            proposed: Value::Null,
            estimate: Value::Null,
            submitted: false,
            retries: cx.new(|cx| InputState::new(window, cx).placeholder("Retries")),
            repo: cx.new(|cx| InputState::new(window, cx).placeholder("Owner/repository")),
            tasks: cx.new(|cx| InputState::new(window, cx).placeholder("Tasks separated by commas")),
            selection: cx.new(|cx| InputState::new(window, cx).placeholder("Label or numbers")),
            command: cx.new(|cx| InputState::new(window, cx).placeholder("Command for this folder")),
            number,
            scroll: ScrollHandle::new(),
            changes: None,
            _board: board,
        };
        page.request("", json!({}), cx);
        page
    }

    fn current(&self, cx: &gpui::App) -> bool {
        let app = self.app.read(cx);
        same_home(&self.scope, self.home.as_deref(), &app.settings.chat_scope, app.core.server().as_deref())
    }

    fn request(&mut self, op: &'static str, body: Value, cx: &mut Context<Self>) {
        let Some(home) = self.home.clone() else { return };
        if (self.id.is_empty() && !matches!(op, "estimate" | "create")) || request_blocked(self.pending, op) {
            return;
        }
        let core = self.app.read(cx).core.clone();
        if !self.current(cx) {
            return;
        }
        let id = self.id.clone();
        // Compare on the worker without copying all the encoded pictures on each board refresh.
        let previous = self.job.clone();
        let compare = body["merge"].as_str().filter(|_| body["action"] == "inspect_conflict").map(str::to_owned);
        // A click can overtake a refresh. Never let its older reply undo the change.
        self.seq += 1;
        let seq = self.seq;
        self.pending = Some(op);
        if op == "create" {
            self.submitted = true;
        }
        if !op.is_empty() {
            self.confirm = false;
            self.invalid = None;
        }
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    core.master_job(&home, &id, op, &body).map(|job| {
                        if same_pictures(&job, &previous) {
                            return (job, None);
                        }
                        let history = rows(&job, "picture_history")
                            .iter()
                            .take(8)
                            .filter_map(|item| {
                                let head = text(item, "head").chars().take(12).collect::<String>();
                                Some((head, thumbnail(item["picture"].as_str()?)?))
                            })
                            .collect::<Vec<_>>();
                        let images = rows(&job["final_report"], "pictures")
                            .iter()
                            .take(8)
                            .filter_map(|item| thumbnail(item.as_str()?))
                            .collect::<Vec<_>>();
                        (job, Some((images, history)))
                    })
                })
                .await;
            let _ = this.update(cx, |page, cx| {
                if page.seq != seq {
                    return;
                }
                page.pending = None;
                match result {
                    Ok((job, images)) => {
                        if op == "estimate" {
                            page.estimate = job;
                            cx.notify();
                            return;
                        }
                        if op == "create" {
                            page.id = text(&job, "id").to_owned();
                            page.scroll = ScrollHandle::new();
                            clear_create_draft(
                                &mut page.creating,
                                &mut page.submitted,
                                &mut page.proposed,
                                &mut page.estimate,
                            );
                        }
                        if let Some(id) = compare {
                            page.comparison = comparison(&job, &id);
                        }
                        page.job = std::sync::Arc::new(job);
                        if let Some((current, history)) = images {
                            for old in std::mem::replace(&mut page.pictures, current) {
                                cx.drop_image(old, None);
                            }
                            for (_, old) in std::mem::replace(&mut page.history, history) {
                                cx.drop_image(old, None);
                            }
                        }
                    }
                    Err(e) => {
                        let what = if op == "create" {
                            "The job may have started. Retry here with the same request."
                        } else if op == "estimate" {
                            "Could not estimate the job."
                        } else if op.is_empty() {
                            "Could not refresh the job."
                        } else {
                            "Change unconfirmed. Reload before trying again."
                        };
                        page.error = Some(format!("{what} {e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn button(
        &self,
        t: &Theme,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        cx: &Context<Self>,
        click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let id: SharedString = id.into();
        let label: SharedString = label.into();
        ui::line_btn(t, id, 28.)
            .max_w_full()
            .aria_label(label.clone())
            .tooltip(ui::tip_text(label.to_string()))
            .child(ui::line(label))
            .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
                if page.current(cx) {
                    click(page, window, cx);
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    fn show_changes(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let line = cx.new(|cx| changes::Line::new(self.app.clone(), cx));
        let view = cx.new(|cx| {
            let mut view = changes_view::View::new(self.app.clone(), line, key, cx);
            view.from_job = true;
            view
        });
        let focus = view.read(cx).focus.clone();
        window.focus(&focus, cx);
        let sub = cx.subscribe(&view, |page, _, _: &changes_view::ChangesEvent, cx| {
            page.changes = None;
            cx.notify();
        });
        self.changes = Some((view, sub));
    }

    fn new_job(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let mut d = div().flex_none().flex().flex_col().gap(px(10.));
        if let Some(error) = &self.error {
            d = d.child(ui::wrap(error.clone()).text_color(t.bad));
        }
        if let Some(error) = self.invalid {
            d = d.child(ui::wrap(error).text_color(t.bad));
        }
        if self.pending.is_some() {
            return d.child("Waiting for the home computer…").into_any_element();
        }
        if !self.estimate.is_null() {
            let b = &self.proposed;
            let e = &self.estimate["estimate"];
            let count = |key: &str| b["limits"][key].as_u64().map_or_else(|| "unlimited".to_owned(), |n| n.to_string());
            d = d.child(ui::wrap(text(b, "goal").to_owned()))
                .child(ui::wrap(format!("{} on {}, {}, {}", self.agent, self.computer, text(b, "folder"), text(b, "base_branch"))))
                .child(ui::wrap(format!("Workers at once {}, total {}. Home workers {}.", count("max_workers"), count("total_workers"),
                    if self.allow_home { "allowed" } else { "excluded" })))
                .child(ui::wrap(format!("Rough estimate for {} workers, {} tokens and {} minutes. Reviews and retries can use more of your plans.",
                    e["planned_workers"], e["estimated_total_tokens"], e["estimated_minutes"])));
            for (key, label) in master::JOB_LIMITS {
                if let Some(n) = b["limits"][key].as_u64() {
                    d = d.child(ui::wrap(format!("{label}, {n}")));
                }
            }
            if self.one_machine {
                d = d.child("Workers use only the selected computer.");
            }
            if self.github {
                d = d.child(ui::wrap(format!(
                    "GitHub: {}, {}. The estimate uses a sample until issues load at start.",
                    text(b, "github"),
                    self.selection.read(cx).value()
                )));
            }
            for task in rows(b, "tasks") {
                d = d.child(ui::wrap(task.as_str().unwrap_or_default().to_owned()));
            }
            for warning in rows(&self.estimate, "warnings") {
                d = d.child(ui::wrap(warning.as_str().unwrap_or_default().to_owned()).text_color(t.bad));
            }
            if !self.submitted {
                d = d.child(self.button(t, "edit-plan", "Edit job", cx, |p, _, _| {
                    p.estimate = Value::Null;
                    p.error = None;
                    p.invalid = None;
                }));
            } else {
                d = d.child(self.button(t, "start-over", "Start over", cx, |p, _, _| {
                    clear_create_draft(&mut p.creating, &mut p.submitted, &mut p.proposed, &mut p.estimate);
                    p.creating = true;
                    p.error = None;
                    p.invalid = None;
                }));
            }
            for m in rows(e, "machines") {
                if m["allowed"] == true {
                    d = d.child(ui::wrap(format!("Available for workers: {}", text(m, "label"))));
                } else {
                    d = d.child(ui::wrap(text(m, "reason").to_owned()));
                }
            }
            let back = self.button(t, "back-jobs", "Back to jobs", cx, |p, _, _| p.creating = false);
            if !self.submitted && !rows(e, "machines").iter().any(|m| m["allowed"] == true) {
                return d.child(back).into_any_element();
            }
            if !self.submitted
                && self.estimate["plan_version"].as_u64().unwrap_or(0) >= 3
                && rows(b, "tasks").is_empty()
                && b["github"].is_null()
            {
                d = d.child(self.button(t, "plan-first", "Plan first, wait for my approval", cx, |p, _, cx| {
                    p.proposed["review_plan"] = true.into();
                    p.request("create", p.proposed.clone(), cx);
                }));
            }
            if !self.submitted && self.estimate["plan_version"].as_u64().unwrap_or(0) >= 3 && b["github"].is_string() {
                d = d.child(self.button(t, "combined-job", "Start job for one draft pull request", cx, |p, _, cx| {
                    p.proposed["combined_pr"] = true.into();
                    p.request("create", p.proposed.clone(), cx);
                }));
            }
            return d
                .child(self.button(
                    t,
                    "create-job",
                    if self.submitted { "Retry same start" } else { "Start job" },
                    cx,
                    |p, _, cx| {
                        p.request("create", p.proposed.clone(), cx);
                    },
                ))
                .child(back)
                .into_any_element();
        }
        d = d.child(self.field(t, &self.goal, 420.)).child("Master agent");
        for (key, name) in [("claude", "Claude Code"), ("codex", "Codex")] {
            let mark = if self.agent == key { "Selected: " } else { "" };
            d = d.child(self.button(t, key, format!("{mark}{name}"), cx, move |p, _, _| p.agent = key));
        }
        d = d.child("Computer for the master and integration branch");
        for m in &self.app.read(cx).snap.machines {
            if m.is_offline() || !m.features.iter().any(|f| f == "master_pinned") {
                continue;
            }
            let key = m.name.clone();
            let mark = if self.computer == key { "Selected: " } else { "" };
            d = d.child(self.button(t, format!("pick-{key}"), format!("{mark}{}", m.label), cx, move |p, _, _| {
                p.computer = key.clone()
            }));
        }
        d = d.child(self.button(
            t,
            "job-source",
            if self.github { "Use a plain list" } else { "Use GitHub issues" },
            cx,
            |p, _, _| p.github = !p.github,
        ));
        if self.github {
            d = d.child(self.field(t, &self.repo, 320.))
                .child("Enter issue numbers separated by commas or a label starting with @. Starting reads issues through GitHub CLI.")
                .child(self.field(t, &self.selection, 320.));
        } else {
            d = d.child("Leave tasks blank to review a plan from the master.").child(self.field(
                t,
                &self.plan_tasks,
                420.,
            ));
        }
        d.child(self.field(t, &self.folder, 360.))
            .child("Use the same project and branch on each computer. Choose a branch nobody has checked out. For one draft, start it at the latest commit on the GitHub default branch.")
            .child(self.field(t, &self.branch, 260.))
            .child(self.button(
                t,
                "one-machine",
                if self.one_machine { "Allow other computers" } else { "Use only this computer" },
                cx,
                |p, _, _| p.one_machine = !p.one_machine,
            ))
            .child("Leave a limit blank for no limit.")
            .child(self.field(t, &self.concurrent, 200.))
            .child(self.field(t, &self.total, 200.))
            .children(self.budgets.iter().zip(master::JOB_LIMITS).map(|(field, (_, label))| {
                div().flex().flex_wrap().items_center().gap(px(8.)).child(label).child(self.field(t, field, 140.))
            }))
            .child(self.button(
                t,
                "home-workers",
                if self.allow_home { "Exclude home workers" } else { "Allow home workers" },
                cx,
                |p, _, _| p.allow_home = !p.allow_home,
            ))
            .child(self.button(t, "preview", "Estimate job", cx, |p, _, cx| {
                if p.agent.is_empty() || p.computer.is_empty() {
                    p.invalid = Some("Choose a master agent and an online computer.");
                    return;
                }
                let value = |input: &Entity<InputState>| input.read(cx).value().to_string();
                let tasks = if p.github { String::new() } else { value(&p.plan_tasks) };
                let budgets = p.budgets.each_ref().map(value);
                match master::job_plan(
                    &value(&p.goal),
                    &value(&p.folder),
                    &value(&p.branch),
                    &tasks,
                    &value(&p.concurrent),
                    &value(&p.total),
                    budgets.each_ref().map(String::as_str),
                ) {
                    Ok(mut body) => {
                        if p.github {
                            let pick = value(&p.selection);
                            let pick = pick.trim();
                            let label = pick.strip_prefix('@');
                            let repo = value(&p.repo);
                            if repo.trim().is_empty() {
                                p.invalid = Some("Enter the GitHub owner and repository.");
                                return;
                            }
                            match master::issue_pick(&repo, label.unwrap_or(pick), label.is_some(), false) {
                                Ok(issues) => {
                                    for key in ["github", "label", "numbers"] {
                                        if !issues[key].is_null() {
                                            body[key] = issues[key].clone();
                                        }
                                    }
                                }
                                Err(e) => {
                                    p.invalid = Some(e);
                                    return;
                                }
                            }
                        }
                        body["one_machine"] = json!(p.one_machine);
                        body["machine"] = json!(p.computer);
                        body["agent"] = json!(p.agent);
                        body["limits"]["allow_home"] = json!(p.allow_home);
                        p.proposed = body.clone();
                        p.request("estimate", body, cx);
                    }
                    Err(e) => p.invalid = Some(e),
                }
            }))
            .child(self.button(t, "back-jobs", "Back to jobs", cx, |p, _, _| p.creating = false))
            .into_any_element()
    }

    fn controls(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let state = text(&self.job, "state");
        let mut bar = div().flex_none().flex().flex_wrap().items_center().gap(px(8.));
        let master = &self.job["master"];
        if let Some(key) = key(master) {
            let title = text(&self.job, "title").to_string();
            let reports = rows(&self.job, "workers")
                .iter()
                .filter(|w| w["state"] == "asked" && w["question"]["from_report"] == true)
                .count();
            let label = if reports > 0 {
                bar = bar.child(ui::wrap(format!("Worker reports with questions ({reports}). Name the workers your answer covers. Grant permissions in each worker chat.")));
                "Answer in master chat"
            } else {
                "Open master chat"
            };
            bar = bar.child(self.button(t, "master-chat", label, cx, move |_, _, cx| {
                cx.emit(Event::Chat(key.clone(), title.clone()));
            }));
        }
        let stop_only = self.error.is_some() || self.pending.is_some_and(|op| !op.is_empty());
        if request_blocked(self.pending, "stop") || state == "stopped" {
            return bar.into_any_element();
        }
        if !stop_only && state == "running" && text(master, "status") == "dead" {
            let expected = master["job"].clone();
            bar = bar.child(self.button(t, "replace-master", "Start a replacement master", cx, move |p, _, cx| {
                p.request("replace_master", json!({"expected_job":expected}), cx);
            }));
        }
        if self.confirm {
            return bar
                .child(ui::wrap("Stop the master and all workers? Their folders stay."))
                .child(self.button(t, "cancel-stop", "Cancel", cx, |p, _, _| p.confirm = false))
                .child(self.button(t, "stop-all", "Stop this job and its chats", cx, |p, _, cx| {
                    p.request("stop", json!({}), cx)
                }))
                .into_any_element();
        }
        if !stop_only && matches!(state, "running" | "paused") {
            let (op, label) = if state == "paused" { ("resume", "Resume job") } else { ("pause", "Pause job") };
            bar = bar.child(self.button(t, "pause-job", label, cx, move |p, _, cx| p.request(op, json!({}), cx)));
        }
        bar = bar.child(self.button(
            t,
            "stop-job",
            if state == "stopping" { "Retry stop…" } else { "Stop job…" },
            cx,
            |p, _, _| p.confirm = true,
        ));
        if state == "stopping" {
            return bar.child(ui::wrap("Some stops or merges are unconfirmed.")).into_any_element();
        }
        if stop_only || !matches!(state, "running" | "paused") {
            return bar.into_any_element();
        }
        let limits = &self.job["limits"];
        let cap = limits["max_workers"].as_u64().map_or_else(|| "No limit".into(), |n| n.to_string());
        let mut settings =
            div().flex().flex_wrap().items_center().gap(px(8.)).child(format!("Workers at once, {cap}")).child(
                div()
                    .w(px(94.))
                    .h(crate::ui::font(30.))
                    .flex()
                    .items_center()
                    .px(px(8.))
                    .rounded(px(ui::R_CTRL))
                    .bg(t.bg)
                    .border_1()
                    .border_color(t.line)
                    .child(Input::new(&self.number)),
            );
        for (id, title, clear) in [("set-cap", "Set limit", false), ("clear-cap", "No limit", true)] {
            let expected = limits.clone();
            settings = settings.child(self.button(t, id, title, cx, move |p, _, cx| {
                let value = p.number.read(cx).value().to_string();
                match master::limit_body(&expected, (!clear).then_some(value.as_str())) {
                    Ok(body) => p.request("limits", body, cx),
                    Err(e) => p.invalid = Some(e),
                }
            }));
        }
        for (key, label) in [("total_workers", "Total workers")].into_iter().chain(master::JOB_LIMITS) {
            if let Some(n) = limits[key].as_u64() {
                let expected = limits.clone();
                settings =
                    settings.child(self.button(t, key, format!("Remove limit: {label}, {n}"), cx, move |p, _, cx| {
                        let mut next = expected.clone();
                        if let Some(map) = next.as_object_mut() {
                            map.remove(key);
                            p.request("limits", json!({"limits":next,"expected_limits":expected}), cx);
                        }
                    }));
            }
        }
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(bar)
            .child(ui::wrap("Pausing blocks new workers and merges. Running workers continue.").text_color(t.dim))
            .child(settings)
            .when_some(self.invalid, |d, why| d.child(ui::wrap(why).text_color(t.bad)))
            .child(ui::wrap("The limit applies to new starts. Other job limits still apply.").text_color(t.dim))
            .into_any_element()
    }

    fn field(&self, t: &Theme, input: &Entity<InputState>, width: f32) -> gpui::Div {
        div()
            .w(px(width))
            .h(crate::ui::font(30.))
            .flex()
            .items_center()
            .px(px(8.))
            .rounded(px(ui::R_CTRL))
            .bg(t.bg)
            .border_1()
            .border_color(t.line)
            .child(Input::new(input))
    }

    fn pick_pictures(&mut self, head: String, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach PNG pictures".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picker.await else { return };
            let result = cx
                .background_executor()
                .spawn(async move {
                    if paths.is_empty() || paths.len() > 8 {
                        return None;
                    }
                    paths
                        .into_iter()
                        .map(|path| {
                            let meta = path.symlink_metadata().ok()?;
                            if !meta.is_file() || meta.len() > 192_000 {
                                return None;
                            }
                            let encoded = master::picture_text(&std::fs::read(path).ok()?)?;
                            thumbnail(&encoded)?;
                            Some(encoded)
                        })
                        .collect::<Option<Vec<_>>>()
                })
                .await;
            let _ = this.update(cx, |p, cx| {
                if let Some(images) = result {
                    p.request("checks", json!({"action":"pictures","head":head,"pictures":images}), cx);
                } else {
                    p.invalid = Some("Choose up to eight PNG pictures under 187 KB each and 4096 pixels per side.");
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn checks(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let j = &self.job;
        let counts = ["checked", "failed", "not checked", "needs a person"]
            .map(|k| format!("{} {k}", rows(&j["check_summary"], k).len()));
        let mut d = div().flex_none().flex().flex_col().gap(px(8.)).child(ui::wrap(counts.join(", ")));
        if j["check_summary"].is_null() {
            return d.child("Update the home computer to check jobs.").into_any_element();
        }
        let last = &j["final"];
        let pending = rows(&j["final_report"], "needs_person").iter().filter_map(Value::as_str).collect::<Vec<_>>();
        if let Some(status) = last["status"].as_str() {
            d = d.child(ui::wrap(format!("Final review, {status}. {}", text(last, "reason"))));
        }
        if !pending.is_empty() {
            d = d.child(ui::wrap(format!(
                "{} checks need a person. Open worker details for the reasons.",
                pending.len()
            )));
        }
        if !self.history.is_empty() {
            let label = if self.show_history { "Hide earlier pictures" } else { "Show earlier pictures" };
            d = d.child(self.button(t, "picture-history", label, cx, |p, _, _| p.show_history = !p.show_history));
            if self.show_history {
                for (commit, image) in &self.history {
                    d = d
                        .child(ui::line(format!("Earlier attachment for {commit}")))
                        .child(gpui::img(image.clone()).w_full().h(px(220.)).object_fit(gpui::ObjectFit::Contain));
                }
            }
        }
        if !self.pictures.is_empty() {
            let commit = text(last, "head").chars().take(12).collect::<String>();
            d = d.child(ui::line(format!("Attached for {commit}. Check the pictures yourself.")));
        }
        for pair in self.pictures.chunks(2) {
            let mut line = div().flex().w_full().gap(px(8.));
            for image in pair {
                line = line.child(
                    gpui::img(image.clone()).flex_1().min_w_0().h(px(220.)).object_fit(gpui::ObjectFit::Contain),
                );
            }
            d = d.child(line);
        }
        if let Some(receipt) = j["job_pr"].as_str() {
            d = d.child(ui::wrap(receipt.to_owned()));
        } else if ready_for_draft(j) {
            let head = text(last, "head").to_owned();
            d = d.child(ui::wrap(format!(
                "Push {} at {} to GitHub first. The draft targets the default branch. Nothing merges.",
                text(j, "base_branch"),
                head.chars().take(12).collect::<String>()
            )));
            let github = j["github"].as_str().map(str::to_owned);
            if let Some(name) = &github {
                d = d.child(ui::wrap(name.clone()));
            } else {
                d = d.child(self.field(t, &self.repo, 280.));
            }
            d = d.child(self.button(t, "job-pr", "Open one draft pull request", cx, move |p, _, cx| {
                let repo = github.clone().unwrap_or_else(|| p.repo.read(cx).value().trim().to_owned());
                p.request("checks", json!({"action":"job_pr","head":head,"github":repo}), cx);
            }));
        }
        if !j["final_report"].is_null()
            && matches!(text(j, "state"), "running" | "paused")
            && let Some(head) = last["head"].as_str().map(str::to_owned)
        {
            let label = if self.pictures.is_empty() { "Attach pictures to report" } else { "Replace report pictures" };
            d = d.child(self.button(t, "report-pictures", label, cx, move |p, _, cx| {
                p.pick_pictures(head.clone(), cx);
            }));
        }
        if last["status"] == "checking"
            && let Some(chat) = key(last)
        {
            d = d.child(self.button(t, "final-reviewer", "Open final review", cx, move |_, _, cx| {
                cx.emit(Event::Chat(chat.clone(), "Final review".into()));
            }));
        }
        if !matches!(text(j, "state"), "running" | "paused") {
            return d.into_any_element();
        }
        let bar = || div().flex().flex_wrap().items_center().gap(px(8.));
        if j["plan_pending"] == true {
            let Some(token) = j["plan_token"].as_str().map(str::to_owned) else {
                return d.child("The master is planning. Workers wait for your approval.").into_any_element();
            };
            if !self.plan {
                return d.child("Review the proposed steps below before starting workers.").into_any_element();
            }
            if let Some(editing) = &self.editing_plan {
                d = d
                    .child("Separate tasks with |. Use \\| inside a task and \\n for a line break.")
                    .child(self.field(t, &self.tasks, 420.))
                    .child(self.button(t, "original-plan", "Show saved plan", cx, |p, _, _| p.editing_plan = None));
                if editing != &token {
                    return d.child("The plan changed. Copy your edits before reopening it.").into_any_element();
                }
            } else {
                let original =
                    rows(j, "tasks").iter().map(|a| encode_step(text(a, "title"))).collect::<Vec<_>>().join(" | ");
                let version = token.clone();
                d = d.child(self.button(t, "edit-proposal", "Edit plan", cx, move |p, window, cx| {
                    p.tasks.update(cx, |q, cx| q.set_value(original.clone(), window, cx));
                    p.editing_plan = Some(version.clone());
                }));
            }
            return d
                .child(self.button(t, "approve-plan", "Approve plan", cx, move |p, _, cx| {
                    let mut body = json!({"action":"approve_plan", "plan_token":token});
                    if p.editing_plan.is_some() {
                        let tasks = decode_steps(&p.tasks.read(cx).value());
                        body["tasks"] = json!(tasks);
                    }
                    p.request("checks", body, cx);
                }))
                .into_any_element();
        }
        d = d.child(
            bar()
                .child(format!("Retries per worker, {}", j["retries"]))
                .child(self.field(t, &self.retries, 90.))
                .child(self.button(t, "save-retries", "Set retries", cx, |p, _, cx| {
                    let n = p.retries.read(cx).value().trim().parse::<u64>();
                    match n {
                        Ok(n) => p.request("checks", json!({"action":"retries","retries":n}), cx),
                        Err(_) => p.invalid = Some("Enter zero or more retries."),
                    }
                }))
                .child(self.button(t, "final-check", "Review merged work", cx, |p, _, cx| {
                    p.request("checks", json!({"action":"final"}), cx);
                })),
        );
        if rows(j, "workers").is_empty() && j["github"].is_null() && self.plan {
            let mut picks = bar().child(self.field(t, &self.repo, 180.)).child(self.field(t, &self.selection, 180.));
            for (title, label) in [("Use label", true), ("Use issue numbers", false)] {
                picks = picks.child(self.button(t, title, title, cx, move |p, _, cx| {
                    let repo = p.repo.read(cx).value().to_string();
                    let pick = p.selection.read(cx).value().to_string();
                    match master::issue_pick(&repo, &pick, label, p.comments) {
                        Ok(body) => p.request("checks", body, cx),
                        Err(e) => p.invalid = Some(e),
                    }
                }));
            }
            d = d.child(bar().child(self.field(t, &self.tasks, 260.)).child(self.button(
                t,
                "plain-list",
                "Replace plan with list",
                cx,
                |p, _, cx| {
                    let tasks: Vec<String> = p.tasks.read(cx).value().split(',').map(|s| s.trim().to_owned()).collect();
                    p.request("checks", json!({"action":"tasks", "tasks":tasks}), cx);
                },
            )));
            d = d.child("Replace the plan with open GitHub issues. Separate numbers with commas.").child(picks).child(
                self.button(
                    t,
                    "issue-comments",
                    if self.comments { "Turn off issue comments" } else { "Turn on issue comments" },
                    cx,
                    |p, _, _| p.comments = !p.comments,
                ),
            );
        }
        d.into_any_element()
    }

    fn worker(&self, w: &Value, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let id = text(w, "id").to_string();
        let open = self.expanded.as_ref() == Some(&id);
        let name = text(w, "name").to_string();
        let m = text(w, "machine");
        let machine = self.app.read(cx).snap.machine(m);
        let computer = machine.map_or(m, |m| m.label.as_str());
        let mut bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(ui::line(format!("{name}, {}, {computer}", text(w, "state"))).min_w_0().flex_1());
        if let Some(key) = key(w) {
            let target = key.clone();
            bar = bar
                .child(self.button(t, format!("chat-{id}"), "Open chat", cx, move |_, _, cx| {
                    cx.emit(Event::Chat(target.clone(), name.clone()));
                }))
                .child(self.button(t, format!("changes-{id}"), "View changes", cx, move |p, window, cx| {
                    p.show_changes(key.clone(), window, cx);
                }));
        }
        let check = &w["check"];
        let report = text(w, "report");
        let wid = id.clone();
        let label = if open {
            "Hide details"
        } else if report.is_empty() {
            "Details"
        } else {
            "Read report"
        };
        bar = bar.child(self.button(t, format!("report-{id}"), label, cx, move |p, window, cx| {
            p.command.update(cx, |q, cx| q.set_value("", window, cx));
            p.expanded = (!open).then(|| id.clone());
        }));
        let mut why = master::reason(w);
        if machine.is_some_and(|m| m.is_offline()) && !matches!(text(w, "state"), "done" | "merged" | "stopped") {
            why = format!("Computer offline. {why}");
        }
        let mut row = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(5.))
            .py(px(7.))
            .border_b_1()
            .border_color(t.rule)
            .child(bar)
            .child(
                ui::line(format!(
                    "Check, {}, {}, {} retries used",
                    text(w, "mode"),
                    check["status"].as_str().unwrap_or("not checked"),
                    w["retries"].as_u64().unwrap_or(0)
                ))
                .text_color(t.dim),
            );
        if let Some(reason) = w["agent_reason"].as_str() {
            row = row.child(ui::line(reason.to_owned()).text_color(t.dim));
        }
        if !why.is_empty() {
            row = row.child(if open { ui::wrap(why) } else { ui::line(why) }.text_color(t.ink2));
        }
        if open {
            if w["state"] == "merged" && w["worktree"].is_string() {
                let body = json!({"action":"cleanup", "worker":wid});
                row = row.child(self.button(
                    t,
                    format!("cleanup-{wid}"),
                    "Remove clean folder, keep branch",
                    cx,
                    move |p, _, cx| p.request("checks", body.clone(), cx),
                ));
            }
            if check["status"] == "checking"
                && let Some(chat) = key(check)
            {
                row = row.child(self.button(t, "reviewer-chat", "Open reviewer chat", cx, move |_, _, cx| {
                    cx.emit(Event::Chat(chat.clone(), "Independent review".into()));
                }));
            }
            if !check.is_null() {
                row = row.child(ui::wrap(format!(
                    "{}, {} {}",
                    text(check, "mode"),
                    text(check, "command_result"),
                    if check["override"] == true { "Person approved merging without a check." } else { "" }
                )));
            }
            if !w["pr"].is_null() {
                row = row.child(ui::wrap(text(w, "pr").to_string()));
            }
            if !w["claim"].is_null() && self.job["combined_pr"] != true {
                let repo = text(&self.job, "github");
                let comment = if self.job["comments"] == true {
                    "A comment will link the pull request."
                } else {
                    "Comments are off."
                };
                row = row.child(ui::wrap(format!(
                    "{repo}, Push both reviewed branches before opening the draft. {comment}"
                )));
            }
            if !self.job["check_summary"].is_null()
                && self.job["state"] == "running"
                && matches!(text(w, "state"), "working" | "done" | "conflict" | "queued")
                && check["status"] != "checking"
            {
                let mut actions = div().flex().flex_wrap().items_center().gap(px(7.));
                for (mode, title) in
                    [("review", "Review"), ("command", "Command"), ("both", "Both"), ("person", "Needs a person")]
                {
                    let body = json!({"action":"mode", "worker":wid, "mode":mode});
                    actions =
                        actions.child(self.button(t, format!("mode-{mode}-{wid}"), title, cx, move |p, _, cx| {
                            p.request("checks", body.clone(), cx)
                        }));
                }
                row = row.child(actions);
                if !m.is_empty() {
                    let machine = m.to_string();
                    row = row.child(ui::wrap(format!("Save one command for {} on {computer}. It runs for up to one minute. Leave blank to remove it. Without a command, only a review runs.", text(w, "repo_folder"))))
                        .child(div().flex().flex_wrap().items_center().gap(px(8.)).child(self.field(t, &self.command, 250.))
                            .child(self.button(t, "save-command", "Save command", cx, move |p, _, cx| {
                                let command = p.command.read(cx).value().to_string();
                                p.request("checks", json!({"action":"command","command":command,"machine":machine}), cx);
                            })));
                }
                if matches!(text(w, "state"), "done" | "conflict") {
                    let mut buttons = div().flex().flex_wrap().gap(px(7.));
                    for (op, title) in [
                        ("check", "Run check"),
                        ("inspect", "Show commits"),
                        ("override", "Merge without a check"),
                        ("pr", "Open draft pull request"),
                    ] {
                        if op == "override" && (check["head"].is_null() || check["status"] == "passed") {
                            continue;
                        }
                        if op == "pr"
                            && (self.job["combined_pr"] == true
                                || w["claim"].is_null()
                                || check["status"] != "passed"
                                || !w["pr"].is_null())
                        {
                            continue;
                        }
                        let body =
                            json!({"action":op, "worker":wid, "head":check["head"], "base_head":check["base_head"]});
                        buttons = buttons.child(self.button(t, format!("{op}-{wid}"), title, cx, move |p, _, cx| {
                            p.request("checks", body.clone(), cx)
                        }));
                    }
                    if !check["head"].is_null() {
                        row = row.child(ui::wrap(format!(
                            "Worker {}, Integration {}",
                            text(check, "head"),
                            text(check, "base_head")
                        )));
                    }
                    row = row.child(buttons);
                }
            }
            if let Some(n) = w["usage"]["tokens"].as_i64() {
                row = row
                    .child(ui::wrap(format!("{} tokens reported", sb_core::accounts::thousands(n))).text_color(t.dim));
            } else {
                row = row.child(ui::wrap("Token count unknown").text_color(t.dim));
            }
            for line in [text(w, "task"), text(w, "branch"), report] {
                if !line.is_empty() {
                    row = row.child(ui::wrap(line.to_string()));
                }
            }
        }
        row.into_any_element()
    }
}

fn same_home(scope: &str, base: Option<&str>, current: &str, server: Option<&str>) -> bool {
    base.is_some() && scope == current && base == server
}

fn comparison(job: &Value, id: &str) -> Option<String> {
    rows(job, "merge_queue").iter().find(|m| m["id"] == id)?["copies"].as_str().map(str::to_owned)
}

fn request_blocked(pending: Option<&str>, op: &str) -> bool {
    if op == "stop" {
        return pending == Some("stop");
    }
    pending.is_some_and(|active| !active.is_empty() || op.is_empty())
}

fn encode_step(title: &str) -> String {
    title.replace('\\', "\\\\").replace('|', "\\|").replace('\r', "\\r").replace('\n', "\\n")
}

fn decode_steps(input: &str) -> Vec<String> {
    let mut steps = Vec::new();
    let mut step = String::new();
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '|' => {
                steps.push(step.trim().to_owned());
                step.clear();
            }
            '\\' => match chars.peek().copied() {
                Some('n' | 'r' | '\\' | '|') => {
                    step.push(match chars.next() {
                        Some('n') => '\n',
                        Some('r') => '\r',
                        other => other.unwrap_or('\\'),
                    });
                }
                _ => step.push(c),
            },
            _ => step.push(c),
        }
    }
    steps.push(step.trim().to_owned());
    steps
}

#[test]
fn editing_keeps_pipes_and_line_breaks_in_their_tasks() {
    let steps = ["Check A | B", "First\nSecond", r"Keep \n and \|"];
    let draft = steps.map(encode_step).join(" | ");
    assert_eq!(decode_steps(&draft), steps.map(str::to_owned).to_vec());
}

fn ready_for_draft(job: &Value) -> bool {
    let workers = rows(job, "workers");
    job["plan_pending"] == false
        && job["job_pr"].is_null()
        && job["state"] == "running"
        && (job["github"].is_null() || job["combined_pr"] == true)
        && job["final"]["status"] == "passed"
        && job["final"]["head"].is_string()
        && workers.iter().any(|w| w["state"] == "merged")
        && workers.iter().all(|w| matches!(text(w, "state"), "merged" | "stopped"))
        && rows(job, "tasks").iter().all(|task| task["status"] == "done")
}

#[test]
fn draft_needs_finished_tasks_and_no_previous_attempt() {
    let mut job = json!({"state":"running", "plan_pending":false, "github":"work/project",
        "workers":[{"state":"merged"}], "tasks":[{"status":"done"}],
        "final":{"head":"abc","status":"passed"}});
    assert!(!ready_for_draft(&job));
    job["combined_pr"] = json!(true);
    assert!(ready_for_draft(&job));
    job["job_pr"] = json!("Unconfirmed");
    assert!(!ready_for_draft(&job));
}

fn same_pictures(job: &Value, previous: &Value) -> bool {
    job["final_report"]["pictures"] == previous["final_report"]["pictures"]
        && job["picture_history"] == previous["picture_history"]
}

fn thumbnail(encoded: &str) -> Option<std::sync::Arc<gpui::RenderImage>> {
    let bytes = master::picture_bytes(encoded)?;
    let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).ok()?;
    let mut small = image.thumbnail(800, 440).to_rgba8();
    for pixel in small.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(std::sync::Arc::new(gpui::RenderImage::new(vec![image::Frame::new(small)])))
}

fn key(row: &Value) -> Option<String> {
    master::Chat { machine: Some(text(row, "machine").into()), sid: Some(text(row, "sid").into()) }.key()
}

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let h = (f32::from(window.viewport_size().height) - ui::header() - 30.).max(160.);
        let same = self.current(cx);
        if let Some((view, _)) = &self.changes
            && same
        {
            return div().h(px(h)).child(view.clone()).into_any_element();
        }
        let job = &self.job;
        let title = if self.id.is_empty() {
            "Jobs"
        } else if job.is_null() {
            "Job"
        } else {
            text(job, "title")
        };
        let head = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(ui::icon("list", 16., t.accent))
            .child(
                ui::line(title.to_string()).flex_1().text_size(crate::ui::font(16.)).font_weight(FontWeight::SEMIBOLD),
            )
            .when(self.pending.is_some_and(|op| !op.is_empty()), |d| d.child("Waiting for the server…"))
            .child(
                ui::icon_btn(&t, "close-job", "x", 26.)
                    .aria_label("Close job")
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(Event::Close))),
            );
        let mut body = div()
            .id("job-body")
            .max_h(px(h - 74.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(3.))
            .pb(px(12.));
        if !same {
            body = body.child("Reconnect and reopen the job from the board.");
        } else if self.id.is_empty() && self.creating {
            body = body.child(self.new_job(&t, cx));
        } else if self.id.is_empty() {
            body = body.child(self.button(&t, "new-job", "New job", cx, |p, _, _| p.creating = true));
            if self.app.read(cx).snap.master_jobs.is_empty() {
                body = body.child(ui::wrap("No jobs to show.").text_color(t.dim));
            }
            for j in &self.app.read(cx).snap.master_jobs {
                let id = j.id.clone();
                body = body.child(self.button(
                    &t,
                    id.clone(),
                    format!("{}, {}, {}/{} done", j.title, j.state, j.workers_done, j.workers_total),
                    cx,
                    move |p, _, cx| {
                        p.id = id.clone();
                        p.scroll = ScrollHandle::new();
                        p.request("", json!({}), cx);
                    },
                ));
            }
        } else {
            if let Some(error) = &self.error {
                body = body.child(ui::wrap(error.clone()).text_color(t.bad)).child(self.button(
                    &t,
                    "reload-job",
                    "Reload job",
                    cx,
                    |p, _, cx| p.request("", json!({}), cx),
                ));
            }
            if job.is_null() {
                if self.pending.is_some() {
                    body = body.child(ui::loading(&t, "job-load", "Loading the job"));
                }
            } else {
                let tasks = rows(job, "tasks");
                let token = |k: &str| {
                    job["usage"][k].as_i64().map(sb_core::accounts::thousands).unwrap_or_else(|| "unknown".into())
                };
                body = body
                    .child(ui::wrap(text(job, "goal").to_string()))
                    .child(ui::wrap(format!(
                        "{}, {} of {} plan steps done",
                        text(job, "state"),
                        job["tasks_done"],
                        tasks.len()
                    )))
                    .child(ui::wrap(format!(
                        "{} of {} workers done, {} waiting to merge",
                        job["workers_done"], job["workers_total"], job["merge_queue_len"]
                    )))
                    .child(
                        ui::wrap(format!(
                            "Tokens reported so far, Master {}, Workers {}, Reviews {}, Total {}",
                            token("master_tokens"),
                            token("workers_tokens"),
                            token("review_tokens"),
                            token("total_tokens")
                        ))
                        .text_color(t.dim),
                    );
                if let Some(weighted) = job["usage"]["total_weighted"].as_i64() {
                    body = body.child(
                        ui::wrap(format!("Weekly weighted usage, {}", sb_core::accounts::thousands(weighted)))
                            .text_color(t.dim),
                    );
                }
                if text(&job["master"], "status") == "dead" {
                    body = body
                        .child(ui::wrap("The master stopped. Check the workers before continuing.").text_color(t.bad));
                }
                for msg in [text(&job["limit_hit"], "message"), text(&job["master"], "error")] {
                    if !msg.is_empty() {
                        body = body.child(ui::wrap(msg.to_string()).text_color(t.bad));
                    }
                }
                for merge in rows(job, "merge_queue") {
                    if merge["state"] == "uncertain" || merge["state"] == "conflict" {
                        let status = if merge["state"] == "conflict" { "File conflict" } else { "Merge unconfirmed" };
                        body =
                            body.child(ui::wrap(format!("{status} on {}.", text(merge, "branch"))).text_color(t.bad));
                        if let Some(id) = merge["id"].as_str() {
                            let request = json!({"action":"inspect_conflict", "merge":id});
                            body = body.child(self.button(
                                &t,
                                format!("compare-{id}"),
                                "Check and compare copies",
                                cx,
                                move |p, _, cx| {
                                    p.comparison = None;
                                    p.request("checks", request.clone(), cx);
                                },
                            ));
                        }
                    }
                }
                if let Some(copies) = &self.comparison {
                    body = body.child(self.button(&t, "hide-copies", "Hide comparison", cx, |p, _, _| {
                        p.comparison = None;
                    }));
                    body = body.child(ui::wrap(copies.clone()));
                }
                body = body.child(self.controls(&t, cx)).child(self.checks(&t, cx)).child(self.button(
                    &t,
                    "job-plan",
                    if self.plan {
                        "Hide plan"
                    } else if job["plan_pending"] == true {
                        "Review plan"
                    } else {
                        "Show plan"
                    },
                    cx,
                    |p, _, _| p.plan = !p.plan,
                ));
                if self.plan {
                    if tasks.is_empty() {
                        body = body.child("The master has not saved a plan yet.");
                    }
                    for task in tasks {
                        let state = match text(task, "status") {
                            "in_progress" => "Working",
                            "todo" => "To do",
                            "blocked" => "Blocked",
                            "failed" => "Failed",
                            "done" => "Done",
                            _ => "Unknown",
                        };
                        body = body.child(
                            ui::wrap(format!(
                                "{state}, {}, {} {}",
                                text(task, "check"),
                                text(task, "title"),
                                text(task, "note")
                            ))
                            .flex_none(),
                        );
                    }
                }
                let snap = &self.app.read(cx).snap;
                let groups = master::groups(job, |name| snap.machine(name).is_some_and(|m| m.is_offline()));
                for (i, group) in groups.iter().enumerate() {
                    if group.is_empty() {
                        continue;
                    }
                    let verb = if self.folded[i] { "Show" } else { "Hide" };
                    body = body.child(self.button(
                        &t,
                        format!("group-{i}"),
                        format!("{verb} {} ({})", GROUPS[i], group.len()),
                        cx,
                        move |p, _, _| p.folded[i] = !p.folded[i],
                    ));
                    if !self.folded[i] {
                        let shown = self.visible[i];
                        body = body.children(group.iter().take(shown).map(|w| self.worker(w, &t, cx)));
                        if group.len() > shown {
                            let next = (group.len() - shown).min(10);
                            body = body.child(self.button(
                                &t,
                                format!("more-{i}"),
                                format!("Show {next} more ({shown} of {} shown)", group.len()),
                                cx,
                                move |p, _, _| p.visible[i] += 10,
                            ));
                        }
                    }
                }
            }
        }
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(18.))
            .text_color(t.ink)
            .text_size(crate::ui::font(13.))
            .child(head)
            .child(div().relative().child(body).child(ui::scrollbar(&self.scroll)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_require_the_original_home_even_at_the_same_address() {
        assert!(same_home("a", Some("local"), "a", Some("local")));
        assert!(!same_home("a", Some("local"), "b", Some("local")));
        assert!(!same_home("a", None, "a", None));
    }

    #[test]
    fn compare_only_shows_the_requested_merge() {
        let job = json!({"merge_queue":[{"id":"1","copies":"first"},{"id":"2","copies":"second"}]});
        assert_eq!(comparison(&job, "2").as_deref(), Some("second"));
        assert_eq!(comparison(&job, "gone"), None);
    }

    #[test]
    fn stop_can_overtake_comparison_without_sending_twice() {
        assert!(!request_blocked(Some("checks"), "stop"));
        assert!(request_blocked(Some("stop"), "stop"));
        assert!(request_blocked(Some("stop"), "checks"));
        assert!(request_blocked(Some("checks"), "pause"));
    }

    #[test]
    fn only_picture_changes_need_new_thumbnails() {
        let previous = json!({"final_report":{"pictures":["one"]},"picture_history":[{"head":"abc"}]});
        let mut next = previous.clone();
        next["workers_done"] = json!(1);
        assert!(same_pictures(&next, &previous));
        next["picture_history"][0]["head"] = json!("def");
        assert!(!same_pictures(&next, &previous));
        next = previous.clone();
        next["final_report"]["pictures"] = json!([]);
        assert!(!same_pictures(&next, &previous));
    }

    #[test]
    fn clear_create_draft_resets_submitted_estimate_and_proposed_request() {
        let mut creating = true;
        let mut submitted = true;
        let mut proposed = json!({"request_id": "req-123456789012", "goal": "Test"});
        let mut estimate = json!({"ok": true, "preview": true});
        clear_create_draft(&mut creating, &mut submitted, &mut proposed, &mut estimate);
        assert!(!creating);
        assert!(!submitted);
        assert!(proposed.is_null());
        assert!(estimate.is_null());
    }
}
