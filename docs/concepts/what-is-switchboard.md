---
description: Switchboard puts the Claude Code chats from all your computers on one board, shows which need you, and lets you answer, open and start them from any of your devices.
---

# What is Switchboard?

<p class="sb-meta">Last validated: Nov 22, 2026</p>

This page explains what Switchboard does and how it is put together, for someone deciding whether to install it.

Switchboard is one board for the Claude Code chats on all your computers. It shows every chat, sorted by what it
needs from you, and lets you answer a question, open a terminal or start a new chat on any of them.

Claude Code runs in a terminal, on one computer. Once you have a few chats running on a desktop, a laptop and a
computer in the closet, the chat that is waiting for you is rarely on the computer in front of you.

Switchboard doesn't replace Claude Code or change how your chats run. It reads what Claude Code already reports
on each computer and gathers it in one place.

## Technical details

Without Switchboard, each chat is visible only in its own terminal.

<figure class="sb-fig" markdown="0">
--8<-- "docs/diagrams/without-switchboard.svg"
<figcaption>Figure 1(a). Each computer knows only about its own chats. A question asked on a computer you are not
sitting at waits until you happen to check.</figcaption>
</figure>

With Switchboard, a small helper program on each computer reports the state of its chats to one of your
computers, called the home computer. The home computer keeps the board, and any of your devices can open it.

<figure class="sb-fig" markdown="0">
--8<-- "docs/diagrams/with-switchboard.svg"
<figcaption>Figure 1(b). Every computer reports to one board. The chat that needs you comes first, whichever
computer it runs on.</figcaption>
</figure>

The chats stay where they are. A chat on the closet PC still runs on the closet PC, with that computer's files
and tools. The board carries only the chat's state and your answers.

See [How the pieces fit](../architecture.md).

## What it does

### It shows what needs you

The board sorts chats into columns: <span class="sb-pill need">Needs you</span>,
<span class="sb-pill run">Working</span>, <span class="sb-pill warm">Warm now</span> and
<span class="sb-pill cold">Gone cold</span>. A chat that asks a question moves to **Needs you** within seconds,
and you can answer it from its card.

See [The board](../board.md).

### It shows what a chat costs before you go back to it

Claude keeps a recent chat ready for a few minutes. After that the chat goes cold, and the next message makes
Claude read the whole chat again, which uses more of your plan. Switchboard shows how long each chat stays warm
and what a reply would cost once it is cold. For a large cold chat it offers **Start fresh**, which continues
the work in a new chat from a summary.

See [Chats and what they cost](../chats.md).

### It works across your computers

- Start a chat on any computer. Pick the computer and the folder, or let Switchboard pick the computer.
- Open a chat's own terminal in a tab, even when its computer is in another room.
- Continue a chat on a different computer when you change desks.
- Search the history and browse the folders of every computer.
- Watch your plan's 5-hour and weekly limits, and set a daily budget.

With a single computer, the board still sorts your chats and warns you before an expensive reply.

### It runs on your own computers

There is no account to create, and your chats and files are not stored anywhere else.

See [Privacy and security](../privacy.md).

## Get started

To set up Switchboard, see [Install Switchboard](../install.md). It takes about ten minutes.
