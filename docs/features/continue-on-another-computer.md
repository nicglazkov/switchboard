---
description: Continue a chat on a different computer. Switchboard writes a summary where the chat is and starts a new chat from it on the computer you pick.
---

# Continue on another computer

<p class="sb-meta">Last validated: Nov 22, 2026</p>

This page shows how to move a Claude Code chat's work from one of your computers to another, for example to
one with different tools or one that stays on. Switchboard writes a summary of the chat on the computer it
runs on, then starts a new chat from that summary on the computer you pick.

## How it works

Continue is [Start fresh](resume-or-start-fresh.md) with a different destination:

1. Switchboard asks the chat's computer to write a summary of the chat.
2. It sends the summary to the other computer and starts a new chat there with it.
3. The old chat is marked **Continued on** with the other computer's name, and moves to **Replaced**.

Only the summary is sent. If the chat took over from other chats, the summary also names those, with the goal and
the decisions of the first one. The chat's history and your files stay on the first computer, because each chat
works with the files of the computer it runs on.

The new chat starts in the other computer's Claude folder, the folder Switchboard keeps chats in by default.
When Claude moves a chat itself, as described below, it starts in the folder of the same name on the other
computer if that computer has it.

What comes along with the chat:

| Setting | In the new chat |
|---|---|
| Model and effort | The same as the old chat. |
| Permission mode, agent and extra instructions | The same, when the other computer's Claude Code takes them. |
| Claude in Chrome | On, if the old chat had it. |
| Extra folders | Each one that also exists on the other computer. |
| Tools from your library | Installed on the other computer first if it lacks them. |

A setting the other computer can't take is left out, and the move goes ahead without it.

## Continue a chat on another computer

Before you can continue a chat on another computer, you need:

- At least two computers on your board, both online. See [Add your computers](../machines.md).
- The project's files on the other computer, if the work needs them.

### Select the chat

Select the chat on [the board](../board.md), the app's main view of every chat, and press ++c++, or open the
chat's menu and choose **Continue on another computer**. With no other computer online, the action is greyed out.

### Choose the computer

Choose a computer from the list. The chat's menu also lists each one directly, as **Continue on** followed by
the computer's name.

If Claude is still replying, Switchboard asks whether to move the chat when Claude finishes, or now, which
stops the reply.

A chat that waits to move makes one new chat, however often you ask. Choose another computer while it waits, and
it goes there instead. If Switchboard restarts meanwhile, the chat goes on waiting.

### Open the new chat

Writing the summary takes about a minute. The new chat then appears on the board under the other computer. The
old chat says **Continued on** and the computer's name.

## Let Claude move the chat

You can also ask Claude, in the chat, to continue on another computer. Every chat on a computer that runs
Switchboard has a tool for it. Name the computer as the board shows it:

```text
Continue this on example-mac.
```

Replace `example-mac` with your computer's name.

## Limitations

- Files don't move. Uncommitted changes on the first computer aren't on the second, so push or copy them
  first.
- The new chat starts from a summary and doesn't have the old chat's full history. See
  [Resume or start fresh](resume-or-start-fresh.md).
- A worktree doesn't come along. It is set when a chat starts and belongs to one computer.
- Both computers have to be online until the new chat has started.
