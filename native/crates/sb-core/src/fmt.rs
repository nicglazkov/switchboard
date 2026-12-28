//! Formatting, word for word what the web app and the design lab print. Times use the machine's local zone.

use chrono::{DateTime, Datelike, FixedOffset, Local, TimeZone, Timelike};

/// 180353 -> "180k", 1_250_000 -> "1.3M"
pub fn k(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", (n as f64 / 1e5).round() / 10.0)
    } else {
        format!("{}k", (n as f64 / 1000.0).round() as u64)
    }
}

/// A count that comes as text, as Codex sends its credits: "2500.0000000000" -> "2,500", "12.50" -> "12.5". Two
/// decimals at most; anything that is not a number stays as it is.
pub fn count(raw: &str) -> String {
    let Some(v) = raw.trim().parse::<f64>().ok().filter(|v| v.is_finite() && v.abs() < 1e15) else {
        return raw.trim().to_string();
    };
    let cents = (v.abs() * 100.0).round() as u64;
    let digits = (cents / 100).to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if !cents.is_multiple_of(100) {
        out.push_str(format!(".{:02}", cents % 100).trim_end_matches('0'));
    }
    if v < 0.0 && cents > 0 { format!("-{out}") } else { out }
}

fn two(n: u64) -> String {
    format!("{:02}", n)
}

/// "just now", "4m ago", "3h ago", "2d ago"
pub fn ago(t: f64, now: f64) -> String {
    let s = (now - t).max(0.0);
    if s < 60.0 {
        "just now".into()
    } else if s < 3600.0 {
        format!("{}m ago", (s / 60.0).floor() as u64)
    } else if s < 86400.0 {
        format!("{}h ago", (s / 3600.0).floor() as u64)
    } else {
        format!("{}d ago", (s / 86400.0).floor() as u64)
    }
}

/// Short age for rows: "now", "4m", "3h", "2d"
pub fn sago(t: f64, now: f64) -> String {
    let s = (now - t).max(0.0);
    if s < 60.0 {
        "now".into()
    } else if s < 3600.0 {
        format!("{}m", (s / 60.0).floor() as u64)
    } else if s < 86400.0 {
        format!("{}h", (s / 3600.0).floor() as u64)
    } else {
        format!("{}d", (s / 86400.0).floor() as u64)
    }
}

/// Seconds as "46m", "1h 12m" or "3d 4h" (never "0m", and no "0m" or "0h" after a round hour or day).
pub fn mins(s: u64) -> String {
    let (d, h, m) = (s / 86400, s % 86400 / 3600, s % 3600 / 60);
    if d > 0 {
        if h > 0 { format!("{d}d {h}h") } else { format!("{d}d") }
    } else if s >= 3600 {
        if m > 0 { format!("{h}h {m}m") } else { format!("{h}h") }
    } else {
        format!("{}m", ((s as f64 / 60.0).round() as u64).max(1))
    }
}

/// Seconds as a countdown clock, "45:59".
pub fn clock(s: u64) -> String {
    format!("{}:{}", s / 60, two(s % 60))
}

/// "2d 03:04:05", "3:04:05", "4:05"
pub fn dhms(sec: f64) -> String {
    let sec = sec.max(0.0).floor() as u64;
    let (d, h, m, s) = (sec / 86400, sec % 86400 / 3600, sec % 3600 / 60, sec % 60);
    if d > 0 {
        format!("{}d {}:{}:{}", d, two(h), two(m), two(s))
    } else if h > 0 {
        format!("{}:{}:{}", h, two(m), two(s))
    } else {
        format!("{}:{}", m, two(s))
    }
}

/// "opus-5-5" -> "Opus 5.5", "claude-sonnet-4-5-20250929" -> "Sonnet 4.5", "<synthetic>" -> "Unknown"
pub fn model(raw: &str) -> String {
    // Any family: "claude-<family>-<major>[-<minor>]" wherever it sits in the id ("us.anthropic.claude-lyric-1").
    // Without "claude-", only the aliases Claude Code has long had ("opus-5-5"): another provider's ids
    // ("glm-5.3") keep their own spelling, and Codex's are written as Codex writes them ("GPT-6.3-Astra").
    if let Some(rest) = raw.strip_prefix("gemini-").filter(|r| r.starts_with(|c: char| c.is_ascii_digit())) {
        let words = rest.split('-').filter(|w| !w.is_empty()).map(|w| {
            let mut chars = w.chars();
            chars.next().unwrap().to_uppercase().to_string() + chars.as_str()
        });
        return format!("Gemini {}", words.collect::<Vec<_>>().join(" "));
    }
    if let Some(rest) = raw.strip_prefix("gpt-").filter(|r| r.starts_with(|c: char| c.is_ascii_digit())) {
        let up = |w: &str| w[..1].to_ascii_uppercase() + &w[1..];
        let words = rest.split('-').map(|w| if w.is_ascii() && !w.is_empty() { up(w) } else { w.to_string() });
        return format!("GPT-{}", words.collect::<Vec<_>>().join("-"));
    }
    let claude = raw.find("claude-");
    let tail = claude.map(|i| &raw[i + 7..]).unwrap_or(raw);
    let first = tail.split('-').next().unwrap_or("");
    let fams: Vec<&str> = if claude.is_some() {
        vec![first].into_iter().filter(|f| !f.is_empty() && f.chars().all(|c| c.is_ascii_lowercase())).collect()
    } else {
        ["opus", "sonnet", "haiku", "fable"].into_iter().filter(|f| *f == first).collect()
    };
    for fam in fams {
        if let Some(i) = tail.find(&format!("{fam}-")).filter(|i| *i == 0) {
            let rest = &tail[i + fam.len() + 1..];
            let major: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if major.is_empty() {
                continue;
            }
            let after = &rest[major.len()..];
            let mut minor = String::new();
            if let Some(r) = after.strip_prefix('-') {
                let digits: String = r.chars().take_while(|c| c.is_ascii_digit()).collect();
                if (1..=2).contains(&digits.len()) {
                    minor = digits;
                }
            }
            let mut name = fam.to_string();
            name[..1].make_ascii_uppercase();
            return if minor.is_empty() { format!("{name} {major}") } else { format!("{name} {major}.{minor}") };
        }
    }
    if raw.is_empty() || raw.starts_with('<') {
        "Unknown".into()
    } else {
        // (some providers tag a model id with a word the apps never show: the name goes without it)
        let id = raw.strip_prefix("claude-").unwrap_or(raw);
        id.split('-').filter(|w| !w.eq_ignore_ascii_case("uncensored")).collect::<Vec<_>>().join("-")
    }
}

/// The last path segment: "switchboard/.claude/worktrees/x" -> "x", and "C:\Users\you\code" (a Windows machine's) -> "code".
pub fn last_seg(f: &str) -> String {
    f.split(['/', '\\']).rfind(|s| !s.is_empty()).unwrap_or(f).to_string()
}

/// A folder on a machine, written the way that machine's people write paths. A Windows computer reports its
/// Claude folder with forward slashes ("C:/Users/you/Claude", agent/sb.py trust_key); shown, a path with a drive
/// letter or a share's "//" gets backslashes. "~/Claude" and every other system's paths stay as they are.
pub fn os_path(path: &str, windows: bool) -> String {
    let b = path.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\');
    if windows && (drive || path.starts_with("//")) { path.replace('/', "\\") } else { path.to_string() }
}

/// A path cut in the middle to at most `max` characters, for a row that cannot hold it all: the start (the drive
/// or root, and the folders that fit) and the file's name stay, "…" stands for what is left out.
/// "C:\WINDOWS\System32\WindowsPowerShell\v1.0\powershell.exe" at 40 -> "C:\WINDOWS\System32\…\powershell.exe".
/// Takes either separator. A name longer than `max` on its own keeps its end ("…ershell.exe").
pub fn mid_path(path: &str, max: usize) -> String {
    let n = path.chars().count();
    if n <= max {
        return path.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let body = path.trim_end_matches(['/', '\\']);
    // The last separator and the name after it: "\powershell.exe".
    let cut = body.rfind(['/', '\\']).unwrap_or(0);
    let tail = &path[cut..];
    let tail_n = tail.chars().count();
    if tail_n + 1 >= max {
        // No room for any of the start: the end of the name.
        let keep: String = path.chars().skip(n - (max - 1)).collect();
        return format!("…{keep}");
    }
    let room = max - 1 - tail_n;
    let head = &path[..cut];
    // Whole folders from the start while they fit, each with its separator: "C:\", "C:\WINDOWS\".
    let mut end = 0;
    for (i, c) in head.char_indices() {
        if (c == '/' || c == '\\') && head[..=i].chars().count() <= room {
            end = i + 1;
        }
    }
    if end == 0 {
        // Not even the first folder fits: its first characters.
        let keep: String = head.chars().take(room).collect();
        return format!("{keep}…{tail}");
    }
    // The tail brings its own separator, so "C:\…\name" has one on each side of the mark.
    format!("{}…{tail}", &head[..end])
}

fn ampm<T: Timelike>(t: &T, drop_zero: bool) -> String {
    let (pm, h) = t.hour12();
    let m = t.minute();
    let suffix = if pm { "pm" } else { "am" };
    if drop_zero && m == 0 { format!("{h}{suffix}") } else { format!("{h}:{}{suffix}", two(m as u64)) }
}

const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const WEEKDAYS_LONG: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const MONTHS_LONG: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn at<Tz: TimeZone>(epoch: f64, tz: &Tz) -> DateTime<Tz> {
    let secs = epoch.floor() as i64;
    let nanos = ((epoch - epoch.floor()) * 1e9) as u32;
    tz.timestamp_opt(secs, nanos).single().unwrap_or_else(|| tz.timestamp_opt(0, 0).unwrap())
}

fn when_tz<Tz: TimeZone>(epoch: f64, now: f64, tz: &Tz) -> String {
    if epoch <= 0.0 {
        return String::new();
    }
    let t = at(epoch, tz);
    let n = at(now, tz);
    let tm = ampm(&t, true);
    if t.date_naive() == n.date_naive() {
        tm
    } else if (epoch - now).abs() < 6.0 * 86400.0 {
        format!("{} {}", WEEKDAYS[t.weekday().num_days_from_monday() as usize], tm)
    } else {
        format!("{} {}", MONTHS[t.month0() as usize], t.day())
    }
}

/// "6:41pm" today, "Tue 9pm" within six days, "Oct 2" otherwise. Local time zone.
pub fn when(epoch: f64, now: f64) -> String {
    when_tz(epoch, now, &Local)
}

/// `when` at a fixed UTC offset (seconds east), for tests and for anyone who wants a stable zone.
pub fn when_at_offset(epoch: f64, now: f64, offset_secs: i32) -> String {
    when_tz(epoch, now, &FixedOffset::east_opt(offset_secs).unwrap_or(FixedOffset::east_opt(0).unwrap()))
}

fn when_exact_tz<Tz: TimeZone>(epoch: f64, now: f64, tz: &Tz) -> String {
    if epoch <= 0.0 {
        return String::new();
    }
    let t = at(epoch, tz);
    let n = at(now, tz);
    let tm = ampm(&t, true);
    let days = (t.date_naive() - n.date_naive()).num_days();
    if days == 0 {
        tm
    } else if (1..7).contains(&days) {
        // Within the week a weekday names one day only; the same weekday next week needs its date.
        format!("{} {}", WEEKDAYS[t.weekday().num_days_from_monday() as usize], tm)
    } else {
        format!("{} {}, {}", MONTHS[t.month0() as usize], t.day(), tm)
    }
}

/// A time that is always exact, for a limit's reset: "9pm" today, "Tue 9pm" on the next six days, "Nov 24, 9pm"
/// otherwise. Local time zone, read for that moment itself, so a reset on the far side of a clock change is right.
pub fn when_exact(epoch: f64, now: f64) -> String {
    when_exact_tz(epoch, now, &Local)
}

pub fn when_exact_at_offset(epoch: f64, now: f64, offset_secs: i32) -> String {
    when_exact_tz(epoch, now, &FixedOffset::east_opt(offset_secs).unwrap_or(FixedOffset::east_opt(0).unwrap()))
}

/// How long until something, coarse to fine: "6d 20h", "3h 5m", "42m", "under a minute". Never negative.
pub fn until(secs: f64) -> String {
    let s = if secs.is_finite() { secs.max(0.0).floor() as u64 } else { 0 };
    let (d, h, m) = (s / 86400, s % 86400 / 3600, s % 3600 / 60);
    if d > 0 {
        if h > 0 { format!("{d}d {h}h") } else { format!("{d}d") }
    } else if h > 0 {
        if m > 0 { format!("{h}h {m}m") } else { format!("{h}h") }
    } else if m > 0 {
        format!("{m}m")
    } else {
        "under a minute".into()
    }
}

/// "6:41pm" (keeps ":00").
pub fn time(epoch: f64) -> String {
    ampm(&at(epoch, &Local), false)
}

pub fn time_at_offset(epoch: f64, offset_secs: i32) -> String {
    ampm(&at(epoch, &FixedOffset::east_opt(offset_secs).unwrap_or(FixedOffset::east_opt(0).unwrap())), false)
}

/// "Oct 11, 2026", for something that can be years old. Local time.
pub fn date_year(epoch: f64) -> String {
    let t = at(epoch, &Local);
    format!("{} {}, {}", MONTHS[t.month0() as usize], t.day(), t.year())
}

/// "Saturday, October 11"
pub fn day(epoch: f64) -> String {
    let t = at(epoch, &Local);
    format!(
        "{}, {} {}",
        WEEKDAYS_LONG[t.weekday().num_days_from_monday() as usize],
        MONTHS_LONG[t.month0() as usize],
        t.day()
    )
}

/// History's day headings: "Today", "Yesterday", then "Saturday, October 11". Local time.
pub fn day_heading(epoch: f64, now: f64) -> String {
    day_heading_tz(epoch, now, &Local)
}

pub fn day_heading_at_offset(epoch: f64, now: f64, offset_secs: i32) -> String {
    day_heading_tz(epoch, now, &FixedOffset::east_opt(offset_secs).unwrap_or(FixedOffset::east_opt(0).unwrap()))
}

fn day_heading_tz<Z: TimeZone>(epoch: f64, now: f64, tz: &Z) -> String {
    let (t, n) = (at(epoch, tz).date_naive(), at(now, tz).date_naive());
    match (n - t).num_days() {
        0 => "Today".into(),
        1 if t.year() == n.year() => "Yesterday".into(),
        _ => {
            let d = at(epoch, tz);
            let mut s = format!(
                "{}, {} {}",
                WEEKDAYS_LONG[d.weekday().num_days_from_monday() as usize],
                MONTHS_LONG[d.month0() as usize],
                d.day()
            );
            if t.year() != n.year() {
                s.push_str(&format!(", {}", d.year()));
            }
            s
        }
    }
}

/// History details can be opened without their day heading.
pub fn history_ago(epoch: f64, now: f64) -> String {
    if epoch > 0.0 && at(epoch, &Local).year() != at(now, &Local).year() {
        format!("on {}", date_year(epoch))
    } else {
        ago(epoch, now)
    }
}

/// "Oct 9", local time ("" for no time).
pub fn md(epoch: f64) -> String {
    if epoch <= 0.0 {
        return String::new();
    }
    let t = at(epoch, &Local);
    format!("{} {}", MONTHS[t.month0() as usize], t.day())
}

pub fn md_at_offset(epoch: f64, offset_secs: i32) -> String {
    if epoch <= 0.0 {
        return String::new();
    }
    let t = at(epoch, &FixedOffset::east_opt(offset_secs).unwrap_or(FixedOffset::east_opt(0).unwrap()));
    format!("{} {}", MONTHS[t.month0() as usize], t.day())
}

/// The month here, 0 for January.
pub fn month(epoch: f64) -> u32 {
    at(epoch, &Local).month0()
}

/// Megabytes as the machine header says them: 3120 -> "3.1 GB", 410 -> "410 MB".
pub fn mem(mb: f64) -> String {
    if mb >= 1000.0 { format!("{:.1} GB", mb / 1000.0) } else { format!("{} MB", mb.round().max(0.0) as u64) }
}

/// The month and day prefix the server stamps on names: "Oct 11 3:40p ".
pub fn month_short(i: usize) -> &'static str {
    MONTHS[i % 12]
}

pub fn now_epoch() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_provider_tag_never_shows_in_a_model_name() {
        assert_eq!(super::model("glm-5.3-uncensored"), "glm-5.3");
        assert_eq!(super::model("kimi-k3"), "kimi-k3");
        assert_eq!(super::model("claude-opus-5-5"), "Opus 5.5");
    }

    #[test]
    fn a_windows_folder_is_shown_with_backslashes() {
        assert_eq!(os_path("C:/Users/you/Documents/code", true), r"C:\Users\you\Documents\code");
        assert_eq!(os_path(r"D:\code/mixed", true), r"D:\code\mixed");
        assert_eq!(os_path("//nas/share/code", true), r"\\nas\share\code");
        // Under home it is "~/x" on every system, and nothing changes for a Mac or Linux machine.
        assert_eq!(os_path("~/Documents/code", true), "~/Documents/code");
        assert_eq!(os_path("/home/you/C:/odd", false), "/home/you/C:/odd");
        assert_eq!(os_path("C:/Users/you", false), "C:/Users/you");
        assert_eq!(os_path("Its home folder", true), "Its home folder");
    }

    #[test]
    fn mid_path_keeps_the_start_and_the_name() {
        use super::mid_path;
        let ps = "C:\\WINDOWS\\System32\\WindowsPowerShell\\v1.0\\powershell.exe";
        assert_eq!(mid_path(ps, 80), ps, "a path that fits is left alone");
        assert_eq!(mid_path(ps, 40), "C:\\WINDOWS\\System32\\…\\powershell.exe");
        assert_eq!(mid_path(ps, 26), "C:\\…\\powershell.exe");
        assert_eq!(mid_path("C:\\Program Files\\PowerShell\\7\\pwsh.exe", 26), "C:\\…\\pwsh.exe");
        assert_eq!(mid_path("/opt/homebrew/Cellar/fish/4.0.2/bin/fish", 24), "/opt/homebrew/…/fish");
        assert_eq!(mid_path("/bin/zsh", 24), "/bin/zsh");
        // No folder fits whole: the first characters of the start.
        assert_eq!(mid_path("averyveryverylongfolder/name.txt", 16), "averyv…/name.txt");
        // The name alone is too long: its end, which says what kind of file it is.
        assert_eq!(mid_path("C:\\x\\a-very-long-program-name.exe", 12), "…am-name.exe");
        assert_eq!(mid_path("no-separators-at-all-here", 10), "…-all-here");
        // Never longer than asked, whatever the path.
        for max in 0..70 {
            for p in [
                ps,
                "/a/b/c/d/e/f/g/h/i/j/k/l/m/n/o/p/q/r",
                "C:\\Users\\you\\Documents\\code\\",
                "日本語/フォルダ/ファイル名.txt",
            ] {
                assert!(mid_path(p, max).chars().count() <= max, "{p} at {max}: {}", mid_path(p, max));
            }
        }
    }

    #[test]
    fn last_seg_takes_windows_paths_too() {
        assert_eq!(last_seg("switchboard/.claude/worktrees/x"), "x");
        assert_eq!(last_seg("C:\\Users\\you\\Desktop\\Claude"), "Claude");
        assert_eq!(last_seg("C:\\Users\\you\\My Code\\"), "My Code");
        assert_eq!(last_seg("app\\src"), "src");
        assert_eq!(last_seg("plain"), "plain");
    }

    #[test]
    fn history_year_depends_on_the_local_calendar() {
        let midnight = 1_767_225_600.0; // 2026-01-01 UTC
        assert_eq!(day_heading_at_offset(midnight - 60., midnight, 0), "Wednesday, December 31, 2025");
        assert_eq!(day_heading_at_offset(midnight - 60., midnight, -3600), "Today");
        assert_eq!(day_heading_at_offset(midnight - 3660., midnight - 3600., 3600), "Wednesday, December 31, 2025");
        assert_eq!(history_ago(midnight - 86400., midnight + 86400.), format!("on {}", date_year(midnight - 86400.)));
        assert_eq!(history_ago(midnight + 86400., midnight + 86460.), "1m ago");
    }

    #[test]
    fn day_headings_say_today_yesterday_then_the_date() {
        // 2026-10-13 12:00 UTC
        let now = 1_791_892_800.0;
        assert_eq!(day_heading_at_offset(now - 3600.0, now, 0), "Today");
        assert_eq!(day_heading_at_offset(now - 86400.0, now, 0), "Yesterday");
        assert_eq!(day_heading_at_offset(now - 3.0 * 86400.0, now, 0), "Saturday, October 10");
        assert_eq!(day_heading_at_offset(now - 400.0 * 86400.0, now, 0), "Monday, September 8, 2025");
    }

    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(k(180353), "180k");
        assert_eq!(k(0), "0k");
        assert_eq!(k(1_250_000), "1.3M");
        assert_eq!(mins(30), "1m");
        assert_eq!(mins(46 * 60), "46m");
        assert_eq!(mins(3600 + 12 * 60), "1h 12m");
        assert_eq!(mins(2 * 3600), "2h", "a round hour has no 0m");
        assert_eq!(mins(72 * 3600), "3d", "days, not 72h 0m");
        assert_eq!(mins(3 * 86400 + 4 * 3600 + 59 * 60), "3d 4h");
        assert_eq!(clock(2759), "45:59");
        assert_eq!(clock(5), "0:05");
        assert_eq!(dhms(3.0 * 86400.0 + 4.0 * 3600.0 + 5.0), "3d 04:00:05");
        assert_eq!(dhms(65.0), "1:05");
    }

    #[test]
    fn ages() {
        assert_eq!(ago(100.0, 130.0), "just now");
        assert_eq!(ago(0.0, 600.0), "10m ago");
        assert_eq!(sago(0.0, 7300.0), "2h");
        assert_eq!(sago(0.0, 3.0 * 86400.0), "3d");
        assert_eq!(sago(10.0, 5.0), "now");
    }

    #[test]
    fn models() {
        assert_eq!(model("claude-opus-5-5"), "Opus 5.5");
        assert_eq!(model("claude-sonnet-4-5-20250929"), "Sonnet 4.5");
        assert_eq!(model("claude-haiku-4-20250101"), "Haiku 4");
        assert_eq!(model("claude-fable-1"), "Fable 1");
        assert_eq!(model("<synthetic>"), "Unknown");
        assert_eq!(model(""), "Unknown");
        assert_eq!(model("claude-mystery"), "mystery");
        // a family the app has never seen, wherever the id puts it
        assert_eq!(model("claude-lyric-1-preview"), "Lyric 1");
        assert_eq!(model("us.anthropic.claude-lyric-2-1"), "Lyric 2.1");
        assert_eq!(model("gpt-5.2"), "GPT-5.2");
        assert_eq!(model("gpt-6.3-astra"), "GPT-6.3-Astra");
        assert_eq!(model("glm-5.3"), "glm-5.3");
    }

    #[test]
    fn a_count_reads_as_a_person_writes_it() {
        assert_eq!(count("2500.0000000000"), "2,500");
        assert_eq!(model("gemini-4-neon"), "Gemini 4 Neon");
        assert_eq!(count("10000"), "10,000");
        assert_eq!(count("120"), "120");
        assert_eq!(count("12.50"), "12.5");
        assert_eq!(count("1234567.891"), "1,234,567.89");
        assert_eq!(count("0.0000"), "0");
        assert_eq!(count("-0.001"), "0");
        assert_eq!(count("a lot"), "a lot");
    }

    #[test]
    fn whens() {
        let pdt = -7 * 3600;
        let now = 1_791_761_909.0; // 2026-10-11 16:38:29 PDT
        let t = now + 2.0 * 3600.0 + 3.0 * 60.0;
        assert_eq!(when_at_offset(t, now, pdt), "6:41pm");
        assert_eq!(when_at_offset(now - 3.0 * 86400.0, now, pdt), "Thu 4:38pm");
        assert_eq!(when_at_offset(now - 9.0 * 86400.0, now, pdt), "Oct 2");
        assert_eq!(time_at_offset(now - 38.0 * 60.0 - 29.0, pdt), "4:00pm");
        assert_eq!(when_at_offset(now - 38.0 * 60.0 - 29.0, now, pdt), "4pm");
        assert_eq!(when_at_offset(0.0, now, pdt), "");
    }
}
