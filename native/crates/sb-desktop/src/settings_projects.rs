use super::*;
use serde_json::{Value, json};

pub(super) struct Projects {
    data: Value,
    busy: bool,
    error: Option<String>,
    keep: Option<String>,
    machine: String,
    folder: Entity<InputState>,
}

impl Projects {
    pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        Self {
            data: Value::Null,
            busy: false,
            error: None,
            keep: None,
            machine: String::new(),
            folder: cx.new(|cx| InputState::new(window, cx).placeholder("Folder, like work/notes")),
        }
    }
}

fn pair(op: &str, keep: &str, other: &str) -> Value {
    json!({"op":op,"projects":[keep,other]})
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn date(v: &Value) -> String {
    v.as_f64()
        .and_then(|s| chrono::DateTime::from_timestamp(s as i64, 0))
        .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "unknown".into())
}

impl SettingsView {
    pub(super) fn load_projects(&mut self, op: Option<Value>, cx: &mut Context<Self>) {
        if self.projects.busy {
            return;
        }
        self.projects.busy = true;
        self.projects.error = None;
        self.projects.keep = None;
        cx.notify();
        let me = cx.entity().downgrade();
        self.app.update(cx, |app, cx| {
            app.call(
                cx,
                move |core| core.projects(op.as_ref()),
                move |_, result, cx| {
                    let _ = me.update(cx, |s, cx| {
                        s.projects.busy = false;
                        match result {
                            Ok(data) => s.projects.data = data,
                            Err(e) => s.projects.error = Some(format!("{e} Reload before making another change.")),
                        }
                        cx.notify();
                    });
                },
            );
        });
    }

    pub(super) fn project_page(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let p = &self.projects;
        let mut page = div().flex().flex_col().gap(px(10.)).text_color(t.ink).child(Self::head(
            t,
            "Projects",
            "Grouping folders only changes the list. Switchboard hasn't checked for differences or unsaved work.",
        ));
        let mut index = 0;
        let mut button = |label: String, op: Value| {
            index += 1;
            let blocked = p.busy || (p.error.is_some() && !op.is_null());
            ui::seg_btn(t, SharedString::from(format!("project-{index}")), false, blocked).child(label).on_click(
                cx.listener(move |s, _, _, cx| {
                    if blocked || s.projects.busy || (s.projects.error.is_some() && !op.is_null()) {
                        return;
                    }
                    match text(&op["op"]) {
                        "pick" => s.projects.keep = op["id"].as_str().map(str::to_owned),
                        "computer" => s.projects.machine = text(&op["id"]).to_owned(),
                        "add" => {
                            let folder = s.projects.folder.read(cx).value().trim().to_owned();
                            if !folder.is_empty()
                                && s.projects.data["computers"].get(s.projects.machine.as_str()).is_some()
                            {
                                s.load_projects(
                                    Some(json!({"op":"add","machine":s.projects.machine,"folder":folder})),
                                    cx,
                                );
                            } else {
                                s.app.update(cx, |st, cx| {
                                    st.toast("Choose a computer and enter a folder.", None, true, cx)
                                });
                            }
                        }
                        _ => s.load_projects((!op.is_null()).then(|| op.clone()), cx),
                    }
                    cx.notify();
                }),
            )
        };
        let row = || div().flex().flex_wrap().gap(px(6.)).items_center();
        page = page.child(
            row()
                .child(button("Reload list".into(), Value::Null))
                .child(button("Check computers".into(), json!({"op":"refresh"}))),
        );
        if p.busy {
            page = page.child("Updating projects…");
        }
        if let Some(e) = &p.error {
            page = page.child(ui::wrap(e.clone()).text_color(t.bad));
        }
        let Some(list) = p.data["projects"].as_array() else { return page.into_any_element() };
        let mut machines = row();
        if let Some(all) = p.data["computers"].as_object() {
            for (id, state) in all {
                let name = self.app.read(cx).snap.label_of(id).unwrap_or_else(|| id.clone());
                if !state["error"].is_null() || state["at"].is_null() || state["cut"] == true {
                    page = page.child(ui::wrap(format!("{name}: some folders may be missing.")).text_color(t.bad));
                }
                let title = if p.machine == *id { format!("✓ {name}") } else { name };
                machines = machines.child(button(title, json!({"op":"computer","id":id})));
            }
        }
        page = page.child("Add a folder without Git. Choose its computer and enter the folder.").child(machines).child(
            row()
                .child(div().flex_1().child(gpui_base::Input::new(&p.folder)))
                .child(button("Add folder".into(), json!({"op":"add"}))),
        );
        if list.is_empty() {
            page = page.child("No projects in this list.");
        }
        let names: HashMap<_, _> = list.iter().map(|v| (text(&v["id"]), text(&v["where"]))).collect();
        for item in list {
            let id = text(&item["id"]);
            let mut card = div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .border_t_1()
                .border_color(t.rule)
                .py(px(10.))
                .child(ui::wrap(text(&item["name"]).to_owned()).font_weight(FontWeight::BOLD));
            let mut actions = row();
            match &p.keep {
                None => actions = actions.child(button("Join another project".into(), json!({"op":"pick","id":id}))),
                Some(k) if k == id => actions = actions.child(button("Cancel join".into(), json!({"op":"pick"}))),
                Some(k) => {
                    actions = actions.child(button(
                        format!("Join into {}", names.get(k.as_str()).copied().unwrap_or("selected project")),
                        pair("join", k, id),
                    ))
                }
            }
            if item["can_undo"] == true {
                actions = actions.child(button("Undo last join".into(), json!({"op":"undo","project":id})));
            }
            card = card.child(actions);
            if let Some(copies) = item["copies"].as_array() {
                for copy in copies {
                    let folder = text(&copy["folder"]);
                    let machine = text(&copy["machine"]);
                    let status = if copy["unread"] == true {
                        "Could not read this folder"
                    } else if copy["online"] != true {
                        "Offline"
                    } else {
                        "Online"
                    };
                    card = card.child(ui::wrap(format!(
                        "{} · {} · {}{} · Last chat {}",
                        text(&copy["label"]),
                        folder,
                        status,
                        copy["branch"].as_str().map(|b| format!(" · {b}")).unwrap_or_default(),
                        date(&copy["chat_at"])
                    )));
                    let mut buttons = row();
                    if copies.len() > 1 {
                        buttons = buttons.child(button(
                            "Split off this folder".into(),
                            json!({"op":"split","project":id,"copies":[{"machine":machine,"folder":folder}]}),
                        ));
                    }
                    if copy["git"] == false && copy["unread"] != true {
                        buttons = buttons.child(button(
                            "Remove from list".into(),
                            json!({"op":"remove","machine":machine,"folder":folder}),
                        ));
                    }
                    card = card.child(buttons);
                }
            }
            for key in ["left", "maybe_same"] {
                for x in item[key].as_array().into_iter().flatten() {
                    let other = if key == "left" { text(&x["project"]) } else { text(x) };
                    let name = names.get(other).copied().unwrap_or("Unknown project");
                    let why = if key == "left" {
                        format!(
                            "{} on {} moved to {name}. Git address changed to {} on {}.",
                            text(&x["folder"]),
                            text(&x["label"]),
                            x["origin"].as_str().unwrap_or("none"),
                            date(&x["at"])
                        )
                    } else {
                        format!("Same project as {name}?")
                    };
                    card = card.child(ui::wrap(why)).child(
                        row()
                            .child(button("Join here".into(), pair("join", id, other)))
                            .child(button("Keep separate".into(), pair("apart", id, other))),
                    );
                }
            }
            page = page.child(card);
        }
        page.into_any_element()
    }
}

#[test]
fn join_keeps_the_selected_project_first() {
    assert_eq!(pair("join", "b", "a"), json!({"op":"join","projects":["b","a"]}));
    assert_eq!(pair("apart", "a", "b")["op"], "apart");
}
