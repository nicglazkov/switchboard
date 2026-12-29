//! Search everything that was said (#169): GET /api/search, and a chat opened at a message it found. No drawing and no
//! network here. What comes back is the text of chats, so nothing of it is written to a log or kept on disk.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::ops::Range;

use serde::Deserialize;

use crate::CoreError;
use crate::api::{lenient_opt, lenient_vec};
use crate::net::enc;
use crate::talk::{Page, Row};

/// What is asked. An empty text asks nothing.
#[derive(Clone, Default, PartialEq)]
pub struct Query {
    pub text: String,
    /// "" is every one of them, for these three.
    pub machine: String,
    pub folder: String,
    pub agent: String,
    /// Only what was said since then.
    pub from: Option<f64>,
    /// How many chats at once. 0 leaves it to the server.
    pub limit: usize,
}

/// The most chats the server gives at once, and how many it gives when nobody says.
const PAGE_MAX: usize = 100;
const PAGE: usize = 30;

impl Query {
    pub fn path(&self, before: Option<&str>) -> String {
        let mut p = format!("/api/search?q={}", enc(&self.text));
        let from = self.from.map(|f| format!("{f:.0}")).unwrap_or_default();
        let limit = if self.limit > 0 { self.limit.to_string() } else { String::new() };
        for (k, v) in [
            ("machine", self.machine.as_str()),
            ("folder", &self.folder),
            ("agent", &self.agent),
            ("from", &from),
            ("limit", &limit),
            ("before", before.unwrap_or_default()),
        ] {
            if !v.is_empty() {
                p.push_str(&format!("&{k}={}", enc(v)));
            }
        }
        p
    }
}

#[derive(Clone, Default, Deserialize)]
pub struct Found {
    #[serde(default, deserialize_with = "lenient_vec")]
    pub chats: Vec<Chat>,
    #[serde(default)]
    pub total: u64,
    /// What the next page asks with, sent back as it is.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub next: Option<String>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub missing: Vec<Missing>,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub reading: Vec<Reading>,
}

#[derive(Clone, Default, Deserialize)]
pub struct Chat {
    pub machine: String,
    pub sid: String,
    #[serde(default)]
    pub label: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub agent: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub model: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub folder: Option<String>,
    /// When its newest match was said.
    #[serde(default)]
    pub last: f64,
    /// How many of its messages match. `hits` are the newest of them.
    #[serde(default)]
    pub count: u64,
    #[serde(default, deserialize_with = "lenient_vec")]
    pub hits: Vec<Hit>,
}

impl Chat {
    pub fn key(&self) -> String {
        format!("{}:{}", self.machine, self.sid)
    }

    pub fn title(&self) -> &str {
        self.title.as_deref().filter(|t| !t.trim().is_empty()).unwrap_or("Untitled")
    }

    /// Who wrote what the person did not.
    pub fn agent_name(&self) -> &'static str {
        crate::accounts::Agent::known(self.agent.as_deref()).map_or("Unknown provider", crate::handover::provider)
    }

    /// The order of the list: the newest match first.
    fn order(&self, other: &Chat) -> Ordering {
        other.last.total_cmp(&self.last).then_with(|| (&self.sid, &self.machine).cmp(&(&other.sid, &other.machine)))
    }

    /// How many matches are not in `hits`.
    pub fn more(&self) -> u64 {
        self.count.saturating_sub(self.hits.len() as u64)
    }
}

/// A message with a match.
#[derive(Clone, Default, PartialEq, Deserialize)]
pub struct Hit {
    /// Where it stands in the chat.
    pub o: u64,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub ts: Option<f64>,
    #[serde(default)]
    pub who: String,
    /// A piece of it, cut where a match begins and ends.
    #[serde(default, deserialize_with = "lenient_vec")]
    pub parts: Vec<(String, bool)>,
}

// The index folds runs of whitespace. Keep offsets in the original UTF-8 text.
fn occurrences<'a>(text: &'a str, phrase: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
    let mut words = phrase.split_whitespace();
    let first = words.next().unwrap_or_default();
    text.match_indices(first).filter_map(move |(start, found)| {
        let mut tail = &text[start + found.len()..];
        for word in words.clone() {
            let trimmed = tail.trim_start();
            if trimmed.len() == tail.len() {
                return None;
            }
            tail = trimmed.strip_prefix(word)?;
        }
        Some(start..text.len() - tail.len())
    })
}

impl Hit {
    pub fn yours(&self) -> bool {
        self.who == "you"
    }

    /// The piece as one line, and where its matches are.
    pub fn line(&self) -> (String, Vec<std::ops::Range<usize>>) {
        let (mut text, mut marks) = (String::new(), Vec::new());
        for (part, on) in &self.parts {
            let from = text.len();
            // (one blank for each: the places stay true)
            text.extend(part.chars().map(|c| if c.is_whitespace() { ' ' } else { c }));
            if *on && text.len() > from {
                marks.push(from..text.len());
            }
        }
        (text, marks)
    }

    /// Where the found words are in the whole message.
    pub fn marks(&self, text: &str) -> Vec<std::ops::Range<usize>> {
        let mut out: Vec<std::ops::Range<usize>> = Vec::new();
        let mut seen = HashSet::new();
        for (word, on) in &self.parts {
            if !*on || word.trim().is_empty() || !seen.insert(word) {
                continue;
            }
            out.extend(occurrences(text, word));
        }
        out.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
        let mut end = 0;
        out.retain(|r| {
            let keep = r.start >= end;
            if keep {
                end = r.end;
            }
            keep
        });
        out
    }
}

/// A computer that is not in the results.
#[derive(Clone, Default, Deserialize)]
pub struct Missing {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub why: Option<String>,
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub text: String,
    /// What that computer said when it could not search ("Too much matches that. Add a word.").
    #[serde(default, deserialize_with = "lenient_opt")]
    pub error: Option<String>,
}

/// A computer whose results may lack something.
#[derive(Clone, Default, Deserialize)]
pub struct Reading {
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub partial: bool,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub left: Option<u64>,
    /// Chats last used before then are not in its index.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub cut: Option<f64>,
    #[serde(default)]
    pub full: bool,
}

impl Found {
    pub fn disabled(&self, machine: &str) -> bool {
        self.missing.iter().any(|m| m.machine == machine && m.why.as_deref() == Some("off"))
    }

    /// The next page goes below what is here. What a computer says about itself there counts from now on, and what one
    /// said before stays: the pages from then still lack something.
    pub fn add(&mut self, page: Found) {
        self.chats.retain(|chat| !page.disabled(&chat.machine));
        self.reading.retain(|r| !page.disabled(&r.machine));
        let have: HashSet<String> = self.chats.iter().map(Chat::key).collect();
        self.chats.extend(page.chats.into_iter().filter(|c| !have.contains(&c.key())));
        self.next = page.next;
        self.total = if page.missing.iter().any(|m| m.why.as_deref() == Some("off")) {
            page.total.max(self.chats.len() as u64)
        } else {
            self.total.max(page.total).max(self.chats.len() as u64)
        };
        self.missing.retain(|m| page.missing.iter().all(|n| n.machine != m.machine));
        self.missing.extend(page.missing);
        self.reading.retain(|r| page.reading.iter().all(|n| n.machine != r.machine));
        self.reading.extend(page.reading);
    }

    /// The same search made again (`again`). The chats of a computer that didn't answer this time stay.
    pub fn renew(&mut self, new: Found) {
        let old = std::mem::replace(self, new);
        let have: HashSet<String> = self.chats.iter().map(Chat::key).collect();
        let silent = |c: &Chat| {
            self.missing.iter().any(|m| m.machine == c.machine && m.why.as_deref() != Some("off"))
                && !have.contains(&c.key())
        };
        let kept: Vec<Chat> = old.chats.into_iter().filter(silent).collect();
        if !kept.is_empty() {
            self.chats.extend(kept);
            if !self.missing.iter().any(|m| m.why.as_deref() == Some("off")) {
                self.total = self.total.max(old.total);
            }
            self.total = self.total.max(self.chats.len() as u64);
            self.chats.sort_by(Chat::order);
        }
    }

    /// Where the list goes on from the chat at `ix` once it is `new`: that chat, or the next one that is still there.
    pub fn place_in(&self, ix: usize, new: &[Chat]) -> usize {
        let old = self.chats.get(ix..).unwrap_or_default();
        old.iter().find_map(|c| new.iter().position(|n| n.key() == c.key())).unwrap_or(ix.min(new.len()))
    }

    /// A computer still reads its older chats: asking again brings more.
    pub fn partial(&self) -> bool {
        self.reading.iter().any(|r| r.partial)
    }

    /// Which computers the results lack something of, in sentences.
    pub fn gaps(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .missing
            .iter()
            .map(|m| {
                let text = if m.text.is_empty() {
                    format!("No results from {}. Check the computer and search again.", m.label)
                } else {
                    m.text.clone()
                };
                match m.error.as_deref().map(str::trim).filter(|e| !e.is_empty()) {
                    Some(why) => format!("{text} {why}"),
                    None => text,
                }
            })
            .collect();
        for r in &self.reading {
            let who = if r.label.trim().is_empty() { &r.machine } else { &r.label };
            if r.partial {
                let left = r.left.filter(|n| *n > 0).map(|n| format!(" ({n} left)")).unwrap_or_default();
                out.push(format!("{who} is still reading its older chats{left}."));
            }
            if let Some(cut) = r.cut {
                out.push(format!("On {who}, chats last used before {} aren't searched.", crate::fmt::date_year(cut)));
            }
            if r.full {
                out.push(format!(
                    "{who}'s disk is almost full, so search is waiting for space and its newest chats may be missing."
                ));
            }
        }
        out
    }
}

/// The most pages `again` reads when refreshing a long list (#932, #950).
const AGAIN_PAGES: usize = 5;

/// The same search again, down to the last chat of `had`: what came in between is in it, up to `AGAIN_PAGES` pages.
pub fn again<E>(q: &Query, had: &[Chat], ask: impl Fn(&Query, Option<&str>) -> Result<Found, E>) -> Result<Found, E> {
    let q = Query { limit: had.len().clamp(PAGE, PAGE_MAX), ..q.clone() };
    let mut out = ask(&q, None)?;
    let mut pages = 1usize;
    while pages < AGAIN_PAGES
        && let (Some(next), Some(low), Some(end)) = (out.next.clone(), out.chats.last(), had.last())
    {
        if low.order(end) != Ordering::Less {
            break;
        }
        let n = out.chats.len();
        out.add(ask(&q, Some(&next))?);
        pages += 1;
        if out.chats.len() == n {
            break;
        }
    }
    Ok(out)
}

/// Why a search failed, in words.
pub fn wrong(e: &CoreError) -> String {
    if crate::asleep::unknown(e) {
        return "Update Switchboard on your home computer to search messages.".into();
    }
    e.to_string()
}

/// A line of the chat that was opened. What its agent did between two messages is one of them.
#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    You(String),
    /// What the person pasted into the message at `o`.
    Pasted {
        o: u64,
        text: String,
    },
    Agent(String),
    Note(String),
    Steps(String),
}

impl Line {
    pub fn text(&self) -> &str {
        match self {
            Line::You(t) | Line::Agent(t) | Line::Note(t) | Line::Steps(t) | Line::Pasted { text: t, .. } => t,
        }
    }
}

/// The first of the message's lines (`at`) that has a found word, else its first one.
pub fn line_of(hit: &Hit, lines: &[Line], at: Range<usize>) -> Option<usize> {
    let mut candidates =
        (at.start..at.end.min(lines.len())).filter(|&n| !matches!(lines[n], Line::Steps(_) | Line::Note(_)));
    let first = candidates.next()?;
    if candidates.next().is_none() {
        return Some(first);
    }
    let excerpt = hit.parts.iter().map(|(part, _)| part.as_str()).collect::<String>();
    let excerpt = excerpt.trim_matches('…').trim();
    let mut fallback = None;
    for (n, line) in lines.iter().enumerate().take(at.end).skip(first) {
        if matches!(line, Line::Steps(_) | Line::Note(_)) {
            continue;
        }
        if !excerpt.is_empty() && occurrences(line.text(), excerpt).next().is_some() {
            return Some(n);
        }
        if fallback.is_none()
            && hit
                .parts
                .iter()
                .any(|(part, on)| *on && !part.trim().is_empty() && occurrences(line.text(), part).next().is_some())
        {
            fallback = Some(n);
        }
    }
    fallback.or(Some(first))
}

/// How much of a pasted text shows until it is opened.
const SHORT: usize = 600;
const SHORT_LINES: usize = 8;
/// How much of a long line shows before a match in it.
const LEAD: usize = 120;

/// A long pasted text cut to its start, or to the part with its first match. None: it is short.
pub fn short(text: &str, marks: &[Range<usize>]) -> Option<(String, Vec<Range<usize>>)> {
    let end = |from: usize| {
        let mut lines = 0;
        for (n, (at, c)) in text[from..].char_indices().enumerate() {
            lines += usize::from(c == '\n');
            if n == SHORT || lines == SHORT_LINES {
                return from + at;
            }
        }
        text.len()
    };
    let (mut from, mut to) = (0, end(0));
    if let Some(m) = marks.first().filter(|m| m.end > to) {
        let back = text[..m.start].char_indices().rev().nth(LEAD - 1).map_or(0, |(at, _)| at);
        from = text[back..m.start].rfind('\n').map_or(back, |n| back + n + 1);
        to = end(from).max(m.end);
    }
    if from == 0 && to == text.len() {
        return None;
    }
    let mut out = String::from(if from > 0 { "…" } else { "" });
    let head = out.len();
    out.push_str(&text[from..to]);
    if to < text.len() {
        out.push('…');
    }
    let marks = marks.iter().filter(|m| m.start >= from && m.end <= to);
    Some((out, marks.map(|m| m.start - from + head..m.end - from + head).collect()))
}

/// The lines of what was read, and which of them are the message at `o`.
pub fn lines(page: &Page, o: u64) -> (Vec<Line>, Range<usize>) {
    let (mut out, mut at) = (Vec::new(), 0..0);
    let mut steps: Option<(String, usize)> = None;
    let close = |steps: &mut Option<(String, usize)>, out: &mut Vec<Line>| {
        if let Some((first, more)) = steps.take() {
            out.push(Line::Steps(match more {
                0 => first,
                1 => format!("{first}, and 1 more step"),
                n => format!("{first}, and {n} more steps"),
            }));
        }
    };
    for n in 0..page.row_count() {
        let Some(row) = page.row(n) else { continue };
        let line = match row {
            Row::Tool { verb, what, .. } => {
                match &mut steps {
                    Some((_, more)) => *more += 1,
                    None => steps = Some((format!("{verb} {}", what.lines().next().unwrap_or_default()), 0)),
                }
                continue;
            }
            Row::Thought(_) => continue,
            Row::You(t) | Row::Said(t) => {
                close(&mut steps, &mut out);
                if page.row_offset(n) == Some(o) {
                    at = if at.is_empty() { out.len() } else { at.start }..out.len() + 1;
                }
                if matches!(row, Row::You(_)) { Line::You(t.into()) } else { Line::Agent(t.into()) }
            }
            Row::Pasted { o: from, text } => {
                close(&mut steps, &mut out);
                if from == Some(o) {
                    at = if at.is_empty() { out.len() } else { at.start }..out.len() + 1;
                }
                Line::Pasted { o: from.unwrap_or_default(), text: text.into() }
            }
            Row::Note { text, .. } => {
                close(&mut steps, &mut out);
                Line::Note(text.into())
            }
        };
        out.push(line);
    }
    close(&mut steps, &mut out);
    (out, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_asks_only_for_what_was_picked() {
        let mut q = Query { text: "red & blue".into(), ..Default::default() };
        assert_eq!(q.path(None), format!("/api/search?q={}", enc("red & blue")));
        q.agent = "codex".into();
        q.from = Some(1791000000.4);
        assert!(!q.path(None).contains("limit") && Query { limit: 60, ..q.clone() }.path(None).ends_with("&limit=60"));
        assert!(
            q.path(Some("5.0,a,desk")).ends_with(&format!("&agent=codex&from=1791000000&before={}", enc("5.0,a,desk")))
        );
    }

    #[test]
    fn a_match_is_marked_in_its_piece_and_in_the_whole_message() {
        let h: Hit = serde_json::from_value(serde_json::json!({"o": 5, "who": "you",
            "parts": [["Die ", false], ["Größe", true], ["\nof the ", false], ["header", true]]}))
        .unwrap();
        let (line, marks) = h.line();
        assert_eq!(line, "Die Größe of the header");
        assert_eq!(marks.iter().map(|r| &line[r.clone()]).collect::<Vec<_>>(), ["Größe", "header"]);
        let whole = "First.\nDie Größe\nof the header, and header two";
        assert_eq!(h.marks(whole).iter().map(|r| &whole[r.clone()]).collect::<Vec<_>>(), ["Größe", "header", "header"]);
    }

    #[test]
    fn search_names_the_provider_of_the_reply() {
        let name = |agent: &str| Chat { agent: Some(agent.into()), ..Default::default() }.agent_name();
        assert_eq!(name("codex"), "Codex");
        assert_eq!(name("opencode"), "OpenCode");
        assert_eq!(name("future"), "Unknown provider");
    }

    #[test]
    fn overlapping_words_are_marked_once() {
        let h = Hit { parts: vec![("head".into(), true), ("header".into(), true)], ..Default::default() };
        assert_eq!(h.marks("a header"), vec![2..8]);
        let repeated = Hit { parts: vec![("a".into(), true); 100], ..Default::default() };
        let marks = repeated.marks(&"a".repeat(1000));
        assert_eq!(marks.len(), 1000);
        // Retaining non-overlapping ranges does not shrink the buffer. Catch collecting all 100 copies first.
        assert!(marks.capacity() < 100_000);
    }

    #[test]
    fn computers_that_lack_something_are_named() {
        let f: Found = serde_json::from_value(serde_json::json!({
            "chats": [{"machine": "studio", "sid": "a", "count": 5, "hits": [{"o": 1}, {"bad": 1}]}, 7],
            "missing": [{"label": "Laptop", "why": "offline", "text": "Laptop is off or out of reach."}],
            "reading": [{"label": "Tower", "partial": true, "left": 12}, {"label": "Studio", "full": true}]}))
        .unwrap();
        assert_eq!((f.chats.len(), f.chats[0].hits.len(), f.chats[0].more()), (1, 1, 4));
        assert!(f.partial());
        assert_eq!(
            f.gaps(),
            [
                "Laptop is off or out of reach.",
                "Tower is still reading its older chats (12 left).",
                "Studio's disk is almost full, so search is waiting for space and its newest chats may be missing."
            ]
        );
    }

    #[test]
    fn a_cutoff_names_the_computer_and_date() {
        let f: Found = serde_json::from_value(serde_json::json!({
            "chats": [], "reading": [{"machine":"a", "label":"Laptop", "cut":1700000000, "full":true}, {"machine":"b","label":"Other"}]
        }))
        .unwrap();
        let date = crate::fmt::date_year(1_700_000_000.);
        assert!(date.contains("2023"));
        assert!(f.chats.is_empty());
        assert_eq!(
            f.gaps(),
            [
                format!("On Laptop, chats last used before {date} aren't searched."),
                "Laptop's disk is almost full, so search is waiting for space and its newest chats may be missing."
                    .to_string()
            ]
        );
    }

    #[test]
    fn the_opened_chat_folds_its_steps_and_finds_the_message() {
        let t = serde_json::from_value(serde_json::json!({"start": 0, "end": 90, "items": [
            {"k": "user", "o": 0, "text": "Fix it"},
            {"k": "tool", "o": 10, "id": "1", "verb": "Ran", "arg": "npm test\nmore"}, {"k": "result", "o": 20, "id": "1"},
            {"k": "think", "o": 25, "text": "Hm"},
            {"k": "tool", "o": 30, "id": "2", "verb": "Read", "arg": "a.txt"},
            {"k": "text", "o": 40, "text": "Fix it"}, {"k": "tool", "o": 40, "id": "3", "verb": "Ran", "arg": "ls"}]}))
        .unwrap();
        let mut p = Page::default();
        p.take(None, t);
        let (l, at) = lines(&p, 40);
        assert_eq!(
            l,
            [
                Line::You("Fix it".into()),
                Line::Steps("Ran npm test, and 1 more step".into()),
                Line::Agent("Fix it".into()),
                Line::Steps("Ran ls".into())
            ]
        );
        assert_eq!(at, 2..3, "the same words said before are not it");
        assert!(lines(&p, 7000).1.is_empty());
    }

    fn hit(word: &str) -> Hit {
        Hit { o: 10, parts: vec![(word.into(), true)], ..Default::default() }
    }

    #[test]
    fn a_codex_history_hit_points_between_a_patch_and_the_last_reply() {
        let mut page = Page::default();
        let reply = serde_json::json!({"start":0,"end":90,"items":[
            {"k":"tool","id":"patch","o":1,"verb":"Edited","path":"src/file.rs"},
            {"k":"result","id":"patch","o":2,"add":1,"cut":0,"patch":[["a",0,1,"new()"]]},
            {"k":"text","o":10,"text":"Middle needle"},
            {"k":"user","o":20,"text":"Continue"},
            {"k":"text","o":30,"text":"Done"}]});
        page.take(None, serde_json::from_value(reply).unwrap());
        let (rows, at) = lines(&page, 10);
        let index = line_of(&hit("needle"), &rows, at).unwrap();
        assert!(matches!(&rows[index], Line::Agent(text) if text == "Middle needle"));
        assert!(index > 0 && index + 1 < rows.len());
    }

    #[test]
    fn two_blocks_can_match_in_one_record() {
        let mut page = Page::default();
        let reply = serde_json::json!({"start":0,"end":90,"items":[
            {"k":"text","o":10,"text":"First fern"}, {"k":"text","o":10,"text":"Second\nfern"}]});
        page.take(None, serde_json::from_value(reply).unwrap());
        let (rows, at) = lines(&page, 10);
        let mut second = hit("fern");
        second.parts.insert(0, ("Second ".into(), false));
        assert_eq!(line_of(&second, &rows, at), Some(1));
    }

    #[test]
    fn phrase_skips_steps_and_keeps_original_offsets() {
        let text = "🌱 green\n  fern";
        let rows = [Line::Agent("fern".into()), Line::Steps("green fern".into()), Line::Agent(text.into())];
        let h = hit("green fern");
        assert_eq!(line_of(&h, &rows, 0..4), Some(2));
        assert_eq!(&text[h.marks(text)[0].clone()], "green\n  fern");
        assert_eq!(line_of(&h, &rows, 4..6), None);
    }

    #[test]
    fn what_was_pasted_is_a_line_of_its_message() {
        let mut p = Page::default();
        let t = serde_json::json!({"start": 0, "end": 90, "items": [
            {"k": "user", "o": 10, "text": "Why this?", "paste": "error: no header", "pasted": 1},
            {"k": "text", "o": 20, "text": "A typo"}, {"k": "user", "o": 30, "text": "", "paste": "only a paste"}]});
        p.take(None, serde_json::from_value(t).unwrap());
        let (l, at) = lines(&p, 10);
        let pasted = |o, text: &str| Line::Pasted { o, text: text.into() };
        assert_eq!(
            l,
            [
                Line::You("Why this?".into()),
                pasted(10, "error: no header"),
                Line::Agent("A typo".into()),
                pasted(30, "only a paste")
            ]
        );
        assert_eq!(at, 0..2);
        assert_eq!(line_of(&hit("header"), &l, at.clone()), Some(1), "the match is in the paste");
        assert_eq!(line_of(&hit("Why"), &l, at.clone()), Some(0));
        assert_eq!(line_of(&hit("gone"), &l, at), Some(0));
        assert_eq!(lines(&p, 30).1, 3..4, "nothing was typed with it");
    }

    #[test]
    fn a_long_paste_is_cut_around_its_match() {
        assert_eq!(short("a header", &hit("header").marks("a header")), None);
        let text = format!("{}the größe of it\n{}", "line\n".repeat(400), "end\n".repeat(400));
        let marks = hit("größe").marks(&text);
        let (cut, on) = short(&text, &marks).unwrap();
        assert!(cut.starts_with("…the größe of it\nend\n") && cut.ends_with('…'), "{cut}");
        assert_eq!(cut.lines().count(), SHORT_LINES);
        assert_eq!(on.iter().map(|r| &cut[r.clone()]).collect::<Vec<_>>(), ["größe"]);
        // one long line, and no match: its start
        let long = "é".repeat(5000) + "header" + &"é".repeat(5000);
        let (cut, on) = short(&long, &hit("header").marks(&long)).unwrap();
        assert_eq!((cut.chars().count(), &cut[on[0].clone()]), (SHORT + 2, "header"));
        let (cut, on) = short(&long, &[]).unwrap();
        assert!(cut.starts_with('é') && cut.chars().count() == SHORT + 1 && on.is_empty());
    }

    fn page(chats: &[(&str, &str, f64)], next: Option<&str>) -> Found {
        let chats: Vec<_> =
            chats.iter().map(|(m, s, l)| serde_json::json!({"machine": m, "sid": s, "last": l})).collect();
        serde_json::from_value(serde_json::json!({"total": chats.len(), "chats": chats, "next": next})).unwrap()
    }

    fn sids(f: &Found) -> Vec<&str> {
        f.chats.iter().map(|c| c.sid.as_str()).collect()
    }

    fn missing(m: &str) -> Vec<Missing> {
        vec![Missing { machine: m.into(), text: format!("{m} is off."), ..Default::default() }]
    }

    #[test]
    fn a_later_page_names_its_computers_too() {
        let mut f = page(&[("studio", "a", 9.)], Some("n"));
        f.reading =
            vec![Reading { machine: "tower".into(), label: "Tower".into(), partial: true, ..Default::default() }];
        let mut more = page(&[("studio", "a", 9.), ("studio", "b", 5.)], None);
        more.total = 1;
        more.missing = missing("laptop");
        f.add(more);
        assert_eq!(f.total, 2);
        assert_eq!((sids(&f), f.next.is_none()), (vec!["a", "b"], true));
        assert_eq!(f.gaps(), ["laptop is off.", "Tower is still reading its older chats."]);
        let mut more = page(&[], None);
        more.missing = missing("laptop");
        f.add(more);
        assert_eq!(f.gaps().len(), 2, "each computer is named once");
    }

    #[test]
    fn a_search_made_again_reads_as_far_as_the_list_went() {
        let had = [("s", "a", 9.), ("s", "b", 7.), ("s", "c", 5.)];
        let had = page(&had, None).chats;
        let q = Query { text: "x".into(), ..Default::default() };
        let pages = |before: Option<&str>| match before {
            None => page(&[("s", "a", 9.), ("t", "new", 8.)], Some("1")),
            Some("1") => page(&[("s", "b", 7.), ("t", "newer", 6.)], Some("2")),
            Some("2") => page(&[("s", "c", 5.), ("s", "d", 4.)], Some("3")),
            _ => panic!("nobody has opened that page"),
        };
        let got = again::<()>(&q, &had, |q, before| {
            assert_eq!(q.limit, 30);
            Ok(pages(before))
        });
        let got = got.unwrap();
        assert_eq!(sids(&got), ["a", "new", "b", "newer", "c", "d"]);
        assert_eq!(got.next.as_deref(), Some("3"));
        assert!(again(&q, &had, |_, before| if before.is_some() { Err(()) } else { Ok(pages(None)) }).is_err());
    }

    #[test]
    fn a_search_made_again_caps_its_page_reads() {
        let had = page(&[("s", "old", 1.)], None).chats;
        let q = Query { text: "x".into(), ..Default::default() };
        let asks = std::cell::Cell::new(0usize);
        let got = again::<()>(&q, &had, |_, _| {
            let k = asks.get() + 1;
            asks.set(k);
            Ok(page(&[("s", &format!("c{k}"), 1000. - k as f64)], Some(&format!("p{k}"))))
        })
        .unwrap();
        assert_eq!(asks.get(), AGAIN_PAGES);
        assert_eq!(got.chats.len(), AGAIN_PAGES);
    }

    #[test]
    fn turning_search_off_removes_old_hits_on_refresh_and_more() {
        for more in [false, true] {
            let mut f = page(&[("s", "a", 9.), ("t", "b", 8.)], None);
            let mut new = page(&[("s", "a", 9.)], None);
            f.reading.push(Reading { machine: "t".into(), partial: true, ..Default::default() });
            new.missing = vec![Missing { machine: "t".into(), why: Some("off".into()), ..Default::default() }];
            if more {
                f.add(new);
            } else {
                f.renew(new);
            }
            assert_eq!(sids(&f), ["a"]);
            assert!(!f.partial());
        }
    }

    #[test]
    fn a_silent_computer_does_not_restore_the_total_of_a_disabled_one() {
        let mut f = page(&[("s", "a", 9.), ("t", "b", 8.), ("u", "c", 7.)], None);
        let mut new = page(&[("s", "a", 9.)], None);
        new.missing = missing("t");
        new.missing.push(Missing { machine: "u".into(), why: Some("off".into()), ..Default::default() });
        f.renew(new);
        assert_eq!(sids(&f), ["a", "b"]);
        assert_eq!(f.total, 2);
    }

    #[test]
    fn a_computer_that_drops_out_keeps_its_chats_and_the_place_stays() {
        let mut f = page(&[("s", "a", 9.), ("t", "b", 8.), ("s", "c", 7.), ("s", "d", 6.)], None);
        let mut new = page(&[("s", "new", 10.), ("s", "a", 9.), ("s", "d", 6.)], None);
        new.missing = missing("t");
        let old = Found { chats: f.chats.clone(), ..Default::default() };
        f.renew(new);
        assert_eq!(sids(&f), ["new", "a", "b", "d"], "c is gone, and its computer answered");
        assert_eq!(f.total, 4);
        assert_eq!([0, 1, 2, 9].map(|ix| old.place_in(ix, &f.chats)), [1, 2, 3, 4]);
        let mut fresh = page(&[("s", "new", 10.), ("s", "a", 9.), ("s", "c", 7.), ("s", "d", 6.)], None);
        fresh.missing = missing("t");
        f.renew(fresh);
        assert_eq!((f.total, f.chats.len()), (5, 5));
    }

    #[test]
    fn why_a_computer_could_not_search_is_said() {
        let f: Found = serde_json::from_value(serde_json::json!({"missing": [{"machine": "studio", "label": "Studio",
            "why": "error", "text": "Studio could not search its chats.", "error": "Too much matches that. Add a word."}]}))
        .unwrap();
        assert_eq!(f.gaps(), ["Studio could not search its chats. Too much matches that. Add a word."]);
    }
}
