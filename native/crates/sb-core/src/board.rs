//! The Swimlanes board: machines top to bottom, states left to right. A chat drifts right as it cools,
//! inside its own machine's lane. Pure: the UI decides caps and folds, this decides membership and order.

use std::collections::{BTreeMap, HashSet};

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
            Column::Need => "Needs you",
            Column::Run => "Working",
            Column::Warm => "Warm",
            Column::Cold => "Cold",
            Column::Quiet => "Quiet",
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
    /// Sub-chats that need the person and have neither a card nor a part in such a line: they are rows under chats of
    /// this lane. A folded lane adds them to its number.
    #[serde(default)]
    pub rows_asking: u32,
    /// The chats that need the person here while the computer is offline, and that no chat elsewhere has a row or a
    /// line for. An offline lane draws no cards.
    #[serde(default)]
    pub waiting: Vec<String>,
}

/// At most this many cards in Needs you for the sub-chats of one chat.
pub const ASK_KEEP: usize = 2;

/// Does a session sit in the lane's "Sent by Claude" line instead of a column? A sent task, unless it waits for
/// the person (then it is in Needs you like any chat that does).
pub fn in_sent_group(s: &Session, now: f64) -> bool {
    s.is_sent() && !s.sent_asks(now)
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
    let (need, run) = subs_count(keys.iter().filter_map(|k| snap.session(k)), now);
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

/// How many of these need the person, and how many work.
pub fn subs_count<'a>(list: impl IntoIterator<Item = &'a Session>, now: f64) -> (usize, usize) {
    list.into_iter().fold((0, 0), |(need, run), s| match Column::of(s.lamp(now)) {
        Column::Need => (need + 1, run),
        Column::Run => (need, run + 1),
        _ => (need, run),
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

/// Every sub-chat of a chat the server still names: the ones that ask, then working, then done, the newest first. The
/// board leaves some of these out (days old, or drawn on their own), the list doesn't.
pub fn subs_of<'a>(snap: &'a Snapshot, now: f64, hidden: &HashSet<String>, parent: &str) -> Vec<&'a Session> {
    let below = |s: &Session| {
        let mut at = s.parent.as_deref();
        // (data that names itself in a circle ends here too)
        for _ in 0..8 {
            match at {
                Some(k) if k == parent => return s.key != parent,
                Some(k) => at = snap.session(k).and_then(|p| p.parent.as_deref()),
                None => return false,
            }
        }
        false
    };
    let mut out: Vec<&Session> = snap
        .machines
        .iter()
        .flat_map(|m| &m.sessions)
        .filter(|s| s.parent.is_some() && !hidden.contains(&s.key) && below(s))
        .collect();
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
            SubFilter::Need => "Needs you",
            SubFilter::Working => "Working",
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

/// "3 sub-chats, 1 needs you, 1 working": the line over a group.
pub fn subs_line(n: usize, asking: usize, working: usize) -> String {
    let mut out = if n == 1 { "1 sub-chat".to_string() } else { format!("{n} sub-chats") };
    match asking {
        0 => {}
        1 => out.push_str(", 1 needs you"),
        k => out.push_str(&format!(", {k} need you")),
    }
    if working > 0 {
        out.push_str(&format!(", {working} working"));
    }
    out
}

/// The same line for a card: when all of it is too long, what matters most stays.
pub fn subs_line_in(n: usize, asking: usize, working: usize, w: f32) -> String {
    let all = subs_line(n, asking, working);
    if asking > 0 && all.len() as f32 * 6.2 > w { subs_line(n, asking, 0) } else { all }
}

fn working(s: &Session, now: f64) -> bool {
    matches!(s.lamp(now), Lamp::Run | Lamp::Stall)
}

/// Which chat each sub-chat sits under: child key to parent key. A chat stays on its own when its parent isn't on this
/// board (gone, hidden, on a computer that's offline or that this window doesn't show, or in `off`). Data that nests
/// deeper lands under the topmost chat, so there is only ever one level.
fn nested(
    snap: &Snapshot,
    now: f64,
    hidden: &HashSet<String>,
    only: Option<&str>,
    off: &HashSet<String>,
) -> BTreeMap<String, String> {
    let shows = |k: &str| {
        snap.session(k).filter(|p| {
            !hidden.contains(k)
                && !off.contains(k)
                && !in_sent_group(p, now)
                && only.is_none_or(|o| o == p.machine)
                && snap.machine(&p.machine).is_some_and(|m| !m.is_offline())
        })
    };
    let mut out = BTreeMap::new();
    for s in snap.machines.iter().flat_map(|m| &m.sessions).filter(|s| s.parent.is_some() && !hidden.contains(&s.key)) {
        let mut seen = HashSet::from([s.key.as_str()]);
        let mut top: Option<&Session> = None;
        let mut at = s;
        while let Some(p) = at.parent.as_deref().and_then(shows) {
            if !seen.insert(p.key.as_str()) {
                top = None; // they name each other: nobody is the parent
                break;
            }
            top = Some(p);
            at = p;
        }
        if let Some(p) = top {
            out.insert(s.key.clone(), p.key.clone());
        }
    }
    out
}

/// Quiet rows per computer: the newest this many idle chats stay on the board, whatever their age; past it they are in
/// History.
pub const QUIET_KEEP: usize = 8;

/// Current sessions on one machine (not stale, not hidden), newest first.
pub fn current<'a>(snap: &'a Snapshot, machine: &str, hidden: &HashSet<String>) -> Vec<&'a Session> {
    snap.machine(machine)
        .map(|m| m.sessions.iter().filter(|s| !s.stale && !hidden.contains(&s.key)).collect())
        .unwrap_or_default()
}

/// The whole board. `only` limits it to one machine (a torn-off lane window).
pub fn build(snap: &Snapshot, now: f64, hidden: &HashSet<String>, only: Option<&str>) -> Board {
    // A parent past the Quiet rows that show is in History: its sub-chats go on by themselves, which can move Quiet
    // again. Each round takes at least one more parent out, so this ends.
    let mut off: HashSet<String> = HashSet::new();
    loop {
        let under = nested(snap, now, hidden, only, &off);
        let mut board = place(snap, now, hidden, only, &under);
        let mut on: HashSet<&String> = HashSet::new();
        for lane in &board.lanes {
            for (i, cell) in lane.cells.iter().enumerate() {
                let n = if i == Column::Quiet.index() && only.is_none() { QUIET_KEEP } else { usize::MAX };
                on.extend(cell.iter().take(n));
            }
        }
        let gone: Vec<String> = board.subs.keys().filter(|k| !on.contains(k)).cloned().collect();
        if gone.is_empty() {
            // The ones nobody used for days count too, last, under a chat that's here anyway.
            let on: HashSet<String> = on.into_iter().cloned().collect();
            let mut old: Vec<&Session> =
                under.iter().filter(|(_, p)| on.contains(*p)).filter_map(|(k, _)| snap.session(k)).collect();
            old.retain(|s| s.stale);
            old.sort_by(|a, b| b.active.total_cmp(&a.active));
            for s in old {
                board.subs.entry(under[&s.key].clone()).or_default().push(s.key.clone());
            }
            // (one of those can still ask)
            for list in board.subs.values_mut() {
                list.sort_by_key(|k| snap.session(k).map(|s| sub_rank(s, now)));
            }
            few_ask(&mut board, snap, &under, now);
            return board;
        }
        off.extend(gone);
    }
}

/// Leaves ASK_KEEP cards for the asking sub-chats of one chat, over all computers. The rest go into `Lane::more`, as one
/// number in the lane of the last card that stays. That number has all without a card, so the ones on an offline
/// computer too. With no card at all there is no line: they are rows under their chat.
fn few_ask(board: &mut Board, snap: &Snapshot, under: &BTreeMap<String, String>, now: f64) {
    // by parent: its cards so far, and the lane of the last one that stays
    let mut cards: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for (i, lane) in board.lanes.iter_mut().enumerate() {
        if dark(snap, &lane.machine) {
            let need = &lane.cells[Column::Need.index()];
            lane.waiting = need.iter().filter(|k| !under.contains_key(*k)).cloned().collect();
            continue;
        }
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
    for (p, (n, at)) in cards {
        let here = |k: &&String| k.split_once(':').is_some_and(|(m, _)| board.lane(m).is_some());
        let all = board.under(p).iter().filter(here).filter(|k| asks(snap, k, now)).count();
        let left = all.saturating_sub(n.min(ASK_KEEP));
        if left > 0 {
            board.lanes[at].more.push((p.to_string(), left as u32));
        }
    }
    let below = |lane: &Lane| {
        let kids = lane.cells.iter().flatten().flat_map(|p| board.under(p).iter().map(move |k| (p, k)));
        kids.filter(|(p, k)| asks(snap, k, now) && !board.in_needs(snap, p, k)).count() as u32
    };
    let below: Vec<u32> = board.lanes.iter().map(below).collect();
    for (lane, n) in board.lanes.iter_mut().zip(below) {
        lane.rows_asking = n;
    }
}

/// An offline computer's lane says so in one sentence, and draws none of its chats.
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
    // A sub-chat nobody used for days doesn't keep its parent on the board (`build` adds it to the count).
    let mut subs: BTreeMap<String, Vec<&Session>> = BTreeMap::new();
    for (k, p) in under {
        if let Some(s) = snap.session(k).filter(|s| !s.stale) {
            subs.entry(p.clone()).or_default().push(s);
        }
    }
    // Asking, working, then the newest. Working ones keep one order, or they'd trade places all day.
    let rank = |s: &Session| sub_rank(s, now);
    for list in subs.values_mut() {
        list.sort_by(|a, b| {
            let by_age = if rank(a) == 2 { b.active.total_cmp(&a.active) } else { std::cmp::Ordering::Equal };
            rank(a).cmp(&rank(b)).then(by_age).then(a.key.cmp(&b.key))
        });
    }
    // A chat is as recent as the newest of its sub-chats, so it stays on the board while they do.
    let last = |s: &Session| subs.get(&s.key).into_iter().flatten().map(|x| x.active).fold(s.active, f64::max);
    for m in snap.machines.iter().filter(|m| only.is_none_or(|o| o == m.name)) {
        let mut all = current(snap, &m.name, hidden);
        all.retain(|s| !under.contains_key(&s.key) || Column::of(s.lamp(now)) == Column::Need);
        all.extend(m.sessions.iter().filter(|s| s.stale && subs.contains_key(&s.key) && !under.contains_key(&s.key)));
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
        // stays until QUIET_KEEP newer ones push it to History. Older chats (stale) fill in behind the recent ones.
        {
            let q = &mut cells[Column::Quiet.index()];
            q.sort_by(|a, b| last(b).total_cmp(&last(a)));
            if q.len() < QUIET_KEEP {
                let mut old: Vec<&Session> = snap
                    .machine(&m.name)
                    .map(|mm| {
                        let rest = |s: &&Session| {
                            s.stale
                                && !s.is_sent()
                                && !hidden.contains(&s.key)
                                && !under.contains_key(&s.key)
                                && !subs.contains_key(&s.key)
                        };
                        mm.sessions.iter().filter(rest).collect()
                    })
                    .unwrap_or_default();
                old.sort_by(|a, b| b.active.total_cmp(&a.active));
                let room = QUIET_KEEP - q.len();
                q.extend(old.into_iter().take(room));
            }
        }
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
        });
    }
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
                && key.split_once(':').is_some_and(|(m, _)| self.lane(m).is_some())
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
        assert_eq!(window.lanes[0].cells[Column::Run.index()], ["laptop:far"], "its parent isn't in this window");
        let mut away = s.clone();
        away.machines[0].online = Some(false);
        assert!(on(&away).lanes[1].cells[Column::Run.index()].contains(&"laptop:far".to_string()));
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
        // Quiet for less long than the others are: past the rows that show, so the sub-chat goes on alone.
        chats[n - 2] = ("studio", "boss", "quiet", 5000., None);
        chats[n - 1] = ("studio", "sub", "quiet", 4000., BOSS);
        let b = on(&snap(&chats));
        assert!(b.subs.is_empty());
        assert!(b.lanes[0].cells[Column::Quiet.index()].contains(&"studio:sub".to_string()));
    }

    #[test]
    fn they_fold_once_none_is_open_unless_the_person_chose() {
        assert!(!subs_folded(None, 9, true));
        assert!(subs_folded(None, 9, false));
        assert!(subs_folded(None, 1, false));
        assert!(!subs_folded(Some(false), 9, false) && subs_folded(Some(true), 9, true));
        assert!(!subs_folded(Some(true), 1, true), "one alone at work has nothing to fold into");
        assert_eq!((sub_keep(900.), sub_keep(600.)), (3, 1));
        assert_eq!(subs_line_in(100, 3, 15, 300.), "100 sub-chats, 3 need you, 15 working");
        assert_eq!(subs_line_in(100, 3, 15, 190.), "100 sub-chats, 3 need you");
        assert_eq!(subs_line_in(100, 0, 15, 100.), "100 sub-chats, 15 working");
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
        assert_eq!(subs_count(list.iter().copied(), NOW), (1, 1));
        // the card counts the same ones
        assert_eq!(on(&s).under("studio:boss").len(), 4);
        assert_eq!(on(&s).under("studio:boss").last().unwrap(), "studio:old");
        let of = |f: SubFilter| ids(&list.iter().copied().filter(|s| f.takes(s, NOW)).collect::<Vec<_>>());
        assert_eq!((of(SubFilter::Need), of(SubFilter::Working)), (vec!["asks".to_string()], vec!["far".to_string()]));
        assert_eq!(of(SubFilter::Done), ["deep", "old"]);
        assert!(sub_matches(list[1], "LAPTOP far") && sub_matches(list[1], "") && !sub_matches(list[1], "far studio"));
        // rows stay put while the list is open, and a new one goes on top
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
                            // (an old one with no chat above it here is in History, like any chat)
                            let all: Vec<_> = all
                                .filter(|x| b.parent_of(&x.key).is_some() || !x.stale && b.lane(&x.machine).is_some())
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
                                    line && b.lane(&x.machine).is_some()
                                        || card(p) && (listed || d.rows.contains(&x.key))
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
        assert_eq!((b.lanes[0].rows_asking, b.lanes[0].more.len()), (1, 0));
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
}
