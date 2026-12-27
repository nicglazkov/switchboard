//! The New sheet as one small box at the bottom of the harbor: a message, the account, where it goes, Start. It's the
//! same sheet with the same defaults and the same start, drawn smaller; "More" opens it whole.

use super::*;
use crate::acct_ui as au;
use crate::view::StartNew;

const ROWS: (usize, usize) = (1, 6);
pub const ASK: &str = "What should the next chat do?";

impl NewSheet {
    pub fn quick(app: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> NewSheet {
        let mut s = NewSheet::new(app, None, window, cx);
        s.quick = true;
        // You stay in the harbor and see it sail.
        s.open_term = false;
        s.msg.update(cx, |m, cx| m.set_placeholder(ASK, window, cx));
        s
    }

    /// Shows it as the whole sheet from now on, with everything typed and picked so far.
    pub fn whole(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quick = false;
        self.open_term = true;
        self.msg.update(cx, |m, cx| m.set_placeholder(EMPTY_ASK, window, cx));
        cx.notify();
    }

    pub fn is_sending(&self) -> bool {
        self.sending
    }

    pub fn message_focused(&self, window: &Window, cx: &App) -> bool {
        self.msg.focus_handle(cx).is_focused(window)
    }

    /// Writes the draft now, for a sheet that opens in this one's place.
    pub fn flush_draft(&mut self, cx: &mut Context<Self>) {
        self.keep_draft(cx);
        if let (false, Some(p)) = (self.sending, &self.draft_path) {
            self.draft_saved.save(p);
        }
    }

    /// Enter in the box. Unlike in the sheet, nothing typed starts nothing: Enter is too easy to press.
    /// After a start that got no answer the chat may well be running, so then only the button sends it again.
    pub fn start_quick(&mut self, clicked: bool, window: &mut Window, cx: &mut Context<Self>) {
        let typed = !self.msg.read(cx).value().trim().is_empty();
        if typed && self.trust_ask.is_none() && (clicked || !self.in_doubt(cx)) {
            self.start(window, cx);
        }
    }

    /// The last start of this message got no answer, now or before the box was opened.
    pub(super) fn in_doubt(&self, cx: &App) -> bool {
        self.unsure || (self.agy_on(cx) && self.agy_doubt(&self.msg.read(cx).value(), cx).is_some())
    }

    /// The box sent its message: it's no draft any more, so a New sheet opened meanwhile can't start it again.
    pub(super) fn quick_sent(&mut self) {
        self.drop_draft();
    }

    /// The start failed. The box may be out of sight, so what shows says it too.
    pub(super) fn quick_failed(&mut self, why: String, cx: &mut Context<Self>) {
        self.keep_draft(cx);
        cx.emit(SheetEvent::Failed(why));
    }

    pub(super) fn quick_box(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = Theme::get(cx);
        if self.msg_rows != ROWS {
            self.msg_rows = ROWS;
            self.msg.update(cx, |m, cx| m.set_auto_grow(ROWS.0, ROWS.1, cx));
        }
        let focused = self.message_focused(window, cx);
        let menu = self.app.read(cx).model_menu();
        let ready = self.can_start(cx) && self.msg_len > 0;
        let bad = self.offline(cx);
        let place = self.where_text(cx);
        let doubt = self.in_doubt(cx);
        // A start left open in the New sheet comes back with its agent, which has no accounts to pick from.
        let agy = self.acp(cx).map(|agent| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_color(t.dim)
                .child(au::outline_mark(&t, agent, 14., t.dim))
                .child(agent.name())
                .into_any_element()
        });
        let maybe = sb_core::talk::MAYBE_STARTED;
        let said = match &self.error {
            Some(e) if self.unsure => Some(if e == maybe {
                e.clone()
            } else {
                format!("Switchboard couldn't confirm that the chat started. {e} Check the board before trying again.")
            }),
            Some(e) => Some(format!("Couldn't start the chat. {e} Check the computer and agent, then try again.")),
            None => (agy.is_some() && doubt && !self.sending).then(|| maybe.to_string()),
        };
        let start = ui::primary_btn(&t, "hb-start", 32.)
            .role(gpui::Role::Button)
            .aria_label("Start the chat")
            .when(!ready, |d| d.opacity(ui::OFF))
            .child(match self.sending {
                true => "Starting",
                false if doubt => "Start again",
                false => "Start",
            })
            .on_click(cx.listener(|s, _: &ClickEvent, window, cx| s.start_quick(true, window, cx)));
        let more = ui::ghost(&t, "hb-more", None, None)
            .h(px(32.))
            .min_w_0()
            .flex_shrink(1.)
            .role(gpui::Role::Button)
            .aria_label(format!("{place}. Choose computer, folder and more"))
            .tooltip(ui::tip_text("Choose computer, folder and more"))
            .child(ui::line(place).text_color(if bad { t.bad } else { t.dim }))
            .child(ui::icon("down", 11., t.faint))
            .on_click(cx.listener(|s, _: &ClickEvent, _, cx| {
                if !s.sending {
                    cx.emit(SheetEvent::More)
                }
            }));
        div()
            .id("harbor-box")
            .key_context("HarborBox")
            .role(gpui::Role::Group)
            .aria_label("New chat")
            .on_action(cx.listener(|s, _: &StartNew, window, cx| s.start_quick(false, window, cx)))
            .w_full()
            .rounded(px(ui::R_SHEET))
            .bg(t.panel)
            .border_1()
            .border_color(if focused { t.accent } else { t.line2 })
            .shadow(t.lift())
            .p(px(10.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .px(px(6.))
                    .pt(px(4.))
                    .text_size(px(14.))
                    .line_height(relative(1.5))
                    .text_color(t.ink)
                    .child(gpui_base::Textarea::new(&self.msg)),
            )
            .children(said.map(|e| ui::wrap(e).px(px(6.)).text_size(px(12.5)).text_color(t.bad)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .children(agy.or_else(|| self.switcher(&t, &menu, cx)))
                    .child(more)
                    .child(div().flex_1())
                    .child(start),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn enter_twice_starts_one_chat(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        cx.update(|cx| {
            let raw = include_str!("../../sb-core/tests/fixtures/api_sessions.json");
            let snap = sb_core::model::normalize(&serde_json::from_str(raw).unwrap(), AppState::now());
            app.update(cx, |s, _| s.snap = snap);
        });
        let dir = crate::testdir::path("sb-quick");
        let draft = dir.join("new-draft.json");
        let w = cx.add_window(|window, cx| NewSheet::quick(app.clone(), window, cx));
        cx.run_until_parked();
        let text = "Fix the build";
        w.update(cx, |s, window, cx| {
            let on = s.app.read(cx).snap.machines.iter().find(|m| !m.is_offline()).unwrap().name.clone();
            s.set_machine(on, cx);
            s.draft_path = Some(draft.clone());
            s.start_quick(false, window, cx);
            assert!(!s.sending, "nothing typed, nothing started");
            s.msg.update(cx, |m, cx| m.set_value(text, window, cx));
        })
        .unwrap();
        cx.run_until_parked();
        w.update(cx, |s, window, cx| {
            s.start_quick(false, window, cx);
            assert!(s.sending);
            assert!(!s.can_start(cx), "a second Enter finds nothing to start");
            assert_eq!(Draft::load(&draft, AppState::now()), None, "and a New sheet opened now doesn't offer it");
        })
        .unwrap();
        // There's no server in a test, so it fails: the words are still there, and can be sent again.
        cx.run_until_parked();
        w.update(cx, |s, window, cx| {
            assert!(!s.sending && s.error.is_some());
            assert_eq!(s.msg.read(cx).value().to_string(), text);
            // No answer at all: it may be running, so Enter alone doesn't start another.
            assert!(s.unsure);
            s.start_quick(false, window, cx);
            assert!(!s.sending);
            s.start_quick(true, window, cx);
            assert!(s.sending);
        })
        .unwrap();
        cx.run_until_parked();
        crate::save::wait(Duration::from_secs(20));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
