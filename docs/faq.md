---
description: Short answers to common questions about Switchboard, including what it is, what it needs, what it does with your chats and your plan, and where the phone apps stand.
---

# Questions

<p class="sb-meta">Last validated: Dec 1, 2026</p>

Short answers for anyone deciding whether to use Switchboard or getting started with it. Each answer links to the
page that covers the subject in full.

## About Switchboard

### Is Switchboard made by Anthropic?

No. Switchboard is an independent open source project that works with
[Claude Code](https://claude.com/claude-code), Codex, Antigravity, OpenCode and GitHub Copilot CLI. It isn't made by, affiliated with or endorsed by
Anthropic, OpenAI, Google, OpenCode's makers or GitHub. Their product names are their trademarks.

### What does it cost?

Nothing. Switchboard is free software under the GNU AGPL-3.0 license. Your chats use your own Claude plan, the
same as they would without Switchboard.

### Does it replace Claude Code?

No. Your chats still run in Claude Code, on the computers where you started them. Switchboard reads what Claude
Code reports and shows every chat on one board. See [What is Switchboard?](concepts/what-is-switchboard.md).

### Does it change how Claude Code works?

It adds three things to Claude Code's settings on each computer: hooks, a status line and an MCP (Model Context
Protocol) server named `switchboard`. It saves the status line you had, and `sb.py uninstall` removes only what
it added. See [Privacy and security](privacy.md#changes-to-your-claude-setup).

## Computers and setup

### Do I need more than one computer?

No. One computer can run Switchboard itself, the app and Claude Code. The board still sorts your chats and shows
what a reply would cost. See [Install Switchboard](install.md).

### Which computer should be the home computer?

The home computer is the one that runs Switchboard itself and keeps the board. Pick one that stays on and that
your other computers can reach, such as a desktop that never sleeps. A laptop works, but while it sleeps nothing
else can reach the board. See [Install Switchboard](install.md).

### Can the home computer run Windows?

Yes, when you install it from the server kit, which carries the hub, the part that runs terminals and adds
computers with a code. From a plain copy of the repository there is no hub, so no terminals, and computers are
added over ssh only. Either way it can't update itself from the app. See
[Install Switchboard](install.md#a-windows-server).

### Does it work away from home?

Yes, in one of two ways. A device that connects by address needs a VPN (virtual private network), such as
Tailscale, on the home computer and on the device. A computer or phone paired with a device key reaches the home
computer from any network with no VPN. The server installer turns on device keys after a fresh home computer links itself. Updates keep your choice. See
[Install Switchboard](install.md#away-from-home).

### Do I have to keep the app open?

No. The home computer keeps the board whether or not an app is open. The app only shows it.

### How do I add another computer?

See [Add your computers](machines.md).

### How do I remove Switchboard?

See [Install Switchboard](install.md#uninstalling).

## Chats and what they cost

### Why does a reply to an old chat cost more?

Claude keeps a recent chat ready for a few minutes. After that the chat is cold, and the next message makes
Claude read the whole chat again. See [Warm and cold](concepts/warm-and-cold.md).

### What does Start fresh do?

**Start fresh** continues the work of a chat in a new, small chat that starts from a summary of the old one.
See [Resume or start fresh](features/resume-or-start-fresh.md).

### Why didn't my message go through?

If the chat is large and has gone cold, Switchboard holds the message and asks you first. The chat moves to
**Needs you** and says **Message on hold**. See [The cold chat guard](features/cold-chat-guard.md).

### Will Switchboard stop my chats?

It puts idle chats to sleep, and only ones that lose nothing by it. A chat that finished its reply sleeps at most 30
minutes after its cache goes cold. It can go sooner when its computer is short of memory. It starts again when you ask it to or reply to it. See
[Tidy up](features/tidy-up.md).

### What happens to a question a sleeping chat had asked?

The chat keeps it. A chat that asked you something at the end of its reply and then went to sleep stays in **Needs you**,
with its question, for up to a day. One at a permission prompt or a question with buttons isn't put to sleep. When you answer, the chat wakes up and Claude is told what it had asked.

### Does an open tab keep a chat running?

Only the tab in front does, because its terminal is attached to the chat. To keep a chat running for as long as
you want, star it or mark it **Keep running**.

### Will Switchboard stop a chat that runs a scheduled task?

No, because the task exists only in the running chat. Once a day a small model looks at what the task did. You
get one notification if there is something you need to do or know, or if the tasks look finished, and you decide
whether to stop the chat. The setting for this daily look is **Check before putting a chat to sleep**.

### Where do the numbers for my plan come from?

From Claude Code on one of your computers, which reports how much of the 5-hour window and the week you've used.
Switchboard never reads your sign-in. See [Usage and budget](usage.md).

## Privacy

### Does it send my chats anywhere?

No. Your chats, files and history stay on your own computers. The few things that do leave your network, such as
the check for updates on GitHub, are listed in [Privacy and security](privacy.md#what-leaves-your-network-and-when).

### Is there a password?

No. Anyone who can reach your home computer's ports can see and run your chats, so keep it on a network that only
you can reach. See [Privacy and security](privacy.md#no-passwords-on-purpose).

### Is there an account to create?

No. Switchboard runs on your own computers and has no account.

## Apps and updates

### Is there an iPhone or Android app?

Not one you can download. An iPhone app exists, but it isn't on the App Store or TestFlight. An Android app is
being written, and there is nothing to install. See [The apps](apps.md#iphone) and
[Pair a phone](features/pair-a-phone.md).

### How do I update Switchboard?

The app offers a new version on its own. You update the home computer from the app's Settings, and the helper,
the small program on each computer that reports its chats, with one command. See [Updates](updates.md).

### Where do I report a bug?

See [Get help](support.md).
