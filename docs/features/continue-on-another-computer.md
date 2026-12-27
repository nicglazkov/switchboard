---
description: Continue a chat on a different computer. Choose between sending a summary or sending the whole chat (moving the chat file itself when both computers run the same agent).
---

# Continue on another computer

<p class="sb-meta">Last validated: Dec 27, 2026</p>

This page shows how to move a chat's work from one of your computers to another, for example to
one with different tools or one that stays on. Before anything starts, Switchboard lets you choose between
**Send a summary** and **Send the whole chat**, showing what each option brings along and about how much of
the new model's context it fills.

## Send a summary vs. Send the whole chat

When you move a chat to another computer (or hand it over to another agent), Switchboard measures the chat and
marks one choice as **Recommended** based on how much of the target model's context the chat would fill:

- **Send a summary**: writes a short note with the goal, decisions, and current state, and starts a new chat
  from it. Recommended for longer chats (over 40% of the target model's context) or when the whole chat cannot
  move.
- **Send the whole chat**:
  - **Claude Code -> Claude Code** and **Codex -> Codex** across two computers: moves the chat's own `.jsonl`
    session file (rewriting the working folder path and assigning a fresh session id) and resumes it so it goes
    on as the same conversation.
  - **Antigravity, OpenCode, GitHub Copilot**, or **switching to another agent**: sends the full sanitized text
    of the conversation in the format the target agent reads best (inline when it fits the agent's prompt cap,
    otherwise via a private `0600` file the new agent is instructed to read in full).
  - If the whole chat cannot move (too long for the target model's context, unreadable, a computer is offline,
    or either computer runs an older Switchboard helper), the choice stays visible and explains why.

## How it works

1. Switchboard checks the chat on its current computer and previews both choices.
2. While the move runs, live steps show what is happening now (writing a summary or reading and copying the
   chat, then starting on the destination computer).
3. Once the new chat is running, the old chat is marked **Continued on** with the other computer's name, and
   Switchboard reports what came along and what stayed behind (such as uncommitted git files).
4. If anything fails halfway, the old chat is left untouched and usable, and Switchboard says so. Retries after
   a lost answer are deduplicated so a second chat is never started.

The new chat starts in the other computer's Claude folder, the folder Switchboard keeps chats in by default.
When a chat moves itself with `continue_on`, it starts in the folder of the same name on the other computer if
that computer has it.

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

### Choose the computer and mode

Choose a computer from the list, then pick **Send a summary** or **Send the whole chat**.

If the chat is still replying, Switchboard asks whether to move the chat when it finishes, or now, which
stops the reply.

A chat that waits to move makes one new chat, however often you ask. Choose another computer while it waits, and
it goes there instead. If Switchboard restarts meanwhile, the chat goes on waiting.

### Open the new chat

Once ready, the new chat appears on the board under the other computer, with a completion note saying what came
along and what stayed behind. The old chat says **Continued on** and the computer's name.

## Let a chat move itself

You can also ask a chat to continue on another computer through the `continue_on` tool, choosing either
`mode: "summary"` or `mode: "whole"`:

```text
Continue this on example-mac and send the whole chat.
```

Replace `example-mac` with your computer's name.

## Limitations

- Project files don't move. Uncommitted changes on the first computer stay there, so commit or copy them first.
- A worktree doesn't come along. It is set when a chat starts and belongs to one computer.
- Native `.jsonl` file moves work for Claude Code -> Claude Code and Codex -> Codex (up to 20 MB); Antigravity,
  OpenCode, and GitHub Copilot keep their own local session stores, so moving the whole chat sends the full
  conversation text instead.
- Both computers have to be online until the new chat has started.
