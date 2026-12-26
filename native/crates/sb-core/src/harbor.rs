//! The harbor: the board's chats as ships and its computers as lighthouses. Pure, and built from the same `Board` the
//! columns show, so the two always say the same.

use std::collections::HashSet;

use crate::board::{self, Column};
use crate::fmt;
use crate::model::{Lamp, Session, Snapshot};

/// Where a ship is. How near it is says how much it needs you.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Berth {
    /// In front, with its light up.
    Needs,
    /// Out at sea, sailing.
    Working,
    /// Out at sea and lying still: it had work, and nothing is known to move now.
    Still,
    /// At its computer's jetty.
    Home,
}

impl Berth {
    pub fn word(self) -> &'static str {
        match self {
            Berth::Needs => "Needs you",
            Berth::Working => "Working",
            Berth::Still => "Waiting at sea",
            Berth::Home => "Done",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ship {
    /// The chat's key.
    pub key: String,
    pub name: String,
    pub codex: bool,
    /// Its computer's name, and what people call it.
    pub machine: String,
    pub computer: String,
    pub berth: Berth,
    /// At the jetty with its lights on: used a moment ago, so going on with it costs little (the board's Warm).
    pub lit: bool,
    /// One line about it: what it needs, or how long it has worked.
    pub line: String,
    /// When something last happened in it.
    pub active: f64,
}

impl Ship {
    /// The whole of it for a screen reader.
    pub fn say(&self) -> String {
        let line = self.line.trim_end_matches('.');
        let line = if line.is_empty() { String::new() } else { format!(" {line}.") };
        format!("{}. {} on {}.{line}", self.name.trim_end_matches('.'), self.berth.word(), self.computer)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tower {
    pub machine: String,
    pub label: String,
    pub os: Option<String>,
    /// It answers, as far as anybody knows.
    pub on: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Harbor {
    pub towers: Vec<Tower>,
    /// Those that need you first, then working, waiting and done. Inside each, the board's own order.
    pub ships: Vec<Ship>,
}

impl Harbor {
    /// `link`: the app's own link to the server is up. Without it nobody knows what still works, so nothing sails.
    pub fn build(snap: &Snapshot, now: f64, hidden: &HashSet<String>, link: bool) -> Harbor {
        let b = board::build(snap, now, hidden, None);
        let (mut towers, mut ships) = (vec![], vec![]);
        for lane in &b.lanes {
            let Some(m) = snap.machine(&lane.machine) else { continue };
            let on = !m.is_offline();
            towers.push(Tower { machine: m.name.clone(), label: m.label.clone(), os: m.os.clone(), on });
            for (col, cell) in Column::ALL.iter().zip(&lane.cells) {
                ships.extend(cell.iter().filter_map(|k| m.sessions.iter().find(|s| s.key == *k)).map(|s| {
                    let berth = berth(s, *col, now, on && link);
                    Ship {
                        key: s.key.clone(),
                        name: s.title.clone(),
                        codex: s.is_codex(),
                        machine: m.name.clone(),
                        computer: m.label.clone(),
                        berth,
                        lit: *col == Column::Warm,
                        line: line(s, berth, now, on),
                        active: s.active,
                    }
                }));
            }
        }
        ships.sort_by_key(|s: &Ship| s.berth);
        Harbor { towers, ships }
    }

    pub fn ship(&self, key: &str) -> Option<&Ship> {
        self.ships.iter().find(|s| s.key == key)
    }

    pub fn count(&self, b: Berth) -> usize {
        self.ships.iter().filter(|s| s.berth == b).count()
    }

    /// "2 need you, 5 working, 12 done"
    pub fn sum(&self) -> String {
        if self.ships.is_empty() {
            return "No chats yet".into();
        }
        let n = |b| self.count(b);
        let mut v = vec![match n(Berth::Needs) {
            0 => "Nothing needs you".to_string(),
            1 => "1 needs you".to_string(),
            k => format!("{k} need you"),
        }];
        for (b, w) in [(Berth::Working, "working"), (Berth::Still, "waiting at sea"), (Berth::Home, "done")] {
            if n(b) > 0 {
                v.push(format!("{} {w}", n(b)));
            }
        }
        v.join(", ")
    }
}

/// By the column the board put it in. A stalled chat is in Working there, and here it's at sea and doesn't move.
fn berth(s: &Session, col: Column, now: f64, on: bool) -> Berth {
    match col {
        Column::Need => Berth::Needs,
        Column::Run if on && s.lamp(now) == Lamp::Run => Berth::Working,
        Column::Run => Berth::Still,
        Column::Warm | Column::Cold | Column::Quiet => Berth::Home,
    }
}

fn line(s: &Session, b: Berth, now: f64, on: bool) -> String {
    match b {
        Berth::Working if s.working_since > 0. => format!("For {}", fmt::mins((now - s.working_since).max(60.) as u64)),
        Berth::Working => String::new(),
        Berth::Still if !on => "Its computer is off".into(),
        Berth::Still if s.lamp(now) == Lamp::Stall => format!("Nothing new for {}", fmt::sago(s.active, now)),
        Berth::Still => "It was working when Switchboard last heard from it".into(),
        Berth::Home if !s.parked(now) => format!("Last active {}", fmt::ago(s.active, now)),
        Berth::Home | Berth::Needs => s.phrase(now),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Activity, normalize};

    const NOW: f64 = 1_800_000_000.;

    /// Each row: the computer, the chat's name, and what it does. Made from the test board's first chat.
    fn snap(rows: &[(&str, &str, Activity)]) -> Snapshot {
        let raw = serde_json::from_str(include_str!("../tests/fixtures/api_sessions.json")).unwrap();
        let mut s = normalize(&raw, NOW);
        let (one, machine) = (s.sessions()[0].clone(), s.machines[0].clone());
        s.machines.clear();
        for (m, name, activity) in rows {
            if s.machine(m).is_none() {
                let (name, label) = (m.to_string(), m.to_string());
                s.machines.push(crate::Machine {
                    name,
                    label,
                    online: Some(true),
                    sessions: vec![],
                    ..machine.clone()
                });
            }
            let at = s.machines.iter_mut().find(|x| x.name == *m).unwrap();
            at.sessions.push(Session {
                machine: m.to_string(),
                machine_label: m.to_string(),
                key: format!("{m}:{name}"),
                title: name.to_string(),
                activity: *activity,
                active: NOW - 60.,
                stale: false,
                sent: None,
                cache: crate::Cache::Unknown,
                working_since: 0.,
                needs: None,
                ..one.clone()
            });
        }
        s
    }

    fn build(s: &Snapshot) -> Harbor {
        Harbor::build(s, NOW, &HashSet::new(), true)
    }

    #[test]
    fn a_ship_is_where_its_chats_column_says() {
        let h = build(&snap(&[
            ("studio", "quiet", Activity::Quiet),
            ("studio", "asks", Activity::Needs),
            ("studio", "held", Activity::Held),
            ("tower", "works", Activity::Working),
            ("tower", "stalls", Activity::Stalled),
        ]));
        let at = |k: &str| h.ship(k).unwrap().berth;
        assert_eq!(at("studio:asks"), Berth::Needs);
        assert_eq!(at("studio:held"), Berth::Needs);
        assert_eq!(at("tower:works"), Berth::Working);
        assert_eq!(at("tower:stalls"), Berth::Still);
        assert_eq!(at("studio:quiet"), Berth::Home);
        assert_eq!(h.sum(), "2 need you, 1 working, 1 waiting at sea, 1 done");
        assert_eq!(h.ships.last().unwrap().key, "studio:quiet", "what needs you comes first, what's done last");
    }

    #[test]
    fn the_harbor_and_the_board_have_the_same_chats() {
        let raw = serde_json::from_str(include_str!("../tests/fixtures/api_sessions.json")).unwrap();
        let s = normalize(&raw, NOW);
        let now = s.sessions().iter().map(|x| x.active).fold(0., f64::max);
        let b = board::build(&s, now, &HashSet::new(), None);
        let h = Harbor::build(&s, now, &HashSet::new(), true);
        let mut on_board: Vec<&String> = b.lanes.iter().flat_map(|l| l.cells.iter().flatten()).collect();
        let mut ships: Vec<&String> = h.ships.iter().map(|x| &x.key).collect();
        on_board.sort();
        ships.sort();
        assert!(!ships.is_empty());
        assert_eq!(on_board, ships);
        assert_eq!(h.count(Berth::Needs) as u32, b.column_counts[Column::Need.index()]);
        assert_eq!(h.towers.len(), s.machines.len());
    }

    #[test]
    fn nothing_sails_when_nobody_knows_that_it_works() {
        let mut s = snap(&[("tower", "works", Activity::Working), ("tower", "asks", Activity::Needs)]);
        let h = Harbor::build(&s, NOW, &HashSet::new(), false);
        assert_eq!(h.ship("tower:works").unwrap().berth, Berth::Still);
        assert_eq!(h.ship("tower:asks").unwrap().berth, Berth::Needs, "the board says so too");
        s.machines[0].online = Some(false);
        let h = build(&s);
        assert!(!h.towers[0].on);
        assert_eq!(h.ship("tower:works").unwrap().line, "Its computer is off");
    }

    #[test]
    fn no_chats_and_many_chats() {
        assert_eq!(build(&snap(&[])).sum(), "No chats yet");
        let names: Vec<String> = (0..100).map(|i| format!("c{i}")).collect();
        let rows: Vec<_> = names.iter().map(|n| ("tower", n.as_str(), Activity::Working)).collect();
        let h = build(&snap(&rows));
        assert_eq!(h.ships.len(), 100);
        assert_eq!(h.sum(), "Nothing needs you, 100 working");
    }

    #[test]
    fn no_words_about_stopping_and_starting() {
        let rows = [("a", "x", Activity::Quiet), ("a", "y", Activity::Stalled), ("a", "z", Activity::Working)];
        let h = build(&snap(&rows));
        for s in &h.ships {
            let t = s.say().to_lowercase();
            assert!(!["stop", "resume", "stall"].iter().any(|w| t.contains(w)), "{t}");
        }
        assert_eq!(h.ship("a:x").unwrap().say(), "x. Done on a. Last active 1m ago.");
    }
}
