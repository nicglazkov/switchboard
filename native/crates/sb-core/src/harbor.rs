//! The harbor: the board's chats as ships and its computers as lighthouses. Pure, and built from the same `Board` the
//! columns show, so the two always say the same.

use std::collections::{HashMap, HashSet};

use crate::board::{self, Column};
use crate::fmt;
use crate::model::{Lamp, Machine, Session, Snapshot};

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
            Berth::Needs => crate::chat_states::NEED,
            Berth::Working => crate::chat_states::RUN,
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
    /// A sub-chat is a boat behind the ship of the chat it belongs to: that one's key and name.
    pub under: Option<(String, String)>,
    /// The line about its own sub-chats: "3 sub-chats, 1 needs you".
    pub subs: String,
    /// It's in the picture. A sub-chat nobody used for days isn't, unless it needs you, and neither are the ones `rest`
    /// stands for. They are all in the lists.
    pub drawn: bool,
    /// The boat for the sub-chats that have none of their own.
    pub rest: Option<Rest>,
}

/// One boat for many sub-chats, with their number. It looks like the one of them that matters most.
#[derive(Debug, Clone, PartialEq)]
pub struct Rest {
    pub key: String,
    /// "98 more"
    pub name: String,
    pub machine: String,
    pub berth: Berth,
    pub lit: bool,
    /// The whole of it for a screen reader.
    pub say: String,
}

/// How many boats a ship has at most. With more sub-chats, the last one is `Rest`.
pub const BOATS: usize = 3;

/// Gives a chat's sub-chats their boats: `group` is the chat and then them, in the board's order. `old`: the ones nobody
/// used for days, as the board has it.
fn boats(group: &mut [Ship], old: &HashSet<&String>, off: impl Fn(&str) -> bool) {
    let Some((ship, subs)) = group.split_first_mut() else { return };
    subs.iter_mut().for_each(|s| s.drawn = s.berth == Berth::Needs || !old.contains(&s.key));
    if subs.iter().filter(|s| s.drawn).count() <= BOATS {
        return;
    }
    let mut rest: Vec<&mut Ship> = subs.iter_mut().filter(|s| s.drawn).skip(BOATS - 1).collect();
    rest.iter_mut().for_each(|s| s.drawn = false);
    let n = |b: Berth| rest.iter().filter(|s| s.berth == b).count();
    let line = board::subs_line(rest.len(), n(Berth::Needs), n(Berth::Working), 0);
    let of = format!("more sub-chats of {}", ship.name.trim_end_matches('.'));
    let Some(first) = rest.iter().min_by_key(|s| (off(&s.machine), s.berth, !s.lit)) else { return };
    ship.rest = Some(Rest {
        key: format!("{}+rest", ship.key),
        name: format!("{} more", rest.len()),
        machine: first.machine.clone(),
        berth: first.berth,
        lit: first.lit,
        say: format!("{}.", line.replacen("sub-chats", &of, 1)),
    });
}

impl Ship {
    /// The whole of it for a screen reader.
    pub fn say(&self) -> String {
        let line = self.line.trim_end_matches('.');
        let mut out = format!("{}. ", self.name.trim_end_matches('.'));
        if let Some((_, parent)) = &self.under {
            out += &format!("Sub-chat of {}. ", parent.trim_end_matches('.'));
        }
        out += &format!("{} on {}.", self.berth.word(), self.computer);
        for more in [line, &self.subs].into_iter().filter(|l| !l.is_empty()) {
            out += &format!(" {more}.");
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tower {
    pub machine: String,
    pub label: String,
    pub os: Option<String>,
    pub form: Option<String>,
    /// It answers, as far as anybody knows.
    pub on: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Harbor {
    pub towers: Vec<Tower>,
    /// Those that need you first, then working, waiting and done. Inside each, the board's own order. Sub-chats come
    /// right after the chat they belong to, and one that needs you brings that chat to the front.
    pub ships: Vec<Ship>,
}

impl Harbor {
    /// `link`: the app's own link to the server is up. Without it nobody knows what still works, so nothing sails.
    pub fn build(snap: &Snapshot, now: f64, hidden: &HashSet<String>, link: bool) -> Harbor {
        let b = board::build(snap, now, hidden, None);
        let ship = |s: &Session, m: &Machine, col: Column, under: Option<&Session>| {
            let on = !m.is_offline();
            let berth = berth(s, col, now, on && link);
            Ship {
                key: s.key.clone(),
                name: s.title.clone(),
                codex: s.is_codex(),
                machine: m.name.clone(),
                computer: m.label.clone(),
                berth,
                lit: col == Column::Warm,
                line: line(s, berth, now, on),
                active: s.active,
                under: under.map(|p| (p.key.clone(), p.title.clone())),
                subs: String::new(),
                drawn: true,
                rest: None,
            }
        };
        // A sub-chat that needs you has a card of its own on the board too. Here it's only behind its parent.
        let below: HashSet<&String> = b.subs.values().flatten().collect();
        let sessions: HashMap<_, _> =
            snap.machines.iter().flat_map(|m| m.sessions.iter().map(move |s| (&s.key, (s, m)))).collect();
        let (mut towers, mut groups) = (vec![], vec![]);
        for lane in &b.lanes {
            let Some(m) = snap.machine(&lane.machine) else { continue };
            let (name, label, os) = (m.name.clone(), m.label.clone(), m.os.clone());
            towers.push(Tower { machine: name, label, os, form: m.form.clone(), on: !m.is_offline() });
            for (col, cell) in Column::ALL.iter().zip(&lane.cells) {
                for &(s, _) in cell.iter().filter(|k| !below.contains(k)).filter_map(|k| sessions.get(k)) {
                    let mut group = vec![ship(s, m, *col, None)];
                    let mut old = HashSet::new();
                    let mut parked = 0;
                    for k in b.under(&s.key) {
                        let Some(&(x, on)) = sessions.get(k) else { continue };
                        if x.parked(now) {
                            parked += 1;
                        }
                        group.push(ship(x, on, Column::of(x.lamp(now)), Some(s)));
                        if x.stale {
                            old.insert(&x.key);
                        }
                    }
                    if group.len() > 1 {
                        let n = |b: Berth| group[1..].iter().filter(|x| x.berth == b).count();
                        let line = board::subs_line(group.len() - 1, n(Berth::Needs), n(Berth::Working), parked);
                        group[0].subs = line;
                        boats(&mut group, &old, |m| snap.machine(m).is_some_and(Machine::is_offline));
                    }
                    groups.push(group);
                }
            }
        }
        // The first one that needs you: the chat itself, or one of its sub-chats.
        groups.sort_by_key(|g| if g.iter().any(|s| s.berth == Berth::Needs) { Berth::Needs } else { g[0].berth });
        let ships = groups.into_iter().flatten().collect();
        Harbor { towers, ships }
    }

    pub fn ship(&self, key: &str) -> Option<&Ship> {
        self.ships.iter().find(|s| s.key == key)
    }

    /// The boat with this key that stands for many sub-chats, and the ship it's behind.
    pub fn rest(&self, key: &str) -> Option<(&Ship, &Rest)> {
        self.ships.iter().find_map(|s| Some((s, s.rest.as_ref().filter(|r| r.key == key)?)))
    }

    /// As the board counts: a sub-chat counts only when it needs you.
    pub fn count(&self, b: Berth) -> usize {
        self.ships.iter().filter(|s| s.berth == b && (s.under.is_none() || b == Berth::Needs)).count()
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
        Berth::Still if s.lamp(now) == Lamp::Stall => format!("No activity for {}", fmt::sago(s.active, now)),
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
                sid: name.to_string(),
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
    fn tower_uses_the_report_even_when_its_name_suggests_a_laptop() {
        let mut s = snap(&[("laptop", "asks", Activity::Needs)]);
        s.machines[0].form = Some("server".into());
        assert_eq!(build(&s).towers[0].form.as_deref(), Some("server"));
        s.machines[0].form = None;
        assert!(build(&s).towers[0].form.is_none());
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
    fn a_sub_chat_is_with_the_chat_it_belongs_to() {
        let mut s = snap(&[
            ("studio", "other", Activity::Working),
            ("studio", "boss", Activity::Quiet),
            ("laptop", "asks", Activity::Needs),
            ("studio", "works", Activity::Working),
        ]);
        for m in &mut s.machines {
            for x in m.sessions.iter_mut().filter(|x| x.title == "asks" || x.title == "works") {
                x.parent = Some("studio:boss".into());
            }
        }
        let h = build(&s);
        let keys: Vec<&str> = h.ships.iter().map(|x| x.key.as_str()).collect();
        assert_eq!(
            keys,
            ["studio:boss", "laptop:asks", "studio:works", "studio:other"],
            "each once, the group in front"
        );
        let say = |k: &str| h.ship(k).unwrap().say();
        assert_eq!(
            say("studio:boss"),
            "boss. Done on studio. Last active 1m ago. 2 sub-chats, 1 needs you, 1 working."
        );
        assert!(say("laptop:asks").starts_with("asks. Sub-chat of boss. Needs you on laptop."));
        assert_eq!(h.sum(), "1 needs you, 1 working, 1 done", "the counts are the board's");
    }

    /// A chat with these sub-chats: what each does, and whether nobody used it for days.
    fn boss(subs: &[(Activity, bool)]) -> Harbor {
        let names: Vec<String> = (0..subs.len()).map(|i| format!("s{i:03}")).collect();
        let mut rows = vec![("studio", "boss", Activity::Working)];
        rows.extend(names.iter().zip(subs).map(|(n, (a, _))| ("studio", n.as_str(), *a)));
        let mut s = snap(&rows);
        for (x, (_, old)) in s.machines[0].sessions[1..].iter_mut().zip(subs) {
            (x.parent, x.stale) = (Some("studio:boss".into()), *old);
        }
        build(&s)
    }

    fn drawn(h: &Harbor) -> Vec<&str> {
        h.ships.iter().filter(|s| s.under.is_some() && s.drawn).map(|s| s.name.as_str()).collect()
    }

    #[test]
    fn a_sub_chat_nobody_used_for_days_has_no_boat_unless_it_needs_you() {
        let h = boss(&[(Activity::Quiet, true), (Activity::Quiet, false), (Activity::Quiet, true)]);
        assert_eq!(drawn(&h), ["s001"]);
        assert_eq!((h.ships.len(), h.ships[0].subs.as_str()), (4, "3 sub-chats"), "the list has them all");
        assert!(h.ships[0].rest.is_none());
        let h = boss(&[(Activity::Quiet, true), (Activity::Needs, true)]);
        assert_eq!(drawn(&h), ["s001"]);
        assert_eq!(h.count(Berth::Needs), 1);
    }

    #[test]
    fn past_three_the_last_boat_has_the_number_of_the_others() {
        assert_eq!(drawn(&boss(&[(Activity::Quiet, false); 3])).len(), 3);
        let mut subs = vec![(Activity::Quiet, false); 100];
        (subs[40].0, subs[50].0) = (Activity::Needs, Activity::Working);
        subs[99].1 = true;
        let h = boss(&subs);
        assert_eq!(h.ships.len(), 101);
        assert_eq!(h.ship("studio:s099").unwrap().under.as_ref().unwrap().0, "studio:boss");
        assert_eq!(drawn(&h), ["s040", "s050"], "what matters most keeps a boat");
        let rest = h.ships[0].rest.as_ref().unwrap();
        assert_eq!((rest.name.as_str(), rest.berth), ("97 more", Berth::Home));
        assert_eq!(h.rest(&rest.key).unwrap().0.key, "studio:boss");
        // More ask than there are boats: the last one has its light up too, and all of them count.
        let h = boss(&[(Activity::Needs, false); 20]);
        let rest = h.ships[0].rest.as_ref().unwrap();
        assert_eq!((rest.berth, h.count(Berth::Needs)), (Berth::Needs, 20));
        assert_eq!(rest.say, "18 more sub-chats of boss, 18 need you.");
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
