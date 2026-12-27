//! What starts later (#491): the button on the board's status line and the list it opens, and the card of a chat
//! that stopped at a plan limit (#166). What each one waits for, and what can be done with it, is the server's word
//! (sb_core::later). Nothing here starts anything by itself.

use std::time::Instant;

use gpui::{
    Anchor, AnyElement, ClickEvent, Context, Div, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window,
    div, prelude::*, px, relative,
};
use gpui_base::input::TextareaState;
use sb_core::accounts::Agent;
use sb_core::later::{self, Item};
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
    app: Entity<AppState>,
    open: bool,
    focus: FocusHandle,
    before: Option<FocusHandle>,
    /// It was closed by a press, which may have been on its own button.
    shut: Option<Instant>,
    /// The item whose question is open: start it again, or let it use its folder.
    asks: Option<String>,
    /// The items whose text is being written anew. Each stays, also with the list closed, until it is saved or left.
    edits: Vec<Edit>,
    /// What the rows show: a row that slides under the pointer takes no press meant for the one before it.
    quiet: ui::Quiet<Vec<String>>,
    scroll: ScrollHandle,
    _sub: gpui::Subscription,
}

struct Edit {
    id: String,
    text: Entity<TextareaState>,
    /// It is on its way. The box goes once the server took it.
    sent: bool,
}

/// A press on something in the list. What came up under the pointer a moment ago takes none.
fn press(
    cx: &Context<Waiting>,
    f: impl Fn(&mut Waiting, &ClickEvent, &mut Window, &mut Context<Waiting>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static {
    cx.listener(move |this, ev: &ClickEvent, window, cx| {
        if !this.quiet.dead(Some(ev)) {
            f(this, ev, window, cx)
        }
    })
}

fn small(t: &Theme, text: impl Into<SharedString>) -> Div {
    ui::wrap(text).text_size(px(12.5)).line_height(relative(1.45)).text_color(t.dim)
}

impl Waiting {
    pub fn new(app: Entity<AppState>, cx: &mut Context<Self>) -> Waiting {
        let sub = cx.observe(&app, |this, _, cx| {
            this.saved(cx);
            cx.notify()
        });
        Waiting {
            app,
            open: false,
            focus: cx.focus_handle(),
            before: None,
            shut: None,
            asks: None,
            edits: Vec::new(),
            quiet: Default::default(),
            scroll: ScrollHandle::new(),
            _sub: sub,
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
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.open) {
            self.asks = None;
            if let Some(f) = self.before.take() {
                f.focus(window, cx);
            }
            cx.notify();
        }
    }

    fn act(&mut self, body: serde_json::Value, cx: &mut Context<Self>) {
        self.asks = None;
        self.app.update(cx, |s, cx| s.later_op(body, cx));
        cx.notify();
    }

    /// Opens the text of an item. A long one is only cut in the list: the whole of it is fetched first.
    fn write(&mut self, it: &Item, window: &mut Window, cx: &mut Context<Self>) {
        self.asks = None;
        let id = it.id.clone();
        if !it.prompt_cut {
            return self.write_in(id, it.prompt.clone().unwrap_or_default(), window, cx);
        }
        let core = self.app.read(cx).core.clone();
        let got = cx.background_executor().spawn({
            let id = id.clone();
            async move { core.later_item(&id) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let got = got.await;
            let _ = this.update_in(cx, |this, window, cx| match got.map(|i| i.prompt) {
                Ok(Some(text)) => this.write_in(id, text, window, cx),
                Ok(None) => {}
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
            i.set_value(text, window, cx);
            i.focus(window, cx);
        });
        self.edits.push(Edit { id, text: input, sent: false });
        cx.notify();
    }

    fn save(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(e) = self.edits.iter_mut().find(|e| e.id == id) else { return };
        let text = e.text.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        e.sent = true;
        let body = serde_json::json!({"op": "change", "id": e.id, "prompt": text});
        self.act(body, cx);
    }

    /// The box goes once the server took its text. A save that failed leaves it as it is.
    fn saved(&mut self, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        self.edits.retain_mut(|e| {
            if !e.sent || app.busy.contains(&later_busy(&e.id)) {
                return true;
            }
            e.sent = false;
            !app.later_took.contains(&e.id)
        });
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
        let asking = self.asks.as_deref() == Some(it.id.as_str());
        if it.can("retry") && !asking {
            // What may have started already, or needs a yes for its folder, asks first.
            let asks = it.unsure() || it.wants_trust();
            let i = it.id.clone();
            let word = if it.wants_trust() { "Allow this folder" } else { "Retry" };
            let b = ui::line_btn(t, id("retry"), 26.)
                .debug_selector(|| "wt-retry".into())
                .mr(px(4.))
                .role(Role::Button)
                .aria_label(format!("{word}, {title}"))
                .child(word)
                .when(busy, |d| d.opacity(ui::OFF).cursor_default());
            let b = if asks {
                b.on_click(press(cx, move |this, _: &ClickEvent, _, cx| {
                    this.asks = Some(i.clone());
                    cx.notify();
                }))
            } else {
                b.on_click(op("retry"))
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
        let edit = self.edits.iter().find(|e| e.id == it.id && it.can_edit());
        if it.can_edit() && edit.is_none() {
            let i = it.clone();
            let go = press(cx, move |this, _: &ClickEvent, window, cx| this.write(&i, window, cx));
            acts.push(quiet("change", "Edit task").on_click(go).into_any_element());
        }
        if it.can("cancel") {
            acts.push(quiet("cancel", "Cancel").on_click(op("cancel")).into_any_element());
        }
        if it.can("clear") {
            acts.push(quiet("clear", "Clear").on_click(op("clear")).into_any_element());
        }
        let place = it.folder.as_deref().map(fmt::last_seg).filter(|f| !f.is_empty());
        let meta = std::iter::once(it.on().to_string()).chain(place).collect::<Vec<_>>().join(", ");
        let says = match it.by.as_deref() {
            Some("claude") => format!("{} Another chat requested this task.", it.says()),
            _ => it.says(),
        };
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
                    .child(ui::line(title.clone()).flex_1().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD))
                    .child(ui::line(meta).flex_none().max_w(px(170.)).text_size(px(12.)).text_color(t.dim)),
            )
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
        let off = busy || e.text.read(cx).value().trim().is_empty();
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
            .child(
                div()
                    .px(px(9.))
                    .py(px(7.))
                    .rounded(px(ui::R_CTRL))
                    .border_1()
                    .border_color(t.line2)
                    .bg(t.bg)
                    .text_size(px(13.))
                    .line_height(relative(1.45))
                    .text_color(t.ink)
                    .child(gpui_base::Textarea::new(&e.text)),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        ui::line_btn(t, id("save"), 28.)
                            .debug_selector(|| "wt-save".into())
                            .role(Role::Button)
                            .child("Save")
                            .when(off, |d| d.opacity(ui::OFF).cursor_default())
                            .on_click(press(cx, move |this, _: &ClickEvent, _, cx| {
                                if !off {
                                    this.save(&mine, cx)
                                }
                            })),
                    )
                    .child(
                        ui::ghost(t, id("keep"), Some("Discard changes"), None)
                            .h(px(28.))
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
            (w.title, w.body, w.yes)
        } else if it.chat.is_some() {
            ("Send this message again?".to_string(), TWICE_CHAT.to_string(), "Send again".to_string())
        } else {
            ("Start this chat again?".to_string(), TWICE.to_string(), "Start again".to_string())
        };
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
            .child(ui::wrap(title).text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(t.ink))
            .child(crate::trust::lines(&body).text_size(px(12.5)).line_height(relative(1.45)).text_color(t.ink2))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        ui::line_btn(t, id("yes"), 28.)
                            .debug_selector(|| "wt-yes".into())
                            .role(Role::Button)
                            .child(yes)
                            .on_click(press(cx, move |this, _: &ClickEvent, _, cx| this.act(retry.clone(), cx))),
                    )
                    .child(ui::ghost(t, id("no"), Some("Not now"), None).h(px(28.)).role(Role::Button).on_click(no)),
            )
            .into_any_element()
    }

    fn panel(&self, (win_w, win_h): (f32, f32), cx: &Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        let items = &self.app.read(cx).snap.later;
        let (look, live, over) = later::parts(items);
        let mut rows: Vec<AnyElement> = Vec::new();
        for (head, part) in [("Needs your attention", look), ("Waiting", live), ("Done", over)] {
            for (n, it) in part.into_iter().enumerate() {
                if n == 0 {
                    let line = !rows.is_empty();
                    rows.push(
                        div()
                            .px(px(14.))
                            .pt(px(10.))
                            .when(line, |d| d.border_t_1().border_color(t.line2))
                            .text_size(px(12.))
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
        if rows.is_empty() {
            rows.push(div().px(px(14.)).py(px(16.)).child(small(&t, "No scheduled tasks.")).into_any_element());
        }
        let title = "Scheduled work";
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
                if this.asks.take().is_some() || at.map(|n| this.edits.remove(n)).is_some() {
                    cx.notify()
                } else {
                    this.close(window, cx)
                }
            }))
            .w(px(W.min(win_w - 16.)))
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
                    .child(ui::line(title).flex_1().text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD))
                    .child(
                        ui::icon_btn(&t, "wt-close", "close", 26.)
                            .role(Role::Button)
                            .aria_label("Close the list")
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close(window, cx))),
                    ),
            )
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
        let rows = self.app.read(cx).snap.later.iter().map(|i| {
            let (asks, edit) = (self.asks.as_deref() == Some(i.id.as_str()), self.edits.iter().any(|e| e.id == i.id));
            format!("{} {} {asks} {edit} {} {}", i.id, i.state, i.can.join(" "), i.says())
        });
        let rows: Vec<String> = rows.chain([self.open.to_string()]).collect();
        self.quiet.see(rows);
        let items = &self.app.read(cx).snap.later;
        let word = later::button(items).or_else(|| self.open.then(|| "Scheduled work".to_string()));
        let look = items.iter().any(|i| i.wants_look());
        let open = self.open;
        let size = window.viewport_size();
        let panel = open.then(|| self.panel((f32::from(size.width), f32::from(size.height)), cx));
        let button = word.map(|w| {
            ui::line_btn(&t, "wt-open", 26.)
                .px(px(9.))
                .gap(px(6.))
                .text_size(px(13.))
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
        div().flex_none().relative().children(button).children(panel)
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
                    if !off && !s.limit_quiet.dead(Some(ev)) {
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
                    .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(t.ink).child(title))
                    .child(small(t, says)),
            )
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
    fn a_new_text_stays_in_its_box_until_the_server_took_it(cx: &mut TestAppContext) {
        let mut l = wait("waiting", &["cancel", "change"]);
        (l[0]["prompt"], l[0]["prompt_cut"]) = ("Build it".into(), true.into());
        let (w, cx) = list(l, cx);
        w.update_in(cx, |w, window, cx| w.write_in("q-1".into(), "Build it, all of it".into(), window, cx));
        typed(&w, "q-1", "Build it and test it", cx);
        press("wt-save", cx);
        assert_eq!(sent(&w, cx), [serde_json::json!({"op": "change", "id": "q-1", "prompt": "Build it and test it"})]);
        // there is no server in a test, so it was not saved. The list's own cut text begins the same as what was typed.
        let left = |w: &Entity<Waiting>, cx: &mut gpui::VisualTestContext| {
            w.read_with(cx, |w, cx| w.edits.iter().map(|e| e.text.read(cx).value().to_string()).collect::<Vec<_>>())
        };
        assert_eq!(left(&w, cx), ["Build it and test it"]);
        w.update(cx, |w, cx| {
            w.edits[0].sent = true;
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
}
