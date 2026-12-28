//! Find inside a chat (#734): the text to look through, the matches in it, and which one is the current one. No
//! drawing and no network here.
//!
//! There are two places to look. "Here" is what the terminal or the chat's page holds and can mark. "Past" is what
//! only the chat's transcript still has: Claude Code and Codex draw on the terminal's full-screen page, which keeps
//! nothing that has left it. A match that is in both counts once.

use std::ops::Range;
use std::sync::Arc;

use crate::talk::ApiItem;

/// More matches than this in one text aren't listed: the newest are, since looking starts there.
pub const MOST: usize = 10_000;
/// Letters looked at between two looks whether the search is still wanted.
const LOOK: usize = 4096;
/// How many letters and digits on each side tell one match from another, and how far to look for them.
const NEAR: usize = 16;
const FAR: usize = 240;
/// How many of the newest matches are compared between the screen and the transcript.
const PAIRED: usize = 400;

/// One letter as it is compared: small, and every kind of blank the same. Always one for one, so places stay true.
fn fold(c: char) -> char {
    if c.is_ascii() {
        return if c == '\t' { ' ' } else { c.to_ascii_lowercase() };
    }
    if c != '\u{85}' && c.is_whitespace() {
        return ' ';
    }
    let mut small = c.to_lowercase();
    match (small.next(), small.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

// ---------- the text ----------

/// Text to look through, made once and shared: a new query reads the same one. Letters lie row after row, each with
/// where it stands in its row (a terminal's cell, or a byte of a text). A row that ended for real ends in a line
/// break; one the terminal only wrapped goes on in the next.
#[derive(Debug, Default, PartialEq)]
pub struct Hay {
    chars: Vec<char>,
    cols: Vec<u32>,
    /// Where each row starts, and which one it is. Ids only go up.
    rows: Vec<(u32, i64)>,
}

/// Nothing matches across this.
const WALL: char = '\0';

impl Hay {
    pub fn row(&mut self, id: i64) {
        self.rows.push((self.chars.len() as u32, id));
    }

    pub fn push(&mut self, c: char, col: u32) {
        self.chars.push(if c == WALL { ' ' } else { fold(c) });
        self.cols.push(col);
    }

    /// The row's text ends here, for real: the blanks after it aren't text.
    pub fn end_line(&mut self) {
        let from = self.rows.last().map_or(0, |r| r.0 as usize);
        while self.chars.len() > from && self.chars.last() == Some(&' ') {
            self.chars.pop();
            self.cols.pop();
        }
        self.mark('\n');
    }

    /// A whole text of its own.
    pub fn text(&mut self, id: i64, text: &str) {
        self.row(id);
        for (at, c) in text.char_indices() {
            self.push(c, at as u32);
        }
        self.mark(WALL);
    }

    fn mark(&mut self, c: char) {
        self.chars.push(c);
        self.cols.push(0);
    }

    pub fn len(&self) -> usize {
        self.chars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    /// The letters of the rows with these ids.
    fn letters(&self, ids: Range<i64>) -> Range<u32> {
        let at = |id: i64| {
            let n = self.rows.partition_point(|r| r.1 < id);
            self.rows.get(n).map_or(self.chars.len() as u32, |r| r.0)
        };
        at(ids.start)..at(ids.end)
    }

    /// Which row a letter is in, and where in it.
    pub fn place(&self, at: u32) -> (i64, u32) {
        let n = self.rows.partition_point(|r| r.0 <= at);
        let id = n.checked_sub(1).map_or(0, |n| self.rows[n].1);
        (id, self.cols.get(at as usize).copied().unwrap_or(0))
    }

    /// Where a match is, row by row: the row, and its first and last place there. Blanks around a line break aren't
    /// part of it.
    pub fn spans(&self, m: &Range<u32>) -> Vec<Span> {
        let mut out: Vec<Span> = Vec::new();
        let mut n = self.rows.partition_point(|r| r.0 <= m.start).saturating_sub(1);
        while let Some(&(from, row)) = self.rows.get(n).filter(|r| r.0 < m.end) {
            let to = self.rows.get(n + 1).map_or(self.chars.len() as u32, |r| r.0);
            let (mut a, mut b) = (m.start.max(from), m.end.min(to));
            let blank = |i: u32| matches!(self.chars[i as usize], ' ' | '\n' | WALL);
            while a < b && a > m.start && blank(a) {
                a += 1;
            }
            while a < b && (b < m.end || self.chars[b as usize - 1] == '\n') && blank(b - 1) {
                b -= 1;
            }
            if a < b {
                out.push(Span { row, from: self.cols[a as usize], last: self.cols[b as usize - 1], letters: a..b });
            }
            n += 1;
        }
        out
    }

    /// The letters of a span, as they are compared.
    pub fn spelled(&self, s: &Span) -> impl Iterator<Item = (u32, char)> + '_ {
        let r = s.letters.start as usize..s.letters.end as usize;
        self.cols[r.clone()].iter().copied().zip(self.chars[r].iter().copied())
    }

    /// The letters and digits on both sides of a match.
    fn around(&self, m: &Range<u32>) -> Around {
        let side = |it: &mut dyn Iterator<Item = &char>| {
            it.take(FAR).take_while(|c| **c != WALL).filter(|c| c.is_alphanumeric()).take(NEAR).copied().collect()
        };
        Around {
            before: side(&mut self.chars[..m.start as usize].iter().rev()),
            after: side(&mut self.chars[m.end as usize..].iter()),
        }
    }
}

/// Whether a letter on the screen is the one that was found.
pub fn is_same(shown: char, found: char) -> bool {
    fold(shown) == found
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub row: i64,
    pub from: u32,
    pub last: u32,
    letters: Range<u32>,
}

/// What stands around a match, nearest first. It tells the same words apart when the text has moved.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Around {
    before: Vec<char>,
    after: Vec<char>,
}

impl Around {
    /// The same as far as both go: one of them may be cut by the screen's edge or a message's end.
    fn same(&self, o: &Around) -> bool {
        self.before.iter().zip(&o.before).all(|(a, b)| a == b) && self.after.iter().zip(&o.after).all(|(a, b)| a == b)
    }
}

// ---------- looking ----------

/// What to look for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    chars: Vec<char>,
    /// A space also matches where a line ends: an agent breaks its own lines, and a phrase goes on in the next.
    lines: bool,
}

impl Query {
    /// None: nothing to look for.
    pub fn new(text: &str, lines: bool) -> Option<Query> {
        let chars: Vec<char> = text.chars().filter(|c| *c == '\t' || !c.is_control()).map(fold).collect();
        chars.iter().any(|c| *c != ' ').then_some(Query { chars, lines })
    }

    /// Where a match that starts at `at` ends.
    fn ends(&self, hay: &[char], at: usize) -> Option<usize> {
        let (mut i, mut over) = (at, false);
        for &c in &self.chars {
            if c == ' ' {
                if over {
                    continue;
                }
                if self.lines
                    && let Some(next) = line_end(hay, i)
                {
                    (i, over) = (next, true);
                    continue;
                }
            }
            if hay.get(i) != Some(&c) {
                return None;
            }
            (i, over) = (i + 1, false);
        }
        Some(i)
    }
}

/// Past the line break at `at`, with the blanks around it. None: the line goes on.
fn line_end(hay: &[char], at: usize) -> Option<usize> {
    let blanks = |from: usize| hay[from.min(hay.len())..].iter().take_while(|c| **c == ' ').count();
    let end = at + blanks(at);
    (hay.get(end) == Some(&'\n')).then(|| end + 1 + blanks(end + 1))
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hits {
    pub at: Vec<Range<u32>>,
    /// There are more than `MOST`.
    pub more: bool,
}

/// Every match, none over another, or the newest `MOST` of them. None: `stop` said it isn't wanted any more.
pub fn find(hay: &Hay, q: &Query, stop: &dyn Fn() -> bool) -> Option<Hits> {
    let (text, first) = (&hay.chars[..], q.chars[0]);
    let mut hits = Hits::default();
    let (mut i, mut look) = (0, 0);
    while i < text.len() {
        if i >= look {
            if stop() {
                return None;
            }
            look = i + LOOK;
        }
        let starts = text[i] == first || (first == ' ' && text[i] == '\n');
        match starts.then(|| q.ends(text, i)).flatten() {
            Some(end) => {
                if hits.at.len() == 2 * MOST {
                    hits.at.drain(..MOST);
                    hits.more = true;
                }
                hits.at.push(i as u32..end as u32);
                i = end.max(i + 1);
            }
            None => i += 1,
        }
    }
    if hits.at.len() > MOST {
        hits.at.drain(..hits.at.len() - MOST);
        hits.more = true;
    }
    Some(hits)
}

// ---------- the transcript ----------

/// One thing somebody said or did.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub who: String,
    pub ts: Option<f64>,
    /// Where it stands in the chat, and which one of that place's things it is.
    pub at: u64,
    n: u32,
    pub text: String,
    /// The transcript item id this block belongs to, when the server sent one (#950).
    pub item: String,
}

/// A piece of the transcript as it was read.
#[derive(Debug, Default)]
pub struct Slab {
    pub blocks: Vec<Block>,
    pub hay: Hay,
    /// One of its texts is here without its middle.
    pub cut: bool,
}

/// The computer left out the middle of this text (sb.py, CHAT_CUT).
pub fn is_cut(text: &str) -> bool {
    text.contains("\n[...]\n")
}

/// Text as the agents show it: the marks for bold and code don't show.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(['`', '*']) {
        out.push_str(&rest[..i]);
        let gap = |c: Option<char>| c.is_none_or(char::is_whitespace);
        let n = if rest[i..].starts_with('`') {
            1
        } else if rest[i..].starts_with("**") && !(gap(out.chars().last()) && gap(rest[i + 2..].chars().next())) {
            2
        } else {
            out.push('*');
            1
        };
        rest = &rest[i + n..];
    }
    out.push_str(rest);
    out
}

/// What the server sent of a chat, to look through. `agent`: its name, for what it said.
pub fn slab(items: &[ApiItem], agent: &str) -> Slab {
    let mut s = Slab::default();
    for i in items {
        let who = match i.k.as_str() {
            "user" => "You",
            "text" => agent,
            "think" => "Thinking",
            "tool" => i.verb.as_deref().or(i.name.as_deref()).unwrap_or("Tool"),
            "result" => "Output",
            "note" => "Note",
            _ => continue,
        };
        let parts: [&Option<String>; 6] = match i.k.as_str() {
            "tool" => [&i.cmd, &i.arg, &i.path, &None, &None, &None],
            "result" => [&i.out, &None, &None, &None, &None, &None],
            _ => [&i.text, &i.paste, &None, &None, &None, &None],
        };
        s.cut |= parts.iter().any(|p| p.as_deref().is_some_and(is_cut));
        let mut text = String::new();
        for p in parts.into_iter().flatten().map(|p| plain(p.trim())) {
            // (a tool's line often says its command again)
            if !p.is_empty() && !text.contains(&p) {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&p);
            }
        }
        if text.is_empty() {
            continue;
        }
        let at = i.o.unwrap_or(0);
        let n = s.blocks.last().filter(|b| b.at == at).map_or(0, |b| b.n + 1);
        let item = i.id.as_deref().unwrap_or_default().to_string();
        s.hay.text(s.blocks.len() as i64, &text);
        s.blocks.push(Block { who: who.to_string(), ts: i.ts, at, n, text, item });
    }
    s
}

/// The words around a match on one line, and where the match is in them.
pub fn excerpt(text: &str, m: Range<usize>) -> (String, Range<usize>) {
    const LEAD: usize = 32;
    const TAIL: usize = 160;
    let mut from = text[..m.start].char_indices().rev().take(LEAD).last().map_or(m.start, |(i, _)| i);
    let mut out = String::new();
    if from > 0 {
        // (not in the middle of a word, unless it is a long one)
        from = text[from..m.start].find(char::is_whitespace).map_or(from, |i| from + i);
        out.push('…');
    }
    let mut add = |s: &str| {
        for c in s.chars() {
            if !c.is_whitespace() {
                out.push(c);
            } else if !out.is_empty() && !out.ends_with([' ', '…']) {
                out.push(' ');
            }
        }
        out.len()
    };
    let start = add(&text[from..m.start]);
    let end = add(&text[m.clone()]);
    let to = text[m.end..].char_indices().nth(TAIL).map_or(text.len(), |(i, _)| m.end + i);
    add(&text[m.end..to]);
    (out, start..end)
}

// ---------- the current match ----------

/// One match: in a piece of the transcript, or here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Past { slab: usize, n: usize },
    Here(usize),
}

/// A piece of the transcript with its matches.
#[derive(Debug, Clone)]
pub struct Past {
    pub slab: Arc<Slab>,
    pub hits: Arc<Hits>,
}

#[derive(Debug, Clone, PartialEq)]
enum Place {
    /// Its place in the transcript.
    Past((u64, u32, u32)),
    /// Its row and place here.
    Here(i64, u32),
}

/// Which match of one thing in the chat it is: the `n`th of `of`, and the `like`th of those with the same around
/// them. The transcript and the page write the same thing a little differently (e.g. Markdown links), so this holds in both (#950).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Which {
    item: String,
    n: usize,
    of: usize,
    like: usize,
}

/// The matches in the order they were written, the older ones first, and the one the person is at. That one stays the
/// same words when text comes in, scrolls or is read.
#[derive(Debug, Default)]
pub struct Found {
    pub here: Option<(Arc<Hay>, Arc<Hits>)>,
    pub past: Vec<Past>,
    /// The page shows everything from this place on, so the transcript is asked only for what is before it.
    pub shown_from: Option<u64>,
    /// The rows in view, when the terminal says.
    pub view: Option<Range<i64>>,
    /// Sorted mapping from page row ranges to transcript item ids, when drawn on a chat page (#950).
    rows_of: Vec<(Range<i64>, String)>,
    pub hits: Vec<Hit>,
    pub more: bool,
    /// Only part of the chat was searched (older messages failed/capped, or long messages were cut).
    pub partial: bool,
    pub cur: Option<usize>,
    at: Option<(Place, Around, Option<Which>)>,
}

impl Found {
    /// Sets which rows of `here` show each transcript item, by its id.
    pub fn set_rows_of(&mut self, mut rows: Vec<(Range<i64>, String)>) {
        rows.sort_by_key(|(r, _)| r.start);
        self.rows_of = rows;
    }

    /// Older rows were prepended above what is currently shown, so shift the saved Here place by `by` rows.
    pub fn shift_here(&mut self, by: i64) {
        if by != 0
            && let Some((Place::Here(row, _), _, _)) = &mut self.at
        {
            *row = row.saturating_add(by);
        }
    }
    /// The matches changed. `fresh`: they are another query's, so a place to start is picked.
    pub fn line_up(&mut self, fresh: bool) {
        self.collect();
        self.cur = self.at.as_ref().and_then(|(place, around, which)| self.again(place, around, which.as_ref(), fresh));
        if self.cur.is_none() && (fresh || self.at.is_none()) {
            self.cur = self.pick();
            self.at = None;
        }
        if self.cur.is_some() {
            self.keep();
        }
    }

    /// Nothing to look for: no matches, and no place to come back to.
    pub fn clear(&mut self) {
        (self.here, self.at, self.cur, self.more, self.partial) = (None, None, None, false, false);
        self.rows_of.clear();
        self.past.clear();
        self.hits.clear();
    }

    /// There is a match to come back to, also while it's gone from the text.
    pub fn is_placed(&self) -> bool {
        self.at.is_some()
    }

    /// The next match, or the one before. Past an end it goes round.
    pub fn step(&mut self, by: isize) {
        let n = self.hits.len() as isize;
        if n == 0 {
            return;
        }
        self.cur = match self.cur {
            Some(c) => Some((c as isize + by).rem_euclid(n) as usize),
            // the one it was at is gone: on from there
            None => self.pick().or(Some(self.past_count())),
        };
        self.keep();
    }

    pub fn go(&mut self, hit: usize) {
        if hit < self.hits.len() {
            self.cur = Some(hit);
            self.keep();
        }
    }

    pub fn current(&self) -> Option<Hit> {
        self.cur.and_then(|c| self.hits.get(c)).copied()
    }

    /// The current match here, for the marks.
    pub fn current_here(&self) -> Option<usize> {
        match self.current() {
            Some(Hit::Here(n)) => Some(n),
            _ => None,
        }
    }

    /// How many are only in the transcript: they come first.
    pub fn past_count(&self) -> usize {
        self.hits.iter().take_while(|h| matches!(h, Hit::Past { .. })).count()
    }

    /// What a match in the transcript stands in, and where.
    pub fn block(&self, hit: Hit) -> Option<(&Block, Range<usize>)> {
        let Hit::Past { slab, n } = hit else { return None };
        let p = self.past.get(slab)?;
        let m = p.hits.at.get(n)?;
        let (id, from) = p.slab.hay.place(m.start);
        let b = p.slab.blocks.get(id as usize)?;
        let last = p.slab.hay.place(m.end - 1).1 as usize;
        let end = last + b.text[last..].chars().next().map_or(0, char::len_utf8);
        Some((b, from as usize..end))
    }

    fn collect(&mut self) {
        self.hits.clear();
        let near: Vec<Around> = match &self.here {
            Some((hay, hits)) => hits.at.iter().rev().take(PAIRED).map(|m| hay.around(m)).collect(),
            None => vec![],
        };
        let mut left: Vec<&Around> = near.iter().collect();
        let mut past = Vec::new();
        let mut looked = 0;
        let mut overflow = false;
        'all: for (s, p) in self.past.iter().enumerate().rev() {
            for (n, m) in p.hits.at.iter().enumerate().rev() {
                if let Some(from) = self.shown_from
                    && p.slab.blocks.get(p.slab.hay.place(m.start).0 as usize).is_some_and(|b| b.at >= from)
                {
                    continue;
                }
                // the same words with the same around them, on the screen too: one match
                if self.shown_from.is_none() && looked < PAIRED && !left.is_empty() {
                    looked += 1;
                    let around = p.slab.hay.around(m);
                    if let Some(i) = left.iter().position(|a| a.same(&around)) {
                        left.remove(i);
                        continue;
                    }
                }
                if past.len() == MOST {
                    overflow = true;
                    break 'all;
                }
                past.push(Hit::Past { slab: s, n });
            }
        }
        self.more =
            overflow || self.past.iter().any(|p| p.hits.more) || self.here.as_ref().is_some_and(|(_, h)| h.more);
        self.hits.extend(past.into_iter().rev());
        let here = self.here.as_ref().map_or(0, |(_, h)| h.at.len());
        self.hits.extend((0..here).map(Hit::Here));
    }

    /// Which text a match is in, and where it is there.
    fn spot(&self, hit: Hit) -> Option<(&Hay, &Range<u32>, Place)> {
        match hit {
            Hit::Here(n) => {
                let (hay, hits) = self.here.as_ref()?;
                let m = hits.at.get(n)?;
                let (row, col) = hay.place(m.start);
                Some((hay, m, Place::Here(row, col)))
            }
            Hit::Past { slab, n } => {
                let p = self.past.get(slab)?;
                let m = p.hits.at.get(n)?;
                let (id, col) = p.slab.hay.place(m.start);
                let b = p.slab.blocks.get(id as usize)?;
                Some((&p.slab.hay, m, Place::Past((b.at, b.n, col))))
            }
        }
    }

    fn keep(&mut self) {
        self.at = self.cur.and_then(|i| {
            let (hay, m, place) = self.spot(self.hits[i])?;
            let around = hay.around(m);
            let which = self.which(i, &around);
            Some((place, around, which))
        });
    }

    /// The transcript item id a match belongs to, when known.
    fn item_of(&self, hit: Hit) -> Option<&str> {
        match hit {
            Hit::Past { slab, n } => {
                let p = self.past.get(slab)?;
                let m = p.hits.at.get(n)?;
                let (id, _) = p.slab.hay.place(m.start);
                let b = p.slab.blocks.get(id as usize)?;
                (!b.item.is_empty()).then_some(b.item.as_str())
            }
            Hit::Here(_) => {
                if self.rows_of.is_empty() {
                    return None;
                }
                let (_, _, Place::Here(row, _)) = self.spot(hit)? else { return None };
                let idx = self.rows_of.partition_point(|(r, _)| r.end <= row);
                self.rows_of.get(idx).filter(|(r, _)| r.contains(&row)).map(|(_, id)| id.as_str())
            }
        }
    }

    fn alike(&self, i: usize, around: &Around) -> bool {
        self.spot(self.hits[i]).is_some_and(|(hay, m, _)| hay.around(m).same(around))
    }

    fn which(&self, i: usize, around: &Around) -> Option<Which> {
        let item = self.item_of(self.hits[i])?.to_string();
        let older = self.past_count();
        let side = if i < older { 0..older } else { older..self.hits.len() };
        let all: Vec<usize> = side.filter(|&j| self.item_of(self.hits[j]) == Some(item.as_str())).collect();
        let n = all.iter().take_while(|&&j| j < i).count();
        let like = all.iter().take_while(|&&j| j < i).filter(|&&j| self.alike(j, around)).count();
        Some(Which { item, n, of: all.len(), like })
    }

    /// The same match among those of the same item, on one side: the page or the transcript.
    fn same(&self, was: &Which, around: &Around, side: Range<usize>) -> Option<usize> {
        let all: Vec<usize> = side.filter(|&j| self.item_of(self.hits[j]) == Some(was.item.as_str())).collect();
        if all.is_empty() {
            return None;
        }
        let like: Vec<usize> = all.iter().copied().filter(|&j| self.alike(j, around)).collect();
        if all.len() == was.of && (like.is_empty() || like.contains(&all[was.n])) {
            return Some(all[was.n]);
        }
        if like.is_empty() { Some(all[was.n.min(all.len() - 1)]) } else { Some(like[was.like.min(like.len() - 1)]) }
    }

    /// The match that was the current one, among the ones there are now.
    fn again(&self, place: &Place, around: &Around, which: Option<&Which>, fresh: bool) -> Option<usize> {
        let is_there = |h: &Hit| self.spot(*h).is_some_and(|(_, _, p)| p == *place);
        if fresh {
            // (another query: the one that starts at the same place, as when a word is typed on)
            return self.hits.iter().position(is_there);
        }
        let past = self.past_count();
        if !self.rows_of.is_empty()
            && let Some(w) = which
        {
            let older = 0..past;
            let page = past..self.hits.len();
            if matches!(place, Place::Past(_)) {
                return self.hits[..past].iter().rposition(is_there).or_else(|| self.same(w, around, page));
            }
            if let Some(i) = page.clone().find(|&i| is_there(&self.hits[i]) && self.alike(i, around)) {
                return Some(i);
            }
            return self.same(w, around, page).or_else(|| self.same(w, around, older));
        }
        let alike = |h: Hit| self.spot(h).is_some_and(|(hay, m, _)| hay.around(m).same(around));
        let near = |row: i64, col: u32| {
            let mut best: Option<(i64, u32, usize)> = None;
            for (i, h) in self.hits.iter().enumerate().skip(past) {
                let Some((_, _, Place::Here(r, c))) = self.spot(*h) else { continue };
                let far = ((r - row).abs(), c.abs_diff(col));
                if best.is_none_or(|b| far < (b.0, b.1)) && alike(*h) {
                    best = Some((far.0, far.1, i));
                }
            }
            best.map(|b| b.2)
        };
        match place {
            // (now here: the newest that is like it, since what was read last is what has just been drawn)
            Place::Past(_) => self.hits[..past].iter().rposition(is_there).or_else(|| near(i64::MAX / 2, 0)),
            Place::Here(row, col) => near(*row, *col).or_else(|| self.hits[..past].iter().rposition(|h| alike(*h))),
        }
    }

    /// Where to start: at the last place, else the first match in view or below it, else the last one above. With
    /// none here, the newest older one. On a page (no rows in view are known) it is the newest. None: the view is above
    /// the matches that were kept, so there may be some in it that aren't known.
    fn pick(&self) -> Option<usize> {
        let past = self.past_count();
        let here = self.hits.len() - past;
        if here == 0 {
            return past.checked_sub(1);
        }
        let from = match (&self.at, &self.view) {
            (Some((Place::Here(row, col), _, _)), Some(v)) if v.contains(row) => (*row, *col),
            (_, Some(v)) => (v.start, 0),
            _ => return Some(self.hits.len() - 1),
        };
        let (hay, hits) = self.here.as_ref()?;
        let n = hits.at.partition_point(|m| hay.place(m.start) < from);
        let below = self.view.as_ref().is_some_and(|v| hay.place(hits.at[0].start).0 >= v.end);
        if hits.more && n == 0 && below {
            return None;
        }
        Some(past + n.min(here - 1))
    }
}

/// The matches in these rows, for the marks: the row by row places, and whether it is the current one.
pub fn in_rows(hay: &Hay, hits: &Hits, cur: Option<usize>, rows: Range<i64>) -> Vec<(Span, bool)> {
    let r = hay.letters(rows.clone());
    let mut out = Vec::new();
    let first = hits.at.partition_point(|m| m.end <= r.start);
    for (n, m) in hits.at.iter().enumerate().skip(first).take_while(|(_, m)| m.start < r.end) {
        out.extend(hay.spans(m).into_iter().filter(|s| rows.contains(&s.row)).map(|s| (s, cur == Some(n))));
    }
    out
}

/// "3 of 12", for the bar.
pub fn count(found: &Found) -> String {
    let n = found.hits.len();
    let total = if found.more { format!("{}+", crate::fmt::count(&n.to_string())) } else { n.to_string() };
    match (n, found.cur) {
        (0, _) if found.partial => "No matches here".into(),
        (0, _) => "No matches".into(),
        (_, Some(c)) => format!("{} of {total}", c + 1),
        (1, None) => "1 match".into(),
        _ => format!("{total} matches"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A terminal's rows: a `\` at the end is a row the terminal wrapped.
    fn screen(from: i64, rows: &[&str]) -> Hay {
        let mut h = Hay::default();
        for (i, r) in rows.iter().enumerate() {
            h.row(from + i as i64);
            let (r, wrapped) = r.strip_suffix('\\').map_or((*r, false), |r| (r, true));
            let mut col = 0;
            for c in r.chars() {
                h.push(c, col);
                col += if ('\u{1100}'..'\u{ffdc}').contains(&c) { 2 } else { 1 };
            }
            if !wrapped {
                h.end_line();
            }
        }
        h
    }
    fn all(hay: &Hay, q: &str, lines: bool) -> Hits {
        find(hay, &Query::new(q, lines).unwrap(), &|| false).unwrap()
    }
    fn places(hay: &Hay, q: &str, lines: bool) -> Vec<Vec<(i64, u32, u32)>> {
        let spans = |m: &Range<u32>| hay.spans(m).into_iter().map(|s| (s.row, s.from, s.last)).collect();
        all(hay, q, lines).at.iter().map(spans).collect()
    }
    fn said(items: serde_json::Value) -> Slab {
        slab(&serde_json::from_value::<Vec<ApiItem>>(items).unwrap(), "Claude")
    }

    #[test]
    fn upper_and_lower_case_are_the_same() {
        let h = screen(0, &["Error: an ERROR", "ÄPFEL und äpfel"]);
        assert_eq!(places(&h, "eRRor", true), [[(0, 0, 4)], [(0, 10, 14)]]);
        assert_eq!(places(&h, "äPFEL", true), [[(1, 0, 4)], [(1, 10, 14)]]);
        // one letter that is two when small doesn't move what is after it
        assert_eq!(places(&screen(0, &["İstanbul"]), "stan", true), [[(0, 1, 4)]]);
    }

    #[test]
    fn a_word_goes_on_over_a_wrapped_row_and_a_phrase_over_an_agents_line() {
        let h = screen(4, &["one long wo\\", "rd here", "  the next line  ", "  goes on"]);
        assert_eq!(places(&h, "word", false), [[(4, 9, 10), (5, 0, 1)]]);
        assert_eq!(places(&h, "next line goes", true), [[(6, 6, 14), (7, 2, 5)]]);
        assert!(places(&h, "next line goes", false).is_empty(), "two lines of a plain terminal are two lines");
        assert!(places(&h, "herethe", true).is_empty());
        // only over one line end: a new paragraph is another sentence
        assert!(places(&screen(0, &["one.", "", "two"]), "one. two", true).is_empty());
        assert_eq!(places(&h, "here ", true), [[(5, 3, 6)]], "a space typed on the way to the next word");
    }

    #[test]
    fn wide_letters_keep_their_cells() {
        let h = screen(0, &["你好 world 你好吗"]);
        assert_eq!(places(&h, "好", true), [[(0, 2, 2)], [(0, 13, 13)]]);
        assert_eq!(places(&h, "world", true), [[(0, 5, 9)]]);
        assert_eq!(places(&h, "好吗", true), [[(0, 13, 15)]]);
    }

    #[test]
    fn blanks_alone_find_nothing_and_matches_never_overlap() {
        assert!(Query::new("", true).is_none() && Query::new("  \t", true).is_none());
        assert_eq!(all(&screen(0, &["aaaa"]), "aa", true).at.len(), 2);
        assert_eq!(places(&screen(0, &["a  b"]), "a  b", true).len(), 1);
    }

    #[test]
    fn a_search_nobody_wants_any_more_stops_and_a_huge_one_ends() {
        let h = screen(0, &["x".repeat(3 * MOST + 9).as_str()]);
        let looks = std::cell::Cell::new(0);
        let stop = || looks.replace(looks.get() + 1) == 1;
        assert!(find(&h, &Query::new("y", true).unwrap(), &stop).is_none());
        assert_eq!(looks.get(), 2);
        let hits = all(&h, "x", true);
        assert_eq!((hits.at.len(), hits.more), (MOST, true));
        assert_eq!((hits.at[0].start, hits.at[MOST - 1].end), (2 * MOST as u32 + 9, 3 * MOST as u32 + 9), "the newest");
        let some = all(&screen(0, &["x".repeat(MOST).as_str()]), "x", true);
        assert_eq!((some.at.len(), some.more), (MOST, false));
    }

    #[test]
    fn the_transcript_reads_as_it_shows() {
        assert_eq!(plain("a **bold** `word`, 2 ** 3 and *this*"), "a bold word, 2 ** 3 and *this*");
        let s = said(serde_json::json!([
            {"k": "user", "o": 10, "ts": 5.0, "text": "Fix it", "paste": "line one"},
            {"k": "text", "o": 20, "text": "I'll read `find.rs`"},
            {"k": "tool", "o": 20, "verb": "Ran", "arg": "cargo test", "cmd": "cargo test -p core"},
            {"k": "result", "o": 30, "out": ""},
            {"k": "future", "o": 40, "text": "x"}
        ]));
        let got: Vec<_> = s.blocks.iter().map(|b| (b.who.as_str(), b.text.as_str(), b.at, b.n)).collect();
        assert_eq!(
            got,
            [
                ("You", "Fix it\nline one", 10, 0),
                ("Claude", "I'll read find.rs", 20, 0),
                ("Ran", "cargo test -p core", 20, 1)
            ]
        );
        // nothing matches from one message into the next
        assert!(all(&s.hay, "one i'll", true).at.is_empty());
    }

    #[test]
    fn an_excerpt_is_one_line_with_the_match_in_it() {
        let text = format!("{} before\n  the Match\nand after", "word ".repeat(30));
        let at = text.find("Match").unwrap();
        let (line, m) = excerpt(&text, at..at + 5);
        assert_eq!(&line[m], "Match");
        assert!(line.starts_with("…word") && line.ends_with("before the Match and after"), "{line}");
        assert_eq!(excerpt("Match", 0..5), ("Match".into(), 0..5));
        assert_eq!(excerpt("a\n\nb", 0..4).0, "a b");
    }

    fn found(here: Hay, past: Vec<Slab>, q: &str) -> Found {
        let mut f = Found { view: Some(0..100), ..Default::default() };
        put(&mut f, here, q);
        f.past = past.into_iter().map(|s| Past { hits: Arc::new(all(&s.hay, q, true)), slab: Arc::new(s) }).collect();
        f.line_up(true);
        f
    }
    fn put(f: &mut Found, here: Hay, q: &str) {
        let hits = all(&here, q, true);
        f.here = Some((Arc::new(here), Arc::new(hits)));
    }

    #[test]
    fn exactly_the_limit_in_the_transcript_is_a_complete_count() {
        let old = said(serde_json::json!([{"k":"text", "o":2, "text":"x".repeat(MOST)}]));
        let mut f = found(Hay::default(), vec![old], "x");
        assert_eq!((f.past_count(), f.more), (MOST, false));
        let older = said(serde_json::json!([{"k":"text", "o":1, "text":"x"}]));
        f.past.insert(0, Past { hits: Arc::new(all(&older.hay, "x", true)), slab: Arc::new(older) });
        f.line_up(false);
        assert_eq!((f.past_count(), f.more), (MOST, true));
        assert_eq!(f.block(f.hits[0]).unwrap().0.at, 2);
    }

    #[test]
    fn a_match_on_the_screen_and_in_the_transcript_counts_once() {
        let old = said(serde_json::json!([
            {"k": "user", "o": 1, "text": "Is the port taken?"},
            {"k": "text", "o": 2, "text": "The **port** is free. I will take the port now."}
        ]));
        let f = found(screen(0, &["⏺ The port is free. I will", "  take the port now."]), vec![old], "port");
        assert_eq!(f.hits.len(), 3);
        assert_eq!(f.past_count(), 1);
        let (b, at) = f.block(f.hits[0]).unwrap();
        assert_eq!((b.who.as_str(), &b.text[at]), ("You", "port"));
        assert_eq!(count(&f), "2 of 3", "it starts with the first one in view");
    }

    #[test]
    fn next_and_previous_go_round_through_the_older_ones() {
        let old = said(serde_json::json!([{"k": "user", "o": 1, "text": "cat and cat"}]));
        let mut f = found(screen(0, &["a cat sits"]), vec![old], "cat");
        let mut seen = vec![f.cur.unwrap()];
        for by in [1, 1, 1, -1] {
            f.step(by);
            seen.push(f.cur.unwrap());
        }
        assert_eq!(seen, [2, 0, 1, 2, 1]);
        assert_eq!(count(&found(screen(0, &["none"]), vec![], "cat")), "No matches");
        let mut part = found(screen(0, &["none"]), vec![], "cat");
        part.partial = true;
        assert_eq!(count(&part), "No matches here");
        // Shifting here when older identical rows prepend keeps the current match on the original row
        let mut f = found(screen(0, &["same cat"]), vec![], "cat");
        assert_eq!(f.cur, Some(0));
        f.shift_here(1);
        let h = Arc::new(screen(0, &["same cat", "same cat"]));
        let hits = Arc::new(all(&h, "cat", false));
        f.here = Some((h, hits));
        f.line_up(false);
        assert_eq!(f.cur, Some(1), "stays on the original row after an identical older row prepends");
    }

    #[test]
    fn text_that_keeps_coming_never_moves_the_current_match() {
        let rows = ["one cat here", "two cat there", "three cat"];
        let mut f = found(screen(0, &rows), vec![], "cat");
        f.step(1);
        assert_eq!(f.cur, Some(1));
        // more below it, and the terminal's own line scrolled up with it
        put(&mut f, screen(0, &["one cat here", "two cat there", "three cat", "four cat", "five cat"]), "cat");
        f.line_up(false);
        assert_eq!((f.cur, count(&f).as_str()), (Some(1), "2 of 5"));
        // a full-screen program: the whole screen moved up by one
        put(&mut f, screen(0, &["two cat there", "three cat", "four cat", "five cat"]), "cat");
        f.line_up(false);
        assert_eq!(f.cur, Some(0));
        // it left the screen, and the transcript doesn't have it yet: no other match takes its place
        put(&mut f, screen(0, &["three cat", "four cat", "five cat"]), "cat");
        f.line_up(false);
        assert_eq!((f.cur, count(&f).as_str()), (None, "3 matches"));
        // the transcript has it: that one
        let s = said(serde_json::json!([{"k": "text", "o": 9, "text": "one cat here\ntwo cat there\nthree cat"}]));
        f.past = vec![Past { hits: Arc::new(all(&s.hay, "cat", true)), slab: Arc::new(s) }];
        f.line_up(false);
        assert_eq!((f.past_count(), f.cur), (2, Some(1)));
        // older ones read in before it change its number, not the match
        let s = said(serde_json::json!([{"k": "user", "o": 1, "text": "my cat"}]));
        f.past.insert(0, Past { hits: Arc::new(all(&s.hay, "cat", true)), slab: Arc::new(s) });
        f.line_up(false);
        assert_eq!(count(&f), "3 of 6");
        assert_eq!(f.block(f.current().unwrap()).unwrap().0.at, 9);
    }

    #[test]
    fn typing_on_stays_at_the_same_place() {
        let rows = ["cat one", "cat two", "car", "cat two again"];
        let mut f = found(screen(0, &rows), vec![], "ca");
        f.step(1);
        put(&mut f, screen(0, &rows), "cat t");
        f.line_up(true);
        assert_eq!((f.cur, f.hits.len()), (Some(0), 2));
        put(&mut f, screen(0, &rows), "car");
        f.line_up(true);
        assert_eq!((f.cur, f.hits.len()), (Some(0), 1));
    }

    #[test]
    fn a_page_asks_the_transcript_only_for_what_it_does_not_show() {
        let old = said(serde_json::json!([
            {"k": "user", "o": 1, "text": "cat a"}, {"k": "user", "o": 50, "text": "cat b"}
        ]));
        let mut f = found(screen(0, &["cat b"]), vec![old], "cat");
        f.view = None;
        f.shown_from = Some(50);
        f.go(0);
        f.line_up(false);
        assert_eq!((f.hits.len(), f.past_count(), f.cur), (2, 1, Some(0)));
        // the page has read further back: the same match is on it now
        f.shown_from = Some(1);
        put(&mut f, screen(0, &["cat a", "cat b"]), "cat");
        f.line_up(false);
        assert_eq!((f.hits.len(), f.past_count(), f.cur), (2, 0, Some(0)));
    }

    #[test]
    fn going_to_an_older_match_stays_on_its_own_message_and_beside_markdown_links() {
        // Two identical short messages: choosing the older one must land on the older message, not the newer one (#950 #7).
        let old = said(serde_json::json!([
            {"k": "user", "id": "m1", "o": 1, "text": "ok"},
            {"k": "user", "id": "m2", "o": 50, "text": "ok"}
        ]));
        let mut f = Found { view: None, shown_from: Some(50), ..Default::default() };
        f.set_rows_of(vec![(0..1, "m2".into())]);
        put(&mut f, screen(0, &["ok"]), "ok");
        f.past = vec![Past { hits: Arc::new(all(&old.hay, "ok", true)), slab: Arc::new(old) }];
        f.line_up(true);
        f.go(0); // pick the older "ok" in m1
        assert!(matches!(f.current(), Some(Hit::Past { .. })));
        // Page loads m1 above m2: current match must move to m1 (hit 0), NOT m2 (hit 1).
        f.shown_from = Some(1);
        f.set_rows_of(vec![(0..1, "m1".into()), (1..2, "m2".into())]);
        put(&mut f, screen(0, &["ok", "ok"]), "ok");
        f.line_up(false);
        assert_eq!((f.hits.len(), f.past_count(), f.cur), (2, 0, Some(0)));

        // Beside a Markdown link, raw transcript keeps the URL while page text strips it (#950 #8).
        let link = said(serde_json::json!([
            {"k": "text", "id": "m3", "o": 1, "text": "See [guide](https://example.com/guide) for cat"},
            {"k": "text", "id": "m4", "o": 50, "text": "Later message"}
        ]));
        let mut f = Found { view: None, shown_from: Some(50), ..Default::default() };
        f.set_rows_of(vec![(0..1, "m4".into())]);
        put(&mut f, screen(0, &["Later message"]), "cat");
        f.past = vec![Past { hits: Arc::new(all(&link.hay, "cat", true)), slab: Arc::new(link) }];
        f.line_up(true);
        assert_eq!(f.cur, Some(0));
        // Page loads m3 with rendered text (no URL): still resolves to m3's match.
        f.shown_from = Some(1);
        f.set_rows_of(vec![(0..1, "m3".into()), (1..2, "m4".into())]);
        put(&mut f, screen(0, &["See guide for cat", "Later message"]), "cat");
        f.line_up(false);
        assert_eq!((f.hits.len(), f.past_count(), f.cur), (1, 0, Some(0)));
    }

    #[test]
    fn marks_are_only_for_the_rows_in_view() {
        let h = screen(0, &["cat", "a c\\", "at", "cat"]);
        let hits = all(&h, "cat", true);
        let rows: Vec<_> = in_rows(&h, &hits, Some(1), 2..3).into_iter().map(|(s, c)| (s.row, s.from, c)).collect();
        assert_eq!(rows, [(2, 0, true)]);
        let (s, _) = &in_rows(&h, &hits, None, 0..1)[0];
        assert!(h.spelled(s).eq([(0, 'c'), (1, 'a'), (2, 't')]) && is_same('C', 'c'));
    }
}
