//! One turn at a time. Playback must finish before the next microphone can
//! open. Closing invalidates timers and server replies, even after a reopen.
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
use mac::Audio;
#[cfg(not(target_os = "macos"))]
mod system;
#[cfg(not(target_os = "macos"))]
use system::Audio;

use crate::{state::AppState, theme::Theme, ui};
use gpui::{
    ClickEvent, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Window, div, px, relative,
};
use serde_json::json;
use std::time::{Duration, Instant};

#[derive(PartialEq, Clone, Copy)]
enum Phase {
    Closed,
    Ready,
    Listening,
    Thinking,
    Speaking,
    Waiting,
    Paused,
}

// The macOS shim has one audio stream and one event slot for the whole app.
// Keep ownership across the server round trip as well as recording and playback.
struct Turn(&'static std::sync::atomic::AtomicBool);

impl Turn {
    fn claim(slot: &'static std::sync::atomic::AtomicBool) -> Option<Self> {
        (!slot.swap(true, std::sync::atomic::Ordering::AcqRel)).then(|| Self(slot))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

#[test]
fn a_second_window_cannot_consume_another_windows_voice_answer() {
    static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let first = Turn::claim(&BUSY).unwrap();
    assert!(Turn::claim(&BUSY).is_none());
    assert!(Turn::claim(&BUSY).is_none());
    drop(first);
    assert!(Turn::claim(&BUSY).is_some());
}

// Advance only after local playback finished. Polling never needs a microphone.
fn after_reply(watch: bool, more: bool, press: bool) -> Phase {
    match (watch, more, press) {
        (true, _, _) => Phase::Waiting,
        (_, false, _) => Phase::Paused,
        (_, _, true) => Phase::Ready,
        _ => Phase::Listening,
    }
}

#[test]
fn only_hands_free_reopens_the_microphone() {
    for press in [true, false] {
        assert!(after_reply(true, true, press) == Phase::Waiting);
        assert!(after_reply(false, false, press) == Phase::Paused);
    }
    assert!(after_reply(false, true, true) == Phase::Ready);
    assert!(after_reply(false, true, false) == Phase::Listening);
}

pub(crate) fn shortcut(saved: Option<&str>) -> (&'static str, &'static str) {
    match saved {
        Some("F7") => ("voice7", "f7"),
        Some("F8") => ("voice8", "f8"),
        _ => ("voice6", "f6"),
    }
}

#[test]
fn the_terminal_reserves_only_the_selected_voice_key() {
    assert_eq!(shortcut(None), ("voice6", "f6"));
    assert_eq!(shortcut(Some("F7")), ("voice7", "f7"));
    assert_eq!(shortcut(Some("F8")), ("voice8", "f8"));
    assert_eq!(shortcut(Some("other")), shortcut(None));
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn cancelled_playback_never_reports_success() {
    let source = include_str!("speech.m");
    let (_, rest) = source.split_once("didCancelSpeechUtterance:").unwrap();
    let (cancel, _) = rest.split_once("didFinishSpeechUtterance:").unwrap();
    assert!(cancel.contains("s == speaker") && cancel.contains(r#"finish:@"E"#));
    assert!(!cancel.contains(r#"finish:@"D"#));
}

pub struct Voice {
    turn: Option<Turn>,
    app: Entity<AppState>,
    audio: Audio,
    active: bool,
    key_down: bool,
    phase: Phase,
    epoch: u64,
    session: String,
    ticket: Option<String>,
    watch: bool,
    listen_again: bool,
    line: String,
    words: String,
}

impl Drop for Voice {
    fn drop(&mut self) {
        if self.active {
            self.audio.stop();
        }
    }
}

impl Voice {
    pub fn new(app: Entity<AppState>) -> Self {
        Self {
            app,
            turn: None,
            audio: Audio::default(),
            active: false,
            key_down: false,
            phase: Phase::Closed,
            epoch: 0,
            session: String::new(),
            ticket: None,
            watch: false,
            listen_again: false,
            line: String::new(),
            words: String::new(),
        }
    }

    pub fn key(&self, cx: &gpui::App) -> &'static str {
        shortcut(self.app.read(cx).settings.voice_key.as_deref()).0
    }

    fn quiet(&mut self) {
        if self.active {
            self.audio.stop();
            self.active = false;
        }
    }

    fn pause(&mut self, note: &str, cx: &mut Context<Self>) {
        self.epoch += 1;
        self.quiet();
        self.turn = None;
        self.phase = Phase::Paused;
        self.ticket = None;
        self.watch = false;
        self.listen_again = false;
        self.line = note.to_owned();
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.key_down = false;
        if self.phase != Phase::Closed {
            self.pause("", cx);
            self.phase = Phase::Closed;
            self.words.clear();
            self.session.clear();
        }
    }

    pub fn press(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.key_down, true) {
            self.toggle(cx);
        }
    }

    pub fn release(&mut self, key: &str) {
        if matches!(key, "f6" | "f7" | "f8") {
            self.key_down = false;
        }
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        match self.phase {
            Phase::Ready => {
                self.epoch += 1;
                self.begin(false, cx);
            }
            Phase::Closed | Phase::Paused => {
                static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                self.turn = Turn::claim(&BUSY);
                if self.turn.is_none() {
                    self.pause("Voice is in use in another window. Finish there first.", cx);
                    return;
                }
                self.session = sb_core::talk::new_id();
                self.words.clear();
                self.line = "Try “Which chats need me?” or “What needs my attention?”".into();
                self.begin(false, cx);
            }
            Phase::Waiting | Phase::Thinking => self.pause("Paused. Check the chat for any work already sent.", cx),
            _ => self.pause("Press Talk to start again.", cx),
        }
    }

    fn begin(&mut self, speaking: bool, cx: &mut Context<Self>) {
        self.phase = if speaking { Phase::Speaking } else { Phase::Listening };
        self.active = true;
        if let Err(note) = self.audio.start(speaking.then_some(self.line.as_str())) {
            self.pause(note, cx);
            return;
        }
        cx.notify();
        let epoch = self.epoch;
        let start = Instant::now();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let more = this.update(cx, |s, cx| {
                    if epoch != s.epoch {
                        return false;
                    }
                    if start.elapsed().as_secs() >= if speaking { 70 } else { 30 } {
                        s.pause("Voice timed out. Press Talk to try again.", cx);
                        return false;
                    }
                    let Some(event) = s.audio.poll() else { return true };
                    if event == "P" {
                        if s.phase != Phase::Thinking {
                            s.phase = Phase::Thinking;
                            cx.notify();
                        }
                        return true;
                    }
                    s.quiet();
                    if let Some(reason) = event.strip_prefix('E') {
                        s.pause(reason, cx);
                    } else if speaking && event == "D" {
                        let press = s.app.read(cx).settings.voice_press;
                        let next = after_reply(s.watch, s.ticket.is_some() || s.listen_again, press);
                        match next {
                            Phase::Waiting => s.send("", cx),
                            Phase::Listening => s.begin(false, cx),
                            Phase::Ready => {
                                s.phase = next;
                                cx.notify();
                                // Do not keep the other windows locked out if the person walks away.
                                cx.spawn(async move |this, cx| {
                                    cx.background_executor().timer(Duration::from_secs(45)).await;
                                    let _ = this.update(cx, |s, cx| {
                                        if s.epoch == epoch && s.phase == Phase::Ready {
                                            s.pause("Time’s up. Press Talk to start again.", cx);
                                        }
                                    });
                                })
                                .detach();
                            }
                            _ => {
                                s.turn = None;
                                s.phase = Phase::Paused;
                                cx.notify();
                            }
                        }
                    } else if !speaking && event.starts_with('R') && !event[1..].trim().is_empty() {
                        let text = event[1..].trim();
                        if s.ticket.is_none() || s.words.is_empty() {
                            s.words = text.to_owned();
                        }
                        s.send(text, cx);
                    } else {
                        s.pause("I didn’t catch that. Press Talk to try again.", cx);
                    }
                    false
                });
                if !matches!(more, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn send(&mut self, text: &str, cx: &mut Context<Self>) {
        let watch = self.watch;
        self.phase = if watch { Phase::Waiting } else { Phase::Thinking };
        cx.notify();
        let core = self.app.read(cx).core.clone();
        let body = json!({"session": self.session, "ticket": self.ticket, "text": text,
            "heard": !watch && self.ticket.is_some()});
        let epoch = self.epoch;
        cx.spawn(async move |this, cx| {
            if watch {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                if !matches!(this.update(cx, |s, _| s.epoch == epoch), Ok(true)) {
                    return;
                }
            }
            let result = cx.background_executor().spawn(async move { core.voice(&body) }).await;
            let _ = this.update(cx, |s, cx| {
                if epoch != s.epoch {
                    return;
                }
                let Some(r) = result.filter(|v| v["ok"] == true) else {
                    s.pause("I couldn’t reach voice. Check the chat before trying again.", cx);
                    return;
                };
                if watch && r["watch"] != true {
                    s.words.clear();
                }
                s.ticket = r["ticket"].as_str().map(str::to_owned);
                s.listen_again = r["listen"] == true;
                s.watch = r["watch"] == true && s.ticket.is_some();
                let line = r["say"].as_str().unwrap_or("");
                if !line.is_empty() {
                    s.line = line.into();
                    s.begin(true, cx);
                } else if s.watch {
                    s.send("", cx);
                } else {
                    s.pause("Check the chat before trying again.", cx);
                }
            });
        })
        .detach();
    }
}

impl Render for Voice {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.phase == Phase::Closed {
            return div().absolute();
        }
        let t = Theme::get(cx);
        let key = shortcut(self.app.read(cx).settings.voice_key.as_deref()).1.to_ascii_uppercase();
        let status = match self.phase {
            Phase::Ready => "Your turn",
            Phase::Listening => "Listening",
            Phase::Speaking => "Speaking",
            Phase::Thinking => "Thinking",
            Phase::Waiting => "Waiting for a reply",
            _ => "Paused",
        };
        let mic = self.phase == Phase::Listening;
        let talk = matches!(self.phase, Phase::Ready | Phase::Paused);
        let action = if talk { "Talk" } else { "Pause" };
        let press = self.app.read(cx).settings.voice_press;
        let mut turns = div().flex().flex_wrap().gap(px(4.));
        for (label, manual) in [("Hands-free", false), ("Press each turn", true)] {
            turns =
                turns.child(ui::seg_btn(&t, label, manual == press, false).aria_label(label).child(label).on_click(
                    cx.listener(move |s, _: &ClickEvent, _, cx| {
                        s.app.update(cx, |app, cx| {
                            app.settings.voice_press = manual;
                            app.save_settings();
                            cx.notify();
                        });
                        cx.notify();
                    }),
                ));
        }
        let mut keys = div().flex().flex_wrap().items_center().gap(px(4.)).child("Talk or pause");
        for k in ["F6", "F7", "F8"] {
            keys = keys.child(ui::seg_btn(&t, k, key == k, false).aria_label(k).child(k).on_click(cx.listener(
                move |s, _: &ClickEvent, _, cx| {
                    s.app.update(cx, |app, cx| {
                        app.settings.voice_key = Some(k.into());
                        app.save_settings();
                        cx.notify();
                    });
                    cx.notify();
                },
            )));
        }
        let mut content = div()
            .id("voice-lines")
            .max_h(px(180.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.))
            .text_size(px(15.))
            .line_height(relative(1.4));
        if !self.words.is_empty() {
            content = content.child(ui::wrap(self.words.clone()).flex_none().text_color(t.ink2));
        }
        content = content.child(ui::wrap(self.line.clone()).flex_none().text_color(t.ink));
        if self.phase == Phase::Ready {
            content = content.child(ui::wrap(format!("Press {key} or Talk to reply.")).text_color(t.ink2));
        }
        let panel = div()
            .id("voice-panel")
            .occlude()
            .w(px(420.))
            .max_w_full()
            .max_h_full()
            .overflow_y_scroll()
            .bg(t.panel)
            .shadow(t.drop())
            .rounded(px(16.))
            .p(px(22.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .text_color(t.ink2)
            .text_size(px(13.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().size(px(12.)).rounded_full().bg(if mic { t.need } else { t.faint }))
                    .child(
                        div()
                            .flex_1()
                            .text_color(t.ink)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(21.))
                            .child(status),
                    )
                    .child(if mic { "Mic on" } else { "Mic off" }),
            )
            .child(content)
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        ui::primary_btn(&t, "voice-toggle", 36.)
                            .role(gpui::Role::Button)
                            .aria_label(action)
                            .child(action)
                            .on_click(cx.listener(|s, _: &ClickEvent, _, cx| s.toggle(cx))),
                    )
                    .child(
                        ui::line_btn(&t, "voice-close", 36.)
                            .role(gpui::Role::Button)
                            .aria_label("Close voice")
                            .child("Close voice")
                            .on_click(cx.listener(|s, _: &ClickEvent, _, cx| s.close(cx))),
                    ),
            )
            .child(turns)
            .child(keys)
            .child(ui::wrap("Use headphones to avoid echo. Only text goes to Switchboard."));
        div().absolute().inset_0().flex().items_center().justify_center().p(px(8.)).child(panel)
    }
}
