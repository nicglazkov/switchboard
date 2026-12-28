//! The two-step stop: the first click morphs the button into "Confirm stop" with a visible three-second countdown and
//! a draining bar; it puts itself back when the time runs out, on Esc, or on a click anywhere else. Never "click again
//! to stop". A confirmed stop shows nothing more: the chat's row settles with the quiet ones.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div, px, relative,
};

use crate::ui;
use crate::view::{BoardView, Ctx};

/// How long the confirm stays armed.
pub const ARM_SECS: f64 = 3.0;

/// How long "Confirm stop" ignores clicks after it appears: it comes up under the pointer, where the second half of a
/// double-click would land on it.
pub const GUARD_SECS: f64 = 0.4;

/// A click on "Confirm stop", armed for `armed` seconds, counts.
pub fn confirm_counts(armed: f64) -> bool {
    (GUARD_SECS..ARM_SECS).contains(&armed)
}

#[derive(Clone, Debug)]
pub struct Armed {
    pub id: String,
    pub at: f64,
}

impl BoardView {
    pub fn armed(&self, id: &str, now: f64) -> Option<f64> {
        self.stop_armed.as_ref().filter(|a| a.id == id && now - a.at < ARM_SECS).map(|a| now - a.at)
    }

    /// Puts an armed Stop back (Esc, a click elsewhere). True when one was armed.
    pub fn disarm_stop(&mut self) -> bool {
        self.stop_armed.take().is_some()
    }

    /// Arms `id`, and redraws on each whole second so the number steps evenly (3, 2, 1) until it runs out; then it
    /// reverts by itself.
    pub fn arm_stop(&mut self, id: String, cx: &mut Context<Self>) {
        let at = crate::state::AppState::now();
        self.stop_armed = Some(Armed { id: id.clone(), at });
        cx.spawn(async move |this, cx| {
            for k in 1..=(ARM_SECS as u32) {
                let wait = (at + k as f64 - crate::state::AppState::now()).max(0.);
                cx.background_executor().timer(Duration::from_secs_f64(wait)).await;
                let gone = this
                    .update(cx, |v, cx| {
                        let still = v.stop_armed.as_ref().is_some_and(|a| a.id == id && a.at == at);
                        if still && crate::state::AppState::now() - at >= ARM_SECS {
                            v.stop_armed = None;
                        }
                        cx.notify();
                        !still
                    })
                    .unwrap_or(true);
                if gone {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// A Stop button for `id`. The second click (while armed) runs `go`.
    pub fn stop_btn(
        &self,
        c: &Ctx,
        id: String,
        label: &str,
        go: impl Fn(&mut BoardView, &mut Context<BoardView>) + 'static,
    ) -> AnyElement {
        let t = c.t;
        let el = SharedString::from(format!("stop-{id}"));
        match self.armed(&id, c.now) {
            Some(gone) => {
                let left = (ARM_SECS - gone).ceil().max(1.) as i64;
                let bad = t.bad;
                let start = self.stop_armed.as_ref().map(|a| a.at).unwrap_or(0.);
                let frac0 = (1. - gone / ARM_SECS).clamp(0., 1.) as f32;
                let calm = crate::acct_ui::reduce_motion();
                let button = ui::focusable(div().id(el), &t)
                    .role(gpui::Role::Button)
                    .aria_label(format!("Confirm stop, {left} seconds remaining"))
                    .flex_none()
                    .relative()
                    .h(crate::ui::font(28.))
                    .pl(px(11.))
                    .pr(px(5.))
                    .gap(px(8.))
                    .flex()
                    .items_center()
                    .rounded(px(ui::R_CTRL))
                    .overflow_hidden()
                    .bg(bad)
                    .text_size(ui::font(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(gpui::white())
                    .cursor_pointer()
                    .on_mouse_down_out(c.cx.listener(|this, _, _, cx| {
                        if this.disarm_stop() {
                            cx.notify();
                        }
                    }))
                    .child("Confirm stop")
                    .child(
                        div()
                            .size(px(18.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(gpui::white().alpha(0.22))
                            .text_size(ui::font(11.5))
                            .font_weight(FontWeight::BOLD)
                            .child(left.to_string()),
                    )
                    .children((!calm).then(|| {
                        div()
                            .absolute()
                            .left_0()
                            .bottom_0()
                            .h(px(2.))
                            .w_full()
                            .bg(gpui::white().alpha(0.55))
                            .with_animation(
                                SharedString::from(format!("drain-{start}")),
                                Animation::new(Duration::from_millis(((ARM_SECS - gone) * 1000.) as u64)),
                                move |d, k| d.w(relative(frac0 * (1. - k))),
                            )
                    }))
                    .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        // Too soon after the first click (a double-click), or just timed out: nothing stops.
                        let now = crate::state::AppState::now();
                        if !this.stop_armed.as_ref().is_some_and(|a| confirm_counts(now - a.at)) {
                            return;
                        }
                        this.stop_armed = None;
                        go(this, cx);
                        cx.notify();
                    }));
                if calm {
                    return button.into_any_element();
                }
                button
                    .with_animation(
                        SharedString::from(format!("morph-{start}")),
                        Animation::new(ui::FADE),
                        move |d, k| d.bg(bad.alpha(0.35 + 0.65 * k)),
                    )
                    .into_any_element()
            }
            None => ui::line_btn(&t, el, 28.)
                .px(px(11.))
                .text_size(ui::font(12.5))
                .child(ui::icon("stop", 13., t.dim))
                .child(label.to_string())
                .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.arm_stop(id.clone(), cx);
                }))
                .into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::confirm_counts;

    #[test]
    fn a_double_click_on_stop_does_not_confirm_it() {
        assert!(!confirm_counts(0.0));
        assert!(!confirm_counts(0.25), "the second click of a double-click");
        assert!(confirm_counts(0.4));
        assert!(confirm_counts(2.9));
        assert!(!confirm_counts(3.0), "the countdown ran out");
    }
}
