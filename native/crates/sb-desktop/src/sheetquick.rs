//! The New sheet as one small box at the bottom of the harbor: a message, the account, where it goes, Start. It's the
//! same sheet with the same defaults and the same start, drawn smaller; "More" opens it whole.

use super::*;
use crate::acct_ui as au;
use crate::view::StartNew;

const ROWS: (usize, usize) = (2, 6);
pub const ASK: &str = "What should the next chat do?";

pub(super) struct QueuedFiles {
    home: String,
    files: Vec<std::path::PathBuf>,
    images: Vec<(String, Vec<u8>)>,
}

impl NewSheet {
    pub fn quick(app: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> NewSheet {
        let mut s = NewSheet::new(app, None, window, cx);
        s.quick = true;
        let settings = &s.app.read(cx).settings;
        let last = settings.last_chat.clone().filter(|_| settings.last_chat_home.as_ref().is_none_or(|h| h == &s.home));
        if s.msg.read(cx).value().trim().is_empty()
            && let Some((machine, folder, agent, account, model, effort)) = last
            && (machine == AUTO_MACHINE || s.app.read(cx).snap.machine(&machine).is_some())
            && let Some(agent) = sb_core::accounts::Agent::known(Some(&agent))
        {
            let machine = match s.app.read(cx).snap.machines.as_slice() {
                [only] if machine == AUTO_MACHINE => only.name.clone(),
                _ => machine,
            };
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
            // Account selection can suggest a different host. Restore the saved destination first.
            if machine != s.machine {
                s.set_machine(machine, cx);
            }
            s.restore_folder(folder, window, cx);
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
        self.sending || self.uploading || self.queued_files.is_some()
    }

    pub fn message_focused(&self, window: &Window, cx: &App) -> bool {
        self.msg.focus_handle(cx).is_focused(window)
    }

    /// Writes the draft now, for a sheet that opens in this one's place.
    pub fn flush_draft(&mut self, cx: &mut Context<Self>) {
        self.keep_draft(cx);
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

    fn paste_quick(&mut self, keyboard: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(item) = cx.read_from_clipboard() {
            if paste_as_text(keyboard, item.text().as_deref()) {
                window.dispatch_action(Box::new(gpui_base::input::Paste), cx);
                return;
            }
            for entry in item.entries() {
                match entry {
                    gpui::ClipboardEntry::Image(img) => {
                        if img.bytes.len() as u64 > crate::term::upload::MAX {
                            self.file_error = Some("Choose an image under 20 MB.".into());
                            cx.notify();
                            return;
                        }
                        let name = format!("image.{:?}", img.format).to_lowercase();
                        return self.attach_quick(vec![], Some((name, img.bytes.clone())), window, cx);
                    }
                    gpui::ClipboardEntry::ExternalPaths(p) => {
                        return self.attach_quick(p.paths().to_vec(), None, window, cx);
                    }
                    _ => {}
                }
            }
        }
        if keyboard {
            window.dispatch_action(Box::new(gpui_base::input::Paste), cx);
            return;
        }
        self.file_error = Some("Copy a file or image first.".into());
        cx.notify();
    }

    pub(crate) fn attach_quick(
        &mut self,
        files: Vec<std::path::PathBuf>,
        image: Option<(String, Vec<u8>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let home = self.app.read(cx).chat_home();
        if self.home != home || self.sending || self.uploading {
            self.file_error = Some("Files were not added. Try attaching them again.".into());
            cx.notify();
            return;
        }
        if self.is_auto() || self.queued_files.is_some() {
            let queued =
                self.queued_files.get_or_insert_with(|| QueuedFiles { home, files: Vec::new(), images: Vec::new() });
            queued.files.extend(files);
            queued.images.extend(image);
            self.file_error = None;
            cx.notify();
            return;
        }
        self.upload_quick(files, image.into_iter().collect(), window, cx);
    }

    fn upload_quick(
        &mut self,
        files: Vec<std::path::PathBuf>,
        images: Vec<(String, Vec<u8>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.offline(cx) {
            self.file_error = Some(format!("{} is offline. Attach files when it reconnects.", self.label(cx)));
            cx.notify();
            return;
        }
        let home = self.app.read(cx).chat_home();
        self.uploading = true;
        self.file_error = None;
        cx.notify();
        let machine = self.machine.clone();
        let core = self.app.read(cx).page_core.clone();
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
                    for item in files.chain(images.into_iter().map(Some)) {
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
                    s.file_error = Some("Computer changed. Attach the files again.".into());
                } else {
                    s.uploads.extend(paths.iter().cloned());
                    let text = append_paths(&s.msg.read(cx).value(), &paths);
                    s.msg.update(cx, |m, cx| m.set_value(text, window, cx));
                    s.keep_draft(cx);
                    if failed {
                        s.file_error =
                            Some("Some files could not be attached. Check the paths and the 20 MB limit.".into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn file_targets(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let pending = self.queued_files.as_ref()?;
        let app = self.app.read(cx);
        let mut row = div().flex().items_center().flex_wrap().gap(px(sb_core::chat_states::GAP));
        row = row.child(format!("Files selected: {}", pending.files.len() + pending.images.len()));
        let mut found = false;
        let accounts = self.all_accounts(cx);
        let selected = self.shown_account(&accounts, cx);
        for m in &app.snap.machines {
            if (!self.is_auto() && self.machine != m.name)
                || m.online != Some(true)
                || pending.home != app.chat_home()
                || (!self.agy_on(cx)
                    && selected.as_ref().is_some_and(|a| {
                        !a.default
                            && !a
                                .machines
                                .iter()
                                .any(|r| r.machine == m.name && r.state == sb_core::accounts::State::SignedIn)
                    }))
                || sb_core::setup::start_advice(m, self.selected_agent(cx)).is_some()
            {
                continue;
            }
            found = true;
            let name = m.name.clone();
            let label = format!("Attach on {}", m.label);
            row = row.child(
                ui::line_btn(t, SharedString::from(format!("attach-{name}")), 30.)
                    .aria_label(label.clone())
                    .child(label)
                    .on_click(cx.listener(move |s, _: &ClickEvent, window, cx| {
                        let Some((folder, false)) = s.target(cx) else { return };
                        let app = s.app.read(cx);
                        if (!s.is_auto() && s.machine != name)
                            || app.snap.machine(&name).and_then(|m| m.online) != Some(true)
                            || !s.queued_files.as_ref().is_some_and(|q| q.home == app.chat_home())
                        {
                            return;
                        }
                        let Some(q) = s.queued_files.take() else { return };
                        s.set_machine(name.clone(), cx);
                        s.newf.update(cx, |n, cx| n.set_value("", window, cx));
                        s.newf_auto = false;
                        s.pick_folder(folder, cx);
                        s.upload_quick(q.files, q.images, window, cx);
                    })),
            );
        }
        if !found {
            row = row.child("No available destination for these files.");
        }
        Some(
            row.child(ui::line_btn(t, "cancel-files", 30.).aria_label("Cancel files").child("Cancel files").on_click(
                cx.listener(|s, _: &ClickEvent, _, cx| {
                    s.queued_files = None;
                    cx.notify();
                }),
            ))
            .into_any_element(),
        )
    }

    pub(super) fn has_uploads(&self, cx: &App) -> bool {
        !self.uploads.is_empty() && {
            let message = self.msg.read(cx).value();
            self.uploads.iter().any(|path| message.contains(path.as_str()))
        }
    }

    fn quick_choices(&self, t: &Theme, limited: bool, cx: &Context<Self>) -> Option<AnyElement> {
        if self.is_sending() || self.in_doubt(cx) {
            return None;
        }
        let snap = &self.app.read(cx).snap;
        let agent = self.selected_agent(cx);
        let accounts = self.all_accounts(cx);
        let shown = self.shown_account(&accounts, cx);
        let ready = |a: &sb_core::accounts::Account, name: &str| {
            a.machines.iter().any(|m| m.machine == name && m.state == sb_core::accounts::State::SignedIn)
        };
        if limited
            && let Some(other) = accounts
                .iter()
                .find(|a| {
                    a.agent == agent
                        && !a.metered
                        && a.limit_words(AppState::now()).is_none()
                        && shown.as_ref().is_some_and(|s| s.id != a.id)
                        && snap.machines.iter().any(|m| {
                            (self.is_auto() || m.name == self.machine)
                                && m.online == Some(true)
                                && ready(a, &m.name)
                                && sb_core::setup::allows_start(m, agent)
                        })
                })
                .cloned()
        {
            return Some(
                ui::line_btn(t, "quick-other-account", 30.)
                    .aria_label(format!("Use {}", other.name))
                    .child(format!("Use {}", other.name))
                    .on_click(cx.listener(move |s, _: &ClickEvent, _, cx| {
                        if !s.is_sending() {
                            s.pick_account(&other, cx);
                        }
                    }))
                    .into_any_element(),
            );
        }
        if self.is_auto() || !self.offline(cx) || limited || self.new_name(cx).is_some() {
            return None;
        }
        if self.has_uploads(cx) {
            return None;
        }
        let copy = |name: &str| project_folder(&snap.projects, &self.machine, &self.folder, name);
        let machine = snap.machines.iter().find(|m| {
            m.online == Some(true)
                && copy(&m.name).is_some()
                && sb_core::setup::allows_start(m, agent)
                && sb_core::setup::start_advice(m, agent).is_none()
                && (agent.is_acp() || shown.as_ref().is_none_or(|a| a.default || ready(a, &m.name)))
        })?;
        let name = machine.name.clone();
        let folder = copy(&name)?;
        let label = if folder.is_empty() {
            format!("Use {}", machine.label)
        } else {
            format!("Use {} in {folder}", machine.label)
        };
        Some(
            ui::line_btn(t, "quick-target", 30.)
                .aria_label(label.clone())
                .child(label)
                .on_click(cx.listener(move |s, _: &ClickEvent, window, cx| {
                    if s.is_sending()
                        || s.has_uploads(cx)
                        || s.in_doubt(cx)
                        || s.home != s.app.read(cx).chat_home()
                        || s.app.read(cx).snap.machine(&name).and_then(|m| m.online) != Some(true)
                    {
                        return;
                    }
                    let snap = &s.app.read(cx).snap;
                    if project_folder(&snap.projects, &s.machine, &s.folder, &name).as_ref() != Some(&folder) {
                        return;
                    }
                    s.set_machine(name.clone(), cx);
                    s.newf.update(cx, |n, cx| n.set_value("", window, cx));
                    s.newf_auto = false;
                    s.pick_folder(folder.clone(), cx);
                    s.error = None;
                    s.keep_draft(cx);
                    cx.notify();
                }))
                .into_any_element(),
        )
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
        let selected = if self.agy_on(cx) { None } else { self.shown_account(&self.all_accounts(cx), cx) };
        let limit = selected.as_ref().and_then(|a| a.limit_words(AppState::now()));
        let place = self.where_text(cx);
        let alternatives = self.quick_choices(&t, limit.is_some(), cx);
        let account = self
            .acp(cx)
            .map(|a| a.name().to_string())
            .or_else(|| selected.as_ref().map(|a| format!("{}, {}", a.agent.name(), a.name)));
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
            .aria_label(match self.sending {
                true => "Starting chat",
                false if doubt => "Start again",
                false => "Start the chat",
            })
            .when(!ready, |d| d.opacity(ui::OFF))
            .child(match self.sending {
                true => "Starting",
                false if doubt => "Start again",
                false => "Start",
            })
            .on_click(cx.listener(|s, _: &ClickEvent, window, cx| s.start_quick(true, window, cx)));
        let more = ui::ghost(&t, "hb-more", None, None)
            .h(crate::ui::font(32.))
            .min_w_0()
            .flex_shrink(1.)
            .role(gpui::Role::Button)
            .aria_label(format!("{place}. More options"))
            .tooltip(ui::tip_text("Choose a folder and change chat settings"))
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
            .aria_label("Quick chat")
            .child(ui::spoken(
                "quick-status",
                said.clone().unwrap_or_else(|| if self.sending { "Starting chat".into() } else { place.clone() }),
            ))
            .on_action(cx.listener(|s, _: &crate::view::QuickPaste, window, cx| s.paste_quick(true, window, cx)))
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
            .gap(px(sb_core::chat_states::GAP))
            .child(
                div()
                    .px(px(6.))
                    .pt(px(4.))
                    .text_size(crate::ui::font(sb_core::chat_states::BODY))
                    .line_height(relative(1.5))
                    .text_color(t.ink)
                    .child(gpui_base::Textarea::new(&self.msg)),
            )
            .child(
                ui::wrap(match account {
                    Some(a) => format!("{a}, {place}"),
                    None => format!("{}, {place}", self.selected_agent(cx).name()),
                })
                .text_size(crate::ui::font(13.))
                .text_color(if bad { t.bad } else { t.ink2 }),
            )
            .children(
                self.prep_warning(cx, selected.as_ref())
                    .map(|line| ui::wrap(line).text_size(crate::ui::font(13.)).text_color(t.bad)),
            )
            .when(self.is_auto() && self.queued_files.is_none(), |d| d.child(self.preview_line(&t, cx)))
            .children(self.file_targets(&t, cx))
            .children(alternatives)
            .children(limit.map(|line| ui::wrap(line).text_size(crate::ui::font(13.)).text_color(t.bad)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(sb_core::chat_states::GAP))
                    .child(
                        ui::line_btn(&t, "quick-files", 30.)
                            .aria_label("Attach files")
                            .child(if self.uploading { "Uploading…" } else { "Attach files" })
                            .on_click(cx.listener(|s, _: &ClickEvent, window, cx| {
                                let original = (s.machine.clone(), s.home.clone());
                                let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
                                    files: true,
                                    directories: false,
                                    multiple: true,
                                    prompt: Some("Attach".into()),
                                });
                                cx.spawn_in(window, async move |this, cx| {
                                    if let Ok(Ok(Some(files))) = rx.await {
                                        let _ = this.update_in(cx, |s, window, cx| {
                                            if same_destination(
                                                (&original.0, &original.1),
                                                (&s.machine, &s.app.read(cx).chat_home()),
                                            ) {
                                                s.attach_quick(files, None, window, cx);
                                            } else {
                                                s.file_error = Some("Computer changed. Attach the files again.".into());
                                                cx.notify();
                                            }
                                        });
                                    }
                                })
                                .detach();
                            })),
                    )
                    .child(ui::line_btn(&t, "quick-paste", 30.).aria_label("Paste file").child("Paste file").on_click(
                        cx.listener(|s, _: &ClickEvent, window, cx| {
                            s.paste_quick(false, window, cx);
                        }),
                    )),
            )
            .children(
                self.file_error
                    .clone()
                    .map(|e| ui::wrap(e).px(px(6.)).text_size(crate::ui::font(12.5)).text_color(t.bad)),
            )
            .children(said.map(|e| ui::wrap(e).px(px(6.)).text_size(crate::ui::font(12.5)).text_color(t.bad)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(sb_core::chat_states::GAP))
                    .flex_wrap()
                    .children(agy.or_else(|| self.switcher(&t, &menu, cx)))
                    .child(more)
                    .child(div().flex_1())
                    .child(start),
            )
            .into_any_element()
    }
}

fn project_folder(projects: &[sb_core::api::ApiProjectSummary], from: &str, folder: &str, to: &str) -> Option<String> {
    if folder.is_empty() {
        return Some(String::new());
    }
    let mut matches = projects
        .iter()
        .filter(|p| !p.id.is_empty() && p.copies.iter().any(|c| c.machine == from && c.folder == folder));
    let project = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let mut copies = project.copies.iter().filter(|c| c.machine == to && !c.folder.is_empty());
    let only = copies.next()?;
    copies.next().is_none().then(|| only.folder.clone())
}

#[test]
fn only_offer_a_known_project_copy() {
    let projects = serde_json::from_str::<Vec<sb_core::api::ApiProjectSummary>>(
        r#"[{"id":"p","copies":[{"machine":"a","folder":"notes"},{"machine":"b","folder":"work/notes"}]}]"#,
    )
    .unwrap();
    assert_eq!(project_folder(&projects, "a", "notes", "b").as_deref(), Some("work/notes"));
    assert_eq!(project_folder(&projects, "a", "other", "b"), None);
    let mut projects = projects;
    let mut other = projects[0].copies[1].clone();
    other.folder = "other".into();
    projects[0].copies.push(other);
    assert_eq!(project_folder(&projects, "a", "notes", "b"), None);
}

fn paste_as_text(keyboard: bool, text: Option<&str>) -> bool {
    keyboard && text.is_some_and(|t| !t.is_empty())
}

#[test]
fn keyboard_keeps_text_and_the_file_button_uses_the_picture() {
    assert!(paste_as_text(true, Some("  ")));
    assert!(paste_as_text(true, Some(r"C:\Work Folder\notes.txt")));
    assert!(!paste_as_text(false, Some("caption")));
    assert!(!paste_as_text(true, None));
    assert!(!paste_as_text(true, Some("")));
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
    fn auto_files_wait_for_a_destination_and_keep_the_prompt(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::quick(app.clone(), window, cx));
        w.update(cx, |s, window, cx| {
            s.pick_auto(cx);
            s.msg.update(cx, |m, cx| m.set_value("Read this", window, cx));
            s.restore_folder("work/notes".into(), window, cx);
            s.attach_quick(vec![], Some(("image.png".into(), vec![1])), window, cx);
            s.attach_quick(vec!["notes.txt".into()], None, window, cx);
            let queue = s.queued_files.as_ref().unwrap();
            assert_eq!((queue.files.len(), queue.images.len()), (1, 1));
            s.uploads.push("Read this".into());
            assert!(s.has_uploads(cx));
            assert_eq!(s.draft(cx).uploads, vec!["Read this".to_string()]);
            assert!(!s.can_start(cx));
            assert!(!s.uploading);
            let old = s.home.clone();
            s.home = "other".into();
            let seq = s.prev_seq;
            s.preview(cx);
            assert_eq!(s.prev_seq, seq);
            s.attach_quick(vec!["another.txt".into()], None, window, cx);
            assert!(s.file_error.is_some());
            assert_eq!(s.queued_files.as_ref().unwrap().files.len(), 1);
            s.home = old;
            s.queued_files = None;
            s.whole(window, cx);
            assert_eq!(s.draft(cx).msg, "Read this");
            assert_eq!(s.draft(cx).folder, "work/notes");
        })
        .unwrap();
    }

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
