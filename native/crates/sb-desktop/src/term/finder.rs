//! Finding text in a terminal (#734): what the find bar (find.rs) gets to look through, the marks on the grid, and
//! bringing the current match into view.
//!
//! The terminal's text is copied once when it has changed, never for a key, and less often the longer a copy takes. A
//! full-screen program (Claude Code, Codex) keeps no lines above its screen, so for a chat the bar reads the rest from
//! the transcript. The program itself is never scrolled for a match: that would be typing into it.

use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use gpui::{AnyElement, Context, Entity, IntoElement, ParentElement, Styled, Window, div, px};
use sb_core::find::{self, Hay, Hits};

use super::{TermTab, grid};
use crate::chatpage::ChatPage;
use crate::find::{FindBar, FindEvent, Source, WIDTH};
use crate::theme::Theme;

/// The least time between two copies of a text that keeps changing.
const LEAST: Duration = Duration::from_millis(120);
/// A copy takes at most this part of the time.
const SHARE: u32 = 20;
/// Escape closed the bar and is still down: its repeats aren't for the program, until it has been quiet this long.
const HELD: Duration = Duration::from_secs(1);
/// From the terminal's edges to the bar.
const TOP: f32 = 8.;
const RIGHT: f32 = 14.;

/// What the terminal held when it was copied: its output so far, its size and its history.
type Key = (u64, usize, usize, usize);

#[derive(Default)]
pub(crate) struct Finding {
    key: Option<Key>,
    hay: Option<Arc<Hay>>,
    copied: Option<(Instant, Duration)>,
    timer: Option<gpui::Task<()>>,
    /// The person was taken to the current match and hasn't scrolled since: output doesn't carry it off.
    pub hold: bool,
    pub esc: Option<Instant>,
    pub marks: Option<Marks>,
}

/// The matches for the grid to mark.
pub(crate) struct Marks {
    hay: Arc<Hay>,
    hits: Arc<Hits>,
    cur: Option<usize>,
    pub theme: Theme,
}

/// One marked stretch of a row in view: its first and last cell, and whether it is the current match.
pub(crate) type Marked = (u32, u32, bool);

/// The text of a terminal, its history first. Rows count from the oldest line, so a row keeps its number while the
/// history grows.
pub(crate) fn copy<T: EventListener>(term: &Term<T>) -> Hay {
    let (cols, history) = (term.columns(), term.history_size() as i32);
    let mut hay = Hay::default();
    for l in -history..term.screen_lines() as i32 {
        let row = &term.grid()[Line(l)];
        hay.row((l + history) as i64);
        for c in 0..cols {
            let cell = &row[Column(c)];
            if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                hay.push(cell.c, c as u32);
            }
        }
        if !row[Column(cols - 1)].flags.contains(Flags::WRAPLINE) {
            hay.end_line();
        }
    }
    hay
}

impl Marks {
    /// The marks of the rows in view, by row. Only where the screen still says what was found: the text may be a
    /// moment newer than the search.
    pub fn in_view<T: EventListener>(&self, term: &Term<T>) -> Vec<Vec<Marked>> {
        let view = view(term);
        let mut out = vec![Vec::new(); term.screen_lines()];
        let history = term.history_size() as i64;
        for (s, cur) in find::in_rows(&self.hay, &self.hits, self.cur, view.clone()) {
            let row = &term.grid()[Line((s.row - history) as i32)];
            let there = |(col, c): (u32, char)| {
                (col as usize) < term.columns() && find::is_same(row[Column(col as usize)].c, c)
            };
            if self.hay.spelled(&s).all(there) {
                out[(s.row - view.start) as usize].push((s.from, s.last, cur));
            }
        }
        out
    }

    /// Where the current match is: its row, and its last cell there.
    fn current(&self) -> Option<(i64, u32)> {
        let s = self.hay.spans(self.hits.at.get(self.cur?)?).into_iter().next()?;
        Some((s.row, s.last))
    }
}

/// The rows in view, counted from the oldest line.
fn view<T: EventListener>(term: &Term<T>) -> Range<i64> {
    let top = term.history_size() as i64 - term.grid().display_offset() as i64;
    top..top + term.screen_lines() as i64
}

impl TermTab {
    /// The shortcut, or the menu's Find.
    pub fn find_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewing.is_some() {
            return; // (the chat it would look through is behind the code changes)
        }
        let home = self.focus.clone();
        self.asleep_to_read(cx);
        self.find.update(cx, |b, cx| {
            b.home = Some(home);
            b.show(window, cx);
        });
        cx.notify();
    }

    pub(super) fn on_find(&mut self, bar: &Entity<FindBar>, ev: &FindEvent, cx: &mut Context<Self>) {
        match ev {
            FindEvent::Go { asked } => match self.find_page(cx) {
                Some(p) => p.update(cx, |p, cx| p.find_go(*asked, cx)),
                None => {
                    self.finding.hold = bar.read(cx).found.current_here().is_some();
                    self.find_marks(cx);
                    self.find_show(cx);
                }
            },
            FindEvent::Closed { esc } => {
                self.finding = Finding { esc: esc.then(Instant::now), ..Default::default() };
            }
        }
        cx.notify();
    }

    /// Escape repeats while it's down. After it closed the bar, the rest of it isn't for the program, where it stops
    /// the agent's work.
    pub(super) fn rest_of_escape(&mut self, held: bool) -> bool {
        match self.finding.esc {
            Some(at) if held || at.elapsed() < HELD => {
                self.finding.esc = Some(Instant::now());
                true
            }
            _ => false,
        }
    }

    /// The page this tab shows in place of its terminal, when there is a conversation on it.
    fn find_page(&self, cx: &gpui::App) -> Option<Entity<ChatPage>> {
        let asleep = || self.asleep.shown_page().filter(|p| self.sleeping() && !p.read(cx).unread());
        self.visible_page().or_else(asleep)
    }

    /// Whose transcript has what the terminal hasn't. None: a shell, or a sign-in.
    pub(super) fn find_source(&self, cx: &gpui::App) -> Option<Source> {
        if self.local.is_some() || self.login.is_some() {
            return None;
        }
        let chat = self.chat(cx);
        let agent = match chat {
            Some(s) if s.is_codex() => "Codex",
            _ => chat.and_then(|s| s.acp()).map_or("Claude", |a| a.name()),
        };
        let sid = chat.map(|s| s.sid.clone()).or_else(|| self.sid.clone())?;
        let on = self.app.read(cx).snap.machine(&self.machine);
        let whole = on.is_some_and(|m| m.features.iter().any(|f| f == "transcript_find"));
        Some(Source { machine: self.machine.clone(), sid, agent, page: None, whole })
    }

    /// On each frame of a terminal: gives the bar what it has to look through, and takes the marks.
    pub(super) fn find_sync(&mut self, theme: Theme, cx: &mut Context<Self>) {
        if !self.find.read(cx).is_open() {
            return;
        }
        let key = (self.content, self.term.columns(), self.term.screen_lines(), self.term.history_size());
        let mut wrote = false;
        if self.finding.key != Some(key) {
            let wait = self
                .finding
                .copied
                .map_or(Duration::ZERO, |(at, took)| (took * SHARE).max(LEAST).saturating_sub(at.elapsed()));
            if wait.is_zero() {
                let start = Instant::now();
                self.finding.hay = Some(Arc::new(copy(&self.term)));
                self.finding.copied = Some((Instant::now(), start.elapsed()));
                wrote = self.finding.key.replace(key).is_some_and(|k| k.0 != key.0);
                self.finding.timer = None;
            } else if self.finding.timer.is_none() {
                self.finding.timer = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |t, cx| {
                        t.finding.timer = None;
                        cx.notify();
                    });
                }));
            }
        }
        let home = self.focus.clone();
        let (source, view, hay) = (self.find_source(cx), view(&self.term), self.finding.hay.clone());
        self.find.update(cx, |b, cx| {
            (b.hidden, b.theme, b.home, b.cut) = (false, Some(theme), Some(home), false);
            b.source(source, cx);
            if wrote {
                b.wrote();
            }
            if let Some(h) = hay {
                b.text(h, Some(view), cx);
            }
        });
        self.find_marks(cx);
        // Output pushed the current match up and out: the view stays with it.
        if self.finding.hold && self.find_row().is_some_and(|(row, _)| row < 0) {
            self.find_show(cx);
        }
    }

    fn find_marks(&mut self, cx: &gpui::App) {
        let b = self.find.read(cx);
        let theme = b.theme.unwrap_or_else(|| Theme::get(cx));
        self.finding.marks =
            b.found.here.clone().map(|(hay, hits)| Marks { hay, hits, cur: b.found.current_here(), theme });
    }

    /// The current match's row in the window (it may be out of it), and its last cell.
    fn find_row(&self) -> Option<(i64, u32)> {
        let (row, last) = self.finding.marks.as_ref()?.current()?;
        Some((row - view(&self.term).start, last))
    }

    /// How many rows the bar lies over, for a match that reaches under it.
    fn under_bar(&self, last: u32, cx: &gpui::App) -> i64 {
        let Some((m, b)) = self.geom else { return 0 };
        let reaches = grid::PAD_X + (last + 1) as f32 * m.cell_w > f32::from(b.size.width) - WIDTH - RIGHT;
        let deep = self.find_top(cx) + self.find.read(cx).height() - grid::PAD_Y;
        if reaches { (deep / m.line_h).ceil().max(0.) as i64 } else { 0 }
    }

    /// Scrolls the terminal's own lines so the current match shows, a third from the top. One that shows already stays
    /// where it is.
    fn find_show(&mut self, cx: &mut Context<Self>) {
        let Some((row, last)) = self.find_row() else { return };
        let rows = self.term.screen_lines() as i64;
        if (self.under_bar(last, cx)..rows).contains(&row) {
            return;
        }
        let up = (rows / 3 - row) as i32;
        if up != 0 {
            self.term.scroll_display(Scroll::Delta(up));
            self.hover = None;
            cx.notify();
        }
    }

    /// Below the list's button where that lies on the terminal.
    fn find_top(&self, cx: &gpui::App) -> f32 {
        let button = self.live_state(cx).is_none() && self.foryou.read(cx).shows(cx);
        if button { TOP + 34. } else { TOP }
    }

    /// The bar over the terminal, top right. A full-screen program can't be scrolled, so when the current match is
    /// under the bar, the bar goes below it.
    pub(super) fn find_over(&self, cx: &gpui::App) -> Option<AnyElement> {
        let bar = self.find.read(cx);
        if !bar.is_open() {
            return None;
        }
        let mut top = self.find_top(cx);
        if let (Some((row, last)), Some((m, b))) = (self.find_row(), self.geom)
            && (0..self.under_bar(last, cx)).contains(&row)
        {
            let below = grid::PAD_Y + (row + 1) as f32 * m.line_h + 6.;
            if below + bar.height() < f32::from(b.size.height) {
                top = below;
            }
        }
        Some(div().absolute().top(px(top)).right(px(RIGHT)).child(self.find.clone()).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::super::held_paste_tests::{attached, attached_chat, sent};
    use super::super::{FromHub, ToHub};
    use super::*;
    use crate::ui::MAC;
    use crate::view::BoardView;
    use gpui::{KeyDownEvent, KeyUpEvent, Keystroke, TestAppContext, VisualTestContext};
    use smol::channel::Receiver;

    const FIND: &str = if MAC { "cmd-f" } else { "ctrl-shift-f" };

    type Win<'a> = (Entity<TermTab>, Receiver<ToHub>, Entity<BoardView>, &'a mut VisualTestContext);

    /// A chat's tab in front, in a window with the app's own keys. `chat`: false for a tab with no chat to read.
    fn window(chat: bool, cx: &mut TestAppContext) -> Win<'_> {
        let (tab, rx) = if chat { attached_chat(cx) } else { attached(cx) };
        if !chat {
            cx.update(crate::view::bind_keys);
        }
        let (v, cx) = cx.add_window_view(|window, cx| BoardView::new(None, window, cx));
        v.update(cx, |v, cx| {
            (v.tabs, v.tab, v.focus_tab) = (vec![tab.clone()], 1, true);
            cx.notify();
        });
        cx.run_until_parked();
        (tab, rx, v, cx)
    }

    fn says(tab: &Entity<TermTab>, text: &str, cx: &mut VisualTestContext) {
        tab.update(cx, |t, cx| {
            let mut left = t.on_hub(t.epoch, vec![FromHub::Data(text.replace('\n', "\r\n").into_bytes())], cx);
            // (a lot of output is read over several turns)
            while left {
                left = t.work(t.epoch, cx);
            }
            // (the test's clock stands still for the time between two copies)
            t.finding.copied = None;
            cx.notify();
        });
        cx.run_until_parked();
    }

    fn count(tab: &Entity<TermTab>, cx: &VisualTestContext) -> String {
        tab.read_with(cx, |t, cx| find::count(&t.find.read(cx).found))
    }

    /// The row in view with the current match, and what the grid shows there.
    fn at(tab: &Entity<TermTab>, cx: &VisualTestContext) -> (usize, String) {
        tab.read_with(cx, |t, _| {
            let rows = t.finding.marks.as_ref().expect("marks").in_view(&t.term);
            let (row, m) = rows
                .iter()
                .enumerate()
                .find_map(|(n, r)| r.iter().find(|m| m.2).map(|m| (n, *m)))
                .expect("the current match shows");
            let line = Line(row as i32 - t.term.grid().display_offset() as i32);
            (row, (m.0..=m.1).map(|c| t.term.grid()[line][Column(c as usize)].c).collect())
        })
    }

    #[gpui::test]
    fn no_key_typed_in_the_bar_reaches_the_agent(cx: &mut TestAppContext) {
        let (tab, rx, v, cx) = window(true, cx);
        says(&tab, "one two\nTwo three", cx);
        for float in [false, true] {
            v.update(cx, |v, cx| {
                (v.tabs, v.tab, v.float) = (vec![], 0, None);
                if float {
                    v.place(tab.clone(), crate::place::Place::Float, cx);
                } else {
                    (v.tabs, v.tab, v.focus_tab) = (vec![tab.clone()], 1, true);
                }
                cx.notify();
            });
            cx.run_until_parked();
            cx.simulate_keystrokes("x");
            assert_eq!(sent(&rx), "x", "the keyboard is in the terminal (sheet: {float})");
            cx.simulate_keystrokes(FIND);
            cx.run_until_parked();
            assert!(tab.read_with(cx, |t, cx| t.find.read(cx).is_open()), "sheet: {float}");
            let keys = "t w o enter shift-enter space backspace left right up down home end tab tab enter shift-tab \
                        shift-tab pageup pagedown ctrl-c ctrl-d alt-enter f1 delete";
            let sel = v.read_with(cx, |v, _| v.sel.clone());
            for key in keys.split_whitespace().chain([FIND, "t", "w", "o"]) {
                cx.simulate_keystrokes(key);
                cx.run_until_parked();
                let in_bar = cx.update(|window, cx| tab.read(cx).find.read(cx).has_keys(window, cx));
                assert!(in_bar, "{key}, sheet: {float}");
                assert_eq!(v.read_with(cx, |v, _| v.sel.clone()), sel, "{key} moves nothing on the board behind it");
            }
            assert!(count(&tab, cx).ends_with(" of 2"), "sheet: {float}");
            assert_eq!(sent(&rx), "", "sheet: {float}");

            // Escape closes it, and the rest of that press isn't the agent's, whom it would stop
            let esc = Keystroke::parse("escape").unwrap();
            let down = |is_held| KeyDownEvent { keystroke: esc.clone(), is_held, prefer_character_input: false };
            cx.simulate_event(down(false));
            cx.run_until_parked();
            assert!(!tab.read_with(cx, |t, cx| t.find.read(cx).is_open()), "sheet: {float}");
            // (X11 doesn't say that a key is held)
            for held in [true, false, true] {
                cx.simulate_event(down(held));
            }
            assert_eq!(sent(&rx), "", "sheet: {float}");
            cx.simulate_event(KeyUpEvent { keystroke: esc.clone() });
            cx.simulate_event(down(false));
            assert_eq!(sent(&rx), "\u{1b}", "the next one is");
            cx.simulate_keystrokes("y");
            assert_eq!(sent(&rx), "y", "and the cursor is back in the chat (sheet: {float})");
        }
        if !MAC {
            cx.simulate_keystrokes("ctrl-f");
            assert_eq!(sent(&rx), "\u{6}", "Ctrl+F stays the program's");
        }
    }

    #[gpui::test]
    fn the_current_match_shows_and_stays_while_the_chat_writes(cx: &mut TestAppContext) {
        let (tab, _rx, _v, cx) = window(false, cx);
        let lines: String =
            (0..300).map(|n| format!("line {n}{}\n", if n % 100 == 7 { " Needle" } else { "" })).collect();
        says(&tab, &lines, cx);
        cx.simulate_keystrokes(FIND);
        cx.simulate_input("needle");
        cx.run_until_parked();
        assert_eq!(count(&tab, cx), "3 of 3", "it starts at the newest");
        assert_eq!(at(&tab, cx).1, "Needle");
        cx.simulate_keystrokes("shift-enter");
        cx.run_until_parked();
        assert_eq!(count(&tab, cx), "2 of 3");
        let here = at(&tab, cx);
        for n in 0..5 {
            says(&tab, &format!("more {n} needle\n"), cx);
            assert_eq!((count(&tab, cx), at(&tab, cx)), (format!("2 of {}", 4 + n), here.clone()));
        }
        // to the last one, and output pushes that up
        cx.simulate_keystrokes("shift-enter shift-enter");
        cx.run_until_parked();
        assert_eq!(count(&tab, cx), "8 of 8");
        says(&tab, &"x\n".repeat(200), cx);
        assert_eq!((count(&tab, cx).as_str(), at(&tab, cx).1.as_str()), ("8 of 8", "needle"));
    }

    #[gpui::test]
    fn a_letter_that_is_everywhere_leaves_the_view_where_it_is(cx: &mut TestAppContext) {
        let (tab, _rx, _v, cx) = window(false, cx);
        says(&tab, &format!("{}\n", "e ".repeat(20)).repeat(4000), cx);
        let up = |cx: &VisualTestContext| tab.read_with(cx, |t, _| t.term.grid().display_offset());
        cx.simulate_keystrokes(FIND);
        cx.simulate_input("e");
        cx.run_until_parked();
        assert!(count(&tab, cx).ends_with(" of 10,000+"), "{}", count(&tab, cx));
        assert_eq!((up(cx), at(&tab, cx).1.as_str()), (0, "e"));
        // far above the ones that are counted: it says how many, and goes there only when asked
        cx.simulate_keystrokes("escape");
        tab.update(cx, |t, cx| {
            t.term.scroll_display(Scroll::Top);
            cx.notify();
        });
        cx.run_until_parked();
        let top = up(cx);
        cx.simulate_keystrokes(FIND);
        cx.simulate_input("e");
        cx.run_until_parked();
        assert_eq!((count(&tab, cx).as_str(), up(cx)), ("10,000+ matches", top));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(count(&tab, cx), "1 of 10,000+");
        assert_eq!(at(&tab, cx).1, "e");
    }

    #[gpui::test]
    fn wide_letters_and_wrapped_lines_are_marked_where_they_are(cx: &mut TestAppContext) {
        let (tab, _rx, _v, cx) = window(false, cx);
        let cols = tab.read_with(cx, |t, _| t.term.columns());
        // a word over the end of the row, and a wide letter that doesn't fit into the last cell
        let (word, wide) = ("a".repeat(cols - 3) + "needle", "b".repeat(cols - 1) + "\u{65e5}\u{672c} x");
        says(&tab, &format!("{word}\n{wide}\n\u{65e5}\u{672c}\u{8a9e} end\n"), cx);
        let marks = |tab: &Entity<TermTab>, cx: &VisualTestContext| {
            tab.read_with(cx, |t, _| {
                let rows = t.finding.marks.as_ref().unwrap().in_view(&t.term);
                rows.into_iter().map(|r| r.into_iter().map(|m| (m.0, m.1)).collect::<Vec<_>>()).collect::<Vec<_>>()
            })
        };
        cx.simulate_keystrokes(FIND);
        cx.simulate_input("NEEDLE");
        cx.run_until_parked();
        let c = cols as u32;
        assert_eq!(marks(&tab, cx)[..2], [vec![(c - 3, c - 1)], vec![(0, 2)]]);
        cx.simulate_keystrokes(FIND);
        cx.simulate_input("\u{65e5}\u{672c}");
        cx.run_until_parked();
        assert_eq!(count(&tab, cx), "1 of 2", "another word goes on from where the last one was");
        assert_eq!(marks(&tab, cx)[2..5], [vec![], vec![(0, 2)], vec![(0, 2)]]);
        // what is drawn over isn't marked, also before the next search
        tab.update(cx, |t, cx| {
            t.on_hub(t.epoch, vec![FromHub::Data(b"\x1b[H\x1b[2J".to_vec())], cx);
            assert!(t.finding.marks.as_ref().unwrap().in_view(&t.term).iter().all(|r| r.is_empty()));
        });
    }

    #[gpui::test]
    fn an_empty_board_and_a_question_in_front_open_no_bar(cx: &mut TestAppContext) {
        let (tab, _rx, v, cx) = window(true, cx);
        let is_open = |cx: &VisualTestContext| tab.read_with(cx, |t, cx| t.find.read(cx).is_open());
        v.update(cx, |v, cx| {
            let (title, ok) = ("Start fresh?".into(), "Start fresh".into());
            let c = sb_core::actions::Confirm { title, body: "".into(), ok, cancel: "Cancel".into() };
            v.confirm = Some(("studio:a1".into(), c));
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_keystrokes(FIND);
        assert!(!is_open(cx));
        v.update(cx, |v, cx| {
            (v.confirm, v.tab) = (None, 0);
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_keystrokes(FIND);
        assert!(!is_open(cx), "nothing to find in on the board");
    }
}
