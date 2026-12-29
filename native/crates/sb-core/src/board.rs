//! The Swimlanes board: machines top to bottom, states left to right. A chat drifts right as it cools,
//! inside its own machine's lane. Pure: the UI decides caps and folds, this decides membership and order.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::model::{Lamp, Session, Snapshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Column {
    Need,
    Run,
    Warm,
    Cold,
    Quiet,
}

impl Column {
    pub const ALL: [Column; 5] = [Column::Need, Column::Run, Column::Warm, Column::Cold, Column::Quiet];
    pub fn of(l: Lamp) -> Column {
        match l {
            Lamp::Held | Lamp::Wait => Column::Need,
            Lamp::Run | Lamp::Stall => Column::Run,
            Lamp::Warm => Column::Warm,
            Lamp::Cold => Column::Cold,
            Lamp::Idle => Column::Quiet,
        }
    }
    pub fn index(self) -> usize {
        Column::ALL.iter().position(|c| *c == self).unwrap_or(0)
    }
    pub fn name(self) -> &'static str {
        match self {
            Column::Need => crate::chat_states::NEED,
            Column::Run => crate::chat_states::RUN,
            Column::Warm => crate::chat_states::WARM,
            Column::Cold => crate::chat_states::COLD,
            Column::Quiet => crate::chat_states::IDLE,
        }
    }
    /// The lamp the column head shows.
    pub fn lamp(self) -> Lamp {
        match self {
            Column::Need => Lamp::Wait,
            Column::Run => Lamp::Run,
            Column::Warm => Lamp::Warm,
            Column::Cold => Lamp::Cold,
            Column::Quiet => Lamp::Idle,
        }
    }
    pub fn quiet(self) -> bool {
        self == Column::Quiet
    }
}

/// Counts over a list of current sessions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tally {
    pub n: u32,
    pub run: u32,
    pub warm: u32,
    pub held: u32,
    pub wait: u32,
    pub stall: u32,
    pub cold: u32,
    pub idle: u32,
    /// Held plus waiting: what needs you now. A chat that has waited more than a day (`Session::parked`) counts as
    /// cold or idle.
    pub need: u32,
    /// Tokens that going back to the cold, heavy chats would re-read.
    pub stake: u64,
    pub fresh_count: u32,
}

pub fn tally<'a>(list: impl IntoIterator<Item = &'a Session>, now: f64) -> Tally {
    let mut t = Tally::default();
    for s in list {
        t.n += 1;
        match s.lamp(now) {
            Lamp::Run => t.run += 1,
            Lamp::Warm => t.warm += 1,
            Lamp::Held => t.held += 1,
            Lamp::Wait => t.wait += 1,
            Lamp::Stall => t.stall += 1,
            Lamp::Cold => t.cold += 1,
            Lamp::Idle => t.idle += 1,
        }
        if s.needs_fresh(now) {
            t.stake += s.ctx;
            t.fresh_count += 1;
        }
    }
    t.need = t.held + t.wait;
    t
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Lane {
    pub machine: String,
    /// Session keys per column, in display order. The person's own chats, and a sent task while it waits for them.
    pub cells: Vec<Vec<String>>,
    /// Counts over the chats in the columns.
    pub tally: Tally,
    /// Tasks a chat sent here (run_on) that are not waiting for the person: out of the columns, in the lane's
    /// "Sent by Claude" line. Working ones first, then finished, newest first.
    #[serde(default)]
    pub sent: Vec<String>,
    /// Of `sent`, how many are still working.
    #[serde(default)]
    pub sent_working: u32,
    /// Sub-chats that need the person and have no card here, by the chat they belong to: past ASK_KEEP they are one
    /// line. The counts have them.
    #[serde(default)]
    pub more: Vec<(String, u32)>,
    /// Sub-chats that need the person and have neither a card, nor a part in such a line, nor a place in another lane's
    /// `waiting`: they are rows under chats of this lane. A folded lane adds them to its number.
    #[serde(default)]
    pub rows_asking: u32,
    /// The chats that need the person here while the computer is offline, sub-chats too, but for the ones a line in
    /// `more` counts. An offline lane draws no cards.
    #[serde(default)]
    pub waiting: Vec<String>,
    /// How many of the Quiet cell's rows show, from the top: the rest are in History.
    #[serde(default)]
    pub quiet_shown: usize,
    /// While the computer is offline: its chats that have sub-chats elsewhere. They are drawn with their tree under the
    /// lane's sentence.
    #[serde(default)]
    pub trees: Vec<String>,
}

/// At most this many cards in Needs you for the sub-chats of one chat.
pub const ASK_KEEP: usize = 2;

/// Does a session sit in the lane's "Sent by Claude" line instead of a column? A sent task, unless it waits for
/// the person (then it is in Needs you like any chat that does).
pub fn in_sent_group(s: &Session, now: f64) -> bool {
    s.is_sent() && !s.star && !s.sent_asks(now)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Board {
    pub lanes: Vec<Lane>,
    /// Sessions per column across every lane.
    pub column_counts: Vec<u32>,
    /// Context summed over the cold column.
    pub cold_ctx: u64,
    /// The sub-chats drawn under each chat, by that chat's key: the ones that ask first, then working, then the
    /// newest. They are out of the columns and the counts. Only one that needs the person has a card there too.
    #[serde(default)]
    pub subs: BTreeMap<String, Vec<String>>,
}

/// At most this many sub-chats show under a chat. All of them are in the list beside the board.
pub const SUB_KEEP: usize = 3;

/// The sub-chats that can have a row under a chat: all of them, but once the chat itself is in Needs you, the ones that
/// ask and have a card there (or a part in the line under the cards) only show there. A row as well would show them
/// twice in one column.
pub fn subs_rows(b: &Board, snap: &Snapshot, parent: &str, now: f64) -> Vec<String> {
    let twice = asks(snap, parent, now);
    let shows = |k: &&String| !(twice && asks(snap, k, now) && b.in_needs(snap, parent, k));
    b.under(parent).iter().filter(shows).cloned().collect()
}

fn asks(snap: &Snapshot, key: &str, now: f64) -> bool {
    snap.session(key).is_some_and(|s| Column::of(s.lamp(now)) == Column::Need)
}

/// What is drawn under a chat.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubsDrawn {
    /// The line with the counts, which folds and unfolds the rest.
    pub head: bool,
    pub folded: bool,
    pub rows: Vec<String>,
    /// "Show all", which opens the list.
    pub all: bool,
}

/// `set`: whether the person folded this chat's sub-chats, or unfolded them. `win_h`: the window's height.
pub fn subs_drawn(b: &Board, snap: &Snapshot, parent: &str, now: f64, set: Option<bool>, win_h: f32) -> SubsDrawn {
    let keys = b.under(parent);
    if keys.is_empty() {
        return SubsDrawn::default();
    }
    let (need, run, _) = subs_count(keys.iter().filter_map(|k| snap.session(k)), now);
    let folded = subs_folded(set, keys.len(), need + run > 0);
    let mut rows = subs_rows(b, snap, parent, now);
    let (can, many) = (rows.len(), keys.len() > SUB_KEEP);
    rows.truncate(if folded { 0 } else { sub_keep(win_h) });
    SubsDrawn {
        // (when all of them only have their cards in Needs you, there's nothing under a line)
        head: (can > 0 || many) && (folded || keys.len() > 1),
        folded,
        all: !folded && (can > rows.len() || many),
        rows,
    }
}

/// A window lower than this shows one, so a chat with many doesn't push the others out of sight.
const LOW: f32 = 620.;

pub fn sub_keep(win_h: f32) -> usize {
    if win_h < LOW { 1 } else { SUB_KEEP }
}

/// Whether a chat's sub-chats are folded into one line. `set` is what the person chose for this chat. Without a
/// choice they fold once none of them needs the person or works. One alone at work has no line to fold into.
pub fn subs_folded(set: Option<bool>, n: usize, busy: bool) -> bool {
    set.unwrap_or(!busy) && (n > 1 || !busy)
}

/// How many of these need the person, how many work, and how many are parked.
pub fn subs_count<'a>(list: impl IntoIterator<Item = &'a Session>, now: f64) -> (usize, usize, usize) {
    list.into_iter().fold((0, 0, 0), |(need, run, parked), s| match Column::of(s.lamp(now)) {
        Column::Need => (need + 1, run, parked),
        Column::Run => (need, run + 1, parked),
        _ => (need, run, parked + s.parked(now) as usize),
    })
}

/// Asking, working, then the rest.
pub fn sub_rank(s: &Session, now: f64) -> u8 {
    match Column::of(s.lamp(now)) {
        Column::Need => 0,
        Column::Run => 1,
        _ => 2,
    }
}

/// Every sub-chat of a chat the server still names, however deep: the ones that ask, then working, then done, the newest
/// first. The board leaves some of these out (drawn on their own), the list doesn't.
pub fn subs_of<'a>(snap: &'a Snapshot, now: f64, hidden: &HashSet<String>, parent: &str) -> Vec<&'a Session> {
    let mut kids: BTreeMap<&str, Vec<&Session>> = BTreeMap::new();
    for s in snap.machines.iter().flat_map(|m| &m.sessions) {
        if let Some(p) = s.parent.as_deref() {
            kids.entry(p).or_default().push(s);
        }
    }
    let mut out: Vec<&Session> = Vec::new();
    // (data that names itself in a circle ends too: each chat's sub-chats are taken once)
    let mut next: Vec<&Session> = kids.remove(parent).unwrap_or_default();
    while let Some(s) = next.pop() {
        next.extend(kids.remove(s.key.as_str()).unwrap_or_default());
        if s.key != parent && !hidden.contains(&s.key) {
            out.push(s);
        }
    }
    out.sort_by(|a, b| {
        sub_rank(a, now).cmp(&sub_rank(b, now)).then(b.active.total_cmp(&a.active)).then(a.key.cmp(&b.key))
    });
    out
}

/// Which sub-chats the list shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SubFilter {
    #[default]
    All,
    Need,
    Working,
    Done,
}

impl SubFilter {
    pub const ALL: [SubFilter; 4] = [SubFilter::All, SubFilter::Need, SubFilter::Working, SubFilter::Done];
    pub fn name(self) -> &'static str {
        match self {
            SubFilter::All => "All",
            SubFilter::Need => crate::chat_states::NEED,
            SubFilter::Working => crate::chat_states::RUN,
            SubFilter::Done => "Done",
        }
    }
    pub fn takes(self, s: &Session, now: f64) -> bool {
        let col = Column::of(s.lamp(now));
        match self {
            SubFilter::All => true,
            SubFilter::Need => col == Column::Need,
            SubFilter::Working => col == Column::Run,
            SubFilter::Done => !matches!(col, Column::Need | Column::Run),
        }
    }
}

/// A sub-chat matches a search when every word is in its name, its computer's name or its agent's.
pub fn sub_matches(s: &Session, find: &str) -> bool {
    let agent = s.agent.as_deref().unwrap_or("claude");
    let text = format!("{} {} {agent}", s.topic, s.machine_label).to_lowercase();
    find.to_lowercase().split_whitespace().all(|w| text.contains(w))
}

/// Keeps rows where they were when the list opened, so working ones don't trade places under the pointer. One whose
/// state changes still moves to its part, and new ones go on top of theirs. `was`: the keys as they stood then.
pub fn hold_order(rows: &mut [&Session], was: &[String], now: f64) {
    let at: std::collections::HashMap<&str, usize> = was.iter().enumerate().map(|(i, k)| (k.as_str(), i + 1)).collect();
    rows.sort_by_key(|s| (sub_rank(s, now), at.get(s.key.as_str()).copied().unwrap_or(0)));
}

/// "3 sub-chats, 1 needs you, 1 working, 1 parked": the line over a group. The phones say the same.
pub fn subs_line(n: usize, asking: usize, working: usize, parked: usize) -> String {
    let mut out = if n == 1 { "1 sub-chat".to_string() } else { format!("{n} sub-chats") };
    match asking {
        0 => {}
        1 => out.push_str(", 1 needs you"),
        k => out.push_str(&format!(", {k} need you")),
    }
    for (k, word) in [(working, "working"), (parked, "parked")] {
        if k > 0 {
            out.push_str(&format!(", {k} {word}"));
        }
    }
    out
}

/// The same line for a card: when all of it is too long, what matters most stays.
pub fn subs_line_in(n: usize, asking: usize, working: usize, parked: usize, w: f32) -> String {
    let fits = |line: &String| line.len() as f32 * 6.2 <= w;
    let all = subs_line(n, asking, working, parked);
    if fits(&all) || asking + working == 0 {
        return all;
    }
    let less = subs_line(n, asking, working, 0);
    if fits(&less) || asking == 0 { less } else { subs_line(n, asking, 0, 0) }
}

fn working(s: &Session, now: f64) -> bool {
    matches!(s.lamp(now), Lamp::Run | Lamp::Stall)
}

/// Something that keeps a chat, and the tree it is in, on the board whatever is newer: it asks, works or is warm, or it
/// is starred or parked. Everything else is plain idle.
fn keeps(s: &Session, now: f64) -> bool {
    s.star || s.parked(now) || matches!(Column::of(s.lamp(now)), Column::Need | Column::Run | Column::Warm)
}

/// Resolve the entire fleet before selecting a lane. Hidden and sent parents break a tree.
pub fn tree_roots(snap: &Snapshot, now: f64, hidden: &HashSet<String>) -> BTreeMap<String, String> {
    let sessions: HashMap<_, _> = snap
        .machines
        .iter()
        .flat_map(|m| &m.sessions)
        .filter(|s| !hidden.contains(&s.key))
        .map(|s| (s.key.as_str(), s))
        .collect();
    resolve_roots(sessions.keys().copied(), |k| {
        let p = sessions.get(k)?.parent.as_deref()?;
        sessions.get(p).filter(|s| !in_sent_group(s, now)).map(|s| s.key.as_str())
    })
}

pub fn resolve_roots<'a>(
    keys: impl Iterator<Item = &'a str>,
    mut parent: impl FnMut(&'a str) -> Option<&'a str>,
) -> BTreeMap<String, String> {
    // An unfinished path and a cycle both resolve to None. Every key is visited at most once.
    let mut roots: HashMap<&str, Option<&str>> = HashMap::new();
    let mut path = Vec::new();
    let mut out = BTreeMap::new();
    for key in keys {
        let mut at = key;
        let root = loop {
            if let Some(&known) = roots.get(at) {
                break known;
            }
            roots.insert(at, None);
            path.push(at);
            let Some(next) = parent(at) else { break Some(at) };
            at = next;
        };
        for k in path.drain(..) {
            roots.insert(k, root);
            if let Some(p) = root.filter(|p| *p != k) {
                out.insert(k.to_owned(), p.to_owned());
            }
        }
    }
    out
}

/// Quiet rows per computer: the newest this many idle chats stay on the board, whatever their age; past it they are in
/// History. A tree in which every chat is plain idle is one of them, on its parent's computer, and goes to History
/// whole. A chat or a tree that `keeps` its place takes none of these.
pub const QUIET_KEEP: usize = 8;

/// Current sessions on one machine (not stale, not hidden), newest first.
pub fn current<'a>(snap: &'a Snapshot, machine: &str, hidden: &HashSet<String>) -> Vec<&'a Session> {
    snap.machine(machine)
        .map(|m| m.sessions.iter().filter(|s| !s.stale && !hidden.contains(&s.key)).collect())
        .unwrap_or_default()
}

/// The whole board. `only` limits it to one machine (a torn-off lane window).
pub fn build(snap: &Snapshot, now: f64, hidden: &HashSet<String>, only: Option<&str>) -> Board {
    let under = tree_roots(snap, now, hidden);
    let mut board = place(snap, now, hidden, only, &under);
    few_ask(&mut board, snap, &under, now);
    if let Some(lane) = board.lanes.first().filter(|_| only.is_some()) {
        let cards = if dark(snap, &lane.machine) { lane.waiting.len() } else { lane.cells[Column::Need.index()].len() };
        board.column_counts[Column::Need.index()] =
            cards as u32 + lane.more.iter().map(|(_, n)| n).sum::<u32>() + lane.rows_asking;
    }
    let trees: Vec<Vec<String>> = board.lanes.iter().map(|l| board.trees_off(snap, l)).collect();
    for (lane, keys) in board.lanes.iter_mut().zip(trees) {
        lane.trees = keys;
    }
    board
}

fn machine_of(key: &str) -> &str {
    key.split_once(':').map_or("", |(m, _)| m)
}

/// Leaves ASK_KEEP cards for the asking sub-chats of one chat, over all computers. The rest go into `Lane::more`, as one
/// number in the lane of the last card that stays. That number has all without a card, so the ones on an offline
/// computer too. With no card at all there is no line: one on an offline computer is in that lane's `waiting`.
fn few_ask(board: &mut Board, snap: &Snapshot, under: &BTreeMap<String, String>, now: f64) {
    if board.subs.is_empty() && board.lanes.iter().all(|l| !dark(snap, &l.machine)) {
        return;
    }
    let asking: HashSet<_> = snap
        .machines
        .iter()
        .flat_map(|m| &m.sessions)
        .filter(|s| Column::of(s.lamp(now)) == Column::Need)
        .map(|s| s.key.as_str())
        .collect();
    // by parent: its cards so far, and the lane of the last one that stays
    let mut cards: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for (i, lane) in board.lanes.iter_mut().enumerate().filter(|(_, l)| !dark(snap, &l.machine)) {
        lane.cells[Column::Need.index()].retain(|k| {
            let Some(p) = under.get(k) else { return true };
            let (n, at) = cards.entry(p.as_str()).or_default();
            *n += 1;
            if *n <= ASK_KEEP {
                *at = i;
            }
            *n <= ASK_KEEP
        });
    }
    for (p, (n, at)) in &cards {
        let all = board.under(p).iter().filter(|k| asking.contains(k.as_str())).count();
        let left = all.saturating_sub(*n.min(&ASK_KEEP));
        if left > 0 {
            board.lanes[*at].more.push((p.to_string(), left as u32));
        }
    }
    let waiting = |lane: &Lane| -> Vec<String> {
        if !dark(snap, &lane.machine) {
            return Vec::new();
        }
        let own = lane.cells[Column::Need.index()].iter().filter(|k| !under.contains_key(*k));
        let subs = board.subs.iter().filter(|(p, _)| !cards.contains_key(p.as_str())).flat_map(|(_, l)| l);
        own.chain(subs.filter(|k| machine_of(k) == lane.machine && asking.contains(k.as_str()))).cloned().collect()
    };
    let waiting: Vec<Vec<String>> = board.lanes.iter().map(waiting).collect();
    for (lane, keys) in board.lanes.iter_mut().zip(waiting) {
        lane.waiting = keys;
    }
    let covered: HashSet<_> = board.lanes.iter().flat_map(|l| &l.more).map(|(p, _)| p).collect();
    let waiting: HashSet<_> = board.lanes.iter().flat_map(|l| &l.waiting).collect();
    let shown: HashSet<_> =
        board.lanes.iter().filter(|l| !dark(snap, &l.machine)).flat_map(|l| l.cells.iter().flatten()).collect();
    let below: Vec<u32> = board
        .lanes
        .iter()
        .map(|lane| {
            lane.cells
                .iter()
                .flatten()
                .filter(|p| !covered.contains(*p))
                .flat_map(|p| board.under(p))
                .filter(|k| asking.contains(k.as_str()) && !shown.contains(*k) && !waiting.contains(*k))
                .count() as u32
        })
        .collect();
    for (lane, n) in board.lanes.iter_mut().zip(below) {
        lane.rows_asking = n;
    }
}

/// An offline computer's lane says so in one sentence, and draws none of its chats but the ones in `Lane::trees`.
fn dark(snap: &Snapshot, machine: &str) -> bool {
    snap.machine(machine).is_some_and(|m| m.is_offline())
}

fn place(
    snap: &Snapshot,
    now: f64,
    hidden: &HashSet<String>,
    only: Option<&str>,
    under: &BTreeMap<String, String>,
) -> Board {
    let mut board = Board { column_counts: vec![0; 5], ..Default::default() };
    let mut subs: BTreeMap<String, Vec<&Session>> = BTreeMap::new();
    for s in snap.machines.iter().flat_map(|m| &m.sessions) {
        if let Some(p) = under.get(&s.key) {
            subs.entry(p.clone()).or_default().push(s);
        }
    }
    // Asking, working, then the newest. Working ones keep one order, or they'd trade places all day.
    for list in subs.values_mut().filter(|list| list.len() > 1) {
        let mut ranked: Vec<_> = list.iter().map(|&s| (sub_rank(s, now), s)).collect();
        ranked.sort_unstable_by(|(ra, a), (rb, b)| {
            let by_age = if *ra == 2 { b.active.total_cmp(&a.active) } else { std::cmp::Ordering::Equal };
            ra.cmp(rb).then(by_age).then(a.key.cmp(&b.key))
        });
        for (slot, (_, s)) in list.iter_mut().zip(ranked) {
            *slot = s;
        }
    }
    // A chat is as recent as the newest of its sub-chats, so it stays on the board while they do.
    let last = |s: &Session| subs.get(&s.key).into_iter().flatten().map(|x| x.active).fold(s.active, f64::max);
    // A tree is here for as long as one of its chats would be. A sub-chat nobody used for days keeps nothing.
    let kids = |s: &Session| subs.get(&s.key).into_iter().flatten().copied();
    let here = |s: &Session| subs.contains_key(&s.key) && (keeps(s, now) || kids(s).any(|x| !x.stale || keeps(x, now)));
    let stays = |s: &Session| keeps(s, now) || kids(s).any(|x| keeps(x, now));
    for m in snap.machines.iter().filter(|m| only.is_none_or(|o| o == m.name)) {
        let mut all = current(snap, &m.name, hidden);
        all.retain(|s| !under.contains_key(&s.key) || Column::of(s.lamp(now)) == Column::Need);
        all.extend(m.sessions.iter().filter(|s| {
            s.stale && !hidden.contains(&s.key) && (s.needs_you(now) || (here(s) && !under.contains_key(&s.key)))
        }));
        // A torn-off lane uses the same columns for every matching tree. Include its
        // parent and questions from other computers, leaving other descendants nested.
        if let Some(machine) = only {
            let roots: HashSet<_> = m.sessions.iter().filter_map(|s| under.get(&s.key)).collect();
            let away = snap.machines.iter().filter(|x| x.name != machine).flat_map(|x| &x.sessions);
            all.extend(away.filter(|s| {
                roots.contains(&s.key)
                    || under.get(&s.key).is_some_and(|p| {
                        (machine_of(p) == machine || roots.contains(p)) && Column::of(s.lamp(now)) == Column::Need
                    })
            }));
            all.sort_by(|a, b| b.active.total_cmp(&a.active));
        }
        // Tasks a chat sent are not the person's chats: they leave the columns and the counts for one line of
        // their own, and leave that too once they are finished and old (Session::sent_on_board).
        let (sent, cur): (Vec<&Session>, Vec<&Session>) = all.into_iter().partition(|s| in_sent_group(s, now));
        let mut sent: Vec<&Session> = sent.into_iter().filter(|s| s.sent_on_board(now)).collect();
        sent.sort_by(|a, b| working(b, now).cmp(&working(a, now)).then(b.active.total_cmp(&a.active)));
        let mut cells: Vec<Vec<&Session>> = vec![Vec::new(); 5];
        for s in &cur {
            cells[Column::of(s.lamp(now)).index()].push(s);
        }
        // Quiet keeps a computer's QUIET_KEEP newest idle chats however old they are: one last used three days ago
        // stays until QUIET_KEEP newer ones push it to History. Older chats (stale) fill in behind the recent ones. The
        // ones that stay whatever is newer are on top of that number, each at its age.
        let quiet_shown = {
            let q = &mut cells[Column::Quiet.index()];
            let newest = |a: &&Session, b: &&Session| last(b).total_cmp(&last(a));
            let (mut shown, mut plain): (Vec<&Session>, Vec<&Session>) =
                q.drain(..).partition(|s| s.machine != m.name || stays(s));
            plain.sort_by(newest);
            if plain.len() < QUIET_KEEP {
                let rest = |s: &&Session| {
                    s.stale
                        && !s.is_sent()
                        && !s.needs_you(now)
                        && !hidden.contains(&s.key)
                        && !under.contains_key(&s.key)
                        && !here(s)
                };
                let mut old: Vec<&Session> = m.sessions.iter().filter(rest).collect();
                old.sort_by(newest);
                old.truncate(QUIET_KEEP - plain.len());
                plain.append(&mut old);
            }
            let more = plain.split_off(plain.len().min(QUIET_KEEP));
            shown.append(&mut plain);
            shown.sort_by(newest);
            let n = shown.len();
            q.append(&mut shown);
            q.extend(more);
            // (a window of one lane shows them all)
            if only.is_some() { q.len() } else { n }
        };
        // Warm: the one about to go cold first.
        cells[Column::Warm.index()].sort_by_key(|s| s.cache_left(now));
        for (i, c) in cells.iter().enumerate() {
            board.column_counts[i] += c.len() as u32;
        }
        board.cold_ctx += cells[Column::Cold.index()].iter().map(|s| s.ctx).sum::<u64>();
        board.lanes.push(Lane {
            machine: m.name.clone(),
            cells: cells.iter().map(|c| c.iter().map(|s| s.key.clone()).collect()).collect(),
            tally: tally(cur.iter().copied(), now),
            sent_working: sent.iter().filter(|s| working(s, now)).count() as u32,
            sent: sent.iter().map(|s| s.key.clone()).collect(),
            more: Vec::new(),
            rows_asking: 0,
            waiting: Vec::new(),
            quiet_shown,
            trees: Vec::new(),
        });
    }
    // (one whose parent is in History is there with it)
    let on: HashSet<&String> = board.lanes.iter().flat_map(|l| l.cells.iter().flatten()).collect();
    subs.retain(|p, _| on.contains(p));
    board.subs = subs.into_iter().map(|(k, v)| (k, v.iter().map(|s| s.key.clone()).collect())).collect();
    board
}

impl Board {
    pub fn lane(&self, machine: &str) -> Option<&Lane> {
        self.lanes.iter().find(|l| l.machine == machine)
    }
    /// The sub-chats drawn under a chat.
    pub fn under(&self, key: &str) -> &[String] {
        self.subs.get(key).map(Vec::as_slice).unwrap_or(&[])
    }
    /// Whether a sub-chat that asks has a card in Needs you, or a part in the line under its chat's cards.
    fn in_needs(&self, snap: &Snapshot, parent: &str, key: &str) -> bool {
        self.card_at(key).is_some_and(|(i, _, _)| !dark(snap, &self.lanes[i].machine))
            || self.lanes.iter().any(|l| l.more.iter().any(|(p, _)| p == parent))
    }
    /// The sub-chats that need the person and are only rows under chats of this lane (`Lane::rows_asking`).
    pub fn asking_rows(&self, snap: &Snapshot, lane: &Lane, now: f64) -> Vec<String> {
        let kids = lane.cells.iter().flatten().flat_map(|p| self.under(p).iter().map(move |k| (p, k)));
        let waits = |k: &String| self.lane(machine_of(k)).is_some_and(|l| l.waiting.contains(k));
        let only_row = |(p, k): &(&String, &String)| asks(snap, k, now) && !self.in_needs(snap, p, k) && !waits(k);
        kids.filter(only_row).map(|(_, k)| k.clone()).collect()
    }
    /// Every retained tree stays visible, even when all its computers are offline.
    fn trees_off(&self, snap: &Snapshot, lane: &Lane) -> Vec<String> {
        if !dark(snap, &lane.machine) {
            return Vec::new();
        }
        let (quiet, rest) = lane.cells.split_last().expect("five columns");
        let shown = rest.iter().flatten().chain(&quiet[..lane.quiet_shown]);
        shown.filter(|p| !self.under(p).is_empty()).cloned().collect()
    }
    /// How many chats of an offline lane only its sentence tells of: not the ones in `Lane::trees`, and not a sub-chat
    /// that asks, which is a row under its chat.
    pub fn in_sentence(&self, lane: &Lane) -> usize {
        lane.cells.iter().flatten().filter(|k| !lane.trees.contains(k) && self.parent_of(k).is_none()).count()
    }
    /// The chat whose tree `key` is a row of.
    pub fn parent_of(&self, key: &str) -> Option<&str> {
        self.subs.iter().find(|(_, v)| v.iter().any(|k| k == key)).map(|(p, _)| p.as_str())
    }
    /// Where a key sits: (lane index, column, row). A sub-chat with no card of its own sits where its parent does.
    pub fn locate(&self, key: &str) -> Option<(usize, Column, usize)> {
        self.card_at(key).or_else(|| self.card_at(self.parent_of(key)?))
    }
    fn card_at(&self, key: &str) -> Option<(usize, Column, usize)> {
        for (li, lane) in self.lanes.iter().enumerate() {
            for (ci, cell) in lane.cells.iter().enumerate() {
                if let Some(r) = cell.iter().position(|k| k == key) {
                    return Some((li, Column::ALL[ci], r));
                }
            }
        }
        None
    }
    /// Reading order for j/k: lane by lane, column by column, `cap(column)` rows per cell unless the lane is open,
    /// folded lanes skipped. Sub-chats aren't in it: the view adds the rows it shows.
    pub fn order(&self, cap: impl Fn(Column) -> usize, open: &HashSet<String>, shut: &HashSet<String>) -> Vec<String> {
        let mut out = Vec::new();
        for lane in &self.lanes {
            if shut.contains(&lane.machine) {
                continue;
            }
            for (ci, cell) in lane.cells.iter().enumerate() {
                let n = if open.contains(&lane.machine) { cell.len() } else { cell.len().min(cap(Column::ALL[ci])) };
                out.extend(cell[..n].iter().cloned());
            }
        }
        out
    }
    /// h/l: the nearest non-empty column in `dir` within the same lane, keeping the row when it can.
    pub fn across(&self, key: Option<&str>, dir: i32) -> Option<String> {
        let (li, col, row) = match key.and_then(|k| self.locate(k)) {
            Some((li, c, r)) => (li, c.index() as i32, r),
            None => (0, -1, 0),
        };
        let lane = self.lanes.get(li)?;
        let mut i = col + dir;
        while (0..5).contains(&i) {
            let cell = &lane.cells[i as usize];
            if !cell.is_empty() {
                return Some(cell[row.min(cell.len() - 1)].clone());
            }
            i += dir;
        }
        None
    }
}

/// True when the fleet has at most one computer: the board hides computer grouping and computer badges (#228).
pub fn hide_computers(snap: &Snapshot) -> bool {
    snap.machines.len() <= 1
}

/// One project row on the project-grouped board (#228).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectLane {
    #[serde(default)]
    pub sent: Vec<String>,
    #[serde(default)]
    pub more: Vec<(String, u32)>,
    pub id: String,
    pub name: String,
    /// Machine names that have a copy of this project or a chat in it.
    pub machines: Vec<String>,
    /// Human labels of `machines`.
    pub machine_labels: Vec<String>,
    /// When the fleet has multiple computers and this project only lives on one, that computer's label.
    pub only_on: Option<String>,
    /// First known relative folder address for starting a new chat in this project.
    pub folder: String,
    /// Session keys per column, in display order.
    pub cells: Vec<Vec<String>>,
    pub tally: Tally,
    #[serde(default)]
    pub quiet_shown: usize,
}

impl ProjectLane {
    /// A project folder belongs to its computer. Auto accepts a folder name but cannot
    /// distinguish two unrelated copies with that name.
    pub fn start_copy(&self, snap: &Snapshot) -> Option<(String, String)> {
        let project = snap.projects.iter().find(|p| p.id == self.id)?;
        let copy = project
            .copies
            .iter()
            .filter(|c| !c.folder.is_empty() && snap.machine(&c.machine).is_some())
            .min_by_key(|c| snap.machine(&c.machine).is_none_or(|m| m.is_offline()))?;
        Some((copy.machine.clone(), copy.folder.clone()))
    }
}

/// Board grouped by canonical project instead of by computer (#228).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectBoard {
    pub lanes: Vec<ProjectLane>,
    pub column_counts: Vec<u32>,
    pub cold_ctx: u64,
    #[serde(default)]
    pub subs: BTreeMap<String, Vec<String>>,
}

impl ProjectBoard {
    /// The same row order for drawing, arrow keys and scrolling to a selected chat.
    pub fn navigation(&self, snap: &Snapshot, now: f64) -> Board {
        let lanes = self
            .lanes
            .iter()
            .map(|p| Lane {
                machine: format!("project:{}", p.id),
                cells: p.cells.clone(),
                tally: p.tally.clone(),
                quiet_shown: p.quiet_shown,
                sent: p.sent.clone(),
                sent_working: p.sent.iter().filter(|k| snap.session(k).is_some_and(|s| working(s, now))).count() as u32,
                more: p.more.clone(),
                rows_asking: 0,
                waiting: Vec::new(),
                trees: Vec::new(),
            })
            .collect();
        Board { lanes, column_counts: self.column_counts.clone(), cold_ctx: self.cold_ctx, subs: self.subs.clone() }
    }
}

/// Groups the current board's chats by canonical project across all computers (#228).
/// Chats on different computers that belong to the same project appear in one project lane.
pub fn build_by_project(snap: &Snapshot, now: f64, hidden: &HashSet<String>) -> ProjectBoard {
    let base = build(snap, now, hidden, None);
    // Look up each chat once instead of scanning a computer's chats again for every sort comparison.
    // Snapshot::session takes the first (newest) row if a computer lists a chat twice.
    let chats: HashMap<_, _> =
        snap.machines.iter().flat_map(|m| &m.sessions).rev().map(|s| (s.key.as_str(), s)).collect();
    let session = |key: &str| chats.get(key).copied();
    let mut proj_by_id: HashMap<&str, &crate::api::ApiProjectSummary> = HashMap::new();
    for p in &snap.projects {
        if !p.id.is_empty() {
            proj_by_id.insert(p.id.as_str(), p);
        }
    }
    struct Acc {
        id: String,
        name: String,
        machines: Vec<String>,
        folder: String,
        cells: Vec<Vec<String>>,
        sessions: Vec<String>,
        sent: Vec<String>,
        latest: f64,
    }
    let mut accs: BTreeMap<String, Acc> = BTreeMap::new();
    let roots: HashMap<_, _> =
        base.subs.iter().flat_map(|(p, kids)| kids.iter().map(move |k| (k.as_str(), p.as_str()))).collect();
    let more: HashMap<_, _> = base.lanes.iter().flat_map(|l| &l.more).cloned().collect();
    for lane in &base.lanes {
        for (col_idx, keys) in lane.cells.iter().chain(std::iter::once(&lane.sent)).enumerate() {
            let lim = if col_idx == Column::Quiet.index() { lane.quiet_shown.min(keys.len()) } else { keys.len() };
            for k in keys.iter().take(lim) {
                let Some(chat) = session(k) else { continue };
                if dark(snap, &lane.machine) && roots.get(k.as_str()).is_some_and(|p| more.contains_key(*p)) {
                    continue; // already counted in the parent's remaining questions
                }
                let s = roots.get(k.as_str()).and_then(|root| session(root)).unwrap_or(chat);
                let (pid, pname, pfolder) = if let Some(id) = s.project_id.as_deref() {
                    let meta = proj_by_id.get(id).copied();
                    let name = meta.map(|m| m.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| {
                        if s.project.is_empty() { s.folder_short.clone() } else { s.project.clone() }
                    });
                    let folder = meta
                        .and_then(|m| m.copies.first().map(|c| c.folder.clone()))
                        .unwrap_or_else(|| s.folder_addr.clone());
                    (id.to_string(), name, folder)
                } else {
                    ("general".to_string(), "No project".to_string(), String::new())
                };
                let entry = accs.entry(pid.clone()).or_insert_with(|| {
                    let mut machines = Vec::new();
                    if let Some(meta) = proj_by_id.get(pid.as_str()) {
                        for c in &meta.copies {
                            if !c.machine.is_empty() && !machines.contains(&c.machine) {
                                machines.push(c.machine.clone());
                            }
                        }
                    }
                    Acc {
                        id: pid,
                        name: pname,
                        machines,
                        folder: pfolder,
                        cells: vec![Vec::new(); 5],
                        sessions: Vec::new(),
                        sent: Vec::new(),
                        latest: 0.0,
                    }
                });
                if !entry.machines.contains(&s.machine) {
                    entry.machines.push(s.machine.clone());
                }
                if !entry.machines.contains(&chat.machine) {
                    entry.machines.push(chat.machine.clone());
                }
                if col_idx == lane.cells.len() {
                    entry.sent.push(k.clone());
                } else {
                    entry.cells[col_idx].push(k.clone());
                }
                entry.sessions.push(k.clone());
                entry.latest = entry.latest.max(chat.active);
            }
        }
    }
    let multi = snap.machines.len() > 1;
    let mut ranked: Vec<(u32, u32, f64, ProjectLane)> = accs
        .into_values()
        .map(|mut a| {
            for cell in &mut a.cells {
                cell.sort_by(|x, y| {
                    let ax = session(x).map_or(0.0, |s| s.active);
                    let ay = session(y).map_or(0.0, |s| s.active);
                    ay.total_cmp(&ax).then_with(|| x.cmp(y))
                });
            }
            let sess_refs: Vec<&Session> = a.sessions.iter().filter_map(|k| session(k)).collect();
            let t = tally(sess_refs, now);
            let machine_labels: Vec<String> =
                a.machines.iter().map(|m| snap.label_of(m).unwrap_or_else(|| m.clone())).collect();
            let only_on = if multi && machine_labels.len() == 1 { machine_labels.first().cloned() } else { None };
            let quiet_shown = a.cells[Column::Quiet.index()].len();
            a.sent.sort_by_key(|k| !session(k).is_some_and(|s| working(s, now)));
            let lane = ProjectLane {
                sent: a.sent,
                more: a.sessions.iter().filter_map(|k| more.get(k).map(|n| (k.clone(), *n))).collect(),
                id: a.id,
                name: a.name,
                machines: a.machines,
                machine_labels,
                only_on,
                folder: a.folder,
                cells: a.cells,
                tally: t.clone(),
                quiet_shown,
            };
            (t.need, t.run, a.latest, lane)
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.total_cmp(&a.2))
            .then_with(|| a.3.name.to_lowercase().cmp(&b.3.name.to_lowercase()))
    });
    ProjectBoard {
        lanes: ranked.into_iter().map(|(_, _, _, l)| l).collect(),
        column_counts: base.column_counts,
        cold_ctx: base.cold_ctx,
        subs: base.subs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::normalize;

    const NOW: f64 = 1_790_000_000.;

    /// A chat: (computer, id, its state, seconds since it was used, its parent).
    type Chat = (&'static str, &'static str, &'static str, f64, Option<(&'static str, &'static str)>);

    fn snap(chats: &[Chat]) -> Snapshot {
        let machines: Vec<serde_json::Value> = ["studio", "laptop"]
            .iter()
            .map(|m| {
                let rows: Vec<serde_json::Value> = chats
                    .iter()
                    .filter(|c| c.0 == *m)
                    .map(|(_, sid, state, ago, parent)| {
                        serde_json::json!({
                            "sid": sid, "title": sid, "folder": "", "mtime": NOW - ago, "active": NOW - ago, "ctx": 1000,
                            "activity": state, "cache": "unknown", "kind": "background", "status": "idle",
                            "stale": *ago > 200_000., "started_by": if parent.is_some() { "chat" } else { "you" },
                            "parent": parent.map(|(m, s)| serde_json::json!({"machine": m, "sid": s})),
                        })
                    })
                    .collect();
                serde_json::json!({"name": m, "label": m, "online": true, "updated": NOW, "sessions": rows})
            })
            .collect();
        normalize(&serde_json::from_value(serde_json::json!({"now": NOW, "machines": machines})).unwrap(), NOW)
    }
    fn on(s: &Snapshot) -> Board {
        build(s, NOW, &HashSet::new(), None)
    }
    const BOSS: Option<(&str, &str)> = Some(("studio", "boss"));

    #[test]
    fn sub_chats_leave_the_columns_and_sit_under_their_parent() {
        let b = on(&snap(&[
            ("studio", "boss", "working", 10., None),
            ("studio", "old", "quiet", 900., BOSS),
            ("studio", "b-works", "working", 5., BOSS),
            ("studio", "a-works", "working", 50., BOSS),
            ("laptop", "far", "quiet", 60., BOSS),
        ]));
        assert_eq!(b.under("studio:boss"), ["studio:a-works", "studio:b-works", "laptop:far", "studio:old"]);
        assert_eq!(b.column_counts, [0, 1, 0, 0, 0]);
        assert_eq!((b.lanes[0].tally.n, b.lanes[1].tally.n), (1, 0));
        assert_eq!(b.locate("laptop:far"), Some((0, Column::Run, 0)), "it is where its parent is");
        assert_eq!(b.parent_of("laptop:far"), Some("studio:boss"));
    }

    #[test]
    fn large_tree_counts_match_individual_rows() {
        let mut s = snap(&[("studio", "boss", "working", 1., None), ("studio", "sub", "needs", 2., BOSS)]);
        let sessions = &mut s.machines.iter_mut().find(|m| m.name == "studio").unwrap().sessions;
        let child = sessions.iter().find(|c| c.sid == "sub").unwrap().clone();
        sessions.retain(|c| c.sid != "sub");
        for i in 0..999 {
            let mut c = child.clone();
            c.sid = format!("child{i}");
            c.key = format!("studio:{}", c.sid);
            sessions.push(c);
        }
        let board = on(&s);
        assert_eq!(board.under("studio:boss").len(), 999);
        for lane in &board.lanes {
            assert_eq!(lane.rows_asking as usize, board.asking_rows(&s, lane, NOW).len());
        }
    }

    #[test]
    fn six_old_questions_stay_in_needs_you_once() {
        let chats = ["a", "b", "c", "d", "e", "f"].map(|id| ("studio", id, "needs", 300_000., None));
        let s = snap(&chats);
        assert_eq!(s.needs_count(NOW, None, |_| false), 6);
        assert_eq!(on(&s).column_counts, [6, 0, 0, 0, 0]);
        let hidden = HashSet::from(["studio:a".to_string()]);
        assert_eq!(build(&s, NOW, &hidden, None).column_counts[0], 5);
    }

    #[test]
    fn every_child_agent_routes_questions_to_its_own_computer_and_parent() {
        for parent in ["claude", "codex"] {
            for child in ["claude", "codex", "antigravity"] {
                let mut s = snap(&[("studio", "boss", "quiet", 10., None), ("laptop", "asks", "needs", 5., BOSS)]);
                for chat in s.machines.iter_mut().flat_map(|m| &mut m.sessions) {
                    chat.agent = Some(if chat.sid == "boss" { parent } else { child }.into());
                }
                let b = on(&s);
                assert_eq!(b.under("studio:boss"), ["laptop:asks"]);
                assert_eq!(b.locate("laptop:asks"), Some((1, Column::Need, 0)));
                let list = subs_of(&s, NOW, &HashSet::new(), "studio:boss");
                assert_eq!(list.len(), 1);
                assert_eq!(list[0].agent.as_deref(), Some(child));
                assert_eq!(list[0].key, "laptop:asks");
                assert_eq!(subs_count(list.iter().copied(), NOW).0, 1);
            }
        }
    }

    #[test]
    fn a_sub_chat_that_asks_is_in_needs_you_as_well() {
        let b = on(&snap(&[("studio", "boss", "quiet", 10., None), ("laptop", "asks", "needs", 5., BOSS)]));
        assert_eq!(b.under("studio:boss"), ["laptop:asks"]);
        assert_eq!(b.locate("laptop:asks"), Some((1, Column::Need, 0)));
        assert_eq!(b.column_counts[0], 1, "and it counts once");
    }

    #[test]
    fn a_sub_chat_that_asks_shows_once_when_its_parent_asks_too() {
        let rows = |boss: &'static str| {
            let s = snap(&[
                ("studio", "boss", boss, 10., None),
                ("laptop", "asks", "needs", 5., BOSS),
                ("studio", "works", "working", 5., BOSS),
            ]);
            let b = on(&s);
            assert_eq!(b.locate("laptop:asks"), Some((1, Column::Need, 0)), "its card is there either way");
            subs_rows(&b, &s, "studio:boss", NOW).to_vec()
        };
        assert_eq!(rows("needs"), ["studio:works"]);
        assert_eq!(rows("quiet"), ["laptop:asks", "studio:works"]);
    }

    #[test]
    fn a_sub_chat_without_its_parent_is_a_chat_like_any_other() {
        let s = snap(&[
            ("studio", "boss", "quiet", 10., None),
            ("studio", "sub", "working", 5., BOSS),
            ("laptop", "far", "working", 5., BOSS),
            ("studio", "lost", "working", 5., Some(("studio", "nobody"))),
        ]);
        assert!(on(&s).locate("studio:lost").is_some_and(|x| x.1 == Column::Run));
        let hidden = build(&s, NOW, &HashSet::from(["studio:boss".to_string()]), None);
        assert!(hidden.subs.is_empty());
        assert_eq!(hidden.column_counts[Column::Run.index()], 3);
        let window = build(&s, NOW, &HashSet::new(), Some("laptop"));
        assert!(window.lanes[0].cells[Column::Run.index()].is_empty());
    }

    #[test]
    fn a_parent_on_an_offline_computer_keeps_its_tree() {
        let mut chats: Vec<Chat> = vec![
            ("studio", "boss", "quiet", 10., None),
            ("studio", "sub", "working", 5., BOSS),
            ("laptop", "far", "working", 5., BOSS),
            ("laptop", "asks", "needs", 5., BOSS),
            ("studio", "alone", "quiet", 10., None),
            ("studio", "home", "quiet", 10., Some(("studio", "alone"))),
        ];
        let off = |chats: &[Chat], only: Option<&str>| {
            let mut s = snap(chats);
            s.machines[0].online = Some(false);
            build(&s, NOW, &HashSet::new(), only)
        };
        let b = off(&chats, None);
        assert_eq!(b.under("studio:boss"), ["laptop:asks", "laptop:far", "studio:sub"]);
        assert_eq!(b.lanes[0].trees, ["studio:boss", "studio:alone"]);
        assert_eq!(b.lanes[1].cells.iter().flatten().collect::<Vec<_>>(), ["laptop:asks"], "only the card");
        assert_eq!(b.in_sentence(&b.lanes[0]), 0);
        assert_eq!(off(&chats, Some("studio")).lanes[0].trees, ["studio:boss", "studio:alone"]);
        let mut asks = chats.clone();
        asks.push(("studio", "here", "needs", 5., BOSS));
        let b = off(&asks, None);
        assert_eq!(b.lanes[0].cells[Column::Need.index()], ["studio:here"]);
        assert_eq!(b.in_sentence(&b.lanes[0]), 0, "one that asks shows under boss");
        // A hundred quiet ones on the computer that is there are no rows of their own either.
        chats.truncate(1);
        chats.extend((0..100).map(|i| ("laptop", &*format!("s{i}").leak(), "quiet", 60. + i as f64, BOSS)));
        let b = off(&chats, None);
        assert!(b.lanes[1].cells.iter().all(Vec::is_empty));
        assert_eq!((b.lanes[0].trees.len(), b.under("studio:boss").len()), (1, 100));
    }

    #[test]
    fn offline_children_still_have_a_visible_tree() {
        let mut s = snap(&[("studio", "boss", "quiet", 10., None), ("laptop", "a", "working", 2., BOSS)]);
        for m in &mut s.machines {
            m.online = Some(false);
        }
        let b = on(&s);
        assert_eq!(b.lanes[0].trees, ["studio:boss"]);
        assert_eq!(b.under("studio:boss"), ["laptop:a"]);
    }

    #[test]
    fn a_lane_includes_the_whole_chain_from_either_end() {
        let s = snap(&[
            ("studio", "boss", "quiet", 10., None),
            ("laptop", "a", "quiet", 5., BOSS),
            ("studio", "b", "working", 2., Some(("laptop", "a"))),
        ]);
        let lane = |m| build(&s, NOW, &HashSet::new(), Some(m));
        assert_eq!(lane("studio").under("studio:boss"), ["studio:b", "laptop:a"]);
        assert_eq!(lane("laptop").under("studio:boss"), ["studio:b", "laptop:a"]);
    }

    #[test]
    fn each_matching_lane_keeps_the_tree_and_counts_its_questions_once() {
        let s = snap(&[
            ("studio", "boss", "quiet", 40., None),
            ("laptop", "run", "working", 20., BOSS),
            ("laptop", "ask", "needs", 10., Some(("laptop", "run"))),
            ("laptop", "idle", "quiet", 5., BOSS),
        ]);
        for only in [None, Some("studio"), Some("laptop")] {
            let b = build(&s, NOW, &HashSet::new(), only);
            assert_eq!(b.under("studio:boss"), ["laptop:ask", "laptop:run", "laptop:idle"]);
            assert_eq!(b.column_counts, [1, 0, 0, 0, 1]);
            for lane in &b.lanes {
                assert_eq!(lane.rows_asking as usize, b.asking_rows(&s, lane, NOW).len());
            }
            assert_eq!(b.lanes.iter().map(|l| l.quiet_shown).sum::<usize>(), 1);
        }
        let mut chats = vec![("studio", "boss", "quiet", 1., None), ("laptop", "idle", "quiet", 2., BOSS)];
        for id in ["a", "b", "c", "d", "e", "f", "g", "h"] {
            chats.push(("laptop", id, "quiet", 300_000., None));
        }
        let b = build(&snap(&chats), NOW, &HashSet::new(), Some("laptop"));
        assert_eq!(b.lanes[0].quiet_shown, QUIET_KEEP + 1);
    }

    #[test]
    fn a_deep_chain_looks_up_each_parent_once() {
        let ids: Vec<_> = (0..600).map(|i| i.to_string()).collect();
        let mut visits = 0;
        let roots = resolve_roots(ids.iter().rev().map(String::as_str), |k| {
            visits += 1;
            k.parse::<usize>().unwrap().checked_sub(1).map(|i| ids[i].as_str())
        });
        assert_eq!(visits, ids.len());
        assert_eq!(roots.len(), 599);
        assert!(roots.values().all(|k| k == "0"));
    }

    #[test]
    fn deeper_or_circular_parents_never_lose_a_chat() {
        let b = on(&snap(&[
            ("studio", "boss", "quiet", 10., None),
            ("studio", "sub", "quiet", 5., BOSS),
            ("studio", "subsub", "quiet", 6., Some(("studio", "sub"))),
            ("studio", "x", "quiet", 7., Some(("studio", "y"))),
            ("studio", "y", "quiet", 8., Some(("studio", "x"))),
        ]));
        assert_eq!(b.under("studio:boss"), ["studio:sub", "studio:subsub"]);
        assert_eq!(b.lanes[0].cells[Column::Quiet.index()], ["studio:boss", "studio:x", "studio:y"]);
    }

    #[test]
    fn a_quiet_parent_stays_while_its_sub_chats_are_in_use() {
        let names: Vec<&'static str> = vec!["q0", "q1", "q2", "q3", "q4", "q5", "q6", "q7", "q8"];
        let mut chats: Vec<Chat> = names.iter().map(|n| ("studio", *n, "quiet", 100., None)).collect();
        chats.push(("studio", "boss", "quiet", 300_000., None));
        chats.push(("studio", "sub", "working", 5., BOSS));
        let b = on(&snap(&chats));
        assert_eq!(b.lanes[0].cells[Column::Quiet.index()][0], "studio:boss");
        assert_eq!(b.under("studio:boss"), ["studio:sub"]);
        // Both long quiet: the parent is in History, and so is the sub-chat.
        let n = chats.len();
        chats[n - 1] = ("studio", "sub", "quiet", 299_000., BOSS);
        assert!(on(&snap(&chats)).subs.is_empty());
        // Quiet for less long than the others are: past the rows that show, and the sub-chat went along.
        chats[n - 2] = ("studio", "boss", "quiet", 5000., None);
        chats[n - 1] = ("studio", "sub", "quiet", 4000., BOSS);
        let b = on(&snap(&chats));
        let q = &b.lanes[0].cells[Column::Quiet.index()];
        assert_eq!((q.len(), b.lanes[0].quiet_shown), (10, QUIET_KEEP));
        assert!(q[QUIET_KEEP..].contains(&"studio:boss".to_string()) && !q.contains(&"studio:sub".to_string()));
        assert_eq!(b.under("studio:boss"), ["studio:sub"]);
        // Anything but plain idle keeps the tree, on top of the ones that show.
        for (state, ago) in [("working", 4000.), ("held", 4000.), ("needs", 4000.), ("parked", 299_000.)] {
            chats[n - 1] = ("studio", "sub", state, ago, BOSS);
            let b = on(&snap(&chats));
            let lane = &b.lanes[0];
            assert_eq!(lane.quiet_shown, QUIET_KEEP + 1, "{state}");
            assert!(
                lane.cells[Column::Quiet.index()][..lane.quiet_shown].contains(&"studio:boss".to_string()),
                "{state}"
            );
        }
        chats[n - 1] = ("studio", "sub", "quiet", 299_000., BOSS);
        let mut s = snap(&chats);
        for m in &mut s.machines {
            m.sessions.iter_mut().filter(|x| x.sid == "sub").for_each(|x| x.star = true);
        }
        assert_eq!(on(&s).lanes[0].quiet_shown, QUIET_KEEP + 1, "starred");
    }

    #[test]
    fn starred_sent_parent_keeps_children() {
        let mut s = snap(&[("studio", "p", "quiet", 5., None), ("studio", "kid", "quiet", 4., Some(("studio", "p")))]);
        let p = s.machines.iter_mut().flat_map(|m| &mut m.sessions).find(|s| s.sid == "p").unwrap();
        p.star = true;
        p.sent = Some(Default::default());
        assert_eq!(on(&s).under("studio:p"), &["studio:kid".to_string()]);
    }

    #[test]
    fn a_hundred_sub_chats_of_a_quiet_parent_are_never_a_hundred_rows() {
        // The parent anywhere among the quiet chats, on this computer or the other one, its sub-chats on both.
        let ids: Vec<&'static str> = (0..100).map(|i| &*format!("s{i}").leak()).collect();
        let quiet: Vec<&'static str> = (0..12).map(|i| &*format!("q{i}").leak()).collect();
        for age in [1., 5000., 150_000., 300_000.] {
            for home in ["studio", "laptop"] {
                let boss = Some((home, "boss"));
                let mut chats: Vec<Chat> = vec![(home, "boss", "quiet", age, None)];
                chats.extend(quiet.iter().enumerate().map(|(i, q)| ("studio", *q, "quiet", 100. + i as f64, None)));
                for (i, id) in ids.iter().enumerate() {
                    chats.push((if i % 2 == 0 { "studio" } else { "laptop" }, *id, "quiet", age + i as f64, boss));
                }
                let b = on(&snap(&chats));
                let top: Vec<&String> = b.lanes.iter().flat_map(|l| l.cells.iter().flatten()).collect();
                assert!(top.iter().all(|k| !k.contains(":s")), "{home} {age}");
                assert!(
                    b.lanes.iter().all(|l| l.quiet_shown <= QUIET_KEEP),
                    "a tree is one row of its parent's computer"
                );
                assert_eq!(b.lane("laptop").unwrap().quiet_shown, (home == "laptop") as usize, "{home} {age}");
            }
        }
    }

    /// The made-up lists of chats that Android and the iPhone are tested with too (tests/fixtures).
    #[test]
    fn the_shared_fleets_stand_as_they_do_on_the_phones() {
        #[derive(Deserialize)]
        struct Fleet {
            off: Vec<String>,
            chats: Vec<(String, String, String, f64, String, String)>,
            under: BTreeMap<String, String>,
            lines: BTreeMap<String, String>,
            stays: Vec<String>,
        }
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tests/fixtures/sub_chat_fleets.json");
        let fleets: Vec<Fleet> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let (mut history, mut dark_trees) = (0, 0);
        for (run, f) in fleets.iter().enumerate() {
            let rows = |m: &str| -> Vec<serde_json::Value> {
                let row = |(_, sid, state, ago, parent, marks): &(String, String, String, f64, String, String)| {
                    let up = parent.split_once('/').map(|(m, s)| serde_json::json!({"machine": m, "sid": s}));
                    let warm = marks.contains('w');
                    serde_json::json!({
                        "sid": sid, "title": sid, "folder": "", "mtime": NOW - ago, "active": NOW - ago, "ctx": 1000,
                        "activity": state, "cache": if warm { "warm" } else { "unknown" },
                        "cold_at": warm.then_some(NOW + 1800.), "kind": "background", "status": "idle",
                        "stale": *ago > 200_000., "star": marks.contains('s'), "parent": up,
                        "sent": marks.contains('r').then(|| serde_json::json!({"machine": "alpha", "label": "Alpha", "sid": "zz"})),
                    })
                };
                f.chats.iter().filter(|c| c.0 == m).map(row).collect()
            };
            let machines: Vec<serde_json::Value> = ["alpha", "beta"]
                .iter()
                .map(|m| {
                    let online = !f.off.iter().any(|o| o == m);
                    serde_json::json!({"name": m, "label": m, "online": online, "updated": NOW, "sessions": rows(m)})
                })
                .collect();
            let s = serde_json::from_value(serde_json::json!({"now": NOW, "machines": machines})).unwrap();
            let s = normalize(&s, NOW);
            let key = |k: &String| k.replacen('/', ":", 1);
            let under: BTreeMap<String, String> = f.under.iter().map(|(k, p)| (key(k), key(p))).collect();
            assert_eq!(tree_roots(&s, NOW, &HashSet::new()), under, "fleet {run}");
            let b = on(&s);
            let shown = |l: &Lane| -> Vec<String> {
                let quiet = l.cells[Column::Quiet.index()][..l.quiet_shown].iter();
                l.cells[..Column::Quiet.index()].iter().flatten().chain(quiet).cloned().collect()
            };
            let top: Vec<String> = b.lanes.iter().flat_map(shown).collect();
            for (p, line) in &f.lines {
                let (p, stays) = (key(p), f.stays.contains(p));
                let subs = || under.iter().filter(|(_, x)| **x == p).map(|(k, _)| k);
                assert!(!stays || top.contains(&p), "fleet {run}: {p} stays");
                let cards: Vec<_> = subs().filter(|k| top.contains(*k)).collect();
                assert!(cards.iter().all(|k| asks(&s, k, NOW)), "fleet {run}: {p} is in one piece");
                if b.under(&p).is_empty() {
                    assert!(!stays && subs().all(|k| b.locate(k).is_none()), "fleet {run}: {p} is in History whole");
                    history += 1;
                    continue;
                }
                assert_eq!(b.under(&p).len(), subs().count(), "fleet {run}: {p}");
                let (need, run_, parked) = subs_count(b.under(&p).iter().filter_map(|k| s.session(k)), NOW);
                assert_eq!(&subs_line(b.under(&p).len(), need, run_, parked), line, "fleet {run}: {p}");
                history += !top.contains(&p) as usize;
            }
            for l in &b.lanes {
                let quiet = l.cells[Column::Quiet.index()][..l.quiet_shown].iter();
                let idle = |k: &&String| {
                    let own = s.session(k).is_some_and(|x| keeps(x, NOW));
                    !own && !b.under(k).iter().any(|x| s.session(x).is_some_and(|x| keeps(x, NOW)))
                };
                assert!(quiet.filter(idle).count() <= QUIET_KEEP, "fleet {run}");
                dark_trees += l.trees.len();
            }
        }
        assert!(history > 5 && dark_trees > 50, "the fleets have both: {history} {dark_trees}");
    }

    #[test]
    fn they_fold_once_none_is_open_unless_the_person_chose() {
        assert!(!subs_folded(None, 9, true));
        assert!(subs_folded(None, 9, false));
        assert!(subs_folded(None, 1, false));
        assert!(!subs_folded(Some(false), 9, false) && subs_folded(Some(true), 9, true));
        assert!(!subs_folded(Some(true), 1, true), "one alone at work has nothing to fold into");
        assert_eq!((sub_keep(900.), sub_keep(600.)), (3, 1));
        assert_eq!(subs_line_in(100, 3, 15, 2, 280.), "100 sub-chats, 3 need you, 15 working");
        assert_eq!(subs_line_in(100, 3, 15, 2, 190.), "100 sub-chats, 3 need you");
        assert_eq!(subs_line_in(100, 3, 15, 2, 400.), "100 sub-chats, 3 need you, 15 working, 2 parked");
        assert_eq!(subs_line_in(100, 0, 15, 2, 100.), "100 sub-chats, 15 working");
        assert_eq!(subs_line_in(3, 0, 0, 1, 50.), "3 sub-chats, 1 parked", "the only thing it has to say");
    }

    #[test]
    fn the_list_has_every_sub_chat_and_the_ones_that_ask_first() {
        let s = snap(&[
            ("studio", "boss", "working", 10., None),
            ("studio", "old", "quiet", 300_000., BOSS),
            ("laptop", "far", "working", 5., BOSS),
            ("studio", "asks", "needs", 50., BOSS),
            ("studio", "deep", "quiet", 900., Some(("laptop", "far"))),
            ("studio", "other", "quiet", 1., None),
        ]);
        let list = subs_of(&s, NOW, &HashSet::new(), "studio:boss");
        let ids = |l: &[&Session]| l.iter().map(|s| s.sid.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&list), ["asks", "far", "deep", "old"]);
        assert_eq!(subs_count(list.iter().copied(), NOW), (1, 1, 0));
        // the card counts the same ones
        assert_eq!(on(&s).under("studio:boss").len(), 4);
        assert_eq!(on(&s).under("studio:boss").last().unwrap(), "studio:old");
        let of = |f: SubFilter| ids(&list.iter().copied().filter(|s| f.takes(s, NOW)).collect::<Vec<_>>());
        assert_eq!((of(SubFilter::Need), of(SubFilter::Working)), (vec!["asks".to_string()], vec!["far".to_string()]));
        assert_eq!(of(SubFilter::Done), ["deep", "old"]);
        assert!(sub_matches(list[1], "LAPTOP far") && sub_matches(list[1], "") && !sub_matches(list[1], "far studio"));
        // rows stay put while the list is open, and a new one goes on top
        // a long chain is one tree, all of it in the list
        let names: Vec<&'static str> = (0..50).map(|i| &*format!("c{i:02}").leak()).collect();
        let chain = |i: usize| ("studio", names[i], "quiet", 10., (i > 0).then(|| ("studio", names[i - 1])));
        let deep = snap(&(0..50).map(chain).collect::<Vec<Chat>>());
        assert_eq!(subs_of(&deep, NOW, &HashSet::new(), "studio:c00").len(), 49);
        assert_eq!(on(&deep).under("studio:c00").len(), 49);
        let mut held = list.clone();
        hold_order(&mut held, &["studio:old".into(), "studio:asks".into(), "laptop:far".into()], NOW);
        assert_eq!(ids(&held), ["asks", "far", "deep", "old"]);
    }

    #[test]
    fn many_that_ask_are_two_cards_and_a_line() {
        let ids: Vec<&'static str> = (0..20).map(|i| &*format!("s{i}").leak()).collect();
        let mut chats: Vec<Chat> =
            vec![("studio", "boss", "working", 10., None), ("studio", "mine", "needs", 9., None)];
        chats.extend(
            ids.iter().enumerate().map(|(i, id)| (if i < 15 { "studio" } else { "laptop" }, *id, "needs", 60., BOSS)),
        );
        let b = on(&snap(&chats));
        assert_eq!(b.column_counts[0], 21, "the count has them all");
        let need = |m: &str| b.lane(m).unwrap().cells[0].clone();
        assert_eq!((need("studio").len(), need("laptop").len()), (3, 0));
        assert!(need("studio").contains(&"studio:mine".to_string()));
        assert_eq!(b.lane("studio").unwrap().more, [("studio:boss".to_string(), 18)], "one line, wherever they run");
        assert!(b.lane("laptop").unwrap().more.is_empty());
        // two of them: two cards, no line
        chats.truncate(4);
        assert!(on(&snap(&chats)).lanes.iter().all(|l| l.more.is_empty()));
    }

    #[test]
    fn every_chat_that_needs_you_has_a_place_on_the_board() {
        // Wherever the chat above is and however it does, however many ask on which computer, online or not, on the
        // whole board or in a window of one lane, folded or not, in a low window or a high one.
        let ids: Vec<&'static str> = (0..8).map(|i| &*format!("s{i}").leak()).collect();
        let quiet: Vec<&'static str> = (0..9).map(|i| &*format!("q{i}").leak()).collect();
        let mut tried = 0;
        for boss in ["working", "needs", "quiet", "old", "gone"] {
            for (here, there) in (0..4).flat_map(|a| (0..4).map(move |b| (a, b))) {
                let mut chats: Vec<Chat> = vec![("laptop", "alone", "needs", 60., None)];
                match boss {
                    "gone" => {}
                    // past the Quiet rows that show
                    "old" => {
                        chats.push(("studio", "boss", "quiet", 150_000., None));
                        chats.extend(quiet.iter().map(|q| ("studio", *q, "quiet", 1., None)));
                    }
                    _ => chats.push(("studio", "boss", boss, 10., None)),
                }
                for (i, id) in ids[..here + there].iter().enumerate() {
                    chats.push((if i < here { "studio" } else { "laptop" }, *id, "needs", 60. + i as f64, BOSS));
                }
                chats.push(("studio", "works", "working", 5., BOSS));
                chats.push(("laptop", "held", "held", 300_000., BOSS));
                for (on_a, on_b) in [(true, true), (true, false), (false, true), (false, false)] {
                    let mut s = snap(&chats);
                    s.machines[0].online = Some(on_a);
                    s.machines[1].online = Some(on_b);
                    for only in [None, Some("studio"), Some("laptop")] {
                        let b = build(&s, NOW, &HashSet::new(), only);
                        for (set, h) in [None, Some(true), Some(false)].into_iter().flat_map(|x| [(x, 500.), (x, 900.)])
                        {
                            let all = s.machines.iter().flat_map(|m| &m.sessions).filter(|x| asks(&s, &x.key, NOW));
                            // (an old one that still asks stays here too, whether or not the chat above it is known)
                            let all: Vec<_> = all
                                .filter(|x| {
                                    if boss != "gone" && (x.parent.is_some() || x.sid == "boss") {
                                        true // the tree has both a local worker and a held message elsewhere
                                    } else {
                                        only.is_none_or(|m| m == x.machine)
                                    }
                                })
                                .collect();
                            for x in &all {
                                let card = |k: &str| {
                                    b.card_at(k).is_some_and(|(i, _, _)| {
                                        s.machines.iter().any(|m| m.name == b.lanes[i].machine && !m.is_offline())
                                    })
                                };
                                let below = b.parent_of(&x.key).is_some_and(|p| {
                                    let d = subs_drawn(&b, &s, p, NOW, set, h);
                                    let line = b
                                        .lanes
                                        .iter()
                                        .any(|l| !dark(&s, &l.machine) && l.more.iter().any(|m| m.0 == p));
                                    let listed = d.folded && d.head || d.all;
                                    let drawn = card(p) || b.lanes.iter().any(|l| l.trees.iter().any(|k| k == p));
                                    line || drawn && (listed || d.rows.contains(&x.key))
                                });
                                let waits = b.lanes.iter().any(|l| l.waiting.contains(&x.key));
                                assert!(
                                    card(&x.key) || below || waits,
                                    "{} is nowhere: {boss} {here} {there} {on_a} {on_b} {only:?} {set:?} {h}",
                                    x.key
                                );
                                tried += 1;
                            }
                            // And each is in one number of the lanes, so a folded lane says it as well.
                            let said = |l: &Lane| {
                                let cards = if dark(&s, &l.machine) { l.waiting.len() } else { l.cells[0].len() };
                                cards + l.more.iter().map(|m| m.1 as usize).sum::<usize>() + l.rows_asking as usize
                            };
                            assert_eq!(
                                b.lanes.iter().map(said).sum::<usize>(),
                                all.len(),
                                "{boss} {here} {there} {on_a} {on_b} {only:?}"
                            );
                        }
                    }
                }
            }
        }
        assert!(tried > 5000, "{tried}");
    }

    #[test]
    fn one_that_asks_on_an_offline_computer_is_a_row_or_part_of_the_line() {
        let mut chats: Vec<Chat> = vec![("studio", "boss", "needs", 10., None), ("laptop", "far", "needs", 5., BOSS)];
        let off = |chats: &[Chat]| {
            let mut s = snap(chats);
            s.machines[1].online = Some(false);
            (on(&s), s)
        };
        let (b, s) = off(&chats);
        assert_eq!(subs_rows(&b, &s, "studio:boss", NOW), ["laptop:far"], "no card, so a row");
        assert_eq!((b.lanes[0].rows_asking, b.lanes[0].more.len()), (0, 0));
        assert_eq!(b.lanes[1].waiting, ["laptop:far"], "and its computer's lane says that one needs you");
        chats.push(("studio", "near", "needs", 5., BOSS));
        let (b, s) = off(&chats);
        assert!(subs_rows(&b, &s, "studio:boss", NOW).is_empty());
        assert_eq!(b.lanes[0].more, [("studio:boss".to_string(), 1)], "the line has it");
    }

    #[test]
    fn two_chats_with_a_hundred_each() {
        let ids: Vec<&'static str> = (0..200).map(|i| &*format!("s{i}").leak()).collect();
        let mut chats: Vec<Chat> =
            vec![("studio", "boss", "working", 10., None), ("studio", "b2", "working", 9., None)];
        for (i, id) in ids.iter().enumerate() {
            let state = if i % 50 < 2 {
                "needs"
            } else if i % 7 == 2 {
                "working"
            } else {
                "quiet"
            };
            chats.push(("studio", *id, state, 60. * i as f64, Some(("studio", if i < 100 { "boss" } else { "b2" }))));
        }
        let b = on(&snap(&chats));
        assert_eq!((b.under("studio:boss").len(), b.under("studio:b2").len()), (100, 100));
        assert_eq!(b.under("studio:boss")[..2], ["studio:s0", "studio:s1"], "the ones that ask come first");
        assert_eq!(b.column_counts, [8, 2, 0, 0, 0], "only the ones that ask have a card of their own");
    }

    #[test]
    fn project_placement_explains_only_copies_only_on_a_fleet() {
        for count in [1, 5] {
            let machines: Vec<_> = (0..count)
                .map(|i| {
                    serde_json::json!({
                        "name":format!("m{i}"),"label":format!("Box {i}"),"online":true,
                        "sessions":[{"sid":"same","title":"Build","folder":format!("p{i}"),"project":format!("p{i}"),
                            "kind":"background","activity":"working","status":"busy","active":NOW}]
                    })
                })
                .collect();
            let raw = serde_json::json!({"machines":machines,"now":NOW});
            let snap = crate::model::normalize(&serde_json::from_value(raw).unwrap(), NOW);
            assert_eq!(hide_computers(&snap), count == 1);
            let board = build_by_project(&snap, NOW, &HashSet::new());
            assert_eq!(board.lanes.len(), count);
            for lane in board.lanes {
                assert_eq!(lane.only_on.is_some(), count > 1);
            }
        }
    }

    #[test]
    fn project_board_groups_across_computers_and_marks_single_computer_projects() {
        let raw = serde_json::json!({
            "now": NOW,
            "projects": [
                {"id": "p-shared", "name": "switchboard", "copies": [
                    {"machine": "studio", "label": "Studio", "folder": "switchboard"},
                    {"machine": "laptop", "label": "Laptop", "folder": "work/switchboard"}
                ]},
                {"id": "p-solo", "name": "notes", "copies": [
                    {"machine": "studio", "label": "Studio", "folder": "notes"}
                ]}
            ],
            "machines": [
                {"name": "studio", "label": "Studio", "online": true, "sessions": [
                    {"sid": "a", "title": "UI work", "folder": "switchboard", "project": "p-shared", "activity": "working", "active": NOW - 10.0, "status": "busy"},
                    {"sid": "b", "title": "Draft notes", "folder": "notes", "project": "p-solo", "activity": "needs", "active": NOW - 5.0, "status": "waiting"}
                ]},
                {"name": "laptop", "label": "Laptop", "online": true, "sessions": [
                    {"sid": "c", "title": "Server tests", "folder": "work/switchboard", "project": "p-shared", "activity": "quiet", "active": NOW - 20.0, "status": "idle"}
                ]}
            ]
        });
        let s = crate::model::normalize(&serde_json::from_value(raw).unwrap(), NOW);
        assert!(!hide_computers(&s));
        let pb = build_by_project(&s, NOW, &HashSet::new());
        assert_eq!(pb.lanes.len(), 2);
        // Project with Needs you sorts first and reports Only on Studio
        assert_eq!(pb.lanes[0].id, "p-solo");
        assert_eq!(pb.lanes[0].only_on.as_deref(), Some("Studio"));
        // Shared project merges Studio and Laptop chats into one lane with only_on = None
        assert_eq!(pb.lanes[1].id, "p-shared");
        assert_eq!(pb.lanes[1].only_on, None);
        assert_eq!(pb.lanes[1].machines.len(), 2);
        assert_eq!(pb.lanes[1].tally.n, 2);
        let mut offline = s.clone();
        offline.machines.iter_mut().find(|m| m.name == "studio").unwrap().online = Some(false);
        assert_eq!(pb.lanes[1].start_copy(&offline), Some(("laptop".into(), "work/switchboard".into())));

        // Single-computer fleet hides computer concepts completely
        let single_raw = serde_json::json!({
            "now": NOW,
            "machines": [{"name": "studio", "label": "Studio", "online": true, "sessions": [
                {"sid": "a", "title": "Solo", "folder": "app", "activity": "working", "active": NOW - 10.0, "status": "busy"}
            ]}]
        });
        let single = crate::model::normalize(&serde_json::from_value(single_raw).unwrap(), NOW);
        assert!(hide_computers(&single));
        let pb_single = build_by_project(&single, NOW, &HashSet::new());
        assert_eq!(pb_single.lanes[0].only_on, None);
        assert_eq!(pb_single.lanes[0].name, "No project");
        assert!(pb_single.lanes[0].folder.is_empty());
    }

    #[test]
    fn project_order_uses_the_whole_key_when_copies_have_the_same_sid() {
        let s = snap(&[
            ("studio", "a", "working", 30., None),
            ("laptop", "a", "working", 10., None),
            ("studio", "b", "working", 20., None),
        ]);
        let pb = build_by_project(&s, NOW, &HashSet::new());
        assert_eq!(pb.lanes[0].cells[Column::Run.index()], ["laptop:a", "studio:b", "studio:a"]);
        assert_eq!(pb.lanes[0].tally.run, 3);
    }

    #[test]
    fn project_index_agrees_with_the_board_when_a_chat_is_listed_twice() {
        let mut s = snap(&[("studio", "a", "working", 30., None), ("studio", "a", "working", 10., None)]);
        s.machines[0].sessions[0].project_id = Some("current".into());
        s.machines[0].sessions[1].project_id = Some("previous".into());
        let pb = build_by_project(&s, NOW, &HashSet::new());
        assert_eq!(pb.lanes[0].id, "current");
    }

    #[test]
    fn project_navigation_keeps_an_offline_parent_with_its_question() {
        let mut s = snap(&[("studio", "boss", "quiet", 5., None), ("laptop", "q", "needs", 1., BOSS)]);
        s.machines[0].online = Some(false);
        s.machines[1].sessions[0].project_id = Some("other".into());
        let pb = build_by_project(&s, NOW, &HashSet::new());
        let b = pb.navigation(&s, NOW);
        assert_eq!(pb.lanes.len(), 1);
        assert_eq!(pb.lanes[0].machines, ["studio", "laptop"]);
        assert_eq!(pb.lanes[0].only_on, None);
        assert_eq!(b.locate("studio:boss").unwrap().0, b.locate("laptop:q").unwrap().0);
        assert_eq!(b.under("studio:boss"), ["laptop:q"]);
    }
}
