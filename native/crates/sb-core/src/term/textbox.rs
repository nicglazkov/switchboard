//! Whether an agent's screen shows its text box. Text that waits for a chat goes in only then: in a permission or a
//! menu it would answer something. Whatever isn't known for a box counts as none.
//!
//! `native/scripts/text-box-try.py` saves the real screens and `examples/text_box.rs` reads them with this.

/// The mark that starts a text box, not an option of a menu: those have the same marks and a number.
fn mark(row: &str, m: char) -> bool {
    row.trim().strip_prefix(m).is_some_and(|t| {
        let t = t.trim_start();
        let n = t.trim_start_matches(|c: char| c.is_ascii_digit());
        n.len() == t.len() || !n.starts_with(['.', ')'])
    })
}

/// The rows of Claude Code's box that starts in row `top`: `❯` between two lines, and in older versions `>` in a frame.
fn claude_box(rows: &[String], top: usize) -> Option<(usize, usize)> {
    let (first, next) = (rows[top].trim(), rows.get(top + 1)?.trim());
    let end = if first.starts_with("────") && mark(next, '❯') {
        "────"
    } else if first.starts_with("╭─") && mark(next.strip_prefix('│')?, '>') {
        "╰─"
    } else {
        return None;
    };
    (top + 2..rows.len()).find(|i| rows[*i].trim().starts_with(end)).map(|end| (top + 1, end))
}

/// Whether the screen of a Codex or a Claude Code chat shows its text box. `rows`: from top to bottom.
pub fn has_box(rows: &[String], codex: bool) -> bool {
    const MARKS: [char; 3] = ['❯', '›', '>'];
    // (a permission can stand in a frame)
    let bare = |r: &String| r.trim().trim_start_matches('│').trim().to_string();
    let option = |r: &String| MARKS.iter().any(|m| bare(r).starts_with(*m) && !mark(&bare(r), *m));
    let found = if codex {
        rows.iter().rposition(|r| r.trim().starts_with('›')).map(|at| (at, at))
    } else {
        (0..rows.len()).rev().find_map(|top| claude_box(rows, top))
    };
    let Some((top, end)) = found else { return false };
    // Under the box there may be hints and a short status line of the person's own, with lines in it, but no choice.
    let below = &rows[end + 1..];
    let filled = below.iter().filter(|r| !r.trim().trim_matches('─').is_empty()).count();
    // Claude Code's own last row says its mode, whatever is above it. A menu or a permission takes that row away.
    let mode =
        !codex && below.iter().rev().find(|r| !r.trim().is_empty()).is_some_and(|r| r.trim().starts_with(['⏸', '⏵']));
    !rows[top..=end].iter().any(option) && (filled <= 3 || mode) && !below.iter().any(|r| bare(r).starts_with(MARKS))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(s: &str) -> Vec<String> {
        s.lines().map(str::to_string).collect()
    }

    fn has(s: &str) -> bool {
        has_box(&rows(s), false)
    }

    fn codex(s: &str) -> bool {
        has_box(&rows(s), true)
    }

    #[test]
    fn a_text_box_is_told_from_a_menu() {
        assert!(has("> hi\n\n──────\n❯ \n──────\n  ? for shortcuts\n\n"));
        assert!(has("───── Photos ──\n❯\u{a0}two\n  rows\n──────\n  plan mode on"));
        assert!(codex("› hi\n\n* Done\n\n› Ask Codex to do anything\n\n  gpt · ~/photos"));
        assert!(!has("──────\n Edit file\n──────\n Do you want to?\n ❯ 1. Yes\n   2. No"));
        assert!(!has("❯ hi\n\nWhere?\n  1. Local\n❯ 2. Cloud\n\nEsc to cancel"));
        assert!(!has("──────\n❯ 1. Local\n  2. Cloud\n──────\n  3. Chat about this"));
        assert!(!has("──────\n! \n──────\n  ! for bash mode"), "it would run as a command");
        assert!(!codex("› hi\n\n Allow?\n› 1. Yes\n  2. No\n\n  enter to confirm"));
        assert!(!codex("› hi\n\n Which?\n  a\n  b\n  c\n"));
        assert!(!has(""));
    }

    #[test]
    fn a_status_line_may_have_lines_of_its_own() {
        let on = "* Done\n──────\n❯ \n──────\n";
        assert!(has(&format!("{on}  Opus\n  ────────\n  main · 3 files")));
        assert!(has(&format!("{on}────────\n  Opus │ main\n────────")));
        assert!(!has(&format!("{on}  ────────\n Allow?\n ❯ 1. Yes\n   2. No")), "a box from before");
        assert!(!has(&format!("{on}  Pick one\n ❯ Photos\n   Music")));
        // three rows of the person's own, and Claude Code's row with the mode (a real screen of 2.1.358)
        let own = "  Haiku  main\n  ----------------\n  3 files  12%\n";
        assert!(has(&format!("{on}{own}  ⏸ manual mode on · ← 13 agents\n\n")));
        assert!(has(&format!("{on}{own}  ⏵⏵ auto mode on")));
        assert!(!has(&format!("{on}{own}  Enter to confirm")));
        assert!(
            !has(&format!("{on}  ⏸ manual mode on\n Pick one\n   Photos\n   Music\n Enter to confirm")),
            "a box from before"
        );
        assert!(!has(&format!("{on} Pick one\n ❯ Photos\n   Music\n  ⏸ manual mode on")));
        // a permission between lines, with a status line under it
        assert!(!has("──────\n Bash command\n   ls\n ❯ 1. Yes\n   2. No\n──────\n  Opus\n  ──────"));
    }

    #[test]
    fn the_older_framed_box() {
        assert!(has("> hi\n\n╭──────╮\n│ >    │\n╰──────╯\n  ? for shortcuts"));
        assert!(has("╭──────╮\n│ > a  │\n│   b  │\n╰──────╯\n  Opus\n  ──────"));
        assert!(!has("╭──────╮\n│ !    │\n╰──────╯\n  ! for bash mode"));
        assert!(!has("╭──────╮\n│ Bash command │\n│   ls │\n│ ❯ 1. Yes │\n│   2. No │\n╰──────╯"));
        assert!(!has("╭──────╮\n│ * Welcome │\n╰──────╯\n\n Trust it?\n ❯ 1. Yes, proceed\n   2. No, exit"));
        assert!(!has("╭──────╮\n│ >    │"), "cut off");
    }

    #[test]
    fn a_choice_with_an_old_box_still_on_the_screen() {
        let (framed, lines) = ("╭──────╮\n│ >    │\n╰──────╯\n", "──────\n❯ \n──────\n");
        for old in [framed, lines] {
            assert!(has(old));
            assert!(!has(&format!("{old}╭──────╮\n│ ls │\n│ ❯ 1. Yes │\n│   2. No │\n╰──────╯")));
            assert!(!has(&format!("{old}──────\n> 1. Yes\n  2. No\n──────")));
            assert!(!has(&format!("{old} Pick one\n > Photos\n   Music")));
            assert!(!has(&format!("{old} Pick one\n   Photos\n   Music\n Enter to confirm")), "no mark at all");
        }
        assert!(!has("──────\n❯ hi\n\n Where?\n ❯ 1. Local\n   2. Cloud\n──────"));
        assert!(!has("╭──────╮\n│ > hi │\n│ ❯ 1. Yes │\n│   2. No │\n╰──────╯"));
    }

    #[test]
    fn each_agent_has_its_own_box() {
        assert!(!has(" Bash command\n ❯ 1. Yes\n   2. No\n\n› main"), "a status line with Codex's mark");
        assert!(!has("› Ask Codex to do anything\n\n  gpt"));
        assert!(!codex("──────\n❯ \n──────\n"));
    }
}
