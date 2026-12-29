//! The trust question: before a chat starts (New) or moves (Continue) into a folder outside the Claude folder that
//! Claude was never let into, the server answers 409 with need "trust". This card names the folder, says what yes
//! means, and says so when the user once said no to it in Claude's own prompt. Yes sends the same request again
//! with `trust: true`, which writes the same answer accepting Claude's own prompt would.

use gpui::{App, ClickEvent, Div, FontWeight, ParentElement, Styled, Window, div, prelude::*, px, relative};

use sb_core::accounts::Agent;

use crate::theme::{NUM, Theme};
use crate::ui;

/// What the card says.
pub struct Words {
    pub title: String,
    pub body: String,
    pub declined: Option<String>,
    pub yes: String,
}

/// The words for one folder. `what` is the action yes leads to ("start the chat", "move the chat"), `on` the
/// machine's label.
pub fn words(shown: &str, declined: bool, on: &str, what: &str) -> Words {
    let folder = if shown.is_empty() { "this folder".to_string() } else { shown.to_string() };
    Words {
        title: format!("Let Claude work in {folder}?"),
        body: format!(
            "Allow Claude Code to work in this folder on {on}? It can read and change files and run commands in this folder and its subfolders. This permission doesn't cover other folders."
        ),
        declined: declined
            .then(|| "You said no to this folder in Claude before. Saying yes here changes that answer.".to_string()),
        yes: format!("Yes, {what}"),
    }
}

/// The same question for a chat over ACP (Antigravity, OpenCode, GitHub Copilot).
pub fn acp(agent: Agent, shown: &str, on: &str, own: Option<&str>) -> Words {
    let folder = if shown.is_empty() { "this folder" } else { shown };
    Words {
        title: format!("Let {} work in {folder}?", agent.name()),
        body: acp_says(agent, on, own),
        declined: None,
        yes: "Yes, start the chat".into(),
    }
}

/// What yes means for such a chat: the same words in New chat, the switch panel and for a sub-chat. `own`:
/// CoreError::Trust.
pub fn acp_says(agent: Agent, on: &str, own: Option<&str>) -> String {
    let name = agent.name();
    let lead = match own {
        Some("new") => format!("This folder on {on} has {name} settings of its own."),
        Some("changed") => format!("The {name} settings in this folder on {on} have changed since you said yes."),
        Some(_) => format!("Switchboard can't tell whether this folder on {on} has {name} settings of its own."),
        None => format!("Allow {name} to work in this folder on {on}?"),
    };
    // (OC_RUNS and COP_RUNS in agent/sb.py say the same to other apps)
    let list: &[&str] = match agent {
        Agent::OpenCode => &["Plugins and MCP servers in this folder start right away, without asking you."],
        Agent::Copilot => &[
            "Hooks in this folder can answer Copilot's questions for you.",
            "Hooks and tool servers in it can start without asking you.",
        ],
        _ => {
            return format!(
                "{lead} If you say yes, {name} can read and change the files in this folder. That covers only this folder and the ones inside it."
            );
        }
    };
    let list: String = list.iter().map(|x| format!("\n{DOT}{x}")).collect();
    format!(
        "{lead} If you say yes:{list}\n{DOT}{name} can read and change the files in this folder and the ones inside it.\nPrograms that start this way can do anything you can on this computer. Say yes only if you trust who made this project."
    )
}

/// What a line of a list starts with in `Words::body`.
const DOT: &str = "\u{2022} ";

/// Such a text with its list drawn as one. The caller sets the size and the colour.
pub fn lines(text: &str) -> Div {
    div().min_w_0().flex().flex_col().gap(px(5.)).children(text.lines().map(|l| {
        match l.strip_prefix(DOT) {
            Some(x) => div()
                .flex()
                .items_start()
                .gap(px(7.))
                .pl(px(4.))
                .child(div().flex_none().child(DOT.trim_end()))
                .child(ui::wrap(x.to_string()).flex_1()),
            None => ui::wrap(l.to_string()),
        }
    }))
}

/// The card itself, with its two buttons. The caller places it (over the board, or over the New sheet).
pub fn card(
    t: &Theme,
    id: &'static str,
    shown: &str,
    w: Words,
    buttons: &[gpui::FocusHandle; 2],
    yes: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    no: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let warm = t.cold;
    div()
        .w(px(460.))
        .max_w(relative(0.94))
        .p(px(22.))
        .rounded(px(ui::R_SHEET))
        .border_1()
        .border_color(t.line2)
        .bg(t.panel2)
        .shadow(t.drop())
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .flex_none()
                        .size(px(36.))
                        .rounded(px(ui::R_CARD))
                        .bg(t.accent.alpha(if t.dark { 0.16 } else { 0.1 }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(ui::icon("folder", 18., t.accent)),
                )
                .child(
                    ui::wrap(w.title)
                        .flex_1()
                        .min_w_0()
                        .text_size(crate::ui::font(15.))
                        .line_height(relative(1.35))
                        .font_weight(FontWeight::BOLD)
                        .text_color(t.ink),
                ),
        )
        .child(
            div()
                .px(px(10.))
                .py(px(7.))
                .rounded(px(ui::R_CTRL))
                .bg(t.bg2)
                .border_1()
                .border_color(t.line)
                .font_family(NUM)
                .text_size(crate::ui::font(12.))
                .text_color(t.ink2)
                .child(ui::wrap(shown.to_string())),
        )
        .child(lines(&w.body).text_size(crate::ui::font(12.5)).line_height(relative(1.5)).text_color(t.dim))
        .children(w.declined.map(|d| {
            div()
                .px(px(10.))
                .py(px(8.))
                .rounded(px(ui::R_CTRL))
                .bg(warm.alpha(if t.dark { 0.14 } else { 0.1 }))
                .flex()
                .items_start()
                .gap(px(8.))
                .child(div().pt(px(1.)).child(ui::icon("info", 13., warm)))
                .child(
                    ui::wrap(d).flex_1().text_size(crate::ui::font(12.)).line_height(relative(1.45)).text_color(t.ink2),
                )
        }))
        .child(
            div()
                .mt(px(4.))
                .flex()
                .flex_wrap()
                .justify_end()
                .gap(px(8.))
                .child(
                    ui::line_btn(t, gpui::ElementId::from(format!("{id}-no")), 32.)
                        .track_focus(&buttons[0])
                        .px(px(14.))
                        .text_size(crate::ui::font(13.))
                        .aria_label("Not now")
                        .child("Not now")
                        .on_click(no),
                )
                .child(
                    ui::primary_btn(t, gpui::ElementId::from(format!("{id}-yes")), 32.)
                        .track_focus(&buttons[1])
                        .px(px(16.))
                        .text_size(crate::ui::font(13.))
                        .aria_label(w.yes.clone())
                        .child(w.yes)
                        .on_click(yes),
                ),
        )
}

#[cfg(test)]
mod tests {
    use sb_core::accounts::Agent;

    #[test]
    fn opencode_says_that_a_folder_can_start_programs() {
        for (own, first) in [
            (None, "Allow OpenCode to work in this folder on Studio?"),
            (Some("new"), "This folder on Studio has OpenCode settings of its own."),
            (Some("changed"), "The OpenCode settings in this folder on Studio have changed since you said yes."),
            (Some("unsure"), "Switchboard can't tell"),
        ] {
            let w = super::acp(Agent::OpenCode, "code/site", "Studio", own);
            assert_eq!(w.title, "Let OpenCode work in code/site?");
            assert!(w.body.starts_with(first), "{}", w.body);
            assert!(
                w.body.contains("\n\u{2022} Plugins and MCP servers in this folder start right away")
                    && w.body.contains("Say yes only if you trust who made")
            );
        }
        let cop = super::acp_says(Agent::Copilot, "Studio", Some("new"));
        assert!(
            cop.starts_with("This folder on Studio has GitHub Copilot settings of its own.")
                && cop.contains("\n\u{2022} Hooks in this folder can answer Copilot's questions for you.")
        );
        let agy = super::acp_says(Agent::Antigravity, "Studio", None);
        assert!(agy.starts_with("Allow Antigravity to work") && !agy.contains("OpenCode"), "{agy}");
    }

    #[test]
    fn the_question_names_the_folder_and_what_yes_means() {
        let w = super::words("~/Documents/site", false, "Studio", "start the chat");
        assert_eq!(w.title, "Let Claude work in ~/Documents/site?");
        assert!(w.body.contains("read and change files"));
        assert!(w.body.contains("run commands"));
        assert!(w.body.contains("on Studio"));
        assert!(w.declined.is_none());
        assert_eq!(w.yes, "Yes, start the chat");
        let w = super::words("@Data/work", true, "Tower", "move it");
        assert!(w.declined.unwrap().starts_with("You said no"));
        assert!(!w.title.contains('\u{2014}') && !w.body.contains('\u{2014}'), "no em dashes");
    }
}
