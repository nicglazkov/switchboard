//! A sleeping chat opened by the person (#645): the ways it can start again, which one is recommended and why. The
//! server decides (POST /api/wake) and its words are shown as they are. An older server doesn't know the question:
//! then there is "Yes", with today's Start fresh beside it where the chat has one, and no recommendation.

use serde::Deserialize;

use crate::CoreError;
use crate::actions::{self, ActionId};
use crate::model::{Session, Snapshot};

pub const TITLE: &str = "This chat is asleep";
pub const ASK: &str = "How would you like to continue?";
pub const ASK_ONE: &str = "Resume this chat?";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Way {
    /// The whole chat, as it was.
    Whole,
    /// A new chat from a summary of this one.
    Summary,
}

impl Way {
    pub fn how(self) -> &'static str {
        match self {
            Way::Whole => "whole",
            Way::Summary => "summary",
        }
    }

    fn read(s: &str) -> Option<Way> {
        [Way::Whole, Way::Summary].into_iter().find(|w| w.how() == s)
    }

    /// The one line while it starts.
    pub fn starting(self) -> &'static str {
        match self {
            Way::Whole => "Resuming this chat",
            Way::Summary => "Starting a new chat from a summary",
        }
    }
}

/// POST /api/wake, asked or started.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct ApiWake {
    #[serde(default)]
    pub asleep: Option<bool>,
    #[serde(default, deserialize_with = "crate::api::lenient_opt")]
    pub question: Option<String>,
    #[serde(default, deserialize_with = "crate::api::lenient_opt")]
    pub why: Option<String>,
    #[serde(default, deserialize_with = "crate::api::lenient_opt")]
    pub offers: Option<Vec<ApiOffer>>,
    /// The next message starts it.
    #[serde(default, deserialize_with = "crate::api::lenient_opt")]
    pub message_wakes: Option<bool>,
    /// A start that is on its way.
    #[serde(default, deserialize_with = "crate::api::lenient_opt")]
    pub job: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct ApiOffer {
    pub how: String,
    #[serde(default, deserialize_with = "crate::api::lenient_opt")]
    pub label: Option<String>,
    #[serde(default, deserialize_with = "crate::api::lenient_opt")]
    pub why: Option<String>,
    #[serde(default, deserialize_with = "crate::api::lenient_opt")]
    pub recommended: Option<bool>,
}

/// One button of the card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub way: Way,
    pub label: String,
    pub why: Option<String>,
    pub best: bool,
}

/// What the tab makes of a chat it was told is asleep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// It runs, or is on its way up (its job).
    Awake(Option<String>),
    Asleep(Card),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub title: String,
    pub ask: String,
    /// The reason for the recommended one; with no offers, why it can't be started from here.
    pub why: Option<String>,
    /// In the order they show. Empty: there is nothing to ask.
    pub offers: Vec<Offer>,
    /// None: the server didn't say.
    pub message_wakes: Option<bool>,
    /// The server knows /api/wake, so the start goes there too.
    pub told: bool,
}

impl Card {
    /// The offer that has the focus: the recommended one, else the first.
    pub fn main(&self) -> Option<&Offer> {
        self.offers.iter().find(|o| o.best).or(self.offers.first())
    }

    /// A message starts this chat without asking: only for agents that have no other way to start (ACP).
    /// Older servers also sent `message_wakes: true` when a computer couldn't tell whether a Claude or Codex chat
    /// runs; for those, `acp` is false so the card shows the reason and holds the message.
    pub fn message_starts(&self, acp: bool) -> bool {
        acp && self.offers.is_empty() && self.message_wakes == Some(true)
    }

    /// There is something to show: a question, or why there is none. A chat that a message starts needs neither.
    pub fn shows_for(&self, acp: bool) -> bool {
        !self.offers.is_empty() || (!self.message_starts(acp) && self.why.is_some())
    }

    /// There is something to show: a question, or why there is none. A chat that a message starts needs neither.
    pub fn shows(&self) -> bool {
        self.shows_for(true)
    }
}

fn words(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// "This chat is asleep. Do you want to start it?" as the card's title and the line under it.
fn split(question: &str) -> (String, String) {
    match question.split_once(". ") {
        Some((a, b)) if !b.trim().is_empty() => (a.trim().into(), b.trim().into()),
        _ => (question.into(), String::new()),
    }
}

impl From<ApiWake> for Answer {
    fn from(w: ApiWake) -> Answer {
        if w.asleep == Some(false) {
            return Answer::Awake(w.job.filter(|j| !j.is_empty()));
        }
        let mut offers: Vec<Offer> = Vec::new();
        for o in w.offers.unwrap_or_default() {
            // (one this version doesn't know is not offered)
            let Some(way) = Way::read(&o.how).filter(|w| offers.iter().all(|x| x.way != *w)) else { continue };
            let label = words(o.label).unwrap_or_else(|| label(way, true).into());
            offers.push(Offer { way, label, why: words(o.why), best: o.recommended == Some(true) });
        }
        let default_ask = if offers.len() > 1 { ASK } else { ASK_ONE };
        let (title, ask) = words(w.question).map_or((TITLE.into(), default_ask.into()), |q| split(&q));
        // the reason is the recommended one's: without that one here, there is nothing it explains
        let why = words(w.why).filter(|_| offers.is_empty() || offers.iter().any(|o| o.best));
        Answer::Asleep(Card { title, ask, why, offers, message_wakes: w.message_wakes, told: true })
    }
}

fn label(way: Way, _told: bool) -> &'static str {
    match way {
        Way::Whole => "Resume",
        Way::Summary => "Start fresh",
    }
}

/// The server has no /api/wake.
pub fn unknown(e: &CoreError) -> bool {
    matches!(e, CoreError::Server { status: 404, message } if message == "not found")
}

/// The card with an older server, or when the question couldn't be asked: what the app knows by itself. `s`: the
/// chat, unless it left the list and can only be tried as it is.
pub fn older(s: Option<&Session>, snap: &Snapshot, now: f64) -> Card {
    let fresh =
        s.is_some_and(|s| actions::for_session(s, snap, now).iter().any(|a| a.id == ActionId::Fresh && !a.disabled));
    let offer = |way| Offer { way, label: label(way, false).into(), why: None, best: false };
    let offers = if fresh { vec![offer(Way::Whole), offer(Way::Summary)] } else { vec![offer(Way::Whole)] };
    let ask = if offers.len() > 1 { ASK } else { ASK_ONE };
    Card { title: TITLE.into(), ask: ask.into(), why: None, offers, message_wakes: None, told: false }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn asked(v: serde_json::Value) -> Answer {
        serde_json::from_value::<ApiWake>(v).unwrap().into()
    }

    fn card(v: serde_json::Value) -> Card {
        match asked(v) {
            Answer::Asleep(c) => c,
            other => panic!("{other:?}"),
        }
    }

    fn both(best: &str) -> serde_json::Value {
        json!({"ok": true, "asleep": true, "recommend": best,
            "question": "This chat is asleep. How would you like to continue?", "why": " It holds 165k. ",
            "offers": [
                {"how": "whole", "label": "Resume", "why": "Goes on.", "recommended": best == "whole", "tokens": 275000},
                {"how": "summary", "label": "Start fresh", "why": "Starts a new chat.",
                 "recommended": best == "summary", "tokens": null}]})
    }

    #[test]
    fn the_servers_offers_are_shown_as_it_says_them() {
        let c = card(both("summary"));
        assert_eq!((c.title.as_str(), c.ask.as_str(), c.why.as_deref()), (TITLE, ASK, Some("It holds 165k.")));
        assert_eq!(c.offers.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(), ["Resume", "Start fresh"]);
        assert_eq!((c.main().unwrap().way, c.offers[1].why.as_deref()), (Way::Summary, Some("Starts a new chat.")));
        assert_eq!(card(both("whole")).main().unwrap().way, Way::Whole);
        assert!(c.told && c.shows());
    }

    #[test]
    fn only_one_offer_and_none() {
        let c = card(json!({"asleep": true, "offers": [
            {"how": "whole", "label": "Yes", "recommended": true}, {"how": "teleport", "label": "Beam"}]}));
        assert_eq!((c.offers.len(), c.main().unwrap().way), (1, Way::Whole));
        let c = card(json!({"asleep": true, "offers": [], "why": "Studio is offline."}));
        assert!(c.main().is_none() && c.shows());
        // Antigravity: the next message starts it, so nothing is asked
        let acp = card(json!({"asleep": true, "offers": [], "why": "Write to it.", "message_wakes": true}));
        assert!(!acp.shows() && acp.message_starts(true));
        // A computer that couldn't check a Claude/Codex chat: even an older server's message_wakes: true must show
        // the reason and hold the message.
        let unsure = card(json!({
            "asleep": true,
            "question": "Can't check this chat right now.",
            "offers": [],
            "why": "Studio can't tell right now if this chat is running. Try again in a minute.",
            "message_wakes": true
        }));
        assert!(unsure.shows_for(false) && !unsure.message_starts(false));
        assert_eq!(unsure.title, "Can't check this chat right now.");
    }

    #[test]
    fn a_chat_that_runs_or_is_on_its_way_asks_nothing() {
        assert_eq!(asked(json!({"asleep": false, "offers": []})), Answer::Awake(None));
        let on_its_way = json!({"asleep": false, "offers": [], "job": "s-1", "job_machine": "server"});
        assert_eq!(asked(on_its_way), Answer::Awake(Some("s-1".into())));
    }

    #[test]
    fn an_older_server_gives_yes_and_todays_start_fresh_with_no_advice() {
        let of = |agent: &str| {
            let raw = json!({"machines": [{"name": "studio", "label": "Studio", "online": true, "sessions": [
                {"sid": "a", "title": "One", "agent": agent, "kind": null, "status": "stopped", "active": 1791782300}]}]});
            let snap = crate::model::normalize(&serde_json::from_value(raw).unwrap(), 1791782400.);
            (older(snap.session("studio:a"), &snap, 1791782400.), older(None, &snap, 1791782400.))
        };
        let (c, gone) = of("claude");
        assert_eq!(c.offers.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(), ["Resume", "Start fresh"]);
        assert_eq!(
            (c.main().unwrap().way, c.why.is_none(), c.offers.iter().any(|o| o.best)),
            (Way::Whole, true, false)
        );
        // a Codex chat has no Start fresh, and one that left the list can only be tried
        assert_eq!((of("codex").0.offers.len(), gone.offers.len()), (1, 1));
        assert!(unknown(&CoreError::Server { status: 404, message: "not found".into() }));
        assert!(!unknown(&CoreError::Server { status: 404, message: "No such chat.".into() }));
    }
}
