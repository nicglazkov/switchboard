//! Settings, for chats that other chats start: per-provider "Never ask me before using <provider>", and how many may
//! work at a time (Chats, and one computer's own number on its page). The home computer keeps all of it.

use super::*;
use sb_core::accounts::Agent;
use sb_core::api::ApiSubLimits;

pub(super) const MANY: &str = "Sub-chats use their account's plan or API credit. Lower limits make new work wait \
    without interrupting current work.";
const PRESETS: [u32; 10] = [1, 2, 3, 5, 8, 12, 20, 30, 50, 100];
const MOST: u32 = 1000;
const OTHER: &str = "other";
const SAME: &str = "same";

/// Each limit: its key, its row's name and note.
const LIMITS: [(&str, &str, &str); 5] = [
    (
        "chat",
        "Sub-chats working for one chat",
        "Counts sub-chats and tasks that are working or waiting for your answer.",
    ),
    ("computer", "Sub-chats working on one computer", "You can set a different limit for each computer in Computers."),
    ("all", "Sub-chats working across all computers", "Counts working sub-chats across all your computers."),
    (
        "line",
        "Waiting tasks for one chat",
        "When a work limit is reached, new tasks wait and start automatically when there's room. This is how many \
         tasks one chat can have waiting.",
    ),
    ("lines", "Waiting tasks across all chats", "Tasks you schedule yourself have a separate limit."),
];

pub(super) const PROVIDERS: [Agent; 6] =
    [Agent::Claude, Agent::Codex, Agent::Antigravity, Agent::OpenCode, Agent::Copilot, Agent::Silk];

pub(crate) fn never_ask_label(agent: Agent) -> String {
    format!("Never ask me before using {}", agent.name())
}

pub(crate) fn never_ask_note(agent: Agent) -> String {
    format!(
        "On: sub-chats with {} can run any command and change any file on that computer without asking.",
        agent.name()
    )
}

/// What this part of Settings keeps while it is open.
pub(super) struct SubsUi {
    win: gpui::AnyWindowHandle,
}

impl SubsUi {
    pub(super) fn new(window: &Window) -> SubsUi {
        SubsUi { win: window.window_handle() }
    }
}

fn limit_of(l: &ApiSubLimits, key: &str) -> u32 {
    match key {
        "chat" => l.chat,
        "computer" => l.computer,
        "all" => l.all,
        "line" => l.line,
        _ => l.lines,
    }
}

fn says(n: u32) -> String {
    if n == 0 { "No limit".into() } else { n.to_string() }
}

/// The numbers offered, with the one set now among them, then No limit and a number of one's own.
fn choices(cur: u32) -> Vec<(String, String, Option<String>)> {
    let mut all = PRESETS.to_vec();
    if cur > 0 && !all.contains(&cur) {
        all.push(cur);
        all.sort_unstable();
    }
    all.push(0);
    let mut out: Vec<_> = all.into_iter().map(|n| (n.to_string(), says(n), None)).collect();
    out.push((OTHER.into(), "Enter a number".into(), None));
    out
}

/// The number typed, or None when it isn't one to take.
pub(super) fn typed(v: &str) -> Option<u32> {
    v.parse().ok().filter(|n| (1..=MOST).contains(n))
}

impl SettingsView {
    /// The rows for the limits. None from a server that does not know them.
    pub(super) fn limit_rows(&self, t: &Theme, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(l) = self.app.read(cx).prefs.as_ref().and_then(|p| p.sub_limits.clone()) else { return vec![] };
        // a pick has no room for the limit's name: one function for each
        let picks: [fn(&mut Self, String, &mut Context<Self>); 5] = [
            |v, n, cx| v.pick_limit(0, n, cx),
            |v, n, cx| v.pick_limit(1, n, cx),
            |v, n, cx| v.pick_limit(2, n, cx),
            |v, n, cx| v.pick_limit(3, n, cx),
            |v, n, cx| v.pick_limit(4, n, cx),
        ];
        let ids = ["st-sub-chat", "st-sub-computer", "st-sub-all", "st-sub-line", "st-sub-lines"];
        LIMITS
            .iter()
            .enumerate()
            .map(|(i, (key, name, note))| {
                let cur = limit_of(&l, key);
                let ctl = self.limit_drop(t, cx, ids[i], says(cur), choices(cur), &cur.to_string(), picks[i]);
                let own = matches!(&self.edit, Some(Edit::Limit(k)) if k == key);
                self.limit_row(t, cx, name, note.to_string(), ctl, own)
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn limit_drop(
        &self,
        t: &Theme,
        cx: &Context<Self>,
        id: &'static str,
        shown: String,
        items: Vec<(String, String, Option<String>)>,
        cur: &str,
        pick: fn(&mut Self, String, &mut Context<Self>),
    ) -> AnyElement {
        ui::pick_owned(t, cx, id, self.drop.is_open(id), shown, items, cur, false, |v| &mut v.drop, pick)
    }

    /// The row, and under it the field for a number of one's own while that is open.
    fn limit_row(
        &self,
        t: &Theme,
        cx: &Context<Self>,
        name: &'static str,
        note: String,
        ctl: AnyElement,
        own: bool,
    ) -> AnyElement {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(Self::crow(t, name, Some(note), Some(ctl)))
            .children(own.then(|| self.edit_row(t, ("st-sub-n", "st-sub-n-save", "st-sub-n-x"), true, cx)))
            .into_any_element()
    }

    fn pick_limit(&mut self, i: usize, v: String, cx: &mut Context<Self>) {
        let key = LIMITS[i].0;
        match v.parse() {
            Ok(n) => self.save_limit(key, n, cx),
            Err(_) => self.own_number(Edit::Limit(key), cx),
        }
    }

    /// Opens the field, once the click that asked for it is done with the window.
    fn own_number(&mut self, e: Edit, cx: &mut Context<Self>) {
        let (win, me) = (self.subs_ui.win, cx.entity().downgrade());
        cx.defer(move |cx| {
            let _ = win.update(cx, |_, window, cx| {
                let _ = me.update(cx, |v, cx| v.start_edit(e, String::new(), window, cx));
            });
        });
    }

    fn save_limit(&mut self, key: &'static str, n: u32, cx: &mut Context<Self>) {
        self.edit = None;
        self.app.update(cx, |s, cx| {
            if !s.needs_home(cx) {
                s.save_prefs(serde_json::json!({"sub_limits": {key: n}}), None, cx)
            }
        });
        cx.notify();
    }

    fn save_sub_max(&mut self, machine: &str, n: Option<u32>, cx: &mut Context<Self>) {
        self.edit = None;
        self.send(serde_json::json!({"op": "sub_max", "machine": machine, "sub_max": n}), cx);
        cx.notify();
    }

    /// Save in the field for a number of one's own. It stays open until the number is one to take.
    pub(super) fn save_own_number(&mut self, e: Edit, v: &str, cx: &mut Context<Self>) {
        match (typed(v), e) {
            (Some(n), Edit::Limit(key)) => self.save_limit(key, n, cx),
            (Some(n), Edit::SubMax(m)) => self.save_sub_max(&m, Some(n), cx),
            _ => self.app.update(cx, |s, cx| {
                let why = format!("Enter a number from 1 to {MOST}, or choose No limit.");
                s.toast("Waiting to save", Some(why), true, cx)
            }),
        }
    }

    /// One provider's "Never ask me before using <provider>" row. Hidden for an older server.
    pub(super) fn never_ask_row(
        &self,
        t: &Theme,
        agent: Agent,
        prefix: &'static str,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let on = self.app.read(cx).never_ask_for(agent)?;
        let label = never_ask_label(agent);
        let sw = ui::switch(t, SharedString::from(format!("{prefix}-{}", agent.key())), on, false)
            .role(gpui::Role::Switch)
            .aria_label(label.clone())
            .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.app.update(cx, |s, cx| s.set_never_ask(agent, !on, cx));
            }));
        Some(Self::crow(t, label, Some(never_ask_note(agent)), Some(sw.into_any_element())))
    }

    /// All six providers' "Never ask me before using <provider>" rows for Settings > Chats > Sub-chats.
    pub(super) fn never_ask_rows(&self, t: &Theme, cx: &Context<Self>) -> Vec<AnyElement> {
        PROVIDERS.into_iter().filter_map(|a| self.never_ask_row(t, a, "st-never-ask", cx)).collect()
    }

    /// The group on one computer's page. Nothing from a server that does not know per-computer limits.
    pub(super) fn subs_group(&self, t: &Theme, m: &ApiMachineRow, cx: &Context<Self>) -> Option<AnyElement> {
        let rows: Vec<AnyElement> = self.sub_max_row(t, m, cx).into_iter().collect();
        (!rows.is_empty()).then(|| Self::group(t, "Sub-chats", None, rows))
    }

    fn sub_max_row(&self, t: &Theme, m: &ApiMachineRow, cx: &Context<Self>) -> Option<AnyElement> {
        let general = self.app.read(cx).prefs.as_ref()?.sub_limits.as_ref()?.computer;
        let same = format!("Use Chats limit ({})", if general == 0 { "no limit".into() } else { general.to_string() });
        let mut items = vec![(SAME.to_string(), same.clone(), None)];
        items.extend(choices(m.sub_max.unwrap_or(0)));
        let cur = m.sub_max.map_or(SAME.to_string(), |n| n.to_string());
        let ctl = self.limit_drop(t, cx, "st-sub-max", m.sub_max.map_or(same, says), items, &cur, |v, n, cx| {
            let Some(name) = v.machine.clone() else { return };
            match n.parse() {
                Ok(n) => v.save_sub_max(&name, Some(n), cx),
                Err(_) if n == SAME => v.save_sub_max(&name, None, cx),
                Err(_) => v.own_number(Edit::SubMax(name), cx),
            }
        });
        let own = matches!(&self.edit, Some(Edit::SubMax(n)) if *n == m.name);
        let note = "Limit how many sub-chats work on this computer at once. More can slow it down.";
        Some(self.limit_row(t, cx, "Working sub-chats", note.into(), ctl, own))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[test]
    fn the_list_has_the_number_set_now_no_limit_and_a_number_of_ones_own() {
        let words = |n| choices(n).into_iter().map(|c| c.1).collect::<Vec<_>>();
        assert_eq!(words(5).len(), PRESETS.len() + 2);
        assert_eq!(words(7)[3..6], ["5", "7", "8"]);
        assert_eq!(words(0)[PRESETS.len()..], ["No limit", "Enter a number"]);
        assert_eq!(
            ["1", "1000", "0", "1001", "", "-3", "2.5", "many"].map(typed),
            [Some(1), Some(1000), None, None, None, None, None, None]
        );
    }

    fn open(cx: &mut TestAppContext) -> gpui::WindowHandle<SettingsView> {
        cx.update(crate::state::init_for_test);
        let w = cx.add_window(|window, cx| SettingsView::new(Section::NewSessions, window, cx));
        cx.run_until_parked();
        w
    }

    #[gpui::test]
    fn the_limits_show_for_a_server_that_has_them_and_take_a_typed_number(cx: &mut TestAppContext) {
        let w = open(cx);
        w.update(cx, |v, _, cx| {
            let t = Theme::get(cx);
            let sent = r#"{"chat_starts": true, "sub_limits": {"chat": 5, "computer": 5, "all": 12, "line": 20, "lines": 80}}"#;
            for (sent, n) in [("{}", 0), (r#"{"chat_starts": true}"#, 0), (sent, 5)] {
                v.app.update(cx, |s, _| s.prefs = serde_json::from_str(sent).ok());
                assert_eq!(v.limit_rows(&t, cx).len(), n, "{sent}");
            }
            v.pick_limit(2, OTHER.into(), cx);
        })
        .unwrap();
        cx.run_until_parked();
        w.update(cx, |v, _, cx| {
            assert_eq!(v.edit, Some(Edit::Limit("all")));
            v.save_own_number(Edit::Limit("all"), "lots", cx);
            assert_eq!(v.edit, Some(Edit::Limit("all")), "the field stays until it is a number");
            v.save_own_number(Edit::Limit("all"), "40", cx);
            assert_eq!(v.edit, None);
        })
        .unwrap();
    }

    #[gpui::test]
    fn never_ask_switches_show_per_provider_and_explain_in_plain_words(cx: &mut TestAppContext) {
        let w = open(cx);
        w.update(cx, |v, _, cx| {
            let t = Theme::get(cx);
            v.app.update(cx, |s, _| s.prefs = serde_json::from_str("{}").ok());
            assert!(v.never_ask_rows(&t, cx).is_empty(), "hidden on an older server");
            let sent = r#"{"never_ask": {"claude": true, "codex": false, "antigravity": true, "opencode": true, "copilot": true, "silk": true}}"#;
            v.app.update(cx, |s, _| s.prefs = serde_json::from_str(sent).ok());
            assert_eq!(v.never_ask_rows(&t, cx).len(), 6);
            assert_eq!(v.app.read(cx).never_ask_for(Agent::Codex), Some(false));
            assert_eq!(v.app.read(cx).never_ask_for(Agent::Silk), Some(true));
        })
        .unwrap();
        assert_eq!(never_ask_label(Agent::Codex), format!("Never ask me before using {}", Agent::Codex.name()));
        assert!(
            never_ask_note(Agent::Claude).contains("run any command")
                && never_ask_note(Agent::Claude).contains("change any file")
        );
    }
}
