//! Settings > Shared files (#222): the person's own instruction, rule and saved agent files across computers
//! (~/.claude/CLAUDE.md, ~/.claude/rules/, ~/.claude/agents/, ~/.codex/AGENTS.md, ~/.gemini/GEMINI.md).
//! Per file: Only here or Shared. Shows the unified diff before anything is written, refuses files that look like
//! they hold a key, and offers one-click Undo from the backup saved beside the state folder.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px, relative,
};
use sb_core::shared_files::{ApiSharedDiff, ApiSharedFile, ApiSharedFiles};
use std::collections::HashMap;

use super::SettingsView;
use crate::theme::{NUM, Theme};
use crate::ui;

const INTRO: &str = "Share your own instructions, rules and saved agents across computers. Hooks, sign-in files, \
    tokens, permission settings and files that look like they hold a key are never touched. Nothing is written \
    until you preview the difference and click Apply. Keep local excludes a computer from this desktop's sync list. \
    For local additions, put <!-- switchboard:local --> on a new line after the last synced text, then add your notes.";

#[derive(Default)]
pub(super) struct Pane {
    home: String,
    ticket: u64,
    pub data: Option<Result<ApiSharedFiles, String>>,
    pub loading: bool,
    /// Chosen source computer per file id (overrides default while previewing).
    pub source_pick: HashMap<String, String>,
    /// Loaded diff preview for one file id.
    pub diff: Option<(String, Result<ApiSharedDiff, String>)>,
    pub diff_loading: Option<String>,
    /// File id currently saving mode, applying, or undoing.
    pub busy: Option<String>,
    pub reviewed: std::collections::BTreeMap<String, ApiSharedDiff>,
    pub notice: Option<(String, bool)>,
}

type LocalCopies = std::collections::BTreeSet<(String, String, String)>;

fn selected(diff: &ApiSharedDiff, home: &str, local: &LocalCopies) -> ApiSharedDiff {
    let mut chosen = diff.clone();
    chosen.diffs.retain(|d| {
        d.changed
            && !d.changed_since_share
            && d.refused.is_none()
            && d.machine != diff.source
            && !local.contains(&(home.to_owned(), diff.id.clone(), d.machine.clone()))
    });
    chosen
}

fn copy_status(c: &sb_core::shared_files::ApiSharedCopy, picked: bool) -> &'static str {
    if !c.online {
        "offline"
    } else if !c.supported {
        "update needed"
    } else if c.refused.is_some() {
        "refused"
    } else if c.exists == Some(true) {
        if picked { "source" } else { "present" }
    } else if c.exists == Some(false) {
        "not there"
    } else {
        "couldn't check"
    }
}

#[test]
fn an_unanswered_file_check_is_not_absence() {
    use sb_core::shared_files::ApiSharedCopy;
    let mut c = ApiSharedCopy { online: true, supported: true, error: Some("Timeout".into()), ..Default::default() };
    assert_eq!(copy_status(&c, false), "couldn't check");
    c.error = None;
    c.exists = Some(false);
    assert_eq!(copy_status(&c, false), "not there");
}

impl Pane {
    fn invalidate(&mut self) {
        self.ticket += 1;
        self.diff = None;
        self.diff_loading = None;
    }
}

impl SettingsView {
    fn shared_ready(&mut self, cx: &mut Context<Self>) -> bool {
        if self.shared.home != self.app.read(cx).chat_home() {
            self.shared_load(cx);
            return false;
        }
        !self.shared.loading && self.shared.busy.is_none()
    }

    pub(super) fn shared_load(&mut self, cx: &mut Context<Self>) {
        if self.shared.loading {
            return;
        }
        self.shared.invalidate();
        let home = self.app.read(cx).chat_home();
        if home != self.shared.home {
            self.shared.source_pick.clear();
            self.shared.data = None;
            self.shared.home = home;
        }
        self.shared.reviewed.clear();
        self.shared.loading = true;
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let res = cx.background_executor().spawn(async move { core.shared_files() }).await;
            let _ = this.update(cx, |v, cx| {
                v.shared.loading = false;
                v.shared.data = Some(res.map_err(|e| e.to_string()));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn shared_set_mode(&mut self, id: String, mode: &'static str, source: Option<String>, cx: &mut Context<Self>) {
        if !self.shared_ready(cx) {
            return;
        }
        self.shared.invalidate();
        self.shared.reviewed.remove(&id);
        self.shared.busy = Some(id.clone());
        self.shared.notice = None;
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let (id2, src2) = (id.clone(), source.clone());
            let res =
                cx.background_executor().spawn(async move { core.shared_file_mode(&id2, mode, src2.as_deref()) }).await;
            let _ = this.update(cx, |v, cx| {
                v.shared.busy = None;
                match res {
                    Ok(()) => {
                        v.shared.notice = Some((
                            if mode == "shared" {
                                "Marked as shared. Preview changes to sync it to other computers.".into()
                            } else {
                                "Set to only here. Other computers will not be updated.".into()
                            },
                            false,
                        ));
                        v.shared_load(cx);
                    }
                    Err(e) => v.shared.notice = Some((e.to_string(), true)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn shared_preview(&mut self, id: String, source: String, cx: &mut Context<Self>) {
        if !self.shared_ready(cx) {
            return;
        }
        self.shared.invalidate();
        self.shared.reviewed.remove(&id);
        let ticket = self.shared.ticket;
        self.shared.diff_loading = Some(id.clone());
        self.shared.diff = None;
        self.shared.notice = None;
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let (id2, src2) = (id.clone(), source.clone());
            let res = cx.background_executor().spawn(async move { core.shared_file_diff(&id2, &src2) }).await;
            let _ = this.update(cx, |v, cx| {
                if v.shared.ticket != ticket {
                    return;
                }
                v.shared.diff_loading = None;
                if !v.shared_ready(cx) {
                    return;
                }
                v.shared.diff = Some((id, res.map_err(|e| e.to_string())));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn apply_reviewed(&mut self, cx: &mut Context<Self>) {
        if !self.shared_ready(cx) || self.shared.reviewed.is_empty() {
            return;
        }
        let mut edits = std::mem::take(&mut self.shared.reviewed);
        for diff in edits.values_mut() {
            *diff = selected(diff, &self.shared.home, &self.app.read(cx).settings.local_copies);
        }
        edits.retain(|_, d| !d.diffs.is_empty());
        if edits.is_empty() {
            return cx.notify();
        }
        let core = self.app.read(cx).core.clone();
        self.shared.busy = Some("batch".into());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut written = 0;
                    let mut skipped = 0;
                    for (id, diff) in edits {
                        let expected = diff
                            .diffs
                            .iter()
                            .filter(|d| d.changed && !d.changed_since_share && d.refused.is_none())
                            .map(|d| (d.machine.clone(), d.target_sha256.clone()))
                            .collect();
                        match core.shared_file_apply(&id, &diff.source, &diff.source_sha256, &expected) {
                            Ok(r) => {
                                written += r.written.len();
                                skipped += r.refused.len() + r.offline.len();
                            }
                            Err(_) => {
                                return (format!("Could not confirm {id}. Stopped here. Check the copies."), true);
                            }
                        }
                    }
                    (
                        format!("Updated {written} copies. Skipped {skipped}. Backups are available per file."),
                        skipped > 0,
                    )
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.shared.busy = None;
                v.shared.notice = Some(result);
                v.shared_load(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn shared_apply(&mut self, diff: ApiSharedDiff, cx: &mut Context<Self>) {
        if !self.shared_ready(cx) {
            return;
        }
        let diff = selected(&diff, &self.shared.home, &self.app.read(cx).settings.local_copies);
        if diff.diffs.is_empty() {
            return;
        }
        let source_sha256 = diff.source_sha256.clone();
        let mut expected = HashMap::new();
        for d in &diff.diffs {
            if d.changed && !d.changed_since_share && d.refused.is_none() {
                expected.insert(d.machine.clone(), d.target_sha256.clone());
            }
        }
        self.shared.busy = Some(diff.id.clone());
        self.shared.notice = None;
        let core = self.app.read(cx).core.clone();
        let (id, source) = (diff.id.clone(), diff.source.clone());
        cx.spawn(async move |this, cx| {
            let (id2, src2) = (id.clone(), source.clone());
            let res = cx
                .background_executor()
                .spawn(async move { core.shared_file_apply(&id2, &src2, &source_sha256, &expected) })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.shared.busy = None;
                match res {
                    Ok(r) => {
                        v.shared.diff = None;
                        let n = r.written.len();
                        let skipped = r.refused.len() + r.offline.len();
                        let msg = if let Some(first) = r.refused.iter().chain(&r.offline).next() {
                            format!("Updated {n}. Skipped {skipped}. {}: {}", first.label, first.reason)
                        } else if n == 0 {
                            "The selected files already match.".into()
                        } else {
                            let unit = if n == 1 { "computer" } else { "computers" };
                            format!("Updated {} on {n} {unit}. A backup was saved.", r.path_shown)
                        };
                        v.shared.notice = Some((msg, skipped > 0));
                        v.shared_load(cx);
                    }
                    Err(e) => v.shared.notice = Some((e.to_string(), true)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn shared_undo(&mut self, id: String, batch: String, cx: &mut Context<Self>) {
        if !self.shared_ready(cx) {
            return;
        }
        self.shared.busy = Some(id.clone());
        self.shared.notice = None;
        let core = self.app.read(cx).core.clone();
        cx.spawn(async move |this, cx| {
            let id2 = id.clone();
            let res = cx.background_executor().spawn(async move { core.shared_file_undo(&id2, &batch) }).await;
            let _ = this.update(cx, |v, cx| {
                v.shared.busy = None;
                match res {
                    Ok(r) => {
                        v.shared.diff = None;
                        let n = r.restored.len();
                        let skipped = r.errors.len() + r.offline.len();
                        let msg = if let Some(first) = r.errors.iter().chain(&r.offline).next() {
                            format!("Restored {n}. Skipped {skipped}. {}: {}", first.label, first.reason)
                        } else {
                            let unit = if n == 1 { "computer" } else { "computers" };
                            format!("Restored {} on {n} {unit}.", r.path_shown)
                        };
                        v.shared.notice = Some((msg, skipped > 0));
                        v.shared_load(cx);
                    }
                    Err(e) => v.shared.notice = Some((e.to_string(), true)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn shared_card(&self, t: &Theme, f: &ApiSharedFile, cx: &Context<Self>) -> AnyElement {
        let busy = self.shared.busy.as_deref() == Some(f.id.as_str());
        let loading_diff = self.shared.diff_loading.as_deref() == Some(f.id.as_str());
        let src = self.shared.source_pick.get(&f.id).cloned().or_else(|| f.source.clone()).or_else(|| {
            f.copies.iter().find(|c| c.exists == Some(true) && c.refused.is_none()).map(|c| c.machine.clone())
        });
        let status_color = match f.status.as_str() {
            "same" => t.warm,
            "refused" => t.bad,
            "different" | "only_on_one" => t.accent,
            _ => t.dim,
        };
        let mut mode_seg = ui::seg_box(t);
        for (val, label) in [("only_here", "Only here"), ("shared", "Shared")] {
            let on = f.mode == val;
            let id = f.id.clone();
            let s = src.clone();
            mode_seg = mode_seg.child(
                ui::seg_btn(t, SharedString::from(format!("sf-mode-{}-{val}", f.id)), on, busy).child(label).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.shared_set_mode(id.clone(), val, s.clone(), cx);
                    }),
                ),
            );
        }

        // Per-computer chips: shows where it exists, where it's missing, where it's offline, and lets the person pick source.
        let mut chips = div().flex().flex_wrap().items_center().gap(px(6.));
        for c in &f.copies {
            let picked = src.as_deref() == Some(c.machine.as_str());
            let can_pick = c.online && c.supported && c.exists == Some(true) && c.refused.is_none();
            let tag = copy_status(c, picked);
            let id = f.id.clone();
            let m = c.machine.clone();
            let chip = div()
                .id(SharedString::from(format!("sf-copy-{}-{}", f.id, c.machine)))
                .when(can_pick, |d| {
                    ui::focusable_flat(d, t)
                        .role(gpui::Role::RadioButton)
                        .aria_label(format!("Use {} as source", c.label))
                        .aria_selected(picked)
                })
                .px(px(8.))
                .py(px(3.))
                .rounded(px(ui::R_CTRL))
                .border_1()
                .border_color(if picked { t.accent } else { t.line })
                .bg(if picked { t.accent.alpha(0.12) } else { t.bg })
                .text_size(px(11.5))
                .text_color(if c.refused.is_some() {
                    t.bad
                } else if picked {
                    t.ink
                } else {
                    t.dim
                })
                .child(format!("{}: {tag}", c.label));
            chips = chips.child(if can_pick {
                chip.cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.shared.source_pick.insert(id.clone(), m.clone());
                        this.shared.invalidate();
                        this.shared.reviewed.remove(&id);
                        cx.notify();
                    }))
                    .into_any_element()
            } else {
                chip.into_any_element()
            });
        }

        let mut acts = div().flex().flex_wrap().items_center().gap(px(8.));
        if let Some(s) = src.clone() {
            let id = f.id.clone();
            acts = acts.child(
                ui::line_btn(t, SharedString::from(format!("sf-diff-{}", f.id)), 28.)
                    .when(loading_diff || busy, |b| b.opacity(ui::OFF))
                    .child(if loading_diff { "Checking..." } else { "Preview changes" })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.shared_preview(id.clone(), s.clone(), cx);
                    })),
            );
        }
        if let Some(last) = f.last_apply.as_ref().filter(|_| f.can_undo) {
            let batch = last.batch_id.clone();
            let id = f.id.clone();
            acts = acts.child(
                ui::ghost(t, SharedString::from(format!("sf-undo-{}", f.id)), Some("Undo last sync"), None)
                    .when(busy, |b| b.opacity(ui::OFF))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.shared_undo(id.clone(), batch.clone(), cx);
                    })),
            );
        }

        let diff_box = self.shared.diff.as_ref().filter(|(did, _)| did == &f.id).map(|(_, res)| match res {
            Err(e) => div()
                .mt(px(8.))
                .p(px(10.))
                .rounded(px(ui::R_CTRL))
                .bg(t.bad.alpha(0.08))
                .text_size(px(12.))
                .text_color(t.bad)
                .child(ui::wrap(e.clone()))
                .into_any_element(),
            Ok(d) => {
                let home = &self.shared.home;
                let local = &self.app.read(cx).settings.local_copies;
                let chosen = selected(d, home, local);
                let any_change = !chosen.diffs.is_empty();
                let mut rows = div().flex().flex_col().gap(px(8.));
                for td in &d.diffs {
                    let key = (home.clone(), d.id.clone(), td.machine.clone());
                    let keep = local.contains(&key);
                    if td.refused.is_none() {
                        let action = if keep { "Include in sync" } else { "Keep local" };
                        let label = format!("{action} on {}", td.label);
                        rows = rows.child(
                            div().flex().child(
                                ui::line_btn(t, SharedString::from(format!("sf-local-{}", td.machine)), 28.)
                                    .child(label)
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        if !this.shared_ready(cx) || this.shared.home != key.0 {
                                            return;
                                        }
                                        this.shared.reviewed.remove(&key.1);
                                        this.app.update(cx, |app, cx| {
                                            if keep {
                                                app.settings.local_copies.remove(&key);
                                            } else {
                                                app.settings.local_copies.insert(key.clone());
                                            }
                                            app.save_settings();
                                            cx.notify();
                                        });
                                        cx.notify();
                                    })),
                            ),
                        );
                    }
                    if let Some(why) = &td.refused {
                        rows = rows.child(
                            div().text_size(px(12.)).text_color(t.bad).child(format!("{}: skipped ({why})", td.label)),
                        );
                    } else if !td.changed {
                        rows = rows.child(
                            div()
                                .text_size(px(12.))
                                .text_color(t.dim)
                                .child(format!("{}: already matches {}", td.label, d.source_label)),
                        );
                    } else {
                        let shown = if td.diff.is_empty() {
                            format!("Will create {} on {}", d.path_shown, td.label)
                        } else {
                            td.diff.clone()
                        };
                        rows = rows.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(
                                    div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(t.ink).child(
                                        format!(
                                            "{} ({})",
                                            td.label,
                                            if keep {
                                                "kept local on this desktop's sync list"
                                            } else if td.changed_since_share {
                                                "conflict, skipped. Compare both versions and merge by hand"
                                            } else if td.target_exists {
                                                "will update"
                                            } else {
                                                "will create"
                                            }
                                        ),
                                    ),
                                )
                                .child(
                                    div()
                                        .p(px(8.))
                                        .rounded(px(ui::R_CTRL))
                                        .bg(t.bg2)
                                        .font_family(NUM)
                                        .text_size(px(11.))
                                        .line_height(relative(1.4))
                                        .text_color(t.ink2)
                                        .child(ui::wrap(shown)),
                                ),
                        );
                    }
                }
                for sk in &d.skipped_offline {
                    rows = rows.child(
                        div()
                            .text_size(px(11.5))
                            .text_color(t.faint)
                            .child(format!("{}: {} (not changed)", sk.label, sk.reason)),
                    );
                }
                let d_apply = chosen.clone();
                let mut bar = div().flex().flex_wrap().items_center().gap(px(8.)).mt(px(4.));
                if any_change {
                    let reviewed = chosen;
                    bar = bar.child(ui::line_btn(t, "sf-add-reviewed", 28.).child("Add to reviewed changes").on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if this.shared_ready(cx) {
                                this.shared.reviewed.insert(reviewed.id.clone(), reviewed.clone());
                                this.shared.diff = None;
                                cx.notify();
                            }
                        }),
                    ));
                    bar = bar.child(
                        ui::primary_btn(t, SharedString::from(format!("sf-apply-{}", f.id)), 28.)
                            .when(busy, |b| b.opacity(ui::OFF))
                            .child(if busy { "Applying..." } else { "Apply selected changes" })
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.shared_apply(d_apply.clone(), cx);
                            })),
                    );
                }
                bar = bar.child(
                    ui::ghost(t, SharedString::from(format!("sf-close-{}", f.id)), Some("Close preview"), None)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.shared.diff = None;
                            cx.notify();
                        })),
                );
                div()
                    .mt(px(8.))
                    .p(px(10.))
                    .rounded(px(ui::R_CTRL))
                    .border_1()
                    .border_color(t.line2)
                    .bg(t.bg)
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div().text_size(px(12.)).text_color(t.dim).child(format!("Preview from {}:", d.source_label)),
                    )
                    .child(rows)
                    .child(bar)
                    .into_any_element()
            }
        });

        div()
            .p(px(12.))
            .rounded(px(ui::R_CARD))
            .border_1()
            .border_color(t.line)
            .bg(t.bg)
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_w_0()
                            .child(
                                ui::line(f.path_shown.clone())
                                    .font_family(NUM)
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.ink),
                            )
                            .child(ui::state_pill(t, f.status_words(), status_color)),
                    )
                    .child(mode_seg),
            )
            .child(chips)
            .children(f.refused.iter().map(|r| {
                div()
                    .text_size(px(12.))
                    .text_color(t.bad)
                    .child(ui::wrap(format!("Refused on {}: {}", r.label, r.reason)))
            }))
            .child(acts)
            .children(diff_box)
            .into_any_element()
    }

    pub(super) fn shared_files_page(&self, t: &Theme, cx: &Context<Self>) -> AnyElement {
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div().text_size(px(20.)).font_weight(FontWeight::BOLD).text_color(t.ink).child("Shared files"),
                    )
                    .flex_1()
                    .min_w_0()
                    .child(ui::wrap(INTRO).text_size(px(12.5)).line_height(relative(1.45)).text_color(t.dim)),
            )
            .child(
                ui::line_btn(t, "sf-refresh", 30.)
                    .when(self.shared.loading, |b| b.opacity(ui::OFF))
                    .child(if self.shared.loading { "Refreshing..." } else { "Refresh" })
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.shared_load(cx))),
            );

        let notice = self.shared.notice.as_ref().map(|(msg, bad)| {
            div()
                .p(px(10.))
                .rounded(px(ui::R_CTRL))
                .bg(if *bad { t.bad.alpha(0.09) } else { t.accent.alpha(0.09) })
                .text_size(px(12.5))
                .text_color(if *bad { t.bad } else { t.ink })
                .child(ui::wrap(msg.clone()))
        });

        let body: AnyElement = match &self.shared.data {
            None => div().text_size(px(13.)).text_color(t.dim).child("Checking your computers...").into_any_element(),
            Some(Err(e)) => div()
                .text_size(px(13.))
                .text_color(t.bad)
                .child(ui::wrap(format!("Couldn't load shared files: {e}")))
                .into_any_element(),
            Some(Ok(data)) => {
                let mut list = div().flex().flex_col().gap(px(10.));
                if !self.shared.reviewed.is_empty() {
                    for diff in self.shared.reviewed.values() {
                        let names = diff
                            .diffs
                            .iter()
                            .filter(|d| d.changed && !d.changed_since_share && d.refused.is_none())
                            .map(|d| d.label.as_str())
                            .collect::<Vec<_>>()
                            .join(", ");
                        list =
                            list.child(ui::wrap(format!("{} from {} → {names}", diff.path_shown, diff.source_label)));
                    }
                    list = list.child(
                        ui::primary_btn(t, "sf-batch", 30.)
                            .child("Apply all reviewed changes with backups")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.apply_reviewed(cx))),
                    );
                    list = list.child(ui::line_btn(t, "sf-reset-reviewed", 28.).child("Clear review").on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.shared.reviewed.clear();
                            cx.notify();
                        }),
                    ));
                }
                if data.files.is_empty() {
                    list = list.child(
                        div()
                            .text_size(px(13.))
                            .text_color(t.dim)
                            .child("No instruction, rule or saved agent files found on your online computers yet."),
                    );
                } else {
                    for f in &data.files {
                        list = list.child(self.shared_card(t, f, cx));
                    }
                }
                list.into_any_element()
            }
        };

        div().flex().flex_col().gap(px(14.)).child(header).children(notice).child(body).into_any_element()
    }
}

#[test]
fn sync_selection_is_scoped_and_never_includes_conflicts() {
    use sb_core::shared_files::ApiSharedTargetDiff;
    let row = |name: &str| ApiSharedTargetDiff { machine: name.into(), changed: true, ..Default::default() };
    let diff = ApiSharedDiff {
        id: "rules".into(),
        source: "a".into(),
        diffs: vec![
            row("a"),
            row("b"),
            row("c"),
            ApiSharedTargetDiff { changed_since_share: true, ..row("d") },
            ApiSharedTargetDiff { refused: Some("private".into()), ..row("e") },
        ],
        ..Default::default()
    };
    let local = LocalCopies::from([("home".into(), "rules".into(), "b".into())]);
    assert_eq!(selected(&diff, "home", &local).diffs, vec![row("c")]);
    assert_eq!(selected(&diff, "other", &local).diffs, vec![row("b"), row("c")]);
    let mut pane = Pane { diff: Some(("rules".into(), Ok(diff))), ..Default::default() };
    let old = pane.ticket;
    pane.invalidate();
    assert_ne!(pane.ticket, old);
    assert!(pane.diff.is_none());
}
