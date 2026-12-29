//! The question about the optional settings that an earlier version turned on by itself, and the note about ones an
//! update brought. The server says when there's one and gives the words (server/options.py). It's a card in the corner,
//! only while nothing waits for the person. Otherwise, and once closed, it waits in the Notices tray. Closing the
//! question isn't an answer, and an answer on any device takes it away here too.

use std::sync::Arc;

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, ScrollHandle,
    StatefulInteractiveElement, Styled, div, prelude::*, px, relative,
};
use sb_core::api::{ApiOptional, ApiSetupOption, ApiSetupOptions};

use crate::state::AppState;
use crate::ui;
use crate::view::{BoardView, CORNER_W, Ctx};

#[derive(Default)]
pub struct Optional {
    /// What the board said the words below were read for.
    of: Option<ApiOptional>,
    card: Arc<()>,
    got: Option<ApiSetupOptions>,
    /// The rows of the question: a setting turned off here keeps its row, so it can be turned on again.
    rows: Vec<ApiSetupOption>,
    /// Opened from the tray: it shows although something waits.
    opened: bool,
    /// An answer is on its way.
    busy: bool,
    scroll: ScrollHandle,
}

/// The settings asked about, and the ones already listed that no longer are.
fn rows(got: &ApiSetupOptions, before: &[ApiSetupOption]) -> Vec<ApiSetupOption> {
    let Some(ask) = &got.ask else { return Vec::new() };
    let listed = |k: &String| ask.keys.contains(k) || before.iter().any(|o| &o.key == k);
    got.options.iter().filter(|o| listed(&o.key)).cloned().collect()
}

/// Whether the card is on screen: never over a dialog, and by itself only when no chat waits and it wasn't closed.
fn shows(dialog: bool, waiting: bool, closed: bool, opened: bool) -> bool {
    !dialog && (opened || (!waiting && !closed))
}

impl AppState {
    /// There's a question or a note, in the corner or the tray.
    pub fn optional_waits(&self) -> bool {
        self.optional.got.as_ref().is_some_and(|g| g.ask.is_some() || g.news.is_some())
    }

    /// The board was read: fetches the words when what is to be brought up changed, and forgets them once it's settled.
    pub fn take_optional(&mut self, cx: &mut Context<Self>) {
        if self.optional.of == self.snap.optional {
            return;
        }
        // Do not leave a previous notice clickable while reading a new one.
        self.optional.busy = false;
        self.optional.card = Arc::new(());
        self.optional.got = None;
        self.optional.of = self.snap.optional.clone();
        if self.optional.of.is_none() {
            self.optional = Optional::default();
            if std::mem::take(&mut self.settings.optional_closed) {
                self.save_settings();
            }
            cx.notify();
            return;
        }
        let asked = self.optional.card.clone();
        let core = self.page_core.clone();
        self.call(
            cx,
            move |_| core.options(),
            move |st, res, cx| {
                if !Arc::ptr_eq(&st.optional.card, &asked) {
                    return;
                }
                match res {
                    Ok(got) => {
                        st.optional.rows = rows(&got, &st.optional.rows);
                        st.optional.card = Arc::new(());
                        st.optional.got = Some(got);
                    }
                    Err(e) => {
                        log::info!("optional settings: {e}");
                        st.optional.of = None; // the next read of the board tries again
                    }
                }
                cx.notify();
            },
        );
    }

    /// Closed without an answer: from here it waits in the tray.
    fn close_optional(&mut self, cx: &mut Context<Self>) {
        self.optional.opened = false;
        self.settings.optional_closed = true;
        self.save_settings();
        cx.notify();
    }

    fn open_optional(&mut self, cx: &mut Context<Self>) {
        self.optional.opened = true;
        cx.notify();
    }

    /// One setting on its own. It's saved right away and the question about the others stays.
    fn switch_optional(&mut self, key: String, on: bool, cx: &mut Context<Self>) {
        self.save_optional(move |core| core.set_option(&key, on), false, cx);
    }

    fn save_optional(
        &mut self,
        save: impl FnOnce(&sb_core::Core) -> Result<(), sb_core::CoreError> + Send + 'static,
        settles: bool,
        cx: &mut Context<Self>,
    ) {
        if self.optional.busy {
            return;
        }
        let core = self.page_core.clone();
        let shown = self.optional.card.clone();
        self.optional.busy = true;
        self.call(
            cx,
            move |_| save(&core).map(|_| core.options()),
            move |st, res, cx| {
                if !Arc::ptr_eq(&st.optional.card, &shown) {
                    return;
                }
                st.optional.busy = false;
                match res {
                    Ok(got) => {
                        st.optional.card = Arc::new(());
                        match got {
                            Ok(got) => {
                                st.optional.rows = rows(&got, &st.optional.rows);
                                st.optional.got = Some(got);
                            }
                            Err(e) => {
                                log::info!("refresh after saving optional settings: {e}");
                                st.optional.got = None;
                                st.optional.of = None;
                            }
                        }
                        if settles {
                            st.optional.opened = false;
                            st.settings.optional_closed = false;
                            st.save_settings();
                        }
                        st.load_prefs(|_, _| {}, cx); // Settings shows the same switches
                    }
                    Err(e) => st.toast("Couldn't confirm your answer", Some(e.to_string()), true, cx),
                }
                cx.notify();
            },
        );
        cx.notify();
    }
}

impl BoardView {
    /// The card, when it may show now.
    pub fn optional_card(&self, c: &Ctx) -> Option<AnyElement> {
        let app = c.app;
        let o = &app.optional;
        let got = o.got.as_ref().filter(|_| app.optional_waits())?;
        let dialog = self.setup.is_some()
            || app.trust_ask.is_some()
            || app.busy_ask.is_some()
            || self.confirm.is_some()
            || self.flags.is_some()
            || !self.overlay.is_none();
        let waiting = app.snap.sessions().into_iter().any(|s| !s.stale && !app.is_hidden(&s.key) && s.needs_you(c.now));
        let closed = app.settings.optional_closed && got.ask.is_some(); // the note goes for good when it's closed
        if !shows(dialog, waiting, closed, o.opened) {
            return None;
        }
        let (t, cx) = (c.t, c.cx);
        let (title, text) = match (&got.ask, &got.news) {
            (Some(a), _) => (a.title.clone(), a.text.clone()),
            (_, Some(n)) => (n.title.clone(), n.text.clone()),
            _ => return None,
        };
        let dismiss = o.card.clone();
        let head = div()
            .flex()
            .items_start()
            .gap(px(8.))
            .child(
                ui::wrap(title)
                    .flex_1()
                    .min_w_0()
                    .text_size(crate::ui::font(13.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.ink),
            )
            .child(ui::icon_btn(&t, "optional-x", "x", 24.).aria_label("Dismiss").on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    if !Arc::ptr_eq(&this.app.read(cx).optional.card, &dismiss) {
                        return;
                    }
                    this.app.update(cx, |s, cx| match s.optional.got.as_ref().is_some_and(|g| g.ask.is_some()) {
                        true => s.close_optional(cx),
                        false => s.save_optional(|core| core.seen_options(), true, cx),
                    });
                },
            )));
        let mut card = div()
            .id("optional-card")
            .relative()
            .w(px(CORNER_W))
            .p(px(12.))
            .rounded(px(ui::R_CARD))
            .border_1()
            .border_color(t.line2)
            .bg(t.panel2)
            .shadow(t.drop())
            .occlude()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(head)
            .children(text.lines().map(|l| {
                ui::wrap(l.to_string()).text_size(crate::ui::font(12.)).line_height(relative(1.45)).text_color(t.dim)
            }));
        if let Some(a) = &got.ask {
            let list = o.rows.iter().enumerate().map(|(i, r)| {
                let (key, on) = (r.key.clone(), r.on);
                let card = o.card.clone();
                let sw = ui::switch(&t, gpui::SharedString::from(format!("optional-{}", r.key)), on, o.busy)
                    .aria_label(r.label.clone())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if !Arc::ptr_eq(&this.app.read(cx).optional.card, &card) {
                            return;
                        }
                        let key = key.clone();
                        this.app.update(cx, |s, cx| s.switch_optional(key, !on, cx));
                    }));
                div().px(px(10.)).py(px(9.)).when(i > 0, |d| d.border_t_1().border_color(t.line)).child(ui::option_row(
                    &t,
                    r.label.clone(),
                    format!("{} {}", r.does, r.sends),
                    if r.usage.is_empty() { "Uses none of your plan.".to_string() } else { r.usage.clone() },
                    sw.into_any_element(),
                ))
            });
            let answer = |keep: bool| {
                let card = o.card.clone();
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if !Arc::ptr_eq(&this.app.read(cx).optional.card, &card) {
                        return;
                    }
                    this.app.update(cx, |s, cx| s.save_optional(move |core| core.answer_options(keep), true, cx));
                })
            };
            card = card
                .child(
                    div()
                        .relative()
                        .rounded(px(ui::R_CTRL))
                        .border_1()
                        .border_color(t.line)
                        .bg(t.panel)
                        .child(
                            div()
                                .id("optional-list")
                                .max_h(px(260.))
                                .overflow_y_scroll()
                                .track_scroll(&o.scroll)
                                .children(list),
                        )
                        .child(ui::scrollbar(&o.scroll)),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .when(o.busy, |d| d.opacity(0.6))
                        .child(ui::line_btn(&t, "optional-keep", 28.).child(a.keep.clone()).on_click(answer(true)))
                        .child(ui::line_btn(&t, "optional-off", 28.).child(a.off.clone()).on_click(answer(false))),
                );
        } else if let Some(n) = &got.news {
            let seen = o.card.clone();
            card =
                card.child(div().flex().child(ui::line_btn(&t, "optional-done", 28.).child(n.done.clone()).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if !Arc::ptr_eq(&this.app.read(cx).optional.card, &seen) {
                            return;
                        }
                        this.app.update(cx, |s, cx| s.save_optional(|core| core.seen_options(), true, cx));
                    }),
                )));
        }
        Some(ui::rise(card, "optional-in"))
    }

    /// Its row in the Notices tray. There's no Ignore: only an answer takes it away.
    pub fn optional_row(&self, c: &Ctx) -> Option<AnyElement> {
        let got = c.app.optional.got.as_ref()?;
        let title = got.ask.as_ref().map(|a| &a.title).or(got.news.as_ref().map(|n| &n.title))?.clone();
        let t = c.t;
        Some(
            div()
                .mx(px(6.))
                .px(px(10.))
                .py(px(9.))
                .flex()
                .items_center()
                .gap(px(10.))
                .child(ui::icon("info", 15., t.dim))
                .child(
                    ui::wrap(title)
                        .flex_1()
                        .min_w_0()
                        .text_size(crate::ui::font(12.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(t.ink),
                )
                .child(
                    ui::line_btn(&t, "tray-optional", 26.)
                        .text_size(crate::ui::font(12.5))
                        .aria_label("Review settings")
                        .child("Review settings")
                        .on_click(c.cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.notices_open = false;
                            this.app.update(cx, |s, cx| s.open_optional(cx));
                        })),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_saved_answer_stands_if_the_follow_up_read_fails(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |a, cx| {
            a.optional.got = Some(ApiSetupOptions { news: Some(Default::default()), ..Default::default() });
            a.optional.opened = true;
            a.save_optional(|_| Ok(()), true, cx);
        });
        cx.run_until_parked();
        app.read_with(cx, |a, _| {
            assert!(!a.optional_waits() && !a.optional.busy && !a.optional.opened);
            assert!(!a.toasts.iter().any(|t| t.title.contains("answer")));
        });
    }

    #[gpui::test]
    fn another_home_cannot_answer_or_dismiss_the_previous_notice(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |a, _| {
            a.paired_home(Some("first"));
            a.optional.got = Some(ApiSetupOptions { news: Some(Default::default()), ..Default::default() });
            let card = a.optional.card.clone();
            a.settings.optional_closed = true;
            assert!(a.optional_waits());
            a.paired_home(Some("second"));
            assert!(!Arc::ptr_eq(&a.optional.card, &card));
            assert!(!a.optional_waits());
            assert!(!a.settings.optional_closed);
        });
    }

    #[test]
    fn it_never_covers_something_that_waits() {
        assert!(shows(false, false, false, false));
        assert!(!shows(false, true, false, false), "a chat waits for an answer");
        assert!(!shows(false, false, true, false), "closed, so it's in the tray");
        assert!(shows(false, true, true, true), "opened from the tray");
        assert!(!shows(true, false, false, true), "a dialog is up");
    }

    #[test]
    fn a_setting_turned_off_in_the_card_keeps_its_row() {
        let got = |ask: &str, on: bool| -> ApiSetupOptions {
            serde_json::from_str(&format!(
                r#"{{"options":[{{"key":"a","label":"A","on":{on}}},{{"key":"b","label":"B","on":true}},{{"key":"c","label":"C"}}],
                "ask":{{"keys":{ask},"title":"T","text":"X","keep":"K","off":"O"}},"news":null}}"#
            ))
            .unwrap()
        };
        let first = rows(&got(r#"["a","b"]"#, true), &[]);
        let then = rows(&got(r#"["b"]"#, false), &first);
        assert_eq!(then.iter().map(|o| (o.key.as_str(), o.on)).collect::<Vec<_>>(), [("a", false), ("b", true)]);
        let old: ApiSetupOptions =
            serde_json::from_str(r#"{"options":[{"key":"a","label":"A","on":true}],"new":[]}"#).unwrap();
        assert!(rows(&old, &first).is_empty(), "an older server asks nothing");
    }
}
