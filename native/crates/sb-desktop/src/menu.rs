//! The right-click menu on a chat: the inspector's actions where the pointer is, with Continue spelled out per
//! machine. A click anywhere else, a right click elsewhere or Escape closes it.

use gpui::{
    ClickEvent, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Point, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use sb_core::actions::{self as acts, ActionId};

use crate::ui;
use crate::view::{BoardView, Ctx};

const W: f32 = 304.;
const ROW: f32 = 28.;

fn menu_size(window: f32, scale: f32) -> (f32, f32) {
    ((W * scale).min((window - 16.).max(0.)), ROW * scale)
}

#[test]
fn menu_grows_with_text_but_stays_in_the_window() {
    assert_eq!(menu_size(900., 1.), (W, ROW));
    assert_eq!(menu_size(900., 1.5), (456., 42.));
    assert_eq!(menu_size(360., 1.5), (344., 42.));
}

fn vertical_bounds(pointer: f32, height: f32, menu: f32) -> (f32, f32) {
    let available = (height - 16.).max(0.);
    let top = pointer.min(height - menu - 8.).max(8.);
    (top, (height - top - 8.).clamp(0., available))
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

#[derive(Debug)]
enum Item {
    Master(String),
    Act(ActionId),
    To(String),
}

impl Item {
    fn focus_id(&self, key: &str) -> String {
        format!("ctx-{key}-{self:?}")
    }
}

#[test]
fn menu_focus_identifies_the_chat_and_action() {
    let open = Item::Act(ActionId::Open);
    assert_ne!(open.focus_id("a:1"), open.focus_id("a:2"));
    assert_ne!(open.focus_id("a:1"), Item::Act(ActionId::Resume).focus_id("a:1"));
    assert_ne!(Item::To("a".into()).focus_id("c:1"), Item::To("b".into()).focus_id("c:1"));
}

struct Row {
    item: Item,
    title: String,
    icon: String,
    cap: Option<&'static str>,
    disabled: bool,
    danger: bool,
    /// v2: "This continues..." and "Not the same topic" sit apart, after a rule.
    thread: bool,
    /// Start fresh and Resume: what it costs right now ("about 91k").
    cost: Option<String>,
}

impl BoardView {
    pub fn open_menu(&mut self, key: String, at: Point<Pixels>, cx: &mut gpui::Context<Self>) {
        self.plan_open = false;
        self.select(Some(key.clone()), cx);
        self.menu = Some((key, at));
        cx.notify();
    }

    pub(crate) fn close_card_menu(&mut self, window: &mut gpui::Window, cx: &mut gpui::Context<Self>) {
        self.menu = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn ctx_menu(&self, c: &Ctx, w: f32, h: f32) -> impl IntoElement {
        let t = c.t;
        let cx = c.cx;
        let scrim = div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_card_menu(window, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, _, window, cx| this.close_card_menu(window, cx)));
        let Some((key, at)) = &self.menu else { return scrim };
        let Some(s) = c.app.snap.session(key) else { return scrim };

        // Where its terminal opens comes first (a tab, a window, a floating sheet), then the rest.
        let places = !s.is_acp()
            && (s.background() || !s.alive)
            && !c.app.snap.machine(&s.machine).is_some_and(|m| m.is_offline());
        let mut rows: Vec<Row> = Vec::new();
        if let Some(j) = c.app.snap.master_jobs.iter().find(|j| j.master.matches(key)) {
            rows.push(Row {
                item: Item::Master(j.id.clone()),
                title: "Open job".into(),
                icon: "list".into(),
                cap: None,
                disabled: false,
                danger: false,
                thread: false,
                cost: None,
            });
        }
        for a in acts::for_session(s, &c.app.snap, c.now) {
            if places && matches!(a.id, ActionId::Terminal | ActionId::ResumeOpen) {
                continue;
            }
            if a.id == ActionId::Continue {
                for m in c.app.snap.other_machines(&s.machine) {
                    let title = format!("Continue on {}", m.label);
                    rows.push(Row {
                        item: Item::To(m.name.clone()),
                        title,
                        icon: "cont".into(),
                        cap: None,
                        disabled: false,
                        danger: false,
                        thread: false,
                        cost: None,
                    });
                }
                continue;
            }
            let cap = a.key.as_deref().and_then(keycap).filter(|_| !a.disabled);
            let warm = s.cache_left(c.now) > 0;
            let cost = s.cost.as_ref().filter(|_| !a.disabled).and_then(|k| match a.id {
                ActionId::Fresh => Some(k.fresh.total),
                ActionId::Resume | ActionId::ResumeOpen => Some(if warm { k.resume.warm } else { k.resume.cold }),
                _ => None,
            });
            let cost = cost.map(|n| format!("about {}", sb_core::fmt::k(n.max(0.).round() as u64)));
            rows.push(Row {
                item: Item::Act(a.id),
                title: a.title.clone(),
                icon: a.icon.clone(),
                cap,
                disabled: a.disabled,
                danger: a.danger,
                thread: a.id.is_thread(),
                cost,
            });
        }
        let costs = rows.iter().any(|r| r.cost.is_some());
        // A rule before the first danger row and before the thread rows (never at the top).
        let rule_at = |rows: &[Row], f: fn(&Row) -> bool| rows.iter().position(f).filter(|i| *i > 0);
        let danger_at = rule_at(&rows, |r| r.danger);
        let thread_at = rule_at(&rows, |r| r.thread);
        let seps = danger_at.iter().chain(thread_at.iter()).collect::<std::collections::HashSet<_>>().len();
        let scale = ui::text_scale(c.app.settings.ui_text_scale);
        let (width, row_height) = menu_size(w, scale);
        let flags = s.is_claude() && c.app.snap.agent_has(s, "relaunch") != Some(false);
        let menu_h = rows.len() as f32 * row_height
            + seps as f32 * 9.
            + 12.
            + if places { 3. * 30. + 9. } else { 0. }
            + if flags { row_height + 9. } else { 0. }
            + if costs { 48. } else { 0. };
        let x = f32::from(at.x).min(w - width - 8.).max(8.);
        let (y, max_height) = vertical_bounds(f32::from(at.y), h, menu_h);

        let mut menu = div()
            .id("ctx-menu")
            .absolute()
            .left(px(x))
            .top(px(y))
            .max_h(px(max_height))
            .overflow_y_scroll()
            .w(px(width))
            .p(px(6.))
            .rounded(px(ui::R_POP))
            .border_1()
            .border_color(t.line2)
            .bg(t.panel2)
            .shadow(t.drop())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col();
        if places {
            menu = menu
                .children(self.place_rows(c, key, "ctx-place"))
                .child(div().my(px(4.)).mx(px(4.)).h(px(1.)).bg(t.rule));
        }
        let fk = key.clone();
        let hover = t.hover;
        if flags {
            menu = menu
                .child(
                    ui::focusable(div().id("ctx-flags"), &t)
                        .track_focus(&self.menu_focus)
                        .flex_none()
                        .role(gpui::Role::Button)
                        .aria_label("Flags")
                        .h(px(row_height))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .rounded(px(ui::R_ITEM))
                        .text_size(ui::font(13.))
                        .text_color(t.ink)
                        .cursor_pointer()
                        .hover(move |st| st.bg(hover))
                        .child(ui::icon("flag", 15., t.faint))
                        .child(ui::line("Flags").flex_1())
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.close_card_menu(window, cx);
                            this.open_flags(fk.clone(), cx);
                        })),
                )
                .child(div().my(px(4.)).mx(px(4.)).h(px(1.)).bg(t.rule));
        }
        for (i, Row { item, title, icon, cap, disabled, danger, cost, .. }) in rows.into_iter().enumerate() {
            if Some(i) == danger_at || Some(i) == thread_at {
                menu = menu.child(div().my(px(4.)).mx(px(4.)).h(px(1.)).bg(t.rule));
            }
            let ink = if disabled {
                t.faint
            } else if danger {
                t.bad
            } else {
                t.ink
            };
            let ic = if danger { t.bad } else { t.faint };
            let hover = t.hover;
            let k = key.clone();
            let icon_el = match &item {
                Item::To(m) => ui::machine_icon(m, 15., ic),
                Item::Master(_) | Item::Act(_) => ui::icon(&icon, 15., ic),
            };
            menu = menu.child(
                ui::focusable(div().id(SharedString::from(item.focus_id(key))), &t)
                    .flex_none()
                    .role(gpui::Role::Button)
                    .aria_label(if disabled { format!("{title}, unavailable") } else { title.to_string() })
                    .h(px(row_height))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(ui::R_ITEM))
                    .text_size(ui::font(13.))
                    .text_color(ink)
                    .when(!disabled, |d| d.cursor_pointer().hover(move |st| st.bg(hover)))
                    .child(icon_el)
                    .child(ui::line(title).flex_1())
                    .when_some(cost, |d, c| {
                        d.child(div().flex_none().text_size(ui::font(12.)).text_color(t.faint).child(c))
                    })
                    .when_some(cap, |d, k| d.child(ui::kbd(&t, k)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        if disabled {
                            return;
                        }
                        this.close_card_menu(window, cx);
                        match &item {
                            Item::To(to) => {
                                let (k, to) = (k.clone(), to.clone());
                                this.app.update(cx, |s, cx| s.continue_on(&k, &to, cx));
                            }
                            Item::Master(id) => this.open_master(id.clone(), window, cx),
                            Item::Act(id) => this.run_action(*id, k.clone(), cx),
                        }
                        cx.notify();
                    })),
            );
        }
        if costs {
            // Where the numbers come from: the detail sheet (open beside the menu) has "How is this estimated?".
            menu = menu.child(div().mt(px(4.)).mx(px(4.)).h(px(1.)).bg(t.rule)).child(
                ui::wrap("Costs in tokens, for the cache as it is right now. The details sheet explains how they're estimated.")
                    .px(px(8.))
                    .pt(px(6.))
                    .pb(px(2.))
                    .text_size(ui::font(11.5))
                    .line_height(gpui::relative(1.35))
                    .text_color(t.faint),
            );
        }
        scrim.child(menu)
    }
}

#[test]
fn a_long_chat_menu_scrolls_inside_the_window() {
    assert_eq!(vertical_bounds(300., 480., 900.), (8., 464.));
    assert_eq!(vertical_bounds(430., 480., 200.), (272., 200.));
    assert_eq!(vertical_bounds(40., 480., 200.), (40., 432.));
}

#[cfg(test)]
#[gpui::test]
fn closing_the_card_menu_returns_focus_to_the_board(cx: &mut gpui::TestAppContext) {
    let _app = cx.update(crate::state::init_for_test);
    let w = cx.add_window(|window, cx| BoardView::new(None, window, cx));
    w.update(cx, |view, window, cx| {
        view.menu = Some(("desk:chat".into(), gpui::point(px(8.), px(8.))));
        window.focus(&view.menu_focus, cx);
        view.close_card_menu(window, cx);
        assert!(view.menu.is_none());
        assert!(view.focus.is_focused(window));
    })
    .unwrap();
}
