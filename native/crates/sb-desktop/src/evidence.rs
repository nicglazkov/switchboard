use crate::{frame, state, theme::Theme, ui};
use gpui::{
    App, AppContext, ClickEvent, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, RenderImage,
    StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};
use gpui_base::input::{InputState, TextareaState};
use serde_json::{Value, json};
use std::sync::Arc;

struct Evidence {
    base: String,
    machine: String,
    sid: String,
    label: String,
    summary: Entity<TextareaState>,
    questions: std::collections::HashMap<String, Entity<TextareaState>>,
    source: Entity<InputState>,
    description: Entity<InputState>,
    pending: Value,
    saved: Value,
    previews: Vec<String>,
    pictures: Vec<(String, Option<Arc<RenderImage>>)>,
    draft_pictures: Vec<(String, Option<Arc<RenderImage>>)>,
    reference: (String, String),
    busy: bool,
    opened: String,
    zoom: bool,
    confirm_delete: bool,
    message: String,
    checks: String,
    last_reply: String,
    excerpt: String,
}

pub fn open(machine: String, sid: String, label: String, reply: Option<&str>, cx: &mut App) {
    // For comparison only. Never put chat text into a review or a request.
    let last_reply = reply
        .map(|text| {
            let mut excerpt: String = text.chars().take(600).collect();
            if excerpt.len() < text.len() {
                excerpt.push('…');
            }
            excerpt
        })
        .unwrap_or_default();
    let Some(base) = state::app(cx).read(cx).core.server() else { return };
    let opts = crate::files::options("Review and pictures", 920., 740., (520., 400.), cx);
    let _ = cx.open_window(opts, move |window, cx| {
        cx.new(|cx| {
            let mut view = Evidence {
                base,
                machine,
                sid,
                label,
                reference: Default::default(),
                busy: false,
                opened: String::new(),
                zoom: false,
                confirm_delete: false,
                message: String::new(),
                checks: String::new(),
                last_reply,
                excerpt: String::new(),
                questions: Default::default(),
                summary: cx.new(|cx| TextareaState::new(window, cx).placeholder("Describe the change").auto_grow(3, 8)),
                source: cx.new(|cx| InputState::new(window, cx).placeholder("preview.png")),
                description: cx.new(|cx| InputState::new(window, cx).placeholder("Describe the view and theme")),
                pending: Value::Null,
                saved: Value::Null,
                previews: Vec::new(),
                pictures: Vec::new(),
                draft_pictures: Vec::new(),
            };
            view.ask("status", cx);
            view
        })
    });
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_owned()
}

fn pictures(data: &Value) -> Vec<(String, Option<Arc<RenderImage>>)> {
    let mut out = Vec::new();
    for side in ["before", "after", "draft"] {
        let v = &data[side];
        if v.is_null() {
            continue;
        }
        let image = sb_core::evidence_png(&text(v, "png")).and_then(|bytes| {
            let mut buf = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).ok()?.to_rgba8();
            for p in buf.pixels_mut() {
                p.0.swap(0, 2);
            }
            Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
        });
        let label = match side {
            "before" => "Before",
            "after" => "After",
            _ => "Preview",
        };
        out.push((
            format!(
                "{label} · {} · {}\n{}\n{} · {}",
                text(v, "size"),
                text(v, "description"),
                text(v, "revision"),
                text(v, "source"),
                text(v, "date")
            ),
            image,
        ));
    }
    out
}

// A picture receipt contains only the pair. Keep review history if the next status request fails.
fn replace_pair(saved: &mut Value, mut receipt: Value) {
    for key in ["before", "after", "version"] {
        saved[key] = receipt[key].take();
    }
}

fn can_save_preview(images: &[(String, Option<Arc<RenderImage>>)]) -> bool {
    matches!(images, [(_, Some(_))])
}

#[test]
fn unreadable_previews_cannot_replace_a_saved_pair() {
    assert!(!can_save_preview(&[]));
    assert!(!can_save_preview(&[("Preview".into(), None)]));
}

fn select_reference(current: &mut (String, String), next: &(String, String), busy: bool) -> bool {
    if busy {
        return false;
    }
    current.clone_from(next);
    true
}

fn conversation<'a>(saved: &'a Value, ticket: &str) -> Option<Vec<&'a Value>> {
    let mut rows = std::collections::HashMap::new();
    for row in saved["reviews"].as_array()? {
        if let Some(id) = row["ticket"].as_str()
            && rows.insert(id, row).is_some()
        {
            return None;
        }
    }
    let mut turns = vec![rows.remove(ticket)?];
    while let Some(parent) = turns.last()?["parent"].as_str() {
        turns.push(rows.remove(parent)?);
    }
    turns.reverse();
    Some(turns)
}

fn can_ask(saved: &Value, turn: &Value) -> bool {
    saved["followups"] == true
        && text(saved, "unavailable").is_empty()
        && matches!(turn["state"].as_str(), Some("clean" | "answered"))
        && !text(turn, "account").is_empty()
}

fn matches_preview(preview: &Value, turn: &Value) -> bool {
    preview["parent"] == turn["ticket"]
        && preview["account"] == turn["account"]
        && !text(turn, "ticket").is_empty()
        && !text(turn, "account").is_empty()
}

fn review_reply(op: &str, request: &Value, reply: Value) -> Result<Value, sb_core::CoreError> {
    let valid = match op {
        "preview" => {
            let preview = &reply["preview"];
            !text(&reply, "ticket").is_empty()
                && !text(preview, "account").is_empty()
                && preview["prompt"].as_str().is_some_and(|s| !s.trim().is_empty())
                && preview["parent"] == request["ref"]
                && (request["ref"].is_null() || preview["account"] == request["account"])
        }
        "start" => !text(request, "ticket").is_empty() && reply["review"]["ticket"] == request["ticket"],
        "status" => reply["reviews"].is_array(),
        "save" => reply["before"].is_object() && !text(&reply, "version").is_empty(),
        "delete" | "discard" => reply["ok"] == true,
        _ => true,
    };
    valid.then_some(reply).ok_or_else(|| sb_core::CoreError::Bad("Cannot confirm this review. Check again.".into()))
}

impl Evidence {
    fn ask(&mut self, op: &'static str, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let core = state::app(cx).read(cx).core.clone();
        if core.server().as_ref() != Some(&self.base) {
            self.message = "Home changed. Reopen this chat.".into();
            cx.notify();
            return;
        }
        let source = self.source.read(cx).value().to_string();
        let summary = self.questions.get(&self.opened).unwrap_or(&self.summary).read(cx).value().to_string();
        if op == "start" && self.pending["original"].as_str() != Some(summary.as_str()) {
            self.message = "The summary changed. Preview again.".into();
            self.pending = Value::Null;
            cx.notify();
            return;
        }
        let mut body = json!({"op":op, "sid":self.sid, "machine":self.machine});
        if matches!(op, "preview" | "start") {
            body["summary"] = json!(summary);
            if !self.opened.is_empty() {
                let turn = conversation(&self.saved, &self.opened).and_then(|mut rows| rows.pop());
                let Some(turn) = turn.filter(|r| can_ask(&self.saved, r)) else {
                    self.message = "Check this review again before asking.".into();
                    cx.notify();
                    return;
                };
                if op == "start" && !matches_preview(&self.pending["preview"], turn) {
                    self.message = "This preview belongs to a different review. Preview again.".into();
                    self.pending = Value::Null;
                    cx.notify();
                    return;
                }
                body["ref"] = json!(self.opened);
                body["account"] = turn["account"].clone();
            }
        }
        if matches!(op, "start" | "save" | "discard") {
            body["ticket"] = self.pending["ticket"].clone();
        }
        if op == "start" {
            body["account"] = self.pending["preview"]["account"].clone();
        }
        if op == "line" {
            body["ticket"] = json!(self.reference.0);
            body["ref"] = json!(self.reference.1);
        }
        if matches!(op, "before" | "after") {
            body["source"] = json!(if source.is_empty() { "preview.png" } else { source.as_str() });
            body["description"] = json!(self.description.read(cx).value().to_string());
        }
        if matches!(op, "save" | "delete") {
            body["version"] = json!(text(&self.saved, "version"));
        }
        if op == "checks" {
            self.checks.clear();
        }
        self.busy = true;
        self.confirm_delete = false;
        self.message = "Checking…".into();
        cx.notify();
        let base = self.base.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let reply = core.evidence(&base, &body).and_then(|v| review_reply(op, &body, v));
                    if op == "start" && reply.is_err() {
                        let mut query = body.clone();
                        query["op"] = json!("status");
                        query.as_object_mut().unwrap().remove("summary");
                        if let Ok(found) = core.evidence(&base, &query)
                            && found["reviews"]
                                .as_array()
                                .is_some_and(|rows| rows.iter().any(|r| r["ticket"] == body["ticket"]))
                        {
                            return Ok((found, Vec::new()));
                        }
                    }
                    reply.map(|mut v| {
                        if op == "preview" {
                            v["original"] = Value::String(summary);
                        }
                        let images = pictures(&v);
                        (v, images)
                    })
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.busy = false;
                if state::app(cx).read(cx).core.server().as_ref() != Some(&v.base) {
                    v.message = "Home changed. Reopen the original chat.".into();
                    cx.notify();
                    return;
                }
                v.message.clear();
                match result {
                    Err(e) => {
                        v.message = if op == "start" {
                            v.pending["uncertain"] = json!(true);
                            format!("Start uncertain. Check again before retrying. {e}")
                        } else {
                            e.to_string()
                        }
                    }
                    Ok((data, images)) => match op {
                        "previews" => {
                            v.previews = data["previews"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect();
                            if v.previews.is_empty() {
                                v.message = "No PNG previews found in the project folder.".into();
                            }
                        }
                        "checks" => {
                            let rows = data["checks"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>();
                            if rows.is_empty() {
                                v.message = "Not checked. Update the helper and try again.".into();
                            } else {
                                v.checks = format!(
                                    "{} · {}\n{}",
                                    text(&data, "project"),
                                    text(&data, "date"),
                                    rows.join("\n")
                                );
                            }
                        }
                        "line" => v.excerpt = text(&data, "excerpt"),
                        "preview" => v.pending = data,
                        "before" | "after" => {
                            v.pending = data;
                            v.draft_pictures = images;
                        }
                        "start" | "discard" | "save" | "delete" => {
                            if op == "start" {
                                v.questions.remove(&v.opened);
                                v.opened = text(&v.pending, "ticket");
                            }
                            v.pending = Value::Null;
                            v.draft_pictures.clear();
                            if matches!(op, "save" | "delete") {
                                replace_pair(&mut v.saved, data);
                                v.pictures = images;
                            }
                            v.ask("status", cx);
                        }
                        _ => {
                            let ticket = text(&v.pending, "ticket");
                            if !ticket.is_empty()
                                && !v.pending["preview"].is_null()
                                && conversation(&data, &ticket).is_some()
                            {
                                v.questions.remove(&v.opened);
                                v.opened = ticket;
                                v.pending = Value::Null;
                            } else if v.pending["uncertain"] == true {
                                v.message = "Start still uncertain. Trying again here uses the same request.".into();
                            } else {
                                v.pending = Value::Null;
                            }
                            v.saved = data;
                            v.pictures = images;
                        }
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Evidence {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.opened.is_empty() {
            self.questions.entry(self.opened.clone()).or_insert_with(|| {
                cx.new(|cx| TextareaState::new(window, cx).placeholder("Ask about this review").auto_grow(2, 8))
            });
        }
        let t = Theme::get(cx);
        let button = |op: &'static str, title: &'static str| {
            ui::line_btn(&t, op, 32.).px(px(10.)).child(title).when(self.busy, |d| d.opacity(0.5)).on_click(
                cx.listener(move |v, _: &ClickEvent, _, cx| {
                    if v.busy {
                        return;
                    }
                    match op {
                        "reviews" => {
                            v.opened.clear();
                            v.pending = Value::Null;
                        }
                        "zoom" => v.zoom = !v.zoom,
                        "cancel" => v.pending = Value::Null,
                        "ask_delete" => v.confirm_delete = true,
                        "keep_pictures" => v.confirm_delete = false,
                        _ => v.ask(op, cx),
                    }
                    cx.notify();
                }),
            )
        };
        let mut page = div()
            .id(gpui::SharedString::from(format!("evidence-{}", self.opened)))
            .size_full()
            .overflow_y_scroll()
            .p(px(20.))
            .bg(t.bg)
            .text_color(t.ink)
            .text_size(crate::ui::font(14.))
            .flex()
            .flex_col()
            .gap(px(12.));
        let row = || div().flex_none().flex().flex_wrap().gap(px(8.));
        let card = || div().flex_none().rounded(px(10.)).bg(t.panel).p(px(12.)).flex().flex_col().gap(px(8.));
        let draft = !self.pending["draft"].is_null();
        let p = &self.pending["preview"];
        if !self.opened.is_empty() {
            let back = ui::line_btn(&t, "source-chat", 32.)
                .px(px(10.))
                .aria_label("Back to chat")
                .child("Back to chat")
                .on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                    let app = state::app(cx);
                    if app.read(cx).core.server().as_ref() != Some(&v.base) {
                        v.message = "Home changed. Reopen this chat.".into();
                        cx.notify();
                        return;
                    }
                    let key = format!("{}:{}", v.machine, v.sid);
                    crate::open_alert(&app, key, cx);
                }));
            page = page
                .child(row().child(back).child(button("reviews", "All reviews")).child(button("status", "Check again")))
                .child(ui::wrap(format!("Review chat · {} · {}", self.label, self.message)));
            let Some(turns) = conversation(&self.saved, &self.opened) else {
                return frame::framed(
                    window,
                    &t,
                    "Review chat",
                    page.child("Waiting for the full review. Check again."),
                );
            };
            let latest = turns[turns.len() - 1];
            for (i, r) in turns.into_iter().enumerate() {
                let words = r["question"].as_str().or_else(|| r["prompt"].as_str()).unwrap_or_default();
                page = page.child(card().child(ui::wrap(format!(
                    "You · {}\n{}\n{}",
                    text(r, "project"),
                    text(r, "revision"),
                    words
                ))));
                page = page.child(ui::wrap(format!(
                    "{} · {} · {}",
                    text(r, "reviewer"),
                    text(r, "label"),
                    text(r, "state")
                )));
                if !r["answer"].is_null() {
                    page = page.child(card().child(ui::wrap(text(r, "answer"))));
                }
                for (j, link) in r["links"].as_array().into_iter().flatten().enumerate() {
                    let reference = (text(r, "ticket"), link.as_str().unwrap_or_default().to_owned());
                    page = page.child(
                        ui::line_btn(&t, gpui::SharedString::from(format!("ref-{i}-{j}")), 32.)
                            .flex_none()
                            .child(reference.1.clone())
                            .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                                if select_reference(&mut v.reference, &reference, v.busy) {
                                    v.excerpt.clear();
                                    v.ask("line", cx);
                                }
                            })),
                    );
                    if self.reference.0 == text(r, "ticket")
                        && link.as_str() == Some(self.reference.1.as_str())
                        && !self.excerpt.is_empty()
                    {
                        page = page.child(ui::wrap(self.excerpt.clone()));
                    }
                }
            }
            if can_ask(&self.saved, latest) {
                let field = &self.questions[&self.opened];
                page = if p.is_null() {
                    page.child(
                        card().child(gpui_base::Textarea::new(field)).child(button("preview", "Preview question")),
                    )
                } else {
                    page.child(
                        card()
                            .child(ui::wrap(format!(
                                "{} · {} · {}\n{}",
                                text(p, "reviewer"),
                                text(p, "label"),
                                text(p, "revision"),
                                text(p, "prompt")
                            )))
                            .child("Sending this conversation uses your plan.")
                            .child(row().child(button("start", "Send question")).child(button("cancel", "Cancel"))),
                    )
                };
            }
            return frame::framed(window, &t, "Review chat", page);
        }
        page = page.child(ui::wrap(format!("{} · {}", self.label, self.message)))
            .when(!draft && p.is_null(), |d| d.child(card()
                .when(!self.last_reply.is_empty(), |c| c.child("Latest reply when opened")
                    .child(ui::wrap(self.last_reply.clone())))
                .child("Independent checks")
                .child(ui::wrap("Run the Git checks you enabled for this folder. Tests and untracked files aren’t checked."))
                .child(button("checks", "Run checks"))
                .when(!self.checks.is_empty(), |c| c.child(ui::wrap(self.checks.clone())))))
            .child(card().child("Show me")
                .child(ui::wrap("Export the same view and theme as a PNG in the project root before and after editing. Preview reads that file only. Saving Before replaces both saved pictures. No agent receives them."))
                .when(!draft, |d| d
                    .child(div().h(crate::ui::font(34.)).p(px(6.)).bg(t.bg).child(gpui_base::Input::new(&self.source)))
                    .child(div().h(crate::ui::font(34.)).p(px(6.)).bg(t.bg).child(gpui_base::Input::new(&self.description))))
                .when(!draft && p.is_null(), |d| d.child(row()
                    .child(button("before","Preview Before")).child(button("after","Preview After"))
                    .when(!self.saved["before"].is_null() && !self.confirm_delete, |r| r.child(button("ask_delete","Delete saved pictures")))
                    .when(!self.saved["before"].is_null() && self.confirm_delete, |r| r.child(button("delete","Confirm delete")).child(button("keep_pictures","Keep pictures"))))));
        if !draft && p.is_null() {
            let mut picker = row().child(button("previews", "List PNG previews"));
            for (i, name) in self.previews.iter().enumerate() {
                let file = name.clone();
                picker = picker.child(ui::line_btn(&t, ("preview-file", i), 32.).child(name.clone()).on_click(
                    cx.listener(move |v, _: &ClickEvent, window, cx| {
                        if !v.busy {
                            v.source.update(cx, |field, cx| field.set_value(file.clone(), window, cx));
                        }
                    }),
                ));
            }
            page = page.child(picker);
        }
        if self.saved["after"].is_object() && self.saved["before"]["size"] != self.saved["after"]["size"] {
            page = page.child("Different picture sizes. Check the viewport.");
        }
        if draft && text(&self.pending["draft"], "side") == "before" && self.saved["before"].is_object() {
            page = page.child("Saving this picture replaces the saved pair.");
        }
        if draft && text(&self.pending["draft"], "side") == "after" {
            let before = &self.saved["before"];
            let after = &self.pending["draft"];
            if before["size"] != after["size"] || before["description"] != after["description"] {
                page = page.child(ui::wrap(format!(
                    "Check the view before saving. Before was {} · {}.",
                    text(before, "size"),
                    text(before, "description")
                )));
            }
        }
        let mut pair = div().flex_none().flex().gap(px(10.)).when(self.zoom, |d| d.flex_col());
        let visible = if draft { &self.draft_pictures } else { &self.pictures };
        for (label, image) in visible {
            let mut cell =
                div().flex().flex_col().min_w_0().when(!self.zoom, |d| d.flex_1()).child(ui::wrap(label.clone()));
            if let Some(image) = image {
                cell = cell.child(
                    gpui::img(image.clone())
                        .w_full()
                        .h(px(if self.zoom { 680. } else { 300. }))
                        .object_fit(gpui::ObjectFit::Contain),
                );
            } else {
                cell = cell.child("Cannot read this PNG. Export it again.");
            }
            pair = pair.child(cell);
        }
        page = page.child(pair).child(
            row()
                .when(!visible.is_empty(), |d| d.child(button("zoom", if self.zoom { "Fit" } else { "Zoom" })))
                .when(draft, |d| {
                    d.when(can_save_preview(visible), |d| d.child(button("save", "Save picture")))
                        .child(button("discard", "Discard"))
                })
                .when(!draft, |d| d.child(button("status", "Check again"))),
        );
        if !draft {
            let unavailable = text(&self.saved, "unavailable");
            let mut review = card().child("Second opinion");
            if !unavailable.is_empty() {
                review = review.child(ui::wrap(unavailable));
            } else {
                review = review.child(ui::wrap("Other changes may share this folder. Write a summary without secrets. Preview checks Claude Code sign-in and the revision. Only Start review sends the words below and uses your plan."));
                if p.is_null() {
                    review = review
                        .child(gpui_base::Textarea::new(&self.summary))
                        .child(button("preview", "Preview review"));
                } else {
                    review = review
                        .child(ui::wrap(format!(
                            "{} · {} · {}\n{}\n{}\n{}",
                            text(p, "reviewer"),
                            text(p, "label"),
                            self.label,
                            text(p, "project"),
                            text(p, "revision"),
                            text(p, "prompt")
                        )))
                        .child(row().child(button("start", "Start review")).child(button("cancel", "Cancel")));
                }
            }
            page = page.child(review);
        }
        if !draft && p.is_null() {
            for (i, r) in self.saved["reviews"].as_array().into_iter().flatten().enumerate() {
                let ticket = text(r, "ticket");
                if ticket.is_empty() {
                    continue;
                }
                let words = r["question"].as_str().or_else(|| r["prompt"].as_str()).unwrap_or_default();
                let snippet: String = words.lines().last().unwrap_or_default().chars().take(24).collect();
                let title = format!("Open review chat · {} · {} · {snippet}", text(r, "label"), text(r, "state"));
                page = page.child(
                    ui::line_btn(&t, gpui::SharedString::from(format!("review-{i}")), 36.)
                        .flex_none()
                        .child(ui::icon("chev", 12., t.dim))
                        .child(title)
                        .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                            if !v.busy {
                                v.opened = ticket.clone();
                            }
                            cx.notify();
                        })),
                );
            }
        }
        frame::framed(window, &t, "Review and pictures", page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_click_cannot_move_an_in_flight_excerpt_to_another_link() {
        let first = ("review".to_string(), "first.rs:4".to_string());
        let next = ("review".to_string(), "other.rs:5".to_string());
        let mut current = first.clone();
        assert!(!select_reference(&mut current, &next, true));
        assert_eq!(current, first);
        assert!(select_reference(&mut current, &next, false));
        assert_eq!(current, next);
    }

    #[test]
    fn a_review_needs_the_requested_preview_and_its_own_receipt() {
        let preview = json!({"ticket":"new","preview":{"account":"a","prompt":"check"}});
        assert!(review_reply("preview", &json!({}), preview.clone()).is_ok());
        let request = json!({"ref":"prior","account":"a","ticket":"new"});
        assert!(review_reply("preview", &request, preview).is_err());
        assert!(review_reply("preview", &request, json!([])).is_err());
        assert!(review_reply("start", &request, json!({"ok":true})).is_err());
        assert!(review_reply("start", &request, json!({"review":{"ticket":"prior"}})).is_err());
        assert!(review_reply("start", &request, json!({"review":{"ticket":"new"}})).is_ok());
        assert!(review_reply("status", &request, json!({})).is_err());
    }

    #[test]
    fn review_chat_rebuilds_only_this_branch_after_reopen() {
        let saved = json!({"followups":true,"reviews":[
            {"ticket":"b","parent":"a","account":"1","state":"answered"},
            {"ticket":"c","parent":"a"},
            {"ticket":"a","account":"1","state":"clean"}
        ]});
        let turns = conversation(&saved, "b").unwrap();
        assert_eq!(turns, vec![&saved["reviews"][2], &saved["reviews"][0]]);
        assert!(can_ask(&saved, turns[1]));
        assert!(!can_ask(&Value::Null, turns[1]));
        assert!(matches_preview(&json!({"parent":"b","account":"1"}), turns[1]));
        assert!(!matches_preview(&json!({"parent":"a","account":"1"}), turns[1]));
        assert!(!matches_preview(&json!({"account":"1"}), turns[1]));
        assert!(!matches_preview(&json!({"parent":"b","account":"2"}), turns[1]));
        let broken = json!({"reviews":[{"ticket":"a","parent":"b"}]});
        assert!(conversation(&broken, "a").is_none());
        let cycle = json!({"reviews":[{"ticket":"a","parent":"a"}]});
        assert!(conversation(&cycle, "a").is_none());
    }

    #[test]
    fn picture_receipts_preserve_review_threads_without_a_status_refresh() {
        assert!(review_reply("save", &json!({}), json!({"ok":true})).is_err());
        assert!(review_reply("delete", &json!({}), json!([])).is_err());
        let mut saved = json!({"reviews":[{"ticket":"a"}],"followups":true,"version":"old","after":{}});
        replace_pair(&mut saved, json!({"version":"new","before":{"description":"Ready"}}));
        assert_eq!(saved["version"], "new");
        assert!(saved["after"].is_null());
        assert_eq!(pictures(&saved).len(), 1);
        replace_pair(&mut saved, json!({"ok":true}));
        assert!(pictures(&saved).is_empty());
        assert!(saved["version"].is_null());
        assert!(conversation(&saved, "a").is_some());
        assert_eq!(saved["followups"], true);
    }

    #[test]
    fn pair_order_is_stable_and_a_missing_image_keeps_its_description() {
        let pair = json!({"after":{"size":"4 × 1","description":"Pressed","png":"bad"},
                          "before":{"size":"3 × 1","description":"Ready","png":"bad"}});
        let rows = pictures(&pair);
        assert!(rows[0].0.starts_with("Before · 3 × 1 · Ready"));
        assert!(rows[1].0.starts_with("After · 4 × 1 · Pressed"));
        assert!(rows.iter().all(|r| r.1.is_none()));
        assert!(pictures(&json!({"reviews":[]})).is_empty());
    }
}
