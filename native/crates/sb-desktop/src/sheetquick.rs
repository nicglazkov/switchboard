//! The New sheet as one small box at the bottom of the harbor: a message, the account, where it goes, Start. It's the
//! same sheet with the same defaults and the same start, drawn smaller; "More" opens it whole.

use super::*;
use crate::acct_ui as au;
use crate::view::StartNew;

const ROWS: (usize, usize) = (2, 6);
pub const ASK: &str = "What should the next chat do?";

impl NewSheet {
    pub fn quick(app: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> NewSheet {
        let mut s = NewSheet::new(app, None, window, cx);
        s.quick = true;
        let last = s.app.read(cx).settings.last_chat.clone();
        if s.msg.read(cx).value().trim().is_empty()
            && let Some((machine, folder, agent, account, model, effort)) = last
            && (machine == AUTO_MACHINE || s.app.read(cx).snap.machine(&machine).is_some())
            && let Some(agent) = sb_core::accounts::Agent::known(Some(&agent))
        {
            s.set_machine(machine.clone(), cx);
            if agent.is_acp() {
                s.pick_agent(agent, cx);
            } else if let Some(a) =
                s.all_accounts(cx).into_iter().find(|a| Some(&a.id) == account.as_ref() && a.agent == agent)
            {
                s.pick_account(&a, cx);
                if agent == sb_core::accounts::Agent::Codex {
                    s.codex_model = model;
                    s.codex_effort = effort;
                } else {
                    s.model = model;
                    s.opt.effort = effort;
                }
            }
            if machine == s.machine {
                s.pick_folder(folder, cx);
            }
        }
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
        self.sending || self.uploading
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
        self.unsure
            || self.app.read(cx).settings.unsure_start.as_ref().is_some_and(|u| {
                serde_json::from_str::<serde_json::Value>(&u.body).map_or(true, |body| {
                    body["prompt"].as_str().map(str::trim) == Some(self.msg.read(cx).value().trim())
                })
            })
    }

    /// The start failed. The box may be out of sight, so what shows says it too.
    pub(super) fn quick_failed(&mut self, why: String, cx: &mut Context<Self>) {
        self.keep_draft(cx);
        cx.emit(SheetEvent::Failed(why));
    }

    pub(crate) fn attach_quick(
        &mut self,
        files: Vec<std::path::PathBuf>,
        image: Option<(String, Vec<u8>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.uploading || self.sending {
            return;
        }
        if self.is_auto() || self.offline(cx) {
            self.error = Some("Choose an online computer before attaching files.".into());
            cx.notify();
            return;
        }
        let home = self.app.read(cx).chat_home();
        self.uploading = true;
        self.error = None;
        cx.notify();
        let machine = self.machine.clone();
        let core = self.app.read(cx).core.clone();
        cx.spawn_in(window, async move |this, cx| {
            let target = machine.clone();
            let (paths, failed) = cx
                .background_executor()
                .spawn(async move {
                    let mut paths = Vec::new();
                    let mut failed = false;
                    let files = files.into_iter().map(|file| {
                        let name = file.file_name()?.to_str()?.to_owned();
                        Some((name, crate::term::upload::read_file(&file).ok()?))
                    });
                    for item in files.chain(image.map(Some)) {
                        let Some((name, bytes)) = item else {
                            failed = true;
                            continue;
                        };
                        if bytes.is_empty() || bytes.len() as u64 > crate::term::upload::MAX {
                            failed = true;
                            continue;
                        }
                        let sent = std::sync::atomic::AtomicU64::new(0);
                        match core.upload(&target, &name, &bytes, &sent) {
                            Ok(file) => paths.push(file.path),
                            Err(_) => failed = true,
                        }
                    }
                    (paths, failed)
                })
                .await;
            let _ = this.update_in(cx, |s, window, cx| {
                s.uploading = false;
                if !same_destination((&machine, &home), (&s.machine, &s.app.read(cx).chat_home())) {
                    s.error = Some("Computer changed. Attach the files again.".into());
                } else {
                    let text = append_paths(&s.msg.read(cx).value(), &paths);
                    s.msg.update(cx, |m, cx| m.set_value(text, window, cx));
                    s.keep_draft(cx);
                    if failed {
                        s.error = Some("Some files could not be attached. Check the paths and the 20 MB limit.".into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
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
        let limit = if self.agy_on(cx) {
            None
        } else {
            self.shown_account(&self.all_accounts(cx), cx).and_then(|a| a.limit_words(AppState::now()))
        };
        let place = self.where_text(cx);
        let account = self.acp(cx).map(|a| a.name().to_string()).or_else(|| {
            self.shown_account(&self.all_accounts(cx), cx).map(|a| format!("{} · {}", a.agent.name(), a.name))
        });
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
            None => (doubt && !self.sending).then(|| maybe.to_string()),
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
            .child("More options")
            .child(ui::icon("down", 11., t.faint))
            .on_click(cx.listener(|s, _: &ClickEvent, _, cx| {
                if !s.is_sending() {
                    cx.emit(SheetEvent::More)
                }
            }));
        div()
            .id("harbor-box")
            .on_drop(cx.listener(|s, paths: &gpui::ExternalPaths, window, cx| {
                s.attach_quick(paths.paths().to_vec(), None, window, cx);
            }))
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
            .child(
                ui::wrap(match account {
                    Some(a) => format!("{a} · {place}"),
                    None => place,
                })
                .text_size(px(13.))
                .text_color(if bad { t.bad } else { t.ink2 }),
            )
            .children(limit.map(|line| ui::wrap(line).text_size(px(13.)).text_color(t.bad)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(
                        ui::line_btn(&t, "quick-files", 30.)
                            .aria_label("Attach files")
                            .child(if self.uploading { "Uploading…" } else { "Attach files" })
                            .on_click(cx.listener(|_, _: &ClickEvent, window, cx| {
                                let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
                                    files: true,
                                    directories: false,
                                    multiple: true,
                                    prompt: Some("Attach".into()),
                                });
                                cx.spawn_in(window, async move |this, cx| {
                                    if let Ok(Ok(Some(files))) = rx.await {
                                        let _ =
                                            this.update_in(cx, |s, window, cx| s.attach_quick(files, None, window, cx));
                                    }
                                })
                                .detach();
                            })),
                    )
                    .child(ui::line_btn(&t, "quick-paste", 30.).aria_label("Paste file").child("Paste file").on_click(
                        cx.listener(|s, _: &ClickEvent, window, cx| {
                            if let Some(item) = cx.read_from_clipboard() {
                                for entry in item.entries() {
                                    match entry {
                                        gpui::ClipboardEntry::Image(img) => {
                                            let name = format!("image.{:?}", img.format).to_lowercase();
                                            return s.attach_quick(vec![], Some((name, img.bytes.clone())), window, cx);
                                        }
                                        gpui::ClipboardEntry::ExternalPaths(p) => {
                                            return s.attach_quick(p.paths().to_vec(), None, window, cx);
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            s.error = Some("Copy a file or image first.".into());
                            cx.notify();
                        }),
                    )),
            )
            .children(said.map(|e| ui::wrap(e).px(px(6.)).text_size(px(12.5)).text_color(t.bad)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .flex_wrap()
                    .children(agy.or_else(|| self.switcher(&t, &menu, cx)))
                    .child(more)
                    .child(div().flex_1())
                    .child(start),
            )
            .into_any_element()
    }
}

fn same_destination(sent: (&str, &str), current: (&str, &str)) -> bool {
    sent == current
}

#[test]
fn a_pasted_file_stays_on_its_computer_and_home() {
    assert!(same_destination(("a", "one"), ("a", "one")));
    assert!(!same_destination(("a", "one"), ("a", "two")));
    assert!(!same_destination(("a", "one"), ("b", "one")));
}

fn append_paths(message: &str, paths: &[String]) -> String {
    let mut out = message.to_owned();
    for path in paths {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(path);
    }
    out
}

#[test]
fn attachment_keeps_typing_during_upload() {
    assert_eq!(append_paths("Read this", &["a b".into(), "c".into()]), "Read this\na b\nc");
    assert_eq!(append_paths("Draft", &[]), "Draft");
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
            assert_eq!(Draft::load(&draft, AppState::now()).unwrap().msg, text);
            assert!(s.in_doubt(cx), "a restored box must not start the pending draft on Enter");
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
