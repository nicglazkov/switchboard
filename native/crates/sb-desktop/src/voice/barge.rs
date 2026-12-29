//! System recognizers return complete phrases, sometimes after playback ends.
use super::mind::normalized;

#[derive(Default)]
pub(super) struct Gate {
    pub aec: bool,
    pub failed: bool,
    pub headset: bool,
    pub matched: bool,
    loud: u8,
    peak: Option<f64>,
    recent: std::collections::VecDeque<(f64, String)>,
}

#[derive(Debug, PartialEq)]
pub(super) enum Decision {
    Ignore,
    Interrupt,
    Listen,
}

// The synthesizer reads quoted words without the quotation marks.
fn echo_words(text: &str) -> String {
    normalized(text)
        .split_whitespace()
        .map(|word| word.trim_matches('\''))
        .map(|word| match word {
            "don't" | "dont" => "do not",
            "can't" | "cant" | "cannot" => "can not",
            _ => word,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl Gate {
    pub fn monitor(&mut self, monitored: bool, manual: bool, confirming: bool) -> bool {
        self.start();
        monitored && !self.failed && !manual && !confirming
    }

    fn start(&mut self) {
        self.headset = false;
        self.matched = cfg!(windows);
        self.peak = None;
        self.loud = 0;
    }

    pub fn live(&self) -> bool {
        self.headset || (self.aec && self.matched)
    }

    // Require two consecutive high 100 ms observations, never a single click.
    pub fn level(&mut self, high: bool, now: f64) {
        self.loud = if high { self.loud.saturating_add(1) } else { 0 };
        if self.loud >= 2 {
            self.peak = Some(now);
        }
    }

    pub fn ended(&mut self, line: &str, now: f64) {
        self.recent.retain(|(until, _)| *until > now);
        self.recent.push_back((now + 2., super::mind::tail(line, 4096)));
    }

    pub fn new_input(&mut self) {
        self.aec = false;
        self.recent.clear();
    }

    pub fn halts_count(&self, text: &str, line: &str, now: f64) -> bool {
        !normalized(text).is_empty() && self.decide(text, line, now) == Decision::Listen
    }

    // A Windows hypothesis can stop playback, but never becomes chat text.
    pub fn preview(&self, text: &str, line: &str, now: f64) -> Decision {
        if line.is_empty() || normalized(text).split_whitespace().nth(1).is_none() {
            return Decision::Ignore;
        }
        self.decide(text, line, now)
    }

    pub fn decide(&self, text: &str, line: &str, now: f64) -> Decision {
        let during = !line.is_empty();
        if !during && !self.recent.iter().any(|(until, _)| *until > now) {
            return Decision::Listen;
        }
        let phrase = echo_words(text);
        let mut sample = String::new();
        for (until, previous) in &self.recent {
            if now < *until {
                sample.push_str(previous);
                sample.push(' ');
            }
        }
        sample.push_str(line);
        let sample = echo_words(&sample);
        // Include commands and confirmations, even if the usual recognizer
        // would give them priority over an echo match.
        let mut spoken = sample.split_whitespace();
        let echo = phrase.split_whitespace().all(|word| spoken.any(|part| part == word));
        if echo || super::mind::echo_prefix(text, &sample, 3) == text.split_whitespace().count() {
            return Decision::Ignore;
        }
        if !during {
            return Decision::Listen;
        }
        // Reuse the same noise and acknowledgement rules as live recognition.
        if !super::Mind::default().recognize(text, now, Some("")) {
            return Decision::Ignore;
        }
        if self.live() {
            Decision::Listen
        } else if self.peak.is_some_and(|at| now - at <= 2.) {
            Decision::Interrupt
        } else {
            Decision::Ignore
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, *};

    #[test]
    fn a_partial_no_halts_the_clock_but_a_late_announcement_does_not() {
        let mut gate = Gate { headset: true, ..Default::default() };
        assert!(gate.halts_count("no", "Starting a new chat.", 0.8));
        assert!(!gate.halts_count("starting", "Starting a new chat.", 0.9));
        gate.ended("Starting a new chat.", 1.);
        assert!(!gate.halts_count("starting a chat", "", 1.1));
        assert!(!gate.halts_count("", "", 1.1));
        assert!(gate.halts_count("no", "", 1.1));
        assert!(gate.halts_count("wait", "", 2.));
    }

    #[test]
    fn acknowledgement_needs_its_own_output_and_speech_evidence() {
        let mut gate = Gate { headset: true, matched: true, ..Default::default() };
        gate.level(true, 1.);
        gate.level(true, 1.1);
        assert!(gate.monitor(true, false, false));
        assert!(!gate.live());
        assert_eq!(gate.decide("Wait here", "On it.", 1.2), Ignore);
        assert!(!gate.monitor(true, true, false));
    }

    #[test]
    fn closed_turns_and_failed_devices_use_the_shortcut() {
        let mut gate = Gate::default();
        assert!(gate.monitor(true, false, false));
        assert!(!gate.monitor(false, false, false));
        assert!(!gate.monitor(true, true, false));
        assert!(!gate.monitor(true, false, true));
        gate.failed = true;
        gate.start();
        assert!(!gate.monitor(true, false, false));
    }

    #[test]
    fn unverified_audio_can_only_cut_after_sustained_speech() {
        let mut gate = Gate::default();
        let reply = "Say stop or yes to finish";
        gate.level(true, 0.);
        assert_eq!(gate.decide("Wait", reply, 0.1), Ignore);
        gate.level(false, 0.1);
        gate.level(true, 0.2);
        assert_eq!(gate.decide("Wait", reply, 0.3), Ignore);
        gate.level(true, 0.3);
        for noise in ["mm-hm", "yeah", "[noise]", "stop", "yes", "or yes", "say yes"] {
            assert_eq!(gate.decide(noise, reply, 1.), Ignore);
        }
        assert_eq!(gate.preview("Wait", reply, 1.), Ignore);
        assert_eq!(gate.preview("Wait here", reply, 1.), Interrupt);
        assert_eq!(gate.preview("mm-hm", reply, 1.), Ignore);
        assert_eq!(gate.preview("Say stop", reply, 1.), Ignore);
        assert_eq!(gate.preview("Wait here", "", 1.), Ignore);
        assert_eq!(gate.decide("Wait", reply, 1.), Interrupt);
        assert_eq!(gate.decide("Wait", reply, 3.), Ignore);
        gate.start();
        assert_eq!(gate.decide("Wait", reply, 1.), Ignore);
    }

    #[test]
    fn quoted_commands_are_echo_and_an_added_first_word_survives() {
        let mut gate = Gate { headset: true, ..Default::default() };
        assert_eq!(gate.decide("stop", "Say 'stop' now.", 0.), Ignore);
        assert_eq!(gate.preview("do not stop", "Don’t stop.", 0.), Ignore);
        assert_eq!(gate.decide("stop the tests", "the tests", 0.), Listen);
        let mut mind = super::super::Mind::default();
        assert!(mind.recognize_in_reply("stop the tests", 0., "the tests", None, false));
        mind.seal();
        assert_eq!(mind.words, "stop the tests");
        gate.ended("Say stop", 1.);
        gate.ended("the tests", 2.);
        assert_eq!(gate.decide("stop the tests", "", 3.1), Listen);
        gate.new_input();
        assert_eq!(gate.decide("the tests", "", 3.2), Listen);
    }

    #[test]
    fn protected_audio_preserves_negation_and_filters_late_commands() {
        for headset in [false, true] {
            let mut gate = Gate { headset, matched: true, aec: !headset, ..Default::default() };
            let line = "Stop now. Don't";
            assert_eq!(gate.decide("stop", line, 1.), Ignore);
            assert_eq!(gate.decide("mm-hm", line, 1.), Ignore);
            assert_eq!(gate.decide("Don't stop testing", line, 1.), Listen);
            gate.ended(line, 2.);
            assert_eq!(gate.decide("stop", "", 3.), Ignore);
            assert_eq!(gate.decide("yes", "", 3.), Listen);
            assert_eq!(gate.decide("don't wait", "Wait here", 3.), Ignore);
            assert_eq!(gate.decide("stop", "", 5.), Listen);
            gate.start();
            assert_eq!(gate.live(), !headset && cfg!(windows));
        }
    }
}
