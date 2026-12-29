//! Every sub-chat of one chat, in a list beside the board (#627): where the details float, with a search and a filter.
//! The board itself shows three. A click opens a sub-chat's details in the same place, and Back returns to the list as
//! it was: the rows keep their order while it's open, and only the ones in sight are drawn.

use crate::ui::ControlName;
use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Role, ScrollStrategy,
    SharedString, StatefulInteractiveElement, Styled, Toggled, Window, div, prelude::*, px, relative,
};
use sb_core::Session;
use sb_core::board::{self, SubFilter};

use crate::state::AppState;
use crate::theme::Theme;
use crate::ui;
use crate::view::{BoardView, Ctx};

const ROW: f32 = 32.;

/// The list as it stands. The search's text and the scroll are kept by the view.
#[derive(Default)]
pub struct SubList {
    pub parent: String,
    filter: SubFilter,
    /// The row the arrows are on, or the one that was opened last.
    at: Option<String>,
    /// A sub-chat's details show in the list's place.
    inside: bool,
    /// Opened from the parent's own details: Back goes there.
    from_details: bool,
    /// The rows as they stood when it opened.
    order: Vec<String>,
    /// All rows as they stand now, to know a row's neighbors once it's gone.
    last: Vec<String>,
    /// The list is back by itself, and wants the keyboard.
    back_up: bool,
}

fn sub_summary(rows: &[&Session], now: f64) -> String {
    let (need, run, parked) = board::subs_count(rows.iter().copied(), now);
    board::subs_line(rows.len(), need, run, parked)
}

impl BoardView {
    /// The list shows now (and not a sub-chat opened from it).
    pub fn sub_list_shows(&self) -> bool {
        self.sub_list.as_ref().is_some_and(|l| !l.inside)
    }

    /// This sub-chat was opened from the list.
    pub fn in_sub_list(&self, key: &str) -> bool {
        self.sub_list.as_ref().is_some_and(|l| l.inside && l.at.as_deref() == Some(key))
    }

    pub fn open_subs(&mut self, parent: &str, from_details: bool, filter: SubFilter, cx: &mut Context<Self>) {
        self.select(Some(parent.to_string()), cx);
        let app = self.app.read(cx);
        let order: Vec<String> = board::subs_of(&app.snap, AppState::now(), &app.hidden_set(), parent)
            .iter()
            .map(|s| s.key.clone())
            .collect();
        let last = order.clone();
        self.sub_list =
            Some(SubList { parent: parent.to_string(), from_details, filter, order, last, ..Default::default() });
        self.sub_scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.sub_fresh = true;
        cx.notify();
    }

    /// The board's selection moved to `key`: a sub-chat of the list shows in its place, anything else closes it.
    /// With the details in a window of their own, the list stays on the board beside them.
    pub fn sub_list_follow(&mut self, key: Option<&str>, cx: &Context<Self>) {
        let Some(l) = &self.sub_list else { return };
        let app = self.app.read(cx);
        let mine = key.is_some_and(|k| {
            board::subs_of(&app.snap, AppState::now(), &app.hidden_set(), &l.parent).iter().any(|s| s.key == k)
        });
        if !mine {
            self.sub_list = None;
        } else if let Some(l) = &mut self.sub_list {
            l.at = key.map(str::to_string);
            l.inside = self.detached.is_none();
        }
    }

    /// The chats changed. After /clear, Start fresh or another model, a newer chat has the sub-chats: the list goes on
    /// with that one. With none it closes, and the board has the keyboard again.
    pub fn sub_list_parent(&mut self, cx: &Context<Self>) {
        let Some(l) = &mut self.sub_list else { return };
        let snap = &self.app.read(cx).snap;
        if snap.session(&l.parent).is_some() {
            return;
        }
        let newer = snap.latest_key(&l.parent);
        let newer = Some(newer).filter(|k| snap.session(k).is_some());
        if self.sel.as_ref() == Some(&l.parent) {
            self.sel = newer.clone();
        }
        match newer {
            Some(k) => l.parent = k,
            None => self.sub_list = None,
        }
    }

    /// The chats changed. If the row the arrows are on left the list, they are on the one after it, else the one before.
    /// A sub-chat that's open stays until it's surely gone (`sub_list_lost`).
    pub fn sub_list_keep(&mut self, cx: &Context<Self>) {
        let Some(l) = self.sub_list.as_ref().filter(|l| !l.inside) else { return };
        // (with the details in a window of their own, that's the one they show)
        if l.at.is_some() && l.at == self.sel {
            return;
        }
        // (missing from one snapshot only: it may be back in the next)
        let app = self.app.read(cx);
        let gone = |k: &str| app.snap.session(k).is_none() && app.snap.session(&app.snap.latest_key(k)).is_none();
        if l.at.as_ref().is_some_and(|k| gone(k) && app.before.contains(k)) {
            return;
        }
        let at = l.at.as_deref().and_then(|k| self.sub_list_near(k, cx));
        self.sub_list_stands(at, cx);
    }

    /// The open sub-chat is gone. True: its list goes on, with the arrows on its neighbor.
    pub fn sub_list_lost(&mut self, cx: &Context<Self>) -> bool {
        let Some(l) = &self.sub_list else { return false };
        let parent = l.parent.clone();
        let Some(gone) = l.at.clone().filter(|k| self.sel.as_ref() == Some(k)) else { return false };
        if self.app.read(cx).snap.session(&parent).is_none() {
            return false;
        }
        let at = self.sub_list_near(&gone, cx);
        self.sub_list_stands(at, cx);
        if let Some(l) = &mut self.sub_list {
            (l.inside, l.back_up) = (false, true);
        }
        (self.sel, self.cont_open) = (Some(parent), None);
        true
    }

    /// The row to be on for `key`: itself, the chat that replaced it, or its neighbor among the ones that show.
    fn sub_list_near(&self, key: &str, cx: &Context<Self>) -> Option<String> {
        let app = self.app.read(cx);
        let find = self.sub_find.read(cx).value().to_string();
        let rows = self.sub_list_rows(app, &find, AppState::now());
        let shows = |k: &str| rows.iter().any(|s| s.key == k);
        if let Some(k) = [key.to_string(), app.snap.latest_key(key)].into_iter().find(|k| shows(k)) {
            return Some(k);
        }
        let last = &self.sub_list.as_ref()?.last;
        let i = last.iter().position(|k| k == key)?;
        last[i..].iter().chain(last[..i].iter().rev()).find(|k| shows(k)).cloned()
    }

    fn sub_list_stands(&mut self, at: Option<String>, cx: &Context<Self>) {
        let app = self.app.read(cx);
        let rows = self.sub_list_all(app, AppState::now());
        let last = rows.iter().map(|s| s.key.clone()).collect();
        if let Some(l) = &mut self.sub_list {
            (l.last, l.at) = (last, at);
        }
    }

    pub fn sub_list_back_up(&mut self) -> bool {
        self.sub_list.as_mut().is_some_and(|l| std::mem::take(&mut l.back_up))
    }

    /// From a sub-chat back to the list, at the place it was left.
    pub fn sub_list_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(l) = &mut self.sub_list else { return };
        l.inside = false;
        self.sel = Some(l.parent.clone());
        self.sub_find.update(cx, |f, cx| f.focus(window, cx));
        cx.notify();
    }

    /// Escape: a sub-chat goes back to the list, the search empties, then the list closes. False: nothing to do here.
    pub fn sub_list_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(l) = &self.sub_list else { return false };
        if l.inside {
            self.sub_list_back(window, cx);
        } else if !self.sub_find.read(cx).value().is_empty() {
            self.sub_find.update(cx, |f, cx| f.set_value("", window, cx));
        } else {
            self.sub_list_close(window, cx);
        }
        true
    }

    /// Back to the parent's details when the list was opened from there, else the panel closes.
    fn sub_list_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sub_list.take().is_some_and(|l| !l.from_details) {
            self.sel = None;
            self.sel_at = AppState::now();
        }
        let from = self.sub_from.take().filter(|f| self.focus.contains(f, window));
        window.focus(from.as_ref().unwrap_or(&self.focus), cx);
        cx.notify();
    }

    fn sub_list_all<'a>(&self, app: &'a AppState, now: f64) -> Vec<&'a Session> {
        let Some(l) = &self.sub_list else { return Vec::new() };
        let mut rows = board::subs_of(&app.snap, now, &app.hidden_set(), &l.parent);
        board::hold_order(&mut rows, &l.order, now);
        rows
    }

    fn sub_list_filter(&self, rows: &mut Vec<&Session>, find: &str, now: f64) {
        if let Some(l) = &self.sub_list {
            rows.retain(|s| l.filter.takes(s, now) && board::sub_matches(s, find));
        }
    }

    fn sub_list_rows<'a>(&self, app: &'a AppState, find: &str, now: f64) -> Vec<&'a Session> {
        let mut rows = self.sub_list_all(app, now);
        self.sub_list_filter(&mut rows, find, now);
        rows
    }

    /// The arrows: one row up or down.
    pub fn sub_list_step(&mut self, d: i32, cx: &mut Context<Self>) {
        let find = self.sub_find.read(cx).value().to_string();
        let rows = self.sub_list_rows(self.app.read(cx), &find, AppState::now());
        let Some(last) = rows.len().checked_sub(1) else { return };
        let at = self.sub_list.as_ref().and_then(|l| l.at.as_ref()).and_then(|k| rows.iter().position(|s| s.key == *k));
        let i = at.map_or(0, |i| (i as i32 + d).clamp(0, last as i32) as usize);
        let key = rows[i].key.clone();
        if let Some(l) = &mut self.sub_list {
            l.at = Some(key);
        }
        self.sub_scroll.scroll_to_item(i, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Enter: the row the arrows are on, else the first.
    pub fn sub_list_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let find = self.sub_find.read(cx).value().to_string();
        let rows = self.sub_list_rows(self.app.read(cx), &find, AppState::now());
        let at = self.sub_list.as_ref().and_then(|l| l.at.as_deref());
        let row = rows.iter().find(|s| Some(s.key.as_str()) == at).or(rows.first());
        if let Some(key) = row.map(|s| s.key.clone()) {
            self.select(Some(key), cx);
            window.focus(&self.focus, cx);
        }
    }

    /// A chat's own details: how many sub-chats it has, and the way to their list.
    pub fn subs_link(&self, c: &Ctx, s: &Session) -> Option<AnyElement> {
        let rows = board::subs_of(&c.app.snap, c.now, &c.app.hidden_set(), &s.key);
        if rows.is_empty() {
            return None;
        }
        let key = s.key.clone();
        let summary = sub_summary(&rows, c.now);
        Some(
            ui::ghost(&c.t, "ins-subs", None, None)
                .aria_label(format!("Show sub-chats. {summary}"))
                .mt(px(8.))
                .ml(px(-6.))
                .max_w_full()
                .text_size(crate::ui::font(12.5))
                .child(ui::line(summary))
                .child(ui::icon("chev", 11., c.t.dim).flex_none())
                .on_click(
                    c.cx.listener(move |this, _: &ClickEvent, _, cx| this.open_subs(&key, true, SubFilter::All, cx)),
                )
                .into_any_element(),
        )
    }

    pub fn back_to_list(&self, c: &Ctx) -> AnyElement {
        let name = self.sub_list.as_ref().and_then(|l| c.app.snap.session(&l.parent)).map(|p| p.topic.clone());
        ui::ghost(&c.t, "ins-sublist", None, Some("back"))
            .aria_label(format!("Back to sub-chats of {}", name.as_deref().unwrap_or_default()))
            .mt(px(8.))
            .ml(px(-6.))
            .max_w_full()
            .text_size(crate::ui::font(12.5))
            .child(ui::line(format!("Sub-chats of {}", name.unwrap_or_default())))
            .on_click(c.cx.listener(|this, _: &ClickEvent, window, cx| this.sub_list_back(window, cx)))
            .into_any_element()
    }

    /// The list, for the floating panel. None when its chat is gone.
    pub fn sub_list_panel(&self, c: &Ctx) -> Option<AnyElement> {
        let t = c.t;
        let l = self.sub_list.as_ref()?;
        let parent = c.app.snap.session(&l.parent)?;
        let find = self.sub_find.read(c.cx).value().to_string();
        let mut rows = self.sub_list_all(c.app, c.now);
        let line = sub_summary(&rows, c.now);
        self.sub_list_filter(&mut rows, &find, c.now);
        let key = parent.key.clone();
        let head = div()
            .flex_none()
            .h(crate::ui::font(48.))
            .pl(px(if l.from_details { 12. } else { 20. }))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap(px(4.))
            .when(l.from_details, |d| {
                d.child(
                    ui::icon_btn(&t, "sl-back", "back", 26.)
                        .control_name("Back to parent chat")
                        .on_click(c.cx.listener(|this, _: &ClickEvent, window, cx| this.sub_list_close(window, cx))),
                )
            })
            .child(
                div()
                    .flex_1()
                    .text_size(crate::ui::font(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.dim)
                    .child("Sub-chats"),
            )
            .child(ui::icon_btn(&t, "sl-close", "x", 26.).control_name("Close sub-chats").on_click(c.cx.listener(
                |this, _: &ClickEvent, window, cx| {
                    if let Some(l) = &mut this.sub_list {
                        l.from_details = false;
                    }
                    this.sub_list_close(window, cx)
                },
            )));
        let title = ui::focusable_flat(div().id("sl-title"), &t)
            .role(gpui::Role::Button)
            .control_name(format!("Open parent chat {}", parent.topic))
            .cursor_pointer()
            .line_clamp(2)
            .text_size(crate::ui::font(18.))
            .line_height(relative(1.3))
            .font_weight(FontWeight::BOLD)
            .text_color(t.ink)
            .child(parent.topic.clone())
            .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| this.select(Some(key.clone()), cx)));
        let search = div()
            .mx(px(20.))
            .h(crate::ui::font(34.))
            .px(px(11.))
            .flex()
            .items_center()
            .gap(px(sb_core::chat_states::GAP))
            .rounded(px(ui::R_CTRL))
            .border_1()
            .border_color(t.line2)
            .bg(t.bg)
            .text_size(crate::ui::font(13.))
            .text_color(t.ink)
            .child(ui::icon("search", 14., t.faint).flex_none())
            .child(div().flex_1().min_w_0().child(gpui_base::input::Input::new(&self.sub_find)));
        let filters = ui::seg_box(&t).id("sl-filters").role(Role::RadioGroup).aria_label("Show").children(
            SubFilter::ALL.into_iter().map(|f| {
                ui::seg_btn(&t, SharedString::from(format!("sl-{}", f.name())), l.filter == f, false)
                    .role(Role::RadioButton)
                    .aria_label(f.name())
                    .aria_toggled(if l.filter == f { Toggled::True } else { Toggled::False })
                    .child(f.name())
                    .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(l) = &mut this.sub_list {
                            (l.filter, l.at) = (f, None);
                        }
                        this.sub_scroll.scroll_to_item(0, ScrollStrategy::Top);
                        cx.notify();
                    }))
            }),
        );
        let shown = rows.len();
        let body = if rows.is_empty() {
            let why = match (find.trim().is_empty(), l.filter) {
                (false, _) => "No matching sub-chats. Try fewer words or clear a filter.",
                (_, SubFilter::Need) => "No sub-chats need an answer.",
                (_, SubFilter::Working) => "No sub-chats are working.",
                (_, SubFilter::Done) => "No sub-chats have finished.",
                _ => "No sub-chats yet. Open Models and sub-chats to start one.",
            };
            div()
                .flex_1()
                .px(px(20.))
                .pt(px(10.))
                .text_size(crate::ui::font(13.))
                .text_color(t.dim)
                .child(why)
                .into_any_element()
        } else {
            let keys: std::rc::Rc<Vec<String>> = std::rc::Rc::new(rows.iter().map(|s| s.key.clone()).collect());
            let list = gpui::uniform_list(
                "sub-list",
                keys.len(),
                c.cx.processor(move |this: &mut BoardView, range: std::ops::Range<usize>, _, cx| {
                    let app_e = this.app.clone();
                    let cx = &*cx;
                    let app = app_e.read(cx);
                    let c = Ctx {
                        usage: Default::default(),
                        t: Theme::get(cx),
                        app,
                        now: AppState::now(),
                        cx,
                        card_w: 400.,
                    };
                    let Some(l) = &this.sub_list else { return Vec::new() };
                    let Some(parent) = app.snap.session(&l.parent) else { return Vec::new() };
                    range
                        .map(|i| {
                            let s = keys.get(i).and_then(|k| app.snap.session(k));
                            let on = s.is_some() && s.map(|s| &s.key) == l.at.as_ref();
                            let cell = s.map(|s| this.sub_cell(&c, s, parent, "sl-row", on, false, Some(i)));
                            div().h(px(ROW)).w_full().py(px(1.)).flex().children(cell)
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.sub_scroll)
            .size_full()
            .px(px(15.))
            .pb(px(10.));
            div()
                .id("sl-rows")
                .role(Role::ListBox)
                .aria_label("Sub-chats")
                .aria_size_of_set(shown)
                .relative()
                .flex_1()
                .min_h_0()
                .child(list)
                .child(ui::scrollbar(&self.sub_scroll))
                .into_any_element()
        };
        // A screen reader finds the search here: the field has no role of its own, and only what's inside the thing with
        // the keyboard can be the row it reads. (The same handle twice, but one stop for Tab.)
        let keys = gpui::Focusable::focus_handle(self.sub_find.read(c.cx), c.cx).tab_stop(false);
        let shown = format!("{}, {}", l.filter.name(), sb_core::board::subs_line(shown, 0, 0, 0));
        let finder = div()
            .id("sl-find")
            .role(Role::EditableComboBox)
            .aria_label("Find a sub-chat")
            .aria_description(shown)
            .aria_value(find)
            .aria_expanded(true)
            .track_focus(&keys)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(search.flex_none())
            .child(div().flex_none().mt(px(8.)).mb(px(8.)).px(px(20.)).flex().child(filters))
            .child(body);
        Some(
            div()
                .key_context("SubList")
                .size_full()
                .min_h_0()
                .flex()
                .flex_col()
                .child(head)
                .child(
                    div()
                        .flex_none()
                        .px(px(20.))
                        .pb(px(12.))
                        .flex()
                        .flex_col()
                        .child(title)
                        .child(ui::line(line).mt(px(4.)).text_size(crate::ui::font(12.5)).text_color(t.dim)),
                )
                .child(finder)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Focusable, TestAppContext, WindowHandle};

    /// What the server names: chats (id, the chat above it), and the ones a newer chat replaced (old id, new id).
    fn say(w: WindowHandle<BoardView>, chats: &[(&str, Option<&str>)], old: &[(&str, &str)], cx: &mut TestAppContext) {
        let now = AppState::now();
        let chats: Vec<_> = chats
            .iter()
            .map(|(id, up)| {
                serde_json::json!({"sid": id, "title": id, "status": "idle", "mtime": now, "active": now,
                    "parent": up.map(|p| serde_json::json!({"machine": "studio", "sid": p}))})
            })
            .collect();
        let old: Vec<_> = old
            .iter()
            .map(|(id, by)| {
                serde_json::json!({"sid": id, "title": id, "how": "cleared", "by": {"machine": "studio", "sid": by}})
            })
            .collect();
        let raw = serde_json::json!({"machines": [{"name": "studio", "label": "Studio", "online": true,
            "sessions": chats, "replaced": old}]});
        let snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), now);
        let app = w.update(cx, |v, _, _| v.app.clone()).unwrap();
        app.update(cx, |s, cx| {
            s.snap = snap;
            cx.notify();
        });
        cx.run_until_parked();
    }

    fn open(cx: &mut TestAppContext) -> WindowHandle<BoardView> {
        cx.update(crate::state::init_for_test);
        cx.update(crate::view::bind_keys);
        let w = cx.add_window(|window, cx| BoardView::new(None, window, cx));
        say(w, &[("boss", None), ("a", Some("boss")), ("b", Some("boss"))], &[], cx);
        w.update(cx, |v, _, cx| v.open_subs("studio:boss", false, SubFilter::All, cx)).unwrap();
        cx.run_until_parked();
        w
    }

    #[gpui::test]
    fn sub_chat_header_and_palette_keep_the_search_return_path(cx: &mut TestAppContext) {
        let w = open(cx);
        for chats in [false, true] {
            w.update(
                cx,
                |v, window, cx| {
                    if chats { v.open_chat_palette(window, cx) } else { v.open_palette(window, cx) }
                },
            )
            .unwrap();
            cx.run_until_parked();
            cx.simulate_keystrokes(w.into(), "tab");
            w.update(cx, |v, _, _| assert_eq!(v.pal_idx, 1)).unwrap();
            cx.simulate_keystrokes(w.into(), "shift-tab escape");
            cx.run_until_parked();
            w.update(cx, |v, window, cx| assert!(v.sub_find.read(cx).focus_handle(cx).is_focused(window))).unwrap();
        }
        for name in ["Open parent chat boss", "Close sub-chats"] {
            cx.simulate_keystrokes(w.into(), "shift-tab");
            assert_eq!(ui::probe_name(|| cx.simulate_keystrokes(w.into(), "f12")), name);
        }
        cx.simulate_keystrokes(w.into(), "escape");
        w.update(cx, |v, _, _| assert!(!v.sub_list_shows())).unwrap();
    }

    const NEXT: [(&str, Option<&str>); 3] = [("next", None), ("a", Some("next")), ("b", Some("next"))];

    #[gpui::test]
    fn a_hundred_children_are_counted_and_searchable(cx: &mut TestAppContext) {
        let w = open(cx);
        let names: Vec<_> = (0..100).map(|i| format!("child{i:03}")).collect();
        let mut chats = vec![("boss", None)];
        chats.extend(names.iter().map(|name| (name.as_str(), Some("boss"))));
        say(w, &chats, &[], cx);
        w.update(cx, |v, _, cx| {
            let mut rows = v.sub_list_all(v.app.read(cx), AppState::now());
            assert_eq!(rows.len(), 100);
            assert!(sub_summary(&rows, AppState::now()).starts_with("100 sub-chats"));
            v.sub_list_filter(&mut rows, "child099", AppState::now());
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].key, "studio:child099");
        })
        .unwrap();
    }

    #[gpui::test]
    fn unfiltered_summary_tracks_replacements_even_at_the_same_count(cx: &mut TestAppContext) {
        let w = open(cx);
        say(w, &[("boss", None), ("a", Some("boss")), ("c", Some("boss"))], &[], cx);
        w.update(cx, |v, _, cx| {
            let mut rows = v.sub_list_all(v.app.read(cx), AppState::now());
            assert_eq!(rows.len(), 2);
            assert!(rows.iter().any(|s| s.key == "studio:c"));
            assert!(sub_summary(&rows, AppState::now()).starts_with("2 sub-chats"));
            v.sub_list_filter(&mut rows, "no match", AppState::now());
            assert!(rows.is_empty());
        })
        .unwrap();
    }

    #[gpui::test]
    fn the_list_goes_on_with_the_chat_that_replaced_its_own(cx: &mut TestAppContext) {
        let w = open(cx);
        say(w, &NEXT, &[("boss", "next")], cx);
        w.update(cx, |v, window, cx| {
            assert!(v.sub_list_shows() && v.sub_find.read(cx).focus_handle(cx).is_focused(window));
            assert_eq!(v.sub_list.as_ref().unwrap().parent, "studio:next");
            assert_eq!(v.sel.as_deref(), Some("studio:next"));
            assert_eq!(v.sub_list_rows(v.app.read(cx), "", AppState::now()).len(), 2);
        })
        .unwrap();
        // with a sub-chat open, Back leads to the newer one's list
        let w = open(cx);
        w.update(cx, |v, _, cx| v.select(Some("studio:a".into()), cx)).unwrap();
        say(w, &NEXT, &[("boss", "next")], cx);
        w.update(cx, |v, window, cx| {
            assert!(v.in_sub_list("studio:a"));
            assert_eq!(v.sel.as_deref(), Some("studio:a"));
            v.sub_list_back(window, cx);
            assert_eq!(v.sel.as_deref(), Some("studio:next"));
        })
        .unwrap();
    }

    #[gpui::test]
    fn with_no_newer_chat_the_list_closes_and_the_board_has_the_keyboard(cx: &mut TestAppContext) {
        for old in [&[][..], &[("boss", "nowhere")][..]] {
            let w = open(cx);
            say(w, &[("other", None), ("a", None)], old, cx);
            w.update(cx, |v, window, _| {
                assert!(v.sub_list.is_none() && v.sel.is_none());
                assert!(v.focus.is_focused(window), "not the search, which is gone");
            })
            .unwrap();
            cx.simulate_keystrokes(w.into(), "down");
            w.update(cx, |v, _, _| assert!(v.sel.is_some(), "the arrows work right away")).unwrap();
        }
    }

    #[gpui::test]
    fn when_the_open_sub_chat_goes_the_list_stays_on_its_neighbor(cx: &mut TestAppContext) {
        let boss = Some("boss");
        let (a, b, d) = (("a", boss), ("b", boss), ("d", boss));
        // which one is open, what's left, and where the arrows are then
        for (open_, left, on) in [
            ("a", &[b, d][..], Some("studio:b")),
            ("b", &[a, d][..], Some("studio:d")),
            ("d", &[a, b][..], Some("studio:b")),
            ("d", &[][..], None),
        ] {
            let w = open(cx);
            say(w, &[("boss", None), a, b, d], &[], cx);
            w.update(cx, |v, _, cx| {
                v.app.update(cx, |s, _| s.live = true);
                v.open_subs("studio:boss", false, SubFilter::All, cx);
                // (made in the same moment: by name)
                assert_eq!(v.sub_list.as_ref().unwrap().last, ["studio:a", "studio:b", "studio:d"]);
                v.select(Some(format!("studio:{open_}")), cx)
            })
            .unwrap();
            cx.run_until_parked();
            let now = [&[("boss", None)], left].concat();
            // the server has to say it twice
            say(w, &now, &[], cx);
            say(w, &now, &[], cx);
            w.update(cx, |v, window, cx| {
                assert!(v.sub_list_shows(), "{open_}");
                assert_eq!(v.sel.as_deref(), Some("studio:boss"));
                assert_eq!(v.sub_list.as_ref().unwrap().at.as_deref(), on, "{open_}");
                assert!(v.sub_find.read(cx).focus_handle(cx).is_focused(window), "the arrows work right away");
            })
            .unwrap();
        }
        // the row the arrows are on, in the open list
        let w = open(cx);
        w.update(cx, |v, _, cx| v.sub_list_step(1, cx)).unwrap();
        let at = |cx: &mut TestAppContext| w.update(cx, |v, _, _| v.sub_list.as_ref().unwrap().at.clone()).unwrap();
        // (missing once, it may be back in the next snapshot)
        w.update(cx, |v, _, cx| v.app.update(cx, |s, _| s.before = ["studio:a".into()].into())).unwrap();
        say(w, &[("boss", None), b], &[], cx);
        assert_eq!(at(cx).as_deref(), Some("studio:a"));
        w.update(cx, |v, _, cx| v.app.update(cx, |s, _| s.before.clear())).unwrap();
        say(w, &[("boss", None), b], &[], cx);
        assert_eq!(at(cx).as_deref(), Some("studio:b"));
    }

    #[gpui::test]
    fn the_list_waits_for_the_keyboard_while_a_name_is_typed_or_a_question_is_up(cx: &mut TestAppContext) {
        for question in [false, true] {
            let w = open(cx);
            w.update(cx, |v, window, cx| {
                v.app.update(cx, |s, _| s.live = true);
                v.select(Some("studio:a".into()), cx);
                if question {
                    let (what, retry) =
                        ("Stop it", crate::state::BusyRetry::Relaunch { key: "none".into(), body: Default::default() });
                    let ask = crate::state::BusyAsk { what, message: "Still busy.".into(), busy: vec![], retry };
                    v.app.update(cx, |s, _| s.busy_ask = Some(ask));
                } else {
                    v.rename_chat("studio:a".into(), window, cx);
                }
                cx.notify();
            })
            .unwrap();
            cx.run_until_parked();
            let has = |cx: &mut TestAppContext| {
                w.update(cx, |v, window, cx| v.sub_find.read(cx).focus_handle(cx).is_focused(window)).unwrap()
            };
            say(w, &[("boss", None), ("b", Some("boss"))], &[], cx);
            w.update(cx, |v, _, _| assert!(v.sub_list_shows())).unwrap();
            assert!(!has(cx), "question: {question}");
            w.update(cx, |v, _, cx| {
                v.app.update(cx, |s, _| s.busy_ask = None);
                v.chat_edit = None;
                cx.notify();
            })
            .unwrap();
            cx.run_until_parked();
            assert!(has(cx), "then it's the list's (question: {question})");
        }
    }

    #[gpui::test]
    fn busy_enter_returns_to_the_search_without_opening_a_result(cx: &mut TestAppContext) {
        let w = open(cx);
        w.update(cx, |v, window, cx| {
            v.sub_find.update(cx, |i, cx| i.set_value("a", window, cx));
            v.app.update(cx, |a, cx| {
                a.busy_ask = Some(crate::state::BusyAsk {
                    what: "Stop",
                    message: "Still running".into(),
                    busy: vec![],
                    retry: crate::state::BusyRetry::Relaunch { key: "none".into(), body: Default::default() },
                });
                cx.notify();
            });
        })
        .unwrap();
        cx.run_until_parked();
        cx.simulate_keystrokes(w.into(), "enter");
        cx.run_until_parked();
        w.update(cx, |v, window, cx| {
            assert!(v.app.read(cx).busy_ask.is_none() && v.sub_list_shows());
            assert!(v.sub_find.read(cx).focus_handle(cx).is_focused(window));
            assert_eq!(v.sub_find.read(cx).value().to_string(), "a");
        })
        .unwrap();
    }

    #[gpui::test]
    fn history_takes_the_keyboard_from_the_list(cx: &mut TestAppContext) {
        let w = open(cx);
        w.update(cx, |v, _, cx| v.view_history(cx)).unwrap();
        cx.run_until_parked();
        w.update(cx, |v, window, cx| assert!(!v.sub_find.read(cx).focus_handle(cx).is_focused(window))).unwrap();
    }
}
