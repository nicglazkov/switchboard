---
title: Switchboard
description: See which coding chats need you, answer them and start new ones across your own computers.
hide:
  - navigation
  - toc
---

<div class="launch" markdown>

# <span>Every coding agent.</span> <br><span>Every computer.</span> <span>One board.</span>

See which chats need you, answer them and start new ones on any of your computers.

[Download](https://github.com/nicglazkov/switchboard/releases/latest){ .md-button .md-button--primary }
[Quickstart](quickstart.md){ .md-button }

<small>Mac, Windows and Linux. <span>Free software. No Switchboard account.</span></small>

<div class="window devices">
<a href="screenshots/board-dark.png"><img src="screenshots/board-dark.png" alt="The Switchboard board, with chats grouped by computer and status"></a>
<a href="screenshots/board-light.png"><img src="screenshots/board-light.png" alt="The Switchboard board, with chats grouped by computer and status"></a>
<div class="handset">
<a href="screenshots/site-iphone-dark.png"><img src="screenshots/site-iphone-dark.png" alt="Switchboard on iPhone"></a>
<a href="screenshots/site-iphone-light.png"><img src="screenshots/site-iphone-light.png" alt="Switchboard on iPhone"></a>
</div>
</div>
<small>iPhone app: in testing</small>

Claude Code · Codex · Antigravity · OpenCode · GitHub Copilot

</div>

<div class="moment" markdown>
<div markdown>

## Answer the chat that needs you

When a chat needs an answer, look for the pink marker on your board. Open the card, pick an answer or type your own, and send it straight back.

[Answer from the board →](features/answer-from-the-board.md)

</div>
<div class="window">
<a href="screenshots/site-question-dark.png"><img loading="lazy" src="screenshots/site-question-dark.png" alt="A checkout question with Keep one page selected and a Send answer button"></a>
<a href="screenshots/site-question-light.png"><img loading="lazy" src="screenshots/site-question-light.png" alt="A checkout question with Keep one page selected and a Send answer button"></a>
</div>
</div>

<div class="moment" markdown>
<div markdown>

## Choose where the work runs

Pick a folder and an agent. Send the work to a particular computer or let Auto choose one for you.

[Start a chat →](features/start-a-chat.md)

</div>
<div class="window">
<a href="screenshots/site-new-chat-dark.png"><img loading="lazy" src="screenshots/site-new-chat-dark.png" alt="Agent and computer choices in New chat"></a>
<a href="screenshots/site-new-chat-light.png"><img loading="lazy" src="screenshots/site-new-chat-light.png" alt="Agent and computer choices in New chat"></a>
</div>
</div>

<div class="moment" markdown>
<div markdown>

## Find the chat you remember

Remember a phrase but forgot which computer you used? Search past chats across your computers in one place.

[Search your history →](features/history.md)

</div>
<div class="window">
<a href="screenshots/site-history-dark.png"><img loading="lazy" src="screenshots/site-history-dark.png" alt="Recent chats with the computer and folder for each one"></a>
<a href="screenshots/site-history-light.png"><img loading="lazy" src="screenshots/site-history-light.png" alt="Recent chats with the computer and folder for each one"></a>
</div>
</div>

<div class="moment" markdown>
<div markdown>

## Pick up the conversation

Coming back to a long Claude Code chat? Compare the estimated cost of keeping the whole conversation with the cost of starting from a summary.

[Resume or start fresh →](features/resume-or-start-fresh.md)

</div>
<div class="window">
<a href="screenshots/site-details-dark.png"><img loading="lazy" src="screenshots/site-details-dark.png" alt="Estimated costs for Resume and Start fresh in a cold chat"></a>
<a href="screenshots/site-details-light.png"><img loading="lazy" src="screenshots/site-details-light.png" alt="Estimated costs for Resume and Start fresh in a cold chat"></a>
</div>
</div>

## Set up a Mac or Windows PC

<div class="setup" markdown>

1. **Get the installer**<br>
   Under [Assets](https://github.com/nicglazkov/switchboard/releases/latest), download the Mac DMG or Windows EXE. The Windows installer is unsigned. Verify its source before continuing.
2. **Set up your home computer**<br>
   On Mac, open the DMG and double-click **Install Switchboard**. On Windows, run the EXE. In the app, choose **Set up this home computer** and follow the checks.
3. **Start a chat**<br>
   Sign in to your agent. Choose **New chat**, pick a folder and ask “What files are here?” Open the board to read the answer.

</div>

[Follow the quickstart](quickstart.md) · [Linux and manual installation](install.md)

<div class="moment" markdown>
<div markdown>

## How it works

One computer hosts the board. Each linked computer runs its own chats and sends their status to the home computer.

[See how the pieces connect →](concepts/how-switchboard-works.md)

</div>
<figure class="sb-fig">
--8<-- "docs/overrides/network.svg"
</figure>
</div>

<div class="private" markdown>
<svg viewBox="0 0 48 48" width="48" height="48" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round">
<path d="M24 3 6 10v12q0 14 18 23 18-9 18-23V10Z"/>
<rect x="16" y="21" width="16" height="12" rx="3"/>
<path d="M19 21v-4a5 5 0 0 1 10 0v4m-5 5v3"/>
</svg>
<div markdown>

## Privacy

Your board runs on your own computer.<br>
There is no password. Anyone who can reach the ports can read chats and use terminals.<br>
Keep Switchboard on a private network. Never forward its ports to the internet.

[Read about privacy and security →](privacy.md)

</div>
</div>

<div class="directory" markdown>

## Start

- [Quickstart](quickstart.md)
- [What is Switchboard?](concepts/what-is-switchboard.md)
- [Install](install.md)
- [Add your computers](machines.md)
- [The apps](apps.md)
- [Pair a computer](features/pair-a-computer.md)
- [Pair a phone](features/pair-a-phone.md)
- [Run your own relay](features/run-your-own-relay.md)

The iPhone and Android apps are in testing and unavailable to the public.

## Work with chats

- [The board](board.md)
- [Start a chat](features/start-a-chat.md)
- [Answer from the board](features/answer-from-the-board.md)
- [Resume or start fresh](features/resume-or-start-fresh.md)
- [Cold chat guard](features/cold-chat-guard.md)
- [Continue on another computer](features/continue-on-another-computer.md)
- [Chats sent by Claude](features/chats-sent-by-claude.md)
- [Tidy up](features/tidy-up.md)
- [The harbor](features/harbor.md)

## Tools

- [Terminals](terminals.md)
- [History](features/history.md)
- [Files](features/files.md)
- [Library](features/library.md)
- [Usage and budget](usage.md)
- [Notifications](features/notifications.md)

## Concepts

- [How Switchboard works](concepts/how-switchboard-works.md)
- [Chat states](concepts/chat-states.md)
- [Warm and cold](concepts/warm-and-cold.md)
- [What a chat costs](concepts/what-a-chat-costs.md)
- [Places and folders](concepts/places-and-folders.md)
- [Device keys and pairing](concepts/device-keys-and-pairing.md)
- [Connections](concepts/connections.md)

## Help and reference

- [Troubleshooting](troubleshooting.md)
- [Questions](faq.md)
- [Updates](updates.md)
- [Privacy and security](privacy.md)
- [Commands](commands.md)
- [Keyboard shortcuts](shortcuts.md)
- [Terminology](reference/glossary.md)
- [Ports, files and settings](reference.md)
- [How the pieces fit](architecture.md)

</div>
