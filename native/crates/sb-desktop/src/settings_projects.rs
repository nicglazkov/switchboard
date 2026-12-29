use super::*;
use serde_json::{Value, json};

const JOIN_NOTE: &str = "Joining puts folders and chats in one list. Splitting makes a separate project. Neither compares, saves or moves files. You can undo the last join.";

pub(super) struct Projects {
    data: Value,
    revision: u64,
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
            revision: 0,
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

fn split_root(copy: &Value) -> bool {
    text(&copy["worktree_of"]).is_empty() && !text(&copy["folder"]).is_empty() && !text(&copy["machine"]).is_empty()
}

#[test]
fn a_worktree_cannot_split_its_parent_unseen() {
    assert!(split_root(&json!({"machine":"desk","folder":"app"})));
    assert!(!split_root(&json!({"machine":"desk","folder":"side","worktree_of":"app"})));
    assert!(!split_root(&json!({"machine":"desk"})));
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

fn project_name(item: &Value) -> String {
    let name = text(&item["name"]);
    let place = text(&item["where"]);
    match (name, place) {
        ("", _) => place.to_owned(),
        (_, "") => name.to_owned(),
        _ if name == place => name.to_owned(),
        _ => format!("{name} ({place})"),
    }
}

fn moved_folder(x: &Value, project: &str) -> String {
    let folder = text(&x["folder"]);
    let machine = text(&x["label"]);
    let change = match x["origin"].as_str().filter(|s| !s.is_empty()) {
        Some(address) => format!("Its Git address changed to {address}"),
        None => "Its Git address changed".to_owned(),
    };
    format!("{folder} on {machine} now belongs to {project}. {change} (seen {}).", date(&x["at"]))
}

impl SettingsView {
    pub(super) fn load_projects(&mut self, op: Option<Value>, cx: &mut Context<Self>) {
        if self.projects.busy {
            return;
        }
        self.projects.revision += 1;
        self.projects.busy = true;
        self.projects.error = None;
        self.projects.keep = None;
        self.projects.split.clear();
        cx.notify();
        let epoch = self.machine_home;
        let me = cx.entity().downgrade();
        self.app.update(cx, |app, cx| {
            app.call_prefs(
                cx,
                move |core| core.projects(op.as_ref()),
                move |app, result, cx| {
                    if app.prefs_epoch != epoch {
                        return;
                    }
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
        let revision = p.revision;
        let epoch = self.machine_home;
        let mut index = 0;
        let mut button = |label: String, op: Value| {
            index += 1;
            let blocked = p.busy || (p.error.is_some() && !op.is_null());
            let copy = match op["copies"].as_array().map(Vec::as_slice) {
                Some([only]) => only,
                _ => &op,
            };
            let folder = text(&copy["folder"]);
            let target = text(&copy["machine"]);
            let name = if folder.is_empty() { label.clone() } else { format!("{label}, {folder} on {target}") };
            let toggle = text(&op["op"]) == "toggle_split";
            let selected = p
                .split
                .get(text(&op["project"]))
                .is_some_and(|pairs| pairs.iter().any(|(m, f)| m == target && f == folder));
            ui::line_btn(t, SharedString::from(format!("project-{revision}-{index}")), 26.)
                .when(blocked, |d| d.opacity(ui::OFF).cursor_default())
                .when(text(&op["op"]) == "computer", |d| {
                    d.role(gpui::Role::RadioButton).aria_selected(text(&op["id"]) == p.machine)
                })
                .when(toggle, |d| {
                    d.role(gpui::Role::CheckBox).aria_toggled(if selected {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                })
                .max_w_full()
                .aria_label(name)
                .tooltip(ui::tip_text(label.clone()))
                .child(ui::line(label))
                .on_click(cx.listener(move |s, _, _, cx| {
                    if blocked
                        || epoch != s.app.read(cx).prefs_epoch
                        || s.projects.busy
                        || revision != s.projects.revision
                        || (s.projects.error.is_some() && !op.is_null())
                    {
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
        let status = if p.busy {
            "Updating projects".to_owned()
        } else if let Some(error) = &p.error {
            error.clone()
        } else if let Some(rows) = p.data["projects"].as_array() {
            format!("Projects updated, {} listed", rows.len())
        } else {
            String::new()
        };
        page = page.child(ui::spoken("project-status", status));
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
        if list.is_empty() && p.error.is_none() && !p.busy {
            page = page.child("No projects in this list.");
        }
        let names: HashMap<_, _> = list.iter().map(|v| (text(&v["id"]), project_name(v))).collect();
        let keep = p.keep.as_deref().and_then(|id| names.get(id).map(|name| (id, name)));
        if let Some((_, name)) = keep {
            page = page.child(ui::wrap(format!("Keep {name}. Choose the other project to join below.")));
        }
        for item in list {
            let id = text(&item["id"]);
            let mut card = div()
                .id(SharedString::from(format!("project-card-{id}")))
                .role(gpui::Role::Group)
                .aria_label(project_name(item))
                .flex()
                .flex_col()
                .gap(px(6.))
                .border_t_1()
                .border_color(t.rule)
                .py(px(10.))
                .child(ui::wrap(project_name(item)).font_weight(FontWeight::BOLD));
            let mut actions = row();
            match keep {
                None => actions = actions.child(button("Join another project".into(), json!({"op":"pick","id":id}))),
                Some((k, _)) if k == id => actions = actions.child(button("Cancel join".into(), json!({"op":"pick"}))),
                Some((k, name)) => actions = actions.child(button(format!("Join into {name}"), pair("join", k, id))),
            }
            if item["auto"].is_array() {
                actions = actions.child(button("Clear Auto rule".into(), json!({"op":"auto","project":id})));
            }
            if item["can_undo"] == true {
                actions = actions.child(button("Undo last join".into(), json!({"op":"undo","project":id})));
            }
            card = card.child(actions);
            if let Some(copies) = item["copies"].as_array() {
                let roots = copies.iter().filter(|copy| split_root(copy)).count();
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
                        branch_label(copy),
                        date(&copy["chat_at"])
                    )));
                    let mut buttons = row();
                    let preferred = item["auto"] == json!([machine, folder]);
                    let can_prefer = !preferred && copy["unread"] != true && item.get("auto").is_some();
                    let can_remove = copy["git"] == false && copy["unread"] != true;
                    if preferred {
                        card = card.child(ui::wrap("Auto uses this copy when you enter a folder for this project."));
                    } else if can_prefer {
                        buttons = buttons.child(button(
                            format!("Use {} for Auto", text(&copy["label"])),
                            json!({"op":"auto","project":id,"machine":machine,"folder":folder}),
                        ));
                    }
                    if !text(&copy["worktree_of"]).is_empty() {
                        let root = text(&copy["worktree_of"]);
                        card = card.child(ui::wrap(format!("This worktree stays with {root} when you split.")));
                    }
                    if roots == 2 && split_root(copy) {
                        buttons = buttons.child(button(
                            "Make a separate project".into(),
                            json!({"op":"split","project":id,"copies":[{"machine":machine,"folder":folder}]}),
                        ));
                    }
                    if roots > 2 && split_root(copy) {
                        buttons = buttons.child(button(
                            if is_picked { "✓ Selected to split".into() } else { "Select to split".into() },
                            json!({"op":"toggle_split","project":id,"machine":machine,"folder":folder}),
                        ));
                    }
                    if can_remove {
                        buttons = buttons.child(button(
                            "Remove from list".into(),
                            json!({"op":"remove","machine":machine,"folder":folder}),
                        ));
                    }
                    if (roots > 1 && split_root(copy)) || can_prefer || can_remove {
                        card = card.child(buttons);
                    }
                }
                if let Some(payload) = split_payload(id, picked, roots) {
                    let n = picked.len();
                    card = card.child(row().child(button(
                        format!("Split off {n} selected {}", if n == 1 { "folder" } else { "folders" }),
                        payload,
                    )));
                } else if !picked.is_empty() && picked.len() >= roots {
                    card = card.child(
                        ui::wrap("Leave at least one folder in this project to split off the rest.")
                            .text_size(crate::ui::font(12.))
                            .text_color(t.faint),
                    );
                }
            }
            for key in ["left", "maybe_same"] {
                for x in item[key].as_array().into_iter().flatten() {
                    let other = if key == "left" { text(&x["project"]) } else { text(x) };
                    let name = names.get(other).map(String::as_str).filter(|n| !n.is_empty());
                    let why = if key == "left" {
                        moved_folder(x, name.unwrap_or("another project"))
                    } else if let Some(name) = name {
                        format!("Is {name} the same project?")
                    } else {
                        continue;
                    };
                    card = card.child(ui::wrap(why));
                    if let Some(target) = name.filter(|_| !id.is_empty() && !other.is_empty() && other != id) {
                        card = card.child(
                            row()
                                .child(button(format!("Join all of {target} here"), pair("join", id, other)))
                                .child(button("Keep separate".into(), pair("apart", id, other))),
                        );
                    }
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

fn branch_label(copy: &Value) -> String {
    match copy["branch"].as_str() {
        Some(branch) if copy["unread"] == true => format!(" · Last known branch: {branch}"),
        Some(branch) => format!(" · {branch}"),
        None => String::new(),
    }
}

#[test]
fn unread_copy_does_not_claim_a_current_branch() {
    assert_eq!(branch_label(&json!({"branch":"work","unread":true})), " · Last known branch: work");
    assert_eq!(branch_label(&json!({"branch":"work"})), " · work");
    assert_eq!(branch_label(&json!({"unread":true})), "");
}

fn copy_status(copy: &Value) -> &'static str {
    match (copy["unread"] == true, copy["online"].as_bool()) {
        (true, Some(false)) => "Offline. Could not read this folder",
        (true, _) => "Could not read this folder",
        (false, Some(false)) => "Offline",
        (false, Some(true)) => "Online",
        (false, None) => "Connection unknown",
    }
}

#[test]
fn unread_and_offline_can_both_be_true() {
    assert_eq!(copy_status(&json!({"unread":true,"online":false})), "Offline. Could not read this folder");
    assert_eq!(copy_status(&json!({"online":false})), "Offline");
    assert_eq!(copy_status(&json!({"online":true})), "Online");
    assert_eq!(copy_status(&json!({})), "Connection unknown");
}

#[test]
fn moved_folder_identifies_the_destination_and_the_change() {
    let project = project_name(&json!({"name":"App","where":"team/App"}));
    let mut left = json!({"folder":"work/App","label":"Studio","origin":"team/App"});
    let why = moved_folder(&left, &project);
    assert!(why.contains("work/App on Studio now belongs to App (team/App)"));
    assert!(why.contains("Git address changed to team/App"));
    left["origin"] = Value::Null;
    assert!(moved_folder(&left, &project).contains("Git address changed (seen"));
}

#[cfg(test)]
#[gpui::test]
fn changing_home_forgets_the_old_project_selection(cx: &mut gpui::TestAppContext) {
    let w = super::view_tests::settings(Section::Projects, cx);
    w.update(cx, |v, _, cx| {
        v.projects.keep = Some("old".into());
        v.projects.machine = "desk".into();
        v.projects.data = json!({"projects":[{"name":"old"}]});
        v.projects.busy = true;
        v.app.update(cx, |s, cx| {
            s.prefs_epoch += 1;
            cx.notify();
        });
    })
    .unwrap();
    cx.run_until_parked();
    w.update(cx, |v, _, _| {
        assert!(v.projects.keep.is_none() && v.projects.machine.is_empty());
        assert_ne!(v.projects.data["projects"][0]["name"], "old");
        assert!(!v.projects.busy && v.projects.revision > 0);
    })
    .unwrap();
}

#[cfg(test)]
#[gpui::test]
fn project_change_uses_the_selected_home(cx: &mut gpui::TestAppContext) {
    let w = super::view_tests::settings(Section::Projects, cx);
    w.update(cx, |v, _, cx| {
        v.app.update(cx, |s, _| {
            s.page_core =
                crate::state::core_for_test(|_| r#"{"ok":true,"projects":[],"computers":{},"source":"page"}"#);
        });
        v.load_projects(Some(json!({"op":"split"})), cx);
    })
    .unwrap();
    cx.run_until_parked();
    w.read_with(cx, |v, _| assert_eq!(v.projects.data["source"], "page")).unwrap();
}
