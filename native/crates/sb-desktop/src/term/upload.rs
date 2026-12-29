//! Files go to the chat's machine (the web app's d37dcc3): the chat usually runs on another computer, so a dropped,
//! attached or pasted file is sent there first (POST /api/upload), with a chip that shows its progress or what went
//! wrong, and then its path there is pasted into the chat (a bracketed paste, as if typed).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use alacritty_terminal::term::TermMode;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, PathPromptOptions, SharedString,
    StatefulInteractiveElement, Styled, div, px, relative,
};
use sb_core::term::keys;

use super::{Phase, TermTab};
use crate::theme::Theme;
use crate::ui;

/// The server's cap (server.py UPLOAD_MAX), checked here first so a big file fails at once with a clear word.
pub const MAX: u64 = 20 * 1024 * 1024;

pub enum UpState {
    Sending,
    WaitingForTerminal,
    /// On the chat's machine at this path, and whether the path went into the chat (only when it was attached).
    Done(String, bool),
    Failed(String),
    /// Not a file: something about attaching itself (a title and a line under it), kept until it is closed.
    Note(String, String),
    /// Something the person wrote that may not be in the chat: a title, a line under it, and the text.
    Wrote(Wrote, &'static str, String, String),
}

/// Whose text a card over the terminal shows, for when it is closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wrote {
    /// A message that isn't settled, by its id (state.rs `unsent`).
    Message(String),
    /// What was left in the box of this chat (typed.rs).
    Box(String),
}

pub struct Upload {
    pub id: u64,
    pub name: String,
    pub total: u64,
    pub sent: Arc<AtomicU64>,
    pub state: UpState,
}

/// A path as a shell reads it: as is when it is plain, else in single quotes (double quotes on Windows).
fn quote(p: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+:@".contains(c) || (cfg!(windows) && c == '\\');
    if !p.is_empty() && p.chars().all(plain) {
        p.to_string()
    } else if cfg!(windows) {
        format!("\"{p}\"")
    } else {
        format!("'{}'", p.replace('\'', "'\\''"))
    }
}

fn mb(n: u64) -> String {
    if n >= 1024 * 1024 { format!("{:.1} MB", n as f64 / 1048576.) } else { format!("{} KB", (n / 1024).max(1)) }
}

/// A file to send, read whole, or why it can't be. Run off the UI thread: a file on a slow disk or a network share
/// can take a while.
pub(crate) fn read_file(p: &Path) -> Result<Vec<u8>, String> {
    if p.is_dir() {
        return Err("You can't attach a folder. Choose the files inside it.".into());
    }
    match std::fs::metadata(p) {
        Ok(m) if m.len() > MAX => Err(format!("This file is {}. Choose a file no larger than 20 MB.", mb(m.len()))),
        Ok(m) if !m.is_file() => Err("Choose a regular file to attach.".into()),
        Ok(_) => {
            let file = std::fs::File::open(p).map_err(|e| format!("Couldn't read the file. {e}"))?;
            read_limited(file, MAX)
        }
        Err(e) => Err(format!("Couldn't read the file. {e} Check that it exists and you have permission to open it.")),
    }
}

fn read_limited(reader: impl std::io::Read, limit: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    reader.take(limit + 1).read_to_end(&mut bytes).map_err(|e| format!("Couldn't read the file. {e}"))?;
    if bytes.len() as u64 > limit {
        return Err("The file grew while it was being read. Choose a file no larger than 20 MB.".into());
    }
    Ok(bytes)
}

/// The line under a sent file's name.
fn done_line(path: &str, pasted: bool) -> String {
    if pasted {
        format!("Pasted its path: {path}")
    } else {
        format!("The file arrived, but the terminal wasn't ready. Paste this path when it reconnects. {path}")
    }
}

/// What a paste that waits for its chat's tab does next: `live`, ready for input; `ticks`, half-second looks so far.
pub(crate) fn paste_step(live: bool, ticks: u32) -> ReplyStep {
    if live {
        ReplyStep::Type
    } else if ticks < super::OPEN_WAIT_TICKS {
        ReplyStep::Wait
    } else {
        ReplyStep::GiveUp
    }
}

/// The notice when a pasted path never went in: its title, and the path to copy.
pub(crate) fn not_pasted(path: &str) -> (&'static str, String) {
    ("The file arrived. Check the chat and paste the path there.", format!("Its path: {}", path.trim()))
}

/// What a reply that waits for its chat's tab does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReplyStep {
    /// Attached: type it.
    Type,
    /// On its way (connecting, a resume running, a dropped link coming back): look again in a moment.
    Wait,
    /// The server says the chat is not running: bring it back, then wait for that.
    Resume,
    /// It will not open by itself (the resume failed, the computer is offline, it took too long): the card says
    /// the reply was not sent.
    GiveUp,
}

/// `reconnecting`: the tab's link dropped and is coming back by itself. `resumed`: this reply already brought the
/// chat back once (a second "not running" is not answered with another resume). `ticks`: half-second looks so far.
pub(crate) fn reply_step(phase: &Phase, reconnecting: bool, resumed: bool, ticks: u32) -> ReplyStep {
    match phase {
        Phase::Open => ReplyStep::Type,
        _ if ticks >= super::OPEN_WAIT_TICKS => ReplyStep::GiveUp,
        p if p.connecting() || reconnecting => ReplyStep::Wait,
        // let go of while off screen: it is connecting again (`reply_when_open` saw to that)
        Phase::Parked => ReplyStep::Wait,
        Phase::Need { need: sb_core::term::Need::Resume, .. } if !resumed => ReplyStep::Resume,
        _ => ReplyStep::GiveUp,
    }
}

async fn send_batch(paths: Vec<PathBuf>, mut send: impl AsyncFnMut(PathBuf, u32) -> Option<u32>) {
    // One reconnect wait for the drop. After that, each file still uploads and shows its path.
    let mut left = super::OPEN_WAIT_TICKS;
    for path in paths {
        let Some(remaining) = send(path, left).await else { break };
        left = remaining;
    }
}

type Destination = (String, Option<String>, Option<u64>);

impl TermTab {
    pub(super) fn upload_destination(&self) -> Destination {
        let job = matches!(self.phase, Phase::Job(_)).then_some(self.epoch);
        (self.machine.clone(), self.key.clone(), job)
    }

    pub(super) fn upload_key(&self, target: &Destination) -> Option<String> {
        if let Some((epoch, key)) = &self.upload_job
            && target.2 == Some(*epoch)
        {
            return Some(key.clone());
        }
        target.1.clone()
    }

    /// Files dropped on the terminal or picked with Attach.
    pub fn send_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.local.is_some() {
            // A local shell has the files already: their paths are typed, quoted for the shell, as a drop does in
            // any terminal.
            let text = paths.iter().map(|p| quote(&p.display().to_string())).collect::<Vec<_>>().join(" ");
            if !text.is_empty() && self.phase != Phase::Open {
                self.not_pasted_note("The local terminal isn't running. Drop the files in a running terminal.", cx);
            } else if !text.is_empty() {
                let bracketed = self.term.mode().contains(TermMode::BRACKETED_PASTE);
                self.typed(keys::paste(&format!("{text} "), bracketed), cx);
            }
            return;
        }
        let destination = self.upload_destination();
        // Read one at a time in the background, so the files still go in the order they were dropped.
        cx.spawn(async move |this, cx| {
            send_batch(paths, async |p, left| {
                this.upgrade()?;
                let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
                let read = cx.background_executor().spawn(async move { read_file(&p) }).await;
                let sent = this.update(cx, |t, cx| match read {
                    Ok(_) if !t.upload_target(&destination.0, t.upload_key(&destination).as_deref(), cx) => {
                        t.up_fail(name, "The chat changed. Attach the file again.".into(), cx);
                        gpui::Task::ready(left)
                    }
                    Ok(bytes) => t.upload(name, bytes, left, cx),
                    Err(why) => {
                        t.up_fail(name, why, cx);
                        gpui::Task::ready(left)
                    }
                });
                let transfer = sent.ok()?;
                Some(transfer.await)
            })
            .await;
        })
        .detach();
    }

    fn up_fail(&mut self, name: String, why: String, cx: &mut Context<Self>) {
        self.up_seq += 1;
        self.uploads.push(Upload {
            id: self.up_seq,
            name,
            total: 0,
            sent: Arc::new(AtomicU64::new(0)),
            state: UpState::Failed(why),
        });
        cx.notify();
    }

    /// Says over the terminal that something pasted did not go in, and why.
    pub(crate) fn not_pasted_note(&mut self, why: &str, cx: &mut Context<Self>) {
        self.note("Not pasted", why, cx);
    }

    /// The connection went before the hub had all of a paste, and is back.
    pub(crate) fn paste_cut_note(&mut self, cx: &mut Context<Self>) {
        self.note(
            "Paste cut off",
            "The connection dropped while pasting. Check whether any text is missing before you send.",
            cx,
        );
    }

    /// Ctrl+C was pressed while the program wasn't reading, and the rest of a paste went with it (a terminal on this
    /// computer).
    pub(crate) fn paste_stopped_note(&mut self, cx: &mut Context<Self>) {
        self.note("Paste cut off", "Ctrl+C stopped the paste. The remaining text wasn't sent.", cx);
    }

    /// A card with text the person wrote, over the terminal until they close it.
    pub(super) fn wrote_note(
        &mut self,
        of: Wrote,
        title: &'static str,
        why: String,
        text: String,
        cx: &mut Context<Self>,
    ) {
        self.wrote_gone(&of);
        self.up_fail(String::new(), String::new(), cx);
        if let Some(u) = self.uploads.last_mut() {
            u.state = UpState::Wrote(of, title, why, text);
        }
    }

    pub(super) fn wrote_gone(&mut self, which: &Wrote) {
        self.uploads.retain(|u| !matches!(&u.state, UpState::Wrote(of, ..) if of == which));
    }

    /// The person closed a card. A message it showed is settled with that.
    pub(super) fn close_card(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(at) = self.uploads.iter().position(|u| u.id == id) else { return };
        if let UpState::Wrote(of, _, _, text) = self.uploads.remove(at).state {
            match of {
                Wrote::Message(id) => self.app.update(cx, |a, cx| a.unsent_drop(&[id], cx)),
                Wrote::Box(_) => self.box_card_closed(&text, cx),
            }
        }
        cx.notify();
    }

    /// A card over the terminal, in place of an earlier one with this title.
    pub(super) fn note(&mut self, title: &str, why: &str, cx: &mut Context<Self>) {
        self.uploads.retain(|u| !matches!(&u.state, UpState::Note(t, _) if t == title));
        self.up_fail(String::new(), String::new(), cx);
        if let Some(u) = self.uploads.last_mut() {
            u.state = UpState::Note(title.into(), why.into());
        }
    }

    /// Whether a sent file's path can go in: `Type` now, `Wait` for a link that is coming back or for what waits to
    /// go in first (a chat that was just brought back is not ready at once), `GiveUp` when the terminal is not attached or
    /// the resume failed.
    pub(crate) fn path_step(&self) -> ReplyStep {
        if self.link_away() || self.phase.connecting() || self.settling() || self.replies > 0 {
            ReplyStep::Wait
        } else if self.phase == Phase::Open && self.conn.as_ref().is_none_or(|c| c.is_closed()) {
            // the link just went, and the tab is about to hear of it
            ReplyStep::Wait
        } else if self.phase == Phase::Open {
            // Settling ended. A plain terminal may never request bracketed paste.
            ReplyStep::Type
        } else {
            ReplyStep::GiveUp
        }
    }

    // The visible conversation takes the path as draft text even while the terminal reconnects.
    pub(super) fn upload_waits_for_terminal(&self) -> bool {
        self.visible_page().is_none() && self.path_step() == ReplyStep::Wait
    }

    pub(super) fn paste_upload(&mut self, path: &str, cx: &mut Context<Self>) -> bool {
        if self.path_step() != ReplyStep::Type {
            return false;
        }
        let bracketed = self.term.mode().contains(TermMode::BRACKETED_PASTE);
        let shown = if path.contains(' ') { format!("\"{path}\" ") } else { format!("{path} ") };
        let before = self.pasting;
        self.pasted(&shown, bracketed, cx);
        self.pasting > before
    }

    fn upload_target(&self, machine: &str, target: Option<&str>, cx: &gpui::App) -> bool {
        self.same_home(cx)
            && self.machine == machine
            && self.key.as_deref() == target
            && self.chat(cx).is_none_or(|s| Some(s.key.as_str()) == target)
    }

    // Uploads outlive view changes and sometimes the session itself.
    pub(super) fn deliver_upload(
        &mut self,
        machine: &str,
        target: Option<&str>,
        path: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.upload_target(machine, target, cx) {
            return false;
        }
        if let Some(page) = self.visible_page().or_else(|| self.sleeping().then(|| self.asleep_page(cx))) {
            page.update(cx, |p, cx| p.add_text(path, cx));
            return true;
        }
        self.paste_upload(path, cx)
    }

    /// Sends one file to the chat's machine, then pastes its path there into the chat.
    pub fn send_bytes(&mut self, name: String, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.upload(name, bytes, super::OPEN_WAIT_TICKS, cx).detach();
    }

    fn upload(&mut self, name: String, bytes: Vec<u8>, mut left: u32, cx: &mut Context<Self>) -> gpui::Task<u32> {
        if !self.same_home(cx) {
            self.up_fail(name, "The home changed. Reopen the chat and attach the file again.".into(), cx);
            return gpui::Task::ready(left);
        }
        if bytes.is_empty() {
            self.up_fail(name, "This file is empty. Choose a file with content.".into(), cx);
            return gpui::Task::ready(left);
        }
        self.up_seq += 1;
        let id = self.up_seq;
        let sent = Arc::new(AtomicU64::new(0));
        self.uploads.push(Upload {
            id,
            name: name.clone(),
            total: bytes.len() as u64,
            sent: sent.clone(),
            state: UpState::Sending,
        });
        let app = self.app.read(cx);
        let core = app.page_core.clone();
        let machine = self.machine.clone();
        let target = self.upload_destination();
        let state = self.app.clone();
        let work = state.update(cx, |a, cx| a.work_notice("Upload", name.clone(), cx));
        // Redraw while it goes, so the bar moves.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(150)).await;
                let going = this.update(cx, |t, cx| {
                    cx.notify();
                    t.uploads.iter().any(|u| u.id == id && matches!(u.state, UpState::Sending))
                });
                if !going.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let s2 = sent.clone();
            let token = work.clone();
            let (res, failed) = cx
                .background_executor()
                .spawn(async move {
                    let res = core.upload_once(&machine, &name, &bytes, &s2, &token);
                    let failed = matches!(sb_core::talk::outcome(&res), sb_core::talk::Outcome::Unsure);
                    (res, failed.then_some((machine, bytes)))
                })
                .await;
            state.update(cx, |a, cx| a.upload_result(&work, failed, cx));
            // Sent while the link was away: its path goes in once the link is back, behind what was typed.
            while left > 0 {
                if res.is_err() {
                    break;
                }
                let waiting = this.update(cx, |t, cx| {
                    if !t.upload_waits_for_terminal() {
                        return false;
                    }
                    if let Some(u) = t.uploads.iter_mut().find(|u| u.id == id && matches!(u.state, UpState::Sending)) {
                        u.state = UpState::WaitingForTerminal;
                        cx.notify();
                    }
                    true
                });
                if !waiting.unwrap_or(false) {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(500)).await;
                left -= 1;
            }
            let _ = this.update(cx, |t, cx| {
                let paste = match &res {
                    Ok(u) => Some(u.path.clone()),
                    Err(_) => None,
                };
                let key = t.upload_key(&target);
                let pasted = paste.as_deref().is_some_and(|path| t.deliver_upload(&target.0, key.as_deref(), path, cx));
                if let Some(u) = t.uploads.iter_mut().find(|u| u.id == id) {
                    u.state = match res {
                        Ok(r) => UpState::Done(r.path, pasted),
                        Err(e) => UpState::Failed(e.to_string()),
                    };
                }
                // A pasted file's chip leaves after a few seconds; one not pasted keeps its path in view, and a
                // failed one stays, until it is closed.
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs(5)).await;
                    let _ = this.update(cx, |t, cx| {
                        t.uploads.retain(|u| !(u.id == id && matches!(u.state, UpState::Done(_, true))));
                        cx.notify();
                    });
                })
                .detach();
                cx.notify();
            });
            left
        })
    }

    /// "Reply: <suggested reply>" from the details sheet: once the tab is attached, the reply goes in the same way a
    /// sent file's path does (a bracketed paste, as if typed), then Enter. A tab that was still connecting waits for
    /// Claude Code to draw its prompt first. A chat that is not running is brought back first, and the reply waits
    /// for that (`reply_step`). `done` always hears whether it went in, also when the tab closed meanwhile or its
    /// terminal would not open.
    ///
    /// The reply goes in alone: keys typed at the stopped chat before it are thrown away, and none are held while
    /// it is on its way (revive.rs `flush`). Held keys and the reply would otherwise land in one prompt line and be
    /// sent as one message.
    pub fn reply_when_open(
        &mut self,
        text: String,
        done: impl FnOnce(bool, &mut gpui::App) + 'static,
        cx: &mut Context<Self>,
    ) {
        // a tab that let go of its connection while off screen gets it back first (a chat stopped meanwhile is
        // then resumed by the loop below, as for any tab the list still had as running)
        if !self.same_home(cx) || self.waits_behind() || self.replies != 0 {
            cx.defer(move |cx| done(false, cx));
            return;
        }
        let key = self.key.clone();
        self.unpark(cx);
        let was_live = self.ready();
        self.replies += 1;
        self.settling = None;
        cx.spawn(async move |this, cx| {
            let went_in = async {
                if !was_live {
                    let (mut ticks, mut resumed) = (0, false);
                    loop {
                        let step = this.update(cx, |t, cx| {
                            if t.key != key || !t.same_home(cx) {
                                return ReplyStep::GiveUp;
                            }
                            let step = reply_step(&t.phase, t.reconnect.is_some(), resumed, ticks);
                            if step == ReplyStep::Resume {
                                t.start_way(sb_core::asleep::Way::Whole, cx);
                            }
                            step
                        });
                        match step {
                            Ok(ReplyStep::Type) => break,
                            Ok(ReplyStep::Resume) => resumed = true,
                            Ok(ReplyStep::Wait) => {}
                            Ok(ReplyStep::GiveUp) | Err(_) => return false,
                        }
                        cx.background_executor().timer(Duration::from_millis(500)).await;
                        ticks += 1;
                    }
                    cx.background_executor().timer(Duration::from_millis(1200)).await;
                }
                let valid = |t: &TermTab, cx: &gpui::App| {
                    t.phase == Phase::Open
                        && t.key == key
                        && t.same_home(cx)
                        && t.chat(cx).is_none_or(|s| s.requests.is_empty() && s.status.as_deref() != Some("waiting"))
                };
                let Ok(Some(epoch)) = this.update(cx, |t, cx| {
                    if !valid(t, cx) {
                        return None;
                    }
                    let bracketed = t.term.mode().contains(TermMode::BRACKETED_PASTE);
                    t.typing(cx);
                    t.conn.as_ref()?.try_send(sb_core::term::ws::ToHub::Input(keys::paste(&text, bracketed))).ok()?;
                    Some(t.epoch)
                }) else {
                    return false;
                };
                cx.background_executor().timer(Duration::from_millis(160)).await;
                this.update(cx, |t, cx| {
                    if t.epoch != epoch || !valid(t, cx) {
                        return false;
                    }
                    t.typing(cx);
                    t.conn.as_ref().is_some_and(|tx| tx.try_send(sb_core::term::ws::ToHub::Input(vec![b'\r'])).is_ok())
                })
                .unwrap_or(false)
            }
            .await;
            let _ = this.update(cx, |t, _| t.replies = t.replies.saturating_sub(1));
            cx.update(|cx| done(went_in, cx));
        })
        .detach();
    }

    /// Attach: the system file picker, then the same path as a drop.
    pub fn attach(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn(async move |this, cx| match rx.await {
            Ok(Ok(Some(paths))) => {
                let _ = this.update(cx, |t, cx| t.send_files(paths, cx));
            }
            // Linux asks the desktop's file chooser portal, and a bare window manager may have none: say so, and
            // what still works, instead of doing nothing.
            Ok(Err(e)) if cfg!(not(any(target_os = "macos", target_os = "windows"))) => {
                log::info!("file picker: {e:#}");
                let _ = this.update(cx, |t, cx| {
                    t.up_seq += 1;
                    let note = UpState::Note(
                        "Couldn't open the file picker".into(),
                        "Drag files onto the terminal instead.".into(),
                    );
                    t.uploads.push(Upload {
                        id: t.up_seq,
                        name: String::new(),
                        total: 0,
                        sent: Arc::new(AtomicU64::new(0)),
                        state: note,
                    });
                    cx.notify();
                });
            }
            _ => {}
        })
        .detach();
    }

    /// The chips over the bottom of the terminal: each file on its way, sent, or what went wrong.
    pub fn uploads_el(&self, t: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        if self.uploads.is_empty() {
            return None;
        }
        let label = if self.label.is_empty() { self.machine.clone() } else { self.label.clone() };
        let mut col = div().absolute().left(px(14.)).bottom(px(12.)).flex().flex_col().gap(px(6.)).max_w(px(460.));
        for u in &self.uploads {
            let id = u.id;
            let (title, sub, tone, frac) = match &u.state {
                UpState::Sending => {
                    let f = if u.total > 0 {
                        (u.sent.load(Ordering::Relaxed) as f32 / u.total as f32).clamp(0.02, 0.98)
                    } else {
                        0.5
                    };
                    (
                        format!("Sending {} to {label}", u.name),
                        format!("{} of {}", mb(u.sent.load(Ordering::Relaxed).min(u.total)), mb(u.total)),
                        t.run,
                        Some(f),
                    )
                }
                UpState::WaitingForTerminal => (
                    format!("{} is on {label}", u.name),
                    "Waiting for the terminal to accept the file path.".into(),
                    t.warm,
                    None,
                ),
                UpState::Done(p, pasted) => (format!("{} is on {label}", u.name), done_line(p, *pasted), t.warm, None),
                UpState::Failed(e) => (format!("Couldn't send {}", u.name), e.clone(), t.bad, None),
                UpState::Note(title, sub) => (title.clone(), sub.clone(), t.bad, None),
                UpState::Wrote(_, title, sub, _) => (title.to_string(), sub.clone(), t.bad, None),
            };
            let wrote = match &u.state {
                UpState::Wrote(.., text) => Some(text.clone()),
                _ => None,
            };
            let bad = matches!(u.state, UpState::Failed(_) | UpState::Note(..) | UpState::Wrote(..));
            col = col.child(
                div()
                    .id(SharedString::from(format!("up-{id}")))
                    .relative()
                    .overflow_hidden()
                    .pl(px(12.))
                    .pr(px(6.))
                    .py(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(ui::R_CARD))
                    .border_1()
                    .border_color(if bad { t.bad.alpha(0.5) } else { t.line2 })
                    .bg(t.panel2)
                    .shadow(t.drop())
                    .child(ui::icon(
                        match u.state {
                            UpState::Failed(_) | UpState::Note(..) | UpState::Wrote(..) => "warn",
                            UpState::Done(..) => "check",
                            UpState::Sending | UpState::WaitingForTerminal => "upload",
                        },
                        15.,
                        tone,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                ui::wrap(title)
                                    .text_size(crate::ui::font(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.ink),
                            )
                            .child(
                                ui::wrap(sub)
                                    .text_size(crate::ui::font(12.))
                                    .line_height(relative(1.35))
                                    .text_color(t.dim),
                            )
                            .children(wrote.clone().map(|text| {
                                ui::wrap(text)
                                    .id(SharedString::from(format!("up-text-{id}")))
                                    .max_h(px(120.))
                                    .overflow_y_scroll()
                                    .text_size(crate::ui::font(12.5))
                                    .line_height(relative(1.4))
                                    .text_color(t.ink)
                            })),
                    )
                    .children(wrote.map(|text| {
                        ui::line_btn(t, SharedString::from(format!("up-copy-{id}")), 24.)
                            .aria_label("Copy")
                            .child("Copy")
                            .on_click(move |_: &gpui::ClickEvent, _, cx| crate::state::copy_text(cx, text.clone()))
                    }))
                    .child(
                        ui::icon_btn(t, SharedString::from(format!("up-x-{id}")), "x", 24.)
                            .aria_label("Close file transfer")
                            .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| this.close_card(id, cx))),
                    )
                    .children(frac.map(|f| div().absolute().left_0().bottom_0().h(px(2.)).w(relative(f)).bg(t.run))),
            );
        }
        Some(col.into_any_element())
    }

    /// While files are dragged over the terminal: where they will go.
    pub fn drop_hint(&self, t: &Theme) -> AnyElement {
        let label = if self.label.is_empty() { self.machine.clone() } else { self.label.clone() };
        let (head, sub) = if self.local.is_some() {
            ("Drop to type its path".to_string(), "The path goes in at the cursor.")
        } else {
            (format!("Drop to send to {label}"), "Its path there is pasted into the chat. Files up to 20 MB.")
        };
        div()
            .absolute()
            .inset(px(10.))
            .rounded(px(ui::R_SHEET))
            .border_2()
            .border_dashed()
            .border_color(t.accent)
            .bg(t.accent.alpha(0.08))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .invisible()
            .group_drag_over::<gpui::ExternalPaths>("term-drop", |s| s.visible())
            .child(ui::icon("upload", 24., t.accent))
            .child(
                div().text_size(crate::ui::font(15.)).font_weight(FontWeight::SEMIBOLD).text_color(t.ink).child(head),
            )
            .child(div().text_size(crate::ui::font(12.5)).text_color(t.dim).child(sub))
            .into_any_element()
    }
}

#[cfg(test)]
mod quote_tests {
    use super::{MAX, done_line, quote, read_file};

    #[test]
    fn a_batch_waits_for_each_transfer_and_stops_when_the_tab_closes() {
        let mut events = Vec::new();
        smol::block_on(super::send_batch(vec!["a".into(), "b".into(), "c".into()], async |path, left| {
            events.push(format!("start {}", path.display()));
            smol::future::yield_now().await;
            events.push(format!("end {}", path.display()));
            if path == std::path::Path::new("a") {
                assert_eq!(left, super::super::OPEN_WAIT_TICKS);
                Some(0)
            } else {
                assert_eq!(left, 0, "the second upload must not start another reconnect wait");
                None
            }
        }));
        assert_eq!(events, ["start a", "end a", "start b", "end b"]);
    }

    #[test]
    fn plain_paths_stay_and_others_are_quoted() {
        assert_eq!(quote("/tmp/a-b_c.txt"), "/tmp/a-b_c.txt");
        if cfg!(windows) {
            assert_eq!(quote("C:\\My Files\\a.txt"), "\"C:\\My Files\\a.txt\"");
        } else {
            assert_eq!(quote("/tmp/my file.txt"), "'/tmp/my file.txt'");
            assert_eq!(quote("/tmp/it's"), "'/tmp/it'\\''s'");
        }
    }

    #[test]
    fn a_path_not_pasted_says_so() {
        assert_eq!(done_line("/tmp/a.png", true), "Pasted its path: /tmp/a.png");
        assert_eq!(
            done_line("/tmp/a.png", false),
            "The file arrived, but the terminal wasn't ready. Paste this path when it reconnects. /tmp/a.png"
        );
    }

    #[test]
    fn a_growing_file_stops_at_the_limit() {
        let mut source = &b"123456789"[..];
        assert!(super::read_limited(&mut source, 3).is_err());
        assert_eq!(source, b"56789");
    }

    #[test]
    fn reading_a_file_to_send() {
        let dir = crate::testdir::path("sb-upload-test");
        std::fs::create_dir_all(&dir).unwrap();
        let small = dir.join("a.txt");
        std::fs::write(&small, b"hello").unwrap();
        assert_eq!(read_file(&small).unwrap(), b"hello");
        let big = dir.join("big.bin");
        std::fs::File::create(&big).unwrap().set_len(MAX + 1).unwrap();
        assert_eq!(read_file(&big).unwrap_err(), "This file is 20.0 MB. Choose a file no larger than 20 MB.");
        assert!(read_file(&dir).unwrap_err().starts_with("You can't attach a folder"));
        assert!(read_file(&dir.join("missing")).unwrap_err().starts_with("Couldn't read the file"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use sb_core::term::Need;

    use super::super::OPEN_WAIT_TICKS;
    use super::{Phase, ReplyStep, not_pasted, paste_step, reply_step};

    fn need(need: Need) -> Phase {
        Phase::Need { need, message: String::new() }
    }

    #[test]
    fn a_path_for_a_chat_that_never_opens_is_not_pasted_and_says_so() {
        let steps: Vec<_> = (0..=OPEN_WAIT_TICKS).map(|n| paste_step(false, n)).collect();
        let (last, before) = steps.split_last().unwrap();
        assert!(before.iter().all(|s| *s == ReplyStep::Wait));
        assert_eq!(*last, ReplyStep::GiveUp, "never typed into a terminal that isn't open");
        assert_eq!(paste_step(true, 3), ReplyStep::Type);
        assert_eq!(paste_step(true, OPEN_WAIT_TICKS), ReplyStep::Type, "it made it just then");
        let (title, sub) = not_pasted("'/tmp/my file.txt' ");
        assert_eq!(title, "The file arrived. Check the chat and paste the path there.");
        assert_eq!(sub, "Its path: '/tmp/my file.txt'");
    }

    #[test]
    fn a_reply_to_a_stopped_chat_waits_for_its_resume() {
        // the tab was opened with a resume: the job, the ticket, the dial, then attached
        for p in [Phase::Job(String::new()), Phase::Job("j1".into()), Phase::Ticket, Phase::Dial, Phase::Hub] {
            assert_eq!(reply_step(&p, false, false, 0), ReplyStep::Wait, "{p:?}");
            // a slow resume (over a minute) is still waited for
            assert_eq!(reply_step(&p, false, true, 160), ReplyStep::Wait, "{p:?}");
        }
        assert_eq!(reply_step(&Phase::Open, false, true, 160), ReplyStep::Type);
    }

    #[test]
    fn a_reply_to_a_tab_that_let_go_waits_for_it_to_connect_again() {
        assert_eq!(reply_step(&Phase::Parked, false, false, 0), ReplyStep::Wait);
        // connecting again, as after a dropped link
        assert_eq!(reply_step(&Phase::Ticket, true, false, 1), ReplyStep::Wait);
        // its chat was stopped while the tab was off screen: the server says so, and the reply brings it back
        assert_eq!(reply_step(&need(Need::Resume), false, false, 2), ReplyStep::Resume);
        assert_eq!(reply_step(&Phase::Parked, false, false, OPEN_WAIT_TICKS), ReplyStep::GiveUp);
    }

    #[test]
    fn a_reply_brings_a_chat_back_once() {
        // the list said it was running, the server says it is not: the reply resumes it instead of being dropped
        assert_eq!(reply_step(&need(Need::Resume), false, false, 1), ReplyStep::Resume);
        // resumed, and the server still says it is not running: no second go, the card says not sent
        assert_eq!(reply_step(&need(Need::Resume), false, true, 60), ReplyStep::GiveUp);
    }

    #[test]
    fn a_reply_that_cannot_go_in_says_so_at_once() {
        let ended = Phase::Ended { note: String::new(), retry: true, code: None };
        for p in [Phase::Failed("The resume failed.".into()), need(Need::Offline), need(Need::Terminal), ended] {
            assert_eq!(reply_step(&p, false, false, 3), ReplyStep::GiveUp, "{p:?}");
        }
        // a dropped link that is coming back by itself is waited for
        assert_eq!(reply_step(&Phase::Ticket, true, false, 3), ReplyStep::Wait);
        // never for ever
        assert_eq!(reply_step(&Phase::Job("j1".into()), false, true, OPEN_WAIT_TICKS), ReplyStep::GiveUp);
        assert_eq!(reply_step(&Phase::Open, false, true, OPEN_WAIT_TICKS), ReplyStep::Type, "it made it just then");
        // covers a resume of over a minute and the attach after it
        const { assert!(OPEN_WAIT_TICKS / 2 >= 120) };
    }
}
