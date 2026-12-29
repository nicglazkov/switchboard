//! One conversation per app. Only this window owns the microphone.
#[cfg(any(test, not(target_os = "macos")))]
mod barge;
#[cfg(windows)]
mod communications;
mod health;
mod mind;
#[cfg(any(test, windows))]
mod pcm;
#[cfg(any(test, not(target_os = "macos")))]
mod route;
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
    StatefulInteractiveElement, Styled, Window, div, prelude::*, px, relative,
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

#[cfg(all(test, target_os = "macos"))]
#[test]
fn microphone_readiness_requires_audio_and_stale_callbacks_are_ignored() {
    let source = include_str!("speech.m");
    assert!(source.contains("bufferSize:1024 format:nil"));
    assert!(source.contains("turn == current && source == capture && !engine.running"));
    assert!(source.contains("if (source.received)") && !source.contains(r#"emit:@"L""#));
    assert!(source.contains("(route >> 32) == (currentRoute >> 32)"));
}

const START: &[u8] = include_bytes!("start.wav");
const END: &[u8] = include_bytes!("end.wav");
const HEARD: &[u8] = include_bytes!("heard.wav");
const WORK: &[u8] = include_bytes!("working.wav");
const YOURS: &[u8] = include_bytes!("yourTurn.wav");
const MUTE: &[u8] = include_bytes!("muted.wav");
const UNMUTE: &[u8] = include_bytes!("unmuted.wav");
const PROBLEM: &[u8] = include_bytes!("problem.wav");

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct Recovery {
    pending: Option<Draft>,
    words: String,
    #[serde(default)]
    proposal: Option<String>,
    cut: Option<String>,
    more: bool,
}

// A pause or Close does not release a physical key. Ignore repeats until
// the matching key-up, including repeats that arrive on the Resume screen.
#[derive(Default)]
struct VoiceKey(Option<&'static str>);

impl VoiceKey {
    fn press(&mut self, key: &'static str) -> bool {
        self.0.replace(key) != Some(key)
    }

    fn release(&mut self, key: &str) -> bool {
        if self.0 != Some(key) {
            return false;
        }
        self.0 = None;
        true
    }
}

#[test]
fn a_held_shortcut_needs_its_own_key_up_to_resume() {
    let mut key = VoiceKey::default();
    assert!(key.press("f7"));
    assert!(!key.release("f8"));
    assert!(!key.press("f7"));
    assert!(key.release("f7"));
    assert!(key.press("f7"));
}

// The microphone owner can change windows. A failed final write must outlive that window,
// including an empty snapshot that retires a turn already delivered or discarded.
static UNSAVED: std::sync::Mutex<std::collections::BTreeMap<std::path::PathBuf, Recovery>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

impl Recovery {
    fn load(store: &Store) -> Self {
        let held = UNSAVED.lock().unwrap_or_else(|e| e.into_inner()).get(store.path()).cloned();
        held.unwrap_or_else(|| store.load_json::<Self>().0.unwrap_or_default())
    }

    fn commit(self, store: &Store) -> bool {
        let saved = store.put_json(&self, false).is_ok();
        let mut held = UNSAVED.lock().unwrap_or_else(|e| e.into_inner());
        if saved {
            held.remove(store.path());
        } else {
            held.insert(store.path().to_owned(), self);
        }
        saved
    }

    fn write_after(
        self,
        store: Store,
        previous: Option<std::thread::JoinHandle<bool>>,
    ) -> std::thread::JoinHandle<bool> {
        std::thread::spawn(move || {
            // A newer snapshot supersedes even a failed partial write.
            if let Some(write) = previous {
                let _ = write.join();
            }
            self.commit(&store)
        })
    }

    fn in_memory(store: &Store) -> bool {
        UNSAVED.lock().unwrap_or_else(|e| e.into_inner()).contains_key(store.path())
    }
}

#[test]
fn a_reply_is_saved_after_the_last_partial_without_blocking_playback() {
    let dir = crate::testdir::path("voice-write-order");
    let store = Store::new(dir.join("voice.json")).private();
    let partial = Recovery { words: "partial".into(), ..Default::default() };
    let first = store.clone();
    let (release, wait) = std::sync::mpsc::channel();
    let write = std::thread::spawn(move || {
        wait.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        partial.commit(&first)
    });
    let final_write = Recovery::default().write_after(store.clone(), Some(write));
    release.send(()).unwrap();
    assert!(final_write.join().unwrap());
    assert!(Recovery::load(&store).words.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn failed_voice_saves_keep_the_latest_turn_and_retire_stale_receipts() {
    let dir = crate::testdir::path("voice-failed-save");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("voice.json");
    let store = Store::new(&file).private();
    let mut draft = Draft::new("desk:chat", "lease", &Mind::default(), 20);
    draft.wire = Some("First".into());
    draft.uncertain = true;
    let body = draft.body();
    let saved = Recovery { pending: Some(draft), words: "Next sentence".into(), ..Recovery::default() };
    std::fs::create_dir(&file).unwrap();
    assert!(!saved.commit(&store));
    let recovered = Recovery::load(&store);
    assert_eq!(recovered.words, "Next sentence");
    assert_eq!(recovered.pending.as_ref().unwrap().body(), body);
    std::fs::remove_dir(&file).unwrap();
    assert!(recovered.commit(&store));
    assert!(!Recovery::in_memory(&store));
    std::fs::rename(&file, dir.join("old")).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert!(!Recovery::default().commit(&store));
    std::fs::remove_dir(&file).unwrap();
    std::fs::rename(dir.join("old"), &file).unwrap();
    let empty = Recovery::load(&store);
    assert!(empty.pending.is_none() && empty.words.is_empty());
    assert!(empty.commit(&store));
    assert!(!Recovery::in_memory(&store));
    let _ = std::fs::remove_dir_all(dir);
}

pub struct Voice {
    app: Entity<AppState>,
    pub target: RefCell<Option<String>>,
    audio: Audio,
    text_scroll: gpui::ScrollHandle,
    key_down: VoiceKey,
    board_retry: bool,
    paused_target: Option<(String, String, String)>,
    pub open: bool,
    panel_focus: Option<gpui::FocusHandle>,
    return_focus: Option<gpui::FocusHandle>,
    epoch: u64,
    note: String,
    call: Option<Call>,
    selecting: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum BoardTurn {
    Poll,
    Speech,
    Elapsed,
}

impl BoardTurn {
    fn body(self, session: &str, ticket: Option<&str>, heard: bool, words: &str) -> serde_json::Value {
        let text = match self {
            Self::Poll => String::new(),
            Self::Speech => board_words(words),
            Self::Elapsed => "yes".into(),
        };
        json!({"op":"board", "counts":true, "session":session, "ticket":ticket,
               "heard":heard, "auto":self == Self::Elapsed, "text":text})
    }
}

#[test]
fn only_the_timer_sends_an_automatic_yes() {
    let ticket = Some("one");
    let turn = BoardTurn::Elapsed.body("call", ticket, true, "");
    assert_eq!(
        turn,
        json!({"op":"board","counts":true,"session":"call","ticket":"one",
                            "text":"yes","heard":true,"auto":true})
    );
    for words in ["yes", "hold on", "no", "use Codex", "which computer?", "approve"] {
        let spoken = BoardTurn::Speech.body("call", ticket, true, words);
        assert!(spoken["counts"] == true && spoken["auto"] == false);
        assert!(spoken["ticket"] == "one" && spoken["text"] == words);
    }
    assert_eq!(BoardTurn::Poll.body("call", ticket, true, "yes")["text"], "");
    assert_eq!(board_request(Some("Start a chat"), "Go", &[]), "Start a chat");
}

fn count_offer(reply: &serde_json::Value) -> Option<(&str, &str, &str)> {
    if !board_reply(reply)
        || reply["confirm"] != true
        || reply["go"]["after"] != 3
        || !reply["focus"].is_null()
        || reply["looking"] == true
        || reply["watch"] == true
    {
        return None;
    }
    let title = reply["go"]["title"].as_str()?.trim();
    let detail = reply["go"]["detail"].as_str()?;
    (!title.is_empty()).then_some((reply["ticket"].as_str()?, title, detail))
}

#[test]
fn only_a_complete_count_offer_can_start_the_clock() {
    let offer = json!({"ok":true,"confirm":true,"ticket":"start","say":"Starting a new chat.",
                       "go":{"after":3,"title":"Starting a new chat","detail":"Studio"}});
    assert_eq!(count_offer(&offer), Some(("start", "Starting a new chat", "Studio")));
    for (key, value) in [
        ("ticket", json!("")),
        ("confirm", json!(false)),
        ("looking", json!(true)),
        ("focus", json!({"machine":"desk","sid":"1"})),
        ("watch", json!(true)),
        ("go", json!(null)),
        ("go", json!({"after":3,"title":"","detail":"Studio"})),
    ] {
        let mut reply = offer.clone();
        reply[key] = value;
        assert_eq!(count_offer(&reply), None);
    }
}

const PAUSED_COUNT: &str = "I paused the countdown. Say yes to continue or no to cancel.";

struct Countdown {
    ticket: String,
    title: String,
    detail: String,
    deadline: Option<f64>,
    focus: gpui::FocusHandle,
    focus_once: std::cell::Cell<bool>,
}

fn announcement_input(counting: bool, playing: bool, isolated: bool) -> bool {
    !counting || !playing || isolated
}

#[test]
fn speaker_echo_cannot_interrupt_or_answer_the_count() {
    assert!(!announcement_input(true, true, false));
    assert!(announcement_input(true, true, true));
    assert!(announcement_input(true, false, false));
    assert!(announcement_input(false, true, false));
}

fn focus_count_once(first: &std::cell::Cell<bool>, in_panel: bool) -> bool {
    // A countdown can arrive after the person has gone back to typing.
    first.replace(false) && in_panel
}

#[test]
fn a_count_does_not_pull_focus_out_of_a_chat() {
    let first = std::cell::Cell::new(true);
    assert!(!focus_count_once(&first, false));
    assert!(!focus_count_once(&first, true));
    first.set(true);
    assert!(focus_count_once(&first, true));
}

fn countdown_elapsed(deadline: &mut Option<f64>, now: f64) -> bool {
    now >= *deadline.get_or_insert(now + 3.)
}

#[test]
fn countdown_starts_after_playback_and_resets_on_sound() {
    let mut deadline = None;
    assert!(!countdown_elapsed(&mut deadline, 10.));
    assert!(!countdown_elapsed(&mut deadline, 12.99));
    deadline = None;
    assert!(!countdown_elapsed(&mut deadline, 13.));
    assert!(!countdown_elapsed(&mut deadline, 15.99));
    assert!(countdown_elapsed(&mut deadline, 16.));
}

// Progress is disposable even before the synthesizer reports its first word.
// A real sentence already playing must finish before the next one.
fn retire_notice(
    pending: &mut Option<(f64, String)>,
    progress: bool,
    speaking: &mut String,
    output_started: &mut bool,
    hush: impl FnOnce(),
) -> bool {
    *pending = None;
    if !progress || speaking.is_empty() {
        return false;
    }
    hush();
    speaking.clear();
    *output_started = false;
    true
}

#[cfg(test)]
fn check_notice_cut(mut audible: bool) {
    let mut pending = Some((0., "Question".to_owned()));
    let mut playing = "One moment.".to_owned();
    let mut stops = 0;
    assert!(retire_notice(&mut pending, true, &mut playing, &mut audible, || stops += 1));
    assert!(pending.is_none() && playing.is_empty() && !audible);
    playing.push_str("Answer.");
    assert!(!retire_notice(&mut pending, false, &mut playing, &mut audible, || stops += 1));
    assert_eq!(playing, "Answer.");
    assert_eq!(stops, 1);
}

#[test]
fn answer_preempts_the_first_sound_of_a_notice() {
    check_notice_cut(true);
}

#[test]
fn answer_cancels_a_notice_still_being_synthesized() {
    check_notice_cut(false);
}

fn can_poll_during_speech(speaking: &str, progress: bool) -> bool {
    speaking.is_empty() || progress
}

#[test]
fn the_board_keeps_looking_during_a_notice_only() {
    assert!(can_poll_during_speech("", false));
    assert!(can_poll_during_speech("Still working.", true));
    assert!(!can_poll_during_speech("Here is the first answer.", false));
}

// Give a quick board answer first choice. Chat delivery can take several round trips.
fn acknowledgement_due(board: bool, elapsed: f64) -> bool {
    !board || elapsed >= 0.6
}

fn acknowledgement(words: &str, previous: &str) -> Option<&'static str> {
    let words = normalized(words);
    if words.is_empty() || mind::holds_floor(&words) || words.split_whitespace().any(|w| matches!(w, "stop" | "cancel"))
    {
        return None;
    }
    let pair = match words.split_whitespace().next()? {
        "how" | "what" | "who" | "where" | "check" | "which" | "find" => ["Let me check.", "One moment."],
        "start" | "send" | "open" | "tell" | "wake" | "switch" => ["On it.", "Okay, doing that."],
        _ => ["Okay.", "Got it."],
    };
    Some(if previous == pair[0] { pair[1] } else { pair[0] })
}

#[test]
fn slow_turns_vary_the_acknowledgement_and_skip_stop() {
    assert!(acknowledgement_due(false, 0.08));
    assert!(!acknowledgement_due(true, 0.08));
    assert!(acknowledgement_due(true, 0.6));
    assert_eq!(acknowledgement("Please stop now", ""), None);
    assert_eq!(acknowledgement("Wait a second", ""), None);
    assert_eq!(acknowledgement("Check the build", "Let me check."), Some("One moment."));
    assert_eq!(acknowledgement("Open Garden", ""), Some("On it."));
}

struct Call {
    _turn: Turn,
    core: Arc<Core>,
    home: String,
    visit: u64,
    base: String,
    key: String,
    lease: String,
    store: Store,
    clock: Instant,
    last_tick: std::time::SystemTime,
    mind: Mind,
    feed: Feed,
    queue: VecDeque<(String, bool, bool)>, // words, chat reply, slower replay
    last_reply: String,
    #[cfg(not(target_os = "macos"))]
    gate: barge::Gate,
    speaking: String,
    played: String,
    output_started: bool,
    previous: String,
    progress: bool,
    input: health::Input,
    monitored: bool,
    #[cfg(target_os = "macos")]
    echo_cancelled: bool,
    idle_since: Option<f64>,
    work_since: Option<f64>,
    saw_work: bool,
    mic: bool,
    ready: bool,
    started: bool,
    active_until: f64,
    overlap: Option<Overlap>,
    rotating: bool,
    spoken_at: f64,
    sealing: Option<f64>,
    finish_requested: bool,
    manual: bool,
    armed: bool,
    pending: Option<Draft>,
    sending: bool,
    failed: bool,
    polling: bool,
    receipt_at: Option<f64>,
    disconnected: bool,
    poll_at: f64,
    fast_until: f64,
    lease_at: f64,
    pulse: f64,
    progress_at: f64,
    chime: Option<f64>,
    question: bool,
    saved_at: f64,
    dirty: bool,
    checkpoint: Option<std::thread::JoinHandle<bool>>,
    opening: Option<String>,
    pending_focus: Option<(String, String, f64)>,
    count: Option<Countdown>,
    counted: bool,
    acknowledgement: Option<(f64, String)>,
    last_ack: String,
    board_id: String,
    ticket: Option<String>,
    watching: bool,
    starting_chat: bool,
    looking: bool,
    heard_prompt: bool,
    prompt_ticket: Option<String>,
    prompt_line: String,
    /// The spoken question and its labels and answers.
    ask: String,
    choices: Vec<(String, String)>,
    proposal: Option<String>,
}

fn waiting_for_audio(started: bool, now: f64, next: &mut f64) -> bool {
    if started || now < *next {
        return false;
    }
    *next = now + 2.;
    true
}

#[test]
fn waiting_cue_stops_at_the_first_word() {
    let mut next = 0.9;
    assert!(!waiting_for_audio(false, 0.8, &mut next));
    assert!(waiting_for_audio(false, 1., &mut next));
    assert!(!waiting_for_audio(false, 1.1, &mut next));
    assert!(!waiting_for_audio(true, 3., &mut next));
}

fn unresolved_send(pending: Option<&Draft>, failed: bool, sending: bool) -> Option<&str> {
    pending.filter(|d| failed && !sending && d.uncertain && d.job.is_none()).map(|d| d.send_id.as_str())
}

#[test]
fn only_an_unconfirmed_send_without_a_receipt_can_be_cleared() {
    let mut draft = Draft::new("a:1", "lease", &Mind::default(), 10);
    assert_eq!(unresolved_send(Some(&draft), true, false), None);
    draft.uncertain = true;
    assert_eq!(unresolved_send(Some(&draft), true, true), None);
    assert_eq!(unresolved_send(Some(&draft), false, false), None);
    assert_eq!(unresolved_send(Some(&draft), true, false), Some(draft.send_id.as_str()));
    draft.job = Some("receipt".into());
    assert_eq!(unresolved_send(Some(&draft), true, false), None);
}

fn resume_target(home: &str, base: &str, key: &str, scope: &str, current: Option<&str>, listed: bool) -> bool {
    home == scope && current == Some(base) && (key.is_empty() || listed)
}

#[test]
fn resuming_a_board_handover_requires_its_original_chat() {
    assert!(!resume_target("home", "one", "a:1", "other", Some("one"), true));
    assert!(resume_target("home", "one", "a:1", "home", Some("one"), true));
    assert!(!resume_target("home", "one", "a:1", "home", Some("one"), false));
    assert!(!resume_target("home", "one", "a:1", "home", Some("two"), true));
    assert!(resume_target("home", "one", "", "home", Some("one"), false));
}

fn start_armed(manual: bool, held: bool, still_down: bool) -> bool {
    !manual || !cfg!(target_os = "macos") || !held || still_down
}

#[test]
fn a_shortcut_released_while_loading_respects_press_each_turn() {
    assert!(start_armed(false, true, false));
    assert!(start_armed(true, true, true));
    assert!(start_armed(true, false, false));
    assert_eq!(start_armed(true, true, false), !cfg!(target_os = "macos"));
}

struct Overlap {
    start: f64,
    last: f64,
    echo: bool,
}

impl Overlap {
    fn resume(&self, now: f64) -> bool {
        now - self.last >= if self.echo || self.last - self.start < 0.35 { 0.35 } else { 1.2 }
    }
}

#[test]
fn playback_waits_across_a_breath_but_resumes_after_echo() {
    let mut sound = Overlap { start: 0., last: 0.1, echo: false };
    assert!(!sound.resume(0.4));
    assert!(sound.resume(0.46));
    sound.last = 0.6;
    assert!(!sound.resume(1.7));
    assert!(sound.resume(1.81));
    sound.echo = true;
    assert!(sound.resume(0.96));
}

// A process final is one phrase. More finals can already be in the pipe.
fn finish_phrase(mind: &mut Mind, manual_end: bool, time: f64, armed: &mut bool) {
    mind.seal();
    if manual_end {
        *armed = false;
        mind.released(time);
    }
}

#[test]
fn manual_phrases_stay_together_until_input_drains() {
    let mut mind = Mind::default();
    let mut armed = true;
    for (time, text) in [(0., "hmm"), (1., "please check"), (1.1, "both folders")] {
        let accepted = mind.recognize(text, time, None);
        finish_phrase(&mut mind, accepted, time, &mut armed);
        assert_eq!(armed, time == 0.);
    }
    assert_eq!(mind.words, "please check both folders");
    assert!(!mind.due(1.21));
    assert!(!mind.due(1.23));
    assert!(mind.due(1.36));
    mind.hold();
    assert!(!mind.due(10.));
}

fn board_reply(answer: &serde_json::Value) -> bool {
    let Some(line) = answer["say"].as_str() else { return false };
    let confirm = answer["confirm"] == true;
    let watching = answer["watch"] == true;
    answer["ok"] == true
        && (!line.trim().is_empty() || (watching && !confirm))
        && (!watching && !confirm || answer["ticket"].as_str().is_some_and(|id| !id.trim().is_empty()))
}

fn continuing_watch(watching: bool, ticket: Option<&str>, reply: &serde_json::Value) -> bool {
    watching && ticket.is_some() && reply["watch"] == true && reply["ticket"].as_str() == ticket
}

#[test]
fn a_status_question_keeps_the_request_being_watched() {
    let reply = json!({"watch":true,"ticket":"job","say":"Still working."});
    assert!(continuing_watch(true, Some("job"), &reply));
    assert!(!continuing_watch(false, Some("job"), &reply));
    assert!(!continuing_watch(true, Some("old"), &reply));
    assert!(!continuing_watch(true, Some("job"), &json!({"ticket":"job","confirm":true})));
}

fn feed_delay(newer: bool, first: bool, working: bool) -> f64 {
    if newer {
        0.
    } else if first {
        0.18
    } else if working {
        0.45
    } else {
        1.2
    }
}

// None while a receipt is in flight. Transcript reads continue independently.
fn begin_receipt(next: &mut Option<f64>, now: f64) -> bool {
    if next.is_some_and(|at| now >= at) {
        *next = None;
        return true;
    }
    false
}

#[test]
fn slow_receipt_never_starts_a_second_check() {
    let mut next = Some(0.);
    assert!(begin_receipt(&mut next, 0.));
    assert!(!begin_receipt(&mut next, 12.));
    next = Some(12. + feed_delay(false, false, true));
    assert!(!begin_receipt(&mut next, 12.2));
    assert!(begin_receipt(&mut next, 12.5));
}

fn fast_window(starting_chat: bool) -> f64 {
    if starting_chat { 12. } else { 4. }
}

fn transcript_delay(newer: bool, remaining: f64, working: bool) -> f64 {
    if !newer && remaining > 3. { 0.09 } else { feed_delay(newer, remaining > 0., working) }
}

fn board_delay(_looking: bool, first: bool, fast: bool) -> f64 {
    if fast || first { 0.35 } else { 1.5 }
}

#[test]
fn voice_checks_early_then_backs_off() {
    assert_eq!(fast_window(true), 12.);
    assert_eq!(fast_window(false), 4.);
    assert_eq!(transcript_delay(false, 3.5, false), 0.09);
    assert_eq!(transcript_delay(false, 2., false), 0.18);
    assert_eq!(transcript_delay(true, 3.5, false), 0.);
    assert_eq!(feed_delay(true, true, true), 0.);
    assert_eq!(feed_delay(false, true, true), 0.18);
    assert_eq!(feed_delay(false, false, true), 0.45);
    assert_eq!(feed_delay(false, false, false), 1.2);
    assert_eq!(board_delay(true, false, true), 0.35);
    assert_eq!(board_delay(true, false, false), 1.5);
    assert_eq!(board_delay(false, true, true), 0.35);
    assert_eq!(board_delay(false, false, true), 0.35);
}

fn retain_board_request(reply: &serde_json::Value) -> bool {
    reply["watch"] == true || reply["confirm"] == true || reply["keep"] == true
}

#[test]
fn lookup_keeps_the_question_through_a_delayed_confirmation() {
    assert!(retain_board_request(&json!({"watch":true,"looking":true})));
    assert!(retain_board_request(&json!({"confirm":true})));
    assert!(!retain_board_request(&json!({"say":"Done."})));
}

fn board_review(reply: &serde_json::Value, watching: bool, words: &str) -> bool {
    reply["keep"] == true
        && (watching
            || words.chars().count() > 200
            || reply["say"].as_str().is_some_and(|line| {
                ["could not confirm", "already used", "may have arrived"].iter().any(|part| line.contains(*part))
            }))
}

#[test]
fn board_keeps_listening_for_short_corrections_but_stops_on_uncertainty() {
    let keep = |line: &str| json!({"keep":true, "say":line});
    let line = keep("Try a shorter request.");
    assert!(!board_review(&line, false, &"é".repeat(150)));
    assert!(board_review(&line, false, &"x".repeat(201)));
    assert!(board_review(&line, true, "short"));
    assert!(board_review(&keep("I could not confirm what happened."), false, "short"));
    assert!(board_review(&keep("That request expired or was already used."), false, "yes"));
}

#[test]
fn a_board_ack_alone_cannot_retire_saved_words() {
    assert!(!board_reply(&json!({"ok":true})));
    assert!(!board_reply(&json!({"ok":true,"say":""})));
    assert!(!board_reply(&json!({"ok":true,"say":"Ready?","confirm":true})));
    assert!(!board_reply(&json!({"ok":true,"say":" ","confirm":true,"ticket":"next"})));
    assert!(!board_reply(&json!({"ok":true,"say":"Ready?","confirm":true,"ticket":" "})));
    assert!(board_reply(&json!({"ok":true,"say":"","watch":true,"ticket":"next"})));
    assert!(board_reply(&json!({"ok":true,"say":"All done."})));
}

fn board_request(proposal: Option<&str>, words: &str, choices: &[(String, String)]) -> String {
    let Some(original) = proposal else { return words.to_owned() };
    if choices.iter().any(|(_, say)| say == words) {
        return original.to_owned();
    }
    if board_status(&board_request_phrase(words))
        || mind::holds_floor(&normalized(words))
        || local_board_reply(words, "").is_some()
    {
        return original.to_owned();
    }
    static ASIDE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^(?:(?:yes|sure|yeah|okay) (?:and )?)?(?:what did i ask(?: for)?|what are you going to send|read it back|how much (?:will|would|does) (?:it|that|this) cost|what will that cost|will that cost extra|how (?:much longer|long (?:will|would) (?:it|that|this) take)|is that safe|can i undo it|will it change my files)$").unwrap()
    });
    let phrase = normalized(&board_request_phrase(words));
    if ASIDE.is_match(&phrase) {
        return original.to_owned();
    }
    match phrase.as_str() {
        "yes"
        | "yeah"
        | "yep"
        | "yup"
        | "nope"
        | "ok"
        | "huh"
        | "go"
        | "go for it"
        | "go ahead"
        | "yeah go for it"
        | "yeah go ahead"
        | "sure go ahead"
        | "yes please"
        | "okay go ahead"
        | "which computer"
        | "what computer"
        | "which chat"
        | "are you sure"
        | "which one is faster"
        | "i guess so"
        | "i think so"
        | "sure i guess"
        | "make it so"
        | "let me think"
        | "i'm thinking"
        | "yes and what time will it finish"
        | "yes and how much will it cost"
        | "sure"
        | "okay"
        | "absolutely"
        | "maybe"
        | "no"
        | "nah"
        | "mhm"
        | "mmhm"
        | "mmhmm"
        | "mm hm"
        | "mm hmm"
        | "uh huh" => original.to_owned(),
        _ => format!("{original} {words}"),
    }
}

fn interrupt_proposal(mind: &mut Mind, proposal: &mut Option<String>) {
    if mind.words.is_empty() {
        mind.words = proposal.take().unwrap_or_default();
    }
    mind.seal();
    mind.hold();
    mind.muted = true;
}

#[test]
fn interrupting_a_prompt_keeps_words_already_heard() {
    for correction in ["", "Use the laptop"] {
        let mut mind = Mind::default();
        mind.words = correction.into();
        let mut proposal = Some("Check the build".to_owned());
        interrupt_proposal(&mut mind, &mut proposal);
        assert!(mind.muted && mind.locked && !mind.due(30.));
        if correction.is_empty() {
            assert_eq!(mind.words, "Check the build");
            assert!(proposal.is_none());
        } else {
            assert_eq!(mind.words, correction);
            assert_eq!(proposal.as_deref(), Some("Check the build"));
        }
    }
}

fn hold_for_review(mind: &mut Mind, finish_requested: &mut bool) {
    *finish_requested = false;
    if !mind.words.is_empty() {
        mind.hold();
    }
}

fn review_note(mind: &Mind) -> &'static str {
    if mind.words.is_empty() { "" } else { "Check your words before sending." }
}

fn can_finish(mind: &Mind, blocked: bool, board: bool) -> bool {
    !blocked || (!board && mind::stops_work(&normalized(&mind.words)))
}

#[test]
fn a_question_or_disconnect_keeps_the_mic_setting_and_holds_revisions() {
    for muted in [false, true] {
        let mut mind = Mind::default();
        mind.recognize("Wait until I'm done. First part. I'm done.", 1., None);
        mind.muted = muted;
        let mut finish = true;
        hold_for_review(&mut mind, &mut finish);
        assert!(!finish && mind.locked && mind.muted == muted);
        mind.muted = false;
        assert!(!mind.due(30.));
        mind.seal();
        mind.recognize("Second part. I'm done.", 31., None);
        hold_for_review(&mut mind, &mut finish);
        assert!(!mind.due(60.) && mind.words.contains("Second part"));
    }
}

#[test]
fn only_stop_can_pass_a_disconnect_or_outstanding_chat_receipt() {
    let mut mind = Mind::default();
    mind.recognize("Stop", 1., None);
    assert!(can_finish(&mind, true, false));
    mind.recognize("Stop by the store", 2., None);
    assert!(!can_finish(&mind, true, false));
    for (words, stop) in
        [("Stop", true), ("Stop working", true), ("Cancel that", true), ("Don't stop", false), ("Next question", false)]
    {
        mind.words = words.into();
        assert_eq!(can_finish(&mind, true, false), stop);
        assert!(!can_finish(&mind, true, true));
        assert!(can_finish(&mind, false, false));
    }
}

#[cfg(test)]
fn choice_ready(mind: &Mind, active: bool, ticket: Option<&str>, shown: &str) -> bool {
    !active && mind.words.is_empty() && ticket == Some(shown) && !shown.is_empty()
}

#[test]
fn a_click_cannot_replace_speech_or_answer_a_new_question() {
    let mut mind = Mind::default();
    mind.muted = true;
    assert!(choice_ready(&mind, false, Some("one"), "one"));
    assert!(!choice_ready(&mind, true, Some("one"), "one"));
    assert!(!choice_ready(&mind, false, Some("two"), "one"));
    mind.words = "on the laptop".into();
    assert!(!choice_ready(&mind, false, Some("one"), "one"));
    assert_eq!(board_request(Some("Build"), &mind.words, &[]), "Build on the laptop");
    let choices = vec![("New chat".into(), "new chat".into())];
    for answer in ["maybe", "Mm-hmm", "new chat", "yes", "What’s running?", "Say that again"] {
        assert_eq!(board_request(Some("Build"), answer, &choices), "Build");
    }
    assert_eq!(board_request(None, "new chat", &choices), "new chat");
    let both = format!("Start a chat to {} and start another chat to review it", "check the file ".repeat(50));
    assert_eq!(board_request(None, &both, &[]), both);
}

fn board_choices(answer: &serde_json::Value) -> Vec<(String, String)> {
    if answer["confirm"] != true {
        return Vec::new();
    }
    let choice = |c: &serde_json::Value| Some((c["label"].as_str()?.to_owned(), c["say"].as_str()?.to_owned()));
    answer["choices"].as_array().map(|all| all.iter().filter_map(choice).collect()).unwrap_or_default()
}

#[test]
fn only_an_open_question_has_buttons() {
    let mut answer = json!({"ok":true,"say":"Start it?","ticket":"t","confirm":true,
                            "choices":[{"label":"Yes, start it","say":"yes"},{"label":"No","say":"no"},{"label":3}]});
    let both = vec![("Yes, start it".to_owned(), "yes".to_owned()), ("No".to_owned(), "no".to_owned())];
    assert_eq!(board_choices(&answer), both);
    answer["confirm"] = json!(false);
    assert!(board_choices(&answer).is_empty());
}

fn delivery_job(answer: &serde_json::Value) -> Option<&str> {
    answer["job"].as_str().filter(|job| !job.trim().is_empty() && answer["ok"] != false)
}

// Failure to read a receipt is not a delivery failure. Keep the job for Resume.
fn delivery_receipt(reply: Result<sb_core::api::ApiJob, sb_core::CoreError>) -> Result<Option<Outcome>, ()> {
    match reply {
        Ok(job) if job.ok == Some(false) => Err(()),
        Ok(job) if matches!(job.state.as_deref(), Some("queued" | "running")) => Ok(None),
        Ok(job) if job.state.as_deref() == Some("error") && job.maybe_sent != Some(false) => Ok(Some(Outcome::Unsure)),
        Ok(job) => job_outcome(&job).map(Some).ok_or(()),
        Err(sb_core::CoreError::Timeout | sb_core::CoreError::Unreachable) => Ok(None),
        Err(sb_core::CoreError::Server { status: 400 | 404, .. }) => Ok(Some(Outcome::Unsure)),
        Err(_) => Err(()),
    }
}

#[test]
fn only_a_known_voice_job_can_settle_a_send() {
    use sb_core::api::ApiJob;
    assert_eq!(delivery_job(&json!({"ok":true})), None);
    assert_eq!(delivery_job(&json!({"ok":true,"job":" "})), None);
    assert_eq!(delivery_job(&json!({"job":"abc"})), Some("abc"));
    assert_eq!(delivery_receipt(Err(sb_core::CoreError::Timeout)), Ok(None));
    assert_eq!(delivery_receipt(Err(sb_core::CoreError::Unreachable)), Ok(None));
    assert_eq!(delivery_receipt(Ok(ApiJob::default())), Err(()));
    let job = |state: &str| ApiJob { state: Some(state.into()), ..Default::default() };
    assert_eq!(delivery_receipt(Ok(job("running"))), Ok(None));
    assert_eq!(delivery_receipt(Ok(job("done"))), Ok(Some(Outcome::Done)));
    assert_eq!(delivery_receipt(Ok(job("error"))), Ok(Some(Outcome::Unsure)));
    let refused = ApiJob { maybe_sent: Some(false), ..job("error") };
    assert!(matches!(delivery_receipt(Ok(refused)), Ok(Some(Outcome::Refused(_)))));
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn board_phrase(text: &str) -> String {
    text.trim().trim_end_matches(['?', '.', '!', '？', '！', ' ']).to_lowercase().replace('’', "'")
}

fn slower_repeat(text: &str) -> bool {
    matches!(
        board_request_phrase(text).as_str(),
        "say that slower" | "slower please" | "say it slower" | "a little slower"
    )
}

fn local_board_reply<'a>(text: &str, last: &'a str) -> Option<&'a str> {
    match board_request_phrase(text).as_str() {
        "allow" | "allow once" | "deny" | "allow it" | "allow it once" | "deny it" | "approve it" | "approve once"
        | "approve" | "grant permission" | "allow always" | "yes allow it" | "yes, allow it" | "approve that"
        | "deny that" | "allow that" | "grant access" | "yes, allow once" | "yes allow once" | "always allow"
        | "give permission" => Some("Tap to answer in the chat."),
        "never mind"
        | "nevermind"
        | "skip it"
        | "forget it"
        | "forget that"
        | "i changed my mind"
        | "scratch that"
        | "forget about it"
        | "no gracias"
        | "no, gracias"
        | "no, forget it"
        | "actually, never mind"
        | "no, thanks"
        | "no thanks" => Some("Nothing new sent."),
        phrase if repeats_reply(phrase) => {
            Some(if last.is_empty() { "I haven’t read a reply in this chat yet." } else { last })
        }
        _ => None,
    }
}

fn repeats_reply(phrase: &str) -> bool {
    matches!(
        phrase,
        "what did it say"
            | "what did they say"
            | "say that again"
            | "repeat that"
            | "read that again"
            | "repeat the last part"
            | "what did you say"
            | "say it again"
            | "read it again"
            | "say that slower"
            | "slower please"
            | "repeat the question"
            | "what was the question"
            | "what was that"
            | "what was that again"
            | "say that again please"
            | "repeat that please"
            | "repeat please"
            | "come again"
            | "sorry what was that"
            | "sorry, what was that"
            | "i missed that"
            | "i missed the last part"
            | "one more time"
            | "say it slower"
            | "a little slower"
    )
}

#[test]
fn ten_spoken_chat_walks() {
    // Request, spoken answer, interruption, then the person's next thought.
    for (request, answer, interruption, next) in [
        ("Check the build", "The build passed.", "What was that?", "Run the slow tests too"),
        ("Which file changed?", "The menu changed.", "I missed that", "No, the other menu"),
        ("How many?", "Three failed.", "Say it slower", "Show me the first failure"),
        ("Can we ship?", "Wait for review.", "One more time", "Who needs to review it?"),
        ("Check the spacing", "It is even now.", "Come again?", "What about the title?"),
        ("Where are we?", "Still testing.", "Sorry, what was that?", "Keep going"),
        ("Compare both", "Both look fine.", "Repeat please", "Try the other color"),
        ("What's left?", "Just the toolbar.", "A little slower", "Leave it for now"),
        ("Print the total", "It is twelve.", "I missed the last part", "Say that again in Spanish"),
        ("Which option?", "Try the second.", "What was that again?", "Stop after this file"),
    ] {
        assert!(mind::safe(request) && local_board_reply(request, "").is_none());
        assert_eq!(local_board_reply(interruption, answer), Some(answer));
        assert!(mind::safe(next) && local_board_reply(next, answer).is_none());
        assert!(!board_command(next));
    }
}

#[test]
fn spoken_walk() {
    for words in [
        "Oh, uh, let's just check on how things are with Windy real quick",
        "How is Garden going?",
        "What's up with Garden?",
        "Take me to Garden",
        "I want to talk to Garden",
        "Check in on Garden",
        "What's the latest on Garden?",
        "Any news from Garden?",
        "Take me back to Garden",
    ] {
        assert!(board_command(words), "{words}");
    }
    for (words, query) in [
        ("Anyone working?", "what is running"),
        ("Hey, what’s in progress?", "what is running"),
        ("What is running now?", "what is running"),
        ("Anyone need me?", "who needs me"),
        ("Anything need my attention?", "who needs me"),
        ("Which computers are up?", "which computers are online"),
        ("What computers are available?", "which computers are online"),
        ("Which machines are online?", "which computers are online"),
    ] {
        assert!(board_command(words));
        assert_eq!(board_words(words), query);
        assert_eq!(board_request(Some("Draft"), words, &[]), "Draft");
    }
    for words in [
        "What did you say?",
        "Say it again",
        "Read it again",
        "Say that slower",
        "Slower please",
        "Repeat the question",
    ] {
        assert_eq!(local_board_reply(words, "Done."), Some("Done."));
        assert_eq!(board_request(Some("Draft"), words, &[]), "Draft");
    }
    assert!(slower_repeat("Please say that slower."));
    assert!(!slower_repeat("Say that slower in Spanish."));
    for words in ["Approve", "Grant permission", "Allow always", "Yes, allow it"] {
        assert_eq!(local_board_reply(words, ""), Some("Tap to answer in the chat."));
    }
    for words in ["Forget about it", "No gracias", "No, gracias"] {
        assert_eq!(local_board_reply(words, ""), Some("Nothing new sent."));
    }
    for words in ["The thing from yesterday", "The chat from yesterday"] {
        assert!(board_command(words));
    }
    for words in [
        "Say it again in French",
        "Help me write replies",
        "Tell me how to fix this",
        "Stop changing the theme",
        "Repeat the question in Spanish",
        "Read it again with examples",
        "What did you say about that?",
        "Forget about it and fix the build",
        "Approve the changes",
        "Wait a minute before starting",
        "Hang on to the old files",
    ] {
        assert!(local_board_reply(words, "Done.").is_none());
        assert!(!board_command(words));
        assert_eq!(board_words(words), words);
    }
}

#[test]
fn board_controls_do_not_become_messages_after_opening_a_chat() {
    assert_eq!(local_board_reply("What did it say?", "Done."), Some("Done."));
    assert_eq!(local_board_reply("Read that again", "Done."), Some("Done."));
    assert_eq!(local_board_reply("Allow it once", ""), Some("Tap to answer in the chat."));
    assert_eq!(local_board_reply("Skip it", ""), Some("Nothing new sent."));
    assert_ne!(local_board_reply("Repeat that", ""), Some("Done."));
    assert!(local_board_reply("No, thanks.", "").is_some());
    assert!(local_board_reply("Never mind.", "").is_some());
    assert!(local_board_reply("Never mind the color, fix the layout.", "").is_none());
    assert!(local_board_reply("Say that again in Spanish", "").is_none());
    assert!(board_command("What’s running?"));
    assert!(board_command("Please start a new chat about tests."));
    assert!(!board_command("Start a chat. About another issue."));
    assert!(!board_command("“Start a chat about tests”"));
    assert!(!board_command("Explain what is running."));
    for text in ["Stop working", "Cancel that", "Stop, please", "Please stop working"] {
        assert!(mind::stops_work(&normalized(text)));
        assert!(!board_command(text));
    }
    for line in ["Stop after this file", "Stop running tests", "Stop the animation", "Stop when it passes"] {
        assert!(!board_command(line));
    }
    assert!(board_command("Stop Launch"));
    for answer in [
        "Uh, yeah go for it",
        "Which computer?",
        "Yes, and how long will it take?",
        "How much would this cost?",
        "Read it back",
        "Which one is faster?",
        "Sure, I guess.",
        "Yes, and what time will it finish?",
        "Sure, go ahead",
        "Uh, wait",
        "Mm-hm",
        "Mm hmm",
        "Mmhm",
        "Mmhmm",
        "Uh huh",
    ] {
        assert_eq!(board_request(Some("Try again"), answer, &[]), "Try again");
    }
}

// Keep these expressions in step with TalkBoard in TalkAudio.swift.
fn board_request_phrase(text: &str) -> String {
    static LEAD: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"^(?:(?:uh+|um+|er+|ah+|hmm*|so|well|hey|please|(?:could|would|can|will) you(?: please)?)\b[ ,…]*)+",
        )
        .unwrap()
    });
    LEAD.replace(&board_phrase(text), "").into_owned()
}

fn board_status(request: &str) -> bool {
    static STATUS: std::sync::LazyLock<regex::RegexSet> = std::sync::LazyLock::new(|| {
        regex::RegexSet::new([
            r"^(?:what|who)(?: is|'s) (?:(?:still )?(?:working|running)|busy|active|going on(?: with my chats)?|happening)$",
            r"^(?:which chats are (?:working|busy|running)|what are my chats doing|(?:is )?anything running|what are we working on)$",
            r"^(?:(?:which|what|any) chats? (?:need|needs|are waiting for|waiting for) me|what needs (?:me|(?:my )?attention)|who needs me|what(?: is|'s) waiting(?: for me)?|(?:which|what) computers are online)$",
            r"^(?:who(?: is|'s) waiting (?:on|for) me|(?:is )?anything waiting (?:on|for) me|does (?:anyone|anything) need me|anybody waiting on me|did anyone ask me anything|(?:are there )?any questions|what needs an answer)$",
            r"^(?:(?:(?:what|who)(?:'s| is| has| got)?|which chats(?: have| are)?|anything) (?:just )?(?:finished|done|completed)|did anything finish)$",
        ])
        .unwrap()
    });
    STATUS.is_match(status_query(request))
}

fn status_query(request: &str) -> &str {
    let query = request.strip_prefix("tell me ").unwrap_or(request);
    match [" right now", " at the moment", " so far"]
        .iter()
        .find_map(|suffix| query.strip_suffix(*suffix))
        .unwrap_or(query)
    {
        "anyone working" | "what's in progress" | "what is in progress" | "what is running now" => "what is running",
        "anyone need me" | "anything need my attention" => "who needs me",
        "which computers are up" | "what computers are available" | "which machines are online" => {
            "which computers are online"
        }
        other => other,
    }
}

fn board_words(text: &str) -> String {
    let request = board_request_phrase(text);
    if !board_status(&request) {
        return text.to_owned();
    }
    match status_query(&request) {
        "is anything running" | "what are we working on" => "what is running",
        "does anything need me"
        | "anybody waiting on me"
        | "did anyone ask me anything"
        | "what's waiting for me"
        | "what is waiting for me" => "who needs me",
        query => query,
    }
    .to_owned()
}

#[derive(Debug, PartialEq)]
enum CallControl {
    End,
    Board,
    Thanks,
}

fn call_control(words: &str, ticket: bool) -> Option<CallControl> {
    match normalized(words).as_str() {
        "hang up" | "end call" | "goodbye" => Some(CallControl::End),
        "all chats" | "go back" | "back to the board" => Some(CallControl::Board),
        "thanks" | "thank you" | "thanks a lot" | "thank you so much" if !ticket => Some(CallControl::Thanks),
        _ => None,
    }
}

#[test]
fn call_controls_are_whole_turns_and_never_an_approval() {
    for words in ["Hang up.", "End call", "Goodbye"] {
        assert_eq!(call_control(words, true), Some(CallControl::End));
    }
    for words in ["All chats", "Go back", "Back to the board"] {
        assert_eq!(call_control(words, false), Some(CallControl::Board));
    }
    assert_eq!(call_control("Thank you!", false), Some(CallControl::Thanks));
    assert_eq!(call_control("Thanks", true), None);
    for words in ["Go back to the old design", "Stop", "Allow", "Yes", "Thanks, keep going"] {
        assert_eq!(call_control(words, false), None);
    }
}

fn board_command(text: &str) -> bool {
    // Once focused, a bare stop belongs to the chat, not board navigation.
    if text.len() <= 120 && mind::stops_work(&normalized(text)) {
        return false;
    }
    static COMMAND: std::sync::LazyLock<regex::RegexSet> = std::sync::LazyLock::new(|| {
        regex::RegexSet::new([
            r"^(?:(?:(?:wait|no|sorry|actually|i meant|i mean)[, ]+)*(?:read )?(?:the )?(?:that one|this one|first one|second one|other one|one that asked(?: me)?(?: something)?|last (?:thing|chat) i started)$|(?:where did (?:we|i)|(?:in )?which chat did (?:we|i)|where was (?:that|the) chat|(?:find|show me|look for|search for) (?:my |the |that |a )?(?:chat|conversation)|search (?:my |the )?chats for|(?:which|what|how many) (?:of my |of the |my )?chats|go to (?:the )?chat) )",
            r"^(?:open|talk to|switch to|take me to|let me talk to|tell|ask|answer|message|send to|stop|cancel|wake|resume|hand over)[ ,]+",
            r"^(?:(?:oh|uh|um|hey|okay|ok|so|well|please|just|now|actually|yeah|let's|lets|let us|can you|could you|would you|can we|could we|i want to|i'd like to|i was wondering if we could|go ahead and|go|quickly|real quick)[ ,]+)*(?:(?:check|see|look)(?: in)?(?: on| at)? how things are(?: going)? with|check in on|check on|how (?:are things|is it going|are we doing) with|what(?:'s| is) (?:up|happening|going on) with|take me (?:back )?to|talk to|open|what(?:'s| is) the latest (?:on|with)|any (?:news|updates?) (?:on|from)|how(?:'s| is) .+ (?:going|doing|coming along|getting on)\b|(?:switch|move) .+ to )",
            r"^(?:(?:start|create) (?:a new |a |another )?|new )(?:(?:claude code|claude|codex|copilot|opencode|antigravity) )?chat(?:$| (?:about|to|with|using|on|in|for) )",
            r"^start (?:work )?(?:in|for|on) .+? (?:to|and) ",
            r"^(?:go )?(?:check|look)(?: on| at)? (?:the )?(?:ci|c i|build|tests) (?:for|in|on) ",
            r"^(?:read(?: me| out)?|what(?: was|'s)) (?:the )?(?:(?:last|latest) )?(?:question|request|reply|answer|message|response) (?:in|from|of|for) ",
            r"^(?:(?:read(?: me)?|what was) .+'s (?:(?:last|latest) )?(?:answer|reply|message)|what did .+? (?:just )?(?:say|answer)|what is .+ asking)$",
        ])
        .unwrap()
    });
    let s = board_request_phrase(text);
    if board_status(&s)
        || matches!(
            s.as_str(),
            "go back"
                | "back to the board"
                | "stop talking"
                | "end voice"
                | "the thing from yesterday"
                | "the chat from yesterday"
        )
        || (s.starts_with("tell me what ") && s.ends_with(" said"))
    {
        return true;
    }
    if [
        "tell me ",
        "tell us ",
        "ask me ",
        "ask us ",
        "answer me ",
        "stop changing ",
        "stop after ",
        "stop when ",
        "stop if ",
        "stop before ",
        "stop making ",
        "stop running ",
        "stop printing ",
        "stop scrolling ",
        "stop asking ",
        "stop repeating ",
        "stop the animation ",
        "stop the timer ",
        "stop using ",
        "stop trying ",
        "stop editing ",
        "stop adding ",
        "stop sending ",
        "stop writing ",
        "stop the spinner ",
        "stop showing ",
        "stop calling ",
        "switch to dark mode ",
        "switch to light mode ",
        "open the file ",
        "open the folder ",
        "open the link ",
        "open the browser ",
        "open the app ",
    ]
    .iter()
    .any(|prefix| s.starts_with(*prefix) || s == prefix.trim_end())
    {
        return false;
    }
    COMMAND.is_match(&s)
}

#[test]
fn board_routes_spoken_requests_and_keeps_status_out_of_saved_words() {
    assert_eq!(board_words("Is anything running?"), "what is running");
    assert_eq!(board_words("Anybody waiting on me?"), "who needs me");
    assert_eq!(board_words("What’s done so far?"), "what's done");
    assert_eq!(board_words("Ask Launch if anything is running."), "Ask Launch if anything is running.");
    for words in [
        "What's going on right now?",
        "What's still running?",
        "Who's working right now?",
        "Is anything running?",
        "What are we working on?",
        "Does anything need me?",
        "Anybody waiting on me?",
        "Did anyone ask me anything?",
        "What needs an answer?",
        "What's waiting for me?",
        "What's done?",
        "Did anything finish?",
        "What's finished so far?",
        "What just finished?",
        "Which chats are done?",
        "Can you tell me what's running?",
        "Could you tell me who needs me?",
        "Hey, what's running?",
        "Um, what needs my attention?",
        "What's running at the moment?",
        "Um, what’s going on?",
        "What is still working?",
        "Which chats have finished?",
        "Can you tell me who needs me?",
        "What’s still running right now?",
        "What’s waiting?",
        "Which computers are online?",
        "What needs attention?",
    ] {
        assert!(board_command(words), "{words}");
        assert_eq!(board_request(Some("Draft"), words, &[]), "Draft");
    }
    for words in [
        "Could you stop Cedar?",
        "Read Cedar’s last reply.",
        "What did Cedar say?",
        "Tell me what Cedar said",
        "Start a Codex chat on Laptop to run tests.",
        "Um, ask Cedar if it passed",
        "Check the build for Atlas.",
        "Start a new chat",
        "New Codex chat",
    ] {
        assert!(board_command(words), "{words}");
    }
    for words in [
        "Stop working",
        "Cancel that",
        "Please stop",
        "Stop, please",
        "Please tell me how to stop it",
        "Can you explain what finished?",
        "Start a chat application",
        "Stop changing the tests",
        "Please stop using tabs",
        "Open the file",
        "Stop editing the tests",
        "Stop the spinner when it fails",
        "Switch to dark mode",
        "Stop showing that alert",
    ] {
        assert!(!board_command(words), "{words}");
    }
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
    assert!(board_command("Where did we fix the login bug?"));
    assert!(board_command("Wait, no, the other one"));
    assert!(board_command("Read the first one"));
    assert!(board_command("Sorry, the second one"));
    assert!(!board_command("Read the first one again and edit it"));
    assert!(!board_command("Please go back to the earlier test"));
}

fn opening_update(line: &str, words: &str) -> Option<String> {
    (!line.trim().is_empty() && words.is_empty()).then(|| line.to_owned())
}

#[test]
fn opening_a_waiting_chat_reads_the_status_unless_the_person_is_talking() {
    let status = "Waiting for you. Which file should I edit?";
    assert_eq!(opening_update(status, "").as_deref(), Some(status));
    assert_eq!(opening_update(status, "the next step"), None);
    assert_eq!(opening_update("", ""), None);
}

fn change_focus(mind: &mut Mind, entering: bool) {
    mind.cut = None;
    mind.more = false;
    mind.heard.clear();
    mind.waiting = false;
    mind.suppressed = false;
    if entering && !mind.words.is_empty() && !mind.dictating() {
        mind.hold();
    }
}

#[test]
fn changing_focus_keeps_the_unfinished_turn_but_not_the_old_reply() {
    let mut story = Mind::default();
    story.recognize("Let me talk. First part.", 1., None);
    change_focus(&mut story, true);
    assert!(story.dictating() && !story.due(601.));
    story.recognize("Let me talk. First part. I'm done.", 602., None);
    assert!(story.due(603.));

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
    fn cancel_lookup(&mut self, cx: &mut Context<Voice>) {
        self.looking = false;
        self.watching = false;
        self.polling = false;
        self.proposal = None;
        self.starting_chat = false;
        self.counted = false;
        self.choices.clear();
        self.ask.clear();
        self.heard_prompt = false;
        self.save();
        let Some(ticket) = self.ticket.take() else { return };
        let cancel = BoardTurn::Speech.body(&self.board_id, Some(&ticket), false, "cancel");
        let (core, base) = (self.core.clone(), self.base.clone());
        cx.background_executor()
            .spawn(async move {
                let _ = core.spoken(&base, &cancel, &new_id());
            })
            .detach();
    }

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
        let saved = Recovery::load(&store);
        if store.broken()
            || Recovery::in_memory(&store)
            || !saved.words.is_empty()
            || saved.pending.is_some()
            || saved.proposal.is_some()
        {
            return false;
        }
        let mut data = self.snapshot();
        data.cut = None;
        data.more = false;
        if store.put_json(&data, false).is_err() || self.store.put_json(&Recovery::default(), false).is_err() {
            return false;
        }
        self.lease("off");
        self.count = None;
        self.acknowledgement = None;
        self.ticket = None;
        self.watching = false;
        self.looking = false;
        self.prompt_ticket = None;
        self.prompt_line.clear();
        self.ask.clear();
        self.heard_prompt = false;
        self.chime = None;
        self.previous.clear();
        self.last_reply.clear();
        self.progress_at = self.clock.elapsed().as_secs_f64() + 12.;
        self.pending_focus = None;
        self.opening = None;
        self.question = false;
        self.starting_chat = false;
        self.counted = false;
        self.choices.clear();
        self.key = key;
        self.lease = new_id();
        self.lease_at = 0.;
        self.store = store;
        self.receipt_at = Some(0.);
        self.polling = false;
        self.poll_at = 0.;
        self.fast_until = self.clock.elapsed().as_secs_f64() + 4.;
        self.idle_since = None;
        self.work_since = None;
        self.saw_work = false;
        self.disconnected = false;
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
            self.save_in_background(time);
        }
        true
    }

    fn save_in_background(&mut self, time: f64) {
        self.checkpoint = Some(self.snapshot().write_after(self.store.clone(), self.checkpoint.take()));
        self.saved_at = time;
        self.dirty = false;
    }

    fn save(&mut self) -> bool {
        // A partial must never overwrite a send receipt or a later discard.
        if let Some(write) = self.checkpoint.take() {
            let _ = write.join();
        }
        self.dirty = !self.snapshot().commit(&self.store);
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

    #[cfg(not(target_os = "macos"))]
    fn playback_event(&mut self, event: &str, time: f64) -> bool {
        match event {
            "J" => {
                health::log("headset-output", "");
                self.gate.headset = true;
            }
            "C" => {
                health::log("echo-input", "");
                self.gate.aec = true;
            }
            "G" => {
                health::log("echo-output", "");
                self.gate.matched = true;
            }
            "V" | "Y" | "N" => {
                if self.speaking.is_empty() {
                    return event == "N";
                }
                self.gate.level(event == "Y", time);
            }
            _ => return false,
        }
        true
    }

    #[cfg(not(target_os = "macos"))]
    fn begin_playback(&mut self, audio: &mut Audio) {
        let confirming = self.key.is_empty() && self.ticket.is_some() && !self.watching && self.count.is_none();
        if !self.gate.monitor(self.monitored, self.manual, confirming) {
            self.stop_mic(audio);
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn end_playback(&mut self, audio: &mut Audio) {
        if self.mic && self.gate.live() {
            self.gate.ended(&self.speaking, self.clock.elapsed().as_secs_f64());
        }
        // Retire a possibly contaminated decoder, including pending finals.
        if !self.gate.live() && self.mic {
            self.stop_mic(audio);
        }
    }

    fn answer_ready(&mut self, audio: &mut Audio) {
        #[cfg(not(target_os = "macos"))]
        if self.progress && !self.speaking.is_empty() {
            self.end_playback(audio);
        }
        if !retire_notice(
            &mut self.acknowledgement,
            self.progress,
            &mut self.speaking,
            &mut self.output_started,
            || audio.hush(),
        ) {
            return;
        }
        self.mind.echo = tail(&self.played, 120);
        self.mind.until = self.clock.elapsed().as_secs_f64() + 3.;
        self.played.clear();
        self.overlap = None;
        self.progress = false;
    }

    fn cut(&mut self, audio: &mut Audio) {
        if self.speaking.is_empty() && !self.queue.is_empty() {
            self.mind.cut_between_sentences();
        }
        self.queue.clear();
        self.opening = None;
        self.prompt_ticket = None;
        self.chime = None;
        if self.speaking.is_empty() {
            return;
        }
        audio.hush();
        #[cfg(not(target_os = "macos"))]
        self.end_playback(audio);
        self.mind.interrupted(&self.played, self.progress);
        self.mind.echo = tail(&self.played, 120);
        self.mind.until = self.clock.elapsed().as_secs_f64() + 3.;
        self.overlap = None;
        self.speaking.clear();
        self.played.clear();
        self.mind.suppressed = true;
    }

    fn listen(&mut self, audio: &mut Audio) -> Result<(), &'static str> {
        if self.mic
            || (self.key.is_empty()
                && self.ticket.is_some()
                && !self.watching
                && self.count.is_none()
                && !self.heard_prompt)
            || self.mind.muted
            || (self.manual && !self.armed)
            || ((!cfg!(target_os = "macos") || self.count.is_some()) && !self.speaking.is_empty())
        {
            return Ok(());
        }
        let time = self.clock.elapsed().as_secs_f64();
        if time < self.input.retry_at {
            return Ok(());
        }
        health::log("opening-default-input", "");
        self.input.open(time);
        self.monitored = true;
        #[cfg(not(target_os = "macos"))]
        {
            self.gate.new_input();
        }
        #[cfg(target_os = "macos")]
        {
            self.echo_cancelled = false;
        }
        audio.start(None)?;
        self.mic = true;
        self.ready = false;
        Ok(())
    }

    fn recover_input(&mut self, audio: &mut Audio, time: f64) -> bool {
        self.stop_mic(audio);
        self.finish_requested = false;
        // Missing audio could change the meaning of a partial command.
        if !self.mind.words.is_empty() {
            self.mind.hold();
            self.dirty = true;
        }
        self.input.retry(time)
    }

    fn recognize(&mut self, text: &str, time: f64) -> bool {
        if self.key.is_empty()
            && self.heard_prompt
            && !self.choices.is_empty()
            && self.speaking.is_empty()
            && self.queue.is_empty()
        {
            return self.mind.recognize_turn(text, time, None, true);
        }
        #[cfg(not(target_os = "macos"))]
        if !self.speaking.is_empty() {
            // Local process readers return complete phrases without playback markers.
            return self.mind.recognize(text, time, Some(&self.speaking));
        }
        self.mind.recognize_in_reply(
            text,
            time,
            &self.speaking,
            self.output_started.then_some(self.played.as_str()),
            !self.queue.is_empty() || self.feed.working,
        )
    }

    fn finished_speaking(&mut self, audio: &mut Audio, time: f64) {
        if !cfg!(target_os = "macos") {
            audio.hush();
        }
        #[cfg(not(target_os = "macos"))]
        self.end_playback(audio);
        self.mind.echo = tail(&self.speaking, 120);
        self.mind.until = time + 3.;
        if !self.progress {
            self.mind.heard = tail(&format!("{}{} ", self.mind.heard, self.speaking), 2000);
            self.mind.waiting = false;
            self.chime = self.count.is_none().then_some(time + 0.35);
            self.progress_at = time + 12.;
        }
        if self.key.is_empty() && !self.speaking.is_empty() {
            self.heard_prompt = self.ticket.is_some() && self.prompt_ticket.take() == self.ticket;
        }
        self.overlap = None;
        self.previous = std::mem::take(&mut self.speaking);
        self.played.clear();
    }

    fn drain_input(&mut self, audio: &mut Audio) -> bool {
        // Save already delivered revisions between ticks, without dispatching a command.
        if self.mic || !self.speaking.is_empty() {
            let time = self.clock.elapsed().as_secs_f64();
            for _ in 0..256 {
                let Some(event) = audio.poll() else { return true };
                #[cfg(not(target_os = "macos"))]
                if self.playback_event(&event, time) {
                    continue;
                }
                if event == "V" || event == "Y" {
                    self.active_until = time + 0.3;
                    self.mind.activity(time);
                } else if event == "B" {
                    self.mind.seal();
                } else if let Some(text) = event.strip_prefix('R') {
                    #[cfg(not(target_os = "macos"))]
                    if self.gate.decide(text, &self.speaking, time) != barge::Decision::Listen {
                        continue;
                    }
                    if self.recognize(text, time) {
                        self.dirty = true;
                    }
                    if !cfg!(target_os = "macos") {
                        self.mind.seal();
                    }
                } else if let Some(prefix) = event.strip_prefix('H') {
                    self.output_started = true;
                    self.played = prefix.into();
                } else if event == "D" {
                    self.finished_speaking(audio, time);
                } else if event == "U" || event.starts_with(['E', 'T']) {
                    self.finish_requested = false;
                    self.mind.hold();
                    return false;
                } else if event == "F" {
                    return false;
                }
            }
            return false;
        }
        true
    }

    fn end_audio(&mut self, audio: &mut Audio) {
        self.drain_input(audio);
        self.cut(audio);
        audio.stop();
        #[cfg(not(target_os = "macos"))]
        audio.end_monitor();
    }

    fn stop_mic(&mut self, audio: &mut Audio) {
        if self.mic {
            audio.mute();
        }
        self.mic = false;
        if let Some(count) = &mut self.count {
            count.deadline = None;
        }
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
            text_scroll: gpui::ScrollHandle::new(),
            key_down: VoiceKey::default(),
            board_retry: false,
            paused_target: None,
            open: false,
            panel_focus: None,
            return_focus: None,
            epoch: 0,
            note: String::new(),
            call: None,
            selecting: false,
        }
    }

    pub fn sync_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open && self.panel_focus.is_none() {
            self.return_focus = window.focused(cx);
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            self.panel_focus = Some(focus);
        } else if !self.open
            && let Some(panel) = self.panel_focus.take()
            && let Some(previous) = self.return_focus.take()
            && (panel.contains_focused(window, cx) || window.focused(cx).is_none())
        {
            window.focus(&previous, cx);
        }
    }

    pub fn key(&self, cx: &gpui::App) -> &'static str {
        shortcut(self.app.read(cx).settings.voice_key.as_deref()).0
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.selecting = false;
        let current = self.valid(cx);
        self.board_retry = false;
        self.paused_target = None;
        self.epoch += 1;
        if let Some(c) = &mut self.call {
            if c.count.take().is_some() {
                c.cancel_lookup(cx);
            }
            c.end_audio(&mut self.audio);
            if current && !c.key.is_empty() && !c.mind.words.is_empty() && !mind::stops_work(&normalized(&c.mind.words))
            {
                let words = c.mind.words.clone();
                Self::save_to_chat(&self.app, c, &words, cx);
                c.mind.clear();
            }
            health::log("closed", "");
            self.audio.cue(END);
            let store = c.store.clone();
            self.call = None;
            if Recovery::in_memory(&store) {
                let app = self.app.clone();
                cx.defer(move |cx| {
                    app.update(cx, |s, cx| {
                        s.toast(
                            "Voice couldn’t save to disk",
                            Some("Reopen voice before quitting Switchboard.".into()),
                            true,
                            cx,
                        )
                    });
                });
            }
        }
        self.open = false;
        cx.notify();
    }

    fn pause(&mut self, why: &str, cx: &mut Context<Self>) {
        health::log("paused", "");
        self.epoch += 1;
        self.note = why.into();
        if let Some(mut call) = self.call.take() {
            if self.board_retry {
                self.paused_target = Some((call.home.clone(), call.base.clone(), call.key.clone()));
            }
            call.end_audio(&mut self.audio);
            self.audio.cue(PROBLEM);
            let store = call.store.clone();
            drop(call);
            if Recovery::in_memory(&store) {
                self.note.push_str(" Voice changes are only in memory. Resume before quitting Switchboard.");
            }
        }
        cx.notify();
        self.open = true;
    }

    pub fn press(&mut self, cx: &mut Context<Self>) {
        if self.key_down.press(shortcut(self.app.read(cx).settings.voice_key.as_deref()).1) {
            self.toggle(cx);
        }
    }

    pub fn release(&mut self, key: &str) {
        if self.key_down.release(key)
            && let Some(c) = &mut self.call
            && c.manual
            && cfg!(target_os = "macos")
        {
            c.armed = false;
            c.mind.released(c.clock.elapsed().as_secs_f64());
            if c.ready && c.sealing.is_none() {
                self.audio.seal();
                c.sealing = Some(c.clock.elapsed().as_secs_f64());
            } else if !c.ready {
                c.drain_input(&mut self.audio);
                c.stop_mic(&mut self.audio);
            }
        }
    }

    pub fn board(&mut self, cx: &mut Context<Self>) {
        if self.call.is_none() && !(self.open && self.note == "Opening voice…") {
            self.paused_target = None;
            self.load_voice(String::new(), cx);
        }
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = &mut self.call {
            if ((!c.armed && c.manual) || !c.speaking.is_empty()) && c.count.take().is_some() {
                c.heard_prompt = true;
            }
            if !c.speaking.is_empty() {
                c.drain_input(&mut self.audio);
                if c.key.is_empty() && !c.heard_prompt && !c.watching && c.count.is_none() {
                    // An interrupted prompt cannot authorize a later yes.
                    c.ticket = None;
                    c.prompt_ticket = None;
                    if c.proposal.is_some() {
                        c.stop_mic(&mut self.audio);
                        interrupt_proposal(&mut c.mind, &mut c.proposal);
                        self.note = "Check your words before asking again.".into();
                    }
                    c.save();
                }
                c.cut(&mut self.audio);
                c.armed = !c.mind.muted;
            } else if c.manual && !c.armed && !c.mind.muted {
                c.armed = true;
                c.mind.muted = false;
            } else {
                self.mute(cx);
                return;
            }
            cx.notify();
            return;
        }
        if self.open && self.note == "Opening voice…" {
            return;
        }
        self.open = true;
        self.note.clear();
        cx.notify();
        if self.board_retry {
            if let Some((home, base, key)) = &self.paused_target {
                let app = self.app.read(cx);
                if !resume_target(
                    home,
                    base,
                    key,
                    &app.settings.chat_scope,
                    app.core.server().as_deref(),
                    app.snap.session(key).is_some(),
                ) {
                    self.note = "Reconnect to the same home and chat, then press Resume.".into();
                    return;
                }
                self.load_voice(key.clone(), cx);
            } else {
                self.board(cx);
            }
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
        self.board_retry = board || self.paused_target.is_some();
        let app = self.app.read(cx);
        let core = app.core.clone();
        let visit = app.prefs_epoch;
        let Some(base) = core.server() else {
            self.note = "Reconnect to home, then press Resume.".into();
            return;
        };
        let Some(dir) = core.cache_dir() else {
            self.note = "Can’t save unsent words. Check disk space and folder access.".into();
            return;
        };
        static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let Some(turn) = Turn::claim(&BUSY) else {
            self.note = "Close voice in the other window first.".into();
            return;
        };
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        (&base, &key).hash(&mut hash);
        let store =
            Store::new(std::path::PathBuf::from(dir).join(format!("voice-{:016x}.json", hash.finish()))).private();
        self.epoch += 1;
        let epoch = self.epoch;
        let held = self.key_down.0.is_some();
        self.note = "Opening voice…".into();
        cx.spawn(async move |this, cx| {
            let (store, saved) = cx
                .background_executor()
                .spawn(async move {
                    let saved = Recovery::load(&store);
                    (store, saved)
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                if v.epoch != epoch {
                    return;
                }
                if (!v.board_retry && v.target.borrow().as_ref() != Some(&key))
                    || visit != v.app.read(cx).prefs_epoch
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
            self.note = "The saved message belongs to another chat. Open that chat to review it.".into();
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
            home: app.chat_home(),
            visit: app.prefs_epoch,
            core,
            base,
            key,
            lease: new_id(),
            store,
            clock: Instant::now(),
            last_tick: std::time::SystemTime::now(),
            mind,
            feed: Feed::default(),
            queue: VecDeque::new(),
            last_reply: String::new(),
            #[cfg(not(target_os = "macos"))]
            gate: barge::Gate::default(),
            speaking: String::new(),
            played: String::new(),
            output_started: false,
            previous: String::new(),
            progress: false,
            input: health::Input::default(),
            monitored: true,
            #[cfg(target_os = "macos")]
            echo_cancelled: false,
            idle_since: None,
            work_since: None,
            saw_work: false,
            mic: false,
            ready: false,
            started: false,
            active_until: 0.,
            overlap: None,
            rotating: false,
            spoken_at: 0.,
            sealing: None,
            finish_requested: false,
            manual: app.settings.voice_press,
            armed: start_armed(app.settings.voice_press, held, self.key_down.0.is_some()),
            failed: saved.pending.is_some(),
            pending: saved.pending,
            sending: false,
            polling: false,
            receipt_at: Some(0.),
            disconnected: false,
            poll_at: 0.,
            fast_until: 0.,
            lease_at: 0.,
            pulse: 2.,
            progress_at: 12.,
            chime: None,
            question: false,
            saved_at: 0.,
            dirty: false,
            checkpoint: None,
            opening: None,
            pending_focus: None,
            count: None,
            counted: false,
            acknowledgement: None,
            last_ack: String::new(),
            board_id: new_id(),
            ticket: None,
            watching: false,
            starting_chat: false,
            looking: false,
            heard_prompt: false,
            prompt_ticket: None,
            prompt_line: String::new(),
            ask: String::new(),
            choices: Vec::new(),
            proposal,
        });
        self.audio.begin();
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

    fn save_to_chat(app: &Entity<AppState>, call: &mut Call, words: &str, cx: &mut Context<Self>) {
        app.update(cx, |a, cx| {
            let old = a.typed(&call.key).unwrap_or_default();
            let combined = if old.is_empty() { words.to_owned() } else { format!("{old}\n{words}") };
            a.typed_put(&call.key, &combined, cx);
            a.keep_in_chat(&call.key);
            a.typed_flush();
        });
        call.mind.suppressed = false;
        call.acknowledgement = None;
        call.queue.push_back(("I saved that in the chat.".into(), false, false));
    }

    fn cancel_count(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.call.as_mut() else { return };
        if c.count.take().is_none() {
            return;
        }
        c.cut(&mut self.audio);
        c.mind.suppressed = false;
        c.cancel_lookup(cx);
        self.note = "Cancelled.".into();
        cx.notify();
    }

    fn mute(&mut self, cx: &mut Context<Self>) {
        let Some(c) = &mut self.call else { return };
        if !c.mind.muted && c.mic {
            c.drain_input(&mut self.audio);
        }
        c.mind.muted = !c.mind.muted;
        if c.mind.muted {
            if c.count.take().is_some() {
                c.cancel_lookup(cx);
                c.cut(&mut self.audio);
                c.mind.suppressed = false;
            }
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
            if !c.failed && !c.question && !c.disconnected {
                self.note = review_note(&c.mind).into();
            }
            self.audio.cue(UNMUTE);
        }
        cx.notify();
    }

    fn valid(&self, cx: &gpui::App) -> bool {
        self.call.as_ref().is_some_and(|c| {
            (self.board_retry || self.target.borrow().as_ref() == Some(&c.key))
                && c.visit == self.app.read(cx).prefs_epoch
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
        if health::interrupted(&mut c.last_tick, std::time::SystemTime::now()) {
            self.pause("Voice paused. Check your speakers or headphones and choose Resume.", cx);
            return;
        }
        if let Some((key, line, until)) = c.pending_focus.take() {
            if self.app.read(cx).snap.session(&key).is_some() {
                if !c.move_to(key) {
                    self.pause("Check the saved words in that chat.", cx);
                    return;
                }
                c.mind.locked = c.mind.dictating();
                c.opening = opening_update(&line, &c.mind.words);
                self.note.clear();
                cx.notify();
            } else if time < until {
                c.pending_focus = Some((key, line, until));
            } else {
                self.pause("I couldn’t find the new chat. Check the board.", cx);
                return;
            }
        }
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
                c.drain_input(&mut self.audio);
                if c.sending && c.pending.as_ref().is_some_and(|d| d.wire.is_none()) {
                    c.failed = true;
                }
                let update = c.opening.take();
                c.cut(&mut self.audio);
                c.mind.hold();
                self.note = "Answer in the chat.".into();
                if c.mind.words.is_empty() {
                    c.opening = Some(update.unwrap_or_else(|| "Waiting for you.".into()));
                }
                self.audio.cue(PROBLEM);
            } else {
                c.drain_input(&mut self.audio);
                c.stop_mic(&mut self.audio);
                c.mind.hold();
                c.mind.suppressed = false;
                c.mind.waiting = false;
                self.note = review_note(&c.mind).into();
            }
            cx.notify();
        }
        if time >= c.lease_at {
            c.lease("on");
            c.lease_at = time + 45.;
        }
        let mut redraw = false;
        let mut fault = false;
        let mut drained = false;
        for _ in 0..32 {
            let Some(event) = self.audio.poll() else {
                drained = true;
                break;
            };
            if let Some(format) = event.strip_prefix('I') {
                health::log("input-hz-channels-kind", format);
                continue;
            }
            #[cfg(target_os = "macos")]
            if event == "C" {
                c.echo_cancelled = true;
                continue;
            }
            if event == "U" {
                fault = true;
                break;
            }
            if let Some(code) = event.strip_prefix('T') {
                health::log("input-error", code);
                fault = true;
                break;
            }
            if matches!(event.as_str(), "V" | "Y") && !c.speaking.is_empty() {
                if c.overlap.is_none() {
                    c.mind.begin_overlap();
                }
                let overlap = c.overlap.get_or_insert_with(|| {
                    self.audio.duck(true);
                    Overlap { start: time, last: time, echo: false }
                });
                overlap.last = time;
                overlap.echo = false;
            }
            #[cfg(not(target_os = "macos"))]
            if c.playback_event(&event, time) {
                continue;
            }
            #[cfg(not(target_os = "macos"))]
            if !announcement_input(c.count.is_some(), !c.speaking.is_empty(), c.gate.live())
                && event.starts_with(['Q', 'R', 'W'])
            {
                continue;
            }
            #[cfg(not(target_os = "macos"))]
            if let Some(text) = event.strip_prefix(['Q', 'W']) {
                if c.count.is_some()
                    && (c.heard_prompt || !c.speaking.is_empty())
                    && c.gate.halts_count(text, &c.speaking, time)
                {
                    // A hypothesis can withdraw the timer, never supply an answer.
                    c.count = None;
                    c.heard_prompt = true;
                    self.note = PAUSED_COUNT.into();
                    redraw = true;
                }
                if event.starts_with('W') {
                    continue;
                }
                let decision = c.gate.preview(text, &c.speaking, time);
                if decision != barge::Decision::Ignore {
                    c.cut(&mut self.audio);
                    if c.count.take().is_some() {
                        c.heard_prompt = true;
                    }
                    if decision == barge::Decision::Interrupt {
                        self.note = "I stopped speaking. Please say that again.".into();
                    }
                    redraw = true;
                }
                continue;
            }
            redraw |= !matches!(event.as_str(), "V" | "Y" | "A");
            if let Some(why) = event.strip_prefix('E') {
                health::log("audio-unavailable", "");
                self.pause(why, cx);
                return;
            }
            if event == "L" || event == "A" {
                c.monitored = event != "L";
                if c.monitored {
                    c.input.buffer(time);
                }
                if c.ready {
                    continue;
                }
                redraw = true;
                health::log(if c.monitored { "input-running" } else { "legacy-default-input" }, "");
                if !c.started {
                    self.audio.cue(START);
                    c.started = true;
                }
                c.ready = true;
            } else if event == "V" || event == "Y" {
                if c.looking {
                    c.cancel_lookup(cx);
                }
                if let Some(count) = &mut c.count {
                    count.deadline = None;
                }
                c.active_until = time + 0.3;
                c.mind.activity(time);
            } else if event == "B" {
                c.mind.seal();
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
                #[cfg(not(target_os = "macos"))]
                match c.gate.decide(text, &c.speaking, time) {
                    barge::Decision::Ignore => {
                        if let Some(sound) = &mut c.overlap {
                            sound.echo = true;
                        }
                        continue;
                    }
                    barge::Decision::Interrupt => {
                        if c.count.take().is_some() {
                            c.heard_prompt = true;
                        }
                        c.cut(&mut self.audio);
                        self.note = "I stopped speaking. Please say that again.".into();
                        continue;
                    }
                    barge::Decision::Listen => {}
                }
                let accepted = c.recognize(text, time);
                if !accepted && let Some(sound) = &mut c.overlap {
                    sound.echo = true;
                }
                if accepted {
                    if c.count.take().is_some() {
                        c.heard_prompt = true;
                    }
                    c.acknowledgement = None;
                    self.text_scroll.scroll_to_bottom();
                    #[cfg(not(target_os = "macos"))]
                    if c.looking {
                        c.cancel_lookup(cx);
                    }
                    if self.note == "I stopped speaking. Please say that again." || self.note == PAUSED_COUNT {
                        self.note.clear();
                    }
                    c.cut(&mut self.audio);
                    c.dirty = true;
                }
                if !cfg!(target_os = "macos") {
                    let manual_end = accepted && c.manual && c.sealing.is_none();
                    finish_phrase(&mut c.mind, manual_end, time, &mut c.armed);
                }
            } else if let Some(prefix) = event.strip_prefix('H') {
                c.output_started = true;
                c.played = prefix.into();
                if !c.progress {
                    c.mind.waiting = false;
                }
            } else if event == "D" {
                c.finished_speaking(&mut self.audio, time);
            }
        }
        // Process recognizers may queue several final phrases followed by a fault.
        // Never kill the reader at the first phrase or at a tick's event limit.
        if !cfg!(target_os = "macos") && c.mic && !fault && !drained {
            if redraw {
                cx.notify();
            }
            return;
        }
        if c.mic && c.sealing.is_none() && c.monitored && c.input.stalled(time) {
            health::log("no-input", "");
            fault = true;
        }
        if fault {
            #[cfg(not(target_os = "macos"))]
            if c.gate.aec || self.audio.using_fallback() {
                self.audio.fallback();
                self.note = "Echo cancellation stopped. I’ll use the default microphone.".into();
            }
            if !cfg!(target_os = "macos") && !c.speaking.is_empty() && c.mic {
                c.stop_mic(&mut self.audio);
                #[cfg(not(target_os = "macos"))]
                {
                    c.gate.failed = true;
                }
                self.note = "I can’t listen during replies. Use the talk shortcut.".into();
            } else if !c.mic || !c.recover_input(&mut self.audio, time) {
                self.pause("Can’t hear the microphone. Check access and the default input, then press Resume.", cx);
                return;
            }
            if !c.mind.words.is_empty() {
                self.note = "Audio stopped briefly. Check your words before sending.".into();
            }
            redraw = true;
        } else if !cfg!(target_os = "macos")
            && c.mic
            && c.sealing.is_none()
            && (c.finish_requested || (c.manual && !c.armed))
        {
            c.stop_mic(&mut self.audio);
        }
        if c.overlap.as_ref().is_some_and(|sound| sound.resume(time)) {
            #[cfg(target_os = "macos")]
            if c.overlap.as_ref().is_some_and(|sound| !sound.echo && sound.last - sound.start < 0.35) {
                self.audio.learn_echo();
            }
            c.overlap = None;
            self.audio.duck(false);
        }
        let connection_blocked = !can_finish(&c.mind, c.disconnected, board);
        if !board && !c.sending && c.failed && c.pending.as_ref().is_some_and(|d| !d.uncertain && d.job.is_none()) {
            let draft = c.pending.take().unwrap();
            Self::save_to_chat(&self.app, c, draft.prep["text"].as_str().unwrap_or_default(), cx);
            c.failed = false;
            c.mind.waiting = false;
            c.save();
            self.note = "I saved that in the chat.".into();
            cx.notify();
        }
        // A new session can take another board refresh to appear. Keep collecting the
        // next sentence, but never interpret it as a separate board request.
        if c.pending_focus.is_some() {
            if !c.checkpoint(time) {
                self.pause("Can’t save your words. Check local storage.", cx);
                return;
            }
            if let Err(why) = c.listen(&mut self.audio) {
                self.pause(why, cx);
                return;
            }
            if redraw {
                cx.notify();
            }
            return;
        }
        if !c.sending
            && !c.mind.muted
            && !c.mind.words.is_empty()
            && time >= c.active_until
            && c.sealing.is_none()
            && drained
            && (!c.manual || self.key_down.0.is_none())
            && (c.mind.due(time) || (question && c.mind.settled(time)))
            && let Some(control) = call_control(&c.mind.words, c.ticket.is_some())
            && (control == CallControl::End || (c.pending.is_none() && !(board && c.polling)))
        {
            c.mind.clear();
            c.mind.suppressed = false;
            c.finish_requested = false;
            c.stop_mic(&mut self.audio);
            c.armed = false;
            c.save();
            match control {
                CallControl::End => self.close(cx),
                CallControl::Board => {
                    if board {
                        c.cancel_lookup(cx);
                    } else if c.move_to(String::new()) {
                        self.board_retry = true;
                    } else {
                        self.pause("Check saved words before changing chats.", cx);
                        return;
                    }
                    self.note = "All chats".into();
                    cx.notify();
                }
                CallControl::Thanks => {
                    if c.last_ack != "Anytime." && !question {
                        c.last_ack = "Anytime.".into();
                        c.queue.push_back((c.last_ack.clone(), false, false));
                    }
                    cx.notify();
                }
            }
            return;
        }
        if !board
            && !c.sending
            && !c.mind.muted
            && c.pending.is_none()
            && (question || (!c.mind.dictating() && (c.disconnected || c.mind.locked && !self.note.is_empty())))
            && !c.mind.words.is_empty()
            && time >= c.active_until
            && c.sealing.is_none()
            && !mind::stops_work(&normalized(&c.mind.words))
            && c.mind.settled(time)
        {
            let words = c.mind.words.clone();
            Self::save_to_chat(&self.app, c, &words, cx);
            c.mind.clear();
            c.save();
            self.note = "I saved that in the chat.".into();
            cx.notify();
        }
        if question || (connection_blocked && !c.mind.dictating()) {
            hold_for_review(&mut c.mind, &mut c.finish_requested);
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
            c.drain_input(&mut self.audio);
            c.stop_mic(&mut self.audio);
            c.mind.muted = true;
            c.mind.hold();
            self.note = "Speech timed out. Check the saved words before sending.".into();
            redraw = true;
        }
        if cfg!(target_os = "macos")
            && !c.speaking.is_empty()
            && !c.mind.muted
            && time >= c.active_until
            && waiting_for_audio(c.output_started, time, &mut c.pulse)
        {
            self.audio.cue(WORK);
        }
        if board
            && !c.sending
            && !c.polling
            && !c.mind.muted
            && c.mind.words.is_empty()
            && c.speaking.is_empty()
            && c.queue.is_empty()
            && time >= c.active_until
            && c.sealing.is_none()
            && (c.ready || c.manual)
            && drained
            && c.heard_prompt
            && let Some(count) = c.count.as_mut()
            && c.ticket.as_deref() == Some(count.ticket.as_str())
        {
            cx.notify();
            if countdown_elapsed(&mut count.deadline, time) {
                self.board_turn(BoardTurn::Elapsed, cx);
                return;
            }
            if time >= c.poll_at {
                self.board_turn(BoardTurn::Poll, cx);
                return;
            }
        }
        if let Some((at, _)) = &c.acknowledgement
            && acknowledgement_due(board, time - *at)
            && time >= c.active_until
            && c.speaking.is_empty()
            && !c.mind.muted
        {
            let (_, words) = c.acknowledgement.take().unwrap();
            if c.queue.is_empty()
                && (c.sending || c.mind.waiting || c.looking || c.watching)
                && let Some(line) = acknowledgement(&words, &c.last_ack)
            {
                c.last_ack = line.into();
                c.progress = true;
                c.spoken_at = time;
                c.output_started = false;
                #[cfg(not(target_os = "macos"))]
                c.begin_playback(&mut self.audio);
                if self.audio.start_at_rate(Some(line), false).is_ok() {
                    c.speaking = line.into();
                } else {
                    // System audio stops capture too when playback fails.
                    c.stop_mic(&mut self.audio);
                }
            }
        }
        // Words spoken during a start belong to the opening chat. Only poll its existing ticket.
        if board && c.watching && c.starting_chat && !c.looking && !c.mind.words.is_empty() {
            if !c.sending && !c.polling && !c.mind.muted && time >= c.poll_at {
                self.board_turn(BoardTurn::Poll, cx);
            }
            return;
        }
        if board && (c.sending || (c.polling && !c.mind.words.is_empty())) {
            if c.sending && time >= c.pulse && time >= c.active_until && c.speaking.is_empty() && !c.mind.muted {
                self.audio.cue(WORK);
                c.pulse = time + 2.;
            }
            if redraw {
                cx.notify();
            }
            return;
        }
        // The board already knows the status. Read it even before the first transcript arrives.
        if !c.mind.muted
            && c.speaking.is_empty()
            && c.mind.words.is_empty()
            && time >= c.active_until
            && (c.opening.is_some()
                || ((question || connection_blocked)
                    && c.queue.front().is_some_and(|(line, _, _)| line == "I saved that in the chat.")))
        {
            c.speaking = c.opening.take().unwrap_or_else(|| c.queue.pop_front().unwrap().0);
            #[cfg(not(target_os = "macos"))]
            c.begin_playback(&mut self.audio);
            c.progress = false;
            c.output_started = false;
            c.spoken_at = time;
            if let Err(why) = self.audio.start_at_rate(Some(&c.speaking), false) {
                self.pause(why, cx);
                return;
            }
        }
        if question || connection_blocked {
            if !c.mic && c.sealing.is_none() {
                if let Err(why) = c.listen(&mut self.audio) {
                    self.pause(why, cx);
                    return;
                }
                redraw |= c.mic;
            }
        } else {
            if c.finish_requested && !c.mic {
                c.finish_requested = false;
                self.submit(cx);
                return;
            }
            if time >= c.active_until
                && can_finish(&c.mind, c.pending.is_some(), board)
                && c.mind.due(time)
                && (!c.manual || self.key_down.0.is_none())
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
            if working {
                c.saw_work = true;
            }
            if c.mind.waiting
                && c.saw_work
                && !working
                && c.feed.idle
                && !c.sending
                && c.pending.is_none()
                && c.queue.is_empty()
                && c.speaking.is_empty()
                && c.mind.words.is_empty()
            {
                if time - *c.idle_since.get_or_insert(time) >= 2. {
                    c.mind.waiting = false;
                    c.chime = Some(time);
                    redraw = true;
                }
            } else {
                c.idle_since = None;
            }
            if !working && !c.mind.waiting {
                c.work_since = None;
            } else if c.work_since.is_none() {
                c.work_since = Some(time);
                c.progress_at = time + 12.;
                c.pulse = time + 0.9;
            }
            if !c.failed
                && time >= c.active_until
                && c.mind.words.is_empty()
                && c.speaking.is_empty()
                && !c.mind.suppressed
                && c.sealing.is_none()
                && (!c.mic || c.ready)
                && time >= c.input.retry_at
            {
                let mut slower = false;
                if let Some((line, reply, slow)) = c.queue.pop_front() {
                    slower = slow;
                    if reply {
                        c.last_reply.clone_from(&line);
                    }
                    if board && !c.watching {
                        c.prompt_ticket = c.ticket.clone().filter(|_| line == c.prompt_line);
                    }
                    // The board can supply its own interim line while a lookup or start runs.
                    c.progress =
                        board && c.watching && (c.looking || c.starting_chat) && !reply && line == c.prompt_line;
                    #[cfg(target_os = "macos")]
                    if !announcement_input(c.count.is_some(), true, c.echo_cancelled) {
                        c.stop_mic(&mut self.audio);
                    }
                    c.speaking = line;
                } else if working && time >= c.progress_at {
                    c.progress_at = time + 30.;
                    c.progress = true;
                    c.pulse = time + 2.;
                    if c.previous == "Still working." {
                        self.audio.cue(WORK);
                    } else {
                        c.speaking = "Still working.".into();
                    }
                } else if (working || c.mind.waiting) && time >= c.pulse && (!working || c.progress_at - time > 1.) {
                    c.pulse = time + health::pulse(time - c.work_since.unwrap_or(time));
                    self.audio.cue(WORK);
                } else if !working && !c.mind.waiting && c.chime.is_some_and(|at| time >= at) {
                    c.chime = None;
                    if !c.mind.muted && !c.manual {
                        self.audio.cue(YOURS);
                    }
                }
                if !c.speaking.is_empty() {
                    #[cfg(not(target_os = "macos"))]
                    c.begin_playback(&mut self.audio);
                    c.output_started = false;
                    c.spoken_at = time;
                    c.pulse = time + 0.9;
                    if let Err(why) = self.audio.start_at_rate(Some(&c.speaking), slower) {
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
                && can_poll_during_speech(&c.speaking, c.progress)
                && c.queue.is_empty()
                && time >= c.active_until
                && !c.mind.muted
            {
                self.board_turn(BoardTurn::Poll, cx);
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
        if let Some(job) = job
            && begin_receipt(&mut c.receipt_at, c.clock.elapsed().as_secs_f64())
        {
            let (core, base, lease) = (core.clone(), base.clone(), feed_lease.clone());
            cx.spawn(async move |this, cx| {
                let (job, result) = cx
                    .background_executor()
                    .spawn(async move {
                        let result = delivery_receipt(core.spoken_job(&base, &job));
                        (job, result)
                    })
                    .await;
                let _ = this.update(cx, |v, cx| {
                    if v.epoch != epoch || !v.valid(cx) {
                        return;
                    }
                    let c = v.call.as_mut().unwrap();
                    if c.lease != lease {
                        return;
                    }
                    c.receipt_at = Some(0.);
                    if c.pending.as_ref().and_then(|d| d.job.as_ref()) != Some(&job) {
                        return;
                    }
                    let now = c.clock.elapsed().as_secs_f64();
                    c.receipt_at = Some(now + feed_delay(false, now < c.fast_until, c.mind.waiting));
                    let Ok(result) = result else {
                        v.pause("Couldn’t check delivery. Press Resume to check again.", cx);
                        return;
                    };
                    if let Some(result) = result {
                        match result {
                            Outcome::Done => {
                                c.pending = None;
                                c.failed = false;
                            }
                            Outcome::Refused(why) => {
                                c.pending.as_mut().unwrap().uncertain = false;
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
                            c.drain_input(&mut v.audio);
                            c.cut(&mut v.audio);
                            c.stop_mic(&mut v.audio);
                            c.mind.muted |= c.pending.as_ref().is_some_and(|d| d.uncertain);
                            if !c.mind.words.is_empty() {
                                c.mind.hold();
                            }
                            c.pending.as_mut().unwrap().job = None;
                        }
                        c.save_in_background(now);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        cx.spawn(async move |this, cx| {
            let page = cx
                .background_executor()
                .spawn(async move {
                    let (m, s) = key.split_once(':').unwrap_or_default();
                    core.spoken_feed(&base, m, s, after)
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
                let discard = c.mind.suppressed || c.question || c.failed;
                let Ok(page) = page else {
                    if !c.disconnected {
                        v.audio.cue(PROBLEM);
                        c.disconnected = true;
                        if c.sending && c.pending.as_ref().is_some_and(|d| d.wire.is_none()) {
                            c.failed = true;
                        }
                        c.drain_input(&mut v.audio);
                        if !c.mind.dictating() && !can_finish(&c.mind, true, false) {
                            hold_for_review(&mut c.mind, &mut c.finish_requested);
                        }
                        v.note = "Can’t read the chat. Reconnecting.".into();
                        cx.notify();
                    }
                    c.poll_at = c.clock.elapsed().as_secs_f64() + 1.2;
                    return;
                };
                if c.disconnected {
                    c.drain_input(&mut v.audio);
                    if !c.mind.dictating() {
                        c.stop_mic(&mut v.audio);
                    }
                    if !c.mind.dictating() && !can_finish(&c.mind, true, false) {
                        hold_for_review(&mut c.mind, &mut c.finish_requested);
                    }
                    c.disconnected = false;
                    if !c.question && !c.failed {
                        v.note = if c.mind.dictating() { String::new() } else { review_note(&c.mind).into() };
                    }
                }
                let newer = page.newer == Some(true);
                let changed = page.reset || c.feed.after != Some(page.end);
                let lines = c.feed.read(page, discard || c.failed);
                if changed {
                    v.text_scroll.scroll_to_bottom();
                }
                let now = c.clock.elapsed().as_secs_f64();
                let working = v.app.read(cx).snap.session(&c.key).is_some_and(|s| s.status.as_deref() == Some("busy"));
                c.poll_at =
                    now + transcript_delay(newer, c.fast_until - now, c.mind.waiting || c.feed.working || working);
                if !lines.is_empty() {
                    c.answer_ready(&mut v.audio);
                    c.queue.extend(lines.into_iter().map(|line| (line, true, false)));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn board_turn(&mut self, turn: BoardTurn, cx: &mut Context<Self>) {
        let poll = turn == BoardTurn::Poll;
        let c = self.call.as_mut().unwrap();
        if c.sending || c.polling {
            return;
        }
        if !poll && c.proposal.is_some() && c.ticket.is_none() {
            if matches!(normalized(&c.mind.words).as_str(), "cancel" | "never mind" | "no" | "stop") {
                c.proposal = None;
                c.mind.clear();
                c.mind.suppressed = false;
                c.save();
                self.note = "Cancelled.".into();
                cx.notify();
                return;
            }
            c.mind.muted = true;
            c.mind.hold();
            self.note = "Your words are saved. Check the earlier request on the board.".into();
            cx.notify();
            return;
        }
        let settings = &self.app.read(cx).settings;
        let defaults = settings.last_chat.as_ref()
            .filter(|_| settings.last_chat_home.as_ref().is_none_or(|home| home == &settings.chat_scope))
            .map(|(machine, folder, agent, account, model, _)| {
                json!({"machine":machine,"folder":folder,"agent":agent,"account":account,"model":model})
            });
        let slower = !poll && slower_repeat(&c.mind.words);
        let lookup_poll = (poll && c.looking).then(|| c.ticket.clone());
        let last_voice = c.active_until;
        let count_poll = (poll && c.count.is_some()).then(|| c.ticket.clone());
        if !poll {
            c.count = None;
        }
        if turn == BoardTurn::Speech {
            c.acknowledgement = Some((c.clock.elapsed().as_secs_f64(), c.mind.words.clone()));
        }
        let mut body = turn.body(&c.board_id, c.ticket.as_deref(), c.heard_prompt, &c.mind.words);
        body["helper"] = json!(settings.voice_helper);
        body["defaults"] = json!(defaults);
        // Send the answer, but recover the actual request if the call ends before the reply.
        if !poll {
            if !c.watching
                && let Some(original) = c.proposal.take()
            {
                c.mind.words = if turn == BoardTurn::Elapsed {
                    original
                } else {
                    board_request(Some(&original), &c.mind.words, &c.choices)
                };
                c.mind.seal();
            }
            if !c.save() {
                self.pause("Couldn’t save your words. Check storage.", cx);
                return;
            }
        }
        let (core, base, epoch) = (c.core.clone(), c.base.clone(), self.epoch);
        let submitted = if poll { String::new() } else { c.mind.words.clone() };
        c.polling = poll;
        c.sending = !poll;
        if !poll {
            c.pulse = c.clock.elapsed().as_secs_f64() + 0.9;
            self.audio.cue(HEARD);
        }
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { core.spoken(&base, &body, &new_id()) }).await;
            let _ = this.update(cx, |v, cx| {
                if v.epoch != epoch || !v.valid(cx) {
                    return;
                }
                let c = v.call.as_mut().unwrap();
                if lookup_poll.is_some_and(|ticket| !c.looking || ticket != c.ticket) {
                    return;
                }
                if count_poll.as_ref().is_some_and(|ticket| ticket != &c.ticket || c.count.is_none()) {
                    if count_poll.as_ref() == Some(&c.ticket) {
                        c.polling = false;
                    }
                    return;
                }
                c.polling = false;
                c.sending = false;
                c.poll_at = c.clock.elapsed().as_secs_f64() + 1.5;
                let Ok(r) = result else {
                    if poll
                        && c.watching
                        && matches!(&result, Err(sb_core::CoreError::Unreachable | sb_core::CoreError::Timeout))
                    {
                        v.note = "Reconnecting to the chat.".into();
                        cx.notify();
                        return;
                    }
                    let why = if matches!(result, Err(sb_core::CoreError::Server { status: 400 | 404 | 405, .. })) {
                        "Update the home server to talk from the board. Your words are saved."
                    } else {
                        "Couldn’t confirm delivery. Check the board before trying again."
                    };
                    v.pause(why, cx);
                    return;
                };
                if poll && c.watching {
                    v.note.clear();
                }
                if !board_reply(&r) {
                    v.pause("Couldn’t confirm the reply. Check the board before trying again.", cx);
                    return;
                }
                if count_poll.is_some() {
                    if count_offer(&r).is_some_and(|(id, _, _)| Some(id) == c.ticket.as_deref()) {
                        c.poll_at = c.clock.elapsed().as_secs_f64() + 0.5;
                        return;
                    }
                    c.count = None;
                }
                if r["watch"] != true || r["say"].as_str().is_some_and(|line| !line.is_empty()) {
                    c.answer_ready(&mut v.audio);
                }
                if r["end"] == true {
                    c.proposal = None;
                    c.mind.clear();
                    v.close(cx);
                    return;
                }
                if count_poll.is_some() && r["keep"] == true && r["ticket"].is_null() {
                    c.ticket = None;
                    c.proposal = None;
                    c.ask.clear();
                    c.choices.clear();
                    c.save_in_background(c.clock.elapsed().as_secs_f64());
                    if c.mind.words.is_empty() {
                        c.queue.push_back((r["say"].as_str().unwrap_or_default().into(), false, false));
                    }
                    cx.notify();
                    return;
                }
                if board_review(&r, poll || c.watching, &c.mind.words) {
                    v.pause(r["say"].as_str().unwrap_or("Check your saved words."), cx);
                    return;
                }
                c.heard_prompt = false;
                c.prompt_ticket = None;
                let same_watch = continuing_watch(c.watching, c.ticket.as_deref(), &r);
                let same_question = c.ticket.is_some() && c.ticket.as_deref() == r["ticket"].as_str();
                c.ticket = r["ticket"].as_str().map(str::to_owned);
                c.choices = board_choices(&r);
                let offer = count_offer(&r);
                c.counted = offer.is_some();
                if let Some((ticket, title, detail)) = offer
                    && c.mind.words == submitted
                    && c.active_until <= last_voice
                    && !c.mind.muted
                    && !v.selecting
                {
                    c.count = Some(Countdown {
                        ticket: ticket.into(),
                        title: title.into(),
                        detail: detail.into(),
                        deadline: None,
                        focus: cx.focus_handle(),
                        focus_once: std::cell::Cell::new(true),
                    });
                }
                c.prompt_line = r["say"].as_str().unwrap_or("").to_owned();
                if r["confirm"] != true {
                    c.ask.clear();
                } else if c.counted || !same_question || c.ask.is_empty() {
                    c.ask.clone_from(&c.prompt_line);
                }
                c.looking = r["looking"] == true;
                let now = c.clock.elapsed().as_secs_f64();
                if !poll {
                    c.fast_until = now + fast_window(c.starting_chat);
                }
                c.poll_at = now + board_delay(c.looking, !poll, now < c.fast_until);
                c.watching = r["watch"] == true;
                if r["confirm"] == true {
                    c.starting_chat = r["go"]["title"] == "Starting a new chat"
                        || (same_question && c.starting_chat && r["go"].is_null());
                } else if !c.watching {
                    c.starting_chat = false;
                }
                if c.looking && (c.active_until > last_voice || (!poll && c.mind.words != submitted)) {
                    if !poll {
                        c.mind.finish_board_words(&submitted);
                    }
                    c.cancel_lookup(cx);
                    return;
                }
                if poll && !retain_board_request(&r) {
                    c.proposal = None;
                    c.save_in_background(now);
                }
                if !poll {
                    if !same_watch {
                        c.proposal =
                            if retain_board_request(&r) && c.ticket.is_some() { Some(submitted.clone()) } else { None };
                    }
                    c.mind.finish_board_words(&submitted);
                    c.save_in_background(now);
                }
                if let (Some(machine), Some(sid)) = (r["focus"]["machine"].as_str(), r["focus"]["sid"].as_str()) {
                    let key = format!("{machine}:{sid}");
                    c.cut(&mut v.audio);
                    if v.app.read(cx).snap.session(&key).is_none() {
                        let line = r["say"].as_str().unwrap_or_default().to_owned();
                        c.pending_focus = Some((key, line, now + 8.));
                        v.app.update(cx, |a, cx| a.refresh(cx));
                        v.note = "Opening the chat…".into();
                        cx.notify();
                        return;
                    }
                    if !c.move_to(key) {
                        v.pause("Check the chat and any saved words before continuing.", cx);
                        return;
                    }
                    c.mind.locked = c.mind.dictating();
                    c.opening = opening_update(r["say"].as_str().unwrap_or_default(), &c.mind.words);
                } else if let Some(line) = r["say"].as_str().filter(|line| !line.is_empty()) {
                    if c.mind.words.is_empty() {
                        c.queue.push_back((line.to_owned(), poll && r["follow"] == true, slower));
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
        let blocked = c.pending.is_some() || c.disconnected;
        if c.question
            || c.mind.words.is_empty()
            || (c.key.is_empty() && (c.sending || c.polling))
            || !can_finish(&c.mind, blocked, c.key.is_empty())
        {
            return;
        }
        if !cfg!(target_os = "macos") && c.sealing.is_some() {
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
        if !c.key.is_empty()
            && let Some(line) = local_board_reply(&c.mind.words, &c.last_reply)
        {
            c.queue.push_back((line.to_owned(), false, slower_repeat(&c.mind.words)));
            c.mind.clear();
            c.mind.suppressed = false;
            c.save();
            cx.notify();
            return;
        }
        if !c.key.is_empty() && board_command(&c.mind.words) {
            if !c.move_to(String::new()) {
                self.pause("Check saved words before changing chats.", cx);
                return;
            }
            self.board_retry = true;
        }
        if c.key.is_empty() {
            if c.ticket.is_some()
                && !c.watching
                && !c.counted
                && !c.ask.is_empty()
                && repeats_reply(&board_request_phrase(&c.mind.words))
            {
                c.heard_prompt = false;
                c.prompt_ticket = None;
                c.stop_mic(&mut self.audio);
                c.prompt_line.clone_from(&c.ask);
                c.queue.push_back((c.ask.clone(), false, slower_repeat(&c.mind.words)));
                c.mind.clear();
                c.mind.suppressed = false;
                c.save();
                cx.notify();
                return;
            }
            self.board_turn(BoardTurn::Speech, cx);
            return;
        }
        match normalized(&c.mind.words).as_str() {
            phrase if mind::holds_floor(phrase) || matches!(phrase, "i'm done" | "okay go ahead") => {
                c.mind.clear();
                c.mind.suppressed = false;
                self.audio.cue(YOURS);
                c.save();
                cx.notify();
                return;
            }
            phrase if mind::stops_work(phrase) => {
                if c.sending && c.pending.as_ref().is_some_and(|d| d.wire.is_none()) {
                    c.failed = true;
                }
                c.mind.clear();
                c.mind.cut = None;
                c.mind.more = false;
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
            let words = c.mind.words.clone();
            Self::save_to_chat(&self.app, c, &words, cx);
            c.mind.clear();
            c.save();
            self.note = "I saved that in the chat.".into();
            cx.notify();
            return;
        }
        c.acknowledgement = Some((c.clock.elapsed().as_secs_f64(), c.mind.words.clone()));
        c.pending = Some(Draft::new(&c.key, &c.lease, &c.mind, now()));
        c.mind.clear();
        c.mind.cut = None;
        c.mind.more = false;
        self.deliver(cx);
    }

    fn deliver(&mut self, cx: &mut Context<Self>) {
        if !self.valid(cx) {
            return;
        }
        let c = self.call.as_mut().unwrap();
        let Some(d) = c.pending.as_mut() else { return };
        if c.sending || d.job.is_some() {
            return;
        }
        let s = self.app.read(cx).snap.session(&c.key).unwrap();
        let blocked = c.disconnected
            || c.question
            || self.app.read(cx).error.is_some()
            || self.app.read(cx).snap.machine(&s.machine).is_none_or(|m| m.is_offline())
            || s.waiting
            || s.ask.is_some()
            || !s.starts.is_empty()
            || !s.requests.is_empty()
            || s.status.as_deref() == Some("waiting");
        if !d.uncertain && (blocked || !d.fresh(now())) {
            let words = d.prep["text"].as_str().unwrap_or_default().to_owned();
            Self::save_to_chat(&self.app, c, &words, cx);
            c.pending = None;
            c.save();
            self.note = "I saved that in the chat.".into();
            cx.notify();
            return;
        }
        if blocked || !d.fresh(now()) {
            self.note = if blocked {
                "Check the chat for a lost connection or an open question."
            } else {
                "This retry expired. Check the chat before sending another message."
            }
            .into();
            c.drain_input(&mut self.audio);
            c.cut(&mut self.audio);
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
            d.wake = true;
        }
        let sending = d.wire.is_some();
        let (body, rid) = d.body();
        if sending {
            d.uncertain = true;
            c.feed.expect.clone_from(&d.wire);
            c.feed.expect_id = d.prep["message_id"].as_str().map(str::to_owned);
            c.saw_work = false;
            c.idle_since = None;
            c.work_since = None;
            c.mind.waiting = true;
            c.receipt_at = Some(0.);
            c.fast_until = c.clock.elapsed().as_secs_f64() + 4.;
            c.mind.suppressed = !c.mind.words.is_empty();
            c.mind.heard.clear();
            c.pulse = c.clock.elapsed().as_secs_f64() + 2.;
            c.progress_at = c.pulse + 10.;
            c.queue.clear();
        }
        if !c.save() {
            c.failed = true;
            c.mind.waiting = false;
            c.drain_input(&mut self.audio);
            c.cut(&mut self.audio);
            c.stop_mic(&mut self.audio);
            c.mind.hold();
            c.mind.muted = true;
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
                        if let Some(wire) = answer["send"].as_str().filter(|s| safe(&s.replace('\n', " "))) {
                            c.pending.as_mut().unwrap().wire = Some(wire.into());
                            if c.failed || c.question {
                                c.failed = true;
                                c.save();
                                v.note = "Your words are saved. Check the chat before retrying.".into();
                                cx.notify();
                                return;
                            }
                            v.deliver(cx);
                            return;
                        }
                    } else if let Some(job) = delivery_job(answer) {
                        c.pending.as_mut().unwrap().job = Some(job.into());
                        c.poll_at = 0.;
                        c.save_in_background(c.clock.elapsed().as_secs_f64());
                        v.audio.cue(HEARD);
                        cx.notify();
                        return;
                    }
                }
                c.failed = true;
                c.mind.waiting = false;
                c.drain_input(&mut v.audio);
                c.cut(&mut v.audio);
                c.stop_mic(&mut v.audio);
                c.mind.muted |= sending;
                if !c.mind.words.is_empty() {
                    c.mind.hold();
                }
                v.audio.cue(PROBLEM);
                v.note = if sending {
                    "Your message may have arrived. Check the chat before sending again."
                } else {
                    "Couldn’t prepare your message. Check the connection and retry."
                }
                .into();
                if let Err(sb_core::CoreError::Server { message, .. }) = result {
                    if message == "This chat is asleep. Confirm before waking it." {
                        let d = c.pending.as_mut().unwrap();
                        d.uncertain = false;
                        d.send_id = new_id();
                        c.mind.muted = false;
                        v.note = "The chat is asleep.".into();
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().absolute();
        }
        let t = Theme::get(cx);
        let app_entity = self.app.clone();
        let app = app_entity.read(cx);
        let mut panel = div()
            .id("voice-panel")
            .when_some(self.panel_focus.as_ref(), |d, focus| d.track_focus(focus))
            .role(gpui::Role::Dialog)
            .aria_label("Talk")
            .key_context("TalkPanel")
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
            .text_size(crate::ui::font(13.))
            .line_height(relative(1.4));
        if let Some(c) = &self.call {
            let name = app.snap.session(&c.key).map_or("All chats", |s| s.title.as_str());
            panel = panel.child(
                ui::focusable(div().id("call-target"), &t)
                    .role(gpui::Role::Button)
                    .aria_expanded(self.selecting)
                    .aria_label(format!("Choose chat, {name}"))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_color(t.ink)
                    .text_size(ui::font(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(ui::line(name.to_owned()))
                    .child("⌄")
                    .on_click(cx.listener(|v, _: &ClickEvent, _, cx| {
                        v.cancel_count(cx);
                        v.selecting = !v.selecting;
                        cx.notify();
                    })),
            );
            if self.selecting {
                let mut list = div()
                    .id("call-chats")
                    .role(gpui::Role::ListBox)
                    .aria_label("Chat to talk to")
                    .max_h(px(180.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col();
                let chats = app
                    .snap
                    .sessions()
                    .into_iter()
                    .map(|s| (s.key.clone(), format!("{} · {}", s.title, s.machine_label)));
                let rows = std::iter::once((String::new(), "All chats".to_owned())).chain(chats);
                for (index, (key, title)) in rows.enumerate() {
                    list = list.child(
                        ui::line_btn(&t, ("call-pick", index), 32.)
                            .role(gpui::Role::ListBoxOption)
                            .aria_selected(key == c.key)
                            .flex_none()
                            .aria_label(title.clone())
                            .child(ui::line(title))
                            .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                                v.selecting = false;
                                if let Some(call) = v.call.as_mut()
                                    && key != call.key
                                {
                                    if call.polling && call.key.is_empty()
                                        || call.proposal.is_some()
                                        || call.pending_focus.is_some()
                                        || !call.mind.words.is_empty()
                                        || call.sending
                                        || call.pending.is_some()
                                    {
                                        v.note = "Finish this turn before changing chats.".into();
                                    } else {
                                        call.cut(&mut v.audio);
                                        if call.move_to(key.clone()) {
                                            v.board_retry = true;
                                            v.note.clear();
                                        } else {
                                            v.note = "Check the saved words in that chat.".into();
                                        }
                                    }
                                }
                                cx.notify();
                            })),
                    );
                }
                panel = panel.child(list);
            }
            let line = if c.speaking.is_empty() { &c.previous } else { &c.speaking };
            if !c.feed.transcript.is_empty() || !line.is_empty() || c.pending.is_some() || !c.mind.words.is_empty() {
                let mut text =
                    div().id("call-words").max_h(px(152.)).overflow_y_scroll().track_scroll(&self.text_scroll);
                for ((_, id), body) in &c.feed.transcript {
                    text = text.child(ui::wrap(body.clone()).text_color(if id.starts_with("user:") {
                        t.ink2
                    } else {
                        t.ink
                    }));
                }
                if !line.is_empty() && (c.key.is_empty() || c.feed.transcript.is_empty() || c.question) {
                    text = text
                        .child(ui::spoken("voice-line", line.clone()))
                        .child(ui::wrap(line.clone()).text_color(t.ink));
                }
                if let Some(pending) = &c.pending
                    && (pending.wire.is_none() || c.feed.expect.is_some())
                {
                    let body = pending.wire.as_deref().or_else(|| pending.prep["text"].as_str()).unwrap_or_default();
                    text = text.child(ui::wrap(body.to_owned()));
                }
                if !c.mind.words.is_empty() {
                    text = text.child(ui::wrap(c.mind.words.clone()).text_color(t.ink));
                }
                panel = panel.child(text);
            }
            if let Some(count) = &c.count {
                let seconds =
                    count.deadline.map_or(3., |at| (at - c.clock.elapsed().as_secs_f64()).ceil().clamp(1., 3.));
                let in_panel =
                    self.panel_focus.as_ref().is_some_and(|f| f.is_focused(window) || f.contains_focused(window, cx));
                if focus_count_once(&count.focus_once, in_panel) {
                    window.focus(&count.focus, cx);
                }
                panel = panel.child(
                    div()
                        .id("call-count")
                        .track_focus(&count.focus)
                        .role(gpui::Role::Button)
                        .aria_label(format!("{}. {}. {seconds}. Cancel", count.title, count.detail))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_none()
                                .size(ui::font(48.))
                                .rounded_full()
                                .border_2()
                                .border_color(t.accent)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(ui::font(22.))
                                .text_color(t.ink)
                                .child(seconds.to_string()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(ui::wrap(count.title.clone()).text_color(t.ink))
                                .child(ui::wrap(count.detail.clone())),
                        )
                        .on_key_down(cx.listener(|v, event: &gpui::KeyDownEvent, _, cx| {
                            if event.keystroke.key == "escape" {
                                cx.stop_propagation();
                                v.cancel_count(cx);
                            }
                        }))
                        .on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.cancel_count(cx))),
                );
            } else if !c.ask.is_empty() && c.choices.iter().any(|(_, say)| say != "yes" && say != "no") {
                for (label, say) in &c.choices {
                    if say != "cancel" {
                        panel = panel.child(ui::wrap(label.clone()));
                    }
                }
            }
            if !self.note.is_empty() {
                panel = panel.child(ui::wrap(self.note.clone()));
            }
            if let Some(id) = unresolved_send(c.pending.as_ref(), c.failed, c.sending) {
                let id = id.to_owned();
                panel = panel
                    .child(ui::wrap("This message may have arrived. Check the chat before clearing the saved copy."))
                    .child(
                        ui::line_btn(&t, "voice-clear-copy", 36.)
                            .aria_label("Clear saved copy")
                            .child("Clear saved copy")
                            .on_click(cx.listener(move |v, _: &ClickEvent, _, cx| {
                                let Some(call) = &mut v.call else { return };
                                if unresolved_send(call.pending.as_ref(), call.failed, call.sending)
                                    != Some(id.as_str())
                                {
                                    return;
                                }
                                call.pending = None;
                                call.failed = false;
                                call.feed.expect = None;
                                call.mind.suppressed = !call.mind.words.is_empty();
                                call.mind.waiting = false;
                                call.save();
                                v.note = review_note(&call.mind).into();
                                cx.notify();
                            })),
                    );
            }
            let mute = if c.mind.muted { "Unmute" } else { "Mute" };
            panel = panel.child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(
                        ui::line_btn(&t, "voice-mute", 40.)
                            .flex_1()
                            .role(gpui::Role::Switch)
                            .aria_toggled(if c.mind.muted { gpui::Toggled::True } else { gpui::Toggled::False })
                            .aria_label("Mute microphone")
                            .child(mute)
                            .on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.mute(cx))),
                    )
                    .child(
                        ui::line_btn(&t, "voice-close", 40.)
                            .flex_1()
                            .aria_label("End")
                            .child("End")
                            .text_color(t.bad)
                            .on_click(cx.listener(|v, _: &ClickEvent, _, cx| v.close(cx))),
                    ),
            );
            return div().absolute().left(px(12.)).top(px(54.)).bottom(px(42.)).max_w_full().child(panel);
        }
        if !self.note.is_empty() {
            panel = panel.child(ui::wrap(self.note.clone()));
        }
        if self.note != "Opening voice…" {
            panel = panel.child(
                ui::line_btn(&t, "voice-talk", 36.)
                    .aria_label("Resume")
                    .child("Resume")
                    .on_click(cx.listener(|s, _: &ClickEvent, _, cx| s.toggle(cx))),
            );
        }
        panel = panel.child(
            ui::line_btn(&t, "voice-close", 36.)
                .aria_label("End")
                .child("End")
                .on_click(cx.listener(|s, _: &ClickEvent, _, cx| s.close(cx))),
        );
        div().absolute().left(px(12.)).top(px(54.)).bottom(px(42.)).max_w_full().child(panel)
    }
}
