<div align="center">

<img src="docs/assets/icon.png" alt="" width="96">

# Switchboard

Switchboard shows the coding-agent chats ([Claude Code](https://claude.com/claude-code), Codex, Antigravity,
OpenCode, and GitHub Copilot) from all your computers on one board, where you can answer them, open their
terminals and start new ones. [Compare platform support](docs/platforms.md).

[![CI](https://github.com/nicglazkov/switchboard/actions/workflows/ci.yml/badge.svg)](https://github.com/nicglazkov/switchboard/actions/workflows/ci.yml)
[![Docs](https://github.com/nicglazkov/switchboard/actions/workflows/docs.yml/badge.svg)](https://nicglazkov.github.io/switchboard/)
[![Release](https://img.shields.io/github/v/release/nicglazkov/switchboard?label=release&color=0C7480)](https://github.com/nicglazkov/switchboard/releases/latest)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-0C7480)](LICENSE)

[Documentation](https://nicglazkov.github.io/switchboard/) ·
[Download](https://github.com/nicglazkov/switchboard/releases/latest) ·
[Install](#install) ·
[Changelog](CHANGELOG.md)

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/board-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/board-light.png">
  <img alt="The Switchboard board: chats from three computers sorted into Needs you, Working, Warm, Cold and Quiet" src="docs/screenshots/board-light.png" width="900">
</picture>

</div>

Switchboard runs on your computers. You don’t need a Switchboard account.

For your [first chat](docs/chats.md#your-first-chat-with-each-agent), open **Settings → Computers** and choose where the chat will run. Use **Install & sign in** to set up your agent there. A sign-in on another computer doesn’t carry over. If you have several accounts, check the account and folder in **New chat** before starting.

Claude Code and Codex can switch between Chat and Terminal when the helper supports both. Antigravity, OpenCode and GitHub Copilot open as chats without a terminal. Available models and controls depend on the agent and computer. See [platform support](docs/platforms.md) for exceptions.

## What it runs on

| Part | Runs on |
|---|---|
| Server | macOS or Linux. Windows works with fewer features |
| Helper | macOS, Linux, or Windows, with Claude Code, Codex, Antigravity, OpenCode, or Copilot installed |
| Desktop app | macOS 11 or later, 64-bit Windows, Linux x86_64 |
| Phone apps | Not released. There is nothing to download for iPhone or Android |

The installers bring their own Python. Where that build doesn't run, the computer needs Python 3.9 or newer.

## How it works

- A small **server** runs on one of your computers that stays on. The docs call this the home computer. It keeps
  the board.
- A **helper** on each computer where you run coding agents reports that computer's chats to the server.
- The **app** shows the board and sends back what you type.

One computer can be all three. The chats stay where they are: a chat on your desktop still runs on your desktop,
with its files and tools.

The board has a row for each computer and sorts each chat into **Needs you**, **Working**, **Warm**, **Cold** or **Quiet**. From it you can:

- Answer a chat's question from its card.
- Open a chat's terminal in a tab, a window or a floating sheet.
- Start a chat on any computer, with the folder, model and effort you pick.
- See what a reply costs. A cold chat reads its whole history again on the next message, so Switchboard compares
  resuming it with starting fresh from a summary, and holds a message to a big cold chat until you confirm.
- Search the history and browse the folders of every computer.
- Watch your plan's 5-hour and weekly usage against a daily budget.

## Install

On a Mac or in the Linux app from the archive, you can start with the app in step 3 and choose
**Set up this home computer**. For a terminal install, follow the steps below.
The [quickstart](docs/quickstart.md) covers the choices and how to resume.

1. Install the server on a Mac or Linux computer that stays on:

    ```sh
    curl -fsSL https://github.com/nicglazkov/switchboard/releases/latest/download/get-server.sh | bash -s -- --kit https://github.com/nicglazkov/switchboard/releases/latest/download/switchboard-server-kit.tar.gz
    ```

2. If you only need the home computer, choose **Done**. Otherwise add your other computers. Setup shows a one-time code and a line to paste on each Mac, Linux or Windows computer
   where you run coding agents.
3. Install the app from the [latest release](https://github.com/nicglazkov/switchboard/releases/latest):

    | | |
    |---|---|
    | Mac | `Switchboard-<version>.dmg`. Signed and notarized |
    | Windows | `Switchboard-Setup-<version>.exe`. Installs without administrator rights |
    | Linux | `Switchboard-linux-x86_64.tar.gz` |

On your home network the app finds the server by itself. If it finds none, the Mac app and the Linux app from
the `.tar.gz` offer **Set up this home computer**, which replaces step 1. The Windows app and the plain
Linux binary don't carry the server, so there the same button opens the install guide.

Updates come through your server from this repository's releases. They are signed, and install only when you say
so.

The [install guide](https://nicglazkov.github.io/switchboard/install/) covers the rest:

- [A Windows server](https://nicglazkov.github.io/switchboard/install/#a-windows-server). It installs with
  `install-server.ps1`, not the one line above. Installed from a plain copy of this repository it has no
  terminals and no linking with a code, and adds every computer over ssh. The server kit adds both.
- [Away from home](https://nicglazkov.github.io/switchboard/install/#away-from-home). The app reaches the server
  from another network over a VPN such as [Tailscale](https://tailscale.com), or by pairing with a device key,
  which is off until you turn it on.
- A laptop as the server. While it sleeps the server is off, and no other device can reach the board.
  Switchboard doesn't keep it awake.
- [The phone apps](https://nicglazkov.github.io/switchboard/apps/#iphone) and where they stand.

## Documentation

| | |
|---|---|
| [Get started](https://nicglazkov.github.io/switchboard/install/) | Install, add computers, the apps |
| [Use it](https://nicglazkov.github.io/switchboard/board/) | The board, chats and costs, terminals, history and files, usage, shortcuts, settings |
| [Help](https://nicglazkov.github.io/switchboard/troubleshooting/) | Troubleshooting, questions, updates, privacy, getting help |
| [Reference](https://nicglazkov.github.io/switchboard/commands/) | Commands, files and ports, changelog |
| [Develop](https://nicglazkov.github.io/switchboard/architecture/) | How the pieces fit, building from source, contributing |

## Privacy and security

Your chats, files and history stay on your computers. Switchboard sends no usage data anywhere. What leaves your
network: the server's checks for updates on GitHub, iPhone notifications through Apple if you set them up, and
the AI features you turn on, which use your own Claude plan.

There is no password. Anyone who can reach the server's ports can see and run your chats, so keep it on a network
only you can reach, such as your home network or a VPN.
[Privacy and security](https://nicglazkov.github.io/switchboard/privacy/) has the details, and
[SECURITY.md](SECURITY.md) says how to report a problem.

## Building from source

The server and helper are Python 3.9+ with no packages beyond the standard library. The apps are a Rust workspace
in `native/`.

```sh
python3 -m unittest discover -s tests -t .
cd native && cargo build --release --locked -p sb-desktop
```

See [Building and releasing](https://nicglazkov.github.io/switchboard/building/) and
[CONTRIBUTING.md](CONTRIBUTING.md). Bug reports and pull requests are welcome.

## License

[GNU AGPL-3.0](LICENSE).

Claude and Claude Code are trademarks of Anthropic. OpenAI, ChatGPT and Codex are trademarks of OpenAI. Google,
Gemini and Antigravity are trademarks of Google LLC. Switchboard is not made by, affiliated with or endorsed by any of them.
