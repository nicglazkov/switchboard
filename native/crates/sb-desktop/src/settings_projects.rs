use super::*;
use serde_json::{Value, json};

const JOIN_NOTE: &str = "Joining groups both projects’ folders and chats in one list. Files stay where they are. You can undo the last join.";

pub(super) struct Projects {
    data: Value,
    busy: bool,
    error: Option<String>,
    keep: Option<String>,
    split: HashMap<String, Vec<(String, String)>>,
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
            split: HashMap::new(),
            machine: String::new(),
            folder: cx.new(|cx| InputState::new(window, cx).placeholder("Folder, like work/notes")),
        }
    }
}

fn pair(op: &str, keep: &str, other: &str) -> Value {
    json!({"op":op,"projects":[keep,other]})
}

fn split_payload(project: &str, picked: &[(String, String)], total_copies: usize) -> Option<Value> {
    if picked.is_empty() || picked.len() >= total_copies {
        return None;
    }
    let copies: Vec<Value> = picked.iter().map(|(m, f)| json!({"machine": m, "folder": f})).collect();
    Some(json!({"op": "split", "project": project, "copies": copies}))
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
        self.projects.split.clear();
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
        let mut page =
            div().flex().flex_col().gap(px(10.)).text_color(t.ink).child(Self::head(t, "Projects", JOIN_NOTE));
        let mut index = 0;
        let mut button = |label: String, op: Value| {
            index += 1;
            let blocked = p.busy || (p.error.is_some() && !op.is_null());
            ui::seg_btn(t, SharedString::from(format!("project-{index}")), false, blocked)
                .max_w_full()
                .aria_label(label.clone())
                .tooltip(ui::tip_text(label.clone()))
                .child(ui::line(label))
                .on_click(cx.listener(move |s, _, _, cx| {
                    if blocked || s.projects.busy || (s.projects.error.is_some() && !op.is_null()) {
                        return;
                    }
                    match text(&op["op"]) {
                        "pick" => s.projects.keep = op["id"].as_str().map(str::to_owned),
                        "toggle_split" => {
                            let pid = text(&op["project"]).to_owned();
                            let pair = (text(&op["machine"]).to_owned(), text(&op["folder"]).to_owned());
                            let list = s.projects.split.entry(pid.clone()).or_default();
                            if let Some(pos) = list.iter().position(|x| x == &pair) {
                                list.remove(pos);
                            } else {
                                list.push(pair);
                            }
                            if list.is_empty() {
                                s.projects.split.remove(&pid);
                            }
                        }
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
                }))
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
        page = page.child("Choose a computer and enter a folder without Git.").child(machines).child(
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
            if item["auto"].is_array() {
                actions = actions.child(button("Clear Auto rule".into(), json!({"op":"auto","project":id})));
            }
            if item["can_undo"] == true {
                actions = actions.child(button("Undo last join".into(), json!({"op":"undo","project":id})));
            }
            card = card.child(actions);
            if let Some(copies) = item["copies"].as_array() {
                let picked = p.split.get(id).map(Vec::as_slice).unwrap_or(&[]);
                for copy in copies {
                    let folder = text(&copy["folder"]);
                    let machine = text(&copy["machine"]);
                    let is_picked = picked.iter().any(|(m, f)| m == machine && f == folder);
                    let status = copy_status(copy);
                    card = card.child(ui::wrap(format!(
                        "{} · {} · {}{} · Last chat {}",
                        text(&copy["label"]),
                        folder,
                        status,
                        copy["branch"].as_str().map(|b| format!(" · {b}")).unwrap_or_default(),
                        date(&copy["chat_at"])
                    )));
                    let mut buttons = row();
                    if item["auto"] == json!([machine, folder]) {
                        card = card.child(ui::wrap("Auto uses this copy when you enter a folder for this project."));
                    } else if copy["unread"] != true && item.get("auto").is_some() {
                        buttons = buttons.child(button(
                            format!("Use {} for Auto", text(&copy["label"])),
                            json!({"op":"auto","project":id,"machine":machine,"folder":folder}),
                        ));
                    }
                    if copies.len() > 1 {
                        buttons = buttons.child(button(
                            "Split off this folder".into(),
                            json!({"op":"split","project":id,"copies":[{"machine":machine,"folder":folder}]}),
                        ));
                    }
                    if copies.len() > 2 {
                        buttons = buttons.child(button(
                            if is_picked { "✓ Selected to split".into() } else { "Select to split".into() },
                            json!({"op":"toggle_split","project":id,"machine":machine,"folder":folder}),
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
                if let Some(payload) = split_payload(id, picked, copies.len()) {
                    let n = picked.len();
                    card = card.child(row().child(button(
                        format!("Split off {n} selected {}", if n == 1 { "folder" } else { "folders" }),
                        payload,
                    )));
                } else if !picked.is_empty() && picked.len() >= copies.len() {
                    card = card.child(
                        ui::wrap("Leave at least one folder in this project to split off the rest.")
                            .text_size(px(12.))
                            .text_color(t.faint),
                    );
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
                    card = card.child(ui::wrap(why)).child(ui::wrap(JOIN_NOTE)).child(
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

#[test]
fn split_payload_allows_multiple_folders_but_not_all_of_them() {
    let picked = vec![("studio".into(), "a".into()), ("laptop".into(), "b".into())];
    assert!(split_payload("p-1", &[], 3).is_none());
    assert!(split_payload("p-1", &picked, 2).is_none());
    let out = split_payload("p-1", &picked, 3).expect("should allow splitting 2 of 3");
    assert_eq!(out["op"], "split");
    assert_eq!(out["project"], "p-1");
    assert_eq!(out["copies"].as_array().map(Vec::len), Some(2));
}

fn copy_status(copy: &Value) -> &'static str {
    match (copy["unread"] == true, copy["online"] == true) {
        (true, false) => "Offline. Could not read this folder",
        (true, true) => "Could not read this folder",
        (false, false) => "Offline",
        (false, true) => "Online",
    }
}

#[test]
fn unread_and_offline_can_both_be_true() {
    assert_eq!(copy_status(&json!({"unread":true,"online":false})), "Offline. Could not read this folder");
    assert_eq!(copy_status(&json!({"online":false})), "Offline");
    assert_eq!(copy_status(&json!({"online":true})), "Online");
}
