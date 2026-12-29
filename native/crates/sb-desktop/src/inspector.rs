//! The inspector: one chat in full, what you can do with it and its numbers. Docked beside the board on wide windows
//! (its width set by a drag handle and saved), floating on narrow ones, and on the right of the Archive sheet.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px, relative,
};
use sb_core::actions::{self as acts, Action, ActionId, Pick};
use sb_core::api::ApiThreadChat;
use sb_core::live::{Live, LiveKind};
use sb_core::names::{self, TagKind};
use sb_core::{Replaced, Session, TextRun, fmt};

use crate::place::Place;
use crate::theme::Theme;
use crate::theme::{NUM, UI};
use crate::ui;
use crate::view::{BoardView, Ctx};

/// How high a line of the chat's name is.
const TITLE: f32 = 23.4;

/// The state in a few words, at the top of the sheet: the shared live words (sb_core::live), with the wait in days.
/// A chat that is not running reads as the quiet chat it is.
fn state_text(s: &Session, l: &Live, now: f64) -> String {
    if let Some(a) = &l.stale {
        return format!("{}, {a}", l.word);
    }
    let head: String = match l.kind {
        LiveKind::Held => "Message on hold".into(),
        // What it needs is in the card under the title, in full: the head only says how long it has waited.
        LiveKind::Parked => {
            let d = s.wait_days(now);
            format!("Waiting {d} {}", if d == 1 { "day" } else { "days" })
        }
        LiveKind::Wait => format!("Needs you, waiting {}", fmt::mins((now - s.waits_since()).max(60.) as u64)),
        LiveKind::Run => sb_core::chat_states::RUN.into(),
        LiveKind::Warm => format!("Warm, {} left", sb_core::live::clock(l.left)),
        LiveKind::Cold => format!("Cold, {} to re-read", s.ctx_label()),
        LiveKind::Stall | LiveKind::Idle => l.text(),
    };
    // Needing you (or on hold, parked, stalled) never hides the cache: "Needs you, waiting 14m · Warm 4:12".
    match (&l.cache, l.kind) {
        (Some(c), LiveKind::Held | LiveKind::Wait | LiveKind::Parked | LiveKind::Stall) => {
            format!("{head} · {}", c.text())
        }
        _ => head,
    }
}

/// The label over what a chat was doing when it last ran. It names no stop: the chat comes back when used.
const LEFT_OFF: &str = "Where it left off";

/// The label over a command a chat had left running when it last ran (a dev server, say). It names no stop either.
const LEFT_RUNNING: &str = "It left this running";

/// The inspector's one quiet line under the state sentence: (its label, its text, whether the text is a command
/// and reads in the code face). A chat that is not running and was in the middle of something says what, under
/// "Where it left off", or shows the command it had left running; a running chat whose scheduled-task check found
/// something for the person says so under "Check". None for every other chat.
fn quiet_note(s: &Session) -> Option<(&'static str, String, bool)> {
    if let Some(text) = s.left_off() {
        let command = s.stop_note.as_ref().is_some_and(|n| n.kind == "command");
        return Some((if command { LEFT_RUNNING } else { LEFT_OFF }, text.to_string(), command));
    }
    if let Some(text) = s.check_line() {
        return Some(("Check", text.to_string(), false));
    }
    s.status_note_line().map(|text| ("Status", text.to_string(), false))
}

fn show_state_sentence(kind: LiveKind, offline: bool, stale: bool) -> bool {
    !offline && (kind != LiveKind::Run || stale)
}

#[test]
fn the_action_card_explains_offline_and_working_chats_once() {
    assert!(!show_state_sentence(LiveKind::Run, false, false));
    assert!(show_state_sentence(LiveKind::Run, false, true));
    assert!(!show_state_sentence(LiveKind::Idle, true, false));
    assert!(show_state_sentence(LiveKind::Wait, false, false));
}

/// One plain sentence about where it stands.
fn state_sentence(s: &Session, l: &Live, now: f64) -> String {
    // What the answer costs once the cache is cold.
    let costs = if s.asked_cold(now) && s.ctx > 0 {
        format!(" Its cache has gone cold, so your answer re-reads {}.", s.ctx_label())
    } else {
        String::new()
    };
    let said = match l.kind {
        LiveKind::Held => format!(
            "Your message is on hold. The chat went cold at {}, so sending it now would re-read all of it.",
            s.ctx_label()
        ),
        LiveKind::Parked => format!(
            "Waiting for your answer since {}. After a day it leaves Needs you, and you can still answer it.{costs}",
            fmt::when(s.active, now)
        ),
        LiveKind::Wait if s.works_on() => {
            format!("Working, and waiting for your answer since {}.", fmt::when(s.waits_since(), now))
        }
        LiveKind::Wait => format!("Waiting for your answer since {}.{costs}", fmt::when(s.waits_since(), now)),
        LiveKind::Run => "Working right now.".into(),
        LiveKind::Stall => format!(
            "It has been silent for {} and never finished its turn. It might be stuck on one step.",
            fmt::sago(s.active, now)
        ),
        LiveKind::Warm => format!("Warm for {} more. Replies stay cheap until then.", fmt::mins(l.left)),
        LiveKind::Cold if s.cache_until > 0.0 => {
            // the header already says cold and what the next message re-reads: only when it went cold is new
            format!("Cold since {}.", fmt::when(s.cache_until, now))
        }
        LiveKind::Cold => format!("Last used {}.", fmt::when(s.active, now)),
        LiveKind::Idle if s.ctx > 0 && s.is_claude() => {
            format!("Quiet since {}. Not sure yet if its cache is still warm.", fmt::when(s.active, now))
        }
        LiveKind::Idle => format!("Quiet since {}.", fmt::when(s.active, now)),
    };
    match &l.stale {
        Some(a) => format!("{said} This is {a}: {} hasn't reported since.", s.machine_label),
        None => said,
    }
}

/// Attach tool: the chat it is for, what is checked, whether a running chat's restart was asked about, and the
/// command to run when the chat lives in a terminal Switchboard cannot restart (its relaunch need "terminal").
pub struct ToolsPick {
    pub key: String,
    pub sel: Vec<String>,
    pub confirm: bool,
    pub cmd: Option<(String, String)>,
}

pub struct InsOpts {
    /// A close button (not in the Archive sheet, where the list owns the selection).
    pub close: bool,
    /// The corner radius the body paints with: the floating sheet's, or 0 where it fills a square panel.
    pub radius: f32,
    /// In its own window (detached.rs): the head offers Dock instead of Pop out.
    pub detached: bool,
}

fn history_action(link: bool, on_list: bool) -> Option<(&'static str, &'static str)> {
    if link {
        Some(("Open", "out"))
    } else if on_list {
        Some(("View", "chev"))
    } else {
        None
    }
}

#[test]
fn only_reachable_history_rows_offer_an_action() {
    assert_eq!(history_action(false, false), None);
    assert_eq!(history_action(false, true), Some(("View", "chev")));
    assert_eq!(history_action(true, true), Some(("Open", "out")));
}

fn cache_fact(live: &Live) -> String {
    match live.cache.as_ref().map(|tag| tag.kind) {
        Some(LiveKind::Warm) if live.left > 0 => format!("Warm, {} left", fmt::clock(live.left)),
        Some(LiveKind::Warm) => "Warm".into(),
        Some(LiveKind::Cold) => "Cold".into(),
        _ => "Unknown".into(),
    }
}

#[test]
fn an_unknown_cache_is_not_cold_in_details() {
    let now = 1800000000.;
    let raw = serde_json::json!({"machines": [{"name": "test", "online": true, "sessions": [
        {"sid":"one", "ctx":1000, "cache":"unknown", "activity":"quiet", "active":now}
    ]}]});
    let snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), now);
    let chat = snap.session("test:one").unwrap();
    assert_eq!(cache_fact(&sb_core::live::live(chat, now, true, None)), "Unknown");
}

fn safe_saved(
    st: &mut crate::state::AppState,
    result: Result<(), sb_core::CoreError>,
    cx: &mut Context<crate::state::AppState>,
) {
    if let Err(e) = result {
        st.toast("Couldn't confirm the Safe to repeat change", Some(e.to_string()), true, cx);
    }
    st.refresh_in(std::time::Duration::from_millis(200), cx);
}

#[cfg(test)]
#[gpui::test]
fn a_lost_safe_to_repeat_reply_is_visible(cx: &mut gpui::TestAppContext) {
    let app = cx.update(crate::state::init_for_test);
    app.update(cx, |st, cx| {
        safe_saved(st, Err(sb_core::CoreError::Unreachable), cx);
        assert!(st.toasts.iter().any(|t| t.bad && t.title.contains("Safe to repeat")));
    });
}

fn keycap(k: &str) -> Option<&'static str> {
    match k {
        "Enter" => Some("↵"),
        "F" => Some("F"),
        "R" => Some("R"),
        "C" => Some("C"),
        _ => None,
    }
}

impl BoardView {
    /// The inspector body for `key` (a current chat or a replaced one). Fills its parent.
    pub fn inspector(&self, c: &Ctx, key: &str, o: InsOpts) -> AnyElement {
        let t = c.t;
        let body = if let Some(s) = c.app.snap.session(key) {
            self.ins_session(c, s, &o)
        } else if let Some(r) = c.app.snap.replaced_row(key) {
            self.ins_replaced(c, r, &o)
        } else {
            return div().size_full().bg(t.panel).into_any_element();
        };
        // GPUI clips children to a rectangle, so the body takes the sheet's own radius (less its 1 px border) to keep
        // all four corners round.
        div().size_full().min_h_0().flex().flex_col().bg(t.panel).rounded(px(o.radius)).child(body).into_any_element()
    }

    /// The floating panel's content (view.rs sizes the panel and draws the handle on its left edge).
    pub fn inspector_panel(&self, c: &Ctx, key: &str) -> AnyElement {
        self.inspector(c, key, InsOpts { close: true, radius: ui::R_SHEET - 1., detached: false })
    }

    /// `star`: the chat's key and whether it is starred (a replaced, older chat has no star button).
    fn ins_head(&self, c: &Ctx, state: AnyElement, star: Option<(String, bool)>, o: &InsOpts) -> impl IntoElement {
        let t = c.t;
        let cx = c.cx;
        // Rename: a pencil before the star, for a current chat on a machine that can keep a name (rename.rs). Not in
        // the popped-out window: the name field lives in the board's window.
        let rename_btn =
            star.as_ref().filter(|(key, _)| !o.detached && c.app.snap.can_rename_key(key)).map(|(key, _)| {
                let key = key.clone();
                let on = self.renaming(&key, crate::rename::EditAt::Details);
                ui::icon_btn(&t, "ins-rename", "pencil", 26.)
                    .aria_label(if on { "Cancel rename" } else { "Rename chat" })
                    .flex_none()
                    .when(on, |d| d.bg(t.press))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        if this.renaming(&key, crate::rename::EditAt::Details) {
                            this.cancel_chat_name(cx);
                        } else {
                            this.rename_chat(key.clone(), window, cx);
                        }
                    }))
            });
        let star_btn = star.map(|(key, on)| {
            let (hover, press) = (t.hover, t.press);
            ui::focusable_flat(div().id("ins-star"), &t)
                .role(gpui::Role::Button)
                .aria_label(if on { "Unstar chat" } else { "Star chat" })
                .flex_none()
                .size(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(ui::R_ITEM))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(press))
                .child(ui::icon(if on { "star-on" } else { "star" }, 14., if on { t.cold } else { t.dim }))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let key = key.clone();
                    this.app.update(cx, |s, cx| s.star(&key, !on, cx));
                }))
        });
        div()
            .flex_none()
            .h(ui::font(48.))
            .pl(px(20.))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap(px(4.))
            // A long state line (a chat's need) ends in an ellipsis; the buttons on the right always stay.
            .child(div().flex_1().min_w_0().overflow_hidden().child(state))
            .children(rename_btn)
            .children(star_btn)
            // Pop out: the details move to their own window and keep following what is clicked; Dock brings them back.
            .when(o.close && !o.detached, |d| {
                d.child(
                    ui::icon_btn(&t, "ins-popout", "popout", 26.)
                        .aria_label("Open details in a window")
                        .flex_none()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.pop_out(cx))),
                )
            })
            .when(o.detached, |d| {
                d.child(
                    ui::icon_btn(&t, "ins-dock", "sidebar", 26.)
                        .aria_label("Dock details")
                        .flex_none()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dock(cx))),
                )
            })
            .when(o.close && !o.detached, |d| {
                d.child(
                    ui::icon_btn(&t, "ins-close", "x", 26.)
                        .aria_label("Close details")
                        .flex_none()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.select(None, cx))),
                )
            })
    }

    fn ins_title(
        &self,
        c: &Ctx,
        mark: AnyElement,
        topic: &str,
        tag: Option<(&String, Option<TagKind>)>,
    ) -> impl IntoElement {
        let t = c.t;
        // The title wraps; the icon and the tag sit on its first line.
        div()
            .flex()
            .items_start()
            .gap(px(8.))
            .child(mark)
            .child(
                div()
                    .min_w_0()
                    .flex_shrink(1.)
                    .text_size(crate::ui::font(18.))
                    .line_height(crate::ui::font(TITLE))
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.ink)
                    .child(topic.to_string()),
            )
            .when_some(tag, |d, (tg, kind)| d.child(ui::name_tag(&t, tg, kind).mt(px(2.5))))
    }

    fn ins_sub(&self, c: &Ctx, machine: &str, label: &str, folder: &str, active: f64) -> impl IntoElement {
        let t = c.t;
        let offline = c.app.snap.machine(machine).map(|m| m.is_offline()).unwrap_or(false);
        let label = c.app.snap.label_of(machine).unwrap_or_else(|| label.to_string());
        let label = if offline { format!("{label} (offline)") } else { label };
        let ago = fmt::ago(active, c.now);
        div().mt(px(6.)).text_size(crate::ui::font(12.)).line_height(relative(1.5)).child(ui::mixed(&[
            (&label, UI, t.dim),
            (" / ", UI, t.faint),
            (folder, NUM, t.ink2),
            (" / ", UI, t.faint),
            (&ago, UI, t.dim),
        ]))
    }

    fn ins_session(&self, c: &Ctx, s: &Session, o: &InsOpts) -> AnyElement {
        let t = c.t;
        let now = c.now;
        // The one live mapping, the same words and colors as the card and a terminal's strip.
        let live = c.app.live_of(s, now, None);
        let lc = crate::chrome::live_color(&t, &live);
        let state = div()
            .flex()
            .items_center()
            .min_w_0()
            .gap(px(8.))
            .child(crate::chrome::live_dot(&t, &live, SharedString::from(format!("ins-live-{}", s.key)), 8.))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::ui::font(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(lc)
                    .child(state_text(s, &live, now)),
            )
            .when_some(live.expensive.clone(), |d, e| d.child(crate::chrome::cost_badge(&t, &e, live.stale.is_some())))
            .into_any_element();
        let acts = acts::for_session(s, &c.app.snap, now);
        // The choice and the rows below cover these; the rest stay in a short list.
        let covered = [
            ActionId::Terminal,
            ActionId::ResumeOpen,
            ActionId::Fresh,
            ActionId::Resume,
            ActionId::Continue,
            ActionId::Handoff,
            ActionId::Fork,
            ActionId::Stop,
        ];
        // Rename is the pencil by the star (in the popped-out window, a row here).
        let rest: Vec<Action> = acts
            .iter()
            .filter(|a| !covered.contains(&a.id) && !(a.id == ActionId::Rename && !o.detached))
            .cloned()
            .map(|mut a| {
                a.primary = false;
                a
            })
            .collect();
        let kept = s.keep && s.alive;
        let offline = c.app.snap.machine(&s.machine).is_some_and(|m| m.is_offline());

        let body = div()
            .id(SharedString::from(format!("ins-body-{}", s.key)))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.ins_scroll)
            .pt(px(4.))
            .px(px(20.))
            .pb(px(24.))
            .child(if self.renaming(&s.key, crate::rename::EditAt::Details) && !o.detached {
                self.rename_details(c)
            } else {
                // a double-click on the name renames it, as on a terminal tab
                let k = s.key.clone();
                let can = !o.detached && c.app.snap.can_rename_key(&s.key);
                let runs = c.app.runs(s);
                // (the line below names the agent in words)
                let mark = if s.is_acp() {
                    crate::acct_ui::chat_mark(&t, runs, TITLE).into_any_element()
                } else {
                    crate::acct_ui::said_mark(&t, runs, TITLE).into_any_element()
                };
                div()
                    .id("ins-title")
                    .child(self.ins_title(
                        c,
                        mark,
                        &s.topic,
                        s.tag.as_ref().filter(|_| !s.is_sent()).map(|g| (g, s.tag_kind)),
                    ))
                    .when(can, |d| {
                        d.on_click(c.cx.listener(move |this, ev: &ClickEvent, window, cx| {
                            if ev.click_count() >= 2 {
                                this.rename_chat(k.clone(), window, cx);
                            }
                        }))
                    })
                    .into_any_element()
            })
            .child(
                div()
                    .mt(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(crate::ui::font(12.5))
                    .text_color(t.dim)
                    .children(s.acp().map(|a| div().flex_none().mr(px(6.)).child(a.name())))
                    .child(ui::icon("folder", 13., t.faint).flex_none())
                    .child(
                        ui::wrap(if sb_core::board::hide_computers(&c.app.snap) {
                            s.folder.clone()
                        } else {
                            format!("{}, {}", s.machine_label, s.folder)
                        })
                        .flex_1(),
                    ),
            )
            .children(self.parent_link(c, s))
            .children(self.subs_link(c, s))
            // A task a chat sent: its mark and who sent it (click to go there). On the sender: its tasks out.
            .when_some(s.sent.as_ref(), |d, x| {
                let ink = t.ink;
                let fk = x.from_key().filter(|k| c.app.snap.session(k).is_some());
                d.child(
                    div().mt(px(8.)).flex().items_center().gap(px(8.)).child(ui::sent_mark(&t)).child(
                        div()
                            .id("ins-sent-from")
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::ui::font(12.5))
                            .text_color(t.dim)
                            .child(ui::line(x.from_line()))
                            .when_some(fk, |d, fk| {
                                d.cursor_pointer().hover(move |st| st.text_color(ink)).on_click(
                                    c.cx.listener(move |this, _: &ClickEvent, _, cx| this.select(Some(fk.clone()), cx)),
                                )
                            }),
                    ),
                )
            })
            .when_some(c.app.snap.sent_out_line(&s.key, now), |d, line| {
                d.child(
                    div()
                        .mt(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(crate::ui::font(12.5))
                        .text_color(t.dim)
                        .child(ui::icon("for", 12., t.faint))
                        .child(ui::wrap(line).flex_1()),
                )
            })
            // A waiting chat's "Needs you" card, the only place with the full controls (askcard.rs).
            .children(self.request_card(c, s, offline))
            .children(self.ask_card(c, s, offline))
            .children(crate::startask::start_card(&t, &self.app, c.app, s, crate::startask::At::Details))
            .children((!s.sub_declines.is_empty()).then(|| {
                let mut rows = div()
                    .mt(px(8.))
                    .p(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(t.line)
                    .bg(t.bg2)
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(crate::ui::font(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink)
                            .child("Blocked sub-chats"),
                    );
                for (i, d) in s.sub_declines.iter().enumerate() {
                    let (machine, sid, did) = (s.machine.clone(), s.sid.clone(), d.id.clone());
                    let label =
                        if d.line.is_empty() { format!("Blocked {} sub-chats", d.agent) } else { d.line.clone() };
                    rows = rows.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(ui::wrap(label).flex_1().text_size(crate::ui::font(12.)).text_color(t.dim))
                            .child(
                                ui::line_btn(&t, SharedString::from(format!("sub-undec-{i}")), 24.)
                                    .px(px(8.))
                                    .text_size(crate::ui::font(11.5))
                                    .aria_label("Take back")
                                    .child("Take back")
                                    .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        let core = this.app.read(cx).core.clone();
                                        let (m, s, id) = (machine.clone(), sid.clone(), did.clone());
                                        cx.spawn(async move |this, cx| {
                                            let res = cx
                                                .background_executor()
                                                .spawn(async move { core.clear_sub_decline(&m, &s, &id) })
                                                .await;
                                            let _ = this.update(cx, |v, cx| {
                                                v.app.update(cx, |st, cx| {
                                                    if let Err(e) = res {
                                                        st.toast("Couldn't take back", Some(e.to_string()), true, cx);
                                                    } else {
                                                        st.refresh_in(std::time::Duration::from_millis(100), cx);
                                                    }
                                                });
                                            });
                                        })
                                        .detach();
                                    })),
                            ),
                    );
                }
                rows.into_any_element()
            }))
            .children(crate::waiting::limit_card(&t, &self.app, c.app, s, crate::waiting::At::Details))
            .children(s.handover_login_failed.as_ref().map(|old_key| {
                let target = old_key.clone();
                div()
                    .mt(px(8.))
                    .p(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(t.bad)
                    .bg(t.bg2)
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(crate::ui::font(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.ink)
                            .child("Couldn't sign in after the switch"),
                    )
                    .child(
                        ui::wrap("Open the original chat to continue there.")
                            .text_size(crate::ui::font(12.))
                            .text_color(t.ink2),
                    )
                    .child(
                        div().flex().child(
                            ui::line_btn(&t, SharedString::from(format!("handover-orig-{}", s.sid)), 26.)
                                .px(px(10.))
                                .text_size(crate::ui::font(12.))
                                .aria_label("Open original chat")
                                .child("Open original chat")
                                .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.app.update(cx, |app, cx| {
                                        cx.emit(crate::chatpage::open_original(&app.snap, &target));
                                    });
                                })),
                        ),
                    )
            }))
            // The action card already explains offline and active chats. Keep stale warnings.
            .when(show_state_sentence(live.kind, offline, live.stale.is_some()), |d| {
                d.child(
                    ui::wrap(state_sentence(s, &live, now))
                        .mt(px(8.))
                        .text_size(crate::ui::font(13.))
                        .line_height(relative(1.5))
                        .text_color(t.ink2),
                )
            })
            // What it was at when Switchboard stopped it in the middle of something, and what its daily look at a
            // scheduled task found: one quiet line each, never a badge.
            .children(quiet_note(s).map(|(label, text, command)| {
                // set off by a rule at its left, so the label and its text read as one note and not as two more
                // lines of the paragraph above
                div()
                    .mt(px(10.))
                    .pl(px(10.))
                    .border_l_2()
                    .border_color(t.rule)
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(crate::ui::font(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.dim)
                            .child(label),
                    )
                    .when(!text.is_empty(), |d| {
                        d.child(if command {
                            ui::wrap(text)
                                .font_family(crate::theme::NUM)
                                .text_size(crate::ui::font(12.))
                                .text_color(t.ink2)
                        } else {
                            ui::wrap(text)
                                .text_size(crate::ui::font(13.))
                                .line_height(relative(1.45))
                                .text_color(t.ink2)
                        })
                    })
            }))
            .when(kept, |d| d.child(div().mt(px(8.)).flex().child(ui::note_tag(&t, "pin", "Kept running"))))
            .child(self.ins_choice(c, s, offline))
            .child(self.ins_places(c, s, offline))
            .child(self.ins_facts(c, s, &live))
            .children(self.ins_project_notes(c, s))
            .when(!s.is_acp(), |d| d.child(self.ins_flags(c, s)))
            // (tools, Chrome and computer use are Claude Code's)
            .children(self.ins_tools(c, s).filter(|_| s.is_claude()))
            .children(self.ins_chrome(c, s).filter(|_| s.is_claude()))
            .when(s.is_claude(), |d| d.child(self.ins_computer(c, s)))
            .children(self.ins_failover(c, s))
            .child(self.ins_more(c, s, offline))
            .when(!rest.is_empty(), |d| d.child(self.ins_actions(c, &s.key, &rest)))
            .children(self.ins_history(c, s));
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.ins_head(c, state, Some((s.key.clone(), s.star)), o))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .flex()
                    .flex_col()
                    .child(body)
                    .child(ui::scrollbar(&self.ins_scroll)),
            )
            .into_any_element()
    }

    /// Resume or Start fresh: what each does and costs, in plain words, and which one is better now and why.
    fn ins_choice(&self, c: &Ctx, s: &Session, offline: bool) -> AnyElement {
        let t = c.t;
        let cx = c.cx;
        let now = c.now;
        let wrap = |d: gpui::Div| {
            div().mt(px(16.)).p(px(14.)).rounded(px(ui::R_CARD)).bg(t.bg).border_1().border_color(t.line).child(d)
        };
        if s.is_acp() {
            // One way on: its page. Offline too, where it says why nothing can be sent.
            let k = s.key.clone();
            let why = if offline {
                sb_core::talk::computer_away(&s.machine_label)
            } else {
                s.explain(now).iter().map(|r| r.text.as_str()).collect::<String>()
            };
            return wrap(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(ui::wrap(why).text_size(crate::ui::font(13.)).line_height(relative(1.45)).text_color(t.ink2))
                    .child(
                        div().flex().child(
                            ui::primary_btn(&t, "ch-chat", 34.)
                                .px(px(14.))
                                .aria_label("Open chat")
                                .child("Open chat")
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.open_terminal(k.clone(), false, cx)
                                })),
                        ),
                    ),
            )
            .into_any_element();
        }
        if offline {
            return wrap(
                div().child(
                    ui::wrap(format!(
                        "{} is offline. Reconnect it to see how you can continue this chat.",
                        s.machine_label
                    ))
                    .text_size(crate::ui::font(13.))
                    .text_color(t.dim),
                ),
            )
            .into_any_element();
        }
        let g = acts::suggest(s, now);
        let key = s.key.clone();
        let Some(pick) = g.pick else {
            let k = key.clone();
            return wrap(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        ui::wrap(g.why.clone())
                            .text_size(crate::ui::font(13.))
                            .line_height(relative(1.45))
                            .text_color(t.ink2),
                    )
                    .child(
                        div().flex().child(
                            ui::primary_btn(&t, "ch-term", 34.)
                                .px(px(14.))
                                .child(ui::icon("term", 15., t.on_accent))
                                .aria_label("Open terminal")
                                .child("Open terminal")
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.open_terminal(k.clone(), false, cx)
                                })),
                        ),
                    ),
            )
            .into_any_element();
        };
        let left = s.cache_left(now);
        // Both choices from the agent's cost model, for the cache as it is this second. An older agent sends none:
        // then the words only say what resuming re-reads, and no number is made up for Start fresh.
        let cost = s.cost.as_ref();
        let warm = left > 0;
        let (r_up, f_up) = match cost {
            Some(c) => ((if warm { c.resume.warm } else { c.resume.cold }) as f32, c.fresh.total as f32),
            None => (if warm { 0.0 } else { s.ctx as f32 }, 0.0),
        };
        let scale = r_up.max(f_up).max(1.0);
        let r_w = (r_up / scale).clamp(0.03, 1.);
        let f_w = (f_up / scale).clamp(0.03, 1.);
        let k = |n: f64| fmt::k(n.max(0.0).round() as u64);
        let unknown = s.ctx > 0 && s.cache_now(now) == sb_core::model::Cache::Unknown;
        let resume_cost = match cost {
            _ if unknown => format!("If the cache is cold, resuming re-reads {}.", s.ctx_label()),
            Some(c) if warm => format!(
                "About {} up front, because the cache is warm. Then about {} each reply.",
                k(c.resume.warm),
                k(c.resume.each)
            ),
            Some(c) => format!(
                "About {} up front, since the cache is cold and all {} gets read again. Then about {} each reply.",
                k(c.resume.cold),
                s.ctx_label(),
                k(c.resume.each)
            ),
            None => g.resume_cost.clone(),
        };
        let fresh_cost = match cost {
            Some(c) if c.summary_ready => format!(
                "About {} up front: the summary is already written, and the new chat reads {}. Then about {} each reply.",
                k(c.fresh.total),
                k(c.fresh.first),
                k(c.fresh.each)
            ),
            Some(c) => format!(
                "About {} up front: writing the summary {} + the new chat {}. Then about {} each reply.",
                k(c.fresh.total),
                k(c.fresh.summary),
                k(c.fresh.first),
                k(c.fresh.each)
            ),
            None => "Writing the summary reads the chat once, then the new chat starts small.".into(),
        };
        let fresh_what = if s.handoff_fresh {
            "Opens a new chat from the summary already written. This one stays in your history."
        } else {
            "Writes a summary when you pick it (about a minute), then opens a new chat that starts from it. This one stays in your history."
        };
        // A waiting chat is answered in its card above, so this only opens the terminal. A sleeping one opens to read,
        // and asks there whether to start.
        let resume_label = if s.held {
            "Send anyway"
        } else if s.alive {
            "Open terminal"
        } else {
            "Open chat"
        };
        let resume_id = if s.held {
            ActionId::Pass
        } else if s.alive && s.background() {
            ActionId::Terminal
        } else if s.alive {
            ActionId::Open
        } else {
            ActionId::ResumeOpen
        };
        // One card per choice, stacked: at the sheet's 400 to 452 px two cards side by side squeeze their words, so
        // they never sit side by side here. Each card owns its badge, meter and button, all inside its own padding.
        let away = c.app.away().is_some();
        let codex = s.is_codex();
        let opt = |id: &'static str,
                   k: Pick,
                   ic: &'static str,
                   h: &'static str,
                   what: String,
                   cost: String,
                   w: f32,
                   btn: &'static str,
                   act: ActionId| {
            // (the home computer is away: Start fresh needs it, so that card is drawn off and is not the pick)
            let off = away && !acts::works_away(act);
            let sug = pick == k && !off;
            let key = key.clone();
            let bar_c = if k == Pick::Fresh { t.accent } else { t.run };
            div()
                .w_full()
                .min_w_0()
                .p(px(ui::PAD_CARD))
                .rounded(px(ui::R_CARD))
                .bg(t.panel)
                .flex()
                .flex_col()
                .gap(px(8.))
                .shadow(vec![Theme::ring(if sug { t.accent } else { t.line })])
                .when(off, |d| d.opacity(ui::OFF))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .child(ui::icon(ic, 15., if sug { t.accent } else { t.dim }))
                        .child(
                            ui::wrap(h)
                                .flex_1()
                                .text_size(crate::ui::font(13.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(t.ink),
                        )
                        .when(sug, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .px(px(7.))
                                    .h(crate::ui::font(18.))
                                    .flex()
                                    .items_center()
                                    .rounded_full()
                                    .bg(t.accent)
                                    .text_size(crate::ui::font(10.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.on_accent)
                                    .child("Suggested"),
                            )
                        }),
                )
                .child(ui::wrap(what).text_size(crate::ui::font(12.5)).line_height(relative(1.45)).text_color(t.dim))
                // (Codex chats have no cost model here: what the next message re-reads, and no meter to compare)
                .when(codex, |d| {
                    d.child(
                        ui::wrap(cost.clone())
                            .text_size(crate::ui::font(12.))
                            .line_height(relative(1.45))
                            .text_color(t.ink2),
                    )
                })
                .when(!codex, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.))
                            .child(
                                div()
                                    .h(px(4.))
                                    .rounded_full()
                                    .bg(t.track)
                                    .overflow_hidden()
                                    .child(div().h_full().w(relative(w)).rounded_full().bg(bar_c)),
                            )
                            .child(
                                ui::wrap(cost)
                                    .text_size(crate::ui::font(12.))
                                    .line_height(relative(1.45))
                                    .text_color(t.ink2),
                            ),
                    )
                })
                .child({
                    let b = if sug { ui::primary_btn(&t, id, 32.) } else { ui::line_btn(&t, id, 32.) };
                    b.justify_center()
                        .text_size(crate::ui::font(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(ui::icon(ic, 14., if sug { t.on_accent } else { t.dim }))
                        .child(btn)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if off && this.app.update(cx, |s, cx| s.needs_home(cx)) {
                                return;
                            }
                            if act == ActionId::Fresh {
                                // The choice already said what it does and costs: no second ask.
                                let k = key.clone();
                                this.app.update(cx, |s, cx| s.act(ActionId::Fresh, &k, cx));
                                cx.notify();
                            } else {
                                this.run_action(act, key.clone(), cx);
                            }
                        }))
                })
        };
        let head = format!("{} is the better pick now.", if pick == Pick::Fresh { "Start fresh" } else { "Resume" });
        let (head, why) = if away && pick == Pick::Fresh {
            (
                "Start fresh needs the home computer.".to_string(),
                "It's away, so Resume is what works right now.".to_string(),
            )
        } else {
            (head, if unknown { "The estimate assumes a cold cache.".into() } else { g.why.clone() })
        };
        let how = g.how.clone();
        let how_open = self.how_open;
        div()
            .mt(px(16.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div().min_w_0().text_size(crate::ui::font(13.)).line_height(relative(1.45)).text_color(t.ink2).child(
                    ui::runs_text(
                        &[TextRun { text: head, bold: true }, TextRun { text: format!(" {why}"), bold: false }],
                        t.ink,
                    ),
                ),
            )
            .child(opt(
                "ch-resume",
                Pick::Resume,
                "resume",
                "Resume this chat",
                format!(
                    "Opens the same chat. {} still has everything said so far.",
                    if codex { "Codex" } else { "Claude" }
                ),
                resume_cost,
                r_w,
                resume_label,
                resume_id,
            ))
            .when(!codex, |d| {
                d.child(opt(
                    "ch-fresh",
                    Pick::Fresh,
                    "fresh",
                    "Start fresh",
                    fresh_what.into(),
                    fresh_cost,
                    f_w,
                    "Start fresh",
                    ActionId::Fresh,
                ))
            })
            .children(how.map(|how| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        ui::focusable(div().id("ch-how"), &t)
                            .role(gpui::Role::Button)
                            .aria_label("How is this estimated?")
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .cursor_pointer()
                            .text_size(crate::ui::font(12.))
                            .text_color(t.dim)
                            .hover(|s| s.opacity(0.8))
                            .child(ui::icon(if how_open { "down" } else { "chev" }, 12., t.dim))
                            .child("How is this estimated?")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.how_open = !this.how_open;
                                cx.notify();
                            })),
                    )
                    .when(how_open, |d| {
                        d.child(
                            ui::wrap(how).text_size(crate::ui::font(12.)).line_height(relative(1.5)).text_color(t.dim),
                        )
                    })
            }))
            .when(!codex, |d| {
                d.child(
                    ui::wrap("Once the new chat is ready, Switchboard offers to open its terminal.")
                        .text_size(crate::ui::font(12.))
                        .text_color(t.faint),
                )
            })
            .into_any_element()
    }

    /// Where its terminal opens: a tab, a window of its own, or a floating sheet, with the shortcut for each.
    fn ins_places(&self, c: &Ctx, s: &Session, offline: bool) -> AnyElement {
        let t = c.t;
        let agy = s.is_acp();
        if offline || !(s.alive && s.background()) && s.alive && !agy {
            return div().into_any_element();
        }
        div()
            .mt(px(14.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .text_size(crate::ui::font(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.dim)
                    .child(if agy { "Open it" } else { "Open its terminal" }),
            )
            .child(div().w_full().min_w_0().flex().flex_wrap().gap(px(6.)).children(
                [Place::Tab, Place::Window, Place::Float].into_iter().map(|p| {
                    let k = s.key.clone();
                    let label = match p {
                        Place::Tab => "In a tab",
                        Place::Window => "In a window",
                        Place::Float => "As a sheet",
                    };
                    ui::line_btn(&t, SharedString::from(format!("ins-place-{p:?}")), 30.)
                        .flex_1()
                        .min_w(px(104.))
                        .px(px(8.))
                        .justify_center()
                        .text_size(crate::ui::font(12.5))
                        .child(ui::icon(p.icon(), 13., t.dim))
                        .child(label)
                        .tooltip(ui::tip_text(p.keys()))
                        .on_click(
                            c.cx.listener(move |this, _: &ClickEvent, _, cx| this.open_terminal_in(k.clone(), p, cx)),
                        )
                }),
            ))
            .into_any_element()
    }

    /// Context, cache, model, last active, machine and memory, two to a row.
    fn ins_facts(&self, c: &Ctx, s: &Session, live: &Live) -> AnyElement {
        let t = c.t;
        let now = c.now;
        let mb = c
            .app
            .snap
            .cleanup
            .as_ref()
            .and_then(|cl| cl.items.iter().find(|d| d.machine == s.machine && d.sid.as_deref() == Some(s.sid.as_str())))
            .and_then(|d| d.mb);
        let cell = |k: &str, v: AnyElement| {
            div()
                .flex_1()
                .min_w_0()
                .p(px(10.))
                .rounded(px(ui::R_CTRL))
                .bg(t.bg)
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(div().text_size(crate::ui::font(11.5)).text_color(t.faint).child(k.to_string()))
                .child(v)
        };
        let txt = |v: String| {
            div()
                .text_size(crate::ui::font(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.ink)
                .child(v)
                .into_any_element()
        };
        let frac = s.ctx_frac() as f32;
        let tone = if s.over() {
            t.bad
        } else if s.heavy() {
            t.cold
        } else {
            t.fill
        };
        let ctx = div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(
                div()
                    .text_size(crate::ui::font(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.ink)
                    .child(if s.ctx > 0 { s.ctx_of_limit() } else { "None yet".into() }),
            )
            .child(
                div()
                    .relative()
                    .h(px(4.))
                    .rounded_full()
                    .bg(t.track)
                    .child(div().absolute().left_0().top_0().h_full().w(relative(frac)).rounded_full().bg(tone))
                    .child(div().absolute().top(px(-2.)).h(px(8.)).w(px(2.)).left(relative(0.5)).bg(t.faint)),
            )
            .into_any_element();
        let single = sb_core::board::hide_computers(&c.app.snap);
        let machine = if c.app.snap.machine(&s.machine).is_some_and(|m| m.is_offline()) {
            format!("{} (offline)", s.machine_label)
        } else {
            s.machine_label.clone()
        };
        let mem = if !s.alive { "Not running".into() } else { mb.map(fmt::mem).unwrap_or_else(|| "Running".into()) };
        let row = |a: AnyElement, b: AnyElement| div().flex().gap(px(8.)).child(a).child(b);
        if let Some(agent) = s.acp() {
            // (Switchboard is told neither its model nor what it keeps ready)
            let last = cell("Last active", txt(fmt::when(s.active, now))).into_any_element();
            return div()
                .mt(px(16.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(row(cell("Context", ctx).into_any_element(), last))
                .child(if single {
                    cell("Agent", txt(agent.name().into())).into_any_element()
                } else {
                    row(
                        cell("Agent", txt(agent.name().into())).into_any_element(),
                        cell("Computer", txt(machine)).into_any_element(),
                    )
                    .into_any_element()
                })
                .into_any_element();
        }
        div()
            .mt(px(16.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(row(
                cell("Context", ctx).into_any_element(),
                cell("Cache", txt(cache_fact(live))).into_any_element(),
            ))
            .child(row(
                cell("Model", txt(if s.model.is_empty() { "Default".into() } else { s.model.clone() }))
                    .into_any_element(),
                cell("Last active", txt(fmt::when(s.active, now))).into_any_element(),
            ))
            .child(if single {
                cell("Memory", txt(mem)).into_any_element()
            } else {
                row(cell("Computer", txt(machine)).into_any_element(), cell("Memory", txt(mem)).into_any_element())
                    .into_any_element()
            })
            .into_any_element()
    }

    /// Its launch flags, and the way into the flags drawer.
    fn ins_flags(&self, c: &Ctx, s: &Session) -> AnyElement {
        let t = c.t;
        let k = s.key.clone();
        let chips = s.chips(true);
        div()
            .when(s.codex_tools_missing, |d| {
                d.child(ui::wrap("Switchboard tools are missing. Update Codex and reopen this chat.").text_color(t.bad))
            })
            .mt(px(16.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(crate::ui::font(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.dim)
                            .child("Flags"),
                    )
                    // Codex chats have no Claude Code flags to change
                    .when(s.is_claude() && c.app.snap.agent_has(s, "relaunch") != Some(false), |d| {
                        d.child(
                            ui::ghost(&t, "ins-flags", Some("Change"), Some("flag"))
                                .h(crate::ui::font(26.))
                                .px(px(8.))
                                .text_size(crate::ui::font(12.5))
                                .on_click(
                                    c.cx.listener(move |this, _: &ClickEvent, _, cx| this.open_flags(k.clone(), cx)),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(5.))
                    .child(ui::tag(&t, if s.model.is_empty() { "Default model" } else { &s.model }))
                    // (a Codex chat's model also comes as a flag: once is enough)
                    .children(
                        chips
                            .iter()
                            .filter(|ch| !(s.is_codex() && ch.long.eq_ignore_ascii_case(&s.model)))
                            .map(|ch| ui::tag(&t, &ch.long)),
                    ),
            )
            .when(
                s.is_codex()
                    && s.background()
                    && s.flags.perm.as_deref() != Some("bypassPermissions")
                    && !c.app.snap.master_jobs.iter().any(|j| j.master.matches(&s.key))
                    && c.app.snap.agent_has(s, "relaunch") != Some(false)
                    && c.app.snap.machine(&s.machine).is_some_and(|m| m.features.iter().any(|f| f == "codex_approval")),
                |d| {
                    let mut buttons = div().flex().flex_wrap().gap(px(6.));
                    for (mode, label) in [
                        ("default", "Ask first"),
                        ("dontAsk", "Skip actions needing approval"),
                        ("auto", "Codex reviews (workspace only)"),
                    ] {
                        let key = s.key.clone();
                        buttons = buttons.child(
                            ui::line_btn(&t, SharedString::from(format!("ins-approval-{mode}")), 28.)
                                .aria_label(format!("Restart Codex with approvals set to {label}"))
                                .px(px(8.))
                                .child(label)
                                .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    let body = serde_json::json!({"edit": {"perm": [mode]}});
                                    this.app.update(cx, |app, cx| app.relaunch(&key, body, Some("idle"), cx));
                                })),
                        );
                    }
                    d.child(ui::wrap("Restart after this reply with these approvals").text_size(ui::font(12.)))
                        .child(buttons)
                },
            )
            .into_any_element()
    }

    /// A running chat restarted to load its tools, but it lives in a terminal: show the command to run there.
    pub fn tools_need_terminal(&mut self, key: &str, cmd: String, err: String, cx: &mut gpui::Context<Self>) {
        if self.flags.as_ref().is_some_and(|d| d.key == key) {
            return;
        }
        self.tools_pick =
            Some(ToolsPick { key: key.to_string(), sel: Vec::new(), confirm: false, cmd: Some((cmd, err)) });
        cx.notify();
    }

    /// Computer use, one click: on a Mac it is turned on for the chat's folder and the chat relaunches (it waits for
    /// Per-chat "Safe to repeat" failover switch in chat details (#227), with the computer's own switch status.
    fn ins_failover(&self, c: &Ctx, s: &Session) -> Option<AnyElement> {
        if s.parent.is_some() {
            return None;
        }
        let has_snap = c.app.snap.machine(&s.machine).is_some_and(|m| m.features.iter().any(|f| f == "workspace_snap"));
        let machine_on = c.app.snap.failover.is_enabled(&s.machine);
        let safe = c.app.snap.failover.is_safe_to_repeat(&s.key);
        if !has_snap && !machine_on && !safe {
            return None;
        }
        let t = c.t;
        let machine = s.machine.clone();
        let machine_for_btn = s.machine.clone();
        let sid = s.sid.clone();
        let label = s.machine_label.clone();
        let saving = c.app.snap.failover.reply_saves.contains(&s.key);
        let save_target = (machine.clone(), sid.clone());
        let fork = c.app.snap.failover.forks.iter().find(|f| {
            (f.orig_machine == s.machine && f.orig_sid == s.sid) || (f.dst_machine == s.machine && f.dst_sid == s.sid)
        });
        let release_target = save_target.clone();
        let save_status = if c.app.snap.failover.large_saves.contains(&s.key) {
            "Changes or commit history are too large to save. The previous save is unchanged."
        } else if c.app.snap.failover.pending_saves.contains(&s.key) {
            "Latest save unconfirmed. Check the project."
        } else if c.app.snap.failover.checkpoint_for(&s.key).is_some() {
            "A saved copy is available."
        } else {
            "No confirmed save yet."
        };
        let next = !safe;
        let status = if machine_on {
            format!("Sleep handover on {label}: on.")
        } else {
            format!("Sleep handover on {label}: off.")
        };
        Some(
            div()
                .mt(px(16.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div().flex().justify_between().child("Save after replies").child(
                        ui::switch(&t, SharedString::from(format!("ins-save-{}", s.sid)), saving, false)
                            .aria_label("Save after replies")
                            .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                                let (m, id) = save_target.clone();
                                this.app.update(cx, |st, cx| {
                                    st.call(cx, move |core| core.failover_saves(&m, &id, !saving), |st, res, cx| {
                                        if let Err(e) = res {
                                            st.toast("Couldn’t confirm reply saves", Some(e.to_string()), true, cx);
                                        }
                                        st.refresh_in(std::time::Duration::from_millis(200), cx);
                                    });
                                });
                            })),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(crate::ui::font(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.dim)
                                .child("Safe to repeat"),
                        )
                        .child(
                            ui::switch(&t, SharedString::from(format!("ins-safe-{}", s.sid)), safe, false)
                                .aria_label("Safe to repeat")
                                .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    let (m, id) = (machine.clone(), sid.clone());
                                    this.app.update(cx, |st, cx| {
                                        st.call(cx, move |core| core.failover_mark_safe(&m, &id, next), safe_saved);
                                    });
                                })),
                        ),
                )
                .when_some(fork, |d, f| {
                    d.when(f.state != "resolved", |d| d.child(ui::wrap(f.warning.clone()).text_size(crate::ui::font(12.))))
                        .when(f.state == "resolved" && f.push_blocked_orig != f.push_blocked_dst, |d| {
                            let id = f.id.clone();
                            let (side, label) = if f.push_blocked_orig {
                                ("original", &f.orig_label)
                            } else {
                                ("moved", &f.dst_label)
                            };
                            d.child(ui::line_btn(&t, "ins-switch-push", 28.)
                                .aria_label(format!("Switch pushes to {label}"))
                                .child(format!("Switch pushes to {label}"))
                                .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    let id = id.clone();
                                    this.change_copy(format!("resolve:{id}"), cx, move |core| {
                                        core.failover_resolve_primary(&id, "keep_both", Some(side))
                                    });
                                })))
                        })
                        .child(ui::line_btn(&t, "ins-release", 28.).aria_label("Release push guard").child("Release push guard").on_click(
                            c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                                let (m, id) = release_target.clone();
                                this.app.update(cx, |st, cx| {
                                    st.call(cx, move |core| core.release_push_guard(&m, &id), |st, res, cx| {
                                        if let Err(e) = res {
                                            st.toast("Couldn’t confirm release", Some(e.to_string()), true, cx);
                                        } else {
                                            st.toast("Release requested", None, false, cx);
                                        }
                                    });
                                });
                            }),
                        ))
                })
                .when(saving, |d| d.child(ui::wrap(save_status).text_size(crate::ui::font(12.)).text_color(t.dim)))
                .child(
                    ui::wrap("Saving never pauses pushes. After a move, direct pushes can still go through until the original reconnects and its guard is active. A custom Git hook or outside deployment tool can bypass the pause.")
                        .text_size(crate::ui::font(12.))
                        .line_height(relative(1.45))
                        .text_color(t.faint),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(div().text_size(crate::ui::font(12.)).text_color(t.dim).child(status))
                        .child(
                            ui::ghost(
                                &t,
                                SharedString::from(format!("ins-fo-set-{}", s.sid)),
                                Some("Computer settings"),
                                None,
                            )
                            .h(crate::ui::font(24.))
                            .text_size(crate::ui::font(12.))
                            .on_click(move |_: &ClickEvent, _, cx| {
                                crate::settings::open_machine(machine_for_btn.clone(), cx);
                            }),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Claude to finish first, and a chat open in a terminal gets the command to run there). Elsewhere it says why not.
    fn ins_computer(&self, c: &Ctx, s: &Session) -> AnyElement {
        let t = c.t;
        let on = s.flags.computer;
        let why = crate::flagsui::computer_use_blocker(c.app.snap.machine(&s.machine));
        let working = c.app.busy.contains(&format!("{}:relaunch", s.key));
        let head = div()
            .text_size(crate::ui::font(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.dim)
            .child("Computer use");
        let line = |text: String| {
            ui::wrap(text).text_size(crate::ui::font(12.)).line_height(relative(1.45)).text_color(t.faint)
        };
        let card = div().mt(px(16.)).flex().flex_col().gap(px(8.)).child(head);
        if let Some(why) = why.filter(|_| !on) {
            return card.child(line(why)).into_any_element();
        }
        let k = s.key.clone();
        let btn = if on {
            ui::line_btn(&t, "ins-computer", 30.)
                .px(px(12.))
                .text_size(crate::ui::font(12.5))
                .child(ui::icon("desktop", 13., t.dim))
        } else {
            ui::primary_btn(&t, "ins-computer", 30.).px(px(12.)).text_size(crate::ui::font(12.5)).child(ui::icon(
                "desktop",
                13.,
                t.on_accent,
            ))
        }
        .child(if working {
            if on { "Turning off\u{2026}" } else { "Turning on\u{2026}" }
        } else if on {
            "Turn off"
        } else {
            "Turn on computer use"
        })
        .when(!working, |b| {
            b.on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                let edit = if on {
                    serde_json::json!({"edit": {"remove": ["computer"]}})
                } else {
                    serde_json::json!({"edit": {"computer": ["on"]}})
                };
                let k = k.clone();
                this.app.update(cx, |st, cx| st.relaunch(&k, edit, None, cx));
            }))
        });
        let m = c.app.snap.machine(&s.machine);
        let pc = m.is_some_and(|m| m.os.as_deref() == Some("windows"));
        let note = m.and_then(|m| m.computer_use.as_ref()).and_then(|cu| cu.note.clone());
        let what = if pc { "the PC's screen" } else { "the Mac's screen" };
        card.child(line(if on {
            format!("On for this chat's folder. Claude can see {what} and use its apps.")
                + if pc { "" } else { " It asks you first for each app." }
        } else if pc {
            format!(
                "Lets Claude see {what} and click and type in its apps, through Windows-MCP (set up the first time). \
                 The chat relaunches with it once Claude is free, and carries on where it was."
            )
        } else {
            format!(
                "Lets Claude see {what} and use its apps. The chat relaunches with it once Claude is free, and \
                 carries on where it was. The first time, macOS asks that Mac to allow Accessibility and Screen \
                 Recording."
            )
        }))
        .children(
            note.map(|n| ui::wrap(n).text_size(crate::ui::font(12.)).line_height(relative(1.45)).text_color(t.need)),
        )
        .child(div().flex().child(btn))
        .into_any_element()
    }

    /// Tools: the library tools this chat runs with, and Attach tool. A running chat restarts to load them, so that
    /// is asked first.
    fn ins_tools(&self, c: &Ctx, s: &Session) -> Option<AnyElement> {
        let lib = c.app.lib();
        // An older server has no library: say nothing unless the chat somehow has tools.
        if lib.is_none() && s.tools.is_empty() {
            return None;
        }
        let t = c.t;
        let cx = c.cx;
        let pick = self.tools_pick.as_ref().filter(|p| p.key == s.key);
        let busy = c.app.lib_busy.contains(&format!("attach:{}", s.key));
        let key = s.key.clone();
        let cur = s.tools.clone();
        let title = match s.tools_word() {
            Some(w) => format!("Tools: {w}"),
            None => "Tools".to_string(),
        };
        let mut head = div().flex().items_center().child(
            div()
                .flex_1()
                .text_size(crate::ui::font(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.dim)
                .child(title),
        );
        if lib.is_some() && pick.is_none() {
            let (k, cur) = (key.clone(), cur.clone());
            head = head.child(
                ui::ghost(&t, "ins-tools", Some(if busy { "Attaching" } else { "Attach tool..." }), Some("cube"))
                    .h(crate::ui::font(26.))
                    .px(px(8.))
                    .text_size(crate::ui::font(12.5))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.tools_pick =
                            Some(ToolsPick { key: k.clone(), sel: cur.clone(), confirm: false, cmd: None });
                        cx.notify();
                    })),
            );
        }
        let chips = if s.tools.is_empty() {
            div()
                .text_size(crate::ui::font(12.5))
                .text_color(t.faint)
                .child("None. Tools that are on for every new chat get added when it starts.")
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_wrap()
                .gap(px(5.))
                .children(s.tools.iter().map(|n| ui::tool_chip(&t, n)))
                .into_any_element()
        };
        let mut out = div().mt(px(16.)).flex().flex_col().gap(px(8.)).child(head).child(chips);
        if let Some(p) = pick {
            out = out.child(self.tools_panel(c, s, p));
        }
        Some(out.into_any_element())
    }

    fn tools_panel(&self, c: &Ctx, s: &Session, p: &ToolsPick) -> AnyElement {
        let t = c.t;
        let cx = c.cx;
        let close = |id: &'static str, label: &'static str| {
            ui::ghost(&t, id, Some(label), None)
                .h(crate::ui::font(30.))
                .px(px(10.))
                .text_size(crate::ui::font(12.5))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.tools_pick = None;
                    cx.notify();
                }))
        };
        let card = div()
            .p(px(12.))
            .rounded(px(ui::R_CARD))
            .bg(t.bg)
            .border_1()
            .border_color(t.line)
            .flex()
            .flex_col()
            .gap(px(10.));
        // The chat lives in a terminal: Switchboard cannot restart it, so here is what to run there.
        if let Some((cmd, err)) = &p.cmd {
            let c2 = cmd.clone();
            return card
                .child(
                    ui::wrap(err.clone())
                        .text_size(crate::ui::font(12.5))
                        .line_height(relative(1.45))
                        .text_color(t.ink2),
                )
                .child(
                    div()
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(ui::R_ITEM))
                        .bg(t.panel)
                        .border_1()
                        .border_color(t.line2)
                        .child(
                            ui::wrap(cmd.clone()).font_family(NUM).text_size(crate::ui::font(12.)).text_color(t.ink),
                        ),
                )
                .child(
                    div().flex().justify_end().gap(px(6.)).child(close("ins-tools-done", "Done")).child(
                        ui::line_btn(&t, "ins-tools-copy", 30.)
                            .child(ui::icon("copy", 13., t.dim))
                            .aria_label("Copy")
                            .child("Copy")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                crate::state::copy_text(cx, c2.clone());
                                this.app.update(cx, |s, cx| s.toast("Copied the command", None, false, cx));
                            })),
                    ),
                )
                .into_any_element();
        }
        let Some(lib) = c.app.lib() else { return div().into_any_element() };
        let mut chips = div().flex().flex_wrap().gap(px(6.));
        for tool in &lib.tools {
            let on = p.sel.contains(&tool.name);
            let name = tool.name.clone();
            let ic = if tool.kinds.iter().any(|k| k == "mcp") { "cube" } else { "spark" };
            chips = chips.child(
                ui::check_chip(&t, SharedString::from(format!("ins-tool-{}", tool.name)), on, false, ic, &tool.name)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(p) = this.tools_pick.as_mut() {
                            if p.sel.contains(&name) {
                                p.sel.retain(|x| x != &name);
                            } else {
                                p.sel.push(name.clone());
                            }
                            p.confirm = false;
                        }
                        cx.notify();
                    })),
            );
        }
        if lib.tools.is_empty() {
            chips = chips.child(
                div()
                    .text_size(crate::ui::font(12.5))
                    .text_color(t.faint)
                    .child("Your Library is empty. Open Settings > Library to add a tool."),
            );
        }
        let changed = {
            let mut a = p.sel.clone();
            let mut b = s.tools.clone();
            a.sort();
            b.sort();
            a != b
        };
        let running = s.alive;
        let (k1, k2, sel1, sel2) = (s.key.clone(), s.key.clone(), p.sel.clone(), p.sel.clone());
        let mut card = card.child(chips);
        if p.confirm {
            card = card
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .p(px(10.))
                        .rounded(px(ui::R_CTRL))
                        .bg(t.need.alpha(if t.dark { 0.14 } else { 0.1 }))
                        .child(div().mt(px(1.)).child(ui::icon("warn", 14., t.need)))
                        .child(
                            ui::wrap("Attaching restarts this chat, and it re-reads its whole context.")
                                .flex_1()
                                .text_size(crate::ui::font(12.5))
                                .line_height(relative(1.4))
                                .text_color(t.ink),
                        ),
                )
                .child(
                    div().flex().justify_end().gap(px(6.)).child(close("ins-tools-x", "Cancel")).child(
                        ui::primary_btn(&t, "ins-tools-restart", 30.)
                            .px(px(12.))
                            .text_size(crate::ui::font(12.5))
                            .child(ui::icon("relaunch", 13., t.on_accent))
                            .aria_label("Restart and attach")
                            .child("Restart and attach")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.tools_pick = None;
                                let (k, sel) = (k1.clone(), sel1.clone());
                                this.app.update(cx, |s, cx| s.attach_tools(&k, sel, true, cx));
                                cx.notify();
                            })),
                    ),
                );
        } else {
            card = card
                .child(
                    ui::wrap(if running {
                        "It's running, so it restarts to load them."
                    } else {
                        "It loads them the next time it starts."
                    })
                    .text_size(crate::ui::font(12.))
                    .text_color(t.faint),
                )
                .child(
                    div().flex().justify_end().gap(px(6.)).child(close("ins-tools-x", "Cancel")).child(
                        ui::primary_btn(&t, "ins-tools-go", 30.)
                            .px(px(12.))
                            .text_size(crate::ui::font(12.5))
                            .when(!changed, |d| d.opacity(0.5))
                            .child("Attach")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if !changed {
                                    return;
                                }
                                if running {
                                    if let Some(p) = this.tools_pick.as_mut() {
                                        p.confirm = true;
                                    }
                                } else {
                                    this.tools_pick = None;
                                    let (k, sel) = (k2.clone(), sel2.clone());
                                    this.app.update(cx, |s, cx| s.attach_tools(&k, sel, false, cx));
                                }
                                cx.notify();
                            })),
                    ),
                );
        }
        card.into_any_element()
    }

    /// This chat's own Chrome machine, for a chat with Claude in Chrome: where Auto, Start fresh and Continue send
    /// its Chrome work. Each chat has its own; tapping the picked one again clears it (its own machine then).
    fn ins_chrome(&self, c: &Ctx, s: &Session) -> Option<AnyElement> {
        if !s.flags.chrome && s.chrome_machine.is_none() && !s.chrome_missing {
            return None;
        }
        let t = c.t;
        let cur = s.chrome_machine.clone().unwrap_or_else(|| s.machine.clone());
        let mut keys = div().flex().flex_wrap().gap(px(6.));
        for m in &c.app.snap.machines {
            let on = m.name == cur;
            let has = m.chrome.as_ref().is_some_and(|x| x.connector);
            let (machine, sid, name, label) = (s.machine.clone(), s.sid.clone(), m.name.clone(), m.label.clone());
            let own = name == s.machine;
            keys = keys.child(
                ui::seg_btn(&t, SharedString::from(format!("ins-chrome-{}", m.name)), on, false)
                    .h_auto()
                    .min_h(crate::ui::font(24.))
                    .py(px(3.))
                    .rounded(px(ui::R_CTRL))
                    .border_1()
                    .border_color(if on { t.accent.alpha(0.6) } else { t.line })
                    .child(ui::wrap(m.label.clone()).max_w(px(200.)).line_height(relative(1.25)))
                    .when(!has, |d| d.child(div().text_color(t.faint).child("(no extension)")))
                    .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let pick = if own { None } else { Some(name.clone()) };
                        let ok = format!("{label} is this chat's Chrome computer");
                        let (m2, s2) = (machine.clone(), sid.clone());
                        this.app.update(cx, |st, cx| st.set_chat_chrome(m2, s2, pick, ok, cx));
                    })),
            );
        }
        Some(
            div()
                .mt(px(16.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().text_size(crate::ui::font(12.)).font_weight(FontWeight::SEMIBOLD).text_color(t.dim).child("Chrome computer"))
                .child(div().text_size(crate::ui::font(12.)).text_color(t.faint).child("This chat only. Start fresh and Continue keep it."))
                .when(s.chrome_missing, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(6.))
                            .child(ui::icon("warn", 13., t.need).mt(px(2.)))
                            .child(ui::wrap(if s.is_codex() {
                                "Codex started without the Chrome bridge. Check Claude Code on this computer."
                            } else { "Claude in Chrome isn't connected. Claude Code started this chat without it, so it can't use your browser. Start it in a terminal with claude --chrome to connect it." }).flex_1().text_size(crate::ui::font(12.)).line_height(relative(1.45)).text_color(t.ink2)),
                    )
                })
                .child(keys)
                .into_any_element(),
        )
    }

    /// Continue on another machine, write a handoff, and stop it to free memory (the two-step stop).
    fn ins_more(&self, c: &Ctx, s: &Session, offline: bool) -> AnyElement {
        let t = c.t;
        let cx = c.cx;
        let hover = t.hover;
        let mrow = |id: String, ic: &'static str, title: &'static str, sub: String| {
            div()
                .id(SharedString::from(id))
                .min_h(ui::font(46.))
                .px(px(10.))
                .py(px(6.))
                .flex()
                .items_center()
                .gap(px(12.))
                .rounded(px(ui::R_CTRL))
                .cursor_pointer()
                .hover(move |st| st.bg(hover))
                .child(ui::icon(ic, 16., t.dim))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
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
                        .child(ui::wrap(sub).text_size(crate::ui::font(12.)).text_color(t.faint)),
                )
        };
        let (k1, k2) = (s.key.clone(), s.key.clone());
        let others = c.app.snap.other_machines(&s.machine).len();
        let mut more = div().mt(px(14.)).pt(px(8.)).border_t_1().border_color(t.line).flex().flex_col();
        // Codex chats have no handoff, so they neither continue elsewhere nor write one.
        // (nor do Antigravity and OpenCode chats, which can't be forked either and hold no memory between answers)
        let codex = !s.is_claude();
        if !offline && others > 0 && !codex {
            more = more.child(
                mrow(
                    format!("m-cont-{}", s.key),
                    "cont",
                    "Continue on another computer",
                    "Moves it with a handoff".into(),
                )
                .on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.run_action(ActionId::Continue, k1.clone(), cx)),
                ),
            );
            if self.cont_open.as_deref() == Some(s.key.as_str()) {
                more = more.child(self.continue_menu(c, &s.key));
            }
        }
        if !offline && !codex {
            more = more.child(
                mrow(
                    format!("m-hand-{}", s.key),
                    "handoff",
                    "Write a handoff",
                    if s.handoff {
                        "A handoff exists; this writes a newer one".into()
                    } else {
                        "Saves notes without starting anything".into()
                    },
                )
                .on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.run_action(ActionId::Handoff, k2.clone(), cx)),
                ),
            );
        }
        if !offline && !s.is_acp() && c.app.snap.can_fork_chat(s) {
            let k4 = s.key.clone();
            more = more.child(
                mrow(
                    format!("m-fork-{}", s.key),
                    "copy",
                    "Fork",
                    "A copy with the same history. This chat stays as it is.".into(),
                )
                .on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.run_action(ActionId::Fork, k4.clone(), cx)),
                ),
            );
        }
        if s.alive && s.background() && !offline && !s.is_acp() {
            let mb = c
                .app
                .snap
                .cleanup
                .as_ref()
                .and_then(|cl| {
                    cl.items.iter().find(|d| d.machine == s.machine && d.sid.as_deref() == Some(s.sid.as_str()))
                })
                .and_then(|d| d.mb);
            let frees = mb
                .map(|m| format!("Frees {}. It wakes up when you open it.", fmt::mem(m)))
                .unwrap_or_else(|| "Frees its memory. It wakes up when you open it.".into());
            let k3 = s.key.clone();
            more = more.child(
                div()
                    .min_h(ui::font(46.))
                    .px(px(10.))
                    .py(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(ui::icon("mem", 16., t.dim))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(crate::ui::font(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.ink)
                                    .child("Stop it"),
                            )
                            .child(ui::wrap(frees).text_size(crate::ui::font(12.)).text_color(t.faint)),
                    )
                    .child(self.stop_btn(c, format!("ins-{}", s.key), "Stop", move |this, cx| {
                        let k = k3.clone();
                        this.app.update(cx, |s, cx| s.act(ActionId::Stop, &k, cx));
                    })),
            );
        }
        more.into_any_element()
    }

    fn ins_replaced(&self, c: &Ctx, r: &Replaced, o: &InsOpts) -> AnyElement {
        let t = c.t;
        let state = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(ui::ring_lamp(&t, 8.))
            .child(ui::lbl("Replaced", t.dim))
            .into_any_element();
        let acts = acts::for_replaced(r, &c.app.snap);
        let how = r.how_text(|m| c.app.snap.label_of(m));
        let newer = r.newer_key().and_then(|k| c.app.snap.session(&k).map(|s| s.topic.clone()));
        let mut runs = vec![TextRun { text: how, bold: true }];
        if let Some(n) = newer {
            runs.push(TextRun { text: ", now ".into(), bold: false });
            runs.push(TextRun { text: n, bold: true });
        }
        runs.push(TextRun {
            text: ". It stays out of the main view so the newer chat is the one you see. Nothing was deleted.".into(),
            bold: false,
        });
        let body = div()
            .id(SharedString::from(format!("ins-body-{}", r.key)))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.ins_scroll)
            .pt(px(16.))
            .px(px(16.))
            .pb(px(22.))
            .child(self.ins_title(
                c,
                crate::acct_ui::said_mark(&t, c.app.replaced_runs(r), TITLE).into_any_element(),
                &r.topic,
                r.tag.as_ref().map(|g| (g, r.tag_kind)),
            ))
            .child(self.ins_sub(c, &r.machine, &r.machine_label, &r.folder, r.active))
            .child(
                div()
                    .mt(px(12.))
                    .text_size(crate::ui::font(13.))
                    .line_height(relative(1.55))
                    .text_color(t.ink2)
                    .child(ui::runs_text(&runs, t.ink)),
            )
            .child(self.ins_actions(c, &r.key, &acts))
            .child(
                div()
                    .mt(px(14.))
                    .child(fact(c, "Folder", r.folder.clone(), true))
                    .child(fact(c, "Last active", fmt::when(r.active, c.now), true))
                    .child(fact(c, "Session", r.sid.chars().take(8).collect(), true)),
            );
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.ins_head(c, state, None, o))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .flex()
                    .flex_col()
                    .child(body)
                    .child(ui::scrollbar(&self.ins_scroll)),
            )
            .into_any_element()
    }

    fn ins_actions(&self, c: &Ctx, key: &str, acts: &[Action]) -> impl IntoElement {
        let t = c.t;
        let lead = acts.first().filter(|a| a.primary);
        let rest = if lead.is_some() { &acts[1..] } else { acts };
        // A hover note only counts while its row is still here (a split or keep can remove the row under the mouse).
        let hovered = self.hint.clone().filter(|h| acts.iter().any(|a| a.note.as_str() == h.as_ref()));
        let hint: SharedString =
            hovered.unwrap_or_else(|| lead.map(|a| SharedString::from(a.note.clone())).unwrap_or_default());
        let mut list = div().mt(px(16.)).flex().flex_col().gap(px(1.));
        if let Some(a) = lead {
            list = list.child(self.action_row(c, key, a, true));
        }
        for a in rest {
            list = list.child(self.action_row(c, key, a, false));
            if a.id == ActionId::Continue && self.cont_open.as_deref() == Some(key) {
                list = list.child(self.continue_menu(c, key));
            }
        }
        list.child(
            div()
                .min_h(crate::ui::font(34.))
                .mt(px(6.))
                .px(px(9.))
                .text_size(crate::ui::font(12.))
                .line_height(relative(1.4))
                .text_color(t.faint)
                .child(hint),
        )
    }

    fn action_row(&self, c: &Ctx, key: &str, a: &Action, lead: bool) -> AnyElement {
        let t = c.t;
        let id = a.id;
        let k = key.to_string();
        let note = SharedString::from(a.note.clone());
        let verb = if id == ActionId::Continue { Some("continue") } else { id.verb() };
        let busy = verb.is_some_and(|v| c.app.busy.contains(&format!("{key}:{v}")));
        let cap = a.key.as_deref().and_then(keycap).filter(|_| !a.disabled);
        let el_id = SharedString::from(format!("act-{key}-{id:?}"));
        let open_cont = id == ActionId::Continue && self.cont_open.as_deref() == Some(key);
        let row = if lead {
            ui::primary_btn(&t, el_id, 34.)
                .mb(px(8.))
                .pl(px(11.))
                .pr(px(8.))
                .gap(px(9.))
                .child(ui::icon(&a.icon, 15., t.on_accent))
                .child(ui::line(a.title.clone()).flex_1())
                .when_some(cap, |d, k| d.child(ui::kbd_in(k, t.on_accent.alpha(0.75), t.on_accent.alpha(0.35))))
        } else {
            let ink: Hsla = if a.disabled {
                t.faint
            } else if a.danger {
                t.bad
            } else if open_cont {
                t.ink
            } else {
                t.ink2
            };
            let ic = if a.danger {
                t.bad
            } else if open_cont {
                t.ink2
            } else {
                t.faint
            };
            let hover = t.hover;
            div()
                .id(el_id)
                .h(crate::ui::font(30.))
                .pl(px(9.))
                .pr(px(6.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(ui::R_ITEM))
                .text_size(crate::ui::font(13.))
                .text_color(ink)
                .when(open_cont, |d| d.bg(t.press))
                .when(!a.disabled, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
                .child(ui::icon(&a.icon, 15., ic))
                .child(ui::line(a.title.clone()).flex_1())
                .when_some(cap, |d, k| d.child(ui::kbd(&t, k)))
        };
        let disabled = a.disabled;
        row.when(busy, |d| d.opacity(0.55))
            .on_hover(c.cx.listener(move |this, h: &bool, _, cx| {
                if *h {
                    this.hint = Some(note.clone());
                } else if this.hint.as_ref() == Some(&note) {
                    this.hint = None;
                }
                cx.notify();
            }))
            .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                if !disabled && !busy {
                    this.run_action(id, k.clone(), cx);
                }
            }))
            .into_any_element()
    }

    /// Continue on another machine: the choices open inline under the action.
    fn continue_menu(&self, c: &Ctx, key: &str) -> impl IntoElement {
        let t = c.t;
        let Some(s) = c.app.snap.session(key) else { return div() };
        let others = c.app.snap.other_machines(&s.machine);
        let press = t.press;
        let mut menu = div()
            .ml(px(34.))
            .mt(px(2.))
            .mb(px(6.))
            .py(px(6.))
            .px(px(4.))
            .rounded(px(ui::R_CTRL))
            .bg(t.panel2)
            .shadow(vec![crate::theme::Theme::ring(t.line)])
            .flex()
            .flex_col()
            .child(ui::lbl("Continue on", t.label).px(px(8.)).pt(px(2.)).pb(px(6.)));
        if others.is_empty() {
            menu = menu.child(
                div()
                    .px(px(8.))
                    .pb(px(2.))
                    .text_size(crate::ui::font(12.))
                    .text_color(t.dim)
                    .child("No other computer is online."),
            );
        }
        for m in others {
            let (k, to) = (key.to_string(), m.name.clone());
            menu = menu.child(
                ui::focusable_flat(div().id(SharedString::from(format!("cont-{key}-{}", m.name))), &t)
                    .role(gpui::Role::Button)
                    .aria_label(format!("Continue on {}", m.label))
                    .min_h(crate::ui::font(30.))
                    .py(px(5.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(ui::R_ITEM))
                    .cursor_pointer()
                    .text_size(crate::ui::font(13.))
                    .text_color(t.ink)
                    .hover(move |st| st.bg(press))
                    .active(|d| d.opacity(0.8))
                    .child(ui::machine_icon(&m.name, 15., t.dim))
                    .child(ui::wrap(m.label.clone()).flex_1())
                    .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.cont_open = None;
                        let (k, to) = (k.clone(), to.clone());
                        this.app.update(cx, |s, cx| s.continue_on(&k, &to, cx));
                        cx.notify();
                    })),
            );
        }
        menu.child(
            div()
                .px(px(8.))
                .pt(px(6.))
                .text_size(crate::ui::font(12.))
                .line_height(relative(1.4))
                .text_color(t.dim)
                .child(format!("Writes a handoff on {}, then starts it there.", s.machine_label)),
        )
    }

    /// v2: History, the earlier chats on this topic, newest first: when, what, where, how big and how it ended, with
    /// Open (its Claude link) or View (it is still on the list here).
    fn ins_history(&self, c: &Ctx, s: &Session) -> Option<AnyElement> {
        if s.history == 0 {
            return None;
        }
        let t = c.t;
        let tv = c.app.threads.get(&s.key);
        let chats: &[ApiThreadChat] = tv.map(|v| v.chats.as_slice()).unwrap_or(&[]);
        let earlier: Vec<usize> = match chats.iter().position(|x| x.this == Some(true)) {
            Some(i) => (0..i).rev().collect(),
            None => (0..chats.len()).filter(|&i| chats[i].how.as_deref() != Some("current")).rev().collect(),
        };
        let n = if earlier.is_empty() { s.history as usize } else { earlier.len() };
        let first = earlier.last().and_then(|&i| chats[i].started).filter(|v| *v > 0.0).map(fmt::md);
        let sum = match (n, first) {
            (1, Some(f)) => format!("One earlier chat, from {f}"),
            (1, None) => "One earlier chat".to_string(),
            (n, Some(f)) => format!("{n} earlier chats since {f}"),
            (n, None) => format!("{n} earlier chats"),
        };
        let mut list = div().mt(px(8.)).flex().flex_col();
        if earlier.is_empty() {
            list = list.child(match tv {
                Some(v) if !v.loading && v.failed.is_some() => {
                    div().py(px(6.)).text_size(crate::ui::font(12.)).text_color(t.faint).child(format!(
                        "Couldn't load the earlier chats. {} Reopen the chat details to try again.",
                        v.failed.clone().unwrap_or_default()
                    ))
                }
                _ => ui::loading(&t, "ins-hist-load", "Loading the thread").py(px(6.)).text_size(crate::ui::font(12.)),
            });
        }
        for i in earlier {
            list = list.child(self.history_row(c, chats, i));
        }
        Some(
            div()
                .mt(px(14.))
                .pt(px(14.))
                .border_t_1()
                .border_color(t.rule)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .child(ui::icon("history", 13., t.label))
                        .child(ui::lbl("History", t.label)),
                )
                .child(div().mt(px(8.)).text_size(crate::ui::font(13.)).text_color(t.ink2).child(sum))
                .child(list)
                .into_any_element(),
        )
    }

    fn history_row(&self, c: &Ctx, chats: &[ApiThreadChat], i: usize) -> AnyElement {
        let t = c.t;
        let x = &chats[i];
        let next = chats.get(i + 1);
        let label = x.label.clone().or_else(|| c.app.snap.label_of(&x.machine)).unwrap_or_else(|| x.machine.clone());
        let how = match x.how.as_deref() {
            Some("fresh") => "Started fresh".to_string(),
            Some("resumed") => "Resumed in a newer copy".to_string(),
            Some("handoff") => "Handed off".to_string(),
            Some("compacted") => "Compacted with its thread into a fresh chat".to_string(),
            Some("continued") => match next {
                Some(n) => format!(
                    "Continued on {}",
                    n.label.clone().or_else(|| c.app.snap.label_of(&n.machine)).unwrap_or_else(|| n.machine.clone())
                ),
                None => "Continued on another computer".to_string(),
            },
            Some("linked") => "Linked by you".to_string(),
            _ => "Picked up in a newer chat".to_string(),
        };
        let ctx = x.ctx.filter(|v| *v > 0.0).map(|v| fmt::k(v as u64));
        let sub = [Some(label), ctx, Some(how)].into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let raw = crate::link::first_line(x.title.as_deref(), "Untitled chat").to_string();
        let (topic, tag) = names::split(&raw);
        let kind = names::tag_kind(tag.as_deref());
        let when = x.started.or(x.ended).filter(|v| *v > 0.).map(fmt::date_year).unwrap_or_default();
        let key = format!("{}:{}", x.machine, x.sid);
        let on_list = c.app.snap.session(&key).is_some() || c.app.snap.replaced_row(&key).is_some();
        let url = x.url.clone().filter(|u| !u.is_empty());
        let action = history_action(url.is_some(), on_list);
        let hover = t.hover;
        let clickable = action.is_some();
        div()
            .id(SharedString::from(format!("hist-{key}")))
            .when(clickable, |d| d.role(gpui::Role::Button))
            .aria_label(action.map_or_else(|| topic.clone(), |(go, _)| format!("{go} {topic}")))
            .mx(px(-6.))
            .px(px(6.))
            .py(px(8.))
            .flex()
            .items_start()
            .gap(px(10.))
            .rounded(px(ui::R_ITEM))
            .border_t_1()
            .border_color(t.rule)
            .when(clickable, |d| d.cursor_pointer().hover(move |st| st.bg(hover)))
            .child(
                div()
                    .flex_none()
                    .w(px(92.))
                    .pt(px(1.))
                    .font_family(NUM)
                    .text_size(crate::ui::font(11.5))
                    .text_color(t.dim)
                    .child(when),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .min_w_0()
                            .child(
                                ui::wrap(topic)
                                    .flex_shrink(1.)
                                    .text_size(crate::ui::font(12.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.ink),
                            )
                            .when_some(tag, |d, tg| d.child(ui::name_tag(&t, &tg, kind))),
                    )
                    .child(
                        div().text_size(crate::ui::font(11.5)).line_height(relative(1.4)).text_color(t.dim).child(sub),
                    ),
            )
            .when_some(action, |d, (go, go_icon)| {
                d.child(
                    div()
                        .flex_none()
                        .pt(px(1.))
                        .flex()
                        .items_center()
                        .gap(px(3.))
                        .text_size(crate::ui::font(12.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(t.accent)
                        .child(go)
                        .child(ui::icon(go_icon, 12., t.accent)),
                )
            })
            .when(clickable, |d| {
                d.on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| match &url {
                    Some(u) => crate::state::open_link(cx, u),
                    None => this.select(Some(key.clone()), cx),
                }))
            })
            .into_any_element()
    }

    /// Fetch read-only project notes from other computers for this chat's project (#223).
    pub(crate) fn load_project_notes(&mut self, key: String, machine: String, sid: String, cx: &mut Context<Self>) {
        let Some(key) = self.app.read(cx).notes_key(&key) else { return };
        self.proj_notes_request += 1;
        let request = self.proj_notes_request;
        self.proj_notes = Some((key.clone(), None));
        let core = self.app.read(cx).page_core.clone();
        cx.spawn(async move |this, cx| {
            let (m2, s2) = (machine.clone(), sid.clone());
            let res = cx.background_executor().spawn(async move { core.project_notes(&m2, &s2) }).await;
            let _ = this.update(cx, |v, cx| {
                if v.proj_notes_request == request && v.proj_notes.as_ref().is_some_and(|(k, _)| k == &key) {
                    v.proj_notes = Some((key, Some(res.map_err(|e| e.to_string()))));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Read-only project notes kept by agents on other computers for this chat's project (#223).
    fn ins_project_notes(&self, c: &Ctx, s: &Session) -> Option<AnyElement> {
        if s.project.is_empty() && s.folder.is_empty() {
            return None;
        }
        let t = c.t;
        let project = if s.project.is_empty() { s.folder_short.as_str() } else { s.project.as_str() };
        let scope = c.app.notes_key(&s.key)?;
        let refresh_scope = scope.clone();
        let cur = self.proj_notes.as_ref().filter(|(k, _)| k == &scope);
        let key_ref = s.key.clone();
        let mach_ref = s.machine.clone();
        let sid_ref = s.sid.clone();
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div().flex().items_center().gap(px(6.)).child(ui::lbl("Project notes", t.label)).child(
                    div()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(t.bg2)
                        .text_size(crate::ui::font(10.5))
                        .text_color(t.faint)
                        .child("Originals stay read-only"),
                ),
            )
            .child(ui::ghost(&t, "ins-pnotes-refresh", Some("Refresh"), None).on_click(c.cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    if this.app.read(cx).notes_key(&key_ref).as_ref() != Some(&refresh_scope) {
                        return;
                    }
                    this.load_project_notes(key_ref.clone(), mach_ref.clone(), sid_ref.clone(), cx);
                    cx.notify();
                },
            )));

        let body: AnyElement = match cur {
            None => ui::wrap("Refresh to check project notes.")
                .text_size(crate::ui::font(12.))
                .text_color(t.faint)
                .into_any_element(),
            Some((_, None)) => div()
                .text_size(crate::ui::font(12.))
                .text_color(t.faint)
                .child(format!("Checking notes for {project}…"))
                .into_any_element(),
            Some((_, Some(Err(e)))) => div()
                .text_size(crate::ui::font(12.))
                .text_color(t.bad)
                .child(ui::wrap(format!("Couldn't check project notes: {e}")))
                .into_any_element(),
            Some((_, Some(Ok(data)))) => {
                let mut col = div().flex().flex_col().gap(px(8.));
                if data.notes.is_empty() {
                    col = col.child(div().text_size(crate::ui::font(12.)).text_color(t.dim).child(
                        if data.incomplete() {
                            format!("Couldn’t check all computers for {project} notes.")
                        } else {
                            format!("No notes found for {project}.")
                        },
                    ));
                } else {
                    for (index, note) in data.notes.iter().enumerate() {
                        let nk = format!("{index}-{}-{}-{}-{:?}", note.machine, note.agent, note.name, note.note_id);
                        let open = self.proj_notes_open.contains(&nk);
                        let nk_click = nk.clone();
                        let preview = note.text.as_deref().map(|txt| {
                            if open || txt.chars().count() <= 240 {
                                txt.to_string()
                            } else {
                                let short: String = txt.chars().take(240).collect();
                                format!("{short}...")
                            }
                        });
                        let long = note.text.as_deref().is_some_and(|txt| txt.chars().count() > 240);
                        let mut card = div()
                            .p(px(10.))
                            .rounded(px(ui::R_CTRL))
                            .border_1()
                            .border_color(t.line)
                            .bg(t.bg)
                            .flex()
                            .flex_col()
                            .gap(px(5.))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(ui::state_pill(&t, &note.label, t.accent))
                                    .child(ui::state_pill(&t, &note.agent_label, t.dim))
                                    .child(
                                        ui::line(note.name.clone())
                                            .font_family(NUM)
                                            .text_size(crate::ui::font(11.5))
                                            .text_color(t.ink),
                                    ),
                            );
                        if let Some(saved) = &note.scope {
                            let label = match saved.as_str() {
                                "computer" => "Saved for this project on the source computer only",
                                "user" => "Saved across projects",
                                _ => "Saved for this project",
                            };
                            card = card.child(ui::wrap(label));
                        }
                        let comparing = !note.conflicts.is_empty()
                            && note.note_id.is_some()
                            && data.revision.is_some()
                            && !note.truncated
                            && note.refused.is_none()
                            && note.text.is_some();
                        if let Some(local) = &note.local_text
                            && !(comparing && note.conflicts.iter().any(|v| &v.text == local))
                        {
                            let heading = if note.local_truncated || note.truncated {
                                "Compare the notes. Only part is shown. Your local copy stays in use."
                            } else {
                                "These notes differ. Your local copy stays in use."
                            };
                            card = card
                                .child(ui::wrap(heading))
                                .child(ui::wrap(format!("Local copy\n{local}")))
                                .child(ui::wrap(format!("Copy on {}", note.label)));
                        }
                        if let Some(why) = &note.refused {
                            card = card.child(
                                div()
                                    .text_size(crate::ui::font(11.5))
                                    .text_color(t.bad)
                                    .child(ui::wrap(format!("Hidden: {why}"))),
                            );
                        } else if let Some(txt) = preview
                            && !comparing
                        {
                            card = card.child(
                                div()
                                    .text_size(crate::ui::font(12.))
                                    .line_height(relative(1.45))
                                    .text_color(t.ink2)
                                    .child(ui::wrap(txt)),
                            );
                            if long {
                                card = card.child(
                                    ui::focusable(div().id(SharedString::from(format!("ins-pnote-toggle-{nk}"))), &t)
                                        .role(gpui::Role::Button)
                                        .aria_label(if open { "Show less" } else { "Show more" })
                                        .aria_expanded(open)
                                        .cursor_pointer()
                                        .text_size(crate::ui::font(11.5))
                                        .text_color(t.accent)
                                        .child(if open { "Show less" } else { "Show more" })
                                        .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                                            if !this.proj_notes_open.remove(&nk_click) {
                                                this.proj_notes_open.insert(nk_click.clone());
                                            }
                                            cx.notify();
                                        })),
                                );
                            }
                        }
                        if let (Some(id), Some(revision)) = (&note.note_id, &data.revision)
                            && (!long || open || comparing)
                        {
                            let actions: &[(&str, &str)] = if note.scope.is_some() {
                                &[
                                    ("remove", "Remove saved copy"),
                                    ("remove_source", "Remove all saved notes from the source computer"),
                                ]
                            } else {
                                &[
                                    ("project", "Save for this project"),
                                    ("user", "Save across projects"),
                                    ("computer", "Save for this project on the source computer only"),
                                ]
                            };
                            let shown = self.proj_notes_request;
                            let review = |label: &str, key_suffix: &str, body: serde_json::Value| {
                                let (key, machine, sid) = (s.key.clone(), s.machine.clone(), s.sid.clone());
                                let scope = scope.clone();
                                let button = SharedString::from(format!("note-{index}-{id}-{key_suffix}"));
                                ui::ghost(&t, button, Some(label), None).on_click(c.cx.listener(
                                    move |this, _: &ClickEvent, _, cx| {
                                        let (key, machine, sid) = (key.clone(), machine.clone(), sid.clone());
                                        let scope = scope.clone();
                                        if shown != this.proj_notes_request
                                            || this.target().as_ref() != Some(&key)
                                            || this.app.read(cx).notes_key(&key).as_ref() != Some(&scope)
                                        {
                                            return;
                                        }
                                        let core = this.app.read(cx).page_core.clone();
                                        let edit = body.clone();
                                        this.proj_notes_request += 1;
                                        let request = this.proj_notes_request;
                                        this.proj_notes = Some((scope.clone(), None));
                                        cx.spawn(async move |this, cx| {
                                            let res = cx
                                                .background_executor()
                                                .spawn(async move { core.review_note(&edit) })
                                                .await;
                                            let _ = this.update(cx, |v, cx| {
                                                if v.proj_notes_request == request
                                                    && v.app.read(cx).notes_key(&key).as_ref() == Some(&scope)
                                                {
                                                    match res {
                                                        Ok(()) => v.load_project_notes(key, machine, sid, cx),
                                                        Err(e) => {
                                                            v.proj_notes = Some((scope, Some(Err(e.to_string()))))
                                                        }
                                                    }
                                                    cx.notify();
                                                }
                                            });
                                        })
                                        .detach();
                                    },
                                ))
                            };
                            if comparing {
                                card = card.child(ui::wrap(
                                    "Choose a version to save for this project. The other version will be forgotten here. Original files stay unchanged.",
                                ));
                                for (i, other) in note.conflicts.iter().enumerate() {
                                    let mut pair = div().flex().gap(px(8.));
                                    for (side, keep, discard, label, text, saved) in [
                                        (
                                            "left",
                                            id,
                                            &other.note_id,
                                            &note.label,
                                            note.text.as_deref().unwrap_or_default(),
                                            note.scope.is_some(),
                                        ),
                                        ("right", &other.note_id, id, &other.label, other.text.as_str(), other.saved),
                                    ] {
                                        let body = serde_json::json!({
                                            "action": "choose", "note_id": keep, "other_id": discard,
                                            "revision": revision, "machine": s.machine, "sid": s.sid
                                        });
                                        let source = if saved { "Saved copy" } else { "On computer" };
                                        pair = pair.child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .gap(px(6.))
                                                .child(ui::wrap(format!("{label} · {source}")).text_color(t.dim))
                                                .child(ui::wrap(text.to_owned()).text_size(crate::ui::font(12.)))
                                                .child(review("Keep this", &format!("{i}-{side}"), body)),
                                        );
                                    }
                                    card = card.child(pair);
                                }
                            }
                            if let Some(text) = note.reference(&s.machine) {
                                let key = s.key.clone();
                                let owner = scope.clone();
                                let request = self.proj_notes_request;
                                let button = SharedString::from(format!("note-{index}-{id}-draft"));
                                card = card.child(ui::ghost(&t, button, Some("Add to empty draft"), None).on_click(
                                    c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        if request != this.proj_notes_request
                                            || this.target().as_ref() != Some(&key)
                                            || this.app.read(cx).notes_key(&key).as_ref() != Some(&owner)
                                        {
                                            return;
                                        }
                                        let tab = this
                                            .tabs
                                            .iter()
                                            .find(|tab| tab.read(cx).key.as_ref() == Some(&key))
                                            .cloned();
                                        let added = tab.is_some_and(|tab| {
                                            tab.update(cx, |tab, cx| tab.add_reviewed_note(&key, &text, cx))
                                        });
                                        let message = if added {
                                            "Note added to the draft. Nothing sent."
                                        } else {
                                            "Open this chat with an empty message box first."
                                        };
                                        this.app.update(cx, |app, cx| app.toast(message, None, !added, cx));
                                    }),
                                ));
                            }
                            for &(action, label) in actions {
                                let body = serde_json::json!({
                                    "action": action, "note_id": id, "revision": revision,
                                    "machine": s.machine, "sid": s.sid
                                });
                                card = card.child(review(label, action, body));
                            }
                        }
                        col = col.child(card);
                    }
                }
                for sk in data.offline.iter().chain(&data.unsupported) {
                    col = col.child(
                        div()
                            .text_size(crate::ui::font(11.5))
                            .text_color(t.faint)
                            .child(format!("Couldn't check {} ({}).", sk.label, sk.reason)),
                    );
                }
                col.into_any_element()
            }
        };

        Some(
            div()
                .mt(px(16.))
                .pt(px(12.))
                .border_t_1()
                .border_color(t.rule)
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(header)
                .child(body)
                .into_any_element(),
        )
    }
}

/// One fact row: a label on the left, the value on the right, a hairline above.
fn fact(c: &Ctx, k: &str, v: String, mono: bool) -> impl IntoElement {
    let t = c.t;
    div()
        .h(crate::ui::font(30.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .border_t_1()
        .border_color(t.rule)
        .child(div().flex_none().text_size(crate::ui::font(12.)).text_color(t.dim).child(k.to_string()))
        .child(
            ui::line(v)
                .text_color(t.ink2)
                .when(mono, |d| d.font_family(NUM).text_size(crate::ui::font(12.)))
                .when(!mono, |d| d.text_size(crate::ui::font(12.5))),
        )
}
