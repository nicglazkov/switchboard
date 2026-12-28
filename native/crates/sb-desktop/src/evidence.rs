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
    source: Entity<InputState>,
    description: Entity<InputState>,
    pending: Value,
    saved: Value,
    previews: Vec<String>,
    pictures: Vec<(String, Option<Arc<RenderImage>>)>,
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
                summary: cx.new(|cx| TextareaState::new(window, cx).placeholder("Describe the change").auto_grow(3, 8)),
                source: cx.new(|cx| InputState::new(window, cx).placeholder("preview.png")),
                description: cx.new(|cx| InputState::new(window, cx).placeholder("Describe the view and theme")),
                pending: Value::Null,
                saved: Value::Null,
                previews: Vec::new(),
                pictures: Vec::new(),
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

fn can_save_preview(images: &[(String, Option<Arc<RenderImage>>)]) -> bool {
    matches!(images, [(_, Some(_))])
}

#[test]
fn unreadable_previews_cannot_replace_a_saved_pair() {
    assert!(!can_save_preview(&[]));
    assert!(!can_save_preview(&[("Preview".into(), None)]));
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
        let summary = self.summary.read(cx).value().to_string();
        if op == "start" && self.pending["original"].as_str() != Some(summary.as_str()) {
            self.message = "The summary changed. Preview again.".into();
            self.pending = Value::Null;
            cx.notify();
            return;
        }
        let mut body = json!({"op":op, "sid":self.sid, "machine":self.machine});
        if matches!(op, "preview" | "start") {
            body["summary"] = json!(summary);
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
        if op == "line" {
            self.excerpt.clear();
        }
        cx.notify();
        let base = self.base.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let reply = core.evidence(&base, &body);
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
                            v.pictures = images;
                        }
                        "start" | "discard" | "save" | "delete" => {
                            if op == "start" {
                                v.opened = text(&v.pending, "ticket");
                            }
                            v.pending = Value::Null;
                            if matches!(op, "save" | "delete") {
                                v.saved = data;
                                v.pictures = images;
                            }
                            v.ask("status", cx);
                        }
                        _ => {
                            v.pending = Value::Null;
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
        let t = Theme::get(cx);
        let button = |op: &'static str, title: &'static str| {
            ui::line_btn(&t, op, 32.).px(px(10.)).child(title).when(self.busy, |d| d.opacity(0.5)).on_click(
                cx.listener(move |v, _: &ClickEvent, _, cx| {
                    if v.busy {
                        return;
                    }
                    match op {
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
            .id("evidence")
            .size_full()
            .overflow_y_scroll()
            .p(px(20.))
            .bg(t.bg)
            .text_color(t.ink)
            .text_size(px(14.))
            .flex()
            .flex_col()
            .gap(px(12.));
        let row = || div().flex_none().flex().flex_wrap().gap(px(8.));
        let card = || div().flex_none().rounded(px(10.)).bg(t.panel).p(px(12.)).flex().flex_col().gap(px(8.));
        let draft = !self.pending["draft"].is_null();
        let p = &self.pending["preview"];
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
                    .child(div().h(px(34.)).p(px(6.)).bg(t.bg).child(gpui_base::Input::new(&self.source)))
                    .child(div().h(px(34.)).p(px(6.)).bg(t.bg).child(gpui_base::Input::new(&self.description))))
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
        for (label, image) in &self.pictures {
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
                .when(!self.pictures.is_empty(), |d| d.child(button("zoom", if self.zoom { "Fit" } else { "Zoom" })))
                .when(draft, |d| {
                    d.when(can_save_preview(&self.pictures), |d| d.child(button("save", "Save picture")))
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
        for (i, r) in self.saved["reviews"].as_array().into_iter().flatten().enumerate() {
            let ticket = text(r, "ticket");
            let opened = self.opened == ticket;
            let title = format!("{} review · {} · {}", text(r, "reviewer"), text(r, "label"), text(r, "state"));
            page = page.child(
                ui::line_btn(&t, gpui::SharedString::from(format!("review-{i}")), 36.)
                    .flex_none()
                    .child(ui::icon(if opened { "down" } else { "chev" }, 12., t.dim))
                    .child(title)
                    .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                        v.opened = if opened { String::new() } else { ticket.clone() };
                        cx.notify();
                    })),
            );
            if !opened {
                continue;
            }
            page = page.child(card().child(ui::wrap(format!(
                "{}\n{}\n{}",
                text(r, "project"),
                text(r, "revision"),
                text(r, "prompt")
            ))));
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
                            v.reference = reference.clone();
                            v.ask("line", cx);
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
        frame::framed(window, &t, "Review and pictures", page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
