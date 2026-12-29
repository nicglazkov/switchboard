//! Settings > Notifications, the phones that aren't paired: they still get notifications, so one that was lost or sold can
//! be taken off here. Nothing shows while there are none. What counts and what a row says is in sb_core::keys.

use gpui::{AnyElement, ClickEvent, Context, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px};
use sb_core::keys::PushPhone;

use super::SettingsView;
use crate::theme::Theme;
use crate::ui;

#[derive(Default)]
pub(super) struct Pane {
    list: Vec<PushPhone>,
    /// The phone whose Remove was clicked, and the one being removed.
    confirm: Option<String>,
    removing: Option<String>,
    /// Why the last look at the list or the last removal failed.
    error: Option<String>,
    /// Bumped by every look and removal, so an older answer doesn't bring a removed phone back.
    ticket: u64,
}

impl Pane {
    pub(super) fn forget(&mut self) {
        self.confirm = None;
        self.error = None;
    }
}

impl SettingsView {
    pub(super) fn phones_load(&mut self, cx: &mut Context<Self>) {
        self.phones.ticket += 1;
        let ticket = self.phones.ticket;
        let epoch = self.machine_home;
        let core = self.app.read(cx).page_core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.unpaired_phones() }).await;
            let _ = this.update(cx, |v, cx| {
                if epoch != v.app.read(cx).prefs_epoch || v.phones.ticket != ticket {
                    return;
                }
                match res {
                    Ok(list) => v.phones.list = list,
                    Err(e) => {
                        v.phones.error =
                            Some(format!("Couldn't load unpaired phones. {e} Reopen Notifications to try again."))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn phones_remove(&mut self, id: String, cx: &mut Context<Self>) {
        if self.phones.removing.is_some() {
            return;
        }
        self.phones.ticket += 1;
        self.phones.removing = Some(id.clone());
        self.phones.error = None;
        cx.notify();
        let epoch = self.machine_home;
        let core = self.app.read(cx).page_core.clone();
        cx.spawn(async move |this, cx| {
            let id2 = id.clone();
            let res = cx.background_executor().spawn(async move { core.remove_phone(&id2) }).await;
            let _ = this.update(cx, |v, cx| {
                if epoch != v.app.read(cx).prefs_epoch {
                    return;
                }
                v.phones.removing = None;
                match res {
                    Ok(()) => {
                        v.phones.ticket += 1; // a look that began meanwhile may still have it
                        if v.phones.confirm.as_deref() == Some(id.as_str()) {
                            v.phones.confirm = None;
                        }
                        v.phones.list.retain(|p| p.id != id);
                    }
                    Err(e) => v.phones.error = Some(format!("Couldn't remove this registration. {e} Try again.")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn phones_group(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        if self.phones.list.is_empty() && self.phones.error.is_none() {
            return None;
        }
        let mut rows: Vec<AnyElement> =
            self.phones.list.iter().enumerate().map(|(i, p)| self.phones_row(t, p, i, cx)).collect();
        if let Some(e) = &self.phones.error {
            rows.push(self.devices_trouble(t, e));
        }
        Some(Self::group(
            t,
            "Unpaired phones",
            Some(
                "These phones still receive notifications or widget updates. Remove each registration separately. A \
                 phone still using Switchboard registers again when the app opens.",
            ),
            rows,
        ))
    }

    fn phones_row(&self, t: &Theme, p: &PushPhone, i: usize, cx: &Context<Self>) -> AnyElement {
        let epoch = self.machine_home;
        let ctl = if self.phones.confirm.as_deref() == Some(p.id.as_str()) {
            let busy = self.phones.removing.as_deref() == Some(p.id.as_str());
            let id = p.id.clone();
            let yes = ui::line_btn(t, SharedString::from(format!("st-ph-yes-{i}")), 28.)
                .text_color(t.bad)
                .when(busy, |d| d.opacity(0.6))
                .child(if busy { "Removing" } else { "Remove registration" })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if epoch == this.app.read(cx).prefs_epoch {
                        this.phones_remove(id.clone(), cx);
                    }
                }));
            let no = ui::ghost(t, SharedString::from(format!("st-ph-no-{i}")), Some("Cancel"), None)
                .h(crate::ui::font(28.))
                .px(px(8.))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.phones.confirm = None;
                    cx.notify();
                }));
            div().flex().flex_wrap().items_center().gap(px(6.)).child(no).child(yes).into_any_element()
        } else {
            let id = p.id.clone();
            ui::ghost(t, SharedString::from(format!("st-ph-rm-{i}")), Some("Remove"), None)
                .h(crate::ui::font(28.))
                .px(px(8.))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if epoch != this.app.read(cx).prefs_epoch {
                        return;
                    }
                    this.phones.confirm = Some(id.clone());
                    this.phones.error = None;
                    cx.notify();
                }))
                .into_any_element()
        };
        Self::crow(t, p.name.clone(), Some(p.line.clone()), Some(ctl))
    }
}

#[cfg(test)]
#[gpui::test]
fn changing_home_clears_phone_rows_and_confirmation(cx: &mut gpui::TestAppContext) {
    let w = super::view_tests::settings(super::Section::Notifications, cx);
    w.update(cx, |v, _, cx| {
        v.phones.list.push(PushPhone { id: "old".into(), name: "Old".into(), line: String::new() });
        v.phones.confirm = Some("old".into());
        v.phones.removing = Some("old".into());
        v.app.update(cx, |s, cx| {
            s.prefs_epoch += 1;
            cx.notify();
        });
    })
    .unwrap();
    cx.run_until_parked();
    w.update(cx, |v, _, _| {
        assert!(v.phones.list.iter().all(|p| p.id != "old"));
        assert!(v.phones.confirm.is_none() && v.phones.removing.is_none());
        assert!(v.phones.ticket > 0);
    })
    .unwrap();
}

#[cfg(test)]
#[gpui::test]
fn phone_removal_uses_the_selected_home(cx: &mut gpui::TestAppContext) {
    let w = super::view_tests::settings(super::Section::Notifications, cx);
    w.update(cx, |v, _, cx| {
        v.app.update(cx, |s, _| s.page_core = crate::state::core_for_test(|_| r#"{"ok":true}"#));
        v.phones.list.push(PushPhone { id: "old".into(), name: "Old".into(), line: String::new() });
        v.phones_remove("old".into(), cx);
    })
    .unwrap();
    cx.run_until_parked();
    w.read_with(cx, |v, _| assert!(v.phones.list.is_empty() && v.phones.error.is_none())).unwrap();
}
