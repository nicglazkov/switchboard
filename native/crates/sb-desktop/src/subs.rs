//! Sub-chats on the board (#627): the chats that belong to another chat, drawn under it like the `tree` command
//! draws files. One 26 px row each, with lines from the parent, three at most. "Show all" opens the rest in a list
//! beside the board (sublist.rs), and the line over them folds the group (kept in the settings).

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use sb_core::board::{self, Column};
use sb_core::live::LiveKind;
use sb_core::{Session, fmt};

use crate::state::AppState;
use crate::theme::Theme;
use crate::ui;
use crate::view::{BoardView, Ctx};

/// A row's height, the trunk's distance from the parent's left edge, and how far a branch reaches to the right.
const ROW: f32 = 26.;
const TRUNK: f32 = 12.;
const REACH: f32 = 11.;
/// In a column narrower than this a working sub-chat shows a dot, so the name keeps the room the word took.
const NARROW: f32 = 300.;
/// This many folded groups are remembered. The oldest go first: their chats are long gone.
const FOLDS_KEPT: usize = 200;

/// The lines' color: clearer than a card's edge, so they read as a tree, and quieter than any text.
fn trunk(t: &Theme) -> gpui::Hsla {
    t.faint.opacity(0.6)
}

/// The lines before a row: the trunk from above, and the branch to this row. The last one turns the corner.
fn branch(t: &Theme, last: bool) -> impl IntoElement {
    let ink = trunk(t);
    let mid = ROW / 2.;
    div()
        .flex_none()
        .relative()
        .ml(px(TRUNK))
        .w(px(REACH + 5.))
        .h(px(ROW))
        .when(!last, |d| d.child(div().absolute().left_0().top_0().w(px(1.)).h(px(ROW)).bg(ink)))
        .when(last, |d| {
            d.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .w(px(REACH))
                    .h(px(mid + 0.5))
                    .border_l_1()
                    .border_b_1()
                    .rounded_bl(px(5.))
                    .border_color(ink),
            )
        })
        .when(!last, |d| d.child(div().absolute().left_0().top(px(mid - 0.5)).w(px(REACH)).h(px(1.)).bg(ink)))
}

/// What a sub-chat's row says at its right edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Say {
    Needs,
    Works,
    Stalled,
    Age,
}

impl Say {
    fn of(kind: LiveKind, col: Column) -> Say {
        match (kind, col) {
            (LiveKind::Stall, _) => Say::Stalled,
            (_, Column::Need) => Say::Needs,
            (_, Column::Run) => Say::Works,
            _ => Say::Age,
        }
    }
}

impl AppState {
    /// The name of the chat a sub-chat belongs to, while the server still lists it.
    pub fn parent_name<'a>(&'a self, s: &Session) -> Option<&'a str> {
        Some(self.snap.session(s.parent.as_deref()?)?.topic.as_str())
    }

    /// Whether the person folded this chat's sub-chats, or unfolded them. None: neither.
    pub fn subs_set(&self, parent: &str) -> Option<bool> {
        let has = |l: &[String]| l.iter().any(|k| k == parent);
        if has(&self.settings.folded_subs) {
            return Some(true);
        }
        has(&self.settings.open_subs).then_some(false)
    }

    pub fn fold_subs(&mut self, parent: &str, fold: bool, cx: &mut Context<Self>) {
        remember(&mut self.settings.folded_subs, parent, fold);
        remember(&mut self.settings.open_subs, parent, !fold);
        self.save_settings();
        cx.notify();
    }

    /// How many sub-chats these are, how many need the person, work and are parked, in words.
    pub fn subs_said(&self, keys: &[String], now: f64) -> (String, bool) {
        let (need, run, parked) = board::subs_count(keys.iter().filter_map(|k| self.snap.session(k)), now);
        (board::subs_line(keys.len(), need, run, parked), need + run > 0)
    }
}

fn remember(list: &mut Vec<String>, parent: &str, fold: bool) {
    list.retain(|k| k != parent);
    if fold {
        list.push(parent.to_string());
        let over = list.len().saturating_sub(FOLDS_KEPT);
        list.drain(..over);
    }
}

/// "From Rewrite the importer": the parent of a sub-chat that has a card of its own, when it's known here.
pub fn from_line(app: &AppState, s: &Session) -> Option<String> {
    app.parent_name(s).map(|p| format!("Started by {p}"))
}

impl BoardView {
    /// What shows under a chat right now.
    pub fn subs_showing(&self, app: &AppState, b: &board::Board, parent: &str) -> board::SubsDrawn {
        board::subs_drawn(b, &app.snap, parent, AppState::now(), app.subs_set(parent), self.win_h)
    }

    /// Unfolds the group a sub-chat's row is in, for a chat that's picked from elsewhere (the search, a notice). One
    /// past the rows that show is only in the details beside the board.
    pub fn show_sub(&mut self, key: &str, b: &board::Board, cx: &mut Context<Self>) {
        let Some(parent) = b.parent_of(key).map(str::to_string) else { return };
        // (one that only has its card in Needs you is in sight already)
        let rows = board::subs_rows(b, &self.app.read(cx).snap, &parent, AppState::now());
        let first = rows.iter().take(board::sub_keep(self.win_h)).any(|k| k == key);
        if first && !self.subs_showing(self.app.read(cx), b, &parent).rows.iter().any(|k| k == key) {
            self.app.update(cx, |s, cx| s.fold_subs(&parent, false, cx));
        }
    }

    /// A chat's card or row with its sub-chats under it. `el` as it is when it has none.
    pub fn with_subs(&self, c: &Ctx, b: &board::Board, parent: &Session, el: AnyElement) -> AnyElement {
        let keys = b.under(&parent.key);
        if keys.is_empty() {
            return el;
        }
        let (need, run, parked) = board::subs_count(keys.iter().filter_map(|k| c.app.snap.session(k)), c.now);
        let shown = self.subs_showing(c.app, b, &parent.key);
        let open: u32 =
            keys.iter().filter_map(|k| crate::foryou::on_row(c.app.snap.session(k)?, c.cx)).map(|n| n.open).sum();
        // (unfolded, each row says its own)
        let mine = if shown.folded && open > 0 { format!(", {open} need you") } else { String::new() };
        let room = c.card_w - 34. - mine.len() as f32 * 6.2;
        let line = board::subs_line_in(keys.len(), need, run, parked, room) + &mine;
        let rows: Vec<&Session> = shown.rows.iter().filter_map(|k| c.app.snap.session(k)).collect();
        let n = rows.len();
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(el)
            .when(shown.head, |d| d.child(self.subs_head(c, parent, line, shown.folded)))
            .children(rows.into_iter().enumerate().map(|(i, s)| self.sub_row(c, parent, s, i + 1 == n && !shown.all)))
            .when(shown.all, |d| d.child(self.subs_all_row(c, parent, keys.len())))
            .into_any_element()
    }

    /// "4 sub-chats, 1 working" over a group: a click folds it.
    fn subs_head(&self, c: &Ctx, parent: &Session, line: String, folded: bool) -> AnyElement {
        let t = c.t;
        let ink = t.ink2;
        let key = parent.key.clone();
        ui::focusable_flat(div().id(SharedString::from(format!("subs-{}", parent.key))), &t)
            .relative()
            .h(px(ROW))
            .pl(px(TRUNK - 5.))
            .pr(px(6.))
            .rounded(px(ui::R_ITEM))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .text_color(t.dim)
            .cursor_pointer()
            .hover(move |s| s.text_color(ink))
            // The trunk runs from the chat to the chevron, and on to the rows.
            .child(div().absolute().left(px(TRUNK)).top_0().w(px(1.)).h(px(ROW / 2. - 6.)).bg(trunk(&t)))
            .when(!folded, |d| {
                d.child(div().absolute().left(px(TRUNK)).bottom_0().w(px(1.)).h(px(ROW / 2. - 6.)).bg(trunk(&t)))
            })
            .child(ui::icon(if folded { "chev" } else { "down" }, 11., t.dim).flex_none())
            .role(Role::Button)
            .aria_label(line.clone())
            .aria_expanded(!folded)
            .child(ui::line(line).flex_1())
            .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                let k = key.clone();
                this.app.update(cx, |s, cx| s.fold_subs(&k, !folded, cx));
            }))
            .into_any_element()
    }

    /// The last row of a long group: "Show all 100", in the list beside the board.
    fn subs_all_row(&self, c: &Ctx, parent: &Session, n: usize) -> AnyElement {
        let t = c.t;
        let ink = t.ink2;
        let key = parent.key.clone();
        ui::focusable_flat(div().id(SharedString::from(format!("subs-more-{}", parent.key))), &t)
            .h(px(ROW))
            .rounded(px(ui::R_ITEM))
            .flex()
            .items_center()
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(t.dim)
            .cursor_pointer()
            .hover(move |s| s.text_color(ink))
            .child(branch(&t, true))
            .role(Role::Button)
            .aria_label(format!("Show all {n} sub-chats"))
            .child(div().pl(px(4.)).child(format!("Show all {n}")))
            .on_click(
                c.cx.listener(move |this, _: &ClickEvent, _, cx| this.open_subs(&key, false, Default::default(), cx)),
            )
            .into_any_element()
    }

    /// "18 more from Release notes", under the two cards Needs you keeps for one chat's sub-chats.
    pub fn asks_more(&self, c: &Ctx, machine: &str, parent: &str, n: u32) -> Option<AnyElement> {
        let t = c.t;
        let name = &c.app.snap.session(parent)?.topic;
        let key = parent.to_string();
        let (ink, text) = (t.ink, format!("{n} more sub-chats from {name}"));
        Some(
            ui::focusable_flat(div().id(SharedString::from(format!("asks-more-{machine}-{parent}"))), &t)
                .h(px(28.))
                .px(px(6.))
                .rounded(px(ui::R_ITEM))
                .flex()
                .items_center()
                .gap(px(5.))
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.need)
                .cursor_pointer()
                .hover(move |s| s.text_color(ink))
                .role(Role::Button)
                .aria_label(text.clone())
                .tooltip(ui::tip_text(text.clone()))
                .child(ui::line(text))
                .child(ui::icon("chev", 11., t.need).flex_none())
                .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.open_subs(&key, false, board::SubFilter::Need, cx)
                }))
                .into_any_element(),
        )
    }

    /// The way back from a sub-chat's details to the chat it belongs to.
    pub fn parent_link(&self, c: &Ctx, s: &Session) -> Option<AnyElement> {
        let t = c.t;
        if self.in_sub_list(&s.key) {
            return Some(self.back_to_list(c));
        }
        let name = c.app.parent_name(s)?.to_string();
        let parent = s.parent.clone()?;
        Some(
            ui::ghost(&t, "ins-parent", None, Some("back"))
                .mt(px(8.))
                .ml(px(-6.))
                .max_w_full()
                .flex_shrink(1.)
                .min_w_0()
                .text_size(px(12.5))
                .tooltip(ui::tip_text(format!("Go to {name}")))
                .child(ui::line(format!("Sub-chat of {name}")))
                .on_click(c.cx.listener(move |this, _: &ClickEvent, _, cx| this.select(Some(parent.clone()), cx)))
                .into_any_element(),
        )
    }

    fn sub_row(&self, c: &Ctx, parent: &Session, s: &Session, last: bool) -> AnyElement {
        div()
            .id(SharedString::from(format!("sub-{}", s.key)))
            .h(px(ROW))
            .flex()
            .items_center()
            .min_w_0()
            .child(branch(&c.t, last))
            .child(self.sub_cell(
                c,
                s,
                parent,
                "sub-b",
                self.sel.as_deref() == Some(s.key.as_str()),
                c.card_w < NARROW,
                None,
            ))
            .into_any_element()
    }

    /// One sub-chat on one line: its agent, its name, its computer when that's another one, and how it's doing.
    /// `id` sets the board's row and the list's apart.
    /// `of`: the row's place in the list, from 0, for a screen reader. None under a card.
    #[allow(clippy::too_many_arguments)]
    pub fn sub_cell(
        &self,
        c: &Ctx,
        s: &Session,
        parent: &Session,
        id: &str,
        on: bool,
        narrow: bool,
        of: Option<usize>,
    ) -> AnyElement {
        let t = c.t;
        let live = c.app.live_of(s, c.now, None);
        let say = Say::of(live.kind, Column::of(s.lamp(c.now)));
        let age = fmt::sago(s.active, c.now);
        let away = s.machine != parent.machine;
        let old = live.stale.is_some();
        let (word, ink) = match (c.app.job_for(&s.key), say) {
            (Some(j), _) => (j.state_word().to_lowercase(), t.run),
            (None, _) if s.turn_error.is_some() => (live.text(), t.bad),
            (None, Say::Needs) => ("needs you".into(), t.need),
            (None, Say::Works) => ("working".into(), t.run),
            (None, Say::Stalled) => ("stalled".into(), t.dim),
            (None, Say::Age) if s.parked(c.now) && !narrow => (format!("parked, {age}"), t.faint),
            (None, Say::Age) => (age, t.faint),
        };
        let place = if away { format!(", on {}", s.machine_label) } else { String::new() };
        // The row's label and its tooltip still say it in words.
        let dot = say == Say::Works && narrow && c.app.job_for(&s.key).is_none();
        let runs = c.app.runs(s);
        let tip = format!(
            "{}, {}{place}. {}",
            s.topic,
            runs.name(),
            last_word(say, &s.phrase(c.now), &fmt::when(s.active, c.now))
        );
        let hover = t.hover;
        let (key, k2) = (s.key.clone(), s.key.clone());
        div()
            .id(SharedString::from(format!("{id}-{}", s.key)))
            .flex_1()
            .min_w_0()
            .h_full()
            .px(px(5.))
            .rounded(px(ui::R_ITEM))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.5))
            .text_color(if on {
                t.ink
            } else if say == Say::Age {
                t.dim
            } else {
                t.ink2
            })
            .cursor_pointer()
            .when(on, |d| d.bg(t.sel))
            .when(!on, |d| d.hover(move |st| st.bg(hover)))
            .role(if of.is_some() { Role::ListBoxOption } else { Role::Button })
            .aria_label(tip.clone())
            .aria_selected(on)
            .when_some(of, |d, i| d.aria_position_in_set(i))
            // The search keeps the keyboard, and the arrows' row is what a screen reader reads.
            .when(on && of.is_some(), |d| d.aria_active_descendant())
            .tooltip(ui::tip_text(tip))
            .on_mouse_down(
                MouseButton::Right,
                c.cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    this.open_menu(k2.clone(), ev.position, cx)
                }),
            )
            .on_click(c.cx.listener(move |this, ev: &ClickEvent, _, cx| {
                if ev.click_count() >= 2 {
                    this.enter(key.clone(), cx);
                } else {
                    this.select(Some(key.clone()), cx);
                }
            }))
            .child(crate::acct_ui::chat_mark(&t, runs, ROW))
            .child(ui::line(s.topic.clone()).flex_1())
            .when(s.star, |d| d.child(ui::icon("star-on", 11., t.cold).flex_none()))
            .when(away, |d| d.child(ui::machine_icon(&s.machine, 12., t.faint).flex_none()))
            .children(self.list_chip(c, s, true))
            .child(if dot {
                div().flex_none().size(px(6.)).mr(px(2.)).rounded_full().bg(if old { t.faint } else { ink })
            } else {
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_size(px(11.5))
                    .text_color(if old { t.faint } else { ink })
                    .when(say == Say::Needs && !old, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(word)
            })
            .into_any_element()
    }
}

/// The end of a row's tooltip: what it waits for or does, or when it was last used.
fn last_word(say: Say, phrase: &str, when: &str) -> String {
    if say == Say::Age { format!("Last active {when}") } else { phrase.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fold_is_remembered_once_and_the_list_stays_short() {
        let mut v = vec![];
        for i in 0..FOLDS_KEPT + 5 {
            remember(&mut v, &format!("studio:{i}"), true);
        }
        remember(&mut v, "studio:9", true);
        assert_eq!((v.len(), v[0].as_str(), v.last().unwrap().as_str()), (FOLDS_KEPT, "studio:5", "studio:9"));
        remember(&mut v, "studio:9", false);
        assert!(!v.contains(&"studio:9".to_string()));
    }

    #[test]
    fn a_quiet_sub_chat_only_says_how_long_ago() {
        assert_eq!(Say::of(LiveKind::Idle, Column::Quiet), Say::Age);
        assert_eq!(Say::of(LiveKind::Cold, Column::Cold), Say::Age);
        assert_eq!(Say::of(LiveKind::Stall, Column::Run), Say::Stalled);
        assert_eq!(last_word(Say::Age, "Quiet", "Dec 25, 14:02"), "Last active Dec 25, 14:02");
    }
}
