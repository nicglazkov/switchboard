<p><picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/hero-dark.png">
  <img src="docs/assets/hero-light.png" alt="Switchboard. Every coding agent. Every computer. One board. The desktop board and iPhone app (in testing) show the same chats." width="100%">
</picture></p>

<div align="center">

Switchboard puts your chats with coding agents like Claude Code and Codex on one board across all your computers.

<a href="https://github.com/nicglazkov/switchboard/releases/latest"><img src="docs/assets/download.png" alt="Download Switchboard" width="230"></a>

[Quickstart](docs/quickstart.md) &nbsp; · &nbsp; [Docs](https://nicglazkov.github.io/switchboard/)

Free software · No Switchboard account

</div>

<p><picture>
  <source media="(max-width: 600px) and (prefers-color-scheme: dark)" srcset="docs/assets/attention-mobile-dark.png">
  <source media="(max-width: 600px)" srcset="docs/assets/attention-mobile-light.png">
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/attention-dark.png">
  <img src="docs/assets/attention-light.png" alt="What needs you. The board puts chats waiting for an answer in the pink Needs you column." width="100%">
</picture></p>

The pink **Needs you** column collects questions and approval requests from all your computers.

<p><picture>
  <source media="(max-width: 600px) and (prefers-color-scheme: dark)" srcset="docs/assets/answer-mobile-dark.png">
  <source media="(max-width: 600px)" srcset="docs/assets/answer-mobile-light.png">
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/answer-dark.png">
  <img src="docs/assets/answer-light.png" alt="Answer from anywhere. The checkout chat asks whether to keep checkout on one page or split it into three steps." width="100%">
</picture></p>

“Should checkout stay on one page?” Pick an option or type your own answer. The chat stays on the computer where it started.

<p><picture>
  <source media="(max-width: 600px) and (prefers-color-scheme: dark)" srcset="docs/assets/start-mobile-dark.png">
  <source media="(max-width: 600px)" srcset="docs/assets/start-mobile-light.png">
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/start-dark.png">
  <img src="docs/assets/start-light.png" alt="Start a chat on another computer. The New chat panel offers Studio, Laptop and Tower." width="100%">
</picture></p>

From your laptop, pick a folder on your desktop and start a chat there. Switchboard supports Claude Code, Codex, Antigravity, OpenCode and GitHub Copilot.

<p><picture>
  <source media="(max-width: 600px) and (prefers-color-scheme: dark)" srcset="docs/assets/cost-mobile-dark.png">
  <source media="(max-width: 600px)" srcset="docs/assets/cost-mobile-light.png">
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/cost-dark.png">
  <img src="docs/assets/cost-light.png" alt="See what a reply costs. The Cold column compares token counts for resuming and starting fresh." width="100%">
</picture></p>

A cold chat has to read its history again. See how many tokens you could save by starting fresh from a summary.

## Install

One computer is enough. Choose your installer under **Assets** in the [latest release](https://github.com/nicglazkov/switchboard/releases/latest).

- **Mac** (macOS 11 or later): Open `Switchboard-<version>.dmg` and double-click **Install Switchboard**.
- **Windows** (64-bit): Open `Switchboard-Setup-<version>.exe`. The installer is unsigned. If you see **Windows protected your PC**, check that the file came from the release above. Only then click **More info**, then **Run anyway**.

<details>
<summary>If Edge flags the download</summary>

If Edge says “isn't commonly downloaded” for the installer from this release, hover over it and choose **...**, **Keep**, the arrow beside **Delete**, then **Keep anyway**.

</details>

Open Switchboard and choose **Set up this home computer**. The [quickstart](docs/quickstart.md) walks you through signing in to an agent and starting your first chat.

[Linux x86_64](docs/apps.md#linux) is also available. The [iPhone app](docs/apps.md#iphone) is in testing and [Android](docs/apps.md#android) is in development. Neither is publicly available.

## How it works

<p><picture>
  <source media="(max-width: 600px) and (prefers-color-scheme: dark)" srcset="docs/assets/diagram-mobile-dark.png">
  <source media="(max-width: 600px)" srcset="docs/assets/diagram-mobile-light.png">
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/diagram-dark.png">
  <img src="docs/assets/diagram-light.png" alt="Helpers on Studio, Laptop and Tower report chats to the server on the home computer. Apps show the board and send replies through the server." width="100%">
</picture></p>

A helper on each computer reports chats to the server. Your app gets the board from that server and sends replies back through it. One computer can run all three parts.

<details>
<summary>Mac, Windows and Linux support</summary>

| Part | Supported computers |
| --- | --- |
| Server | Mac, Windows or Linux. |
| Helper | All five agents work on Mac and Linux. On Windows use Claude Code, native Codex or Antigravity with a linked node. |

</details>

[Add a computer](docs/machines.md) · [Connect away from home](docs/install.md#away-from-home) · [Platform support](docs/platforms.md)

## Privacy and security

**There is no password.** Anyone who can reach the server’s ports can see and run your chats. Keep the server on a private network only you can reach.

Switchboard collects no usage data. The server checks GitHub for updates. Optional iPhone notifications go through Apple, and optional AI features use your Claude plan.

[Privacy](docs/privacy.md) · [Report a security issue](SECURITY.md) · [Troubleshooting](docs/troubleshooting.md) · [Changelog](CHANGELOG.md)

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
