//! "Wants to start a Codex chat": the question the server asks before a chat may start another one, or write to one
//! (#627, sb_core::startask). One card, drawn on the chat's card in Needs you, in its details, and over its open page.
//! It comes and goes with the list, so an answer on another device takes it away here too.
//!
//! Neither answer is marked as the usual one, and none has the keyboard: Enter only presses a button that was reached
//! with Tab.

use gpui::{
    AnyElement, ClickEvent, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px, relative,
};
use sb_core::Session;
use sb_core::startask::{Sent, StartAsk};
use sb_core::talk::{Outcome, outcome};

use crate::state::AppState;
use crate::theme::Theme;
use crate::ui;

/// Where the card is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum At {
    /// On the chat's card in Needs you.
    Board,
    /// In the details.
    Details,
    /// Over the chat's open page. It can be folded there, as it takes room from the page.
    Page,
}

impl At {
    fn key(self) -> &'static str {
        match self {
            At::Board => "b",
            At::Details => "d",
            At::Page => "p",
        }
    }
}

/// The server's reason, which is written for the chat that asked: without its first sentence, that the title says.
fn why_not(note: &str) -> String {
    let rest = note.strip_prefix("The user said yes, but it couldn't be ").and_then(|r| r.split_once(". "));
    rest.map_or(note, |(_, why)| why).to_string()
}

impl AppState {
    /// The questions still open here: not one that was just answered, while the list doesn't know yet.
    pub fn open_starts<'a>(&self, s: &'a Session) -> Vec<&'a StartAsk> {
        s.starts.iter().filter(|a| self.start_sent.get(&a.id) != Some(&Sent::Done)).collect()
    }

    /// After a new list or an answer: an answered question that is gone is forgotten, as the same one may be asked again
    /// later. When other questions are open than before, one may have taken another's place under the pointer.
    pub fn settle_starts(&mut self) {
        let mut open: Vec<_> =
            self.snap.machines.iter().flat_map(|m| &m.sessions).flat_map(|s| &s.starts).map(|a| a.id.clone()).collect();
        self.start_sent.retain(|k, how| open.contains(k) || *how == Sent::Going);
        open.retain(|k| self.start_sent.get(k) != Some(&Sent::Done));
        self.start_shut.retain(|k| open.contains(k));
        self.start_all.retain(|k| open.contains(k));
        open.sort();
        self.start_quiet.see(open);
    }

    /// The person's answer. One click is one answer, whichever window it comes from.
    pub fn answer_start(&mut self, key: &str, id: &str, yes: bool, cx: &mut Context<Self>) {
        if self.start_quiet.dead(None)
            || self.needs_home(cx)
            || matches!(self.start_sent.get(id), Some(Sent::Going | Sent::Done))
        {
            return;
        }
        // (the question may have gone under the click)
        let Some(s) = self.snap.session(key).filter(|s| s.starts.iter().any(|a| a.id == id)) else { return };
        let tell = s.starts.iter().find(|a| a.id == id).is_some_and(|a| a.tell);
        let (m, sid) = (s.machine.clone(), s.sid.clone());
        self.start_sent.insert(id.to_string(), Sent::Going);
        let (id, id2) = (id.to_string(), id.to_string());
        self.call(
            cx,
            move |core| core.answer_start(&m, &sid, &id2, yes),
            move |st, res, cx| {
                let how = match outcome(&res) {
                    Outcome::Done => Sent::Done,
                    Outcome::Unsure => Sent::Unsure,
                    Outcome::Refused(why) => Sent::Refused(why),
                };
                st.start_sent.insert(id, how);
                st.settle_starts();
                if res.is_ok() {
                    st.refresh(cx); // (the chat leaves Needs you)
                }
                if let Ok(Some(note)) = &res {
                    let title = if tell { "Couldn't send the message" } else { "Couldn't start the sub-chat" };
                    st.toast(title, Some(why_not(note)), true, cx);
                }
                cx.notify();
            },
        );
        cx.notify();
    }
}

/// The card for the first open question of a chat, and how many come after it. None when it has none.
pub fn start_card(t: &Theme, app: &Entity<AppState>, st: &AppState, s: &Session, at: At) -> Option<AnyElement> {
    let open = st.open_starts(s);
    let a = *open.first()?;
    let more = open.len() - 1;
    let id = |what: &str| SharedString::from(format!("start-{what}-{}-{}", at.key(), a.id));
    let small =
        |text: String| ui::wrap(text).text_size(crate::ui::font(12.)).line_height(relative(1.45)).text_color(t.dim);
    let shut = at == At::Page && st.start_shut.contains(&a.id);
    let title = ui::wrap(a.title())
        .flex_1()
        .text_size(crate::ui::font(if at == At::Board { 12.5 } else { 13.5 }))
        .line_height(relative(1.4))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.ink);
    let head = div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(8.))
        .when(at == At::Page, |d| d.child(div().flex_none().size(px(7.)).rounded_full().bg(t.need)))
        .child(title)
        .when(at == At::Page, |d| {
            let (app, qid) = (app.clone(), a.id.clone());
            d.child(
                ui::ghost(t, id("fold"), Some(if shut { "Show question" } else { "Hide question" }), None)
                    .role(Role::Button)
                    .aria_label(if shut { "Show question" } else { "Hide question" })
                    .aria_expanded(!shut)
                    .on_click(move |_: &ClickEvent, _, cx| {
                        app.update(cx, |s, cx| {
                            if !s.start_shut.remove(&qid) {
                                s.start_shut.insert(qid.clone());
                            }
                            cx.notify();
                        })
                    }),
            )
        });

    let fact = |name: &'static str, value: String| {
        div()
            .w_full()
            .min_w_0()
            .flex()
            .gap(px(8.))
            .text_size(crate::ui::font(12.))
            .line_height(relative(1.45))
            .child(div().flex_none().w(px(44.)).text_color(t.dim).child(name))
            .child(ui::wrap(value).flex_1().text_color(t.ink2))
    };
    let mut body = div().w_full().min_w_0().flex().flex_col().gap(px(8.));
    if let Some(task) = &a.task {
        // On the board two lines say which one it is; the details have all of it.
        body = body.child(
            ui::wrap(format!("“{task}”"))
                .text_size(crate::ui::font(12.5))
                .line_height(relative(1.4))
                .text_color(t.ink2)
                .when(at == At::Board, |d| d.line_clamp(2).text_ellipsis()),
        );
    }
    body = body.child(
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(1.))
            .children(a.model_line().map(|m| fact("Model", m)))
            .child(fact("Folder", a.place())),
    );
    let all = st.start_all.contains(&a.id);
    for (n, w) in a.why.iter().enumerate() {
        let (items, folded) = w.shown(all);
        let long = folded > 0 || all && w.shown(false).1 > 0;
        body = body.child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    ui::wrap(w.text.clone())
                        .text_size(crate::ui::font(12.5))
                        .line_height(relative(1.4))
                        .text_color(t.ink),
                )
                .children(items.iter().map(|i| {
                    div()
                        .w_full()
                        .min_w_0()
                        .pl(px(8.))
                        .border_l_1()
                        .border_color(t.line2)
                        .text_size(crate::ui::font(11.5))
                        .line_height(relative(1.45))
                        .font_family(crate::theme::NUM)
                        .text_color(t.ink2)
                        .child(i.clone())
                }))
                .when(long, |d| {
                    let (app, qid) = (app.clone(), a.id.clone());
                    let word = if folded > 0 { format!("Show {folded} more rules") } else { "Show fewer".to_string() };
                    d.child(
                        div().flex().child(
                            ui::ghost(t, id(&format!("all{n}")), Some(&word), None)
                                .ml(px(-6.))
                                .role(Role::Button)
                                .aria_label(word.clone())
                                .aria_expanded(folded == 0)
                                .on_click(move |_: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    app.update(cx, |s, cx| {
                                        if !s.start_all.remove(&qid) {
                                            s.start_all.insert(qid.clone());
                                        }
                                        cx.notify();
                                    })
                                }),
                        ),
                    )
                }),
        );
    }

    let sent = st.start_sent.get(&a.id);
    let answer = |yes: bool, word: &str| {
        let (app, key, qid) = (app.clone(), s.key.clone(), a.id.clone());
        let off = sent == Some(&Sent::Going) || st.away().is_some();
        ui::line_btn(t, id(if yes { "yes" } else { "no" }), 30.)
            .justify_center()
            .font_weight(FontWeight::MEDIUM)
            .role(Role::Button)
            .aria_label(format!("{word}. {}", a.title()))
            .child(word.to_string())
            .when(off, |d| d.opacity(ui::OFF).cursor_default())
            // (the button's id has the question's: a press that began on another question's button is no click here)
            .on_click(move |ev: &ClickEvent, _, cx| {
                cx.stop_propagation();
                app.update(cx, |s, cx| {
                    if !s.start_quiet.dead(Some(ev)) {
                        s.answer_start(&key, &qid, yes, cx);
                    }
                });
            })
    };
    let trouble = match sent {
        Some(Sent::Unsure) => Some(
            "Switchboard couldn't confirm your answer. You can send the same answer again. It will only count once."
                .to_string(),
        ),
        Some(Sent::Refused(why)) => Some(why.clone()),
        _ => None,
    };
    let foot = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(8.))
        .children(a.others().map(|o| small(o).text_color(t.ink2)))
        .child(small(a.counts()))
        .child(div().w_full().flex().flex_wrap().gap(px(8.)).child(answer(true, &a.yes)).child(answer(false, &a.no)))
        .when(sent == Some(&Sent::Going), |d| d.child(small("Sending your answer".into())))
        .children(trouble.map(|w| small(w).text_color(t.bad)))
        .when(more > 0, |d| {
            d.child(small(if more == 1 {
                "One question left after this.".into()
            } else {
                format!("{more} questions left after this.")
            }))
        });

    let card = div().id(id("card")).role(Role::Group).aria_label(a.say()).w_full().min_w_0().flex().flex_col();
    Some(match at {
        At::Board => card.gap(px(8.)).pb(px(4.)).child(head).child(body).child(foot).into_any_element(),
        At::Details => card
            .mt(px(12.))
            .p(px(ui::PAD_CARD))
            .rounded(px(ui::R_CARD))
            .bg(t.panel)
            .shadow(vec![Theme::ring(t.need.alpha(0.55))])
            .gap(px(10.))
            .child(head)
            .child(body)
            .child(foot)
            .into_any_element(),
        // The page keeps at least half of its room, and the buttons stay in sight.
        At::Page => card
            .flex_none()
            .max_h(relative(0.5))
            .px(px(14.))
            .py(px(if shut { 6. } else { 10. }))
            .gap(px(8.))
            .border_b_1()
            .border_color(t.line)
            .bg(t.panel)
            .child(head)
            .when(!shut, |d| {
                d.child(
                    div().id(id("body")).flex_1().min_h_0().w_full().overflow_y_scroll().child(body.max_w(px(720.))),
                )
                .child(foot.flex_none().max_w(px(720.)))
            })
            .into_any_element(),
    })
}

/// On the chat's card while its details are open: one line, as the whole question is there.
pub fn start_line(t: &Theme, a: &StartAsk) -> AnyElement {
    ui::wrap(a.title())
        .text_size(crate::ui::font(12.5))
        .line_height(relative(1.4))
        .text_color(t.ink2)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    fn board(ids: &[&str]) -> sb_core::Snapshot {
        let asks: Vec<_> = ids
            .iter()
            .map(|id| {
                serde_json::json!({"id": id, "by": "switchboard", "about": {"do": "start", "agent": "codex", "on": "Studio",
                    "why": [{"text": "Rules.", "items": []}]}})
            })
            .collect();
        let raw = serde_json::json!({"machines": [{"name": "studio", "label": "Studio", "online": true, "sessions": [
            {"sid": "a", "title": "One", "kind": "background", "status": "busy", "active": 1791782300, "asks": asks}]}]});
        sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.)
    }

    #[gpui::test]
    fn a_press_counts_for_the_question_it_was_meant_for(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |s, cx| {
            s.snap = board(&["q-1", "q-2"]);
            s.settle_starts();
            s.answer_start("studio:a", "q-1", true, cx);
            assert_eq!(s.start_sent.get("q-1"), None, "it just came up");
            s.start_quiet.wake();
            s.answer_start("studio:a", "q-1", true, cx);
            assert_eq!(s.start_sent.get("q-1"), Some(&Sent::Going));
            // The server has it, and the next question stands in its place.
            s.start_sent.insert("q-1".into(), Sent::Done);
            s.settle_starts();
            assert_eq!(s.open_starts(s.snap.session("studio:a").unwrap())[0].id, "q-2");
            s.answer_start("studio:a", "q-2", true, cx);
            assert_eq!(s.start_sent.get("q-2"), None, "the second press of a double click");
            // Gone from the list, and asked again later: it shows again.
            s.snap = board(&["q-2"]);
            s.settle_starts();
            s.snap = board(&["q-1", "q-2"]);
            s.settle_starts();
            assert_eq!(s.open_starts(s.snap.session("studio:a").unwrap()).len(), 2);
        });
    }

    #[gpui::test]
    fn only_current_questions_keep_their_folds(cx: &mut TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |s, _| {
            s.snap = board(&["q-1", "q-2"]);
            s.start_shut.insert("q-1".into());
            s.start_all.insert("q-2".into());
            s.settle_starts();
            assert!(s.start_shut.contains("q-1") && s.start_all.contains("q-2"));
            s.start_sent.insert("q-1".into(), Sent::Done);
            s.snap = board(&["q-1"]);
            s.settle_starts();
            assert!(s.start_shut.is_empty() && s.start_all.is_empty());
        });
    }

    #[test]
    fn the_reason_reads_for_the_person() {
        let say = super::why_not;
        assert_eq!(say("The user said yes, but it couldn't be started. Tower is off."), "Tower is off.");
        assert_eq!(say("Tower is off."), "Tower is off.");
    }
}
