//! What starts later (#491): the button on the board's status line and the list it opens, and the card of a chat
//! that stopped at a plan limit (#166). What each one waits for, and what can be done with it, is the server's word
//! (sb_core::later). Nothing here starts anything by itself.

use std::time::Instant;

use gpui::{
    Anchor, AnyElement, ClickEvent, Context, Div, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window,
    div, prelude::*, px, relative,
};
use gpui_base::input::{InputState, TextareaState};
use sb_core::accounts::Agent;
use sb_core::later::{self, Item, Schedule};
use sb_core::{Session, fmt};

use crate::state::{AppEvent, AppState, later_busy};
use crate::theme::Theme;
use crate::ui;

const W: f32 = 400.;
const MAX_H: f32 = 540.;

const CONTINUE: &str = "Resume when the limit resets";
/// What a second start of the same work can mean, before it is asked for.
const TWICE: &str =
    "The chat may already be running. Check the board first. Starting it again could create a second chat.";
const TWICE_CHAT: &str =
    "The message may already have arrived. Check the chat first. Sending again could duplicate it.";

pub struct Waiting {
    home: String,
    parked: std::collections::HashMap<String, (Vec<Edit>, Option<ScheduleForm>)>,
    sent_work: Vec<later::Dispatch>,
    sent_epoch: u64,
    sent_loading: bool,
    sent_notice: Option<String>,
    stopping: std::collections::HashSet<String>,
    app: Entity<AppState>,
    open: bool,
    focus: FocusHandle,
    before: Option<FocusHandle>,
    /// It was closed by a press, which may have been on its own button.
    shut: Option<Instant>,
    /// The item whose question is open: start it again, or let it use its folder.
    asks: Option<Item>,
    /// The items whose text is being written anew. Each stays, also with the list closed, until it is saved or left.
    edits: Vec<Edit>,
    /// Inline form for creating or editing a schedule (#165).
    creating: Option<ScheduleForm>,
    schedule_epoch: u64,
    /// Schedule ids whose run history is expanded.
    hist_open: std::collections::HashSet<String>,
    /// What the rows show: a row that slides under the pointer takes no press meant for the one before it.
    quiet: ui::Quiet<Vec<String>>,
    scroll: ScrollHandle,
    _sub: gpui::Subscription,
}

#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
enum SchKind {
    Once,
    Daily,
    Weekly,
    Custom,
}

struct ScheduleForm {
    editing_id: Option<String>,
    timezone: Option<String>,
    // A custom interval or an absolute timestamp has no exact text field here.
    keep_rule: Option<(SchKind, String)>,
    prompt: Entity<TextareaState>,
    folder: Entity<InputState>,
    time: Entity<InputState>,
    date: Entity<InputState>,
    custom: Entity<InputState>,
    model_input: Entity<InputState>,
    machine: String,
    agent: String,
    account: Option<String>,
    kind: SchKind,
    days: [bool; 7],
    missed_run: bool,
    sent: Option<ScheduleDraft>,
}

#[derive(PartialEq, serde::Serialize, serde::Deserialize)]
struct ScheduleDraft {
    timezone: Option<String>,
    keep_rule: Option<(SchKind, String)>,
    fields: [String; 6],
    machine: String,
    agent: String,
    account: Option<String>,
    kind: SchKind,
    days: [bool; 7],
    missed_run: bool,
}

impl ScheduleForm {
    fn draft(&self, cx: &gpui::App) -> ScheduleDraft {
        ScheduleDraft {
            timezone: self.timezone.clone(),
            keep_rule: self.keep_rule.clone(),
            fields: [
                self.prompt.read(cx).value().to_string(),
                self.folder.read(cx).value().to_string(),
                self.time.read(cx).value().to_string(),
                self.date.read(cx).value().to_string(),
                self.custom.read(cx).value().to_string(),
                self.model_input.read(cx).value().to_string(),
            ],
            machine: self.machine.clone(),
            agent: self.agent.clone(),
            account: self.account.clone(),
            kind: self.kind,
            days: self.days,
            missed_run: self.missed_run,
        }
    }

    fn key(&self) -> &str {
        self.editing_id.as_deref().unwrap_or("new")
    }
}

fn complete_prompt(it: &Item, id: &str) -> Option<String> {
    it.prompt.clone().filter(|_| !it.prompt_cut && it.id == id)
}

fn agent_label(agent: &str) -> &'static str {
    match agent {
        "codex" => "Codex",
        "antigravity" => "Antigravity",
        "opencode" => "OpenCode",
        "copilot" => "GitHub Copilot",
        _ => "Claude Code",
    }
}

struct Edit {
    original: String,
    timing: Option<&'static str>,
    id: String,
    text: Entity<TextareaState>,
    sent: Option<String>,
}

/// A press on something in the list. What came up under the pointer a moment ago takes none.
fn press(
    cx: &Context<Waiting>,
    f: impl Fn(&mut Waiting, &ClickEvent, &mut Window, &mut Context<Waiting>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static {
    on_visit(cx, move |this, ev, window, cx| {
        if !this.quiet.dead(Some(ev)) {
            f(this, ev, window, cx)
        }
    })
}

fn on_visit(
    cx: &Context<Waiting>,
    f: impl Fn(&mut Waiting, &ClickEvent, &mut Window, &mut Context<Waiting>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static {
    // follow_home can run before the old row's click is delivered.
    let visit = crate::state::app(cx).read(cx).prefs_epoch;
    cx.listener(move |this, ev: &ClickEvent, window, cx| {
        if this.current_visit(visit, cx) {
            f(this, ev, window, cx)
        }
    })
}

fn small(t: &Theme, text: impl Into<SharedString>) -> Div {
    ui::wrap(text).text_size(crate::ui::font(12.5)).line_height(relative(1.45)).text_color(t.dim)
}

fn same_retry(a: &Item, b: &Item) -> bool {
    a.can("retry")
        && b.can("retry")
        && a.id == b.id
        && a.over == b.over
        && a.state == b.state
        && a.machine == b.machine
        && a.folder == b.folder
        && a.chat == b.chat
        && a.sid == b.sid
        && a.agent == b.agent
        && a.account == b.account
        && a.prompt == b.prompt
        && a.prompt_cut == b.prompt_cut
        && a.name == b.name
        && a.dispatch == b.dispatch
        && a.need == b.need
        && a.error == b.error
        && a.when == b.when
}

fn waiting_detail(it: &Item, snap: &sb_core::Snapshot, now: f64) -> String {
    let says = it.says_line();
    if it.unsure() {
        let what = if it.chat.is_some() { "Delivery unconfirmed" } else { "Start unconfirmed" };
        return format!("{what}. {says}");
    }
    if it.state == "waiting"
        && let Some(rule) = &it.when
        && matches!(rule["kind"].as_str(), Some("at" | "reset"))
        && let Some(at) = rule["at"].as_f64().map(|v| snap.local(v)).filter(|v| *v > now)
    {
        return format!("{says} Earliest start {}.", fmt::when_exact(at, now));
    }
    says
}

impl Waiting {
    pub fn new(app: Entity<AppState>, cx: &mut Context<Self>) -> Waiting {
        let sub = cx.observe(&app, |this, _, cx| {
            this.follow_home(cx);
            this.saved(cx);
            cx.notify()
        });
        Waiting {
            home: app.read(cx).chat_home(),
            parked: Default::default(),
            sent_work: Vec::new(),
            sent_epoch: 0,
            sent_loading: false,
            sent_notice: None,
            stopping: Default::default(),
            app,
            open: false,
            focus: cx.focus_handle(),
            before: None,
            shut: None,
            asks: None,
            edits: Vec::new(),
            creating: None,
            schedule_epoch: 0,
            hist_open: std::collections::HashSet::new(),
            quiet: Default::default(),
            scroll: ScrollHandle::new(),
            _sub: sub,
        }
    }

    fn current_visit(&self, visit: u64, cx: &gpui::App) -> bool {
        let app = self.app.read(cx);
        visit == app.prefs_epoch && self.home == app.settings.chat_scope
    }

    fn follow_home(&mut self, cx: &mut Context<Self>) {
        let home = self.app.read(cx).chat_home();
        if self.home == home {
            return;
        }
        let old = std::mem::replace(&mut self.home, home);
        if self.creating.is_some() || !self.edits.is_empty() {
            for edit in &mut self.edits {
                edit.sent = None;
            }
            if let Some(form) = &mut self.creating {
                form.sent = None;
            }
            self.parked.insert(old, (std::mem::take(&mut self.edits), self.creating.take()));
        }
        (self.edits, self.creating) = self.parked.remove(&self.home).unwrap_or_default();
        self.asks = None;
        self.schedule_epoch += 1;
        self.sent_epoch += 1;
        self.sent_work.clear();
        self.sent_notice = None;
        self.sent_loading = false;
        self.stopping.clear();
        self.hist_open.clear();
        if self.open {
            self.read_sent(cx);
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            self.before = window.focused(cx);
        }
        self.open = true;
        self.sent_work.clear();
        self.sent_notice = None;
        self.read_sent(cx);
        self.check_messages(cx);
        self.focus.focus(window, cx);
        self.restore_schedule(window, cx);
        cx.notify();
    }

    fn restore_schedule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.creating.is_some() {
            return;
        }
        let Some(row) = self
            .app
            .read(cx)
            .settings
            .schedule_receipts
            .get(&self.home)
            .and_then(|rows| rows.values().max_by(|a, b| a.at.total_cmp(&b.at)))
            .cloned()
        else {
            return;
        };
        let expired = !row.current(AppState::now());
        let Ok(d) = serde_json::from_value::<ScheduleDraft>(row.draft) else { return };
        let [prompt, folder, time, date, custom, model] = d.fields;
        self.open_schedule_form(
            row.body["id"].as_str().map(str::to_owned),
            d.machine,
            folder,
            prompt,
            d.agent,
            d.account,
            Some(model),
            d.kind,
            time,
            date,
            d.days,
            custom,
            d.missed_run,
            window,
            cx,
        );
        if let Some(f) = &mut self.creating {
            f.timezone = d.timezone;
            f.keep_rule = d.keep_rule;
        }
        let note = if expired {
            "The schedule may have been saved. Check the list before saving a new copy."
        } else {
            "Schedule unconfirmed. Save the same details to check the original request."
        };
        self.app.update(cx, |a, cx| a.toast(note, None, true, cx));
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.open) {
            self.schedule_epoch += 1;
            self.asks = None;
            if let Some(f) = self.before.take() {
                f.focus(window, cx);
            }
            cx.notify();
        }
    }

    // The chat may be closed. Check its saved receipt once when Waiting opens.
    fn check_messages(&self, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let home = app.chat_home();
        let core = app.page_core.clone();
        let pending: Vec<_> = app
            .waiting_messages()
            .filter_map(|(u, key)| {
                let (machine, sid) = key.split_once(':')?;
                (u.why.is_none() && !u.id.starts_with("tty-") && !app.delivering.contains(&u.id))
                    .then(|| (u.id.clone(), machine.to_owned(), sid.to_owned()))
            })
            .collect();
        let app = self.app.clone();
        cx.spawn(async move |_, cx| {
            for (id, machine, sid) in pending {
                if !app.update(cx, |a, _| a.chat_home() == home) {
                    return;
                }
                let (c, mid) = (core.clone(), id.clone());
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        let job = c.lookup_message(&machine, &sid, &mid).ok()?;
                        sb_core::talk::job_outcome(&c.poll_job(&job).ok()?)
                    })
                    .await;
                if let Some(how) = result {
                    app.update(cx, |a, cx| {
                        if a.chat_home() == home
                            && !a.delivering.contains(&id)
                            && a.waiting_messages().any(|(u, _)| u.id == id && u.why.is_none())
                        {
                            a.unsent_is(&id, &how, cx);
                        }
                    });
                }
            }
        })
        .detach();
    }

    fn read_sent(&mut self, cx: &mut Context<Self>) {
        self.sent_epoch += 1;
        self.sent_loading = true;
        let epoch = self.sent_epoch;
        let visit = self.app.read(cx).prefs_epoch;
        let core = self.app.read(cx).page_core.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { core.sent_work() }).await;
            let _ = this.update(cx, |v, cx| {
                if visit != v.app.read(cx).prefs_epoch || !v.open || epoch != v.sent_epoch {
                    return;
                }
                v.sent_loading = false;
                match result {
                    Ok(list) => v.sent_work = list.tasks,
                    Err(e) => v.sent_notice = Some(format!("Couldn't check sent tasks. {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn stop_sent(&mut self, id: String, cx: &mut Context<Self>) {
        if !self.sent_work.iter().any(|r| r.id == id && r.can_stop()) || !self.stopping.insert(id.clone()) {
            return;
        }
        self.sent_epoch += 1;
        let visit = self.app.read(cx).prefs_epoch;
        let core = self.app.read(cx).page_core.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let key = id.clone();
            let result = cx.background_executor().spawn(async move { core.stop_sent_work(&key) }).await;
            let _ = this.update(cx, |v, cx| {
                if visit != v.app.read(cx).prefs_epoch {
                    return;
                }
                v.stopping.remove(&id);
                v.sent_notice = Some(match result {
                    Ok(reply) => {
                        if let Some(row) = v.sent_work.iter_mut().find(|r| r.id == id) {
                            row.state = reply.state.clone();
                            row.stopping = reply.stopping;
                            row.can.clear();
                        }
                        format!("{}. {}", reply.status(), reply.note.as_deref().unwrap_or(""))
                    }
                    Err(e) => format!("Couldn't confirm the stop. {e}"),
                });
                if v.open {
                    v.read_sent(cx);
                }
                v.app.update(cx, |app, cx| app.refresh(cx));
                cx.notify();
            });
        })
        .detach();
    }

    fn act(&mut self, body: serde_json::Value, cx: &mut Context<Self>) {
        self.asks = None;
        self.app.update(cx, |s, cx| s.later_op(body, cx));
        cx.notify();
    }

    fn sch_act(&mut self, body: serde_json::Value, cx: &mut Context<Self>) {
        self.app.update(cx, |s, cx| s.schedules_op(body, cx));
        cx.notify();
    }

    fn cancel_schedule_form(&mut self) -> bool {
        self.schedule_epoch += 1;
        self.creating.take().is_some()
    }

    fn open_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cancel_schedule_form() {
            cx.notify();
            return;
        }
        let default_m =
            self.app.read(cx).snap.machines.first().map(|m| m.name.clone()).unwrap_or_else(|| "auto".into());
        self.open_schedule_form(
            None,
            default_m,
            String::new(),
            String::new(),
            "claude".into(),
            None,
            None,
            SchKind::Daily,
            "09:00".into(),
            String::new(),
            [true, true, true, true, true, false, false],
            "0 9 * * 1-5".into(),
            false,
            window,
            cx,
        );
    }

    fn open_edit_schedule(&mut self, sc: &Schedule, window: &mut Window, cx: &mut Context<Self>) {
        self.schedule_epoch += 1;
        let epoch = self.schedule_epoch;
        if !sc.prompt_cut {
            return self.open_edit_schedule_loaded(sc.clone(), window, cx);
        }
        let id = sc.id.clone();
        let visit = self.app.read(cx).prefs_epoch;
        let core = self.app.read(cx).page_core.clone();
        let got = cx.background_executor().spawn({
            let id = id.clone();
            async move { core.schedule_item(&id) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let got = got.await;
            let _ = this.update_in(cx, |this, window, cx| match got {
                _ if visit != this.app.read(cx).prefs_epoch || epoch != this.schedule_epoch => {}
                Ok(full) => this.open_edit_schedule_loaded(full, window, cx),
                Err(e) => {
                    this.app.update(cx, |s, cx| s.toast("Couldn't open the schedule.", Some(e.to_string()), true, cx))
                }
            });
        })
        .detach();
    }

    fn open_edit_schedule_loaded(&mut self, sc: Schedule, window: &mut Window, cx: &mut Context<Self>) {
        let rule = &sc.rule;
        let kind = match rule["kind"].as_str() {
            Some("once") => SchKind::Once,
            Some("weekly") => SchKind::Weekly,
            Some("custom") => SchKind::Custom,
            _ => SchKind::Daily,
        };
        let time_s = rule["time"].as_str().unwrap_or("").to_string();
        let date_s = rule["date"].as_str().unwrap_or("").to_string();
        let custom_s = rule["cron"].as_str().unwrap_or("").to_string();
        let mut days = [false; 7];
        if let Some(arr) = rule["days"].as_array() {
            for v in arr {
                if let Some(i) = v.as_u64()
                    && (i as usize) < 7
                {
                    days[i as usize] = true;
                }
            }
        }
        if !days.iter().any(|&d| d) {
            days = [true, true, true, true, true, false, false];
        }
        let agent = if sc.agent.trim().is_empty() { "claude".to_string() } else { sc.agent.clone() };
        self.open_schedule_form(
            Some(sc.id.clone()),
            sc.machine.clone(),
            sc.folder.clone(),
            sc.prompt.clone(),
            agent,
            sc.account.clone(),
            sc.model.clone(),
            kind,
            time_s,
            date_s,
            days,
            custom_s,
            sc.missed == "run",
            window,
            cx,
        );
        if let Some(f) = &mut self.creating {
            f.timezone = rule["tz"].as_str().map(str::to_owned);
            if (kind == SchKind::Custom && !rule["cron"].is_string())
                || (kind == SchKind::Once && !rule["date"].is_string())
            {
                f.keep_rule = Some((kind, sc.summary));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn open_schedule_form(
        &mut self,
        editing_id: Option<String>,
        machine: String,
        folder_v: String,
        prompt_v: String,
        agent: String,
        account: Option<String>,
        model: Option<String>,
        kind: SchKind,
        time_v: String,
        date_v: String,
        days: [bool; 7],
        custom_v: String,
        missed_run: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt = cx.new(|cx| {
            let mut p = TextareaState::new(window, cx).placeholder("What should the chat do?").auto_grow(2, 5);
            if !prompt_v.is_empty() {
                p.set_value(prompt_v, window, cx);
            }
            p
        });
        let folder = cx.new(|cx| {
            let mut i = InputState::new(window, cx).placeholder("Folder (optional)");
            if !folder_v.is_empty() {
                i.set_value(folder_v, window, cx);
            }
            i
        });
        let time = cx.new(|cx| {
            let mut i = InputState::new(window, cx).placeholder("09:00");
            i.set_value(time_v, window, cx);
            i
        });
        let date = cx.new(|cx| {
            let mut i = InputState::new(window, cx).placeholder("YYYY-MM-DD");
            if !date_v.is_empty() {
                i.set_value(date_v, window, cx);
            }
            i
        });
        let custom = cx.new(|cx| {
            let mut i = InputState::new(window, cx).placeholder("0 9 * * 1-5");
            i.set_value(custom_v, window, cx);
            i
        });
        let model_v = model.unwrap_or_default();
        let model_input = cx.new(|cx| {
            let mut i = InputState::new(window, cx).placeholder("Model id (optional)");
            if !model_v.is_empty() {
                i.set_value(model_v, window, cx);
            }
            i
        });
        prompt.update(cx, |p, cx| p.focus(window, cx));
        self.creating = Some(ScheduleForm {
            editing_id,
            timezone: None,
            keep_rule: None,
            prompt,
            folder,
            time,
            date,
            custom,
            model_input,
            machine,
            agent,
            account,
            kind,
            days,
            missed_run,
            sent: None,
        });
        cx.notify();
    }

    fn save_schedule(&mut self, cx: &mut Context<Self>) {
        if self.home != self.app.read(cx).settings.chat_scope {
            return;
        }
        let Some(f) = &mut self.creating else { return };
        let prompt = f.prompt.read(cx).value().trim().to_string();
        if prompt.is_empty() {
            return;
        }
        let folder = f.folder.read(cx).value().trim().to_string();
        let time_s = f.time.read(cx).value().trim().to_string();
        let date_s = f.date.read(cx).value().trim().to_string();
        let custom_s = f.custom.read(cx).value().trim().to_string();
        let typed_model = f.model_input.read(cx).value().trim().to_string();
        let model = (!typed_model.is_empty()).then_some(typed_model);
        let preserve = f.keep_rule.as_ref().is_some_and(|(kind, _)| {
            *kind == f.kind
                && match kind {
                    SchKind::Once => time_s.is_empty() && date_s.is_empty(),
                    SchKind::Custom => custom_s.is_empty(),
                    _ => false,
                }
        });
        let mut rule = match f.kind {
            SchKind::Once => serde_json::json!({"kind": "once", "date": date_s, "time": time_s}),
            SchKind::Daily => serde_json::json!({"kind": "daily", "time": time_s}),
            SchKind::Weekly => {
                let days: Vec<usize> = f.days.iter().enumerate().filter_map(|(i, &on)| on.then_some(i)).collect();
                serde_json::json!({"kind": "weekly", "days": days, "time": time_s})
            }
            SchKind::Custom => serde_json::json!({"kind": "custom", "cron": custom_s}),
        };
        if let Some(tz) = &f.timezone {
            rule["tz"] = serde_json::Value::String(tz.clone());
        }
        let mut body = match &f.editing_id {
            Some(id) => serde_json::json!({
                "op": "update",
                "id": id,
                "machine": f.machine,
                "folder": folder,
                "agent": f.agent,
                "prompt": prompt,
                "missed": if f.missed_run { "run" } else { "skip" },
            }),
            None => serde_json::json!({
                "op": "create",
                "machine": f.machine,
                "folder": folder,
                "agent": f.agent,
                "prompt": prompt,
                "missed": if f.missed_run { "run" } else { "skip" },
            }),
        };
        if !preserve {
            body["rule"] = rule;
        }
        if let Some(m) = model {
            body["model"] = serde_json::Value::String(m);
        } else if f.editing_id.is_some() {
            body["model"] = serde_json::Value::Null;
        }
        if let Some(a) = &f.account {
            body["account"] = serde_json::Value::String(a.clone());
        } else if f.editing_id.is_some() {
            body["account"] = serde_json::Value::Null;
        }
        if f.sent.is_some() {
            return;
        }
        f.sent = Some(f.draft(cx));
        let draft = serde_json::to_value(f.sent.as_ref().unwrap()).expect("schedule form contains only plain fields");
        self.app.update(cx, |app, cx| app.submit_schedule(body, Some(draft), cx));
        cx.notify();
    }

    fn available_agents(&self, app: &AppState, machine: &str, current: &str) -> Vec<&'static str> {
        let mut out = vec!["claude"];
        let mach = app.snap.machines.iter().find(|m| m.name == machine);
        let has_codex = mach.is_some_and(|m| {
            m.features.iter().any(|x| x == "codex") || m.accounts.iter().any(|a| a.agent.as_deref() == Some("codex"))
        }) || (machine == "auto"
            && app.snap.machines.iter().any(|m| m.features.iter().any(|x| x == "codex")));
        if has_codex || current == "codex" {
            out.push("codex");
        }
        for (id, ag) in
            [("antigravity", Agent::Antigravity), ("opencode", Agent::OpenCode), ("copilot", Agent::Copilot)]
        {
            let here = mach.is_some_and(|m| m.features.iter().any(|x| x == id) || m.acp(ag).is_some());
            if here || current == id {
                out.push(id);
            }
        }
        out
    }

    fn available_accounts(&self, app: &AppState, machine: &str, agent: &str) -> Vec<(String, String)> {
        if !matches!(agent, "claude" | "codex") {
            return Vec::new();
        }
        let mut out: Vec<(String, String)> = Vec::new();
        let iter: Box<dyn Iterator<Item = &sb_core::Machine>> = if machine == "auto" {
            Box::new(app.snap.machines.iter())
        } else {
            Box::new(app.snap.machines.iter().filter(|m| m.name == machine))
        };
        for m in iter {
            for a in &m.accounts {
                let row_agent = a.agent.as_deref().unwrap_or("claude");
                if row_agent != agent || a.id.is_empty() {
                    continue;
                }
                if !out.iter().any(|(id, _)| id == &a.id) {
                    let lbl = if a.name.trim().is_empty() { a.id.clone() } else { a.name.clone() };
                    out.push((a.id.clone(), lbl));
                }
            }
        }
        out
    }

    fn available_models(
        &self,
        app: &AppState,
        machine: &str,
        agent: &str,
        account: Option<&str>,
    ) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        fn push_uniq(out: &mut Vec<(String, String)>, id: String, label: String) {
            if !id.is_empty() && !out.iter().any(|(x, _)| x == &id) {
                let l = if label.trim().is_empty() { id.clone() } else { label };
                out.push((id, l));
            }
        }
        let mach = app.snap.machines.iter().find(|m| m.name == machine);
        if let Some(aid) = account {
            let row = mach
                .and_then(|m| m.accounts.iter().find(|a| a.id == aid))
                .or_else(|| app.snap.machines.iter().flat_map(|m| &m.accounts).find(|a| a.id == aid));
            if let Some(r) = row
                && !r.models.is_empty()
            {
                for m in &r.models {
                    push_uniq(&mut out, m.id.clone(), m.label.clone().unwrap_or_default());
                }
                return out;
            }
        }
        match agent {
            "claude" => {
                if let Some(list) = &app.models {
                    for m in list.models.iter().chain(list.more.iter()) {
                        push_uniq(&mut out, m.id.clone(), m.label.clone());
                    }
                }
                if out.is_empty() {
                    for (id, lbl) in [("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku")] {
                        push_uniq(&mut out, id.into(), lbl.into());
                    }
                }
            }
            "codex" => {
                let iter: Box<dyn Iterator<Item = &sb_core::Machine>> = match mach {
                    Some(m) => Box::new(std::iter::once(m)),
                    None => Box::new(app.snap.machines.iter()),
                };
                for m in iter {
                    for a in &m.accounts {
                        if a.agent.as_deref() == Some("codex") {
                            for mod_row in &a.models {
                                push_uniq(&mut out, mod_row.id.clone(), mod_row.label.clone().unwrap_or_default());
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        out
    }

    fn create_form(&self, t: &Theme, f: &ScheduleForm, cx: &Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let machines: Vec<(String, String)> = app
            .snap
            .machines
            .iter()
            .map(|m| (m.name.clone(), m.label.clone()))
            .chain((f.agent == "claude").then(|| ("auto".into(), "Auto".into())))
            .collect();
        let agents = self.available_agents(app, &f.machine, &f.agent);
        let accounts = self.available_accounts(app, &f.machine, &f.agent);
        let models = self.available_models(app, &f.machine, &f.agent, f.account.as_deref());
        let current_model = f.model_input.read(cx).value().to_string();
        let type_model = f.agent != "claude" && models.is_empty();
        let busy = app.busy.contains(&format!("schedule:{}", f.key()));
        let can_save = !busy && !f.prompt.read(cx).value().trim().is_empty();
        let save_label = if f.editing_id.is_some() { "Save changes" } else { "Save schedule" };
        let chip = |id: &'static str, label: &'static str, on: bool| {
            ui::line_btn(t, id, 24.)
                .px(px(8.))
                .text_size(crate::ui::font(12.))
                .when(on, |d| d.bg(t.accent).text_color(t.on_accent))
                .role(Role::Button)
                .child(label)
        };
        let day_names = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
        div()
            .id("sch-form")
            .mx(px(14.))
            .my(px(8.))
            .p(px(10.))
            .rounded(px(ui::R_CARD))
            .bg(t.panel)
            .border_1()
            .border_color(t.line2)
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(ui::R_CTRL))
                    .border_1()
                    .border_color(t.line2)
                    .bg(t.bg)
                    .text_size(crate::ui::font(12.5))
                    .child(gpui_base::Textarea::new(&f.prompt)),
            )
            .child(div().flex().flex_wrap().gap(px(4.)).children(machines.into_iter().map(|(id_m, lbl)| {
                let on = f.machine == id_m;
                let pick = id_m.clone();
                ui::line_btn(t, SharedString::from(format!("sch-m-{id_m}")), 24.)
                    .px(px(8.))
                    .text_size(crate::ui::font(12.))
                    .when(on, |d| d.bg(t.accent).text_color(t.on_accent))
                    .role(Role::Button)
                    .aria_label(lbl.clone())
                    .child(ui::machine_icon(&id_m, 14., if on { t.on_accent } else { t.dim }))
                    .child(lbl)
                    .on_click(on_visit(cx, move |this, _: &ClickEvent, window, cx| {
                        if let Some(c) = &mut this.creating {
                            c.machine = pick.clone();
                            c.account = None;
                            c.model_input.update(cx, |i, cx| i.set_value("", window, cx));
                            cx.notify();
                        }
                    }))
            })))
            .when(agents.len() > 1, |d| {
                d.child(div().flex().flex_wrap().gap(px(4.)).children(agents.into_iter().map(|ag| {
                    let on = f.agent == ag;
                    let pick = ag.to_string();
                    let first_m = app.snap.machines.first().map(|m| m.name.clone());
                    ui::line_btn(t, SharedString::from(format!("sch-ag-{ag}")), 24.)
                        .debug_selector(move || format!("sch-ag-{ag}"))
                        .px(px(8.))
                        .text_size(crate::ui::font(12.))
                        .when(on, |b| b.bg(t.accent).text_color(t.on_accent))
                        .role(Role::Button)
                        .aria_label(agent_label(ag))
                        .child(agent_label(ag))
                        .on_click(on_visit(cx, move |this, _: &ClickEvent, window, cx| {
                            if let Some(c) = &mut this.creating {
                                c.agent = pick.clone();
                                if c.agent != "claude"
                                    && c.machine == "auto"
                                    && let Some(m) = &first_m
                                {
                                    c.machine = m.clone();
                                }
                                c.account = None;
                                c.model_input.update(cx, |i, cx| i.set_value("", window, cx));
                                cx.notify();
                            }
                        }))
                })))
            })
            .when(!accounts.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(4.))
                        .child(
                            ui::line_btn(t, "sch-acct-default", 24.)
                                .px(px(8.))
                                .text_size(crate::ui::font(12.))
                                .when(f.account.is_none(), |b| b.bg(t.accent).text_color(t.on_accent))
                                .role(Role::Button)
                                .aria_label("Default account")
                                .child("Default account")
                                .on_click(on_visit(cx, |this, _: &ClickEvent, window, cx| {
                                    if let Some(c) = &mut this.creating {
                                        c.account = None;
                                        c.model_input.update(cx, |i, cx| i.set_value("", window, cx));
                                        cx.notify();
                                    }
                                })),
                        )
                        .children(accounts.into_iter().map(|(aid, lbl)| {
                            let on = f.account.as_deref() == Some(aid.as_str());
                            let pick = aid.clone();
                            ui::line_btn(t, SharedString::from(format!("sch-acct-{aid}")), 24.)
                                .debug_selector(move || format!("sch-acct-{aid}"))
                                .px(px(8.))
                                .text_size(crate::ui::font(12.))
                                .when(on, |b| b.bg(t.accent).text_color(t.on_accent))
                                .role(Role::Button)
                                .aria_label(lbl.clone())
                                .child(lbl)
                                .on_click(on_visit(cx, move |this, _: &ClickEvent, window, cx| {
                                    if let Some(c) = &mut this.creating {
                                        c.account = Some(pick.clone());
                                        c.model_input.update(cx, |i, cx| i.set_value("", window, cx));
                                        cx.notify();
                                    }
                                }))
                        })),
                )
            })
            .when(!models.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(4.))
                        .child(
                            ui::line_btn(t, "sch-mod-default", 24.)
                                .px(px(8.))
                                .text_size(crate::ui::font(12.))
                                .when(current_model.trim().is_empty(), |b| b.bg(t.accent).text_color(t.on_accent))
                                .role(Role::Button)
                                .aria_label("Default model")
                                .child("Default model")
                                .on_click(on_visit(cx, |this, _: &ClickEvent, window, cx| {
                                    if let Some(c) = &mut this.creating {
                                        c.model_input.update(cx, |i, cx| i.set_value("", window, cx));
                                        cx.notify();
                                    }
                                })),
                        )
                        .children(models.into_iter().map(|(mid, lbl)| {
                            let on = current_model.trim() == mid.as_str();
                            let pick = mid.clone();
                            ui::line_btn(t, SharedString::from(format!("sch-mod-{mid}")), 24.)
                                .debug_selector(move || format!("sch-mod-{mid}"))
                                .px(px(8.))
                                .text_size(crate::ui::font(12.))
                                .when(on, |b| b.bg(t.accent).text_color(t.on_accent))
                                .role(Role::Button)
                                .aria_label(lbl.clone())
                                .child(lbl)
                                .on_click(on_visit(cx, move |this, _: &ClickEvent, window, cx| {
                                    if let Some(c) = &mut this.creating {
                                        c.model_input.update(cx, |i, cx| i.set_value(pick.clone(), window, cx));
                                        cx.notify();
                                    }
                                }))
                        })),
                )
            })
            .when(type_model, |d| {
                d.child(
                    div()
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(ui::R_CTRL))
                        .border_1()
                        .border_color(t.line2)
                        .bg(t.bg)
                        .text_size(crate::ui::font(12.5))
                        .child(gpui_base::Input::new(&f.model_input)),
                )
            })
            .child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(ui::R_CTRL))
                    .border_1()
                    .border_color(t.line2)
                    .bg(t.bg)
                    .text_size(crate::ui::font(12.5))
                    .child(gpui_base::Input::new(&f.folder)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .child(chip("sch-k-once", "Once", f.kind == SchKind::Once).on_click(on_visit(
                        cx,
                        |this, _: &ClickEvent, _, cx| {
                            if let Some(c) = &mut this.creating {
                                c.kind = SchKind::Once;
                                cx.notify();
                            }
                        },
                    )))
                    .child(chip("sch-k-daily", "Daily", f.kind == SchKind::Daily).on_click(on_visit(
                        cx,
                        |this, _: &ClickEvent, _, cx| {
                            if let Some(c) = &mut this.creating {
                                c.kind = SchKind::Daily;
                                cx.notify();
                            }
                        },
                    )))
                    .child(chip("sch-k-weekly", "Weekly", f.kind == SchKind::Weekly).on_click(on_visit(
                        cx,
                        |this, _: &ClickEvent, _, cx| {
                            if let Some(c) = &mut this.creating {
                                c.kind = SchKind::Weekly;
                                cx.notify();
                            }
                        },
                    )))
                    .child(chip("sch-k-custom", "Custom", f.kind == SchKind::Custom).on_click(on_visit(
                        cx,
                        |this, _: &ClickEvent, _, cx| {
                            if let Some(c) = &mut this.creating {
                                c.kind = SchKind::Custom;
                                cx.notify();
                            }
                        },
                    ))),
            )
            .when_some(f.keep_rule.as_ref().filter(|(kind, _)| *kind == f.kind), |d, (_, summary)| {
                d.child(format!("Leave the timing blank to keep this schedule ({summary})."))
            })
            .when(f.kind == SchKind::Weekly, |d| {
                d.child(div().flex().flex_wrap().gap(px(4.)).children((0..7).map(|idx| {
                    let on = f.days[idx];
                    ui::line_btn(t, SharedString::from(format!("sch-d-{idx}")), 24.)
                        .px(px(7.))
                        .text_size(crate::ui::font(11.5))
                        .when(on, |b| b.bg(t.accent).text_color(t.on_accent))
                        .role(Role::Button)
                        .aria_label(day_names[idx])
                        .child(day_names[idx])
                        .on_click(on_visit(cx, move |this, _: &ClickEvent, _, cx| {
                            if let Some(c) = &mut this.creating {
                                c.days[idx] = !c.days[idx];
                                cx.notify();
                            }
                        }))
                })))
            })
            .when(f.kind != SchKind::Custom, |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .when(f.kind == SchKind::Once, |r| {
                            r.child(
                                div()
                                    .flex_1()
                                    .px(px(8.))
                                    .py(px(4.))
                                    .rounded(px(ui::R_CTRL))
                                    .border_1()
                                    .border_color(t.line2)
                                    .bg(t.bg)
                                    .text_size(crate::ui::font(12.5))
                                    .child(gpui_base::Input::new(&f.date)),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .px(px(8.))
                                .py(px(4.))
                                .rounded(px(ui::R_CTRL))
                                .border_1()
                                .border_color(t.line2)
                                .bg(t.bg)
                                .text_size(crate::ui::font(12.5))
                                .child(gpui_base::Input::new(&f.time)),
                        ),
                )
            })
            .when(f.kind == SchKind::Custom, |d| {
                d.child(
                    div()
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(ui::R_CTRL))
                        .border_1()
                        .border_color(t.line2)
                        .bg(t.bg)
                        .text_size(crate::ui::font(12.5))
                        .child(gpui_base::Input::new(&f.custom)),
                )
            })
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(chip("sch-miss-skip", "Skip if missed", !f.missed_run).on_click(on_visit(
                        cx,
                        |this, _: &ClickEvent, _, cx| {
                            if let Some(c) = &mut this.creating {
                                c.missed_run = false;
                                cx.notify();
                            }
                        },
                    )))
                    .child(chip("sch-miss-run", "Run late if missed", f.missed_run).on_click(on_visit(
                        cx,
                        |this, _: &ClickEvent, _, cx| {
                            if let Some(c) = &mut this.creating {
                                c.missed_run = true;
                                cx.notify();
                            }
                        },
                    ))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        ui::line_btn(t, "sch-save", 28.)
                            .debug_selector(|| "sch-save".into())
                            .role(Role::Button)
                            .aria_label(save_label)
                            .child(save_label)
                            .when(!can_save, |d| d.opacity(ui::OFF).cursor_default())
                            .on_click(on_visit(cx, move |this, _: &ClickEvent, _, cx| {
                                if can_save {
                                    this.save_schedule(cx)
                                }
                            })),
                    )
                    .child(
                        ui::ghost(t, "sch-cancel", Some("Cancel"), None)
                            .h(crate::ui::font(28.))
                            .role(Role::Button)
                            .aria_label("Cancel schedule changes")
                            .on_click(on_visit(cx, |this, _: &ClickEvent, _, cx| {
                                this.cancel_schedule_form();
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    fn schedule_row(&self, t: &Theme, sc: &Schedule, first: bool, cx: &Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let busy = app.busy.contains(&format!("schedule:{}", sc.id));
        let title = sc.title();
        let next = sc.next_at.filter(|_| sc.enabled).map(|at| fmt::when_exact(app.snap.local(at), AppState::now()));
        let mut status_parts = vec![sc.summary.clone(), sc.missed_label().to_string()];
        if let Some(w) = next {
            status_parts.push(format!("Next {w}"));
        } else if !sc.enabled {
            status_parts.push("Paused".into());
        }
        if let Some(reason) = &sc.hold_reason {
            status_parts.push(reason.clone());
        } else if sc.running {
            status_parts.push("Running".into());
        } else if sc.blocked {
            status_parts.push("Blocked by budget".into());
        }
        let mut meta_parts: Vec<String> = vec![sc.on().to_string()];
        let seg = fmt::last_seg(&sc.folder);
        if !seg.is_empty() {
            meta_parts.push(seg.to_string());
        }
        if !sc.agent.is_empty() && sc.agent != "claude" {
            meta_parts.push(agent_label(&sc.agent).to_string());
        }
        if let Some(m) = sc.model.as_deref().filter(|s| !s.is_empty()) {
            meta_parts.push(m.to_string());
        }
        if let Some(a) = sc.account.as_deref().filter(|s| !s.is_empty() && *s != "default") {
            meta_parts.push(a.to_string());
        }
        let meta = meta_parts.join(", ");
        let show_hist = self.hist_open.contains(&sc.id);
        let op = |what: &'static str| {
            let id = sc.id.clone();
            press(cx, move |this, _: &ClickEvent, _, cx| this.sch_act(serde_json::json!({"op": what, "id": id}), cx))
        };
        let sc_edit = sc.clone();
        let edit_click =
            press(cx, move |this, _: &ClickEvent, window, cx| this.open_edit_schedule(&sc_edit, window, cx));
        let toggle_word = if sc.enabled { "Pause" } else { "Resume" };
        let toggle_op = if sc.enabled { "pause" } else { "resume" };
        let id_h = sc.id.clone();
        let hist_lbl = format!("History ({})", sc.history.len());
        let mut hist_els: Vec<AnyElement> = Vec::new();
        if show_hist {
            for r in &sc.history {
                let when = fmt::when_exact(app.snap.local(r.at), AppState::now());
                let open_btn = r.key(&sc.machine).filter(|k| app.snap.session(k).is_some()).map(|k| {
                    let go = press(cx, move |this, _: &ClickEvent, window, cx| this.go_to(k.clone(), window, cx));
                    ui::ghost(t, SharedString::from(format!("sch-open-{}", r.id)), Some("Open chat"), None)
                        .aria_label("Open chat")
                        .role(Role::Button)
                        .on_click(go)
                });
                hist_els.push(
                    div()
                        .pt(px(4.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(small(t, format!("{when} - {}", r.says())))
                        .children(open_btn)
                        .into_any_element(),
                );
            }
            if hist_els.is_empty() {
                hist_els.push(small(t, "No runs yet.").into_any_element());
            }
        }
        div()
            .id(SharedString::from(format!("sch-row-{}", sc.id)))
            .role(Role::ListItem)
            .w_full()
            .min_w_0()
            .px(px(14.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(3.))
            .when(!first, |d| d.border_t_1().border_color(t.line))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        ui::line(title.clone())
                            .flex_1()
                            .text_size(crate::ui::font(13.5))
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(ui::machine_icon(&sc.machine, 13., t.dim))
                    .child(
                        ui::line(meta).flex_none().max_w(px(160.)).text_size(crate::ui::font(12.)).text_color(t.dim),
                    ),
            )
            .child(small(t, status_parts.join(" · ")))
            .child(
                div()
                    .mt(px(3.))
                    .ml(px(-6.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        ui::ghost(t, SharedString::from(format!("sch-run-{}", sc.id)), Some("Run now"), None)
                            .aria_label("Run now")
                            .debug_selector(|| "sch-run".into())
                            .role(Role::Button)
                            .when(busy || sc.running, |d| d.opacity(ui::OFF).cursor_default())
                            .on_click(op("run")),
                    )
                    .child(
                        ui::ghost(t, SharedString::from(format!("sch-edit-{}", sc.id)), Some("Edit"), None)
                            .aria_label("Edit schedule")
                            .debug_selector(|| "sch-edit".into())
                            .role(Role::Button)
                            .when(busy, |d| d.opacity(ui::OFF).cursor_default())
                            .on_click(edit_click),
                    )
                    .child(
                        ui::ghost(t, SharedString::from(format!("sch-tog-{}", sc.id)), Some(toggle_word), None)
                            .aria_label(toggle_word)
                            .debug_selector(|| "sch-tog".into())
                            .role(Role::Button)
                            .when(busy, |d| d.opacity(ui::OFF).cursor_default())
                            .on_click(op(toggle_op)),
                    )
                    .child(
                        ui::ghost(t, SharedString::from(format!("sch-hist-{}", sc.id)), Some(&hist_lbl), None)
                            .aria_label(hist_lbl.clone())
                            .role(Role::Button)
                            .on_click(press(cx, move |this, _: &ClickEvent, _, cx| {
                                if !this.hist_open.remove(&id_h) {
                                    this.hist_open.insert(id_h.clone());
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        ui::ghost(t, SharedString::from(format!("sch-del-{}", sc.id)), Some("Delete"), None)
                            .aria_label("Delete schedule")
                            .debug_selector(|| "sch-del".into())
                            .role(Role::Button)
                            .when(busy, |d| d.opacity(ui::OFF).cursor_default())
                            .on_click(op("delete")),
                    ),
            )
            .when(show_hist, |d| {
                d.child(
                    div()
                        .mt(px(4.))
                        .pl(px(10.))
                        .border_l_2()
                        .border_color(t.line2)
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .children(hist_els),
                )
            })
            .into_any_element()
    }

    /// Opens the text of an item. A long one is only cut in the list: the whole of it is fetched first.
    fn write(&mut self, it: &Item, window: &mut Window, cx: &mut Context<Self>) {
        self.asks = None;
        let id = it.id.clone();
        if let Some(text) = complete_prompt(it, &id) {
            return self.write_in(id, text, window, cx);
        }
        let visit = self.app.read(cx).prefs_epoch;
        let core = self.app.read(cx).page_core.clone();
        let got = cx.background_executor().spawn({
            let id = id.clone();
            async move { core.later_item(&id) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let got = got.await;
            let _ = this.update_in(cx, |this, window, cx| match got.map(|i| complete_prompt(&i, &id)) {
                _ if visit != this.app.read(cx).prefs_epoch => {}
                Ok(Some(text)) => this.write_in(id, text, window, cx),
                Ok(None) => {
                    this.app.update(cx, |s, cx| s.toast("Couldn't read the whole message. Try again.", None, true, cx))
                }
                Err(e) => {
                    let why = Some(format!("{e} Check History and try again."));
                    this.app.update(cx, |s, cx| s.toast("Couldn't open the scheduled chat.", why, true, cx))
                }
            });
        })
        .detach();
    }

    fn write_in(&mut self, id: String, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.edits.iter().any(|e| e.id == id) {
            return; // (a second press, whose answer came late)
        }
        let input = cx.new(|cx| TextareaState::new(window, cx).placeholder("What should the chat do?").auto_grow(2, 8));
        input.update(cx, |i, cx| {
            i.set_value(text.clone(), window, cx);
            i.focus(window, cx);
        });
        self.edits.push(Edit { id, original: text, text: input, timing: None, sent: None });
        cx.notify();
    }

    fn reset_preview(&self, id: &str, kind: &str, cx: &Context<Self>) -> Option<(f64, String)> {
        let app = self.app.read(cx);
        let item = app.snap.later.iter().find(|i| i.id == id)?;
        let agent = item.agent.as_deref().unwrap_or("claude");
        let account = item.account.as_deref().unwrap_or(if agent == "codex" { "codex-default" } else { "default" });
        let source = app.accounts().into_iter().find(|a| a.id == account && a.agent.key() == agent)?;
        let now = app.snap.server_now.unwrap_or_else(|| chrono::Local::now().timestamp() as f64);
        let at = crate::usage::reset_start(&source, kind, now)?;
        let computer = item.label.as_deref().unwrap_or(&item.machine);
        let task = if item.prompt_cut {
            self.edits.iter().find(|e| e.id == id && !e.original.is_empty())?.original.as_str()
        } else {
            item.prompt.as_deref().or(item.name.as_deref()).unwrap_or(&item.id)
        };
        Some((at, format!("Earliest start {} · {computer} · {}\n{task}", crate::usage::local_date(at), source.name)))
    }

    fn save(&mut self, id: &str, preview: Option<f64>, cx: &mut Context<Self>) {
        let Some(e) = self.edits.iter_mut().find(|e| e.id == id) else { return };
        let text = e.text.read(cx).value().trim().to_string();
        let body = if let Some(kind) = e.timing {
            let when = if kind == "now" {
                serde_json::json!({"kind": "now"})
            } else {
                let Some(mut w) = crate::sheet::queue_rule(kind, &text) else { return };
                if matches!(kind, "five" | "week") {
                    let Some(at) = preview else { return };
                    w["at"] = serde_json::json!(at);
                }
                w
            };
            serde_json::json!({"op":"change", "id":e.id, "when":when})
        } else {
            if text.is_empty() {
                return;
            }
            serde_json::json!({"op":"change", "id":e.id, "prompt":text, "previous_prompt":e.original})
        };
        if e.sent.is_some() {
            return;
        }
        e.sent = Some(e.text.read(cx).value().to_string());
        self.act(body, cx);
    }

    /// The box goes once the server took its text. A save that failed leaves it as it is.
    fn saved(&mut self, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        self.edits.retain_mut(|e| {
            if e.sent.is_none() || app.busy.contains(&later_busy(&e.id)) {
                return true;
            }
            let current = e.text.read(cx).value().to_string();
            let sent = e.sent.take().unwrap();
            if !app.later_took.contains(&e.id) {
                return true;
            }
            e.original = sent.trim().to_owned();
            sent != current
        });
        if let Some(f) = &mut self.creating
            && f.sent.is_some()
            && !app.busy.contains(&format!("schedule:{}", f.key()))
        {
            let unchanged = f.sent.take() == Some(f.draft(cx));
            if app.schedules_took.contains(f.key()) {
                if unchanged {
                    self.creating = None;
                } else if f.editing_id.is_none() {
                    f.editing_id = app.created_schedule.clone();
                }
            }
        }
    }

    fn go_to(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        self.before = None;
        self.close(window, cx);
        self.app.update(cx, |_, cx| cx.emit(AppEvent::OpenTerm { key, resume: false }));
    }

    fn row(&self, t: &Theme, it: &Item, up: Option<String>, first: bool, cx: &Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let busy = app.busy.contains(&later_busy(&it.id));
        let title = it.title();
        let id = |what: &str| SharedString::from(format!("wt-{what}-{}", it.id));
        let quiet = |what: &str, label: &str| {
            let name = format!("wt-{what}");
            ui::ghost(t, id(what), Some(label), None)
                .debug_selector(move || name)
                .role(Role::Button)
                .aria_label(format!("{label}, {title}"))
                .when(busy, |d| d.opacity(ui::OFF).cursor_default())
        };
        let op = |what: &'static str| {
            let id = it.id.clone();
            press(cx, move |this, _: &ClickEvent, _, cx| this.act(serde_json::json!({"op": what, "id": id}), cx))
        };
        let mut acts: Vec<AnyElement> = Vec::new();
        let asking = self.asks.as_ref().is_some_and(|a| same_retry(a, it));
        if it.can("retry") && !asking {
            // What may have started already, or needs a yes for its folder, asks first.
            let asks = it.unsure() || it.wants_trust();
            let reviewed = it.clone();
            let word = if !it.unsure() && it.wants_trust() { "Allow this folder" } else { "Retry" };
            let b = ui::line_btn(t, id("retry"), 26.)
                .debug_selector(|| "wt-retry".into())
                .mr(px(4.))
                .role(Role::Button)
                .aria_label(format!("{word}, {title}"))
                .child(word)
                .when(busy, |d| d.opacity(ui::OFF).cursor_default());
            let b = if asks {
                b.on_click(press(cx, move |this, _: &ClickEvent, _, cx| {
                    this.asks = Some(reviewed.clone());
                    cx.notify();
                }))
            } else {
                b.on_click(press(cx, move |this, _: &ClickEvent, _, cx| {
                    if this.app.read(cx).snap.later.iter().any(|i| same_retry(i, &reviewed)) {
                        this.act(serde_json::json!({"op":"retry", "id":reviewed.id}), cx);
                    }
                }))
            };
            acts.push(b.into_any_element());
        }
        if let Some(k) = it.key().filter(|k| app.snap.session(k).is_some()) {
            let go = press(cx, move |this, _: &ClickEvent, window, cx| this.go_to(k.clone(), window, cx));
            acts.push(quiet("open", "Open chat").on_click(go).into_any_element());
        }
        if let Some(before) = up {
            let i = it.id.clone();
            let go = press(cx, move |this, _: &ClickEvent, _, cx| {
                this.act(serde_json::json!({"op": "move", "id": i, "before": before}), cx)
            });
            acts.push(quiet("up", "Move up").on_click(go).into_any_element());
        }
        if it.can("move")
            && let Some(body) = later::move_down(&app.snap.later, &it.id)
        {
            let go = press(cx, move |this, _: &ClickEvent, _, cx| this.act(body.clone(), cx));
            acts.push(quiet("down", "Move down").on_click(go).into_any_element());
        }
        let edit = self
            .edits
            .iter()
            .find(|e| e.id == it.id && if e.timing.is_some() { it.can_reschedule() } else { it.can_edit() });
        if it.can_reschedule() && edit.is_none() {
            let key = it.id.clone();
            let fetch_prompt = it.prompt_cut;
            let initial_kind = if it.machine == "auto" && it.when_kind() == "on" { "at" } else { it.when_kind() };
            let initial_at = it.when_at().map(|ts| app.snap.local(ts)).and_then(|ts| {
                chrono::DateTime::from_timestamp(ts.round() as i64, 0)
                    .map(|dt| dt.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
            });
            acts.push(
                quiet("timing", "Change start")
                    .on_click(press(cx, move |v, _, window, cx| {
                        if v.edits.iter().any(|e| e.id == key) {
                            return;
                        }
                        let text =
                            cx.new(|cx| TextareaState::new(window, cx).placeholder("YYYY-MM-DD HH:MM").auto_grow(1, 1));
                        cx.observe(&text, |_, _, cx| cx.notify()).detach();
                        let prefill = initial_at.clone();
                        text.update(cx, |i, cx| {
                            if let Some(val) = prefill {
                                i.set_value(val, window, cx);
                            }
                            i.focus(window, cx);
                        });
                        v.edits.push(Edit {
                            id: key.clone(),
                            original: String::new(),
                            text,
                            timing: Some(initial_kind),
                            sent: None,
                        });
                        if fetch_prompt {
                            let visit = v.app.read(cx).prefs_epoch;
                            let core = v.app.read(cx).page_core.clone();
                            let id = key.clone();
                            cx.spawn(async move |this, cx| {
                                let target = id.clone();
                                let got = cx.background_executor().spawn(async move { core.later_item(&target) }).await;
                                let _ = this.update(cx, |v, cx| {
                                    if visit != v.app.read(cx).prefs_epoch {
                                        return;
                                    }
                                    if let Some(text) = got.ok().and_then(|i| complete_prompt(&i, &id)) {
                                        if let Some(edit) =
                                            v.edits.iter_mut().find(|e| e.id == id && e.timing.is_some())
                                        {
                                            edit.original = text;
                                            cx.notify();
                                        }
                                    } else {
                                        v.app.update(cx, |s, cx| {
                                            s.toast(
                                                "Couldn’t read the whole task. Reopen Change start.",
                                                None,
                                                true,
                                                cx,
                                            )
                                        });
                                    }
                                });
                            })
                            .detach();
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        if it.can_edit() && edit.is_none() {
            let i = it.clone();
            let go = press(cx, move |this, _: &ClickEvent, window, cx| this.write(&i, window, cx));
            acts.push(quiet("change", "Edit task").on_click(go).into_any_element());
        }
        if it.can("cancel") {
            acts.push(quiet("cancel", it.cancel_label()).on_click(op("cancel")).into_any_element());
        }
        if it.can("clear") {
            acts.push(quiet("clear", "Clear").on_click(op("clear")).into_any_element());
        }
        let place = it.folder.as_deref().map(fmt::last_seg).filter(|f| !f.is_empty());
        let meta = std::iter::once(it.on().to_string()).chain(place).collect::<Vec<_>>().join(", ");
        let says = waiting_detail(it, &app.snap, AppState::now());
        let ink = match it.state.as_str() {
            _ if it.wants_trust() => t.need,
            "unclear" => t.need,
            "failed" => t.bad,
            _ if it.live() => t.ink2,
            _ => t.dim,
        };
        let quiet_first = !it.can("retry") || asking;
        div()
            .id(id("row"))
            .role(Role::ListItem)
            .aria_label(format!("{title}. {meta}. {says}"))
            .w_full()
            .min_w_0()
            .px(px(14.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(3.))
            .when(!first, |d| d.border_t_1().border_color(t.line))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(it.wants_look(), |d| d.child(div().flex_none().size(px(7.)).rounded_full().bg(ink)))
                    .child(
                        ui::line(title.clone())
                            .flex_1()
                            .text_size(crate::ui::font(13.5))
                            .font_weight(FontWeight::SEMIBOLD),
                    ),
            )
            .child(small(t, meta))
            .child(small(t, says).text_color(ink))
            .children(asking.then(|| self.question(t, it, cx)))
            .children(edit.map(|e| self.edit_box(t, e, busy, cx)))
            .when(!acts.is_empty(), |d| {
                d.child(
                    div()
                        .mt(px(3.))
                        .when(quiet_first, |d| d.ml(px(-6.)))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.))
                        .children(acts),
                )
            })
            .into_any_element()
    }

    fn edit_box(&self, t: &Theme, e: &Edit, busy: bool, cx: &Context<Self>) -> AnyElement {
        let id = |what: &str| SharedString::from(format!("wt-{what}-{}", e.id));
        let value = e.text.read(cx).value().to_string();
        let reset = e.timing.filter(|kind| matches!(*kind, "five" | "week"));
        let preview = reset.and_then(|kind| self.reset_preview(&e.id, kind, cx));
        let instant = preview.as_ref().map(|(at, _)| *at);
        let off = busy
            || (reset.is_some() && instant.is_none())
            || match e.timing {
                Some("now") => false,
                Some(kind) => crate::sheet::queue_rule(kind, value.trim()).is_none(),
                None => value.trim().is_empty(),
            };
        let auto = self.app.read(cx).snap.later.iter().any(|i| i.id == e.id && i.machine == "auto");
        let (i, mine) = (e.id.clone(), e.id.clone());
        let no = press(cx, move |this, _: &ClickEvent, _, cx| {
            this.edits.retain(|e| e.id != i);
            cx.notify();
        });
        div()
            .mt(px(6.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .when_some(e.timing, |d, timing| {
                let mut choices = div().flex().flex_wrap().gap(px(4.));
                for (kind, label) in [
                    ("now", "Start now"),
                    ("at", "At a time"),
                    ("on", "When online"),
                    ("five", "5-hour reset"),
                    ("week", "Weekly reset"),
                ] {
                    if auto && kind == "on" {
                        continue;
                    }
                    let key = e.id.clone();
                    let sel_id = format!("wt-when-{kind}");
                    choices = choices.child(
                        ui::seg_btn(t, id(kind), timing == kind, busy)
                            .debug_selector(move || sel_id.clone())
                            .aria_label(label)
                            .child(label)
                            .on_click(press(cx, move |v, _, _, cx| {
                                if let Some(edit) =
                                    v.edits.iter_mut().find(|item| item.id == key && item.sent.is_none())
                                {
                                    edit.timing = Some(kind);
                                    cx.notify();
                                }
                            })),
                    );
                }
                d.child(choices)
                    .when(reset.is_some(), |d| {
                        d.child(ui::wrap(
                            preview
                                .map(|(_, text)| text)
                                .unwrap_or_else(|| "Waiting for the full task and this account’s reset time.".into()),
                        ))
                    })
                    .when(timing == "at", |d| d.child(small(t, "Choose a future local time within one year.")))
            })
            .when(e.timing.is_none() || e.timing == Some("at"), |d| {
                d.child(
                    div()
                        .px(px(9.))
                        .py(px(7.))
                        .rounded(px(ui::R_CTRL))
                        .border_1()
                        .border_color(t.line2)
                        .bg(t.bg)
                        .text_size(crate::ui::font(13.))
                        .line_height(relative(1.45))
                        .text_color(t.ink)
                        .child(gpui_base::Textarea::new(&e.text)),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(
                        ui::line_btn(t, id("save"), 28.)
                            .debug_selector(|| "wt-save".into())
                            .aria_label("Save changes")
                            .role(Role::Button)
                            .child("Save")
                            .when(off, |d| d.opacity(ui::OFF).cursor_default())
                            .on_click(press(cx, move |this, _: &ClickEvent, _, cx| {
                                if !off {
                                    this.save(&mine, instant, cx)
                                }
                            })),
                    )
                    .child(
                        ui::ghost(t, id("keep"), Some("Discard changes"), None)
                            .h(crate::ui::font(28.))
                            .aria_label("Discard changes")
                            .role(Role::Button)
                            .on_click(no),
                    ),
            )
            .into_any_element()
    }

    /// Before it starts a second time, or in a folder that nobody said yes to yet.
    fn question(&self, t: &Theme, it: &Item, cx: &Context<Self>) -> AnyElement {
        let id = |what: &str| SharedString::from(format!("wt-{what}-{}", it.id));
        let trust = it.wants_trust();
        let shown = it.folder.clone().unwrap_or_default();
        let (title, body, yes) = if trust {
            let agent = Agent::parse(it.agent.as_deref());
            let w = if agent.is_acp() {
                crate::trust::acp(agent, &shown, it.on(), None)
            } else {
                crate::trust::words(&shown, false, it.on(), "start the chat")
            };
            let warning = if it.chat.is_some() { TWICE_CHAT } else { TWICE };
            let body = if it.unsure() { format!("{warning} {}", w.body) } else { w.body };
            (w.title, body, w.yes)
        } else if it.chat.is_some() {
            ("Send this message again?".to_string(), TWICE_CHAT.to_string(), "Send again".to_string())
        } else {
            ("Start this chat again?".to_string(), TWICE.to_string(), "Start again".to_string())
        };
        let reviewed = it.clone();
        let mut retry = serde_json::json!({"op": "retry", "id": it.id});
        if trust {
            retry["trust"] = true.into();
        }
        let no = press(cx, |this, _: &ClickEvent, _, cx| {
            this.asks = None;
            cx.notify();
        });
        div()
            .id(id("ask"))
            .child(ui::spoken(id("warning"), format!("{title} {body}")))
            .role(Role::Group)
            .aria_label(title.clone())
            .mt(px(6.))
            .p(px(12.))
            .rounded(px(ui::R_CARD))
            .bg(t.panel)
            .shadow(vec![Theme::ring(t.need.alpha(0.55))])
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(ui::wrap(title).text_size(crate::ui::font(13.)).font_weight(FontWeight::SEMIBOLD).text_color(t.ink))
            .child(
                crate::trust::lines(&body)
                    .text_size(crate::ui::font(12.5))
                    .line_height(relative(1.45))
                    .text_color(t.ink2),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(
                        ui::line_btn(t, id("yes"), 28.)
                            .debug_selector(|| "wt-yes".into())
                            .role(Role::Button)
                            .aria_label(yes.clone())
                            .child(yes)
                            .on_click(press(cx, move |this, _: &ClickEvent, _, cx| {
                                if this.asks.as_ref().is_some_and(|a| same_retry(a, &reviewed))
                                    && this.app.read(cx).snap.later.iter().any(|i| same_retry(i, &reviewed))
                                {
                                    this.act(retry.clone(), cx);
                                }
                            })),
                    )
                    .child(
                        ui::ghost(t, id("no"), Some("Not now"), None)
                            .h(crate::ui::font(28.))
                            .role(Role::Button)
                            .aria_label("Not now")
                            .on_click(no),
                    ),
            )
            .into_any_element()
    }

    fn panel(&self, (win_w, win_h): (f32, f32), cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let snap = &self.app.read(cx).snap;
        let items = &snap.later;
        let schedules = &snap.schedules;
        let (look, live, over) = later::parts(items);
        let mut rows: Vec<AnyElement> = Vec::new();
        let app = self.app.read(cx);
        for (u, key) in app.waiting_messages() {
            let chat = snap.session(key);
            let name = chat.map_or("Chat", |s| s.topic.as_str());
            let status = if app.delivering.contains(&u.id) {
                "Sending message"
            } else if u.why.is_some() {
                "Message refused"
            } else {
                "Message unconfirmed"
            };
            let mut row =
                div().flex().gap(px(6.)).px(px(14.)).py(px(6.)).child(small(&t, format!("{status} · {name}")).flex_1());
            if chat.is_some() {
                let key = key.to_owned();
                let home = app.chat_home();
                row = row.child(
                    ui::line_btn(&t, SharedString::from(format!("pending-{}", u.id)), 28.)
                        .role(Role::Button)
                        .aria_label(format!("Open {name} to check message"))
                        .child("Open chat")
                        .on_click(press(cx, move |v, _, window, cx| {
                            if v.app.read(cx).chat_home() != home {
                                return;
                            }
                            v.close(window, cx);
                            v.app.update(cx, |_, cx| cx.emit(AppEvent::OpenTerm { key: key.clone(), resume: false }));
                        })),
                );
            } else if !app.delivering.contains(&u.id) {
                let id = u.id.clone();
                let text = u.text.clone();
                row = row.child(
                    ui::line_btn(&t, SharedString::from(format!("copy-message-{id}")), 28.)
                        .role(Role::Button)
                        .aria_label("Copy waiting message")
                        .child("Copy message")
                        .on_click(press(cx, move |v, _, _, cx| {
                            if v.app.read(cx).waiting_messages().any(|(u, _)| u.id == id) {
                                crate::state::copy_text(cx, text.clone());
                            }
                        })),
                );
            }
            rows.push(row.into_any_element());
        }
        for w in self.app.read(cx).waiting_work() {
            let title = format!("{} · {}", w.action, w.label);
            let status = if w.uploaded.is_some() {
                "Uploaded. Copy the path to put it in the chat."
            } else if w.active {
                "Waiting for an answer"
            } else if w.retryable(AppState::now()) {
                "No answer yet. Retry uses the same request."
            } else {
                "No answer. Check the result before trying again."
            };
            let mut row = div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .px(px(14.))
                .py(px(8.))
                .child(ui::wrap(title.clone()))
                .child(small(&t, status));
            if !w.active {
                let mut buttons = div().flex().gap(px(6.));
                if w.action == "Account change" {
                    let home = w.home.clone();
                    buttons = buttons.child(
                        ui::line_btn(&t, SharedString::from(format!("check-{}", w.id)), 28.)
                            .role(Role::Button)
                            .aria_label("Refresh accounts")
                            .child("Refresh accounts")
                            .on_click(press(cx, move |v, _, _, cx| {
                                v.app.update(cx, |s, cx| {
                                    if s.chat_home() != home {
                                        return;
                                    }
                                    s.reload_accounts(cx);
                                    s.refresh_accounts(cx);
                                });
                            })),
                    );
                }
                if let Some(path) = w.uploaded.clone() {
                    let id = w.id.clone();
                    buttons = buttons.child(
                        ui::line_btn(&t, SharedString::from(format!("copy-{id}")), 28.)
                            .role(Role::Button)
                            .aria_label(format!("Copy path for {}", w.label))
                            .child("Copy path")
                            .on_click(press(cx, move |v, _, _, cx| {
                                if !v
                                    .app
                                    .read(cx)
                                    .outstanding()
                                    .any(|r| r.id == id && r.uploaded.as_ref() == Some(&path))
                                {
                                    return;
                                }
                                crate::state::copy_text(cx, path.clone());
                                v.app.update(cx, |s, cx| s.revisit(&id, false, cx));
                            })),
                    );
                }
                for (label, retry) in [("Retry", true), ("Dismiss", false)] {
                    if retry && !w.retryable(AppState::now()) {
                        continue;
                    }
                    let id = w.id.clone();
                    buttons = buttons.child(
                        ui::line_btn(&t, SharedString::from(format!("work-{label}-{id}")), 28.)
                            .role(Role::Button)
                            .aria_label(format!("{label} {title}"))
                            .child(label)
                            .on_click(press(cx, move |v, _, _, cx| {
                                v.app.update(cx, |s, cx| s.revisit(&id, retry, cx));
                            })),
                    );
                }
                row = row.child(buttons);
            }
            rows.push(row.into_any_element());
        }
        if let Some(form) = &self.creating {
            rows.push(self.create_form(&t, form, cx));
        }
        for (head, part, past) in
            [("Needs your attention", look, false), ("Waiting", live, false), ("Past tasks", over, true)]
        {
            if past && !schedules.is_empty() {
                rows.push(
                    div()
                        .px(px(14.))
                        .pt(px(10.))
                        .text_size(crate::ui::font(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.dim)
                        .child("Schedules")
                        .into_any_element(),
                );
                for (n, sc) in schedules.iter().enumerate() {
                    rows.push(self.schedule_row(&t, sc, n == 0, cx));
                }
            }
            for (n, it) in part.into_iter().enumerate() {
                if n == 0 {
                    let line = !rows.is_empty();
                    rows.push(
                        div()
                            .px(px(14.))
                            .pt(px(10.))
                            .when(line, |d| d.border_t_1().border_color(t.line2))
                            .text_size(crate::ui::font(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.dim)
                            .child(head)
                            .into_any_element(),
                    );
                }
                let up = later::above(items, &it.id).filter(|_| it.can("move")).map(str::to_string);
                rows.push(self.row(&t, it, up, n == 0, cx));
            }
        }
        rows.push(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(14.))
                .py(px(8.))
                .child("Sent by chats")
                .child(
                    ui::line_btn(&t, "sent-refresh", 26.).aria_label("Refresh sent tasks").child("Refresh").on_click(
                        press(cx, |v, _, _, cx| {
                            v.sent_notice = None;
                            v.read_sent(cx);
                            cx.notify();
                        }),
                    ),
                )
                .into_any_element(),
        );
        if let Some(message) = &self.sent_notice {
            rows.push(small(&t, message.clone()).px(px(14.)).pb(px(14.)).into_any_element());
        }
        let mut any = false;
        for task in self.sent_work.iter().filter(|r| r.visible(items)) {
            any = true;
            let id = task.id.clone();
            let title = task.name.as_deref().filter(|n| !n.is_empty()).or(task.task.as_deref()).unwrap_or("Task");
            let busy = self.stopping.contains(&id);
            let status = if busy { "Stopping" } else { task.status() };
            let place = task.label.as_deref().unwrap_or("Auto");
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .px(px(14.))
                    .py(px(10.))
                    .border_t_1()
                    .border_color(t.line)
                    .child(
                        ui::wrap(title.to_string())
                            .text_size(crate::ui::font(13.5))
                            .line_clamp(3)
                            .text_ellipsis()
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(small(&t, format!("From {}", task.sender())))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(ui::machine_icon(task.machine.as_deref().unwrap_or("auto"), 14., t.dim))
                            .child(small(&t, format!("{status} · {place}")).flex_1())
                            .when(!busy && task.can_stop(), |d| {
                                d.child(
                                    ui::line_btn(&t, SharedString::from(format!("stop-{id}")), 28.)
                                        .aria_label(format!("Stop {title}"))
                                        .child("Stop")
                                        .on_click(press(cx, move |v, _, _, cx| v.stop_sent(id.clone(), cx))),
                                )
                            }),
                    )
                    .children(task.note.clone().or_else(|| task.error.clone()).map(|line| small(&t, line)))
                    .into_any_element(),
            );
        }
        if self.sent_loading {
            rows.push(small(&t, "Checking sent tasks…").px(px(14.)).pb(px(14.)).into_any_element());
        } else if !any && self.sent_notice.is_none() {
            rows.push(div().px(px(14.)).py(px(16.)).child(small(&t, "No other sent tasks.")).into_any_element());
        }
        let title = if app.waiting_work().next().is_some() || app.waiting_messages().next().is_some() {
            "Waiting and scheduled work"
        } else {
            "Scheduled work"
        };
        let mut shadow = t.drop();
        shadow.push(Theme::ring(t.line2));
        let panel = div()
            .id("wt-panel")
            .role(Role::Dialog)
            .aria_label(title)
            .track_focus(&self.focus)
            .key_context("Board WaitList")
            .on_action(cx.listener(|_, _: &crate::view::FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &crate::view::FocusPrev, window, cx| window.focus_prev(cx)))
            .on_action(cx.listener(|this, _: &crate::view::Escape, window, cx| {
                let at = this.edits.iter().position(|e| e.text.focus_handle(cx).is_focused(window));
                if this.asks.take().is_some()
                    || this.cancel_schedule_form()
                    || at.map(|n| this.edits.remove(n)).is_some()
                {
                    cx.notify()
                } else {
                    this.close(window, cx)
                }
            }))
            .w(px((W * ui::text_scale(self.app.read(cx).settings.ui_text_scale)).min(win_w - 16.)))
            .max_h(px((win_h - 100.).clamp(200., MAX_H)))
            .flex()
            .flex_col()
            .rounded(px(ui::R_POP))
            .bg(t.panel2)
            .shadow(shadow)
            .occlude()
            .text_color(t.ink)
            .on_mouse_down_out(cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
                this.shut = Some(Instant::now());
                this.close(window, cx)
            }))
            .child(
                div()
                    .flex_none()
                    .pt(px(11.))
                    .pr(px(8.))
                    .pb(px(9.))
                    .pl(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(t.line)
                    .child(ui::line(title).flex_1().text_size(crate::ui::font(13.5)).font_weight(FontWeight::SEMIBOLD))
                    .child(
                        ui::line_btn(&t, "sch-new", 24.)
                            .aria_label(if self.creating.is_some() { "Close form" } else { "New schedule" })
                            .debug_selector(|| "sch-new".into())
                            .px(px(8.))
                            .text_size(crate::ui::font(12.))
                            .role(Role::Button)
                            .child(if self.creating.is_some() { "Close form" } else { "New schedule" })
                            .on_click(on_visit(cx, |this, _: &ClickEvent, window, cx| this.open_create(window, cx))),
                    )
                    .child(
                        ui::icon_btn(&t, "wt-close", "close", 26.)
                            .role(Role::Button)
                            .aria_label("Close the list")
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close(window, cx))),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_shrink(1.)
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("wt-list")
                            .role(Role::List)
                            .aria_label(title)
                            .flex_shrink(1.)
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .children(rows),
                    )
                    .child(ui::scrollbar(&self.scroll)),
            );
        let place = gpui::anchored()
            .anchor(Anchor::TopRight)
            .offset(gpui::point(px(0.), px(6.)))
            .snap_to_window_with_margin(px(8.))
            .child(panel);
        div().absolute().top_full().right_0().child(gpui::deferred(place).with_priority(1)).into_any_element()
    }
}

impl Render for Waiting {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        if self.asks.as_ref().is_some_and(|old| !self.app.read(cx).snap.later.iter().any(|i| same_retry(i, old))) {
            self.asks = None;
        }
        let rows = self.app.read(cx).snap.later.iter().map(|i| {
            let (asks, edit) =
                (self.asks.as_ref().is_some_and(|a| same_retry(a, i)), self.edits.iter().any(|e| e.id == i.id));
            format!("{} {} {asks} {edit} {} {}", i.id, i.state, i.can.join(" "), i.says())
        });
        let sent = self.sent_work.iter().map(|r| format!("{} {} {}", r.id, r.state, r.stopping));
        let work = self.app.read(cx).waiting_work().map(|w| format!("{} {}", w.id, w.active));
        let messages = self.app.read(cx).waiting_messages().map(|(u, _)| u.id.clone());
        let rows: Vec<String> =
            rows.chain(sent).chain(work).chain(messages).chain([self.open.to_string(), self.home.clone()]).collect();
        self.quiet.see(rows);
        let snap = &self.app.read(cx).snap;
        let items = &snap.later;
        let pending = self.app.read(cx).waiting_work().count() + self.app.read(cx).waiting_messages().count();
        let word = (pending > 0)
            .then(|| format!("Waiting · {pending}"))
            .or_else(|| later::button_with_schedules(items, &snap.schedules))
            .or_else(|| (!snap.machines.is_empty() || self.open).then(|| "Scheduled work".to_string()));
        let look = self.app.read(cx).waiting_work().any(|w| !w.active) || items.iter().any(|i| i.wants_look());
        let open = self.open;
        let size = window.viewport_size();
        let panel = open.then(|| self.panel((f32::from(size.width), f32::from(size.height)), cx));
        let announcement = word.as_ref().map(|w| ui::spoken("waiting-status", w.clone()));
        let button = word.map(|w| {
            ui::line_btn(&t, "wt-open", 26.)
                .px(px(9.))
                .gap(px(6.))
                .text_size(crate::ui::font(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .whitespace_nowrap()
                .when(open, |d| d.bg(t.press))
                .role(Role::Button)
                .aria_label(format!("{w}. Show scheduled and waiting work"))
                .aria_expanded(open)
                .child(if look {
                    div().flex_none().size(px(7.)).rounded_full().bg(t.need).into_any_element()
                } else {
                    ui::icon("clock", 13., t.dim).into_any_element()
                })
                .child(w)
                .child(ui::icon(if open { "up" } else { "down" }, 10., t.dim))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(!open, |d| d.tooltip(ui::tip("Show scheduled and waiting work")))
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    let just = this.shut.take().is_some_and(|at| at.elapsed().as_millis() < 400);
                    if this.open {
                        this.close(window, cx)
                    } else if !just {
                        this.show(window, cx)
                    }
                }))
        });
        div().flex_none().relative().children(button).children(panel).children(announcement)
    }
}

/// Where a chat's card about its limit is drawn.
#[derive(Clone, Copy, PartialEq)]
pub enum At {
    Details,
    /// Over the box of the chat's page.
    Page,
}

/// A chat that stopped at a plan limit: which one, and the button that has it carry on by itself. Once it is in the
/// queue: what it waits for, and Cancel. None for any other chat.
pub fn limit_card(t: &Theme, app: &Entity<AppState>, st: &AppState, s: &Session, at: At) -> Option<AnyElement> {
    let a = s.at_limit.as_ref()?;
    let it = st.snap.later_of(s);
    let place = if at == At::Page { "p" } else { "d" };
    let id = |what: &str| SharedString::from(format!("limit-{what}-{place}-{}", s.key));
    let when = a.at.map(|at| fmt::when_exact(st.snap.local(at), AppState::now()));
    let busy = st.busy.contains(&later_busy(it.map_or(s.key.as_str(), |i| i.id.as_str())));
    let off = busy || st.away().is_some();
    let (title, says) = match it {
        Some(i) => {
            let says = i.says();
            let next =
                a.at.filter(|at| i.state == "waiting" && st.snap.local(*at) > AppState::now()).and(when.as_deref());
            ("Resumes automatically", next.map_or(says.clone(), |w| format!("{says} It resets {w}.")))
        }
        None => ("Paused at a usage limit", a.says(when.as_deref())),
    };
    let op = match it {
        Some(i) => serde_json::json!({"op": "cancel", "id": i.id}),
        None => serde_json::json!({"op": "continue", "machine": s.machine, "sid": s.sid}),
    };
    let word = if it.is_some() { "Cancel" } else { CONTINUE };
    let act = if it.is_some() { "cancel" } else { "go" };
    let app = app.clone();
    let app_sw = app.clone();
    let key_sw = s.key.clone();
    let switch_btn = sb_core::limit_switch::can_offer(&st.snap, s, AppState::now()).then(|| {
        ui::line_btn(t, id("switch"), 30.)
            .flex_none()
            .font_weight(FontWeight::MEDIUM)
            .role(Role::Button)
            .aria_label("Switch account")
            .child("Switch account...")
            .when(st.away().is_some(), |d| d.opacity(ui::OFF).cursor_default())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                let key = key_sw.clone();
                app_sw.update(cx, |s, cx| {
                    if s.away().is_none() {
                        cx.emit(crate::state::AppEvent::OpenLimitSwitch { key });
                    }
                });
            })
    });
    let visit = st.prefs_epoch;
    let button = it.is_none_or(|i| i.can("cancel")).then(|| {
        ui::line_btn(t, id(act), 30.)
            .flex_none()
            .font_weight(FontWeight::MEDIUM)
            .role(Role::Button)
            .aria_label(word)
            .child(word)
            .when(off, |d| d.opacity(ui::OFF).cursor_default())
            .on_click(move |ev: &ClickEvent, _, cx| {
                cx.stop_propagation();
                app.update(cx, |s, cx| {
                    if visit == s.prefs_epoch && !off && !s.limit_quiet.dead(Some(ev)) {
                        s.later_op(op.clone(), cx)
                    }
                });
            })
    });
    Some(
        div()
            .id(id("card"))
            .role(Role::Group)
            .aria_label(title)
            .w_full()
            .min_w_0()
            .p(px(12.))
            .when(at == At::Details, |d| d.mt(px(12.)))
            .rounded(px(ui::R_CARD))
            .bg(t.panel)
            .shadow(vec![Theme::ring(t.line2)])
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.))
            .child(ui::icon("clock", 16., t.dim).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w(px(180.))
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(
                        div()
                            .text_size(crate::ui::font(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink)
                            .child(title),
                    )
                    .child(small(t, says)),
            )
            .children(switch_btn)
            .children(button)
            .into_any_element(),
    )
}

/// The same on the chat's row on the board: a word, or nothing.
pub fn on_row(st: &AppState, s: &Session) -> Option<&'static str> {
    s.at_limit.as_ref()?;
    Some(if st.snap.later_of(s).is_some() { "goes on later" } else { "at a limit" })
}

/// `on_row` for a one-line row, where a word would take the room of the chat's name.
pub fn row_mark(t: &Theme, st: &AppState, s: &Session) -> Option<AnyElement> {
    let word = on_row(st, s)?;
    let word = if word == "at a limit" { "Stopped at a limit" } else { "Goes on by itself later" };
    let mark =
        div().id(SharedString::from(format!("limit-row-{}", s.key))).flex_none().role(Role::Image).aria_label(word);
    Some(mark.child(ui::icon("clock", 13., t.dim)).tooltip(ui::tip(word)).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    fn board(later: serde_json::Value, limit: serde_json::Value) -> sb_core::Snapshot {
        let raw = serde_json::json!({"now": 1791782400, "later": later, "machines": [
            {"name": "studio", "label": "Studio", "online": true, "sessions": [{"sid": "a", "title": "Shop",
                "kind": "background", "status": "idle", "active": 1791782300, "at_limit": limit}]}]});
        sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.)
    }

    fn wait(state: &str, can: &[&str]) -> serde_json::Value {
        serde_json::json!([{"id": "q-1", "state": state, "machine": "studio", "label": "Studio", "name": "Build the site",
            "error": "No answer came back.", "waiting": "Waiting for Studio to come online.", "can": can}])
    }

    fn list(later: serde_json::Value, cx: &mut TestAppContext) -> (Entity<Waiting>, &mut gpui::VisualTestContext) {
        let app = cx.update(crate::state::init_for_test);
        cx.update(crate::view::bind_keys);
        app.update(cx, |a, _| a.snap = board(later, serde_json::Value::Null));
        let (w, vcx) = cx.add_window_view(|_, cx| Waiting::new(app, cx));
        w.update_in(vcx, |w, window, cx| w.show(window, cx));
        vcx.run_until_parked();
        (w, vcx)
    }

    fn sent(w: &Entity<Waiting>, cx: &mut gpui::VisualTestContext) -> Vec<serde_json::Value> {
        w.read_with(cx, |w, cx| w.app.read(cx).later_sent.clone())
    }

    fn press(what: &'static str, cx: &mut gpui::VisualTestContext) {
        let root = cx.update(|window, _| window.root::<Waiting>().flatten().unwrap());
        root.update(cx, |w, _| w.quiet.wake());
        press_soon(what, cx)
    }

    /// The same, right after the list has changed.
    fn press_soon(what: &'static str, cx: &mut gpui::VisualTestContext) {
        let b = cx.debug_bounds(what).unwrap_or_else(|| panic!("no {what}"));
        cx.simulate_click(b.center(), Default::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_changed_task_needs_a_new_confirmation(cx: &mut TestAppContext) {
        let (w, cx) = list(wait("unclear", &["retry"]), cx);
        press("wt-retry", cx);
        w.update(cx, |w, cx| {
            w.app.update(cx, |app, cx| {
                app.snap.later[0].label = Some("New display name".into());
                app.snap.later[0].can.push("clear".into());
                cx.notify();
            });
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("wt-yes").is_some());
        w.update(cx, |w, cx| {
            w.app.update(cx, |app, cx| {
                app.snap.later[0].folder = Some("another folder".into());
                cx.notify();
            });
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("wt-yes").is_none());
        assert!(sent(&w, cx).is_empty());
    }

    #[test]
    fn timed_work_keeps_the_reason_and_shows_the_earliest_start() {
        let snap = sb_core::Snapshot::empty();
        for kind in ["at", "reset"] {
            let mut it = Item {
                state: "waiting".into(),
                waiting: Some("Waiting.".into()),
                when: Some(serde_json::json!({"kind":kind, "at":1791782400})),
                ..Item::default()
            };
            assert!(waiting_detail(&it, &snap, 1791782300.).starts_with("Waiting. Earliest start "));
            it.state = "unclear".into();
            it.error = Some("No answer.".into());
            assert_eq!(waiting_detail(&it, &snap, 1791782300.), "Start unconfirmed. No answer.");
        }
    }

    #[gpui::test]
    fn what_may_have_started_asks_before_it_starts_again(cx: &mut TestAppContext) {
        let (w, cx) = list(wait("unclear", &["retry", "clear"]), cx);
        press("wt-retry", cx);
        assert!(sent(&w, cx).is_empty(), "nothing goes out before the warning was read");
        press("wt-yes", cx);
        assert_eq!(sent(&w, cx), [serde_json::json!({"op": "retry", "id": "q-1"})]);
    }

    #[gpui::test]
    fn escape_leaves_the_question_and_then_the_list(cx: &mut TestAppContext) {
        let (w, cx) = list(wait("unclear", &["retry", "clear"]), cx);
        press("wt-retry", cx);
        assert!(w.read_with(cx, |w, _| w.asks.is_some()));
        cx.simulate_keystrokes("escape");
        assert!(w.read_with(cx, |w, _| w.asks.is_none() && w.open));
        cx.simulate_keystrokes("escape");
        assert!(!w.read_with(cx, |w, _| w.open));
        assert!(sent(&w, cx).is_empty());
    }

    fn typed(w: &Entity<Waiting>, id: &str, text: &'static str, cx: &mut gpui::VisualTestContext) {
        w.update_in(cx, |w, window, cx| {
            let input = w.edits.iter().find(|e| e.id == id).unwrap().text.clone();
            input.update(cx, |i, cx| i.set_value(text, window, cx));
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn waiting_edits_follow_their_home_even_with_the_same_task_id(cx: &mut TestAppContext) {
        let (w, cx) = list(wait("waiting", &["change"]), cx);
        w.update_in(cx, |w, window, cx| {
            w.write_in("q-1".into(), "Personal".into(), window, cx);
            let first = w.home.clone();
            w.stopping.insert("q-1".into());
            w.sent_notice = Some("Personal".into());
            let visit = w.app.read(cx).prefs_epoch;
            assert!(w.current_visit(visit, cx));
            w.app.update(cx, |a, _| {
                a.settings.chat_scope = "Work".into();
                a.prefs_epoch += 1;
            });
            w.follow_home(cx);
            assert!(!w.current_visit(visit, cx));
            assert!(w.current_visit(visit + 1, cx));
            assert!(w.edits.is_empty() && w.stopping.is_empty() && w.sent_notice.is_none());
            w.write_in("q-1".into(), "Work".into(), window, cx);
            w.app.update(cx, |a, _| a.settings.chat_scope = first);
            w.follow_home(cx);
            assert_eq!(w.edits[0].text.read(cx).value().to_string(), "Personal");
        });
    }

    #[gpui::test]
    fn a_new_text_stays_in_its_box_until_the_server_took_it(cx: &mut TestAppContext) {
        let mut l = wait("waiting", &["cancel", "change"]);
        (l[0]["prompt"], l[0]["prompt_cut"]) = ("Build it".into(), true.into());
        let mut item: Item = serde_json::from_value(l[0].clone()).unwrap();
        assert_eq!(complete_prompt(&item, "q-1"), None);
        item.prompt_cut = false;
        assert_eq!(complete_prompt(&item, "another"), None);
        assert_eq!(complete_prompt(&item, "q-1").as_deref(), Some("Build it"));
        let (w, cx) = list(l, cx);
        w.update_in(cx, |w, window, cx| w.write_in("q-1".into(), "Build it, all of it".into(), window, cx));
        typed(&w, "q-1", "Build it and test it", cx);
        press("wt-save", cx);
        assert_eq!(
            sent(&w, cx),
            [
                serde_json::json!({"op": "change", "id": "q-1", "previous_prompt": "Build it, all of it", "prompt": "Build it and test it"})
            ]
        );
        // there is no server in a test, so it was not saved. The list's own cut text begins the same as what was typed.
        let left = |w: &Entity<Waiting>, cx: &mut gpui::VisualTestContext| {
            w.read_with(cx, |w, cx| w.edits.iter().map(|e| e.text.read(cx).value().to_string()).collect::<Vec<_>>())
        };
        assert_eq!(left(&w, cx), ["Build it and test it"]);
        w.update(cx, |w, cx| {
            w.edits[0].sent = Some("Build it".into());
            w.app.update(cx, |a, _| {
                a.later_took.insert("q-1".into());
            });
            w.saved(cx);
            assert_eq!(w.edits.len(), 1, "typing after Save survives its receipt");
            w.edits[0].sent = Some("Build it and test it".into());
            w.app.update(cx, |a, cx| {
                a.later_took.insert("q-1".into());
                cx.notify();
            });
        });
        cx.run_until_parked();
        assert!(left(&w, cx).is_empty());
    }

    #[gpui::test]
    fn another_box_or_a_late_answer_takes_no_text_away(cx: &mut TestAppContext) {
        let (w, cx) = list(serde_json::json!([]), cx);
        w.update_in(cx, |w, window, cx| w.write_in("q-1".into(), "One".into(), window, cx));
        typed(&w, "q-1", "One, and more", cx);
        w.update_in(cx, |w, window, cx| {
            w.write_in("q-2".into(), "Two".into(), window, cx);
            w.write_in("q-1".into(), "One".into(), window, cx);
            let all: Vec<String> = w.edits.iter().map(|e| e.text.read(cx).value().to_string()).collect();
            assert_eq!(all, ["One, and more", "Two"]);
        });
    }

    #[gpui::test]
    fn the_row_that_slides_under_a_double_click_is_left_alone(cx: &mut TestAppContext) {
        let mut l = wait("failed", &["retry", "clear"]);
        let (w, cx) = list(l.clone(), cx);
        press("wt-retry", cx);
        assert_eq!(sent(&w, cx).len(), 1);
        l[0]["id"] = "q-2".into();
        w.update(cx, |w, cx| {
            w.app.update(cx, |a, cx| {
                a.snap = board(l, serde_json::Value::Null);
                cx.notify();
            })
        });
        cx.run_until_parked();
        press_soon("wt-retry", cx);
        assert_eq!(sent(&w, cx).len(), 1, "the second click of the two starts nothing");
        press("wt-retry", cx);
        assert_eq!(sent(&w, cx)[1]["id"], "q-2");
    }

    #[gpui::test]
    fn a_folder_needs_its_yes(cx: &mut TestAppContext) {
        let mut l = wait("failed", &["retry", "clear"]);
        l[0]["need"] = "trust".into();
        let (w, cx) = list(l, cx);
        press("wt-retry", cx);
        assert!(sent(&w, cx).is_empty());
        press("wt-yes", cx);
        assert_eq!(sent(&w, cx), [serde_json::json!({"op": "retry", "id": "q-1", "trust": true})]);
    }

    #[gpui::test]
    fn only_what_the_server_allows_has_a_button(cx: &mut TestAppContext) {
        let (w, cx) = list(wait("waiting", &["cancel"]), cx);
        for b in ["wt-retry", "wt-clear", "wt-up"] {
            assert!(cx.debug_bounds(b).is_none(), "{b}");
        }
        press("wt-cancel", cx);
        assert_eq!(sent(&w, cx), [serde_json::json!({"op": "cancel", "id": "q-1"})]);
    }

    #[gpui::test]
    fn waiting_items_can_reorder_and_change_start_to_now(cx: &mut TestAppContext) {
        let later = serde_json::json!([
            {"id": "q-1", "state": "waiting", "machine": "studio", "label": "Studio", "name": "First",
             "when": {"kind": "on"}, "waiting": "Waiting for Studio to come online.", "can": ["cancel", "move", "change"]},
            {"id": "q-2", "state": "waiting", "machine": "studio", "label": "Studio", "name": "Second",
             "when": {"kind": "reset", "window": "week"}, "waiting": "Waiting for the weekly limit to reset.", "can": ["cancel", "move", "change"]}
        ]);
        let (w, cx) = list(later, cx);
        // Move the first waiting item down past the second (before: null).
        press("wt-down", cx);
        assert_eq!(sent(&w, cx)[0], serde_json::json!({"op": "move", "id": "q-1", "before": null}));
        // Move the second waiting item up before the first.
        press("wt-up", cx);
        assert_eq!(sent(&w, cx)[1], serde_json::json!({"op": "move", "id": "q-2", "before": "q-1"}));
        // Clear busy flags in test state before editing start timing on q-1.
        w.update(cx, |w, cx| {
            w.app.update(cx, |a, cx| {
                a.busy.clear();
                cx.notify();
            });
        });
        cx.run_until_parked();
        // Change start initializes from the item's current rule ("week" on q-2) and lets the user pick "Start now".
        press("wt-timing", cx);
        let (edit_id, edit_timing) = w.read_with(cx, |w, _| {
            let e = w.edits.first().unwrap();
            (e.id.clone(), e.timing)
        });
        assert_eq!((edit_id.as_str(), edit_timing), ("q-2", Some("week")));
        press("wt-when-now", cx);
        press("wt-save", cx);
        assert_eq!(sent(&w, cx)[2], serde_json::json!({"op": "change", "id": "q-2", "when": {"kind": "now"}}));
    }

    #[gpui::test]
    fn a_chat_at_its_limit_says_so_until_it_goes_on(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let limit = serde_json::json!({"window": "week", "limit": "weekly", "at": 1791790000});
        let row = |app: &Entity<AppState>, cx: &mut TestAppContext| {
            app.read_with(cx, |a, _| {
                let s = a.snap.session("studio:a").unwrap();
                (on_row(a, s), a.snap.later_of(s).map(|i| i.id.clone()))
            })
        };
        app.update(cx, |a, _| a.snap = board(serde_json::json!([]), limit.clone()));
        assert_eq!(row(&app, cx), (Some("at a limit"), None));
        let mut l = wait("waiting", &["cancel", "move"]);
        l[0]["chat"] = "a".into();
        app.update(cx, |a, _| a.snap = board(l, limit));
        assert_eq!(row(&app, cx), (Some("goes on later"), Some("q-1".into())));
        app.update(cx, |a, _| a.snap = board(serde_json::json!([]), serde_json::Value::Null));
        assert_eq!(row(&app, cx), (None, None));
    }

    #[gpui::test]
    fn cancel_does_not_take_the_second_click_of_continue(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let limit = serde_json::json!({"window": "week", "limit": "weekly", "at": 1791790000});
        app.update(cx, |a, _| {
            a.snap = board(serde_json::json!([]), limit.clone());
            a.settle_limits();
            a.limit_quiet.wake();
            a.settle_limits();
            assert!(!a.limit_quiet.dead(None), "nothing changed");
            let mut l = wait("waiting", &["cancel", "move"]);
            l[0]["chat"] = "a".into();
            a.snap = board(l, limit);
            a.settle_limits();
            assert!(a.limit_quiet.dead(None), "Cancel stands where Continue was");
        });
    }

    #[gpui::test]
    fn schedules_create_with_agent_model_account_and_keep_text_on_failure(cx: &mut TestAppContext) {
        let raw = serde_json::json!({
            "now": 1791782400,
            "later": [],
            "schedules": [],
            "machines": [{
                "name": "studio", "label": "Studio", "online": true,
                "features": ["codex"],
                "accounts": [
                    {"id": "default", "name": "Personal", "agent": "claude"},
                    {"id": "work", "name": "Work", "agent": "claude"},
                    {"id": "codex-1", "name": "Codex Plus", "agent": "codex", "models": [
                        {"id": "gpt-5.4", "label": "GPT-5.4"}, {"id": "a", "label": "A"}, {"id": "b", "label": "B"},
                        {"id": "c", "label": "C"}, {"id": "d", "label": "D"}, {"id": "e", "label": "E"},
                        {"id": "f", "label": "F"}, {"id": "g", "label": "G"}, {"id": "h", "label": "H"}
                    ]}
                ],
                "sessions": []
            }]
        });
        let app = cx.update(crate::state::init_for_test);
        cx.update(crate::view::bind_keys);
        app.update(cx, |a, _| a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.));
        let (w, cx) = cx.add_window_view(|_, cx| Waiting::new(app, cx));
        w.update_in(cx, |w, window, cx| w.show(window, cx));
        cx.run_until_parked();

        press("sch-new", cx);
        press("sch-ag-codex", cx);
        press("sch-acct-codex-1", cx);
        assert!(cx.debug_bounds("sch-mod-h").is_some(), "the ninth model is available");
        press("sch-mod-gpt-5.4", cx);
        w.update_in(cx, |w, window, cx| {
            let p = w.creating.as_ref().unwrap().prompt.clone();
            p.update(cx, |i, cx| i.set_value("Check nightly builds", window, cx));
        });
        cx.run_until_parked();
        press("sch-save", cx);
        let got = sent(&w, cx);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0]["op"], "create");
        assert_eq!(got[0]["agent"], "codex");
        assert_eq!(got[0]["account"], "codex-1");
        assert_eq!(got[0]["model"], "gpt-5.4");
        assert_eq!(got[0]["prompt"], "Check nightly builds");
        // Failed save (no server in test) keeps form open with typed text intact.
        assert!(w.read_with(cx, |w, _| w.creating.is_some()));
        // A new weekday selection while Create is in flight belongs to the schedule that was created.
        w.update(cx, |w, cx| {
            let f = w.creating.as_mut().unwrap();
            f.sent = Some(f.draft(cx));
            f.kind = SchKind::Weekly;
            f.days[0] = false;
            w.app.update(cx, |a, _| {
                a.created_schedule = Some("saved".into());
                a.schedules_took.insert("new".into());
            });
            w.saved(cx);
            assert_eq!(w.creating.as_ref().unwrap().key(), "saved");
        });
        // Once the server accepts it, the form closes cleanly.
        w.update(cx, |w, cx| {
            if let Some(f) = &mut w.creating {
                f.sent = Some(f.draft(cx));
            }
            w.app.update(cx, |a, cx| {
                a.schedules_took.insert("saved".into());
                cx.notify();
            });
        });
        cx.run_until_parked();
        assert!(w.read_with(cx, |w, _| w.creating.is_none()));
    }

    #[gpui::test]
    fn new_schedule_and_close_supersede_pending_edits(cx: &mut TestAppContext) {
        let (w, cx) = list(serde_json::json!([]), cx);
        w.update_in(cx, |w, window, cx| {
            let pending = w.schedule_epoch;
            w.open_create(window, cx);
            assert_ne!(w.schedule_epoch, pending);
            let pending = w.schedule_epoch;
            w.close(window, cx);
            assert_ne!(w.schedule_epoch, pending);
        });
    }

    #[gpui::test]
    fn expired_create_keeps_its_draft_until_a_second_save(cx: &mut TestAppContext) {
        let (w, cx) = list(serde_json::json!([]), cx);
        w.update_in(cx, |w, window, cx| {
            w.open_create(window, cx);
            let input = w.creating.as_ref().unwrap().prompt.clone();
            input.update(cx, |i, cx| i.set_value("Check builds", window, cx));
            w.save_schedule(cx);
            let home = w.home.clone();
            let first = w.app.update(cx, |a, _| {
                a.busy.remove("schedule:new");
                let row = a.settings.schedule_receipts.get_mut(&home).unwrap().get_mut("new").unwrap();
                row.at -= 900.;
                row.id.clone()
            });
            w.creating = None;
            w.restore_schedule(window, cx);
            w.save_schedule(cx);
            assert_eq!(w.app.read(cx).later_sent.len(), 1);
            assert_eq!(w.app.read(cx).settings.schedule_receipts[&home]["new"].id, first);
            w.saved(cx);
            w.save_schedule(cx);
            assert_eq!(w.app.read(cx).later_sent.len(), 2);
            assert_ne!(w.app.read(cx).settings.schedule_receipts[&home]["new"].id, first);
        });
    }

    #[gpui::test]
    fn unconfirmed_schedule_restores_the_same_request(cx: &mut TestAppContext) {
        let (w, cx) = list(serde_json::json!([]), cx);
        w.update_in(cx, |w, window, cx| {
            let sc = Schedule {
                id: "sch-1".into(),
                prompt: "Check builds".into(),
                machine: "studio".into(),
                ..Default::default()
            };
            w.open_edit_schedule_loaded(sc, window, cx);
            w.save_schedule(cx);
            let home = w.app.read(cx).chat_home();
            let row = w.app.read(cx).settings.schedule_receipts[&home]["sch-1"].clone();
            assert!(!row.current(row.at + 841.));
            w.app.update(cx, |a, _| {
                let saved = serde_json::to_vec(&a.settings.schedule_receipts).unwrap();
                a.settings.schedule_receipts = serde_json::from_slice(&saved).unwrap();
                a.busy.remove("schedule:sch-1");
            });
            w.creating = None;
            w.home = "another home".into();
            w.restore_schedule(window, cx);
            assert!(w.creating.is_none());
            w.home = home.clone();
            w.restore_schedule(window, cx);
            assert_eq!(w.creating.as_ref().unwrap().draft(cx).fields[0], "Check builds");
            w.save_schedule(cx);
            assert_eq!(w.app.read(cx).settings.schedule_receipts[&home]["sch-1"].id, row.id);
        });
    }

    #[gpui::test]
    fn schedule_save_uses_the_edited_model_id(cx: &mut TestAppContext) {
        let (w, cx) = list(serde_json::json!([]), cx);
        w.update_in(cx, |w, window, cx| {
            let sc = Schedule {
                id: "sch-1".into(),
                agent: "opencode".into(),
                model: Some("old".into()),
                prompt: "Check builds".into(),
                machine: "studio".into(),
                ..Default::default()
            };
            w.open_edit_schedule_loaded(sc, window, cx);
            let input = w.creating.as_ref().unwrap().model_input.clone();
            input.update(cx, |i, cx| i.set_value("new", window, cx));
            w.save_schedule(cx);
        });
        assert_eq!(sent(&w, cx)[0]["model"], "new");
    }

    #[gpui::test]
    fn schedule_edit_keeps_intervals_and_absolute_times(cx: &mut TestAppContext) {
        for rule in [
            serde_json::json!({"kind": "custom", "every": {"unit": "hours", "count": 2}}),
            serde_json::json!({"kind": "custom", "times": ["08:30", "09:00"]}),
            serde_json::json!({"kind": "once", "at": 1791782400}),
        ] {
            let (w, cx) = list(serde_json::json!([]), cx);
            w.update_in(cx, |w, window, cx| {
                let sc = Schedule {
                    id: "sch-1".into(),
                    rule,
                    prompt: "Check builds".into(),
                    machine: "studio".into(),
                    ..Default::default()
                };
                w.open_edit_schedule_loaded(sc, window, cx);
                w.save_schedule(cx);
            });
            assert!(sent(&w, cx)[0].get("rule").is_none());
        }
    }

    #[gpui::test]
    fn schedules_edit_prefills_and_sends_update(cx: &mut TestAppContext) {
        let raw = serde_json::json!({
            "now": 1791782400,
            "later": [],
            "schedules": [{
                "id": "sch-1234567890ab",
                "name": "Nightly",
                "prompt": "Run smoke tests",
                "machine": "studio",
                "label": "Studio",
                "folder": "app",
                "agent": "claude",
                "model": "sonnet",
                "account": "work",
                "rule": {"kind": "weekly", "days": [0, 2, 4], "time": "08:30", "tz": "UTC"},
                "summary": "Mon, Wed, Fri at 08:30",
                "missed": "run",
                "enabled": true
            }],
            "machines": [{
                "name": "studio", "label": "Studio", "online": true,
                "accounts": [{"id": "work", "name": "Work", "agent": "claude"}],
                "sessions": []
            }]
        });
        let app = cx.update(crate::state::init_for_test);
        cx.update(crate::view::bind_keys);
        app.update(cx, |a, _| a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.));
        let (w, cx) = cx.add_window_view(|_, cx| Waiting::new(app, cx));
        w.update_in(cx, |w, window, cx| w.show(window, cx));
        cx.run_until_parked();

        press("sch-edit", cx);
        w.update_in(cx, |w, window, cx| {
            let f = w.creating.as_ref().expect("edit form open");
            assert_eq!(f.editing_id.as_deref(), Some("sch-1234567890ab"));
            assert_eq!(f.prompt.read(cx).value(), "Run smoke tests");
            assert_eq!(f.model_input.read(cx).value(), "sonnet");
            assert_eq!(f.account.as_deref(), Some("work"));
            assert!(f.missed_run);
            f.prompt.update(cx, |p, cx| p.set_value("Run full tests", window, cx));
        });
        cx.run_until_parked();
        press("sch-mod-opus", cx);
        press("sch-save", cx);
        let got = sent(&w, cx);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0]["op"], "update");
        assert_eq!(got[0]["id"], "sch-1234567890ab");
        assert_eq!(got[0]["prompt"], "Run full tests");
        assert_eq!(got[0]["model"], "opus");
        assert_eq!(got[0]["account"], "work");
        assert_eq!(got[0]["rule"]["kind"], "weekly");
        assert_eq!(got[0]["rule"]["tz"], "UTC");
        assert_eq!(got[0]["missed"], "run");
    }
}
