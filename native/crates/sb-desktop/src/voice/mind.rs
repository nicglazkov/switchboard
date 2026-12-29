//! No audio or UI here. Time is seconds since the start of the conversation.
use sb_core::talk::{ApiTranscript, new_id};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;

pub fn normalized(s: &str) -> String {
    s.to_lowercase()
        .replace('’', "'")
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn stops_work(phrase: &str) -> bool {
    matches!(
        phrase,
        "stop"
            | "stop working"
            | "cancel that"
            | "please stop"
            | "stop please"
            | "stop working please"
            | "please stop working"
    )
}

pub fn holds_floor(mut phrase: &str) -> bool {
    while let Some(("uh" | "um" | "please" | "hey" | "well", rest)) = phrase.split_once(' ') {
        phrase = rest;
    }
    matches!(
        phrase,
        "hold on"
            | "hold on please"
            | "hold on a second"
            | "hang on"
            | "give me a sec"
            | "just a sec"
            | "wait a minute"
            | "wait"
            | "one second"
            | "give me a second"
            | "just a second"
            | "one moment"
            | "wait a second"
            | "give me a moment"
    )
}

pub fn safe(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty()
        && !s.starts_with(['!', '/'])
        && !s.chars().any(char::is_control)
        && !matches!(normalized(s).as_str(), "exit" | "quit" | "logout" | "bye")
        && s.chars().count() <= 400_000
}

fn delay(s: &str, duration: f64) -> f64 {
    let tail = normalized(&tail(s, 120));
    let trailing_off = s.ends_with([',', '…']) || s.ends_with("...");
    if duration < 8. && s.len() <= 96 && !trailing_off {
        let request = super::board_request_phrase(s);
        if super::repeats_reply(&request)
            || super::board_status(&request)
            || matches!(
                tail.as_str(),
                "the first one"
                    | "the second one"
                    | "the third one"
                    | "the fourth one"
                    | "the fifth one"
                    | "the other one"
                    | "what are you working on"
                    | "what's up"
                    | "what did i ask for"
                    | "can you hear me"
                    | "are you listening"
            )
        {
            return 0.3;
        }
    }
    if holds_floor(&tail) {
        return 0.3;
    }
    let last = tail.split_whitespace().next_back().unwrap_or("");
    let complete = s.ends_with(['.', '!', '?', '。', '？', '！']);
    if tail == "well"
        || [
            "let me think",
            "i'm thinking",
            "i think",
            "i was thinking",
            "what i mean is",
            "give me a second",
            "i mean",
            "i meant",
            "make that",
            "wait while i think",
            "i guess",
            "i need",
            "i want",
            "i wonder",
            "maybe",
            "actually",
            "hmm",
        ]
        .iter()
        .any(|phrase| tail == *phrase || tail.ends_with(&format!(" {phrase}")))
        || ["check on", "work on", "based on"].iter().any(|end| tail.ends_with(end))
        || matches!(
            last,
            "of" | "from"
                | "at"
                | "in"
                | "into"
                | "between"
                | "through"
                | "without"
                | "whether"
                | "while"
                | "until"
                | "unless"
                | "than"
                | "also"
                | "is"
                | "are"
                | "was"
                | "were"
                | "could"
                | "would"
                | "should"
                | "i"
                | "we"
                | "they"
                | "he"
                | "she"
                | "by"
                | "er"
                | "erm"
                | "its"
                | "our"
                | "their"
                | "these"
                | "those"
                | "some"
                | "every"
        )
        || trailing_off
        || (!complete && matches!(last, "like" | "that") && tail != "cancel that")
        || matches!(
            last,
            "and"
                | "so"
                | "because"
                | "um"
                | "uh"
                | "or"
                | "but"
                | "then"
                | "the"
                | "a"
                | "an"
                | "to"
                | "if"
                | "when"
                | "for"
                | "with"
                | "my"
                | "your"
                | "about"
                | "one"
                | "two"
                | "three"
                | "first"
                | "second"
                | "third"
        )
        || (!complete && !last.is_empty() && last.chars().all(char::is_numeric))
        || (s.ends_with(['?', '？'])
            && matches!(
                last,
                "is" | "are"
                    | "can"
                    | "could"
                    | "would"
                    | "should"
                    | "was"
                    | "were"
                    | "do"
                    | "did"
                    | "does"
                    | "of"
                    | "from"
                    | "at"
                    | "in"
                    | "on"
                    | "i"
                    | "we"
                    | "you"
                    | "they"
                    | "without"
                    | "whether"
                    | "while"
                    | "before"
                    | "after"
                    | "until"
                    | "unless"
                    | "which"
                    | "whose"
                    | "between"
                    | "into"
                    | "through"
                    | "instead"
                    | "than"
                    | "also"
            ))
    {
        if duration >= 12. { 2.5 } else { 2.0 }
    } else if duration >= 12. {
        1.2
    } else if s.ends_with(['?', '？'])
        || matches!(
            tail.as_str(),
            "what's running"
                | "what is running"
                | "who needs me"
                | "what needs me"
                | "which computers are online"
                | "what finished"
                | "what's finished"
        )
    {
        if duration < 4. { 0.45 } else { 0.65 }
    } else if complete && !stops_work(&tail) {
        if duration < 4. { 0.45 } else { 0.75 }
    } else if stops_work(&tail)
        || matches!(
            tail.as_str(),
            "yes"
                | "go"
                | "go ahead"
                | "go for it"
                | "no"
                | "sure"
                | "cancel"
                | "okay"
                | "yeah"
                | "yep"
                | "absolutely"
                | "thanks"
                | "thank you"
                | "go back"
                | "goodbye"
                | "hang up"
                | "end call"
                | "all chats"
                | "never mind"
        )
    {
        0.3
    } else {
        0.9
    }
}

// Bound the search as well as the cut. A later matching word cannot absorb a correction.
pub(super) fn echo_prefix(text: &str, sample: &str, limit: usize) -> usize {
    let spoken: Vec<_> = sample.split_whitespace().collect();
    let keys: Vec<_> = text.split_whitespace().take(limit + 1).map(normalized).collect();
    let mut best = 0;
    for (start, word) in spoken.iter().enumerate() {
        if keys.first().is_none_or(|key| key.as_str() != *word) {
            continue;
        }
        let (mut at, mut hits, mut missed, mut end) = (start, 0, 0, 0);
        for (n, key) in keys.iter().take(limit).enumerate() {
            let near = &spoken[at..spoken.len().min(at + 5)];
            if let Some(i) = near.iter().position(|word| {
                *word == key.as_str() || (n + 1 == keys.len() && key.len() > 1 && word.starts_with(key))
            }) {
                at += i + 1;
                hits += 1;
                missed = 0;
                end = n + 1;
            } else {
                missed += 1;
                if missed > 2 || matches!(key.as_str(), "no" | "not" | "never" | "dont") || key.ends_with("n't") {
                    break;
                }
            }
        }
        if hits * 3 >= end * 2 && (hits > 1 || end == keys.len()) {
            best = best.max(end);
        }
    }
    best
}

#[derive(Default)]
pub struct Mind {
    pub words: String,
    pub locked: bool,
    pub muted: bool,
    pub heard: String,
    pub cut: Option<String>,
    pub waiting: bool,
    pub more: bool,
    pub suppressed: bool,
    pub echo: String,
    pub until: f64,
    raw_words: usize,
    echo_limit: Option<usize>,
    ignored: String,
    ignored_noise: bool,
    committed: String,
    began: f64,
    changed: f64,
    revised: f64,
    sound: Option<f64>,
    release: bool,
    manual_end: Option<f64>,
}

pub fn tail(s: &str, n: usize) -> String {
    s.chars().rev().take(n).collect::<Vec<_>>().into_iter().rev().collect()
}

impl Mind {
    pub fn interrupted(&mut self, played: &str, progress: bool) {
        if !progress {
            self.cut = Some(tail(&format!("{}{}", self.heard, played), 2000));
        } else if !self.heard.is_empty() {
            self.cut = Some(tail(&self.heard, 2000));
        }
    }

    pub fn begin_overlap(&mut self) {
        self.echo_limit = Some(self.raw_words + 3);
    }

    pub fn activity(&mut self, now: f64) {
        if self.sound.is_none() && self.words.is_empty() {
            self.began = now;
        }
        self.sound = Some(now);
        if !self.words.is_empty() {
            self.changed = self.changed.max(now);
        }
    }

    pub fn cut_between_sentences(&mut self) {
        if self.cut.is_none() && !self.heard.is_empty() {
            self.cut = Some(tail(self.heard.trim_end(), 2000));
        }
    }

    pub fn recognize_in_reply(
        &mut self,
        input: &str,
        now: f64,
        speaking: &str,
        played: Option<&str>,
        continuing: bool,
    ) -> bool {
        if speaking.is_empty() {
            let gap = continuing && self.words.is_empty() && !self.suppressed && !self.heard.is_empty();
            let accepted = self.recognize(input, now, None);
            if accepted && gap {
                self.cut_between_sentences();
            }
            return accepted;
        }
        // The marker arrives at the start of a word. Its sound can already be in the mic,
        // but only the completed prefix belongs in the interruption record.
        let Some(prefix) = played else { return self.recognize(input, now, Some("")) };
        let current = speaking.strip_prefix(prefix).unwrap_or_default().trim_start();
        let word = current.split_whitespace().take(3).collect::<Vec<_>>().join(" ");
        self.recognize(input, now, Some(&format!("{} {word}", tail(prefix, 120))))
    }

    pub fn recognize(&mut self, input: &str, now: f64, playback: Option<&str>) -> bool {
        self.recognize_turn(input, now, playback, false)
    }

    pub fn recognize_turn(&mut self, input: &str, now: f64, playback: Option<&str>, answering: bool) -> bool {
        if self.muted {
            return false;
        }
        let mut text = input.trim().to_owned();
        self.raw_words = text.split_whitespace().count();
        let phrase = normalized(&text);
        if phrase.is_empty() {
            return false;
        }
        let answer = answering
            && playback.is_none()
            && matches!(
                phrase.as_str(),
                "mmhm"
                    | "mmhmm"
                    | "mm hm"
                    | "mm hmm"
                    | "mhm"
                    | "uh huh"
                    | "yes"
                    | "sure"
                    | "yeah"
                    | "right"
                    | "okay"
                    | "start it"
                    | "send it"
                    | "open it"
                    | "wake it"
            );
        if self.words.is_empty()
            && !answer
            && text.len() <= 24
            && (matches!(
                phrase.as_str(),
                "mm" | "mmm"
                    | "mmh"
                    | "mmhm"
                    | "mmhmm"
                    | "mm hm"
                    | "mm hmm"
                    | "mhm"
                    | "uh huh"
                    | "uh huhh"
                    | "mm hum"
                    | "mmhmmm"
                    | "m hmm"
                    | "hm"
                    | "hmm"
                    | "ha"
                    | "ha ha"
                    | "haha"
                    | "hahaha"
            ) || matches!(
                text.to_ascii_lowercase().as_str(),
                "[cough]"
                    | "[coughing]"
                    | "[noise]"
                    | "[music]"
                    | "[tv]"
                    | "[television]"
                    | "[background speech]"
                    | "(cough)"
                    | "(coughing)"
                    | "[clears throat]"
                    | "[laughing]"
                    | "[laughter]"
            ))
        {
            self.ignored = phrase;
            self.ignored_noise = true;
            return false;
        }
        let command = stops_work(&phrase) || holds_floor(&phrase);
        if !answer && !command && (playback.is_some() || now < self.until) {
            let recent = if now < self.until { self.echo.as_str() } else { "" };
            let sample = normalized(&format!("{} {}", recent, tail(playback.unwrap_or_default(), 120)));
            // A quick answer after the reader finishes is speech unless the reader actually said it.
            let assent = matches!(
                phrase.as_str(),
                "mm hm"
                    | "mm hmm"
                    | "mhm"
                    | "yeah"
                    | "yep"
                    | "right"
                    | "okay"
                    | "ok"
                    | "sure"
                    | "i see"
                    | "got it"
                    | "cool"
            );
            let skip = echo_prefix(&text, &sample, self.echo_limit.unwrap_or(3));
            if (playback.is_some() && assent) || skip == text.split_whitespace().count() {
                self.ignored = phrase;
                self.ignored_noise = assent;
                return false;
            }
            if skip > 0 {
                self.ignored = normalized(&text.split_whitespace().take(skip).collect::<Vec<_>>().join(" "));
                self.ignored_noise = false;
            }
        }
        if !answer && !command && !self.ignored.is_empty() {
            if phrase == self.ignored {
                return false;
            }
            let negated = self
                .ignored
                .split_whitespace()
                .any(|word| matches!(word, "no" | "not" | "never" | "dont") || word.ends_with("n't"));
            if !negated && phrase.starts_with(&format!("{} ", self.ignored)) {
                let rest = phrase.strip_prefix(&self.ignored).unwrap_or_default().trim();
                let control = stops_work(rest) || holds_floor(rest);
                let laughter =
                    matches!(self.ignored.as_str(), "ha" | "ha ha" | "haha" | "hahaha" | "laughing" | "laughter");
                if (self.ignored_noise && control) || (!control && (!laughter || text.starts_with('['))) {
                    let mut inside = false;
                    let skip = self.ignored.split_whitespace().count();
                    let start = text
                        .char_indices()
                        .filter_map(|(i, c)| {
                            let word = c.is_alphanumeric() || matches!(c, '\'' | '’');
                            let begins = !inside && word;
                            inside = word;
                            begins.then_some(i)
                        })
                        .nth(skip);
                    if let Some(i) = start {
                        text = text[i..].to_owned();
                    }
                }
            }
        }
        if self.waiting {
            self.more = true;
            self.waiting = false;
        }
        self.suppressed = true;
        if self.words.is_empty() && self.sound.is_none() {
            self.began = now;
        }
        let words = format!("{} {}", self.committed, text).trim().to_owned();
        if words != self.words {
            self.revised = now;
            self.changed = self.sound.unwrap_or(now);
            self.words = words;
        }
        // "Let me talk" can grow into "let me talk to Launch".
        if self.dictating() {
            self.locked = true;
        } else if normalized(&self.words.chars().take(32).collect::<String>()).starts_with("let me talk to ") {
            self.locked = false;
        }
        let key = normalized(&tail(&self.words, 100));
        let ends = |phrase: &str| key == phrase || key.strip_suffix(phrase).is_some_and(|s| s.ends_with(' '));
        self.release = self.locked && !ends("wait until i'm done") && (ends("i'm done") || ends("okay go ahead"));
        true
    }

    pub fn dictating(&self) -> bool {
        let key = normalized(&self.words.chars().take(100).collect::<String>());
        !key.starts_with("let me talk to ")
            && ["take your time", "wait until i'm done", "let me talk", "wait until i ask"]
                .iter()
                .any(|s| key == *s || key.strip_prefix(*s).is_some_and(|rest| rest.starts_with(' ')))
    }

    pub fn seal(&mut self) {
        self.committed.clone_from(&self.words);
        self.raw_words = 0;
        self.echo_limit = None;
        self.ignored.clear();
    }

    pub fn hold(&mut self) {
        self.locked = !self.words.is_empty();
        self.release = false;
        self.manual_end = None;
    }

    pub fn released(&mut self, now: f64) {
        self.manual_end = Some(now);
    }

    pub fn settled(&self, now: f64) -> bool {
        now - self.revised >= 0.25 && now - self.changed >= delay(&self.words, self.changed - self.began)
    }

    pub fn due(&self, now: f64) -> bool {
        !self.muted
            && !self.words.is_empty()
            && now - self.revised >= 0.25
            && if self.locked {
                self.release && now - self.changed >= 0.8
            } else if let Some(at) = self.manual_end {
                now - at.max(self.changed) >= 0.12
            } else {
                self.settled(now)
            }
    }

    /// A later recognition can arrive while the board is answering.
    pub fn finish_board_words(&mut self, sent: &str) {
        if self.words == sent {
            self.clear();
            self.suppressed = false;
        } else {
            for words in [&mut self.words, &mut self.committed] {
                if let Some(rest) = words.strip_prefix(sent) {
                    *words = rest.trim_start().to_owned();
                }
            }
        }
    }

    pub fn clear(&mut self) {
        self.sound = None;
        self.words.clear();
        self.committed.clear();
        self.raw_words = 0;
        self.echo_limit = None;
        self.ignored.clear();
        self.release = false;
        self.locked = false;
        self.manual_end = None;
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Draft {
    pub prep: Value,
    pub prep_id: String,
    pub send_id: String,
    pub wire: Option<String>,
    pub job: Option<String>,
    pub at: u64,
    pub uncertain: bool,
    pub wake: bool,
}

impl Draft {
    pub fn new(key: &str, lease: &str, mind: &Mind, at: u64) -> Self {
        let (machine, sid) = key.split_once(':').unwrap_or_default();
        let prep = json!({"machine":machine,"sid":sid,"id":lease,"op":"next","message_id":new_id(),
            "text":mind.words,"cut":mind.cut.is_some(),"heard":mind.cut.as_deref().unwrap_or(""),"more":mind.more});
        Self { prep, prep_id: new_id(), send_id: new_id(), wire: None, job: None, at, uncertain: false, wake: true }
    }

    pub fn body(&self) -> (Value, String) {
        match &self.wire {
            None => (self.prep.clone(), self.prep_id.clone()),
            Some(text) => (
                json!({"machine":self.prep["machine"],"sid":self.prep["sid"],
                "id":self.prep["message_id"],"text":text,"voice":true,"wake":self.wake,"when":"idle"}),
                self.send_id.clone(),
            ),
        }
    }

    pub fn belongs_to(&self, key: &str) -> bool {
        key.split_once(':').is_some_and(|(machine, sid)| self.prep["machine"] == machine && self.prep["sid"] == sid)
    }

    pub fn fresh(&self, now: u64) -> bool {
        // The durable request receipt expires after 900 seconds. Job history can be pruned.
        now >= self.at && now - self.at < 14 * 60
    }
}

#[derive(Default)]
pub struct Feed {
    pub after: Option<u64>,
    pub expect: Option<String>,
    pub expect_id: Option<String>,
    pub working: bool,
    pub idle: bool,
    // Preserve original prose and user text separately from the speech filter.
    pub transcript: Vec<((u64, String), String)>,
    seen: HashMap<(u64, String), String>,
    pending: Option<String>,
    mentioned: bool,
}

impl Feed {
    pub fn read(&mut self, page: ApiTranscript, discard: bool) -> Vec<String> {
        let initial = self.after.is_none();
        let mut baseline = initial || page.reset;
        let last_user = page.items.iter().rposition(|item| item.k == "user");
        if baseline {
            self.seen.clear();
            self.transcript.clear();
            self.pending = None;
        }
        self.after = Some(page.end);
        self.idle = page.working == Some(false);
        self.working = page.working.unwrap_or(self.working);
        let mut out = Vec::new();
        for (idx, item) in page.items.into_iter().enumerate() {
            let raw = item.text.unwrap_or_default();
            let offset =
                item.o.unwrap_or_else(|| if item.id.is_some() { 0 } else { page.start.saturating_add(idx as u64) });
            let key = (offset, format!("{}:{}", item.k, item.id.unwrap_or_default()));
            if matches!(item.k.as_str(), "user" | "text") {
                let mut display = raw.clone();
                if item.k == "user"
                    && let Some(paste) = item.paste.as_ref().filter(|p| !p.is_empty() && **p != raw)
                {
                    if !display.is_empty() {
                        display.push_str("\n\n");
                    }
                    display.push_str(paste);
                }
                if let Some((_, line)) = self.transcript.iter_mut().find(|(id, _)| id == &key) {
                    *line = display;
                } else if !display.is_empty() {
                    self.transcript.push((key.clone(), display));
                    if self.transcript.len() > 40 {
                        self.transcript.remove(0);
                    }
                }
            }
            let old = self.seen.insert(key, raw.clone());
            if old.as_ref() == Some(&raw) {
                continue;
            }
            if item.k == "user" {
                out.clear();
                self.pending = None;
                self.mentioned = false;
                let current = self.expect_id.is_some() && self.expect_id == item.request_id;
                let matches = (self.expect_id.is_none() || item.request_id.as_deref().unwrap_or_default().is_empty())
                    && self.expect.as_ref().is_some_and(|w| w == &raw || Some(w) == item.paste.as_ref());
                // A fast answer can arrive with the first page. Later resets need a receipt.
                if self.expect.is_some() && (current || (matches && (!baseline || (initial && last_user == Some(idx)))))
                {
                    baseline = false;
                    self.expect = None;
                    self.expect_id = None;
                }
                continue;
            }
            if baseline || discard || self.expect.is_some() {
                continue;
            }
            if item.k != "text" {
                if old.is_none() {
                    self.flush(&mut out, true);
                }
                continue;
            }
            let Some(suffix) = raw.strip_prefix(old.as_deref().unwrap_or("")) else {
                self.pending = None;
                continue;
            };
            if old.is_none() {
                self.flush(&mut out, true);
            }
            self.pending.get_or_insert_with(String::new).push_str(suffix);
            self.flush(&mut out, !self.working);
        }
        if discard || self.expect.is_some() {
            self.pending = None;
        }
        if !self.working {
            self.flush(&mut out, true);
        }
        out
    }

    fn flush(&mut self, out: &mut Vec<String>, end: bool) {
        let Some(text) = self.pending.take() else { return };
        let mut fence: Option<&str> = None;
        let mut used = 0;
        let mut pos = 0;
        for line in text.split_inclusive('\n') {
            pos += line.len();
            let trimmed = line.trim();
            if let Some(marker) = fence {
                if (end || line.ends_with('\n'))
                    && trimmed.starts_with(marker)
                    && trimmed.bytes().all(|b| b == marker.as_bytes()[0])
                {
                    fence = None;
                    used = pos;
                }
                continue;
            }
            if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                let len = trimmed.bytes().take_while(|b| *b == trimmed.as_bytes()[0]).count();
                fence = Some(&trimmed[..len]);
                continue;
            }
            let mut part = line;
            if !end && !line.ends_with('\n') {
                let Some((i, c)) = line.char_indices().rev().find(|(i, c)| {
                    ".!?。？！".contains(*c) && line[*i + c.len_utf8()..].chars().next().is_none_or(char::is_whitespace)
                }) else {
                    break;
                };
                part = &line[..i + c.len_utf8()];
                if part.matches('`').count() % 2 != 0 || part.contains('[') {
                    break;
                }
            }
            let low = trimmed.to_lowercase();
            let skip = line.starts_with("    ")
                || line.starts_with('\t')
                || line.contains('|')
                || [
                    "git ",
                    "sudo ",
                    "npm ",
                    "pip ",
                    "curl ",
                    "brew ",
                    "python ",
                    "python3 ",
                    "swift ",
                    "cargo ",
                    "rm ",
                    "func ",
                    "let ",
                    "var ",
                    "const ",
                    "import ",
                    "def ",
                    "class ",
                    "export ",
                    "docker ",
                    "xcodebuild ",
                    "$ ",
                ]
                .iter()
                .any(|p| low.starts_with(*p))
                || ["token", "secret", "password", "passphrase", "api key", "bearer"].iter().any(|p| low.contains(*p));
            if !end && !line.ends_with('\n') && skip {
                break;
            }
            if skip && part.len() < line.len() {
                break;
            }
            used = pos - line.len() + part.len();
            if skip {
                continue;
            }
            let mut sentence = String::new();
            let mut prose = part.to_string();
            while let Some(start) = prose.find("](") {
                let Some(end) = prose[start..].find(')') else {
                    prose.truncate(start);
                    break;
                };
                prose.replace_range(start..=start + end, "");
            }
            let prose = prose.replace("![", "").replace('[', "");
            for section in prose.split('`').step_by(2) {
                for word in section.split_whitespace() {
                    if word.contains(['/', '\\', '|'])
                        || word.contains("](")
                        || word
                            .split_once('.')
                            .is_some_and(|(_, rest)| rest.chars().take_while(|c| c.is_alphabetic()).count() >= 2)
                    {
                        continue;
                    }
                    let word = word.trim_start_matches(['#', '>', '-']).replace(['*', '_', '~'], "");
                    if !word.chars().any(char::is_alphanumeric) {
                        continue;
                    }
                    if !sentence.is_empty() {
                        sentence.push(' ');
                    }
                    sentence.push_str(&word);
                    if word.ends_with(['.', '!', '?', '。', '？', '！']) || sentence.len() >= 300 {
                        out.push(std::mem::take(&mut sentence));
                    }
                }
            }
            if !sentence.is_empty() {
                out.push(sentence);
            }
        }
        self.mentioned |= !out.is_empty();
        if end && !self.mentioned && !text.trim().is_empty() {
            out.push("The details are in the chat.".into());
            self.mentioned = true;
        }
        if !end && used < text.len() {
            self.pending = Some(text[used..].to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn page(entries: Value, working: bool) -> ApiTranscript {
        serde_json::from_value(json!({"items":entries,"working":working})).unwrap()
    }

    #[test]
    fn the_call_keeps_the_actual_chat_even_when_speech_is_filtered() {
        let mut feed = Feed::default();
        feed.read(
            page(json!([{"k":"user","id":"u","text":"Check."},{"k":"text","id":"a","text":"Working"}]), true),
            false,
        );
        feed.read(
            page(
                json!([{"k":"text","id":"a","text":"Working on `main`."},{"k":"user","id":"v","text":"Check."}]),
                false,
            ),
            true,
        );
        assert_eq!(
            feed.transcript.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>(),
            ["Check.", "Working on `main`.", "Check."]
        );
        let mut m = Mind::default();
        m.recognize("Let me talk", 0., None);
        m.recognize("Let me talk to Launch.", 1., None);
        assert!(m.due(2.));
    }

    #[test]
    fn pauses_follow_the_words_and_long_turns() {
        for (text, seconds, expected) in [
            ("Check this", 1., 0.9),
            ("Can we move it to another chat instead?", 1., 2.0),
            ("Who is working on?", 1., 2.0),
            ("Thanks", 1., 0.3),
            ("Go back", 1., 0.3),
            ("Never mind", 1., 0.3),
            ("Ready?", 0., 0.45),
            ("Ready?", 5., 0.65),
            ("Done.", 1., 0.45),
            ("Done.", 5., 0.75),
            ("and also check on", 2., 2.),
            ("Go for it", 0., 0.3),
            ("Absolutely", 0., 0.3),
            ("What was that", 1., 0.3),
            ("Who needs me?", 1., 0.3),
            ("What’s going on", 1., 0.3),
            ("Um, what’s going on?", 1., 0.3),
            ("What are we working on", 1., 0.3),
            ("What did I ask for?", 1., 0.3),
            ("What’s going on with", 1., 2.0),
            ("What did I ask for…", 1., 2.0),
            ("Can you hear me,", 1., 2.0),
            ("What’s going on...", 1., 2.0),
            ("The second one", 1., 0.3),
            ("Maybe", 8., 2.0),
            ("Make that", 1., 2.0),
            ("I meant", 1., 2.0),
            ("Wait while I think", 1., 2.0),
            ("First fix the tests and", 4., 2.0),
            ("Use red, no, I mean", 2., 2.0),
            ("Hold on", 1., 0.3),
            ("Cancel that", 1., 0.3),
            ("I want", 1., 2.0),
            ("so", 0., 2.0),
            ("First", 0., 2.0),
            ("Item 3", 0., 2.0),
            ("Ready?", 65., 1.2),
            ("and", 75., 2.5),
        ] {
            assert_eq!(delay(text, seconds), expected);
        }
        for s in ["", "/clear", "!run", "exit", "hello\rthere"] {
            assert!(!safe(s));
        }
        assert!(safe("Can we stop here?"));
    }

    #[test]
    fn a_pause_after_wait_until_i_ask_keeps_the_microphone_turn_open() {
        let mut m = Mind::default();
        m.recognize("Wait until I ask", 0., None);
        assert!(!m.due(10.));
        m.recognize("Wait until I ask. First part. I'm done.", 11., None);
        assert!(m.due(12.));
    }

    #[test]
    fn long_turn_survives_request_boundaries_and_mute() {
        let mut m = Mind::default();
        m.recognize("Wait until I ask you to respond", 0., None);
        m.seal();
        for n in 1..=24 {
            m.recognize(&format!("Part {n}"), n as f64 * 50., None);
            m.seal();
            assert!(!m.due(n as f64 * 50. + 4.));
        }
        m.muted = true;
        assert!(!m.recognize("I'm done", 1201., None));
        m.muted = false;
        assert!(m.words.ends_with("Part 23 Part 24"));
        m.recognize("I'm done", 1202., None);
        assert!(m.due(1203.));
        m.clear();
        assert!(!m.due(1300.));
    }

    #[test]
    fn ten_minute_story_survives_a_device_pause() {
        let mut m = Mind::default();
        m.recognize("Take your time. First part.", 0., None);
        m.seal();
        m.hold();
        assert!(!m.due(600.));
        m.recognize("Last part. I'm done.", 610., None);
        assert!(m.due(611.));
        assert_eq!(m.words, "Take your time. First part. Last part. I'm done.");
    }

    #[test]
    fn release_waits_for_a_final_revision_and_mute_locks_it() {
        let mut m = Mind::default();
        m.recognize("Draft", 1., None);
        m.released(2.);
        m.recognize("Draft this", 2.3, None);
        assert!(!m.due(2.41));
        assert!(!m.due(2.43));
        assert!(m.due(2.56));
        m.hold();
        assert!(!m.due(20.));
    }

    #[test]
    fn new_audio_extends_the_pause_while_recognition_catches_up() {
        let mut m = Mind::default();
        m.recognize("First thought.", 1., None);
        m.activity(1.7);
        assert!(!m.due(1.95));
        m.recognize("First thought!", 2., None);
        assert!(!m.due(2.16));
        assert!(m.due(2.26));
        assert!(m.due(2.6));
        m.clear();
        m.echo = "cancel that".into();
        m.until = 3.;
        assert!(m.recognize("cancel that", 4., Some("New reply")));
    }

    #[test]
    fn walking_interruptions_leave_the_follow_up_intact() {
        for pause in [
            "Hold on a second",
            "Hang on",
            "Um, hang on?",
            "Give me a sec",
            "Just a sec",
            "Wait a minute",
            "Please hold on",
            "Uh, hold on",
            "Just a second",
            "Wait",
            "Give me a second",
            "One second",
            "One moment",
            "Uh, wait",
            "Um, wait",
            "Hold on",
            "Give me a moment",
            "Wait a second",
        ] {
            let mut m = Mind::default();
            assert!(!m.recognize("[noise]", 0., Some("It passed")));
            assert!(m.recognize(pause, 1., Some("It passed")));
            assert!(m.due(1.9));
            assert!(holds_floor(&normalized(&m.words)));
            assert!(!stops_work(&normalized(&m.words)));
            m.clear();
            assert!(m.recognize("Stop changing the theme.", 3., None));
            assert!(!stops_work(&normalized(&m.words)));
            assert!(!holds_floor(&normalized(&m.words)));
        }
    }

    #[test]
    fn echo_search_stops_before_the_correction() {
        let mut m = Mind::default();
        m.begin_overlap();
        assert!(m.recognize("It passed no, the other one", 1., Some("It passed the checks")));
        assert_eq!(m.words, "no, the other one");
        assert_eq!(echo_prefix("It missed the checks", "it passed the checks", 4), 4);
        m.clear();
        assert!(!m.recognize("One two", 2., Some("One two three four five six")));
        m.begin_overlap();
        assert!(m.recognize("One two three four five six", 2.2, Some("One two three four five six")));
        assert_eq!(m.words, "six");
    }

    #[test]
    fn negation_survives_an_echo_match() {
        assert_eq!(echo_prefix("I can't agree", "i agree", 3), 0);
        let mut m = Mind::default();
        assert!(!m.recognize("Don't", 1., Some("Don't")));
        assert!(m.recognize("Don't stop running tests", 1.1, None));
        assert_eq!(m.words, "Don't stop running tests");
    }

    #[test]
    fn only_a_standalone_stop_cancels_work() {
        let mut m = Mind::default();
        assert!(!m.recognize("Mm-hm", 1., None));
        assert!(m.recognize("Stop", 2., Some("Stop here")));
        assert!(stops_work(&normalized(&m.words)));
        assert!(m.recognize("Stop", 2.1, None));
        assert_eq!(m.words, "Stop");
        for phrase in ["Stop.", "Stop working, please", "STOP WORKING", "Cancel that"] {
            assert!(stops_work(&normalized(phrase)));
        }
        for phrase in ["Hold on", "Stop after this file", "Do not stop"] {
            assert!(!stops_work(&normalized(phrase)));
        }
    }

    #[test]
    fn current_word_is_echo_only_after_the_marker_and_is_not_in_the_cut() {
        let mut m = Mind::default();
        let line = "Working on it.";
        assert!(!m.recognize_in_reply("Working", 1., line, Some(""), true));
        assert!(!m.recognize_in_reply("Working on", 1.1, line, Some("Working "), true));
        assert!(!m.recognize_in_reply("it", 1.2, line, Some("Working "), true));
        assert!(m.recognize_in_reply("Working on it again", 1.3, line, Some("Working "), true));
        assert_eq!(m.words, "again");
        m.interrupted("Working ", false);
        assert_eq!(m.cut.as_deref(), Some("Working "));
        m.clear();
        assert!(m.recognize_in_reply("Working", 2., line, None, true));
    }

    #[test]
    fn an_interruption_between_sentences_includes_only_the_completed_reply() {
        let mut m = Mind { heard: "First. ".into(), ..Default::default() };
        assert!(!m.recognize_in_reply("Mm", 1., "", None, true));
        assert!(m.cut.is_none());
        assert!(m.recognize_in_reply("Which one?", 2., "", None, true));
        let draft = Draft::new("work:chat", &new_id(), &m, 2);
        assert_eq!(draft.prep["heard"], "First.");
        assert_eq!(draft.prep["cut"], true);
        let mut done = Mind { heard: "First. ".into(), ..Default::default() };
        assert!(done.recognize_in_reply("Which one?", 3., "", None, false));
        assert!(done.cut.is_none());
    }

    #[test]
    fn a_quick_answer_after_playback_is_kept_unless_it_is_echo() {
        for answer in ["Yeah", "Right", "Okay"] {
            let mut m = Mind { echo: "Would you like more?".into(), until: 3., ..Default::default() };
            assert!(m.recognize(answer, 2.5, None));
            assert_eq!(m.words, answer);
            m.clear();
            m.echo = answer.into();
            assert!(!m.recognize(answer, 2.6, None));
        }
    }

    #[test]
    fn short_assent_only_after_a_question() {
        for sound in ["Mm-hmm", "Mhm", "Uh huh"] {
            let mut m = Mind::default();
            assert!(!m.recognize(sound, 1., None));
            let mut m = Mind::default();
            assert!(m.recognize_turn(sound, 2., None, true));
            assert_eq!(m.words, sound);
            m.clear();
            m.muted = true;
            assert!(!m.recognize_turn(sound, 3., None, true));
        }
    }

    #[test]
    fn laughter_partial_can_grow_into_a_name() {
        let mut m = Mind::default();
        assert!(!m.recognize("Ha", 1., None));
        assert!(m.recognize("Ha Long Bay itinerary", 1.2, None));
        assert_eq!(m.words, "Ha Long Bay itinerary");
    }

    #[test]
    fn sure_after_a_finished_question_is_an_answer() {
        let mut m = Mind { echo: "Are you sure".into(), until: 2., ..Default::default() };
        assert!(m.recognize_turn("Sure", 1., None, true));
        assert_eq!(m.words, "Sure");
    }

    #[test]
    fn noise_does_not_cut_speech_or_hide_a_later_command() {
        for sound in ["[cough]", "[laughter]", "[television]", "Ha ha", "Mm", "Mm-hmm", "Mmhmm", "Uh huh"] {
            let mut m = Mind::default();
            assert!(!m.recognize(sound, 1., Some("Working on it.")));
            assert!(!m.suppressed);
            assert!(m.recognize(&format!("{sound} hold on"), 1.2, Some("Working on it.")));
            assert_eq!(m.words, "hold on");
        }
    }

    #[test]
    fn echo_never_turns_a_negative_into_a_command() {
        let mut m = Mind::default();
        assert!(!m.recognize("don't", 1., Some("don't")));
        assert!(m.recognize("don't stop", 2., Some("don't")));
        assert_eq!(m.words, "don't stop");
    }

    #[test]
    fn closing_between_sentences_keeps_an_earlier_interruption() {
        let mut m = Mind::default();
        m.cut_between_sentences();
        assert!(m.cut.is_none());
        m.heard = "First. ".into();
        m.cut_between_sentences();
        m.heard.push_str("Later. ");
        m.cut_between_sentences();
        assert_eq!(m.cut.as_deref(), Some("First."));
    }

    #[test]
    fn progress_and_unplayed_words_are_not_heard() {
        let mut m = Mind { heard: "First. ".into(), ..Default::default() };
        m.interrupted("Still", true);
        assert_eq!(m.cut.as_deref(), Some("First. "));
        m.interrupted("Second", false);
        assert_eq!(m.cut.as_deref(), Some("First. Second"));
    }

    #[test]
    fn absence_of_work_status_is_not_idle() {
        let mut feed = Feed::default();
        feed.read(page(json!([]), false), false);
        assert!(feed.idle);
        let mut unknown = page(json!([]), false);
        unknown.working = None;
        feed.read(unknown, false);
        assert!(!feed.idle);
    }

    #[test]
    fn repeating_the_hold_request_does_not_finish_a_story() {
        let mut m = Mind::default();
        m.recognize("Take your time", 1., None);
        m.seal();
        m.recognize("First point. Please wait until I’m done.", 2., None);
        assert!(!m.due(30.));
        m.seal();
        m.recognize("Now I’m done.", 31., None);
        assert!(m.due(32.));
    }

    #[test]
    fn a_board_reply_leaves_the_next_sentence_alone() {
        let mut m = Mind { words: "Show me the board".into(), ..Default::default() };
        m.seal();
        m.recognize("Open Garden", 10., None);
        m.finish_board_words("Show me the board");
        assert_eq!(m.words, "Open Garden");
        m.recognize("Open Garden please", 11., None);
        assert_eq!(m.words, "Open Garden please");
        m.finish_board_words("Open Garden please");
        assert!(m.words.is_empty());
    }

    #[test]
    fn a_breath_in_a_story_does_not_send_it() {
        let mut m = Mind::default();
        m.recognize("First", 1., None);
        m.recognize("First part.", 14., None);
        assert!(!m.due(15.1));
        assert!(m.due(15.3));
    }

    #[test]
    fn echo_does_not_interrupt_and_more_is_kept() {
        let mut m = Mind { waiting: true, ..Default::default() };
        assert!(!m.recognize("yeah", 0., Some("Here is the plan")));
        assert!(!m.recognize("the plan", 0.1, Some("Here is the plan")));
        assert!(m.recognize("the plan actually wait", 0.2, Some("Here is the plan")));
        assert_eq!(m.words, "actually wait");
        assert!(m.more && m.suppressed);
    }

    #[test]
    fn retries_keep_the_lease_message_and_file_receipt_distinct() {
        let m = Mind { words: "continue".into(), cut: Some("You heard this".into()), ..Default::default() };
        let mut d = Draft::new("work:chat", &new_id(), &m, 10);
        let (prepare, first) = d.body();
        assert_eq!(prepare["heard"], "You heard this");
        assert_ne!(prepare["id"], prepare["message_id"]);
        assert!(!d.fresh(850));
        d.wire = Some("Read the full message in /up/spoken-message.txt".into());
        d.uncertain = true;
        let saved: Draft = serde_json::from_slice(&serde_json::to_vec(&d).unwrap()).unwrap();
        let (send, second) = saved.body();
        assert_ne!(first, second);
        assert_eq!(send["id"], prepare["message_id"]);
        assert_eq!(send["voice"], true);
        assert_eq!(send["wake"], true);
        assert_eq!(send["text"], "Read the full message in /up/spoken-message.txt");
        assert!(send.get("heard").is_none());
        assert_eq!((send, second), d.body());
        assert!(saved.belongs_to("work:chat"));
        assert!(!saved.belongs_to("work:other"));
        assert!(saved.fresh(849));
        assert!(!saved.fresh(850));
        assert!(!saved.fresh(10 + 23 * 3600));
    }

    #[test]
    fn first_page_can_include_the_turn_sent_before_it_loaded() {
        let mut f = Feed { expect: Some("continue".into()), ..Feed::default() };
        let first = page(
            json!([{"k":"text","text":"Old."},{"k":"user","text":"continue"},
            {"k":"text","text":"Done."}]),
            false,
        );
        assert_eq!(f.read(first, false), ["Done."]);
    }

    #[test]
    fn historical_words_after_a_reset_cannot_unlock_playback() {
        let mut f = Feed::default();
        f.read(page(json!([]), false), false);
        f.expect = Some("continue".into());
        let mut old = page(json!([{"k":"user","text":"continue"}]), false);
        old.reset = true;
        f.read(old, false);
        assert_eq!(f.expect.as_deref(), Some("continue"));
    }

    #[test]
    fn growing_replies_and_tools_are_spoken_once() {
        let mut f = Feed::default();
        let mut read = |text: &str, work| f.read(page(json!([{"k":"text","o":1,"text":text}]), work), false);
        assert!(read("Old.", true).is_empty());
        assert_eq!(read("Old. First. Sec", true), ["First."]);
        assert_eq!(read("Old. First. Second. Last", true), ["Second."]);
        assert_eq!(read("Old. First. Second. Last", false), ["Last"]);
        assert!(read("Old. First. Second. Last", false).is_empty());
        assert_eq!(
            f.read(page(json!([{"k":"text","o":2,"text":"Checking"},{"k":"tool","o":3}]), true), false),
            ["Checking"]
        );
    }

    #[test]
    fn nested_code_stays_silent_across_polls() {
        for mark in ["`", "~"] {
            let mut f = Feed::default();
            f.read(page(json!([]), false), false);
            let fence = mark.repeat(4);
            let inside = format!("Ready.\n{fence}md\n{}\nExample only.\n{fence}", mark.repeat(3));
            let mut read = |text: &str, working| f.read(page(json!([{"k":"text","o":1,"text":text}]), working), false);
            assert_eq!(read(&inside, true), ["Ready."]);
            assert_eq!(read(&format!("{inside}text\nStill inside.\n{fence}{mark}\nFinished."), false), ["Finished."]);
        }
    }

    #[test]
    fn interrupted_reply_waits_for_matching_user_and_skips_code() {
        let mut f = Feed::default();
        f.read(page(json!([]), false), false);
        f.expect = Some("wait".into());
        f.expect_id = Some("new".into());
        let stale = json!([{"k":"user","request_id":"old","text":"wait"},{"k":"text","text":"Wrong."}]);
        assert!(f.read(page(stale, false), false).is_empty());
        assert!(f.expect.is_some());
        assert!(f.read(page(json!([{"k":"text","text":"Old answer."}]), false), false).is_empty());
        let reply = "**Read** [this](https://example.org) first. Change `mode` now.\n```\nprivate\n```\ncol | row\nTry /tmp/file before continuing.";
        assert_eq!(
            f.read(page(json!([{"k":"user","o":2,"text":"wait"},{"k":"text","o":3,"text":reply}]), false), false),
            ["Read this first.", "Change now.", "Try before continuing."]
        );
    }
}
