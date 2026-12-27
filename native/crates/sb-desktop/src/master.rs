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
    id: String,
    job: Value,
    pictures: Vec<std::sync::Arc<gpui::RenderImage>>,
    seq: u64,
    pending: Option<&'static str>,
    error: Option<String>,
    invalid: Option<&'static str>,
    confirm: bool,
    plan: bool,
    folded: [bool; 6],
    expanded: Option<String>,
    number: Entity<InputState>,
    retries: Entity<InputState>,
    repo: Entity<InputState>,
    selection: Entity<InputState>,
    tasks: Entity<InputState>,
    command: Entity<InputState>,
    comments: bool,
    scroll: ScrollHandle,
    changes: Option<(Entity<changes_view::View>, Subscription)>,
    _board: Subscription,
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
        let number = cx.new(|cx| InputState::new(window, cx).placeholder("Number"));
        let mut page = Self {
            app,
            home,
            id,
            job: Value::Null,
            pictures: Vec::new(),
            seq: 0,
            pending: None,
            error: None,
            invalid: None,
            confirm: false,
            plan: false,
            folded: [false, false, false, false, false, true],
            expanded: None,
            comments: false,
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

    fn request(&mut self, op: &'static str, body: Value, cx: &mut Context<Self>) {
        let Some(home) = self.home.clone() else { return };
        if self.id.is_empty() || self.pending.is_some_and(|active| !active.is_empty() || op.is_empty()) {
            return;
        }
        let core = self.app.read(cx).core.clone();
        if core.server().as_ref() != Some(&home) {
            return;
        }
        let id = self.id.clone();
        // A click can overtake a refresh. Never let its older reply undo the change.
        self.seq += 1;
        let seq = self.seq;
        self.pending = Some(op);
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
                        let images = rows(&job["final_report"], "pictures")
                            .iter()
                            .take(8)
                            .filter_map(|item| thumbnail(item.as_str()?))
                            .collect::<Vec<_>>();
                        (job, images)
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
                        page.job = job;
                        for old in std::mem::replace(&mut page.pictures, images) {
                            cx.drop_image(old, None);
                        }
                    }
                    Err(e) => {
                        let what = if op.is_empty() {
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
                if page.home.is_some() && page.app.read(cx).core.server() == page.home {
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

    fn controls(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let state = text(&self.job, "state");
        let mut bar = div().flex_none().flex().flex_wrap().items_center().gap(px(8.));
        let master = &self.job["master"];
        if let Some(key) = key(master) {
            let title = text(&self.job, "title").to_string();
            bar = bar.child(self.button(t, "master-chat", "Open master chat", cx, move |_, _, cx| {
                cx.emit(Event::Chat(key.clone(), title.clone()));
            }));
        }
        if self.error.is_some() || self.pending.is_some_and(|op| !op.is_empty()) || state == "stopped" {
            return bar.into_any_element();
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
        if matches!(state, "running" | "paused") {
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
        if !matches!(state, "running" | "paused") {
            return bar.into_any_element();
        }
        let limits = &self.job["limits"];
        let cap = limits["max_workers"].as_u64().map_or_else(|| "No limit".into(), |n| n.to_string());
        let mut settings =
            div().flex().flex_wrap().items_center().gap(px(8.)).child(format!("Workers at once · {cap}")).child(
                div()
                    .w(px(94.))
                    .h(px(30.))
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
            .h(px(30.))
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
        let mut d = div().flex_none().flex().flex_col().gap(px(8.)).child(ui::wrap(counts.join(" · ")));
        if j["check_summary"].is_null() {
            return d.child("Update the home computer to check jobs.").into_any_element();
        }
        let last = &j["final"];
        let pending = rows(&j["final_report"], "needs_person").iter().filter_map(Value::as_str).collect::<Vec<_>>();
        if !pending.is_empty() {
            d = d.child(ui::wrap(format!("Needs a person · {}", pending.join(", "))));
        }
        for image in &self.pictures {
            d = d.child(gpui::img(image.clone()).w_full().h(px(220.)).object_fit(gpui::ObjectFit::Contain));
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
        if !last.is_null() {
            d = d.child(ui::wrap(format!("Whole job · {} · {}", text(last, "status"), text(last, "reason"))));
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
        d = d.child(
            bar()
                .child(format!("Retries per worker · {}", j["retries"]))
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
            .child(ui::line(format!("{name} · {} · {computer}", text(w, "state"))).min_w_0().flex_1());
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
                    "Check · {} · {} · {} retries used",
                    text(w, "mode"),
                    check["status"].as_str().unwrap_or("not checked"),
                    w["retries"].as_u64().unwrap_or(0)
                ))
                .text_color(t.dim),
            );
        if !why.is_empty() {
            row = row.child(if open { ui::wrap(why) } else { ui::line(why) }.text_color(t.ink2));
        }
        if open {
            if check["status"] == "checking"
                && let Some(chat) = key(check)
            {
                row = row.child(self.button(t, "reviewer-chat", "Open reviewer chat", cx, move |_, _, cx| {
                    cx.emit(Event::Chat(chat.clone(), "Independent review".into()));
                }));
            }
            if !check.is_null() {
                row = row.child(ui::wrap(format!(
                    "{} · {} {}",
                    text(check, "mode"),
                    text(check, "command_result"),
                    if check["override"] == true { "Person approved merging without a check." } else { "" }
                )));
            }
            if !w["pr"].is_null() {
                row = row.child(ui::wrap(text(w, "pr").to_string()));
            }
            if !w["claim"].is_null() {
                let repo = text(&self.job, "github");
                let comment = if self.job["comments"] == true {
                    "A comment will link the pull request."
                } else {
                    "Comments are off."
                };
                row = row.child(ui::wrap(format!(
                    "{repo} · Push both reviewed branches before opening the draft. {comment}"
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
                        if op == "pr" && (w["claim"].is_null() || check["status"] != "passed" || !w["pr"].is_null()) {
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
                            "Worker {} · Integration {}",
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
        let same = self.home.is_some() && self.app.read(cx).core.server() == self.home;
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
            .child(ui::line(title.to_string()).flex_1().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD))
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
        } else if self.id.is_empty() {
            if self.app.read(cx).snap.master_jobs.is_empty() {
                body = body.child(ui::wrap("No jobs to show.").text_color(t.dim));
            }
            for j in &self.app.read(cx).snap.master_jobs {
                let id = j.id.clone();
                body = body.child(self.button(
                    &t,
                    id.clone(),
                    format!("{} · {} · {}/{} done", j.title, j.state, j.workers_done, j.workers_total),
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
                        "{} · Plan steps complete: {} of {}",
                        text(job, "state"),
                        job["tasks_done"],
                        tasks.len()
                    )))
                    .child(ui::wrap(format!(
                        "Workers finished: {} of {} · Waiting to merge: {}",
                        job["workers_done"], job["workers_total"], job["merge_queue_len"]
                    )))
                    .child(
                        ui::wrap(format!(
                            "Tokens reported so far · Master {} · Workers {} · Reviews {} · Total {}",
                            token("master_tokens"),
                            token("workers_tokens"),
                            token("review_tokens"),
                            token("total_tokens")
                        ))
                        .text_color(t.dim),
                    );
                if let Some(weighted) = job["usage"]["total_weighted"].as_i64() {
                    body = body.child(
                        ui::wrap(format!("Weekly weighted usage · {}", sb_core::accounts::thousands(weighted)))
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
                    if merge["state"] == "uncertain" {
                        body = body.child(
                            ui::wrap(format!(
                                "Merge unconfirmed · {}. Check the integration branch.",
                                text(merge, "branch")
                            ))
                            .text_color(t.bad),
                        );
                    }
                }
                body = body.child(self.controls(&t, cx)).child(self.checks(&t, cx)).child(self.button(
                    &t,
                    "job-plan",
                    if self.plan { "Hide plan" } else { "Show plan" },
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
                                "{state} · {} · {} {}",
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
                        body = body.children(group.iter().map(|w| self.worker(w, &t, cx)));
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
            .text_size(px(13.))
            .child(head)
            .child(div().relative().child(body).child(ui::scrollbar(&self.scroll)))
            .into_any_element()
    }
}
