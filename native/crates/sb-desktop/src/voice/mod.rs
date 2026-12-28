//! One conversation per app. Only this window owns the microphone.
mod mind;
use mind::{Draft, Feed, Mind, normalized, safe, tail};
use sb_core::{
    Core,
    durable::Store,
    talk::{Outcome, job_outcome, new_id},
};
use std::{cell::RefCell, collections::VecDeque, sync::Arc};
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

const START: &[u8] = include_bytes!("start.wav");
const END: &[u8] = include_bytes!("end.wav");
const HEARD: &[u8] = include_bytes!("heard.wav");
const WORK: &[u8] = include_bytes!("working.wav");
const YOURS: &[u8] = include_bytes!("yourTurn.wav");
const MUTE: &[u8] = include_bytes!("muted.wav");
const UNMUTE: &[u8] = include_bytes!("unmuted.wav");
const PROBLEM: &[u8] = include_bytes!("problem.wav");

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Recovery {
    pending: Option<Draft>,
    words: String,
    #[serde(default)]
    proposal: Option<String>,
    cut: Option<String>,
    more: bool,
}

pub struct Voice {
    app: Entity<AppState>,
    pub target: RefCell<Option<String>>,
    audio: Audio,
    key_down: bool,
    board_retry: bool,
    pub open: bool,
    epoch: u64,
    note: String,
    call: Option<Call>,
}

struct Call {
    _turn: Turn,
    core: Arc<Core>,
    base: String,
    key: String,
    lease: String,
    store: Store,
    clock: Instant,
    mind: Mind,
    feed: Feed,
    queue: VecDeque<String>,
    speaking: String,
    played: String,
    output_started: bool,
    previous: String,
    progress: bool,
    mic: bool,
    ready: bool,
    started: bool,
    active_until: f64,
    rotating: bool,
    spoken_at: f64,
    sealing: Option<f64>,
    finish_requested: bool,
    manual: bool,
    armed: bool,
    pending: Option<Draft>,
    sending: bool,
    failed: bool,
    wake: bool,
    polling: bool,
    poll_at: f64,
    lease_at: f64,
    pulse: f64,
    progress_at: f64,
    chime: Option<f64>,
    question: bool,
    saved_at: f64,
    dirty: bool,
    checkpoint: Option<std::thread::JoinHandle<bool>>,
    hidden: bool,
    board_id: String,
    ticket: Option<String>,
    watching: bool,
    heard_prompt: bool,
    prompt_ticket: Option<String>,
    proposal: Option<String>,
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn board_command(text: &str) -> bool {
    let s = normalized(text);
    if ["tell me ", "tell us ", "ask me ", "ask us ", "answer me "].iter().any(|p| s.starts_with(*p)) {
        return false;
    }
    matches!(
        s.as_str(),
        "go back"
            | "back to the board"
            | "stop talking"
            | "end voice"
            | "what needs me"
            | "who needs me"
            | "what is working"
            | "which chats need me"
            | "which chats are working"
    ) || [
        "open ",
        "talk to ",
        "switch to ",
        "tell ",
        "ask ",
        "answer ",
        "read the question in ",
        "start work in ",
        "go check on the ci for ",
    ]
    .iter()
    .any(|prefix| s.starts_with(*prefix))
}

#[test]
fn recovery_keeps_the_proposal_and_the_next_sentence_separate() {
    let saved = Recovery {
        proposal: Some("Check the build".into()),
        words: "Use the last version".into(),
        ..Recovery::default()
    };
    let restored: Recovery = serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
    assert_eq!(restored.words, saved.words);
    assert_eq!(restored.proposal, saved.proposal);
    let old: Recovery = serde_json::from_value(json!({"words":"Earlier", "more":false})).unwrap();
    assert!(old.proposal.is_none());
}

#[test]
fn board_navigation_requires_a_whole_command() {
    assert!(!board_command("Tell me to stop talking about it"));
    assert!(!board_command("Go back to the old version"));
    assert!(board_command("Go back."));
    assert!(board_command("Open Work"));
    assert!(!board_command("Please go back to the earlier test"));
}

fn change_focus(mind: &mut Mind, entering: bool) {
    mind.cut = None;
    mind.more = false;
    mind.heard.clear();
    mind.waiting = false;
    mind.suppressed = false;
    if entering && !mind.words.is_empty() {
        mind.hold();
    }
}

#[test]
fn changing_focus_keeps_the_unfinished_turn_but_not_the_old_reply() {
    let mut mind = Mind::default();
    mind.recognize("First part", 0., None);
    mind.seal();
    mind.cut = Some("old reply".into());
    change_focus(&mut mind, true);
    mind.recognize("last part", 1200., None);
    assert_eq!(mind.words, "First part last part");
    assert!(!mind.due(1300.));
    assert!(mind.cut.is_none());
    change_focus(&mut mind, false);
    assert_eq!(mind.words, "First part last part");
}

impl Call {
    // Keep the audio owner, clock and recognized words. Rotate only chat state.
    fn move_to(&mut self, key: String) -> bool {
        use std::hash::{Hash, Hasher};
        if self.pending.is_some() || self.sending || !self.save() {
            return false;
        }
        let Some(dir) = self.core.cache_dir() else { return false };
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        (&self.base, &key).hash(&mut hash);
        let store =
            Store::new(std::path::PathBuf::from(dir).join(format!("voice-{:016x}.json", hash.finish()))).private();
        let (saved, _) = store.load_json::<Recovery>();
        if store.broken() || saved.is_some_and(|r| !r.words.is_empty() || r.pending.is_some() || r.proposal.is_some()) {
            return false;
        }
        let mut data = self.snapshot();
        data.cut = None;
        data.more = false;
        if store.put_json(&data, false).is_err() || self.store.put_json(&Recovery::default(), false).is_err() {
            return false;
        }
        self.lease("off");
        self.ticket = None;
        self.watching = false;
        self.prompt_ticket = None;
        self.heard_prompt = false;
        self.chime = None;
        self.previous.clear();
        self.progress_at = self.clock.elapsed().as_secs_f64() + 12.;
        self.hidden = true;
        self.key = key;
        self.lease = new_id();
        self.lease_at = 0.;
        self.store = store;
        self.polling = false;
        self.poll_at = 0.;
        self.feed = Feed::default();
        self.queue.clear();
        change_focus(&mut self.mind, !self.key.is_empty());
        true
    }

    fn snapshot(&self) -> Recovery {
        Recovery {
            pending: self.pending.clone(),
            words: self.mind.words.clone(),
            proposal: self.proposal.clone(),
            cut: self.mind.cut.clone(),
            more: self.mind.more,
        }
    }

    fn checkpoint(&mut self, time: f64) -> bool {
        if self.checkpoint.as_ref().is_some_and(|write| !write.is_finished()) {
            return true;
        }
        if let Some(write) = self.checkpoint.take()
            && !write.join().unwrap_or(false)
        {
            return false;
        }
        if self.dirty && time - self.saved_at >= 0.5 {
            let store = self.store.clone();
            let data = self.snapshot();
            self.checkpoint = Some(std::thread::spawn(move || store.put_json(&data, false).is_ok()));
            self.saved_at = time;
            self.dirty = false;
        }
        true
    }

    fn save(&mut self) -> bool {
        // A partial must never overwrite a send receipt or a later discard.
        if let Some(write) = self.checkpoint.take() {
            let _ = write.join();
        }
        self.dirty = self.store.put_json(&self.snapshot(), false).is_err();
        self.saved_at = self.clock.elapsed().as_secs_f64();
        !self.dirty
    }

    fn lease(&self, op: &'static str) {
        if self.key.is_empty() {
            return;
        }
        let (machine, sid) = self.key.split_once(':').unwrap_or_default();
        let body = json!({"machine":machine,"sid":sid,"id":self.lease,"op":op});
        let (core, base) = (self.core.clone(), self.base.clone());
        std::thread::spawn(move || {
            let _ = core.spoken(&base, &body, &new_id());
        });
    }

    fn cut(&mut self, audio: &mut Audio) {
        self.queue.clear();
        self.chime = None;
        if self.speaking.is_empty() {
            return;
        }
        audio.hush();
        if !self.progress {
            self.mind.cut = Some(tail(&format!("{}{}", self.mind.heard, self.played), 2000));
        }
        self.mind.echo = tail(&self.played, 120);
        self.mind.until = self.clock.elapsed().as_secs_f64() + 0.65;
        self.speaking.clear();
        self.played.clear();
        self.mind.suppressed = true;
    }

    fn listen(&mut self, audio: &mut Audio) -> Result<(), &'static str> {
        if self.mic
            || (self.key.is_empty() && self.ticket.is_some() && !self.watching && !self.heard_prompt)
            || self.mind.muted
            || (self.manual && !self.armed)
            || (!cfg!(target_os = "macos") && !self.speaking.is_empty())
        {
            return Ok(());
        }
        audio.start(None)?;
        self.mic = true;
        self.ready = !cfg!(target_os = "macos");
        if self.ready && !self.started {
            audio.cue(START);
            self.started = true;
        }
        Ok(())
    }

    fn recognize(&mut self, text: &str, time: f64) -> bool {
        // Unplayed words in a long reply cannot be speaker echo.
        let playing = (!self.speaking.is_empty()).then_some(self.played.as_str());
        self.mind.recognize(text, time, playing)
    }

    fn end_audio(&mut self, audio: &mut Audio) {
        // Save already delivered revisions between ticks, without dispatching a command.
        if self.mic {
            let time = self.clock.elapsed().as_secs_f64();
            for _ in 0..256 {
                let Some(event) = audio.poll() else { break };
                if event == "B" {
                    self.mind.seal();
                } else if let Some(text) = event.strip_prefix('R') {
                    self.recognize(text, time);
                    if !cfg!(target_os = "macos") {
                        break;
                    }
                } else if event.starts_with('E') || event == "F" {
                    break;
                }
            }
        }
        audio.stop();
    }

    fn stop_mic(&mut self, audio: &mut Audio) {
        if self.mic {
            audio.mute();
        }
        self.mic = false;
        self.ready = false;
        self.rotating = false;
        self.sealing = None;
        self.mind.seal();
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        self.save();
        self.lease("off");
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        if let Some(c) = &mut self.call {
            c.end_audio(&mut self.audio);
        }
    }
}

impl Voice {
    pub fn new(app: Entity<AppState>) -> Self {
        Self {
            app,
            target: RefCell::default(),
            audio: Audio::default(),
            key_down: false,
            board_retry: false,
            open: false,
            epoch: 0,
            note: String::new(),
            call: None,
        }
    }

    pub fn key(&self, cx: &gpui::App) -> &'static str {
        shortcut(self.app.read(cx).settings.voice_key.as_deref()).0
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.key_down = false;
        self.board_retry = false;
        self.epoch += 1;
        if let Some(c) = &mut self.call {
            c.end_audio(&mut self.audio);
            self.audio.cue(END);
            self.call = None;
        }
        self.open = false;
        cx.notify();
    }

    fn pause(&mut self, why: &str, cx: &mut Context<Self>) {
        let board = self.board_retry;
        self.close(cx);
        self.board_retry = board;
        self.open = true;
        self.note = why.into();
    }

    pub fn press(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.key_down, true) {
            self.toggle(cx);
        }
    }

    pub fn release(&mut self, key: &str) {
        if matches!(key, "f6" | "f7" | "f8") {
            if !std::mem::take(&mut self.key_down) {
                return;
            }
            if let Some(c) = &mut self.call
                && c.manual
                && cfg!(target_os = "macos")
            {
                c.armed = false;
                c.mind.released(c.clock.elapsed().as_secs_f64());
                if c.ready && c.sealing.is_none() {
                    self.audio.seal();
                    c.sealing = Some(c.clock.elapsed().as_secs_f64());
                } else if !c.ready {
                    c.stop_mic(&mut self.audio);
                }
            }
        }
    }

    pub fn board(&mut self, cx: &mut Context<Self>) {
        if self.call.is_none() {
            self.load_voice(String::new(), cx);
        }
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = &mut self.call {
            if c.question {
                return;
            }
            if !c.speaking.is_empty() {
                if c.key.is_empty() && !c.heard_prompt && !c.watching {
                    // An interrupted prompt cannot authorize a later yes.
                    c.ticket = None;
                    c.prompt_ticket = None;
                    if let Some(words) = c.proposal.take() {
                        c.mind.words = words;
                        c.mind.seal();
                        c.mind.hold();
                        c.mind.muted = true;
                        self.note = "Check your words before asking again.".into();
                    }
                    c.save();
                }
                c.cut(&mut self.audio);
                c.armed = !c.mind.muted;
            } else if c.manual && !c.armed {
                c.armed = true;
                c.mind.muted = false;
            } else {
                self.mute(cx);
                return;
            }
            cx.notify();
            return;
        }
        self.open = true;
        self.note.clear();
        cx.notify();
        if self.board_retry {
            self.board(cx);
            return;
        }
        let target = self.target.borrow().clone();
        let Some(key) = target else {
            self.note = "Choose Talk on the board or open a chat.".into();
            return;
        };
        self.load_voice(key, cx);
    }

    fn load_voice(&mut self, key: String, cx: &mut Context<Self>) {
        self.open = true;
        self.note.clear();
        cx.notify();
        let board = key.is_empty();
        self.board_retry = board;
        let app = self.app.read(cx);
        let core = app.core.clone();
        let Some(base) = core.server() else {
            self.note = "Reconnect to home, then choose Talk.".into();
            return;
        };
        let Some(dir) = core.cache_dir() else {
            self.note = "No local storage for unsent words. Check storage.".into();
            return;
        };
        static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let Some(turn) = Turn::claim(&BUSY) else {
            self.note = "Voice is in use in another window.".into();
            return;
        };
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        (&base, &key).hash(&mut hash);
        let store =
            Store::new(std::path::PathBuf::from(dir).join(format!("voice-{:016x}.json", hash.finish()))).private();
        self.epoch += 1;
        let epoch = self.epoch;
        let held = self.key_down;
        self.note = "Opening voice…".into();
        cx.spawn(async move |this, cx| {
            let (store, saved) = cx
                .background_executor()
                .spawn(async move {
                    let (saved, _) = store.load_json::<Recovery>();
                    (store, saved.unwrap_or_default())
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                if v.epoch != epoch {
                    return;
                }
                if (!board && v.target.borrow().as_ref() != Some(&key))
                    || !Arc::ptr_eq(&v.app.read(cx).core, &core)
                    || core.server().as_ref() != Some(&base)
                {
                    v.close(cx);
                    return;
                }
                v.note.clear();
                v.begin(turn, (base, key), store, saved, held, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn begin(
        &mut self,
        turn: Turn,
        target: (String, String),
        store: Store,
        saved: Recovery,
        held: bool,
        cx: &mut Context<Self>,
    ) {
        let (base, key) = target;
        let board = key.is_empty();
        let app = self.app.read(cx);
        let core = app.core.clone();
        if store.broken() {
            self.note = "Can’t read your saved words. Check local storage.".into();
            return;
        }
        if saved.pending.as_ref().is_some_and(|d| !d.belongs_to(&key)) {
            self.note = "The saved message belongs to another chat.".into();
            return;
        }
        let mut mind = Mind::default();
        let mut proposal = saved.proposal;
        mind.words = saved.words;
        if board && proposal.is_some() && (mind.words.is_empty() || normalized(&mind.words) == "yes") {
            mind.words = proposal.take().unwrap_or_default();
        }
        mind.cut = saved.cut;
        mind.more = saved.more;
        mind.seal();
        mind.locked = !mind.words.is_empty();
        mind.muted = mind.locked || saved.pending.is_some();
        if mind.muted {
            self.note = "Check the saved words and the chat before sending.".into();
        }
        self.call = Some(Call {
            _turn: turn,
            core,
            base,
            key,
            lease: new_id(),
            store,
            clock: Instant::now(),
            mind,
            feed: Feed::default(),
            queue: VecDeque::new(),
            speaking: String::new(),
            played: String::new(),
            output_started: false,
            previous: String::new(),
            progress: false,
            mic: false,
            ready: false,
            started: false,
            active_until: 0.,
            rotating: false,
            spoken_at: 0.,
            sealing: None,
            finish_requested: false,
            manual: !board && app.settings.voice_press,
            armed: board || !app.settings.voice_press || !cfg!(target_os = "macos") || !held || self.key_down,
            failed: saved.pending.is_some(),
            pending: saved.pending,
            sending: false,
            wake: false,
            polling: false,
            poll_at: 0.,
            lease_at: 0.,
            pulse: 2.,
            progress_at: 12.,
            chime: None,
            question: false,
            saved_at: 0.,
            dirty: false,
            checkpoint: None,
            hidden: true,
            board_id: new_id(),
            ticket: None,
            watching: false,
            heard_prompt: false,
            prompt_ticket: None,
            proposal,
        });
        self.epoch += 1;
        let epoch = self.epoch;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(80)).await;
                if !matches!(
                    this.update(cx, |s, cx| {
                        if s.epoch != epoch {
                            return false;
                        }
                        s.tick(cx);
                        s.call.is_some()
                    }),
                    Ok(true)
                ) {
                    break;
                }
            }
        })
        .detach();
    }

    fn mute(&mut self, cx: &mut Context<Self>) {
        let Some(c) = &mut self.call else { return };
        c.mind.muted = !c.mind.muted;
        if c.mind.muted {
            if c.sending && c.pending.as_ref().is_some_and(|d| d.wire.is_none()) {
                c.failed = true;
            }
            c.finish_requested = false;
            c.stop_mic(&mut self.audio);
            if !c.mind.words.is_empty() {
                c.mind.hold();
            }
            self.audio.cue(MUTE);
        } else {
            c.armed = true;
            if !c.failed {
                self.note.clear();
            }
            self.audio.cue(UNMUTE);
        }
        cx.notify();
    }

    fn valid(&self, cx: &gpui::App) -> bool {
        self.call.as_ref().is_some_and(|c| {
            (self.board_retry || self.target.borrow().as_ref() == Some(&c.key))
                && Arc::ptr_eq(&self.app.read(cx).core, &c.core)
                && c.core.server().as_ref() == Some(&c.base)
                && (c.key.is_empty() || self.app.read(cx).snap.session(&c.key).is_some())
        })
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        if !self.valid(cx) {
            self.pause("The chat or home changed. Voice stopped.", cx);
            return;
        }
        let c = self.call.as_mut().unwrap();
        let time = c.clock.elapsed().as_secs_f64();
        let board = c.key.is_empty();
        let s = self.app.read(cx).snap.session(&c.key);
        let question = s.is_some_and(|s| {
            s.waiting
                || s.ask.is_some()
                || !s.starts.is_empty()
                || !s.requests.is_empty()
                || s.status.as_deref() == Some("waiting")
        });
        let working = s.is_some_and(|s| s.status.as_deref() == Some("busy")) || c.feed.working;
        if board {
            c.feed.after = Some(0);
        }
        if question != c.question {
            c.question = question;
            if question {
                c.finish_requested = false;
                if c.sending && c.pending.as_ref().is_some_and(|d| d.wire.is_none()) {
                    c.failed = true;
                }
                c.cut(&mut self.audio);
                c.stop_mic(&mut self.audio);
                c.mind.muted = true;
                c.mind.hold();
                self.note = "Answer in the chat, then unmute.".into();
                self.audio.cue(PROBLEM);
            } else {
                c.mind.suppressed = false;
                c.mind.waiting = false;
                self.note = "Unmute to keep talking.".into();
            }
            cx.notify();
        }
        if time >= c.lease_at {
            c.lease("on");
            c.lease_at = time + 45.;
        }
        let mut redraw = false;
        for _ in 0..32 {
            let Some(event) = self.audio.poll() else { break };
            redraw |= event != "V";
            if let Some(why) = event.strip_prefix('E') {
                self.pause(why, cx);
                return;
            }
            if event == "L" {
                if !c.started {
                    self.audio.cue(START);
                    c.started = true;
                }
                c.ready = true;
            } else if event == "V" {
                #[cfg(target_os = "macos")]
                if !c.speaking.is_empty() && c.active_until <= time {
                    self.audio.duck(true);
                }
                c.active_until = time + 0.3;
                c.mind.activity(time);
            } else if event == "B" {
                c.mind.seal();
                c.mind.activity(time);
                c.rotating = false;
                c.sealing = None;
                if c.finish_requested || (c.manual && !c.armed) {
                    self.audio.seal();
                    c.sealing = Some(time);
                }
            } else if event == "P" {
                c.rotating = true;
                c.sealing = Some(time);
            } else if event == "F" {
                c.stop_mic(&mut self.audio);
            } else if let Some(text) = event.strip_prefix('R') {
                if c.recognize(text, time) {
                    c.cut(&mut self.audio);
                    c.dirty = true;
                }
                if !cfg!(target_os = "macos") {
                    c.stop_mic(&mut self.audio);
                    c.armed = false;
                    if c.manual {
                        c.mind.released(time);
                    }
                }
            } else if let Some(prefix) = event.strip_prefix('H') {
                c.output_started = true;
                c.played = prefix.into();
                if !c.progress {
                    c.mind.waiting = false;
                }
            } else if event == "D" {
                if !cfg!(target_os = "macos") {
                    self.audio.stop();
                }
                c.mind.echo = tail(&c.speaking, 120);
                c.mind.until = time + 0.65;
                if !c.progress {
                    c.mind.heard = tail(&format!("{}{} ", c.mind.heard, c.speaking), 2000);
                    c.mind.waiting = false;
                    c.chime = Some(time + 0.6);
                    c.progress_at = time + 12.;
                }
                if board && !c.speaking.is_empty() {
                    c.heard_prompt = c.ticket.is_some() && c.prompt_ticket.take() == c.ticket;
                }
                c.previous = std::mem::take(&mut c.speaking);
                c.played.clear();
            }
        }
        #[cfg(target_os = "macos")]
        if !c.speaking.is_empty() && time >= c.active_until {
            self.audio.duck(false);
        }
        if !c.checkpoint(time) {
            self.pause("Can’t save your words. Check local storage.", cx);
            return;
        }
        if !c.speaking.is_empty()
            && (time - c.spoken_at > 90.
                || (cfg!(target_os = "macos") && !c.output_started && time - c.spoken_at > 10.))
        {
            self.pause("Speech stopped. Check the audio output and try again.", cx);
            return;
        }
        if c.sealing.is_some_and(|at| time - at > 3.) {
            c.finish_requested = false;
            c.stop_mic(&mut self.audio);
            c.mind.muted = true;
            c.mind.hold();
            self.note = "Speech timed out. Check the saved words before sending.".into();
            redraw = true;
        }
        if board && (c.sending || (c.polling && !c.mind.words.is_empty())) {
            if redraw {
                cx.notify();
            }
            return;
        }
        if c.feed.after.is_some() && !question {
            if c.finish_requested && !c.mic {
                c.finish_requested = false;
                self.submit(cx);
                return;
            }
            if time >= c.active_until
                && c.pending.is_none()
                && c.mind.due(time)
                && (!c.manual || !self.key_down)
                && c.sealing.is_none()
            {
                if c.mic && cfg!(target_os = "macos") {
                    self.audio.seal();
                    c.sealing = Some(time);
                } else {
                    self.submit(cx);
                    return;
                }
            }
            if !c.mic && c.sealing.is_none() && (!c.mind.due(time) || c.pending.is_some() || c.armed) {
                if let Err(why) = c.listen(&mut self.audio) {
                    self.pause(why, cx);
                    return;
                }
                redraw |= c.mic;
            }
            if time >= c.active_until && c.mind.words.is_empty() && c.speaking.is_empty() && !c.mind.suppressed {
                if let Some(line) = c.queue.pop_front() {
                    if board && !c.watching {
                        c.prompt_ticket.clone_from(&c.ticket);
                    }
                    c.progress = false;
                    c.speaking = line;
                } else if working && time >= c.progress_at {
                    c.progress_at = time + 30.;
                    c.progress = true;
                    c.speaking = "Still working.".into();
                } else if c.mind.waiting && time >= c.pulse {
                    c.pulse = time + 2.5;
                    self.audio.cue(WORK);
                } else if !working && c.chime.is_some_and(|at| time >= at) {
                    c.chime = None;
                    self.audio.cue(YOURS);
                }
                if !c.speaking.is_empty() {
                    if !cfg!(target_os = "macos") {
                        c.stop_mic(&mut self.audio);
                    }
                    c.output_started = false;
                    c.spoken_at = time;
                    if let Err(why) = self.audio.start(Some(&c.speaking)) {
                        self.pause(why, cx);
                        return;
                    }
                    redraw = true;
                }
            }
        }
        if redraw {
            cx.notify();
        }
        if board {
            if !c.polling
                && c.watching
                && time >= c.poll_at
                && c.mind.words.is_empty()
                && c.speaking.is_empty()
                && c.queue.is_empty()
                && time >= c.active_until
                && !c.mind.muted
            {
                self.board_turn(true, cx);
            }
        } else if !c.polling && time >= c.poll_at {
            self.poll(cx);
        }
    }

    fn poll(&mut self, cx: &mut Context<Self>) {
        let c = self.call.as_mut().unwrap();
        c.polling = true;
        let (core, base, key, after) = (c.core.clone(), c.base.clone(), c.key.clone(), c.feed.after);
        let feed_lease = c.lease.clone();
        let job = c.pending.as_ref().and_then(|d| d.job.clone());
        let epoch = self.epoch;
        cx.spawn(async move |this, cx| {
            let (page, receipt) = cx
                .background_executor()
                .spawn(async move {
                    let (m, s) = key.split_once(':').unwrap_or_default();
                    let page = core.spoken_feed(&base, m, s, after);
                    let receipt = job.and_then(|j| {
                        let outcome = match core.spoken_job(&base, &j) {
                            Ok(reply) => job_outcome(&reply),
                            Err(_) => Some(Outcome::Unsure),
                        };
                        outcome.map(|o| (j, o))
                    });
                    (page, receipt)
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                if v.epoch != epoch || !v.valid(cx) {
                    return;
                }
                let c = v.call.as_mut().unwrap();
                if c.lease != feed_lease {
                    return;
                }
                c.polling = false;
                let Ok(page) = page else {
                    v.pause("Can’t read the chat. Reconnect and choose Talk.", cx);
                    return;
                };
                c.poll_at = c.clock.elapsed().as_secs_f64()
                    + if page.newer == Some(true) {
                        0.
                    } else if c.mind.waiting || c.feed.working {
                        0.45
                    } else {
                        1.2
                    };
                let discard = c.mind.suppressed || c.question || c.failed;
                let lines = c.feed.read(page, discard);
                if !lines.is_empty() {
                    c.queue.extend(lines);
                }
                // Identical text can come from another client. Only a receipt settles a send.
                if let Some((job, result)) = receipt
                    && c.pending.as_ref().and_then(|d| d.job.as_ref()) == Some(&job)
                {
                    match result {
                        Outcome::Done => {
                            c.pending = None;
                            c.failed = false;
                        }
                        Outcome::Refused(why) => {
                            c.failed = true;
                            v.note = format!("{why} Your words are saved. Check the chat.");
                        }
                        Outcome::Unsure => {
                            c.failed = true;
                            v.note = "It may have arrived. Check the chat.".into();
                        }
                    }
                    if c.failed {
                        c.mind.waiting = false;
                        c.stop_mic(&mut v.audio);
                        c.mind.muted = true;
                        if !c.mind.words.is_empty() {
                            c.mind.hold();
                        }
                        c.pending.as_mut().unwrap().job = None;
                    }
                    c.save();
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn board_turn(&mut self, poll: bool, cx: &mut Context<Self>) {
        let c = self.call.as_mut().unwrap();
        if c.sending || c.polling {
            return;
        }
        if !poll && c.proposal.is_some() && c.ticket.is_none() {
            c.mind.muted = true;
            c.mind.hold();
            self.note = "Review the saved request before continuing.".into();
            cx.notify();
            return;
        }
        if !poll && !c.save() {
            self.pause("Couldn’t save your words. Check storage.", cx);
            return;
        }
        let defaults = self.app.read(cx).settings.last_chat.as_ref().map(|(machine, folder, agent, account, model, _)| {
            json!({"machine":machine,"folder":folder,"agent":agent,"account":account,"model":model})
        });
        let body = json!({"op":"board","session":c.board_id,"defaults":defaults,"ticket":c.ticket,
                          "heard":c.heard_prompt,"text":if poll { "" } else { c.mind.words.as_str() }});
        let (core, base, epoch) = (c.core.clone(), c.base.clone(), self.epoch);
        c.polling = poll;
        c.sending = !poll;
        if !poll {
            self.audio.cue(HEARD);
        }
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { core.spoken(&base, &body, &new_id()) }).await;
            let _ = this.update(cx, |v, cx| {
                if v.epoch != epoch || !v.valid(cx) {
                    return;
                }
                let c = v.call.as_mut().unwrap();
                c.polling = false;
                c.sending = false;
                c.poll_at = c.clock.elapsed().as_secs_f64() + 1.5;
                let Ok(r) = result else {
                    let why = if matches!(result, Err(sb_core::CoreError::Server { status: 400 | 404 | 405, .. })) {
                        "Update the home server to talk from the board. Your words are saved."
                    } else {
                        "Couldn’t confirm delivery. Check the board before trying again."
                    };
                    v.pause(why, cx);
                    return;
                };
                if r["end"] == true {
                    c.proposal = None;
                    c.mind.clear();
                    v.close(cx);
                    return;
                }
                if r["keep"] == true {
                    v.pause(r["say"].as_str().unwrap_or("Check your saved words."), cx);
                    return;
                }
                c.heard_prompt = false;
                c.prompt_ticket = None;
                c.ticket = r["ticket"].as_str().map(str::to_owned);
                let was_watching = c.watching;
                c.watching = r["watch"] == true;
                if poll && !c.watching {
                    c.proposal = None;
                    c.save();
                }
                if !poll {
                    if !c.watching && r["confirm"] != true {
                        c.proposal = None;
                    } else if was_watching || c.proposal.is_none() {
                        c.proposal = Some(c.mind.words.clone());
                    }
                    c.mind.clear();
                    c.mind.suppressed = false;
                    c.save();
                }
                if let (Some(machine), Some(sid)) = (r["focus"]["machine"].as_str(), r["focus"]["sid"].as_str()) {
                    if poll && (!c.mind.words.is_empty() || c.active_until > c.clock.elapsed().as_secs_f64()) {
                        v.pause("You started speaking before the chat opened. Check your words here.", cx);
                        return;
                    }
                    let key = format!("{machine}:{sid}");
                    if v.app.read(cx).snap.session(&key).is_none() || !c.move_to(key) {
                        v.pause("Check the chat and any saved words before continuing.", cx);
                        return;
                    }
                    c.ticket = None;
                    c.watching = false;
                }
                if let Some(line) = r["say"].as_str().filter(|line| !line.is_empty()) {
                    if c.mind.words.is_empty() {
                        c.queue.push_back(line.to_owned());
                    } else {
                        c.previous = line.to_owned();
                    }
                }
                v.note.clear();
                cx.notify();
            });
        })
        .detach();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.valid(cx) {
            return;
        }
        let c = self.call.as_mut().unwrap();
        if c.pending.is_some() || c.question || c.mind.words.is_empty() {
            return;
        }
        if cfg!(target_os = "macos") && c.mic && c.ready {
            c.finish_requested = true;
            if c.sealing.is_none() && !c.rotating {
                self.audio.seal();
                c.sealing = Some(c.clock.elapsed().as_secs_f64());
            }
            return;
        }
        c.stop_mic(&mut self.audio);
        c.armed = false;
        if self.board_retry && !c.key.is_empty() && board_command(&c.mind.words) && !c.move_to(String::new()) {
            self.pause("Check saved words before changing chats.", cx);
            return;
        }
        if c.key.is_empty() {
            self.board_turn(false, cx);
            return;
        }
        match normalized(&c.mind.words).as_str() {
            "stop" | "hold on" | "i'm done" | "okay go ahead" => {
                c.mind.clear();
                c.save();
                cx.notify();
                return;
            }
            "stop working" | "cancel that" => {
                c.mind.clear();
                c.save();
                let core = c.core.clone();
                let key = c.key.clone();
                let base = c.base.clone();
                let epoch = self.epoch;
                cx.spawn(async move |this, cx| {
                    let ok = cx
                        .background_executor()
                        .spawn(async move {
                            let (m, s) = key.split_once(':').unwrap_or_default();
                            core.spoken_stop(&base, m, s).is_ok()
                        })
                        .await;
                    let _ = this.update(cx, |v, cx| {
                        if epoch == v.epoch {
                            v.note =
                                if ok { "Asked the agent to stop." } else { "Check the chat to see if work stopped." }
                                    .into();
                            cx.notify();
                        }
                    });
                })
                .detach();
                return;
            }
            _ => {}
        }
        if !safe(&c.mind.words) {
            c.mind.locked = true;
            c.mind.muted = true;
            self.note = "Voice sends plain messages only. Check the words or type in the chat.".into();
            cx.notify();
            return;
        }
        c.pending = Some(Draft::new(&c.key, &c.lease, &c.mind, now()));
        c.mind.clear();
        c.mind.cut = None;
        c.mind.more = false;
        self.deliver(false, cx);
    }

    fn deliver(&mut self, confirmed: bool, cx: &mut Context<Self>) {
        if !self.valid(cx) {
            return;
        }
        let c = self.call.as_mut().unwrap();
        if c.wake && !confirmed {
            return;
        }
        let Some(d) = c.pending.as_mut() else { return };
        if c.sending || d.job.is_some() {
            return;
        }
        let s = self.app.read(cx).snap.session(&c.key).unwrap();
        let blocked = self.app.read(cx).error.is_some()
            || self.app.read(cx).snap.machine(&s.machine).is_none_or(|m| m.is_offline())
            || s.waiting
            || s.ask.is_some()
            || !s.starts.is_empty()
            || !s.requests.is_empty()
            || s.status.as_deref() == Some("waiting")
            || s.held;
        let asleep = !self.app.read(cx).live || s.stale || !matches!(s.status.as_deref(), Some("idle" | "busy"));
        c.wake = !blocked && asleep && !confirmed && !d.uncertain;
        if blocked || c.wake || !d.fresh(now()) || c.feed.after.is_none() {
            self.note = if blocked {
                "Check the connection, questions and holds in the chat first."
            } else if c.wake {
                "Wake this chat and send the saved words?"
            } else if c.feed.after.is_none() {
                "Wait for the chat to load, then retry."
            } else {
                "This retry expired. Check the chat before sending another message."
            }
            .into();
            c.stop_mic(&mut self.audio);
            c.mind.muted = true;
            if !c.mind.words.is_empty() {
                c.mind.hold();
            }
            c.failed = true;
            c.save();
            cx.notify();
            return;
        }
        if !d.uncertain {
            d.wake = confirmed;
        }
        c.wake = false;
        let sending = d.wire.is_some();
        let (body, rid) = d.body();
        if sending {
            d.uncertain = true;
            c.feed.expect.clone_from(&d.wire);
            c.mind.waiting = true;
            c.mind.suppressed = !c.mind.words.is_empty();
            c.mind.heard.clear();
            c.pulse = c.clock.elapsed().as_secs_f64() + 2.;
            c.progress_at = c.pulse + 10.;
            c.queue.clear();
        }
        if !c.save() {
            c.failed = true;
            c.mind.muted = true;
            c.stop_mic(&mut self.audio);
            self.note = "Can’t save your words. Check local storage, then retry.".into();
            cx.notify();
            return;
        }
        c.failed = false;
        c.sending = true;
        self.note.clear();
        let (core, base, epoch) = (c.core.clone(), c.base.clone(), self.epoch);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { core.spoken(&base, &body, &rid) }).await;
            let _ = this.update(cx, |v, cx| {
                if epoch != v.epoch || !v.valid(cx) {
                    return;
                }
                let c = v.call.as_mut().unwrap();
                c.sending = false;
                if let Ok(answer) = &result {
                    if !sending {
                        c.hidden = answer["hidden"] == true;
                        if let Some(wire) = answer["send"].as_str().filter(|s| safe(&s.replace('\n', " "))) {
                            c.pending.as_mut().unwrap().wire = Some(wire.into());
                            if c.failed || c.question {
                                c.failed = true;
                                c.save();
                                v.note = "Your words are saved. Check the chat before retrying.".into();
                                cx.notify();
                                return;
                            }
                            v.deliver(confirmed, cx);
                            return;
                        }
                    } else {
                        let job = answer["job"].as_str().filter(|j| !j.is_empty());
                        if let Some(job) = job {
                            c.pending.as_mut().unwrap().job = Some(job.into());
                        } else {
                            c.pending = None;
                        }
                        c.poll_at = 0.;
                        c.save();
                        v.audio.cue(HEARD);
                        cx.notify();
                        return;
                    }
                }
                c.failed = true;
                c.mind.waiting = false;
                c.stop_mic(&mut v.audio);
                c.mind.muted = true;
                if !c.mind.words.is_empty() {
                    c.mind.hold();
                }
                v.audio.cue(PROBLEM);
                v.note = if sending {
                    "It may have arrived. Check the chat before retrying with the same ID."
                } else {
                    "Couldn’t prepare your message. Check the connection and retry."
                }
                .into();
                if let Err(sb_core::CoreError::Server { message, .. }) = result {
                    if message == "This chat is asleep. Confirm before waking it." {
                        let d = c.pending.as_mut().unwrap();
                        d.uncertain = false;
                        d.send_id = new_id();
                        c.wake = true;
                        v.note = "Wake this chat and send the saved words?".into();
                    } else {
                        v.note = message;
                    }
                }
                c.save();
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Voice {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().absolute();
        }
        let t = Theme::get(cx);
        let app = self.app.read(cx);
        let key = shortcut(app.settings.voice_key.as_deref()).1.to_uppercase();
        let press = self.call.as_ref().map_or(app.settings.voice_press, |c| c.manual);
        let mut panel = div()
            .id("voice-panel")
            .occlude()
            .w(px(330.))
            .max_w_full()
            .max_h_full()
            .overflow_y_scroll()
            .bg(t.panel)
            .shadow(t.drop())
            .rounded(px(16.))
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .text_color(t.ink2)
            .text_size(px(13.))
            .line_height(relative(1.4));
        let mut action: &'static str = "Talk";
        if let Some(c) = &self.call {
            let status = if c.question {
                "Needs you"
            } else if !c.speaking.is_empty() {
                "Speaking"
            } else if c.failed {
                "Check the chat"
            } else if c.sending {
                "Sending"
            } else if c.mind.waiting {
                "Waiting for a reply"
            } else if c.mind.muted {
                "Muted"
            } else if c.ready {
                "Listening"
            } else if c.manual && !c.armed {
                "Your turn"
            } else {
                "Connecting"
            };
            action = if !c.speaking.is_empty() {
                "Interrupt"
            } else if c.mind.muted {
                "Unmute"
            } else if c.manual && !c.armed {
                "Talk"
            } else {
                "Mute"
            };
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().size(px(10.)).rounded_full().bg(if c.ready { t.need } else { t.faint }))
                    .child(
                        div()
                            .flex_1()
                            .text_color(t.ink)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(18.))
                            .child(status),
                    )
                    .child(if c.ready { "Mic on" } else { "Mic off" }),
            );
            if c.key.is_empty() {
                panel = panel.child(ui::wrap("Talking from the board"));
                if let Some(words) = &c.proposal {
                    panel = panel.child(ui::wrap(format!("Saved request: {}", tail(words, 450))));
                }
            } else if let Some(s) = app.snap.session(&c.key) {
                panel = panel.child(ui::wrap(s.title.clone()));
            }
            let line = if c.speaking.is_empty() { &c.previous } else { &c.speaking };
            if !line.is_empty() {
                panel = panel.child(ui::wrap(line.clone()).text_color(t.ink));
            }
            if let Some(d) = &c.pending {
                panel = panel.child(ui::wrap(format!("You: {}", tail(d.prep["text"].as_str().unwrap_or(""), 450))));
            }
            if !c.mind.words.is_empty() {
                panel = panel.child(ui::wrap(format!("I heard: {}", tail(&c.mind.words, 450))).text_color(t.ink));
            }
            if let Some(cut) = &c.mind.cut {
                panel = panel.child(ui::wrap(format!("You heard: {}", tail(cut, 160))));
            }
            if !c.hidden {
                panel = panel.child(ui::wrap("This helper can’t request short spoken replies."));
            }
        }
        if !self.note.is_empty() {
            panel = panel.child(ui::wrap(self.note.clone()).text_color(t.need));
        }
        let mut buttons = div().flex().flex_wrap().gap(px(6.));
        macro_rules! button {
            ($id:literal,$label:expr,$handler:expr) => {{
                let label = $label;
                buttons = buttons.child(
                    ui::line_btn(&t, $id, 32.)
                        .role(gpui::Role::Button)
                        .aria_label(label)
                        .child(label)
                        .on_click(cx.listener($handler)),
                );
            }};
        }
        if self.call.as_ref().is_none_or(|c| !c.question) {
            button!("voice-talk", action, |s, _: &ClickEvent, _, cx| s.toggle(cx));
        }
        button!("voice-close", "Close voice", |s, _: &ClickEvent, _, cx| s.close(cx));
        if let Some(c) = &self.call {
            if !c.speaking.is_empty() {
                button!("voice-mute", if c.mind.muted { "Unmute" } else { "Mute" }, |s, _: &ClickEvent, _, cx| s
                    .mute(cx));
            }
            if c.key.is_empty() && c.proposal.is_some() && c.ticket.is_none() && !c.sending {
                button!("drop-proposal", "Discard earlier request", |s, _: &ClickEvent, _, cx| {
                    if let Some(c) = &mut s.call
                        && c.ticket.is_none()
                        && !c.sending
                    {
                        c.proposal = None;
                        c.save();
                        cx.notify();
                    }
                });
            }
            if c.failed && !c.sending && c.pending.as_ref().is_some_and(|d| d.job.is_none()) {
                let wake = c.wake;
                button!(
                    "voice-retry",
                    if wake { "Wake and send" } else { "Retry" },
                    move |s, _: &ClickEvent, _, cx| s.deliver(wake, cx)
                );
                button!("voice-discard", "Discard saved turn", |s, _: &ClickEvent, _, cx| {
                    if let Some(c) = &mut s.call
                        && !c.sending
                        && c.failed
                    {
                        c.pending = None;
                        c.failed = false;
                        c.wake = false;
                        c.feed.expect = None;
                        c.save();
                        s.note.clear();
                        cx.notify();
                    }
                });
            }
            button!(
                "voice-hold",
                if c.mind.locked && !c.mind.words.is_empty() && c.pending.is_none() {
                    "Finish and send"
                } else if c.mind.locked {
                    "Resume pauses"
                } else {
                    "Take your time"
                },
                |s, _: &ClickEvent, _, cx| {
                    if let Some(c) = &mut s.call {
                        if c.mind.locked && !c.mind.words.is_empty() && c.pending.is_none() {
                            s.submit(cx);
                        } else {
                            c.mind.locked = !c.mind.locked;
                            cx.notify();
                        }
                    }
                }
            );
            if !c.mind.words.is_empty() && c.pending.is_none() && !c.sending {
                if !c.mind.locked {
                    button!("voice-send", "Send now", |s, _: &ClickEvent, _, cx| s.submit(cx));
                }
                button!("voice-clear", "Clear words", |s, _: &ClickEvent, _, cx| {
                    if let Some(c) = &mut s.call {
                        c.finish_requested = false;
                        c.stop_mic(&mut s.audio);
                        c.mind.clear();
                        if c.key.is_empty()
                            && c.ticket.is_none()
                            && let Some(words) = c.proposal.take()
                        {
                            c.mind.words = words;
                            c.mind.seal();
                            c.mind.hold();
                        }
                        c.mind.cut = None;
                        c.mind.more = false;
                        c.mind.suppressed = false;
                        c.save();
                        cx.notify();
                    }
                });
            }
        }
        panel = panel.child(buttons);
        let mut choices = div().flex().flex_wrap().gap(px(4.));
        for (label, manual) in [("Hands-free", false), ("Press each turn", true)] {
            choices = choices.child(ui::seg_btn(&t, label, press == manual, false).child(label).on_click(cx.listener(
                move |s, _: &ClickEvent, _, cx| {
                    if let Some(c) = &mut s.call {
                        c.manual = manual;
                        c.armed = false;
                        if manual {
                            c.finish_requested = false;
                            c.stop_mic(&mut s.audio);
                            if !c.mind.words.is_empty() {
                                c.mind.hold();
                            }
                        }
                    }
                    s.app.update(cx, |app, cx| {
                        app.settings.voice_press = manual;
                        app.save_settings();
                        cx.notify();
                    });
                    cx.notify();
                },
            )));
        }
        for k in ["F6", "F7", "F8"] {
            choices = choices.child(ui::seg_btn(&t, k, key == k, false).child(k).on_click(cx.listener(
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
        panel = panel.child(choices).child(ui::wrap(
            "Say “wait until I ask” to keep talking. Say “I’m done” to send. Click in the chat to answer questions.",
        ));
        #[cfg(target_os = "linux")]
        if !std::path::Path::new("/usr/bin/aplay").is_file() {
            panel = panel
                .child(ui::wrap("No aplay here. Listen for replies and watch the microphone light for your turn."));
        }
        if !cfg!(target_os = "macos") {
            panel = panel.child(ui::wrap("The microphone turns off during playback. Press the shortcut to interrupt. Sounds need a system audio player."));
        }
        div().absolute().left(px(12.)).top(px(54.)).bottom(px(42.)).max_w_full().child(panel)
    }
}
