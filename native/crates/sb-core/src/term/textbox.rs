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

/// The line over a message from before, after the up arrow: `─── History 2/5 ────`.
fn history(line: &str) -> bool {
    line.starts_with("─── ") && line.contains(" ────")
}

/// Whether these rows under the box are the shortcuts `?` shows. Shell mode has only the first of them there.
fn help(below: &[&String]) -> bool {
    let has = |m: &str| below.iter().any(|r| r.trim().starts_with(m));
    below.len() > 3 && below[0].trim().starts_with("! for ") && has("/ for ") && has("@ for ")
}

/// The rows of Claude Code's box that starts in row `top`: `❯` between two lines, and in older versions `>` in a frame.
/// The upper line ends with the chat's name. In a narrow window a long name leaves only the dash behind it: then the
/// lower line has to be a whole one, and the last value is true.
fn claude_box(rows: &[String], top: usize) -> Option<(usize, usize, bool)> {
    let whole = |r: &str| r.starts_with("────") && r.chars().all(|c| c == '─');
    let (first, next) = (rows[top].trim(), rows.get(top + 1)?.trim());
    // A wrapped name can leave the last dash alone on the following row.
    let wrapped = first == "─" && top > 0 && !rows[top - 1].trim().is_empty();
    if !first.starts_with("────") && !history(first) && (first.ends_with(" ─") || wrapped) && mark(next, '❯')
    {
        let end = (top + 2..rows.len()).find(|i| rows[*i].trim().starts_with("────"))?;
        if wrapped && rows[top - 1].trim_end().chars().count() + 1 < rows[end].trim().chars().count() {
            return None;
        }
        return whole(rows[end].trim()).then_some((top + 1, end, true));
    }
    let end = if (first.starts_with("────") || history(first)) && mark(next, '❯') {
        "────"
    } else if first.starts_with("╭─") && mark(next.strip_prefix('│')?, '>') {
        "╰─"
    } else {
        return None;
    };
    (top + 2..rows.len()).find(|i| rows[*i].trim().starts_with(end)).map(|end| (top + 1, end, false))
}

/// The rows of Codex's box: `›` between the last two lines on the screen.
fn codex_box(rows: &[String]) -> Option<(usize, usize, bool)> {
    let line = |r: &String| r.trim().starts_with("────");
    let end = rows.iter().rposition(line)?;
    let top = rows[..end].iter().rposition(line)? + 1;
    mark(&rows[top], '›').then_some((top, end, false))
}

/// Whether the screen of a Codex or a Claude Code chat shows its text box. `rows`: from top to bottom.
pub fn has_box(rows: &[String], codex: bool) -> bool {
    const MARKS: [char; 3] = ['❯', '›', '>'];
    // (a permission can stand in a frame)
    let bare = |r: &String| r.trim().trim_start_matches('│').trim().to_string();
    let option = |r: &String| MARKS.iter().any(|m| bare(r).starts_with(*m) && !mark(&bare(r), *m));
    let found = if codex { codex_box(rows) } else { (0..rows.len()).rev().find_map(|top| claude_box(rows, top)) };
    let Some((top, end, named)) = found else { return false };
    // Under the box there may be hints and a short status line of the person's own, with lines in it, but no choice,
    // and no `!`: then this is a sent message, and the box under it takes a command for the shell.
    let below = &rows[end + 1..];
    let mut filled: Vec<_> = below.iter().filter(|r| !r.trim().trim_matches('─').is_empty()).collect();
    let help = !codex && help(&filled);
    // Under the row with the mode Claude Code lists its running agents: `⏺ main` (● off a Mac), then `◯ general-purpose
    // ...`. Only while main is the one on the screen: with another one open there, the box is that agent's.
    let main = |r: &&String| {
        r.trim()
            .strip_prefix(['⏺', '●'])
            .and_then(|t| t.strip_prefix(" main"))
            .is_some_and(|t| t.is_empty() || t.starts_with(' '))
    };
    if let Some(at) = filled.iter().position(main)
        && !codex
        && !filled[at + 1..].iter().any(|r| r.trim().starts_with(char::is_alphanumeric))
    {
        filled.truncate(at);
    }
    // Claude Code's own last row says its mode, whatever is above it. A menu or a permission takes that row away.
    // Only a hint at the right edge may be under it.
    let hint = filled.last().is_some_and(|r| r.starts_with("          "));
    let mode = |r: &&String| r.trim().starts_with(['⏸', '⏵']);
    let mode = !codex && filled.iter().rev().take(1 + usize::from(hint)).any(mode);
    // (a long title takes more rows in a narrow window)
    let few = filled.len() <= if codex { 4 } else { 3 };
    let other = |r: &String| bare(r).starts_with(MARKS) || bare(r).starts_with('!');
    // Also `!` behind the mark runs as a command.
    let shell = bare(&rows[top]).trim_start_matches(MARKS).trim_start().starts_with('!');
    // All that belongs to a box is indented. At the left edge stand a reply, and the computer's own prompt once the
    // agent has ended.
    // (such a prompt can have a frame of its own)
    let indented = |r: &String| r.trim().is_empty() || r.starts_with(char::is_whitespace) || r.starts_with('─');
    let keys = |r: &String| {
        let r = r.to_lowercase();
        ["enter to", "esc to cancel", "esc to close", "esc to go back"].iter().any(|k| r.contains(k))
    };
    !shell
        && !rows[top..=end].iter().any(option)
        && rows[top + 1..=end].iter().all(|r| indented(r) || r.starts_with(['│', '╰']))
        && below.iter().all(indented)
        // (under a line that is all name only Claude Code's own last row tells a box for sure)
        && (mode || help || few && !named)
        && (help || !below.iter().any(|r| other(r) || keys(r)))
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
        assert!(codex(
            "› hi\n\n* Done\n\n──────\n› Ask Codex to do anything\n──────\n  gpt · ~/photos\n  ? for shortcuts"
        ));
        assert!(!has("──────\n Edit file\n──────\n Do you want to?\n ❯ 1. Yes\n   2. No"));
        assert!(!has("❯ hi\n\nWhere?\n  1. Local\n❯ 2. Cloud\n\nEsc to cancel"));
        assert!(!has("──────\n❯ 1. Local\n  2. Cloud\n──────\n  3. Chat about this"));
        assert!(!has("──────\n! \n──────\n  ! for bash mode"), "it would run as a command");
        assert!(!codex("› hi\n\n Allow?\n› 1. Yes\n  2. No\n\n  enter to confirm"));
        assert!(!codex("› hi\n\n Which?\n  a\n  b\n  c\n"));
        assert!(!has(""));
    }

    #[test]
    fn a_long_name_in_a_narrow_window_leaves_one_dash() {
        // (a real screen of 2.1.358, 45 columns wide)
        let top = " Oct 24 7:14p holiday photos and more (part 5) ─\n❯ \n";
        let under = "   warm 60m  Opus med │ ████▏ 244k │ ●●● │…\n   fresh → /clear\n";
        let on = format!("{top}─────────────────────────────────────────────\n{under}");
        assert!(has(&format!("{on}  ⏵⏵ auto mode on · ← 20 agents · PR #272 ·")));
        let wrapped = on.replace("5) ─", "5) \n─");
        assert!(has(&format!("{wrapped}  ⏵⏵ auto mode on")));
        assert!(!has(&wrapped));
        assert!(!has(&format!("{wrapped} ❯ 1. Yes\n  ⏵⏵ auto mode on")));
        assert!(!has(&on), "without the row with the mode nobody knows");
        assert!(!has(&format!("{on} Allow?\n ❯ 1. Yes\n   2. No\n  ⏵⏵ auto mode on")));
        assert!(!has(&format!("{on}  Enter to confirm\n  ⏵⏵ auto mode on")));
        assert!(!has(&format!("{top}──── Done ─\n{under}  ⏵⏵ auto mode on")), "the lower line is a whole one");
        assert!(!has(&format!("a list ─\n❯ 1. Yes\n────────\n{under}  ⏵⏵ auto mode on")));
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
    fn running_agents_stand_under_the_mode() {
        // (real screens of 2.1.358, 45 and 110 columns wide: the message waited for as long as an agent ran)
        let on = "* Done\n─────── Photos ─\n❯ \n\n\n────────────────\n   warm 60m  Opus\n   fresh → /clear\n";
        let mode = "  ⏵⏵ auto mode on · PR #7 · 3 background\n\n";
        assert!(has(&format!("{on}{mode}  ⏺ main\n  ◯ general-purpose 21m 35s · ↓ 203.5k tokens")));
        assert!(has(&format!("{on}{mode}  ⏺ main")));
        assert!(has(&format!("{on}{mode}  ● main\n  ○ Explore")), "Windows and Linux");
        assert!(has(&format!("{on}{mode}  ⏺ main\n  ◯ Explore  Reading\n  ◯ Plan  waiting on 2 shells\n  ◯ fork")));
        assert!(!has(&format!("{on}{mode}  ◯ main\n  ⏺ general-purpose 21m")), "the box of another agent");
        assert!(!has(&format!("{on}{mode}  ⏺ main\n❯ ◯ general-purpose 21m")), "the arrows are in the list");
        assert!(!has(&format!("{on}{mode}  ⏺ main\n  ◯ general-purpose\n  Enter to view")));
        assert!(!has(&format!("{on}{mode}  ⏺ main\n  Pick one\n  Photos")));
    }

    #[test]
    fn the_shortcuts_and_a_message_from_before() {
        // (real screens of 2.1.358, 80 and 45 columns wide)
        let help = "  ! for shell mode      esc twice to clear input       ctrl+shift+_ to undo\n  / for commands        shift+tab to cycle modes       ctrl+v to paste images\n  @ for file paths      ctrl+o to see full transcript  opt+p to switch model\n  /btw for side         ctrl+t to toggle tasks         ctrl+s to stash prompt\n  question              backslash (\\) then enter to    ctrl+g to edit in\n  shift+← to select     add a line                     $EDITOR";
        let narrow = "  ! for       esc twice to     ctrl+shift+_\n  shell mode  clear input      to undo\n  / for       shift+tab to     ctrl+v to\n  commands    cycle modes      paste images\n  @ for file  ctrl+o to see    opt+p to\n  question    backslash (\\)    ctrl+g to\n  shift+← to  then enter to    edit in";
        for h in [help, narrow] {
            assert!(has(&format!("* Done\n──────── ok ─\n❯ \n────────\n{h}")));
            assert!(!has(&format!("* Done\n──────── ok ─\n! \n────────\n{h}")), "it would run as a command");
        }
        assert!(!has("──────── ok ─\n! \n────────\n  ! for shell mode"));
        assert!(has(
            "* Done\n─── History 1/2 ──────────\n❯ a message\n────────────────\n  ⏵⏵ auto mode on (shift+tab to cycle)"
        ));
        assert!(!has("* Done\n─── History 1/2 ──────────\n❯ 1. Yes\n  2. No\n────────────────\n  enter to confirm"));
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

    #[test]
    fn a_shell_line_under_a_sent_message_is_no_box() {
        // the text would run as a command
        assert!(!codex("› hi\n──────\n!\n──────\n  gpt · ~/photos\n      Shell mode"));
        assert!(!codex("──────\n› hi\n──────\n!\n──────\n  gpt · ~/photos\n      Shell mode"));
        assert!(!codex("──────\n› hi\n\n* Hi!\n──────\n! ls\n──────\n  gpt"));
    }

    #[test]
    fn a_shell_line_under_a_line_and_a_message_is_no_box() {
        assert!(!has("──────\n❯ hi\n\n* Hi!\n──────\n! \n──────\n  ! for shell mode"));
        assert!(!has("──────\n❯ hi\n──────\n! ls\n──────\n  ⏸ manual mode on"));
        assert!(!has("╭──────╮\n│ > hi │\n╰──────╯\n╭──────╮\n│ ! ls │\n╰──────╯"));
    }

    #[test]
    fn codex_box_is_what_stands_between_the_last_two_lines() {
        let box_of = |text: &str, below: &str| format!("* Done\n──────\n› {text}\n──────\n{below}");
        assert!(codex(&box_of("one\n  two\n\n  three\n  four\n  five", "  gpt")), "several lines typed");
        assert!(codex(&box_of("", "  gpt ·\n  a title that\n  is long\n  esc to interrupt")), "a narrow window");
        assert!(!codex(&box_of("", "  Pick one\n  Photos\n  Music\n  Films\n  enter select")), "a box from before");
        assert!(!codex(&box_of("", "  Pick one\n› 1. Photos\n  2. Music")));
        assert!(!codex("──────\n› 1. Yes\n  2. No\n──────\n  enter to confirm"));
        assert!(!codex("› hi\n\n* Done"), "a sent message, while no box is drawn");
    }

    #[test]
    fn a_box_that_starts_with_a_command_is_no_box() {
        for s in ["──────\n❯ ! ls\n──────", "──────\n❯ !ls\n──────", "╭──────╮\n│ > !ls │\n╰──────╯"]
        {
            assert!(!has(s), "{s}");
        }
        assert!(!codex("──────\n› !ls\n──────\n  gpt"));
        assert!(codex("──────\n› hi!\n──────\n  gpt"));
    }

    #[test]
    fn a_conversation_between_two_lines_is_no_box() {
        let past = "──────\n› hi\n\n• Hi!\n\n──────";
        assert!(!codex(past));
        assert!(!codex(&format!("{past}\n  Pick one\n  Photos\n  Music")));
        assert!(!codex(&format!("{past} 100% ─\n  up/down to scroll\n  q to quit")));
    }

    #[test]
    fn a_choice_without_numbers_is_no_box() {
        let pick = |m: &str| format!("──────\n{m} Photos\n  Music\n──────\n  enter to select · esc to cancel");
        assert!(!has(&pick("❯")));
        assert!(!codex(&pick("›")));
    }

    #[test]
    fn the_box_of_an_agent_that_has_ended_is_no_box() {
        assert!(!has("──────\n❯ \n──────\n  ? for shortcuts\nme@tower:~$ "));
        assert!(!codex("──────\n› Ask Codex to do anything\n──────\n  gpt\nme@tower:~$ "));
        for left in ["──────\n❯ \n──────\n", "╭──────╮\n│ >    │\n╰──────╯\n"]
        {
            assert!(has(left));
            assert!(!has(&format!("{left}╭─me@tower ~\n╰─$ ")), "a prompt with two rows");
        }
        assert!(!codex("──────\n› Ask Codex to do anything\n──────\n  gpt\n╭─me@tower ~\n╰─$ "));
    }

    #[test]
    fn a_hint_may_stand_under_the_row_with_the_mode() {
        let on = "──────\n❯ \n──────\n  Opus\n  main\n  3 files\n  ⏸ manual mode on\n";
        assert!(has(&format!("{on}                    ctrl+y to paste deleted text")));
        assert!(!has(&format!("{on}  enter to confirm")));
        assert!(!has(&format!("{on}                    Enter to confirm")));
        assert!(!has(&format!("{on}                    one\n                    two")));
    }
}
