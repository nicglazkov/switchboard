---
description: Start chats on any computer, and know what going back to a chat will cost before you do. Warm and cold, Resume, Start fresh, the guard and Continue.
---

# Chats and what they cost

<p class="sb-meta">Last validated: Nov 22, 2026</p>

A chat is one Claude Code conversation running on one of your computers. This page is an overview of what
Switchboard lets you do with chats: start one on any computer, see what your next message would cost, and take
a cheaper way back into a long chat that has sat unused. Each section links to the page with the details.

## Warm and cold

Claude keeps a ready copy of a recent chat, called the cache, for 5 minutes or 1 hour after each reply.

- A warm chat still has its cache. Your next message reads the chat from it, at about a tenth of the price.
- A cold chat's cache has run out. Your next message makes Claude read most of the chat again in full.

On [the board](board.md), the app's main view of every chat, a warm chat sits in
<span class="sb-pill warm">Warm now</span> and counts down. A cold chat of 150k tokens or more moves to
<span class="sb-pill cold">Gone cold</span>.

How much going cold matters depends on the size of the chat:

| Size of the chat | Going back to it cold |
|---|---|
| Under 80k tokens | Cheap anyway. Resume it. |
| 80k to 150k | Reads it all again. Start fresh is cheaper if you don't need the whole history. |
| 150k or more | Reads it all again at full price. The guard holds your message first. |

See [Warm and cold](concepts/warm-and-cold.md) and [What a chat costs](concepts/what-a-chat-costs.md).

## Resume or start fresh

There are two ways back into a quiet chat. **Resume** reopens it as it is. **Start fresh** writes a summary of
500 to 900 words and carries on in a new chat from that summary. A chat's details show what each would cost
and mark one as **Suggested**.

Start fresh pays off from about 80k tokens, where it makes a single cold message much cheaper.

See [Resume or start fresh](features/resume-or-start-fresh.md).

## The guard for big cold chats

When you type a message into a cold chat of 150k tokens or more, Switchboard holds it before it is sent. You
see what it would cost and choose **Send anyway** or **Start fresh**. Prompts that nobody typed, such as
scheduled ones, are never held.

See [The cold chat guard](features/cold-chat-guard.md).

## Start a new chat

Press ++n++ on the board to open **New chat**. Pick a computer, or **Auto** to let Switchboard pick, then the
folder and what the chat should work on.

**Auto** picks a computer with the tools your message asks for, then one with a connected phone, then one that
has the repository you name, then the one with the most free memory.

See [Start a chat](features/start-a-chat.md#how-it-works).

## Switch models, or start a sub-chat

The button at the top right of a chat shows the model it runs on. Click it, or press ++ctrl+shift+m++
(++cmd+shift+m++ on a Mac), and choose one of three things:

- **Keep going** leaves everything as it is.
- **Pick another model.** With a model from the same provider, on the same account, the chat keeps going with
  everything in it. With another provider or another account, a new chat gets the full transcript to read and a
  short note. You see the note first, you can change it, and you can say what to do next. The page also lists what
  carries over and what doesn't. The old chat stays in History.
- **Start a sub-chat** starts a second chat that works for this one. It shows under this chat on the board. It
  runs on this chat's account, unless you pick another. With another provider it's that provider's default account.
  A chat that has sub-chats also shows a line that opens [the list of them](board.md#sub-chats).

If you have more than one account with a provider, you pick which one to use. An account whose plan is used up says
so, and when it's back. While Claude is still replying, a switch waits until the reply is done. **Stop the reply
and switch now** doesn't wait.

What you type there stays when you go back or close the panel, and it's there when you open it again.

Point at a model, or move to it with the arrow keys, to see what it's good and bad at.

## Continue on another computer

**Continue on another computer** writes a summary of a chat on the computer where it runs and starts a new chat
from it on a different computer, with the same model, effort and permissions.

See [Continue on another computer](features/continue-on-another-computer.md).

## Change a chat's flags

**Flags** shows what a chat runs with and lets you change it. You'll find it on a card, in the chat's details
and on its terminal's bar.

| Flag | What changing it does |
|---|---|
| The model, the effort, turning plan mode on, extra folders | Typed into the chat. Nothing restarts. |
| Permissions, Claude in Chrome, computer use and other flags | Read when Claude Code starts, so the chat relaunches and carries on with its history. |
| A worktree | Can't change. It is set when a chat starts. |

A relaunch can wait until Claude finishes. If you change something else in the meantime, the chat still relaunches
once, with your latest choices. It goes on waiting if Switchboard restarts.

## Names

A new chat is named from the first few words of its first message. With **Name new chats** turned on in
Settings, Claude names it from that message. **Rename chat** changes the name everywhere at once, including in
Claude Code's own `/resume` list.

See [Terminals](terminals.md#rename-a-chat).
