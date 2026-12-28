//! What a model is good and bad at (#629): one sentence, then strengths beside weaknesses. The one card for every
//! place that lists models. It opens beside a row the pointer rests on, and beside the row Tab reaches.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Anchor, AnyElement, App, Bounds, Context, Div, ElementId, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Pixels, RenderOnce, SharedString, Stateful, StatefulInteractiveElement, Styled, Task, Window,
    canvas, div, prelude::*, px, relative,
};
use sb_core::accounts::{Agent, Runs};
use sb_core::api::ApiModelAbout;

use crate::theme::Theme;
use crate::ui;

const W: f32 = 340.;
/// Its height is only guessed, for a full card: it says which side has room.
const H: f32 = 290.;
const GAP: f32 = 10.;
/// How long the pointer rests on a row before its card opens.
const REST: Duration = Duration::from_millis(380);
/// How long it stays once the pointer left, so there is time to cross the gap to the card.
const LEAVE: Duration = Duration::from_millis(180);

/// A row that shows its model's card. Without a note it's the row as it was.
pub fn with_card(
    row: Stateful<Div>,
    id: impl Into<ElementId>,
    name: &str,
    runs: impl Into<Runs>,
    about: Option<&ApiModelAbout>,
) -> AnyElement {
    with_card_at(row, id, name, runs, about, None)
}

/// The same for a row whose list keeps the row's focus itself.
pub fn with_card_at(
    row: Stateful<Div>,
    id: impl Into<ElementId>,
    name: &str,
    runs: impl Into<Runs>,
    about: Option<&ApiModelAbout>,
    focus: Option<FocusHandle>,
) -> AnyElement {
    match about.filter(|a| a.usable()) {
        Some(a) => {
            let (id, name) = (id.into(), name.to_string().into());
            Carded { row, id, name, runs: runs.into(), about: a.clone(), focus }.into_any_element()
        }
        None => row.when_some(focus, |d, f| d.track_focus(&f)).into_any_element(),
    }
}

#[derive(IntoElement)]
struct Carded {
    row: Stateful<Div>,
    id: ElementId,
    name: SharedString,
    /// Who offers it.
    runs: Runs,
    about: ApiModelAbout,
    focus: Option<FocusHandle>,
}

struct Over {
    focus: FocusHandle,
    at: Rc<Cell<Bounds<Pixels>>>,
    open: bool,
    wait: Option<Task<()>>,
}

impl Over {
    /// The pointer came onto the row or the card, or left it. Only the last one said counts.
    fn hover(&mut self, on: bool, cx: &mut Context<Self>) {
        if on && self.open {
            self.wait = None;
            return;
        }
        self.wait = (on || self.open).then(|| {
            cx.spawn(async move |o, cx| {
                cx.background_executor().timer(if on { REST } else { LEAVE }).await;
                let _ = o.update(cx, |o, cx| {
                    o.open = on;
                    cx.notify();
                });
            })
        });
    }
}

impl RenderOnce for Carded {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let over = window.use_keyed_state(self.id, cx, |_, cx| Over {
            focus: cx.focus_handle().tab_index(0).tab_stop(true),
            at: Rc::default(),
            open: false,
            wait: None,
        });
        let (focus, at, open) = {
            let o = over.read(cx);
            (self.focus.clone().unwrap_or_else(|| o.focus.clone()), o.at.clone(), o.open)
        };
        let open = open || focus.is_focused(window) && window.last_input_was_keyboard();
        let seen = at.clone();
        self.row
            .relative()
            .track_focus(&focus)
            .on_hover({
                let over = over.clone();
                move |on, _, cx| over.update(cx, |o, cx| o.hover(*on, cx))
            })
            .child(canvas(move |b, _, _| seen.set(b), |_, _, _, _| {}).absolute().inset_0())
            .when(open, |d| {
                let t = Theme::get(cx);
                let win = window.viewport_size();
                let (x, y, side) = place(at.get(), f32::from(win.width), f32::from(win.height));
                d.child(
                    gpui::deferred(
                        gpui::anchored()
                            .position(gpui::point(px(x), px(y)))
                            .anchor(if side == Side::Over { Anchor::BottomLeft } else { Anchor::TopLeft })
                            .snap_to_window_with_margin(px(8.))
                            // Beside the row it can be pointed at and stays. Under or over it, it would keep
                            // the pointer from the rows it covers.
                            .child(
                                div().id("model-card").child(card(&t, &self.name, self.runs, &self.about)).when(
                                    side == Side::Beside,
                                    |d| {
                                        d.occlude().on_hover(move |on, _, cx| over.update(cx, |o, cx| o.hover(*on, cx)))
                                    },
                                ),
                            ),
                    )
                    .with_priority(3),
                )
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Beside,
    Under,
    Over,
}

/// Where the card goes: right of the row, else left of it, else under it, else over it. Never on the row itself.
/// Over the row it's the card's bottom left corner.
fn place(row: Bounds<Pixels>, win_w: f32, win_h: f32) -> (f32, f32, Side) {
    let (l, r) = (f32::from(row.left()), f32::from(row.right()));
    let (top, bottom) = (f32::from(row.top()), f32::from(row.bottom()));
    if r + GAP + W + 8. <= win_w {
        (r + GAP, top, Side::Beside)
    } else if l - GAP - W >= 8. {
        (l - GAP - W, top, Side::Beside)
    } else if bottom + 4. + H + 8. <= win_h || top < win_h - bottom {
        (l, bottom + 4., Side::Under)
    } else {
        (l, top - 4., Side::Over)
    }
}

/// The icon before a model's name: who makes it, else the provider it belongs to. Another API's model of a maker that
/// isn't known has none.
fn whose(t: &Theme, name: &str, runs: &Runs) -> Option<Div> {
    let own = !matches!(runs, Runs::OwnApi | Runs::Agent(Agent::Silk));
    crate::provider_icons::maker(name, t.dark, 15.)
        .or_else(|| own.then(|| crate::acct_ui::outline_mark(t, runs.clone(), 15., t.dim)))
}

/// The card itself.
fn card(t: &Theme, name: &str, runs: Runs, about: &ApiModelAbout) -> Div {
    let side = |head: &'static str, ink: gpui::Hsla, points: &[String]| {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(div().text_size(crate::ui::font(12.)).font_weight(FontWeight::SEMIBOLD).text_color(ink).child(head))
            .children(points.iter().map(|p| {
                ui::wrap(p.clone()).text_size(crate::ui::font(12.5)).line_height(relative(1.35)).text_color(t.ink2)
            }))
    };
    div()
        .w(px(W))
        .rounded(px(ui::R_POP))
        .border_1()
        .border_color(t.line2)
        .bg(t.panel2)
        .shadow(t.drop())
        .flex()
        .flex_col()
        .child(
            div()
                .px(px(14.))
                .pt(px(11.))
                .pb(px(10.))
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .text_size(crate::ui::font(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.ink)
                        .children(whose(t, name, &runs))
                        .child(name.to_string()),
                )
                .child(
                    ui::wrap(about.summary.clone())
                        .text_size(crate::ui::font(12.5))
                        .line_height(relative(1.4))
                        .text_color(t.ink2),
                ),
        )
        .when(!about.strengths.is_empty(), |d| {
            d.child(
                div()
                    .mx(px(14.))
                    .py(px(10.))
                    .border_t_1()
                    .border_color(t.line)
                    .flex()
                    .items_start()
                    .gap(px(16.))
                    .child(side("Strengths", t.warm, &about.strengths))
                    .child(side("Weaknesses", t.cold, &about.weaknesses)),
            )
        })
        .children(about.checked_line().map(|l| {
            div()
                .px(px(14.))
                .pb(px(10.))
                .text_size(crate::ui::font(11.5))
                .font_weight(FontWeight::NORMAL)
                .text_color(t.faint)
                .child(l)
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(x: f32, y: f32, w: f32) -> Bounds<Pixels> {
        Bounds { origin: gpui::point(px(x), px(y)), size: gpui::size(px(w), px(30.)) }
    }

    #[test]
    fn the_card_never_covers_the_row_it_is_about() {
        assert_eq!(place(row(100., 200., 300.), 1280., 800.), (410., 200., Side::Beside));
        assert_eq!(place(row(900., 200., 300.), 1280., 800.), (550., 200., Side::Beside), "no room to the right");
        assert_eq!(place(row(100., 200., 300.), 600., 800.), (100., 234., Side::Under), "a narrow window");
        assert_eq!(place(row(100., 700., 300.), 600., 800.), (100., 696., Side::Over), "and no room under it");
    }

    #[gpui::test]
    fn it_stays_while_the_pointer_crosses_to_it(cx: &mut gpui::TestAppContext) {
        let o = cx.new(|cx| Over { focus: cx.focus_handle(), at: Rc::default(), open: false, wait: None });
        let go = |on: bool, ms: u64, cx: &mut gpui::TestAppContext| {
            o.update(cx, |o, cx| o.hover(on, cx));
            cx.executor().advance_clock(Duration::from_millis(ms));
            cx.run_until_parked();
            o.read_with(cx, |o, _| o.open)
        };
        assert!(!go(true, 200, cx), "a pointer passing by opens nothing");
        assert!(!go(false, 400, cx));
        assert!(go(true, 400, cx));
        assert!(go(false, 100, cx), "off the row, not on the card yet");
        assert!(go(true, 400, cx), "on the card");
        assert!(!go(false, 400, cx), "left both");
    }
}
