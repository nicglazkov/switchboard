//! Notifications from the server's list of alerts (#158): a chat asks something, or finished a long turn. The server
//! decides what is news, so every device agrees on it. This keeps what was told here and what may still be on screen.

use sb_core::api::ApiAlert;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct Alerts {
    /// The ids that are no news any more. None until the first list: what is open then was there before the app.
    told: Option<HashSet<String>>,
    /// What may still be on screen: the chat (a notification's tag) and its alert's id. No id yet: the app told of it by
    /// itself.
    shown: HashMap<String, String>,
    /// Chats the app told of by itself that the server hasn't listed yet: it takes some seconds, or until quiet hours end.
    early: HashSet<String>,
    /// The chats that wait and are no news any more, for when the app has to go on by itself.
    heard: HashSet<String>,
}

/// What one list changes: notifications to take back (by tag), then the ones to post.
#[derive(Debug, Default, PartialEq)]
pub struct Step {
    pub gone: Vec<String>,
    pub new: Vec<ApiAlert>,
}

impl Alerts {
    /// `asks`: questions are told from this list; else the app sees them for itself, and only the rest is news here.
    /// `own`: chats this app told of by its own comparison while there was no list (the home computer was away).
    /// `waits`: the chats that wait for the person now.
    pub fn step(
        &mut self,
        list: &[ApiAlert],
        asks: bool,
        own: Option<HashSet<String>>,
        waits: &HashSet<String>,
    ) -> Step {
        let first = self.told.is_none();
        let told = self.told.get_or_insert_default();
        let mut out = Step::default();
        if first {
            self.heard.extend(waits.iter().cloned());
        }
        for k in own.into_iter().flatten() {
            self.shown.insert(k.clone(), String::new());
            self.heard.insert(k.clone());
            self.early.insert(k);
        }
        for a in list {
            let (key, ask) = (a.key(), a.kind == "ask");
            let known = ask && self.early.remove(&key);
            if known {
                self.shown.insert(key.clone(), a.id.clone());
            }
            if ask {
                self.heard.insert(key);
            }
            if told.insert(a.id.clone()) && !first && !known && (asks || !ask) {
                out.new.push(a.clone());
            }
        }
        self.early.retain(|k| waits.contains(k));
        self.heard.retain(|k| waits.contains(k));
        let open: HashSet<&str> = list.iter().map(|a| a.id.as_str()).collect();
        let early = &self.early;
        self.shown.retain(|key, id| {
            let stays = open.contains(id.as_str()) || (id.is_empty() && early.contains(key));
            if !stays {
                out.gone.push(key.clone());
            }
            stays
        });
        out
    }

    /// The chats a person was told of that still wait: where the app's own way starts when the list goes.
    pub fn heard(&self) -> HashSet<String> {
        self.heard.clone()
    }

    pub fn posted(&mut self, a: &ApiAlert) {
        self.shown.insert(a.key(), a.id.clone());
    }
}

/// A chat can report completion to its sender. Only a real prompt can need a person then.
pub fn for_person(kind: &str, sent: bool, needs: bool) -> bool {
    match kind {
        "ask" => !sent || needs,
        "finished" => !sent,
        _ => false,
    }
}

pub fn session_link(url: &str) -> Option<String> {
    let (machine, sid) = url.strip_prefix("switchboard://session/")?.split_once('/')?;
    if [machine, sid].iter().any(|part| {
        part.is_empty()
            || part.len() > 128
            || !part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    }) {
        return None;
    }
    Some(format!("{machine}:{sid}"))
}

#[cfg(test)]
#[test]
fn messages_between_chats_stay_quiet() {
    assert!(!for_person("finished", true, false));
    assert!(!for_person("ask", true, false));
    assert!(!for_person("message", false, true));
    assert!(for_person("ask", true, true));
    assert!(for_person("finished", false, false));
}

#[cfg(test)]
#[test]
fn only_chat_links_target_a_tab() {
    let sid = "00000000-0000-0000-0000-000000000001";
    assert_eq!(session_link(&format!("switchboard://session/a/{sid}")), Some(format!("a:{sid}")));
    assert_eq!(session_link("switchboard://session/work-1/s_2"), Some("work-1:s_2".into()));
    assert_eq!(session_link("switchboard://session/work/../x"), None);
    assert_eq!(session_link("switchboard://session/work/x?resume=1"), None);
    assert_eq!(session_link("switchboard://pair/1"), None);
    assert_eq!(session_link(&format!("switchboard://session/a/{sid}/more")), None);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(id: &str, sid: &str) -> ApiAlert {
        ApiAlert { id: id.into(), machine: "studio".into(), sid: sid.into(), kind: "ask".into(), ..Default::default() }
    }

    fn chats(sids: &[&str]) -> HashSet<String> {
        sids.iter().map(|s| format!("studio:{s}")).collect()
    }

    /// A list in which every chat of `waits` waits: the ids of what is new, and the chats whose notification goes.
    fn step(al: &mut Alerts, list: &[ApiAlert], own: Option<&[&str]>, waits: &[&str]) -> (Vec<String>, Vec<String>) {
        let s = al.step(list, true, own.map(chats), &chats(waits));
        s.new.iter().for_each(|a| al.posted(a));
        let mut gone = s.gone;
        gone.sort();
        (s.new.into_iter().map(|a| a.id).collect(), gone)
    }

    fn is(new: &[&str], gone: &[&str]) -> (Vec<String>, Vec<String>) {
        (new.iter().map(|s| s.to_string()).collect(), gone.iter().map(|s| format!("studio:{s}")).collect())
    }

    #[test]
    fn each_alert_is_told_once_and_taken_back_when_it_leaves() {
        let mut al = Alerts::default();
        assert_eq!(step(&mut al, &[a("1", "x")], None, &["x"]), is(&[], &[]), "it was open before the app");
        assert_eq!(step(&mut al, &[a("2", "y"), a("1", "x")], None, &["x", "y"]), is(&["2"], &[]));
        let mut worded = a("2", "y");
        worded.text = "Other words".into();
        assert_eq!(step(&mut al, &[worded], None, &["y"]), is(&[], &[]), "the same question");
        assert_eq!(step(&mut al, &[], None, &[]), is(&[], &["y"]), "answered on another device");
        assert_eq!(step(&mut al, &[a("2", "y")], None, &["y"]), is(&[], &[]), "back again is no news");
    }

    #[test]
    fn a_question_the_app_tells_of_itself_is_not_told_from_the_list_too() {
        let mut al = Alerts::default();
        let list = [a("1", "x"), ApiAlert { kind: "finished".into(), ..a("2", "y") }];
        al.step(&[], false, None, &chats(&[]));
        let s = al.step(&list, false, None, &chats(&["x"]));
        assert_eq!(s.new, [list[1].clone()]);
        assert_eq!(al.step(&list, true, None, &chats(&["x"])).new, [], "nor later");
    }

    #[test]
    fn a_chats_next_question_takes_the_place_of_the_last() {
        let mut al = Alerts::default();
        step(&mut al, &[], None, &[]);
        step(&mut al, &[a("1", "x")], None, &["x"]);
        assert_eq!(step(&mut al, &[a("2", "x")], None, &["x"]), is(&["2"], &["x"]));
    }

    #[test]
    fn what_was_told_while_the_home_computer_was_away_is_not_told_again() {
        let mut al = Alerts::default();
        step(&mut al, &[], None, &[]);
        let back = step(&mut al, &[a("1", "x"), a("2", "y")], Some(&["x", "z", "late"]), &["x", "y", "late"]);
        assert_eq!(back, is(&["2"], &["z"]), "z was answered meanwhile");
        // the server lists a question only after some seconds
        assert_eq!(step(&mut al, &[a("3", "late")], None, &["late"]), is(&[], &["x", "y"]));
        assert_eq!(step(&mut al, &[a("4", "late")], None, &["late"]), is(&["4"], &["late"]), "its next one is news");
    }

    #[test]
    fn when_the_list_goes_only_what_was_told_counts_as_told() {
        let mut al = Alerts::default();
        step(&mut al, &[], None, &["old"]);
        step(&mut al, &[a("1", "x")], None, &["old", "x", "young"]);
        assert_eq!(al.heard(), chats(&["old", "x"]), "young wasn't listed yet: the app still has to tell of it");
        step(&mut al, &[], None, &["x", "young"]);
        assert_eq!(al.heard(), chats(&["x"]), "dismissed is told, answered is over");
    }
}
