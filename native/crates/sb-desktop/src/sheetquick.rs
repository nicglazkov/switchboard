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
        let empty = s.msg.read(cx).value().trim().is_empty();
        if empty
            && let Some((machine, folder, key, account, model, effort)) = &last
            && let Some(m) = s.app.read(cx).snap.machine(machine)
            && m.agent_features.get(key).is_some_and(|row| super::startfields::additional(key, row))
        {
            let mut choices = HashMap::from([("model".into(), model.clone()), ("effort".into(), effort.clone())]);
            if let Some(id) = account {
                choices.insert("account".into(), id.clone());
            }
            s.set_machine(machine.clone(), cx);
            s.extra = Some(super::startfields::Extra { key: key.clone(), choices });
            s.restore_folder(folder.clone(), window, cx);
        } else if empty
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
                s.agy_pick.restore(agent, model, effort);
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
                    s.restored_effort = true;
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

    // More options reuses this sheet, including pending attachments and upload callbacks.
    fn can_expand(&self) -> bool {
        !self.sending
    }

    pub fn is_sending(&self) -> bool {
        self.sending || self.upload_batches > 0 || self.queued_files.is_some()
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
        let typed = !self.message_text(cx).trim().is_empty();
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
        if self.home != home || self.sending || self.upload_batches > 0 || !self.offers("attachments", cx) {
            self.file_error = Some("Files were not added. Try attaching them again.".into());
            cx.notify();
            return;
        }
        // A queued transfer can already have files that need attaching again.
        if self.queued_files.is_none() {
            self.file_error = None;
        }
        if self.is_auto() || self.queued_files.is_some() {
            let queued =
                self.queued_files.get_or_insert_with(|| QueuedFiles { home, files: Vec::new(), images: Vec::new() });
            queued.files.extend(files);
            queued.images.extend(image);
            cx.notify();
            return;
        }
        self.upload_quick(files, image.into_iter().collect(), window, cx);
    }

    // Reattaching on a new computer can overlap the previous computer's last batch.
    fn finish_upload_batch(&mut self) {
        self.upload_batches -= 1;
    }

    fn attachment_error(&mut self, error: String) {
        match &mut self.file_error {
            Some(previous) => {
                previous.push(' ');
                previous.push_str(&error);
            }
            None => self.file_error = Some(error),
        }
    }

    fn upload_quick(
        &mut self,
        files: Vec<std::path::PathBuf>,
        images: Vec<(String, Vec<u8>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.offline(cx) {
            self.attachment_error(format!("{} is offline. Attach files when it reconnects.", self.label(cx)));
            cx.notify();
            return;
        }
        let home = self.app.read(cx).chat_home();
        self.upload_batches += 1;
        cx.notify();
        let machine = self.machine.clone();
        let core = self.app.read(cx).page_core.clone();
        let app = self.app.clone();
        let names = files
            .iter()
            .map(|p| p.file_name().unwrap_or_default().to_string_lossy().to_string())
            .chain(images.iter().map(|(name, _)| name.clone()));
        let used: usize = self.upload_bytes.values().map(|(_, bytes)| bytes.len()).sum();
        let mut room = (crate::term::upload::MAX as usize).saturating_sub(used);
        let ids: Vec<_> = app.update(cx, |s, cx| names.map(|n| s.work_notice("Upload", n, cx)).collect());
        cx.spawn_in(window, async move |this, cx| {
            let target = machine.clone();
            let tokens = ids.clone();
            let (paths, failed, mut unsure, retained) = cx
                .background_executor()
                .spawn(async move {
                    let mut retained = HashMap::new();
                    let mut unsure = std::collections::HashMap::new();
                    let files = files.into_iter().map(|file| {
                        let name = file.file_name().unwrap_or_default();
                        let data = match name.to_str() {
                            Some(_) => crate::term::upload::read_file(&file),
                            None => Err("Rename the file and attach it again.".into()),
                        };
                        (name.to_string_lossy().into_owned(), data)
                    });
                    let items = files.chain(images.into_iter().map(|(name, data)| (name, Ok(data))));
                    let (paths, failed) = attachment_results(items.zip(tokens).map(|((name, data), token)| {
                        let result = data.and_then(|bytes| {
                            if bytes.is_empty() {
                                return Err("Choose a file that isn't empty.".into());
                            }
                            if bytes.len() as u64 > crate::term::upload::MAX {
                                return Err("Choose a file no larger than 20 MB.".into());
                            }
                            let sent = std::sync::atomic::AtomicU64::new(0);
                            let result = core.upload_once(&target, &name, &bytes, &sent, &token);
                            if let Ok(file) = &result {
                                if bytes.len() <= room {
                                    room -= bytes.len();
                                    retained.insert(file.path.clone(), (name.clone(), bytes));
                                }
                            } else if matches!(sb_core::talk::outcome(&result), sb_core::talk::Outcome::Unsure) {
                                unsure.insert(token, (target.clone(), bytes));
                            }
                            result.map(|file| file.path).map_err(|e| e.to_string())
                        });
                        (name, result)
                    }));
                    (paths, failed, unsure, retained)
                })
                .await;
            app.update(cx, |a, cx| {
                for id in ids {
                    a.upload_result(&id, unsure.remove(&id), cx);
                }
            });
            let _ = this.update_in(cx, |s, window, cx| {
                s.finish_upload_batch();
                if home != s.app.read(cx).chat_home() {
                    s.file_error = Some("Home changed. Attach the files again.".into());
                    return cx.notify();
                }
                if machine != s.machine {
                    s.queue_transferred(paths, retained, failed);
                    return cx.notify();
                }
                if !paths.is_empty() {
                    let text = append_paths(&s.message_text(cx), &paths);
                    s.upload_bytes.extend(retained);
                    s.uploads.extend(paths);
                    s.msg.update(cx, |m, cx| m.set_value(text, window, cx));
                    s.keep_draft(cx);
                }
                if let Some(error) = failed {
                    s.attachment_error(error);
                }
                cx.notify();
            });
        })
        .detach();
    }

    // The editor needs a Window, but destination changes can also come from account or agent picks.
    // Drafts, previews and sends use the cleaned text even before the next paint.
    pub(super) fn message_text(&self, cx: &App) -> String {
        let mut text = self.msg.read(cx).value().to_string();
        for path in &self.retired_paths {
            text = without_upload(&text, path);
        }
        text
    }

    pub(super) fn sync_attachments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.retired_paths.is_empty() {
            let text = self.message_text(cx);
            self.retired_paths.clear();
            self.msg.update(cx, |m, cx| m.set_value(text, window, cx));
        }
    }

    fn queue_transferred(
        &mut self,
        paths: Vec<String>,
        mut retained: HashMap<String, (String, Vec<u8>)>,
        failed: Option<String>,
    ) {
        let mut missing = Vec::new();
        for path in paths {
            if let Some(file) = retained.remove(&path) {
                self.queue_upload(file);
            } else {
                missing.push(path.rsplit(['/', '\\']).next().unwrap_or_default().to_owned());
            }
        }
        if let Some(error) = failed {
            self.attachment_error(error);
        }
        if !missing.is_empty() {
            self.attachment_error(format!("Computer changed. Attach these files again: {}", missing.join(", ")));
        }
    }

    fn queue_upload(&mut self, file: (String, Vec<u8>)) {
        let queue = self.queued_files.get_or_insert_with(|| QueuedFiles {
            home: self.home.clone(),
            files: Vec::new(),
            images: Vec::new(),
        });
        queue.images.push(file);
    }

    pub(super) fn move_attachments(&mut self, cx: &App) {
        if self.uploads.is_empty() {
            return;
        }
        let mut text = self.message_text(cx);
        let mut missing = Vec::new();
        for path in std::mem::take(&mut self.uploads) {
            if !has_path(&text, &path) {
                continue;
            }
            text = without_upload(&text, &path);
            if let Some(file) = self.upload_bytes.remove(&path) {
                self.queue_upload(file);
            } else {
                missing.push(path.rsplit(['/', '\\']).next().unwrap_or_default().to_owned());
            }
            self.retired_paths.push(path);
        }
        self.upload_bytes.clear();
        if !missing.is_empty() {
            self.attachment_error(format!("Computer changed. Attach these files again: {}", missing.join(", ")));
        }
    }

    fn accepts_transfer(&self, m: &sb_core::Machine, cx: &App) -> bool {
        if let Some(extra) = &self.extra {
            return (self.is_auto() || self.machine == m.name)
                && extra.ready(m)
                && m.agent_features[&extra.key].iter().any(|v| v == "new_attachments");
        }
        let agent = self.selected_agent(cx);
        super::startfields::accepts_files(m, agent.key()) && sb_core::setup::start_advice(m, agent).is_none()
    }

    pub(super) fn file_targets(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        // Offer the whole batch once the upload in progress has returned.
        if self.upload_batches > 0 {
            return None;
        }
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
                || !self.accepts_transfer(m, cx)
                || (self.extra.is_none()
                    && !self.agy_on(cx)
                    && selected.as_ref().is_some_and(|a| {
                        !a.default
                            && !a
                                .machines
                                .iter()
                                .any(|r| r.machine == m.name && r.state == sb_core::accounts::State::SignedIn)
                    }))
            {
                continue;
            }
            found = true;
            let name = m.name.clone();
            let label = if sb_core::board::hide_computers(&app.snap) {
                "Attach files".to_string()
            } else {
                format!("Attach on {}", m.label)
            };
            row = row.child(
                ui::line_btn(t, SharedString::from(format!("attach-{name}")), 30.)
                    .aria_label(label.clone())
                    .child(label)
                    .on_click(cx.listener(move |s, _: &ClickEvent, window, cx| {
                        let app = s.app.read(cx);
                        if s.upload_batches > 0
                            || (!s.is_auto() && s.machine != name)
                            || !s.queued_files.as_ref().is_some_and(|q| q.home == app.chat_home())
                        {
                            return;
                        }
                        let Some(m) = app.snap.machine(&name).filter(|m| m.online == Some(true)) else {
                            s.attachment_error("That computer is offline.".into());
                            cx.notify();
                            return;
                        };
                        if !s.accepts_transfer(m, cx) {
                            return;
                        }
                        let folder = if s.is_auto() {
                            let Some((folder, false)) = s.target(cx) else { return };
                            Some(folder)
                        } else {
                            None
                        };
                        let Some(q) = s.queued_files.take() else { return };
                        if let Some(folder) = folder {
                            s.set_machine(name.clone(), cx);
                            s.newf.update(cx, |n, cx| n.set_value("", window, cx));
                            s.newf_auto = false;
                            s.pick_folder(folder, cx);
                        }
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
            self.uploads.iter().any(|path| has_path(&message, path))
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

    pub(super) fn attachment_buttons(&self, t: &Theme, cx: &Context<Self>) -> Option<gpui::Div> {
        self.offers("attachments", cx).then(|| self.file_controls(t, cx))
    }

    fn file_controls(&self, t: &Theme, cx: &Context<Self>) -> gpui::Div {
        div()
            .flex()
            .flex_wrap()
            .gap(px(sb_core::chat_states::GAP))
            .child(
                ui::line_btn(t, "quick-files", 30.)
                    .aria_label("Attach files")
                    .child(if self.upload_batches > 0 { "Uploading…" } else { "Attach files" })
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
            .child(ui::line_btn(t, "quick-paste", 30.).aria_label("Paste file").child("Paste file").on_click(
                cx.listener(|s, _: &ClickEvent, window, cx| {
                    s.paste_quick(false, window, cx);
                }),
            ))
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
        let selected =
            if self.extra.is_some() || self.agy_on(cx) { None } else { self.shown_account(&self.all_accounts(cx), cx) };
        let limit = selected.as_ref().and_then(|a| a.limit_words(AppState::now()));
        let place = self.where_text(cx);
        let alternatives = if self.extra.is_some() { None } else { self.quick_choices(&t, limit.is_some(), cx) };
        let account = self
            .extra
            .as_ref()
            .map(|x| x.quick_label(self.start_fields(cx)))
            .or_else(|| self.acp(cx).map(|a| a.name().to_string()))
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
                if s.can_expand() {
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
                    _ if self.first_agent(cx).is_some() => place,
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
            .when(
                self.is_auto()
                    && self.queued_files.is_none()
                    && !sb_core::board::hide_computers(&self.app.read(cx).snap),
                |d| d.child(self.preview_line(&t, cx)),
            )
            .children(self.file_targets(&t, cx))
            .children(alternatives)
            .children(limit.map(|line| ui::wrap(line).text_size(crate::ui::font(13.)).text_color(t.bad)))
            .children(self.attachment_buttons(&t, cx))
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
                    .when(self.extra.is_none(), |d| d.children(agy.or_else(|| self.switcher(&t, &menu, cx))))
                    .child(more)
                    .child(div().flex_1())
                    .child(self.first_button(&t, start.into_any_element(), cx)),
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

fn attachment_results(items: impl Iterator<Item = (String, Result<String, String>)>) -> (Vec<String>, Option<String>) {
    let mut paths = Vec::new();
    let mut error = None;
    let mut more = 0;
    for (name, result) in items {
        match result {
            Ok(path) => paths.push(path),
            Err(why) if error.is_none() => error = Some(format!("Couldn't attach {name}. {why}")),
            Err(_) => more += 1,
        }
    }
    if let Some(first) = &mut error {
        match more {
            0 => {}
            1 => first.push_str(" One other file failed."),
            n => first.push_str(&format!(" {n} other files failed.")),
        }
    }
    (paths, error)
}

#[test]
fn a_failed_attachment_keeps_the_reason_and_later_successes() {
    let (paths, error) = attachment_results(
        [
            ("notes".into(), Err("Choose the files inside it.".into())),
            ("a.txt".into(), Ok("files/a.txt".into())),
            ("b.txt".into(), Err("Offline.".into())),
            ("c.txt".into(), Ok("files/c.txt".into())),
        ]
        .into_iter(),
    );
    assert_eq!(paths, vec!["files/a.txt", "files/c.txt"]);
    assert_eq!(error.as_deref(), Some("Couldn't attach notes. Choose the files inside it. One other file failed."));
}

// An edited filename or a longer path typed by hand is not the attachment.
fn path_at(text: &str, start: usize, path: &str) -> bool {
    let before = &text[..start];
    let mut after = text[start + path.len()..].chars();
    !path.is_empty()
        && before.chars().next_back().is_none_or(|c| c.is_whitespace() || "(\"'[`".contains(c))
        && after.next().is_none_or(|c| {
            c.is_whitespace()
                || ")\"']`".contains(c)
                || (".,;:".contains(c) && after.next().is_none_or(char::is_whitespace))
        })
}

pub(super) fn has_path(text: &str, path: &str) -> bool {
    text.match_indices(path).any(|(i, _)| path_at(text, i, path))
}

fn without_upload(text: &str, path: &str) -> String {
    let mut out = String::new();
    let mut first = true;
    for line in text.split('\n') {
        if line == path {
            continue;
        }
        if !first {
            out.push('\n');
        }
        first = false;
        let mut from = 0;
        for (i, _) in line.match_indices(path) {
            if path_at(line, i, path) {
                out.push_str(&line[from..i]);
                from = i + path.len();
            }
        }
        out.push_str(&line[from..]);
    }
    out
}

#[test]
fn removing_an_attachment_preserves_longer_typed_paths() {
    let text = "/a b\nSee /a b, /a b.bak and /other/a b";
    assert_eq!(without_upload(text, "/a b"), "See , /a b.bak and /other/a b");
    assert!(!has_path("/a b.bak", "/a b"));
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
    fn first_batch_finishing_does_not_enable_start(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::quick(app.clone(), window, cx));
        w.update(cx, |s, _, _| {
            s.upload_batches = 2;
            s.finish_upload_batch();
            assert!(s.is_sending());
            s.finish_upload_batch();
            assert!(!s.is_sending());
        })
        .unwrap();
    }

    #[gpui::test]
    fn switching_computers_retires_paths_before_saving_or_sending(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::quick(app.clone(), window, cx));
        w.update(cx, |s, window, cx| {
            s.whole(window, cx);
            s.set_machine("desk".into(), cx);
            let cached = "/uploads/a.txt".to_string();
            let restored = r"C:\Uploads\b.txt".to_string();
            let first = "/short".to_string();
            let text = format!("Read these\n{first}\n{cached}\n{restored}\nKeep this /removed.txt");
            s.msg.update(cx, |m, cx| m.set_value(text.clone(), window, cx));
            s.uploads = vec![first.clone(), cached.clone(), restored, "/removed".into()];
            s.upload_bytes.insert(first, ("short".into(), vec![1]));
            s.upload_bytes.insert(cached, ("a.txt".into(), vec![3, 4]));
            s.set_machine("desk".into(), cx);
            assert_eq!(s.draft(cx).msg, text);
            s.set_machine("laptop".into(), cx);
            let draft = s.draft(cx);
            assert!(draft.uploads.is_empty());
            assert_eq!(draft.msg, "Read these\nKeep this /removed.txt");
            assert_eq!(
                s.queued_files.as_ref().unwrap().images,
                vec![("short".to_string(), vec![1u8]), ("a.txt".to_string(), vec![3u8, 4])]
            );
            let warning = s.file_error.as_deref().unwrap();
            assert!(warning.contains("b.txt") && !warning.contains("removed"));
            s.sync_attachments(window, cx);
            assert_eq!(s.msg.read(cx).value().to_string(), draft.msg);
            s.pick_auto(cx);
            assert_eq!(s.queued_files.as_ref().unwrap().images.len(), 2);
        })
        .unwrap();
    }

    #[gpui::test]
    fn moving_part_of_a_batch_keeps_the_missing_file_warning(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::quick(app, window, cx));
        w.update(cx, |s, window, cx| {
            s.msg.update(cx, |m, cx| m.set_value("Read these\n/old.txt\n/new.txt", window, cx));
            s.uploads = vec!["/old.txt".into(), "/new.txt".into()];
            s.upload_bytes.insert("/new.txt".into(), ("new.txt".into(), vec![1]));
            s.set_machine("offline-target".into(), cx);
            s.attach_quick(vec!["more.txt".into()], None, window, cx);
            assert!(s.file_error.as_deref().unwrap().contains("old.txt"));
            let batch = s.queued_files.take().unwrap();
            assert_eq!((batch.files.len(), batch.images.len()), (1, 1));
            assert!(s.offline(cx));
            s.upload_quick(batch.files, batch.images, window, cx);
            let warning = s.file_error.as_deref().unwrap();
            assert!(warning.contains("old.txt") && warning.contains("is offline"));
            assert_eq!(s.message_text(cx), "Read these");
        })
        .unwrap();
    }

    #[gpui::test]
    fn transfer_names_only_the_files_left_behind(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::quick(app, window, cx));
        w.update(cx, |s, _, _| {
            s.queue_transferred(
                vec!["/private/a.txt".into(), r"C:\uploads\b.txt".into(), "/ok.txt".into()],
                HashMap::from([("/ok.txt".into(), ("ok.txt".into(), vec![1]))]),
                Some("Upload failed.".into()),
            );
            assert_eq!(s.queued_files.as_ref().unwrap().images.len(), 1);
            assert_eq!(
                s.file_error.as_deref(),
                Some("Upload failed. Computer changed. Attach these files again: a.txt, b.txt")
            );
        })
        .unwrap();
    }

    #[gpui::test]
    fn queued_transfer_checks_the_selected_agent_instead_of_claude(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::quick(app, window, cx));
        w.update(cx, |s, _, cx| {
            let raw = serde_json::json!({"machines": [
                {"name": "studio", "label": "Studio", "online": true, "sessions": []}]});
            let mut snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
            let m = &mut snap.machines[0];
            s.machine = m.name.clone();
            s.extra = Some(super::super::startfields::Extra { key: "sample".into(), ..Default::default() });
            m.agent_features.insert("sample".into(), vec!["start".into(), "attach".into()]);
            assert!(!s.accepts_transfer(m, cx));
            m.agent_features.insert("claude".into(), vec!["new_chat".into()]);
            m.agent_features.get_mut("sample").unwrap().push("new_attachments".into());
            assert!(s.accepts_transfer(m, cx));
            assert!(s.reset_choice(cx).is_none());
            s.pick_auto(cx);
            assert!(s.accepts_transfer(m, cx));
            m.agent_features.get_mut("sample").unwrap().pop();
            m.agent_features.get_mut("claude").unwrap().push("new_attachments".into());
            assert!(!s.accepts_transfer(m, cx));
            s.machine = "other".into();
            assert!(!s.accepts_transfer(m, cx));
            s.machine = m.name.clone();
            m.agent_features.remove("sample");
            assert!(!s.accepts_transfer(m, cx));
        })
        .unwrap();
    }

    #[gpui::test]
    fn late_preferences_keep_the_restored_effort_even_in_more_options(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::quick(app, window, cx));
        w.update(cx, |s, window, cx| {
            s.opt.effort = "low".into();
            s.restored_effort = true;
            s.whole(window, cx);
            s.take_prefs(
                Some(ApiPrefs {
                    last: Some(ApiSetup { effort: Some("high".into()), ..Default::default() }),
                    ..Default::default()
                }),
                cx,
            );
            assert_eq!(s.opt.effort, "low");
        })
        .unwrap();
    }

    #[gpui::test]
    fn quick_keeps_offline_destination_and_names_the_selected_extra_account(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        app.update(cx, |a, _| {
            let raw = serde_json::json!({"machines": [
                {"name": "desk", "online": true, "sessions": []},
                {"name": "studio", "online": false, "sessions": []}]});
            a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), AppState::now());
            a.snap
                .machines
                .iter_mut()
                .find(|m| m.name == "studio")
                .unwrap()
                .agent_features
                .insert("sample".into(), vec!["start".into(), "new_name=Sample".into(), "new_account=Work".into()]);
            a.settings.last_chat = Some((
                "studio".into(),
                "notes".into(),
                "sample".into(),
                Some("Work".into()),
                String::new(),
                String::new(),
            ));
        });
        let w = cx.add_window(|window, cx| NewSheet::quick(app, window, cx));
        w.update(cx, |s, _, cx| {
            assert_eq!(s.machine, "studio");
            assert_eq!(s.folder, "notes");
            assert!(s.offline(cx));
            let extra = s.extra.as_ref().unwrap();
            assert_eq!(extra.quick_label(s.start_fields(cx)), "Sample, Work");
            assert_eq!(extra.quick_label(&["new_name=Sample".into()]), "Sample");
        })
        .unwrap();
    }

    #[gpui::test]
    fn opening_more_options_on_auto_keeps_attachment_controls_and_queue(cx: &mut gpui::TestAppContext) {
        let app = cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| NewSheet::quick(app, window, cx));
        w.update(cx, |s, window, cx| {
            s.pick_auto(cx);
            s.msg.update(cx, |m, cx| m.set_value("Review both", window, cx));
            s.attach_quick(vec![], Some(("image.png".into(), vec![1])), window, cx);
            s.attach_quick(vec!["notes.txt".into()], None, window, cx);
            assert!(s.attachment_buttons(&Theme::get(cx), cx).is_some());
            assert!(s.can_expand());
            s.whole(window, cx);
            assert_eq!(s.draft(cx).msg, "Review both");
            assert_eq!(s.queued_files.as_ref().unwrap().images.len(), 1);
            assert!(s.attachment_buttons(&Theme::get(cx), cx).is_some());
            assert_eq!(s.queued_files.as_ref().unwrap().files.len(), 1);
        })
        .unwrap();
    }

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
            assert_eq!(s.upload_batches, 0);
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

#[gpui::test]
fn first_chat_offers_install_then_sign_in(cx: &mut gpui::TestAppContext) {
    let app = cx.update(crate::state::init_for_test);
    let w = cx.add_window(|window, cx| NewSheet::quick(app.clone(), window, cx));
    for (installed, expected) in [(false, "Install"), (true, "Sign in")] {
        let setup = if installed {
            serde_json::json!({"version": "1.0"})
        } else {
            serde_json::json!({"action": "install", "command": "installer"})
        };
        let raw = serde_json::json!({"machines": [{
            "name": "desk", "label": "Desk", "online": true, "sessions": [],
            "agent_setup": {"claude": setup},
            "accounts": [{"id":"default","name":"Default","agent":"claude","signed_in":false,"installed":installed}]
        }]});
        app.update(cx, |a, _| a.snap = sb_core::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.));
        w.update(cx, |s, _, cx| {
            s.machine = "desk".into();
            assert_eq!(s.first_agent(cx).map(|(_, action)| action), Some(expected));
            assert!(!s.can_start(cx));
        })
        .unwrap();
    }
}
