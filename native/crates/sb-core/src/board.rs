//! The Swimlanes board: machines top to bottom, states left to right. A chat drifts right as it cools,
//! inside its own machine's lane. Pure: the UI decides caps and folds, this decides membership and order.

use std::collections::HashSet;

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
    /// Held plus waiting, without the parked ones: what needs you now. A chat that asked and went cold is in
    /// neither (`Session::asked_cold`): it counts as cold or idle.
    pub need: u32,
    /// Waiting more than a day (model::PARKED) with a cache that is not cold: counted in `wait`, not in `need`.
    #[serde(default)]
    pub parked: u32,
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
        // A parked chat whose cache is cold is not in `wait` any more, so it is not taken off `need` either.
        if s.parked(now) && s.lamp(now) == Lamp::Wait {
            t.parked += 1;
        }
    }
    t.need = (t.held + t.wait).saturating_sub(t.parked);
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
}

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
    let mut board = Board { column_counts: vec![0; 5], ..Default::default() };
    for m in snap.machines.iter().filter(|m| only.is_none_or(|o| o == m.name)) {
        let all = current(snap, &m.name, hidden);
        // Tasks a chat sent are not the person's chats: they leave the columns and the counts for one line of
        // their own, and leave that too once they are finished and old (Session::sent_on_board).
        let (sent, cur): (Vec<&Session>, Vec<&Session>) = all.into_iter().partition(|s| in_sent_group(s, now));
        let mut sent: Vec<&Session> = sent.into_iter().filter(|s| s.sent_on_board(now)).collect();
        let working = |s: &Session| matches!(s.lamp(now), Lamp::Run | Lamp::Stall);
        sent.sort_by(|a, b| working(b).cmp(&working(a)).then(b.active.total_cmp(&a.active)));
        let mut cells: Vec<Vec<&Session>> = vec![Vec::new(); 5];
        for s in &cur {
            cells[Column::of(s.lamp(now)).index()].push(s);
        }
        // Quiet keeps a computer's QUIET_KEEP newest idle chats however old they are: one last used three days ago
        // stays until QUIET_KEEP newer ones push it to History. Older chats (stale) fill in behind the recent ones.
        {
            let q = &mut cells[Column::Quiet.index()];
            q.sort_by(|a, b| b.active.total_cmp(&a.active));
            if q.len() < QUIET_KEEP {
                let mut old: Vec<&Session> = snap
                    .machine(&m.name)
                    .map(|mm| {
                        mm.sessions.iter().filter(|s| s.stale && !s.is_sent() && !hidden.contains(&s.key)).collect()
                    })
                    .unwrap_or_default();
                old.sort_by(|a, b| b.active.total_cmp(&a.active));
                let room = QUIET_KEEP - q.len();
                q.extend(old.into_iter().take(room));
            }
        }
        // Warm: the one about to go cold first.
        cells[Column::Warm.index()].sort_by_key(|s| s.cache_left(now));
        // Needs you: parked chats (waiting more than a day) after the ones that need you now. A stable sort, so
        // each group keeps its order.
        cells[Column::Need.index()].sort_by_key(|s| s.parked(now));
        for (i, c) in cells.iter().enumerate() {
            // Column heads count what needs you; a parked chat is there but not counted.
            board.column_counts[i] += c.iter().filter(|s| !(i == Column::Need.index() && s.parked(now))).count() as u32;
        }
        board.cold_ctx += cells[Column::Cold.index()].iter().map(|s| s.ctx).sum::<u64>();
        board.lanes.push(Lane {
            machine: m.name.clone(),
            cells: cells.iter().map(|c| c.iter().map(|s| s.key.clone()).collect()).collect(),
            tally: tally(cur.iter().copied(), now),
            sent_working: sent.iter().filter(|s| working(s)).count() as u32,
            sent: sent.iter().map(|s| s.key.clone()).collect(),
        });
    }
    board
}

impl Board {
    pub fn lane(&self, machine: &str) -> Option<&Lane> {
        self.lanes.iter().find(|l| l.machine == machine)
    }
    /// Where a key sits: (lane index, column, row).
    pub fn locate(&self, key: &str) -> Option<(usize, Column, usize)> {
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
    /// folded lanes skipped.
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
