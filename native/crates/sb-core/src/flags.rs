//! v2: the New session options as flags, checked the way the web app checks them before the server checks them
//! again (and the machine's agent once more, against its own `claude --help`).

use std::collections::HashMap;

use crate::api::ApiSetup;

/// Permissions: the flag's value and the button's name. "" sends no flag, so the chat starts in whatever mode that
/// machine's own Claude Code settings say (it may not ask first); "default" asks every time (the server writes it
/// the way that machine's Claude Code takes it, "manual" on a newer one). The same six modes as the flags drawer.
pub const PERMS: [(&str, &str); 7] = [
    ("", "Computer default"),
    ("default", "Asks first"),
    ("acceptEdits", "Accept edits"),
    ("plan", "Plan"),
    ("auto", "Auto"),
    ("bypassPermissions", "Bypass"),
    ("dontAsk", "Never asks"),
];
/// Flags whose value may be left out.
pub const OPTIONAL: [&str; 1] = ["--worktree"];
/// Effort: "" leaves it to the machine; Max and UltraCode set their own. Only a stand-in: the menu lists what the
/// server says the model takes (actions::effort_choices).
pub const EFFORTS: [(&str, &str); 5] =
    [("", "Default"), ("low", "Low"), ("medium", "Medium"), ("high", "High"), ("xhigh", "Extra high")];
/// Extra folders (--add-dir) at most.
pub const DIRS_MAX: usize = 8;

/// Output styles every Claude Code has: the flag's value and the menu's name. "" is Claude Code's own default.
pub const STYLES: [(&str, &str); 5] = [
    ("", "Default"),
    ("Proactive", "Proactive"),
    ("Concise", "Concise"),
    ("Explanatory", "Explanatory"),
    ("Learning", "Learning"),
];

/// The options under the message: Claude in Chrome, permissions, effort, extra folders, the More options (fast mode,
/// output style, worktree, agent, extra instructions, allowed and blocked tools) and anything else typed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Opts {
    pub chrome: bool,
    pub perm: String,
    pub effort: String,
    pub dirs: Vec<String>,
    pub other: String,
    /// Fast mode (Switchboard's --fast-mode: the machine passes it as --settings).
    pub fast: bool,
    /// An output style by name ("" is the default).
    pub style: String,
    /// A new git worktree, with its name ("" lets Claude Code name it).
    pub worktree: bool,
    pub worktree_name: String,
    /// A saved agent by name.
    pub agent: String,
    /// Extra instructions (--append-system-prompt), as typed; sent as one line.
    pub append: String,
    /// Allowed and blocked tools, as typed ("Bash(git *) Read").
    pub allowed: String,
    pub blocked: String,
}

/// The rules the server and the machine check each value against (server/flags.py), so the sheet can say so first.
pub fn is_word(v: &str, max: usize) -> bool {
    let mut c = v.chars();
    c.next().is_some_and(|f| f.is_ascii_alphanumeric())
        && v.chars().count() <= max
        && c.all(|x| x.is_ascii_alphanumeric() || "_.-".contains(x))
}

/// Extra instructions as they go out: one line, the spaces between words kept single.
pub fn one_line(v: &str) -> String {
    v.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn text_ok(v: &str) -> bool {
    !v.is_empty()
        && v.chars().count() <= 2000
        && v.chars().all(|x| x.is_ascii_alphanumeric() || " .,:;'?()[]/_+=*#@$-".contains(x))
}

fn tools_ok(v: &str) -> bool {
    !v.is_empty()
        && v.chars().count() <= 400
        && v.chars().all(|x| x.is_ascii_alphanumeric() || "_*:().,/ @-".contains(x))
}

impl Opts {
    /// The options as the server takes them: [["--chrome"], ["--permission-mode", "plan"], ["--add-dir", "notes"]].
    pub fn flags(&self) -> Vec<Vec<String>> {
        let mut f = Vec::new();
        if self.chrome {
            f.push(vec!["--chrome".to_string()]);
        }
        if !self.perm.is_empty() {
            f.push(vec!["--permission-mode".to_string(), self.perm.clone()]);
        }
        for d in &self.dirs {
            f.push(vec!["--add-dir".to_string(), d.clone()]);
        }
        if self.worktree {
            let n = self.worktree_name.trim();
            f.push(if n.is_empty() { vec!["--worktree".into()] } else { vec!["--worktree".into(), n.to_string()] });
        }
        if !self.agent.trim().is_empty() {
            f.push(vec!["--agent".into(), self.agent.trim().to_string()]);
        }
        if self.fast {
            f.push(vec!["--fast-mode".into()]);
        }
        if !self.style.is_empty() {
            f.push(vec!["--output-style".into(), self.style.clone()]);
        }
        let text = one_line(&self.append);
        if !text.is_empty() {
            f.push(vec!["--append-system-prompt".into(), text]);
        }
        for (name, v) in [("--allowed-tools", &self.allowed), ("--disallowed-tools", &self.blocked)] {
            if !v.trim().is_empty() {
                f.push(vec![name.to_string(), v.trim().to_string()]);
            }
        }
        f
    }

    /// How many of the More options are set, for the folded row's count.
    pub fn more_set(&self) -> usize {
        [
            self.fast,
            !self.style.is_empty(),
            self.worktree,
            !self.agent.trim().is_empty(),
            !one_line(&self.append).is_empty(),
            !self.allowed.trim().is_empty(),
            !self.blocked.trim().is_empty(),
        ]
        .iter()
        .filter(|x| **x)
        .count()
    }

    /// What is wrong with one of the More options, in words, or None.
    pub fn more_error(&self) -> Option<String> {
        let wt = self.worktree_name.trim();
        if self.worktree && !wt.is_empty() && !is_word(wt, 64) {
            return Some("A worktree name uses letters, digits, dots, dashes and underscores, with no spaces.".into());
        }
        let ag = self.agent.trim();
        if !ag.is_empty() && !is_word(ag, 64) {
            return Some("An agent's name uses letters, digits, dots, dashes and underscores, with no spaces.".into());
        }
        if !self.style.is_empty() && !is_word(&self.style, 40) {
            return Some("Switchboard can't use this output style name. Choose another style.".into());
        }
        let text = one_line(&self.append);
        if !text.is_empty() && !text_ok(&text) {
            return Some(
                "Extra instructions take letters, digits, spaces and . , : ; ' ? ( ) [ ] / _ + = * # @ $ -".into(),
            );
        }
        for (what, v) in [("Allowed tools", &self.allowed), ("Blocked tools", &self.blocked)] {
            if !v.trim().is_empty() && !tools_ok(v.trim()) {
                return Some(format!("{what} take tool names and patterns like Bash(git *), up to 400 characters."));
            }
        }
        None
    }

    /// What a setup (the last one used, or a preset) sets here. Flags without a control of their own go to Other.
    pub fn from_setup(s: &ApiSetup) -> Opts {
        let mut o = Opts {
            effort: s
                .effort
                .clone()
                // any level a machine's model may take (the server checks it against what they report)
                .filter(|e| !e.is_empty() && e.len() <= 16 && e.chars().all(|c| c.is_ascii_lowercase()))
                .filter(|e| e != "max" && e != "ultracode")
                .unwrap_or_default(),
            ..Default::default()
        };
        let mut rest = Vec::new();
        for f in &s.flags {
            match (f.first().map(String::as_str), f.get(1)) {
                (Some("--chrome"), _) => o.chrome = true,
                (Some("--permission-mode"), Some(v)) if v == "manual" => o.perm = "default".into(),
                (Some("--permission-mode"), Some(v)) if PERMS.iter().any(|p| !p.0.is_empty() && p.0 == v) => {
                    o.perm = v.clone()
                }
                (Some("--add-dir"), Some(v)) if o.dirs.len() < DIRS_MAX => o.dirs.push(v.clone()),
                (Some("--fast-mode"), None) => o.fast = true,
                (Some("--output-style"), Some(v)) if is_word(v, 40) => o.style = v.clone(),
                (Some("--worktree"), None) => o.worktree = true,
                (Some("--worktree"), Some(v)) if is_word(v, 64) => {
                    o.worktree = true;
                    o.worktree_name = v.clone()
                }
                (Some("--agent"), Some(v)) if is_word(v, 64) => o.agent = v.clone(),
                (Some("--append-system-prompt"), Some(v)) if text_ok(v) => o.append = v.clone(),
                (Some("--allowed-tools"), Some(v)) if tools_ok(v) => o.allowed = v.clone(),
                (Some("--disallowed-tools"), Some(v)) if tools_ok(v) => o.blocked = v.clone(),
                (Some(name), Some(v)) => rest.push(format!("{name} {}", shq(v))),
                (Some(name), None) => rest.push(name.to_string()),
                (None, _) => {}
            }
        }
        let mut other: Vec<String> =
            s.other.iter().filter(|x| !x.trim().is_empty()).map(|x| x.trim().to_string()).collect();
        other.extend(rest);
        o.other = other.join(" ").trim().to_string();
        o
    }

    /// What the setup used last fills in when the sheet opens. Its extra folders stay behind: they are folders
    /// on the machine that chat ran on, and this sheet may be on another.
    pub fn from_last(s: &ApiSetup) -> Opts {
        Opts { dirs: Vec::new(), ..Opts::from_setup(s) }
    }

    /// The sheet moved to another machine: the extra folders were picked on the one before.
    pub fn machine_changed(&mut self) {
        self.dirs.clear();
    }
}

/// Max and UltraCode set the effort themselves.
pub fn effort_locked(mode: &str) -> bool {
    mode == "max" || mode == "ultracode"
}

/// A word as a shell would read it back: bare when it is plain, else in single quotes.
pub fn shq(v: &str) -> String {
    let plain = !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || "._/:=,@+%-".contains(c));
    if plain { v.to_string() } else { format!("'{}'", v.replace('\'', "'\\''")) }
}

/// "Other flags" as Claude Code reads them: shell-style words (no shell ever sees them). The server's rules
/// (Python's shlex): single quotes keep everything, a backslash outside quotes keeps the next character, and
/// inside double quotes it only does so before a `"` or another backslash. So `'don'\''t'`, which `shq` writes
/// for "don't", reads back as one word.
pub fn words(text: &str) -> Result<Vec<String>, String> {
    let (mut out, mut cur, mut q): (Vec<String>, Option<String>, Option<char>) = (Vec::new(), None, None);
    let mut it = text.chars().peekable();
    while let Some(ch) = it.next() {
        if let Some(qc) = q {
            if ch == qc {
                q = None;
            } else if ch == '\\' && qc == '"' && matches!(it.peek(), Some('"') | Some('\\')) {
                cur.get_or_insert_with(String::new).extend(it.next());
            } else {
                cur.get_or_insert_with(String::new).push(ch);
            }
            continue;
        }
        if ch == '\\' {
            match it.next() {
                Some(next) => cur.get_or_insert_with(String::new).push(next),
                None => return Err("Remove the final backslash or add the character it belongs with.".into()),
            }
        } else if ch == '"' || ch == '\'' {
            q = Some(ch);
            cur.get_or_insert_with(String::new);
        } else if ch.is_whitespace() {
            if let Some(w) = cur.take() {
                out.push(w);
            }
        } else {
            cur.get_or_insert_with(String::new).push(ch);
        }
    }
    if q.is_some() {
        return Err("Add the closing quotation mark.".into());
    }
    out.extend(cur);
    Ok(out)
}

/// What is wrong with "Other flags", in words, or None. `takes` is every flag the server passes and whether it
/// takes a value; empty (an older server) leaves the check to Start.
pub fn check_other(
    o: &Opts,
    model: &str,
    mode: &str,
    takes: &HashMap<String, bool>,
    aliases: &HashMap<String, String>,
) -> Option<String> {
    let text = o.other.trim();
    if text.is_empty() {
        return None;
    }
    let ws = match words(text) {
        Ok(w) => w,
        Err(e) => return Some(e),
    };
    if takes.is_empty() {
        return None;
    }
    let cut = |s: &str| s.chars().take(40).collect::<String>();
    let mut seen: Vec<String> = Vec::new();
    let mut i = 0;
    while i < ws.len() {
        let w = &ws[i];
        let eq = w.find('=').filter(|&e| e > 0);
        let raw = eq.map_or(w.as_str(), |e| &w[..e]);
        let name = aliases.get(raw).cloned().unwrap_or_else(|| raw.to_string());
        if !name.starts_with("--") {
            return Some(format!("Flags must begin with --. Check {}.", cut(w)));
        }
        let chip = name == "--model" || name == "--effort";
        if !takes.contains_key(&name) && !chip {
            return Some(format!("Switchboard doesn't support {} for Claude Code. Remove it to continue.", cut(&name)));
        }
        if name == "--chrome" && o.chrome {
            return Some(
                "You've already set Claude in Chrome. Remove the duplicate flag or change the selection above.".into(),
            );
        }
        let set = match name.as_str() {
            "--worktree" => o.worktree,
            "--agent" => !o.agent.trim().is_empty(),
            "--fast-mode" => o.fast,
            "--output-style" => !o.style.is_empty(),
            "--append-system-prompt" => !one_line(&o.append).is_empty(),
            "--allowed-tools" => !o.allowed.trim().is_empty(),
            "--disallowed-tools" => !o.blocked.trim().is_empty(),
            _ => false,
        };
        if set {
            return Some(format!(
                "You've already set {name}. Remove the duplicate flag or change the selection above."
            ));
        }
        if name == "--permission-mode" && !o.perm.is_empty() {
            return Some(
                "You've already set permissions. Remove the duplicate flag or change the selection above.".into(),
            );
        }
        if name == "--model" && (!model.is_empty() || mode == "ultracode") {
            return Some(
                "You've already set the model. Remove the duplicate flag or change the selection above.".into(),
            );
        }
        if name == "--effort" && (!o.effort.is_empty() || effort_locked(mode)) {
            return Some(
                "You've already set the effort. Remove the duplicate flag or change the selection above.".into(),
            );
        }
        if seen.contains(&name) && name != "--add-dir" {
            return Some(format!("Remove the duplicate {name}."));
        }
        seen.push(name.clone());
        let needs = chip || takes.get(&name).copied().unwrap_or(false);
        if !needs && eq.is_some() {
            return Some(format!("Remove the value after {name}."));
        }
        if needs && eq.is_none() {
            let bare = i + 1 >= ws.len() || ws[i + 1].starts_with("--");
            if bare && !OPTIONAL.contains(&name.as_str()) {
                return Some(format!("Enter a value after {name}."));
            }
            if !bare {
                i += 1;
            }
        }
        i += 1;
    }
    None
}

/// The command the machine runs, as the sheet previews it: every flag Switchboard passes, in its order. Left out
/// are the chat's name (made from the message once it starts) and the message itself; an extra folder is shown as
/// it was picked, and the machine passes its full path.
pub fn cmd_text(o: &Opts, model: &str, mode: &str) -> String {
    let ultra = mode == "ultracode";
    let mut a: Vec<String> = vec!["claude".into(), "--bg".into(), "--remote-control".into()];
    let mdl = if ultra { crate::actions::ULTRA_MODEL } else { model };
    if !mdl.is_empty() {
        a.extend(["--model".to_string(), mdl.to_string()]);
    }
    let eff = if ultra {
        "ultracode"
    } else if mode == "max" {
        "max"
    } else {
        o.effort.as_str()
    };
    if !eff.is_empty() {
        a.extend(["--effort".to_string(), eff.to_string()]);
    }
    // fast mode and a style go in as one --settings value, the way the machine passes them (agent: launch_argv)
    let mut own: Vec<String> = Vec::new();
    for f in o.flags() {
        match (f[0].as_str(), f.get(1)) {
            ("--fast-mode", _) => own.push("\"fastMode\":true".into()),
            ("--output-style", Some(v)) => own.push(format!("\"outputStyle\":\"{v}\"")),
            _ => {}
        }
    }
    if !own.is_empty() {
        a.extend(["--settings".to_string(), shq(&format!("{{{}}}", own.join(",")))]);
    }
    for f in o.flags().into_iter().filter(|f| f[0] != "--fast-mode" && f[0] != "--output-style") {
        a.push(f[0].clone());
        if let Some(v) = f.get(1) {
            a.push(shq(v));
        }
    }
    if !o.other.trim().is_empty() {
        a.push(o.other.trim().to_string());
    }
    a.join(" ")
}

/// The setup to save as a preset (or compare with one).
pub fn setup(o: &Opts, model: &str, mode: &str, name: Option<String>) -> ApiSetup {
    ApiSetup {
        name,
        model: (!model.is_empty()).then(|| model.to_string()),
        effort: (!o.effort.is_empty() && !effort_locked(mode)).then(|| o.effort.clone()),
        mode: Some(if mode.is_empty() { "normal" } else { mode }.to_string()),
        flags: o.flags(),
        other: Some(o.other.trim().to_string()),
    }
}

/// Two setups that start the same session (names aside, flags in any order).
pub fn same_setup(a: &ApiSetup, b: &ApiSetup) -> bool {
    let sig = |s: &ApiSetup| {
        let o = Opts::from_setup(s);
        let mut f: Vec<String> = o.flags().iter().map(|f| f.join("=")).collect();
        f.sort();
        (s.mode.clone().unwrap_or_else(|| "normal".into()), s.model.clone().unwrap_or_default(), o.effort, f, o.other)
    };
    sig(a) == sig(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn takes() -> (HashMap<String, bool>, HashMap<String, String>) {
        let t = [
            ("--chrome", false),
            ("--add-dir", true),
            ("--agent", true),
            ("--permission-mode", true),
            ("--worktree", true),
            ("--verbose", false),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        (t, [("-w".to_string(), "--worktree".to_string())].into_iter().collect())
    }

    #[test]
    fn command_preview_reads_like_the_web() {
        let o = Opts {
            chrome: true,
            perm: "plan".into(),
            effort: "high".into(),
            dirs: vec!["My Notes".into()],
            other: "--agent reviewer".into(),
            ..Default::default()
        };
        assert_eq!(
            cmd_text(&o, "sonnet", "normal"),
            "claude --bg --remote-control --model sonnet --effort high --chrome --permission-mode plan --add-dir 'My Notes' --agent reviewer"
        );
        assert_eq!(
            cmd_text(&Opts::default(), "", "ultracode"),
            "claude --bg --remote-control --model opus --effort ultracode"
        );
    }

    #[test]
    fn asks_first_is_a_choice_of_its_own() {
        // "" sends no flag (the machine's own default mode); "Asks first" says so by name
        assert_eq!(PERMS[0], ("", "Computer default"));
        assert!(Opts::default().flags().is_empty());
        let o = Opts { perm: "default".into(), ..Default::default() };
        assert_eq!(o.flags(), vec![vec!["--permission-mode".to_string(), "default".to_string()]]);
        assert_eq!(PERMS.iter().find(|p| p.0 == "default").unwrap().1, "Asks first");
        // a setup saved by a client that calls the mode "manual" lands on the same choice
        let s = ApiSetup { flags: vec![vec!["--permission-mode".into(), "manual".into()]], ..Default::default() };
        assert_eq!(Opts::from_setup(&s).perm, "default");
        let s = ApiSetup { flags: vec![vec!["--permission-mode".into(), "dontAsk".into()]], ..Default::default() };
        assert_eq!(Opts::from_setup(&s).perm, "dontAsk");
    }

    #[test]
    fn words_read_quotes_the_way_the_server_does() {
        let w = |t: &str| words(t).unwrap();
        assert_eq!(w(r"--append-system-prompt 'don'\''t stop'"), ["--append-system-prompt", "don't stop"]);
        assert_eq!(w(&format!("--x {}", shq("it's a 'test'"))), ["--x", "it's a 'test'"]);
        assert_eq!(w(r#"--x "a \"b\" c\d" e\ f ''"#), ["--x", r#"a "b" c\d"#, "e f", ""]);
        assert_eq!(w(r"'a\b'"), [r"a\b"]);
        assert!(words("--x \\").is_err());
        assert!(words("--x 'open").is_err());
        // what a setup writes into Other reads back as the same words
        let s = ApiSetup { flags: vec![vec!["--note".into(), "don't stop".into()]], ..Default::default() };
        let o = Opts::from_setup(&s);
        assert_eq!(w(&o.other), ["--note", "don't stop"]);
        let (t, a) = takes();
        let t: HashMap<String, bool> = t.into_iter().chain([("--note".to_string(), true)]).collect();
        assert!(check_other(&o, "", "normal", &t, &a).is_none());
    }

    #[test]
    fn extra_folders_belong_to_the_machine_they_were_picked_on() {
        let mut o = Opts { chrome: true, dirs: vec!["notes".into()], other: "--verbose".into(), ..Default::default() };
        o.machine_changed();
        assert_eq!(o, Opts { chrome: true, other: "--verbose".into(), ..Default::default() });
        let last = ApiSetup {
            flags: vec![vec!["--chrome".into()], vec!["--add-dir".into(), "notes".into()]],
            effort: Some("high".into()),
            ..Default::default()
        };
        assert_eq!(Opts::from_last(&last), Opts { chrome: true, effort: "high".into(), ..Default::default() });
        assert_eq!(Opts::from_setup(&last).dirs, ["notes"]); // picked by hand, a setup still brings them
    }

    #[test]
    fn a_worktree_may_go_without_a_name() {
        let (t, a) = takes();
        let chk = |other: &str| check_other(&Opts { other: other.into(), ..Default::default() }, "", "normal", &t, &a);
        assert!(chk("--worktree").is_none());
        assert!(chk("-w --verbose").is_none());
        assert!(chk("--worktree fix --verbose").is_none());
        assert_eq!(chk("--agent --verbose").unwrap(), "Enter a value after --agent.");
        assert_eq!(chk("--worktree fix extra").unwrap(), "Flags must begin with --. Check extra.");
    }

    #[test]
    fn other_flags_are_checked() {
        let (t, a) = takes();
        let chk = |other: &str, o: Opts| check_other(&Opts { other: other.into(), ..o }, "", "normal", &t, &a);
        assert_eq!(chk("agent x", Opts::default()).unwrap(), "Flags must begin with --. Check agent.");
        assert_eq!(
            chk("--nope", Opts::default()).unwrap(),
            "Switchboard doesn't support --nope for Claude Code. Remove it to continue."
        );
        assert_eq!(chk("--agent", Opts::default()).unwrap(), "Enter a value after --agent.");
        assert_eq!(chk("--agent 'x", Opts::default()).unwrap(), "Add the closing quotation mark.");
        assert_eq!(
            chk("--chrome", Opts { chrome: true, ..Default::default() }).unwrap(),
            "You've already set Claude in Chrome. Remove the duplicate flag or change the selection above."
        );
        assert_eq!(chk("--verbose=1", Opts::default()).unwrap(), "Remove the value after --verbose.");
        assert_eq!(chk("--agent a --agent b", Opts::default()).unwrap(), "Remove the duplicate --agent.");
        assert_eq!(
            check_other(&Opts { other: "--model opus".into(), ..Default::default() }, "sonnet", "normal", &t, &a)
                .unwrap(),
            "You've already set the model. Remove the duplicate flag or change the selection above."
        );
        assert!(chk("-w feat --agent \"code reviewer\" --add-dir a --add-dir=b", Opts::default()).is_none());
        assert!(
            check_other(&Opts { other: "--anything".into(), ..Default::default() }, "", "normal", &HashMap::new(), &a)
                .is_none()
        );
    }

    #[test]
    fn setups_round_trip() {
        let s = ApiSetup {
            flags: vec![
                vec!["--chrome".into()],
                vec!["--add-dir".into(), "notes".into()],
                vec!["--agent".into(), "code reviewer".into()],
            ],
            effort: Some("high".into()),
            other: Some("--verbose".into()),
            ..Default::default()
        };
        let o = Opts::from_setup(&s);
        assert!(o.chrome && o.dirs == ["notes"] && o.effort == "high");
        // an agent the picker can't hold (a space) stays in Other, as typed
        assert_eq!(o.other, "--verbose --agent 'code reviewer'");
        assert!(same_setup(&setup(&o, "", "normal", None), &setup(&o, "", "normal", Some("x".into()))));
        assert!(!same_setup(&setup(&o, "", "normal", None), &setup(&Opts::default(), "", "normal", None)));
    }

    #[test]
    fn more_options_go_out_as_flags_and_come_back_from_a_setup() {
        let o = Opts {
            fast: true,
            style: "Concise".into(),
            worktree: true,
            worktree_name: "fix-login".into(),
            agent: "reviewer".into(),
            append: "Keep answers short.\nUse tabs.".into(),
            allowed: "Bash(git *) Read".into(),
            blocked: "WebFetch".into(),
            ..Default::default()
        };
        assert_eq!(o.more_set(), 7);
        assert!(o.more_error().is_none());
        let f = o.flags();
        assert!(f.contains(&vec!["--append-system-prompt".to_string(), "Keep answers short. Use tabs.".to_string()]));
        assert!(f.contains(&vec!["--worktree".to_string(), "fix-login".to_string()]));
        assert!(f.contains(&vec!["--fast-mode".to_string()]));
        let back = Opts::from_setup(&setup(&o, "", "normal", None));
        assert_eq!(back.flags(), f);
        assert!(back.other.is_empty());
        let cmd = cmd_text(&o, "", "normal");
        assert!(cmd.contains(r#"--settings '{"fastMode":true,"outputStyle":"Concise"}'"#), "{cmd}");
        assert!(!cmd.contains("--fast-mode"));
        // a bare worktree lets Claude Code pick its name
        let w = Opts { worktree: true, ..Default::default() };
        assert_eq!(w.flags(), vec![vec!["--worktree".to_string()]]);
    }

    #[test]
    fn more_options_are_checked_before_start() {
        let bad = |o: Opts| o.more_error().is_some();
        assert!(bad(Opts { worktree: true, worktree_name: "a b".into(), ..Default::default() }));
        assert!(!bad(Opts { worktree: false, worktree_name: "a b".into(), ..Default::default() }));
        assert!(bad(Opts { agent: "../x".into(), ..Default::default() }));
        assert!(bad(Opts { append: "a & calc".into(), ..Default::default() }));
        assert!(bad(Opts { allowed: "Bash(rm -rf ~)".into(), ..Default::default() }));
        let (t, a) = takes();
        let o = Opts { agent: "reviewer".into(), other: "--agent other".into(), ..Default::default() };
        assert_eq!(
            check_other(&o, "", "normal", &t, &a).unwrap(),
            "You've already set --agent. Remove the duplicate flag or change the selection above."
        );
    }
}
