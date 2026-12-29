//! The Notices tray: toasts, job cards and setup notices that left the bottom-right corner (their X, or their time
//! ran out) wait here, behind "Notices" at the right of the status bar, until they are acted on or ignored. Ignore and
//! Clear all each ask once more ("Confirm") before anything is gone.

use gpui::{
    AnyElement, ClickEvent, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px, relative,
};
use sb_core::fmt;

use crate::state::{Asleep, NoticeAct, Tone};
use crate::term::{Start, TermTab};
use crate::theme::Theme;
use crate::ui;
use crate::view::{BoardView, Ctx};

/// One row of the tray, whatever it came from.
struct Row {
    key: String,
    tone: Tone,
    title: String,
    sub: Option<String>,
    at: Option<f64>,
    new: bool,
    act: Option<(&'static str, RowAct)>,
    ignore: RowIgnore,
}

#[derive(Clone)]
enum RowAct {
    Notice(u64),
    Fix { machine: String, id: String, fix: String },
}

#[derive(Clone)]
enum RowIgnore {
    Notice(u64),
    Setup { machine: String, id: String },
}

impl BoardView {
    /// "Notices 3" (or "Activity 3") at the right of the status bar; only while something is listed.
    pub fn notices_link(&self, c: &Ctx) -> Option<AnyElement> {
        let t = c.t;
        let (n, new) = c.app.tray_count();
        if n == 0 {
            return None;
        }
        let has_local =
            !c.app.settings.notices.is_empty() || !c.app.setup_parked().is_empty() || c.app.optional_waits();
        let label =
            if has_local || c.app.snap.alerts.as_ref().is_some_and(|a| !a.is_empty()) { "Notices" } else { "Activity" };
        Some(
            ui::ghost(&t, "sb-notices", None, None)
                .aria_label(format!("{label}, {n} total, {new} new"))
                .h(crate::ui::font(24.))
                .px(px(8.))
                .gap(px(6.))
                .text_size(crate::ui::font(12.5))
                .text_color(if new > 0 { t.ink } else { t.dim })
                .when(self.notices_open, |d| d.bg(t.press))
                .child(ui::icon("down", 13., if new > 0 { t.accent } else { t.faint }))
                .child(label)
                .child(
                    div()
                        .min_w(px(18.))
                        .h(crate::ui::font(16.))
                        .px(px(5.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .text_size(crate::ui::font(11.))
                        .font_weight(FontWeight::BOLD)
                        .when(new > 0, |d| d.bg(t.accent).text_color(gpui::white()))
                        .when(new == 0, |d| d.bg(t.panel).text_color(t.dim))
                        .child(if new > 0 { new.to_string() } else { n.to_string() }),
                )
                .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.notices_open = !this.notices_open;
                    this.ignore_armed = None;
                    if this.notices_open {
                        this.app.update(cx, |s, cx| s.tray_seen(cx));
                    }
                    cx.notify();
                }))
                .into_any_element(),
        )
    }

    fn tray_rows(&self, c: &Ctx) -> Vec<Row> {
        let multi = c.app.snap.machines.len() > 1;
        let mut rows: Vec<Row> = c
            .app
            .setup_parked()
            .into_iter()
            .map(|(m, label, i)| Row {
                key: format!("s:{m}:{}", i.id),
                tone: if i.tone.as_deref() == Some("bad") { Tone::Bad } else { Tone::Info },
                title: if multi { format!("{label}: {}", i.title) } else { i.title.clone() },
                sub: Some(i.text.clone()),
                at: None,
                new: false,
                act: i
                    .fix
                    .clone()
                    .map(|fix| ("Repair tools", RowAct::Fix { machine: m.clone(), id: i.id.clone(), fix })),
                ignore: RowIgnore::Setup { machine: m, id: i.id },
            })
            .collect();
        rows.extend(c.app.settings.notices.iter().map(|n| Row {
            key: format!("n:{}", n.id),
            tone: n.tone,
            title: n.title.clone(),
            sub: n.sub.clone(),
            at: Some(n.at),
            new: n.new,
            act: n.act.as_ref().map(|a| (a.label(), RowAct::Notice(n.id))),
            ignore: RowIgnore::Notice(n.id),
        }));
        rows
    }

    /// The tray, above "Notices" in the bottom-right corner.
    pub fn notices_popover(&self, c: &Ctx) -> Option<AnyElement> {
        if !self.notices_open {
            return None;
        }
        let t = c.t;
        let cx = c.cx;
        let optional = self.optional_row(c);
        let rows = self.tray_rows(c);
        let activity = &c.app.snap.activity;
        let alerts = c.app.snap.alerts.as_deref().unwrap_or_default();
        let n = rows.len() + usize::from(optional.is_some()) + activity.items.len() + alerts.len();
        let clear_armed = self.ignore_armed.as_deref() == Some("all");
        let heading = if alerts.is_empty() && rows.is_empty() && optional.is_none() && !activity.items.is_empty() {
            "Activity"
        } else {
            "Notices"
        };
        let head = div()
            .pl(px(16.))
            .pr(px(8.))
            .min_h(crate::ui::font(44.))
            .py(px(6.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(t.rule)
            .child(div().text_size(crate::ui::font(13.)).font_weight(FontWeight::BOLD).text_color(t.ink).child(heading))
            .child(div().text_size(crate::ui::font(12.)).text_color(t.faint).child(n.to_string()))
            .child(ui::spacer())
            .when(activity.unread > 0, |d| {
                d.child(
                    ui::ghost(&t, "act-read-all", None, None)
                        .h(crate::ui::font(26.))
                        .px(px(10.))
                        .text_size(crate::ui::font(12.5))
                        .text_color(t.dim)
                        .child("Mark all read")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.app.update(cx, |s, cx| s.activity_op(serde_json::json!({"op": "read_all"}), cx));
                        })),
                )
            })
            .when(!rows.is_empty(), |d| {
                d.child(if clear_armed {
                    ui::line_btn(&t, "tray-clear-yes", 26.)
                        .px(px(10.))
                        .text_size(crate::ui::font(12.5))
                        .text_color(t.bad)
                        .aria_label("Clear all notices")
                        .child("Clear all notices")
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            if this.ignore_armed.as_deref() == Some("all") {
                                this.ignore_armed = None;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.ignore_armed = None;
                            this.app.update(cx, |s, cx| s.clear_tray(cx));
                        }))
                        .into_any_element()
                } else {
                    ui::ghost(&t, "tray-clear", None, None)
                        .h(crate::ui::font(26.))
                        .px(px(10.))
                        .text_size(crate::ui::font(12.5))
                        .text_color(t.dim)
                        .child("Clear all")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.ignore_armed = Some("all".into());
                            cx.notify();
                        }))
                        .into_any_element()
                })
            })
            .child(ui::icon_btn(&t, "tray-x", "x", 24.).aria_label("Close notifications").on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.notices_open = false;
                    this.ignore_armed = None;
                    cx.notify();
                },
            )));
        let mut list = div()
            .id("tray-list")
            .max_h(px(460.))
            .overflow_y_scroll()
            .track_scroll(&self.tray_scroll)
            .py(px(6.))
            .flex()
            .flex_col();
        if n == 0 {
            list = list.child(
                div()
                    .px(px(16.))
                    .py(px(18.))
                    .text_size(crate::ui::font(12.5))
                    .text_color(t.faint)
                    .child("No notices. Closed alerts appear here until you act on them or dismiss them."),
            );
        }
        for (i, alert) in alerts.iter().enumerate() {
            let home = c.app.chat_home();
            let shown = alert.clone();
            let title = format!("{}: {} ({})", alert.title, alert.text, alert.on);
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .px(px(16.))
                    .py(px(8.))
                    .gap(px(6.))
                    .child(ui::wrap(title.clone()).text_size(ui::font(13.)))
                    .child(
                        ui::line_btn(&t, SharedString::from(format!("dismiss-alert-{}", alert.id)), 30.)
                            .aria_label(format!("Dismiss alert {} on all devices: {title}", i + 1))
                            .child("Dismiss on all devices")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.app.update(cx, |s, cx| s.dismiss_alert(home.clone(), shown.clone(), cx));
                            })),
                    ),
            );
        }
        list = list.children(optional);
        for r in rows {
            list = list.child(self.tray_row(c, r));
        }
        if !activity.items.is_empty() {
            if !c.app.settings.notices.is_empty() || !c.app.setup_parked().is_empty() {
                list = list.child(
                    div()
                        .px(px(16.))
                        .pt(px(10.))
                        .pb(px(4.))
                        .text_size(crate::ui::font(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.faint)
                        .child("Activity"),
                );
            }
            for item in &activity.items {
                list = list.child(self.activity_row(c, item));
            }
        }
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.notices_open = false;
                        this.ignore_armed = None;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id("tray-pop")
                        .absolute()
                        .bottom(px(ui::FOOTER + 8.))
                        .right(px(12.))
                        .w(px(440.))
                        .max_w(relative(0.94))
                        .rounded(px(ui::R_POP))
                        .border_1()
                        .border_color(t.line2)
                        .bg(t.panel2)
                        .shadow(t.drop())
                        .shadow(vec![Theme::ring(t.line2)])
                        .overflow_hidden()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(head)
                        .child(div().relative().child(list).child(ui::scrollbar(&self.tray_scroll))),
                )
                .into_any_element(),
        )
    }

    fn tray_row(&self, c: &Ctx, r: Row) -> AnyElement {
        let t = c.t;
        let cx = c.cx;
        let (icon, ic) = match r.tone {
            Tone::Bad => ("warn", t.bad),
            Tone::Ok => ("check", t.warm),
            Tone::Info => ("info", t.dim),
        };
        let armed = self.ignore_armed.as_deref() == Some(r.key.as_str());
        let fixing = matches!(&r.act, Some((_, RowAct::Fix { machine, id, .. })) if c.app.busy.contains(&format!("setup:{machine}:{id}")));
        let meta = r.at.map(|a| format!("{} ago", fmt::sago(a, c.now)));
        let key = r.key.clone();
        let ignore = r.ignore.clone();
        div()
            .id(SharedString::from(format!("tray-{}", r.key)))
            .mx(px(6.))
            .px(px(10.))
            .py(px(9.))
            .flex()
            .items_start()
            .gap(px(10.))
            .rounded(px(ui::R_CTRL))
            .when(r.new, |d| d.bg(t.accent.alpha(if t.dark { 0.08 } else { 0.05 })))
            .child(ui::icon(icon, 15., ic).mt(px(1.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        ui::wrap(r.title.clone())
                            .text_size(crate::ui::font(12.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(if r.tone == Tone::Bad { t.bad } else { t.ink }),
                    )
                    .when_some(r.sub.clone(), |d, s| {
                        d.child(
                            ui::wrap(s).text_size(crate::ui::font(12.)).line_height(relative(1.4)).text_color(t.dim),
                        )
                    })
                    .when_some(meta, |d, m| {
                        d.child(div().text_size(crate::ui::font(11.5)).text_color(t.faint).child(m))
                    })
                    .child(
                        div()
                            .mt(px(4.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .when_some(r.act.clone(), |d, (label, act)| {
                                d.child(
                                    ui::line_btn(&t, SharedString::from(format!("tray-act-{}", r.key)), 26.)
                                        .px(px(10.))
                                        .text_size(crate::ui::font(12.5))
                                        .when(fixing, |d| d.opacity(0.6))
                                        .child(if fixing { "Repairing tools" } else { label })
                                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                            if fixing {
                                                return;
                                            }
                                            match act.clone() {
                                                RowAct::Fix { machine, id, fix } => {
                                                    this.app.update(cx, |s, cx| s.fix_setup(&machine, &id, &fix, cx))
                                                }
                                                RowAct::Notice(id) => {
                                                    if let Some(NoticeAct::Terminal { key, .. }) =
                                                        this.app.update(cx, |s, cx| s.notice_act(id, cx))
                                                    {
                                                        this.notices_open = false;
                                                        this.open_terminal(key, false, cx);
                                                    }
                                                }
                                            }
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(if armed {
                                ui::line_btn(&t, SharedString::from(format!("tray-ign-yes-{}", r.key)), 26.)
                                    .px(px(10.))
                                    .text_size(crate::ui::font(12.5))
                                    .text_color(t.bad)
                                    .aria_label("Dismiss notice")
                                    .child("Dismiss notice")
                                    .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                                        if this.ignore_armed.as_deref() == Some(key.as_str()) {
                                            this.ignore_armed = None;
                                            cx.notify();
                                        }
                                    }))
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.ignore_armed = None;
                                        match ignore.clone() {
                                            RowIgnore::Notice(id) => {
                                                this.app.update(cx, |s, cx| s.ignore_notice(id, cx))
                                            }
                                            RowIgnore::Setup { machine, id } => {
                                                this.app.update(cx, |s, cx| s.close_setup(&machine, &id, cx))
                                            }
                                        }
                                    }))
                                    .into_any_element()
                            } else {
                                let k = r.key.clone();
                                ui::ghost(&t, SharedString::from(format!("tray-ign-{}", r.key)), None, None)
                                    .h(crate::ui::font(26.))
                                    .px(px(10.))
                                    .text_size(crate::ui::font(12.5))
                                    .text_color(t.dim)
                                    .child("Dismiss")
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.ignore_armed = Some(k.clone());
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            }),
                    ),
            )
            .into_any_element()
    }

    /// Opens the chat an activity item points to: live/stopped-on-board chats via open_terminal,
    /// and sleeping chats no longer on the live board via Start::Asleep (their conversation + wake card).
    pub(crate) fn open_activity_chat(&mut self, item: &sb_core::activity::ActivityItem, cx: &mut Context<Self>) {
        let Some(key) = item.chat_key() else { return };
        if self.tab_for(&key, cx).is_some() || self.app.read(cx).snap.session(&key).is_some() {
            self.open_terminal(key, false, cx);
            return;
        }
        let (Some(machine), Some(sid)) = (item.machine.clone(), item.sid.clone()) else { return };
        let label = item
            .label
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.app.read(cx).snap.machine(&machine).map(|m| m.label.clone()))
            .unwrap_or_else(|| machine.clone());
        let title = if item.title.trim().is_empty() { "Untitled".to_string() } else { item.title.clone() };
        let tab = cx.new(|cx| TermTab::new(Start::Asleep(Asleep { machine, sid, title, label, agent: None }), cx));
        self.add_tab(tab, cx);
    }

    fn activity_row(&self, c: &Ctx, item: &sb_core::activity::ActivityItem) -> AnyElement {
        let t = c.t;
        let cx = c.cx;
        let (icon, ic) = match item.tone.as_str() {
            "bad" => ("warn", t.bad),
            "ok" => ("check", t.warm),
            _ => ("info", t.dim),
        };
        let mut meta = vec![item.kind_label().to_string()];
        if let Some(lbl) = item.label.as_deref().filter(|s| !s.is_empty()) {
            meta.push(lbl.to_string());
        }
        if let Some(at) = item.at {
            meta.push(format!("{} ago", fmt::sago(at, c.now)));
        }
        let id = item.id.clone();
        let id_open = item.id.clone();
        let visit = c.app.prefs_epoch;
        let read = item.read;
        let open_item = item.clone();
        let has_chat = item.chat_key().is_some();
        div()
            .id(SharedString::from(format!("act-{}", item.id)))
            .mx(px(6.))
            .px(px(10.))
            .py(px(9.))
            .flex()
            .items_start()
            .gap(px(10.))
            .rounded(px(ui::R_CTRL))
            .when(!read, |d| d.bg(t.accent.alpha(if t.dark { 0.08 } else { 0.05 })))
            .child(ui::icon(icon, 15., ic).mt(px(1.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        ui::wrap(item.title.clone())
                            .text_size(crate::ui::font(12.5))
                            .font_weight(if read { FontWeight::MEDIUM } else { FontWeight::BOLD })
                            .text_color(if item.tone == "bad" { t.bad } else { t.ink }),
                    )
                    .when(!item.text.is_empty(), |d| {
                        d.child(
                            ui::wrap(item.text.clone())
                                .text_size(crate::ui::font(12.))
                                .line_height(relative(1.4))
                                .text_color(t.dim),
                        )
                    })
                    .child(div().text_size(crate::ui::font(11.5)).text_color(t.faint).child(meta.join(" · ")))
                    .child(
                        div()
                            .mt(px(4.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .flex_wrap()
                            .when(has_chat, |d| {
                                d.child(
                                    ui::line_btn(&t, SharedString::from(format!("act-open-{}", item.id)), 26.)
                                        .px(px(10.))
                                        .text_size(crate::ui::font(12.5))
                                        .aria_label(activity_label("Open chat", item))
                                        .child("Open chat")
                                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                            if this.app.read(cx).prefs_epoch != visit {
                                                return;
                                            }
                                            if !read {
                                                this.app.update(cx, |s, cx| {
                                                    s.activity_op(serde_json::json!({"op": "read", "id": id_open}), cx)
                                                });
                                            }
                                            this.notices_open = false;
                                            this.open_activity_chat(&open_item, cx);
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(
                                ui::ghost(&t, SharedString::from(format!("act-tog-{}", item.id)), None, None)
                                    .h(crate::ui::font(26.))
                                    .px(px(10.))
                                    .text_size(crate::ui::font(12.5))
                                    .text_color(t.dim)
                                    .aria_label(activity_label(if read { "Mark unread" } else { "Mark read" }, item))
                                    .child(if read { "Mark unread" } else { "Mark read" })
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        if this.app.read(cx).prefs_epoch != visit {
                                            return;
                                        }
                                        let op = if read { "unread" } else { "read" };
                                        this.app.update(cx, |s, cx| {
                                            s.activity_op(serde_json::json!({"op": op, "id": id}), cx)
                                        });
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

fn activity_label(action: &str, item: &sb_core::activity::ActivityItem) -> String {
    let title = item.title.trim();
    let title = if title.is_empty() { item.kind_label() } else { title };
    match item.label.as_deref().or(item.machine.as_deref()) {
        Some(place) => format!("{action}, {title} on {place}"),
        None => format!("{action}, {title}"),
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use sb_core::activity::{ActivityFeed, ActivityItem};

    #[gpui::test]
    fn activity_feed_counts_and_syncs_read_state(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |s, _| {
            s.snap.activity = ActivityFeed {
                unread: 1,
                keep_days: 14,
                items: vec![
                    ActivityItem {
                        id: "act-000000000001".into(),
                        kind: "ask".into(),
                        tone: "info".into(),
                        title: "Fix build".into(),
                        text: "Run tests?".into(),
                        machine: Some("studio".into()),
                        label: Some("Studio".into()),
                        sid: Some("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa".into()),
                        url: Some("/s/studio/aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa".into()),
                        at: Some(1790000000.0),
                        read: false,
                    },
                    ActivityItem {
                        id: "act-000000000002".into(),
                        kind: "sent".into(),
                        tone: "ok".into(),
                        title: "Audit API".into(),
                        text: "Sent task finished.".into(),
                        machine: Some("laptop".into()),
                        label: Some("Laptop".into()),
                        sid: Some("bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb".into()),
                        url: Some("/s/laptop/bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb".into()),
                        at: Some(1789999000.0),
                        read: true,
                    },
                ],
            };
        });
        assert_eq!(app.read_with(cx, |s, _| s.tray_count()), (2, 1));
        app.update(cx, |s, cx| s.activity_op(serde_json::json!({"op": "read", "id": "act-000000000001"}), cx));
        assert_eq!(app.read_with(cx, |s, _| s.tray_count()), (2, 0));
        assert_eq!(
            app.read_with(cx, |s, _| s.activity_sent.last().cloned()),
            Some(serde_json::json!({"op": "read", "id": "act-000000000001"}))
        );
        app.update(cx, |s, cx| s.activity_op(serde_json::json!({"op": "unread", "id": "act-000000000001"}), cx));
        assert_eq!(app.read_with(cx, |s, _| s.tray_count()), (2, 1));
        app.update(cx, |s, cx| s.activity_op(serde_json::json!({"op": "read_all"}), cx));
        assert_eq!(app.read_with(cx, |s, _| s.tray_count()), (2, 0));
        // Quiet: never creates local toasts
        assert!(app.read_with(cx, |s, _| s.toasts.is_empty()));
    }

    #[gpui::test]
    fn opening_sleeping_activity_item_opens_asleep_tab(cx: &mut TestAppContext) {
        let _app = cx.update(crate::state::init_for_test);
        cx.update(crate::term::bind_keys);
        let (v, cx) = cx.add_window_view(|window, cx| crate::view::BoardView::new(None, window, cx));
        let item = ActivityItem {
            id: "act-000000000009".into(),
            kind: "finished".into(),
            tone: "ok".into(),
            title: "Nightly check".into(),
            text: "Finished 2 days ago.".into(),
            machine: Some("studio".into()),
            label: Some("Studio".into()),
            sid: Some("cccccccc-cccc-cccc-cccc-cccccccccccc".into()),
            url: Some("/s/studio/cccccccc-cccc-cccc-cccc-cccccccccccc".into()),
            at: Some(1789900000.0),
            read: false,
        };
        assert_eq!(super::activity_label("Open chat", &item), "Open chat, Nightly check on Studio");
        assert_eq!(super::activity_label("Mark read", &item), "Mark read, Nightly check on Studio");
        // Chat is not in snap.sessions (it is asleep / aged off the live board).
        v.update(cx, |v, cx| v.open_activity_chat(&item, cx));
        cx.run_until_parked();
        v.read_with(cx, |v, cx| {
            assert_eq!(v.tabs.len(), 1);
            let tab = v.tabs[0].read(cx);
            assert_eq!(tab.key.as_deref(), Some("studio:cccccccc-cccc-cccc-cccc-cccccccccccc"));
            assert_eq!(tab.machine, "studio");
            assert_eq!(tab.sid.as_deref(), Some("cccccccc-cccc-cccc-cccc-cccccccccccc"));
            assert_eq!(tab.title, "Nightly check");
            assert!(tab.asleep.shown_page().is_some(), "sleeping activity item opens as an asleep page");
        });
        let mut other = item;
        other.machine = Some("work".into());
        other.label = Some("Work".into());
        other.url = None;
        for _ in 0..2 {
            v.update(cx, |v, cx| v.open_activity_chat(&other, cx));
            cx.run_until_parked();
        }
        v.read_with(cx, |v, cx| {
            assert_eq!(v.tabs.len(), 2);
            for machine in ["studio", "work"] {
                assert!(v.tabs.iter().any(|tab| tab.read(cx).machine == machine));
            }
        });
    }
}
