//! Signing in to an agent on another computer with the browser on this one (#721). The agent's own sign-in runs over
//! there; what it prints is a link, and either a code to type on the page or a question for the code the page gives.
//! This is what each agent prints and which links are its maker's. Nothing here is kept, logged or sent anywhere.

use crate::accounts::Agent;

/// OpenAI's page about signing in: it names the switch without which ChatGPT refuses a device code.
pub const DEVICE_CODE_HELP: &str = "https://learn.chatgpt.com/docs/auth";

/// Which way the code goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// The page gives a code, and the program over there asks for it with these words.
    Paste { asks: &'static str },
    /// The program gives a code to type on the page, on the line after these words.
    Type { after: &'static str },
    /// The program asks everything itself, in its terminal: that is what shows, with these words over it.
    Own { how: &'static str },
}

/// How one agent signs in from another computer.
#[derive(Debug, Clone, Copy)]
pub struct Far {
    pub agent: Agent,
    /// Its name in a sentence.
    pub name: &'static str,
    /// The sign-in that runs over there, as shown before it does.
    pub cmd: &'static str,
    /// Whose page opens.
    pub page: &'static str,
    pub way: Way,
    /// The maker's own page: host and path.
    host: &'static str,
    path: &'static str,
    /// What the helper over there has to know for it, if older ones don't.
    pub feature: Option<&'static str>,
}

pub const ALL: [Far; 5] = [
    Far {
        agent: Agent::Claude,
        name: "Claude Code",
        cmd: "claude auth login --claudeai",
        page: "Claude's page",
        way: Way::Paste { asks: "Paste code here" },
        host: "claude.ai",
        path: "/oauth/authorize",
        feature: Some("sign_in_far"),
    },
    Far {
        agent: Agent::Codex,
        name: "Codex",
        cmd: "codex login --device-auth",
        page: "ChatGPT's page",
        way: Way::Type { after: "one-time code" },
        host: "auth.openai.com",
        path: "/codex/device",
        feature: None,
    },
    Far {
        agent: Agent::Antigravity,
        name: "Antigravity",
        cmd: "agy login --no-browser",
        page: "Google's page",
        way: Way::Paste { asks: "Paste the authorization code" },
        host: "accounts.google.com",
        path: "/o/oauth2/",
        feature: None,
    },
    Far {
        agent: Agent::OpenCode,
        name: "OpenCode",
        cmd: "opencode auth login",
        page: "",
        way: Way::Own { how: "OpenCode's own sign-in. Pick a provider with the arrow keys, then do what it asks." },
        host: "",
        path: "",
        feature: None,
    },
    Far {
        agent: Agent::Copilot,
        name: "GitHub Copilot",
        cmd: "copilot login --device-code",
        page: "",
        way: Way::Own {
            how: "GitHub Copilot's own sign-in. Open the address it shows in your browser and type the code there.",
        },
        host: "",
        path: "",
        feature: None,
    },
];

pub fn of(agent: Agent) -> Option<&'static Far> {
    ALL.iter().find(|f| f.agent == agent)
}

/// What a sign-in has printed so far. No `Debug`: the link and the code never end up in a log.
#[derive(Clone, PartialEq, Eq)]
pub enum Seen {
    /// Not yet all of it.
    Wait,
    /// A link that isn't the maker's, or no code where one belongs: the person reads the terminal, nothing here
    /// opens it.
    Strange,
    Ask(Ask),
}

#[derive(Clone, PartialEq, Eq)]
pub struct Ask {
    pub link: String,
    /// The code to type on the page.
    pub code: Option<String>,
    /// How often it asked for the page's code: more than once, and the last one was no good.
    pub asked: usize,
}

impl Far {
    /// Only the maker's own page, over https, with nothing in the address that sends the answer to a program on the
    /// computer the sign-in runs on: the browser here can't reach that.
    pub fn is_theirs(&self, link: &str) -> bool {
        let Some(rest) = link.strip_prefix("https://") else { return false };
        let at = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (host, tail) = rest.split_at(at);
        let path = tail.split(['?', '#']).next().unwrap_or("");
        let on_path = if self.path.ends_with('/') { path.starts_with(self.path) } else { path == self.path };
        let low = tail.to_ascii_lowercase();
        !self.host.is_empty()
            && host == self.host
            && on_path
            && !path.contains("..")
            && !path.contains(['%', '\\'])
            && link.len() <= 4096
            && link.bytes().all(|b| b.is_ascii_graphic())
            && !["localhost", "127.0.0.1", "[::1]", "%5b::1%5d", "%5b%3a%3a1%5d"].iter().any(|l| low.contains(l))
    }

    /// Reads the terminal's lines (a line the terminal wrapped is one line). The first link decides: what comes after
    /// it can be an error with links of its own. It is judged once the words after it are there, so never half of it.
    pub fn read(&self, lines: &[String]) -> Seen {
        let Some(link) = lines.iter().find_map(|l| first_link(l)) else { return Seen::Wait };
        match self.way {
            Way::Own { .. } => Seen::Wait,
            Way::Paste { asks } => match lines.iter().filter(|l| l.contains(asks)).count() {
                0 => Seen::Wait,
                asked if self.is_theirs(link) => Seen::Ask(Ask { link: link.to_string(), code: None, asked }),
                _ => Seen::Strange,
            },
            Way::Type { after } => {
                let mut rest = lines.iter().skip_while(|l| !l.contains(after)).skip(1).map(|l| l.trim());
                match rest.find(|l| !l.is_empty()) {
                    None => Seen::Wait,
                    Some(c) if is_code(c) && self.is_theirs(link) => {
                        Seen::Ask(Ask { link: link.to_string(), code: Some(c.to_string()), asked: 0 })
                    }
                    Some(_) => Seen::Strange,
                }
            }
        }
    }

    /// What the person pasted, ready to send: one line without spaces around it. None when it can't be a code.
    pub fn answer(&self, pasted: &str) -> Option<String> {
        let s = pasted.trim();
        (!s.is_empty() && s.len() <= 4096 && s.bytes().all(|b| b.is_ascii_graphic())).then(|| s.to_string())
    }
}

fn first_link(line: &str) -> Option<&str> {
    let at = ["https://", "http://"].iter().filter_map(|s| line.find(s)).min()?;
    let rest = &line[at..];
    Some(rest.split(|c: char| c.is_whitespace() || c.is_control()).next().unwrap_or(rest))
}

/// "ABCD-12345": groups of capitals and digits with a dash between.
fn is_code(s: &str) -> bool {
    s.len() <= 24
        && s.contains('-')
        && s.split('-').all(|g| g.len() >= 3 && g.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        s.lines().map(str::to_string).collect()
    }

    fn ask(agent: Agent, s: &str) -> Ask {
        match of(agent).unwrap().read(&lines(s)) {
            Seen::Ask(a) => a,
            Seen::Wait => panic!("waits"),
            Seen::Strange => panic!("strange"),
        }
    }

    const CLAUDE: &str = "Opening browser to sign in…\nIf the browser didn't open, visit: \
                          https://claude.ai/oauth/authorize?z-abc_123\nPaste code here if prompted > ";

    #[test]
    fn claude_gives_a_link_and_asks_for_the_code() {
        let a = ask(Agent::Claude, CLAUDE);
        assert!(a.link == "https://claude.ai/oauth/authorize?z-abc_123" && a.code.is_none() && a.asked == 1);
        let again = format!("{CLAUDE}abc\nThat doesn't look like the full code.\nPaste code here if prompted > ");
        assert_eq!(ask(Agent::Claude, &again).asked, 2);
        // the link alone is not all of it
        assert!(of(Agent::Claude).unwrap().read(&lines(CLAUDE)[..2]) == Seen::Wait);
    }

    #[test]
    fn codex_gives_a_link_and_a_code() {
        let said = "Follow these steps:\n\n1. Open this link in your browser and sign in to your account\n   \
                    https://auth.openai.com/codex/device\n\n2. Enter this one-time code (expires in 15 minutes)\n";
        assert!(of(Agent::Codex).unwrap().read(&lines(said)) == Seen::Wait);
        let a = ask(Agent::Codex, &format!("{said}   ABCD-12345\n\nDevice codes are a phishing target."));
        assert!(a.code.as_deref() == Some("ABCD-12345") && a.link.ends_with("/codex/device"));
        assert!(of(Agent::Codex).unwrap().read(&lines(&format!("{said}   something else"))) == Seen::Strange);
    }

    #[test]
    fn antigravity_keeps_its_first_link_when_an_error_brings_another() {
        let said = "Open this URL in a browser to sign in with Google:\nhttps://accounts.google.com/o/oauth2/auth?\
                    client_id=x&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback\nPaste the \
                    authorization code (or full callback URL) and press Enter:\nError: see https://example.com/x";
        assert!(ask(Agent::Antigravity, said).link.starts_with("https://accounts.google.com/o/oauth2/auth?"));
    }

    #[test]
    fn only_the_makers_own_page_opens() {
        let c = of(Agent::Claude).unwrap();
        assert!(c.is_theirs("https://claude.ai/oauth/authorize?a=b"));
        for bad in [
            "http://claude.ai/oauth/authorize",
            "https://claude.ai.example.com/oauth/authorize",
            "https://claude.ai@example.com/oauth/authorize",
            "https://claude.ai:8443/oauth/authorize",
            "https://claude.ai\\@example.com/oauth/authorize",
            "https://claude.ai/share/abc",
            "https://claude.ai/oauth/authorize/../../share",
            "https://claude.ai/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A1455",
            "https://claude.ai/oauth/authorize?a=\u{202e}b",
            "https://claude.ai",
        ] {
            assert!(!c.is_theirs(bad), "{bad}");
        }
        assert!(c.read(&lines("visit: https://example.com/oauth/authorize\nPaste code here")) == Seen::Strange);
        let g = of(Agent::Antigravity).unwrap();
        for bad in ["https://accounts.google.com/o/oauth2/../../x", "https://accounts.google.com/o/oauth2/%2e%2e/x"] {
            assert!(!g.is_theirs(bad), "{bad}");
        }
    }

    #[test]
    fn a_sign_in_that_asks_by_itself_opens_no_page_from_here() {
        for agent in [Agent::OpenCode, Agent::Copilot] {
            let f = of(agent).unwrap();
            assert!(f.read(&lines("Open https://github.com/login/device\nCode: ABCD-1234")) == Seen::Wait);
            assert!(!f.is_theirs("https://github.com/login/device") && !f.is_theirs("https://"));
        }
    }

    #[test]
    fn what_is_pasted_is_one_line() {
        let c = of(Agent::Claude).unwrap();
        assert_eq!(c.answer("  ab#cd\n").as_deref(), Some("ab#cd"));
        for bad in ["", "  ", "ab\ncd", "a b", "a\u{3}b"] {
            assert_eq!(c.answer(bad), None, "{bad:?}");
        }
    }
}
