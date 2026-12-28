//! The form to open a pull request for a chat's branch (#168). Others can see one, so nothing is sent without a press
//! on its button, and what is sent is what the form shows: where it goes, from which commit, and under whose name.
//! After anything but a clear yes, GitHub is asked first whether one is open before the button works again.

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, FontWeight, IntoElement, ParentElement, Render, Role,
    StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window, WindowId, div, prelude::*, px, relative,
};
use gpui_base::input::{InputEvent, InputState, TextareaState};
use sb_core::CoreError;
use sb_core::changes::{self, Opened, Pr, Pull};

use crate::askcard::field;
use crate::changes::{AskChat, Line};
use crate::state::{AppState, NoticeAct};
use crate::theme::Theme;
use crate::ui;

#[derive(Clone, Copy, PartialEq)]
enum Busy {
    Sending,
    Looking,
}

pub struct PullForm {
    app: Entity<AppState>,
    line: WeakEntity<Line>,
    pub branch: String,
    pub focus: FocusHandle,
    win: WindowId,
    title: Entity<InputState>,
    text: Entity<TextareaState>,
    draft: bool,
    busy: Option<Busy>,
    /// GitHub answered since the last press: there is no open one, so a press opens the first.
    sure: bool,
    /// What went wrong, in words.
    note: Option<String>,
    quiet: ui::Quiet<String>,
    _subs: Vec<Subscription>,
}

type Fields = (Entity<InputState>, Entity<TextareaState>, Vec<Subscription>);

fn fields(title: String, text: String, window: &mut Window, cx: &mut Context<PullForm>) -> Fields {
    let a = cx.new(|cx| InputState::new(window, cx).placeholder("What it changes"));
    let b = cx.new(|cx| TextareaState::new(window, cx).placeholder("Why, and how it was tested").auto_grow(4, 10));
    a.update(cx, |i, cx| i.set_value(title, window, cx));
    b.update(cx, |i, cx| i.set_value(text, window, cx));
    let subs = vec![
        cx.subscribe(&a, |_, _, _: &InputEvent, cx| cx.notify()),
        cx.subscribe(&b, |_, _, _: &InputEvent, cx| cx.notify()),
    ];
    (a, b, subs)
}

fn went(app: &mut AppState, pr: &Pr, existed: bool, cx: &mut Context<AppState>) {
    let title = match existed {
        true => format!("This branch already has pull request #{}", pr.number),
        false => format!("Pull request #{} is open", pr.number),
    };
    let act = changes::github(&pr.url).map(|u| NoticeAct::Link { url: u.to_string() });
    app.toast_with(title, Some(changes::plain(&pr.title)).filter(|t| !t.is_empty()), false, act, cx);
}

impl PullForm {
    pub fn new(
        app: Entity<AppState>,
        line: WeakEntity<Line>,
        branch: String,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PullForm {
        let win = window.window_handle().window_id();
        let (title, text, _subs) = fields(title, String::new(), window, cx);
        PullForm {
            app,
            line,
            branch,
            focus: cx.focus_handle(),
            win,
            title,
            text,
            draft: false,
            busy: None,
            sure: true,
            note: None,
            quiet: Default::default(),
            _subs,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.title.update(cx, |i, cx| i.focus(window, cx));
    }

    /// The tab may have gone to another window: its fields are made for that one, with the same text.
    pub fn fit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let win = window.window_handle().window_id();
        if self.win != win {
            let (a, b) = (self.title.read(cx).value().to_string(), self.text.read(cx).value().to_string());
            self.win = win;
            (self.title, self.text, self._subs) = fields(a, b, window, cx);
        }
    }

    fn wrong(&self, cx: &App) -> Option<&'static str> {
        changes::title_wrong(&self.title.read(cx).value()).or_else(|| changes::text_wrong(&self.text.read(cx).value()))
    }

    /// The person pressed the button under `shown`.
    fn send(&mut self, shown: &Pull, cx: &mut Context<Self>) {
        if self.busy.is_some() || !self.sure || self.wrong(cx).is_some() {
            return;
        }
        let Some((m, sid)) = self.line.read_with(cx, |l, _| l.ids()).ok().flatten() else { return };
        let (title, text) = (self.title.read(cx).value(), self.text.read(cx).value());
        let Some(body) = shown.request(&m, &sid, &title, &text, self.draft) else { return };
        (self.busy, self.sure, self.note) = (Some(Busy::Sending), false, None);
        let (app, core) = (self.app.clone(), self.app.read(cx).core.clone());
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.open_pull(&body) }).await;
            let mut res = Some(res);
            if this.update(cx, |f, cx| f.sent(res.take().expect("once"), cx)).is_err() {
                // The tab was closed meanwhile.
                app.update(cx, |a, cx| match res {
                    Some(Ok(Opened::Pr { pr, existed })) => went(a, &pr, existed, cx),
                    Some(Ok(Opened::Look(why))) => a.toast(
                        "Couldn't confirm that the pull request opened.",
                        Some(format!("{why} Check GitHub before trying again.")),
                        true,
                        cx,
                    ),
                    Some(Err(e)) => a.toast("The pull request may not be open", Some(e.to_string()), true, cx),
                    None => {}
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn sent(&mut self, res: Result<Opened, CoreError>, cx: &mut Context<Self>) {
        self.busy = None;
        match res {
            Ok(Opened::Pr { pr, existed }) => self.done(pr, existed, cx),
            Ok(Opened::Look(why)) => self.look(Some(why), cx),
            // (also after a plain no: a refusal and an answer that got lost can't always be told apart)
            Err(e) => self.look(Some(e.to_string()), cx),
        }
    }

    fn done(&mut self, pr: Pr, existed: bool, cx: &mut Context<Self>) {
        self.app.update(cx, |a, cx| went(a, &pr, existed, cx));
        let _ = self.line.update(cx, |l, cx| l.opened(&self.branch, pr, cx));
    }

    /// Asks GitHub how things stand now, before the button works again.
    fn look(&mut self, why: Option<String>, cx: &mut Context<Self>) {
        let Some((m, sid)) = self.line.read_with(cx, |l, _| l.ids()).ok().flatten() else { return };
        if self.busy.is_some() {
            return;
        }
        (self.busy, self.note) = (Some(Busy::Looking), why);
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.pull(&m, &sid, true) }).await;
            let _ = this.update(cx, |f, cx| f.looked(res, cx));
        })
        .detach();
        cx.notify();
    }

    fn looked(&mut self, res: Result<Pull, CoreError>, cx: &mut Context<Self>) {
        self.busy = None;
        match res {
            Ok(p) => {
                // (an answer about another branch, when the chat went to one, says nothing about this)
                let mine = p.branch.as_ref() == Some(&self.branch);
                self.sure = mine && p.gh.as_deref() == Some("ok");
                if self.sure && p.ready() && self.note.is_some() {
                    self.note = Some("GitHub found no open pull request. You can try again.".into());
                }
                let open = p.pr.clone().filter(|_| mine && p.open());
                let _ = self.line.update(cx, |l, cx| l.know(p, cx));
                if let Some(pr) = open {
                    return self.done(pr, false, cx);
                }
            }
            Err(e) => {
                let e = format!("Couldn't check the pull request on GitHub. {e} Check your connection and try again.");
                self.note = Some(self.note.take().map_or(e.clone(), |n| format!("{n} {e}")));
            }
        }
        cx.notify();
    }

    /// Puts the request in the chat's own box. The person sends it, and the chat pushes.
    fn ask_push(&mut self, cx: &mut Context<Self>) {
        let text = format!("Push the branch {} to GitHub.", self.branch);
        let _ = self.line.update(cx, |_, cx| cx.emit(AskChat(text)));
    }

    fn act(&self, t: &Theme, p: Option<&Pull>, cx: &mut Context<Self>) -> AnyElement {
        if let Some(b) = self.busy {
            let word = if b == Busy::Sending { "Opening the pull request" } else { "Asking GitHub" };
            return ui::loading(t, "pull-busy", word).into_any_element();
        }
        let Some(p) = p.filter(|p| self.sure && p.ready()) else {
            return ui::line_btn(t, "pull-look", 32.)
                .role(Role::Button)
                .child("Look again")
                .on_click(cx.listener(|f, _: &ClickEvent, _, cx| f.look(None, cx)))
                .into_any_element();
        };
        let word = match p.pushed.as_deref() {
            Some("yes") => "Open pull request",
            Some("behind") => "Open without the newest commits",
            _ => return div().into_any_element(),
        };
        let shown = p.clone();
        // (with commits missing on GitHub, asking for the push is the better way, and has the color)
        let whole = p.pushed.as_deref() == Some("yes");
        let b = if whole { ui::primary_btn(t, "pull-open", 32.) } else { ui::line_btn(t, "pull-open", 32.) };
        let b = b.debug_selector(|| "pull-open".into()).role(Role::Button).aria_label(word).child(word);
        match self.wrong(cx).is_none() {
            true => b.on_click(cx.listener(move |f, ev: &ClickEvent, _, cx| {
                if !f.quiet.dead(Some(ev)) {
                    f.send(&shown, cx)
                }
            })),
            false => b.opacity(ui::OFF).cursor_default(),
        }
        .into_any_element()
    }
}

impl Render for PullForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = Theme::get(cx);
        let p = self.line.read_with(cx, |l, _| l.pull().cloned()).ok().flatten();
        let ready = p.as_ref().filter(|p| p.ready());
        // What the button stands for. When it changes, a press on its way was for what stood there before, which may
        // have been "Look again" in the same place.
        let stands = ready.map(|p| (&p.confirm, &p.base, &p.head, &p.sent, &p.pushed));
        self.quiet.see(format!("{stands:?} {} {}", self.busy.is_some(), self.sure));
        let missing = match ready.and_then(|p| p.pushed.as_deref()) {
            Some("no") => Some("This branch hasn't been pushed to GitHub. Ask the chat to push it first."),
            Some("behind") => Some("GitHub is missing the latest commits. Ask the chat to push them first."),
            _ => None,
        };
        let error = p.as_ref().and_then(|p| p.error.clone());
        let where_to = ready.map(|p| {
            let base = changes::plain(p.base.as_deref().unwrap_or_default());
            let confirm = changes::plain(p.confirm.as_deref().unwrap_or_default());
            format!("{confirm} It goes into {base}.")
        });
        let label = |text: &'static str| div().text_size(crate::ui::font(12.)).text_color(t.dim).child(text);
        let warn = |text: String| {
            div()
                .flex()
                .items_start()
                .gap(px(7.))
                .text_size(crate::ui::font(12.5))
                .text_color(t.ink2)
                .child(div().flex_none().pt(px(2.)).child(ui::icon("warn", 13., t.cold)))
                .child(ui::wrap(text).flex_1())
        };
        let wrong = self.wrong(cx);
        let body = div()
            .w_full()
            .max_w(px(720.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().text_size(crate::ui::font(14.)).font_weight(FontWeight::SEMIBOLD).child("Open a pull request"))
            .child(div().flex().flex_col().gap(px(4.)).child(label("Title")).child(field(&t, &self.title)))
            .child(
                div().flex().flex_col().gap(px(4.)).child(label("Description")).child(
                    div()
                        .px(px(9.))
                        .py(px(6.))
                        .rounded(px(ui::R_CTRL))
                        .border_1()
                        .border_color(t.line2)
                        .bg(t.bg)
                        .text_size(crate::ui::font(12.5))
                        .line_height(relative(1.45))
                        .child(gpui_base::Textarea::new(&self.text)),
                ),
            )
            .child(
                div().flex().child(
                    ui::check_line(&t, "pull-draft", self.draft, "Open it as a draft")
                        .role(Role::CheckBox)
                        .aria_label("Open it as a draft")
                        .on_click(cx.listener(|f, _: &ClickEvent, _, cx| {
                            f.draft = !f.draft;
                            cx.notify()
                        })),
                ),
            )
            .children(self.note.clone().map(warn))
            .children(error.map(warn))
            .children(missing.map(|m| warn(m.to_string())))
            .children(where_to.map(|w| ui::wrap(w).text_size(crate::ui::font(12.5)).text_color(t.ink2)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .when(missing.is_some() && self.busy.is_none(), |d| {
                        d.child(
                            ui::primary_btn(&t, "pull-push", 32.)
                                .debug_selector(|| "pull-push".into())
                                .role(Role::Button)
                                .child("Ask the chat to push")
                                .tooltip(ui::tip("Insert into chat without sending"))
                                .on_click(cx.listener(|f, _: &ClickEvent, _, cx| f.ask_push(cx))),
                        )
                    })
                    .child(self.act(&t, p.as_ref(), cx))
                    .child(ui::line_btn(&t, "pull-close", 32.).role(Role::Button).child("Close").on_click(cx.listener(
                        |f, _: &ClickEvent, _, cx| {
                            let _ = f.line.update(cx, |l, cx| l.unask(cx));
                        },
                    )))
                    .children(wrong.map(|w| div().text_size(crate::ui::font(12.5)).text_color(t.dim).child(w))),
            );
        div()
            .id("pull-form")
            .debug_selector(|| "pull-form".into())
            .track_focus(&self.focus)
            .flex_shrink(1.)
            .min_h(px(120.))
            .overflow_y_scroll()
            .px(px(16.))
            .py(px(14.))
            .border_b_1()
            .border_color(t.line)
            .bg(t.panel)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use sb_core::changes::Changes;
    use serde_json::json;

    struct Page(Entity<Line>);
    impl Render for Page {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().children(self.0.read(cx).form(cx))
        }
    }

    fn pull(more: serde_json::Value) -> Pull {
        let mut v = json!({"repo": true, "branch": "fix", "github": "ada/shop", "from": "ada/shop:fix", "base": "main",
            "head": "c1", "sent": "c1", "account": "ada", "confirm": "This opens a pull request.", "gh": "ok",
            "pushed": "yes", "title": "Round down"});
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        serde_json::from_value(v).unwrap()
    }

    fn open() -> serde_json::Value {
        json!({"number": 4, "url": "https://github.com/ada/shop/pull/4", "state": "open"})
    }

    /// The form for a branch without one. There is no server: a press gets an error, and answers are put in by hand.
    fn form(cx: &mut TestAppContext, p: Pull) -> (Entity<Line>, Entity<PullForm>, &mut VisualTestContext) {
        let app = cx.update(crate::state::init_for_test);
        let mut made = None;
        let (_, vcx) = cx.add_window_view(|window, cx| {
            let line = cx.new(|cx| Line::new(app, cx));
            line.update(cx, |l, cx| {
                l.show(Some("studio:a1".into()), None, cx);
                let list: Changes = serde_json::from_value(json!({"repo": true, "branch": "fix"})).unwrap();
                l.took("studio:a1", list, cx);
                l.know(p, cx);
                l.ask(window, cx);
            });
            made = Some(line.clone());
            Page(line)
        });
        let line = made.unwrap();
        vcx.run_until_parked();
        let f = line.read_with(vcx, |l, cx| l.form(cx)).expect("it opened");
        (line, f, vcx)
    }

    fn press(what: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(what).unwrap_or_else(|| panic!("no {what}")).center();
        cx.simulate_click(at, Modifiers::default());
    }

    #[gpui::test]
    fn only_a_press_opens_it_and_only_once(cx: &mut TestAppContext) {
        let (line, f, cx) = form(cx, pull(json!({})));
        let untouched = |cx: &VisualTestContext| f.read_with(cx, |f, _| f.sure && f.busy.is_none());
        f.update_in(cx, |f, window, cx| f.focus(window, cx));
        cx.simulate_keystrokes("enter");
        assert!(untouched(cx), "Enter in the title sends nothing");
        press("pull-open", cx);
        assert!(untouched(cx), "a press that was for what stood there before");
        f.update(cx, |f, cx| {
            f.send(&pull(json!({})), cx);
            assert!(f.busy == Some(Busy::Sending) && !f.sure);
            f.busy = None;
            f.send(&pull(json!({})), cx);
            assert!(f.busy.is_none(), "not again before GitHub was asked");
            f.sent(Ok(Opened::Pr { pr: serde_json::from_value(open()).unwrap(), existed: false }), cx);
        });
        line.read_with(cx, |l, cx| {
            assert!(l.form(cx).is_none() && !l.can_ask(cx));
            assert_eq!(l.pr(cx).unwrap().number, 4);
        });
    }

    #[gpui::test]
    fn after_a_lost_answer_github_is_asked_before_another_press(cx: &mut TestAppContext) {
        let (line, f, cx) = form(cx, pull(json!({})));
        f.update(cx, |f, cx| {
            f.sure = false;
            f.sent(Err(CoreError::Timeout), cx);
            assert!(f.busy == Some(Busy::Looking));
            f.looked(Err(CoreError::Unreachable), cx);
            assert!(!f.sure && f.note.is_some());
            // nothing is open: the button works again, with what went wrong beside it
            f.looked(Ok(pull(json!({}))), cx);
            assert!(f.sure && f.note.as_deref().unwrap().contains("You can try again"));
            f.looked(Ok(pull(json!({"pr": open()}))), cx);
        });
        line.read_with(cx, |l, cx| assert!(l.form(cx).is_none() && l.pr(cx).is_some(), "it was open after all"));
    }

    #[gpui::test]
    fn a_second_press_on_look_again_opens_nothing(cx: &mut TestAppContext) {
        let (_, f, cx) = form(cx, pull(json!({})));
        f.update(cx, |f, cx| {
            f.sure = false;
            cx.notify()
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("pull-open").is_none());
        f.update(cx, |f, cx| {
            f.quiet.wake();
            f.looked(Ok(pull(json!({"branch": "other", "pr": open()}))), cx);
            assert!(!f.sure, "that was about another branch");
            f.looked(Ok(pull(json!({}))), cx);
        });
        cx.run_until_parked();
        press("pull-open", cx);
        assert!(f.read_with(cx, |f, _| f.sure && f.busy.is_none()), "it was meant for Look again");
        f.update(cx, |f, _| f.quiet.wake());
        press("pull-open", cx);
        assert!(!f.read_with(cx, |f, _| f.sure), "a press after that moment counts");
    }

    #[gpui::test]
    fn what_was_typed_waits_when_the_chat_is_gone_for_a_moment(cx: &mut TestAppContext) {
        let (line, f, cx) = form(cx, pull(json!({})));
        f.update_in(cx, |f, window, cx| f.title.update(cx, |i, cx| i.set_value("Mine", window, cx)));
        let back = |line: &mut Line, key: &str, cx: &mut Context<Line>| {
            line.show(None, None, cx);
            assert!(line.form(cx).is_none());
            line.show(Some(key.into()), None, cx);
            line.took(key, serde_json::from_value(json!({"repo": true, "branch": "fix"})).unwrap(), cx);
            line.know(pull(json!({})), cx);
        };
        line.update(cx, |l, cx| {
            back(l, "studio:a2", cx);
            assert_eq!(l.form(cx).expect("still open").read(cx).title.read(cx).value().to_string(), "Mine");
            back(l, "laptop:a2", cx);
            assert!(l.form(cx).is_none() && l.can_ask(cx), "a chat on another computer starts anew");
        });
    }

    #[gpui::test]
    fn a_branch_that_is_not_on_github_is_for_the_chat_to_push(cx: &mut TestAppContext) {
        let (line, f, cx) = form(cx, pull(json!({"pushed": "no", "sent": null})));
        assert!(cx.debug_bounds("pull-open").is_none());
        let said = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
        let into = said.clone();
        let _sub = cx.update(|_, cx| cx.subscribe(&line, move |_, ev: &AskChat, _| *into.borrow_mut() = ev.0.clone()));
        press("pull-push", cx);
        cx.run_until_parked();
        assert_eq!(*said.borrow(), "Push the branch fix to GitHub.");
        // what was typed is there when it is opened again
        f.update_in(cx, |f, window, cx| f.title.update(cx, |i, cx| i.set_value("Mine", window, cx)));
        line.update(cx, |l, cx| l.unask(cx));
        line.update_in(cx, |l, window, cx| {
            assert!(l.form(cx).is_none() && l.can_ask(cx));
            l.ask(window, cx);
            assert_eq!(l.form(cx).unwrap().read(cx).title.read(cx).value().to_string(), "Mine");
        });
    }
}
