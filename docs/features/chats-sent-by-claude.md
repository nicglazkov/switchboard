---
description: A chat can send a task to another computer, where a new chat does it and reports back. Switchboard marks those chats Sent by Claude and keeps them apart from your own.
---

# Chats sent by Claude

<p class="sb-meta">Last validated: Dec 26, 2026</p>

A Claude Code chat can send a task to another of your computers, where a new chat does the work and reports
back. Switchboard marks that new chat **Sent by Claude** and keeps it out of the columns of the board, the
app's main view of every chat. This page explains where those chats show, when one needs you, and how to stop,
keep or find one.

## How it works

Claude sends a task with Switchboard's `run_on` tool. The task names a computer, or `auto` to let Switchboard
pick one. A new background chat starts on that computer, does the task and ends with a short report.

<figure class="sb-fig" markdown="0">
--8<-- "docs/diagrams/sent-task.svg"
<figcaption>Figure 1. The task runs as a new chat on the other computer, listed under Sent by Claude. Its report
returns to the chat that asked.</figcaption>
</figure>

1. Your chat sends the task. A new chat starts on the other computer and appears under that computer's row, in
   the line **Sent by Claude**. The new chat gets only the task and sees nothing else of your chat.
2. The new chat finishes and its report goes back to your chat, which reads it and carries on. The report has the result, the
   files it changed, the checks it ran and what's left, in the new chat's own words. Switchboard doesn't check them. A
   report without those parts counts too, and your chat is told when one is missing.

The chat that sent the task shows a count in its details, such as "1 task out: 1 working".

### Where a sent chat shows

A sent chat is listed under the row of the computer it runs on, not under the chat that sent it. It doesn't sit
in a column or count in a column's number. Each row ends with one line, **Sent by Claude**, followed by how
many there are, how many are working and how many have finished. The line shows only while its computer's row
is open and the computer is online.

Click the line to open it. Each sent chat has a row with:

- Its name. Click it to open the chat's details, or double-click it to open its terminal.
- Where it stands: one of the lines in the table below.
- Who sent it, for example "from Ship the widget on Laptop". Click it to go to that chat.
- **Stop** while it runs, or **Clear** once it no longer runs.

Working chats come first, then finished ones, newest first.

| Line | What it means |
|---|---|
| Working | The chat is doing the task. |
| Stalled, nothing for 7h | It says it is working, but nothing has happened for 6 hours or more. |
| Waiting for you 12m | It is paused at a prompt, or it ended with a question that is now yours to answer. |
| Message on hold | A message you sent to it is held. |
| Done 2h ago, report read | It finished, and the chat that sent it has read the report. |
| Done 2h ago, report not read yet | It finished, and nobody has read the report. |
| Ended without a report, 2h ago | It failed, or it was stopped before it finished. |

If the other computer is offline or its list doesn't show the chat, the task still counts as working. It fails
only when that computer says it doesn't have the chat anymore, or when Switchboard restarted before the task
reached the computer.

If Switchboard restarts while a task is on its way, it asks the computer whether the task arrived. If it did, the task
goes on. If nobody can say, for example because the computer is offline or runs an older Switchboard, the task fails
with a note that it may have started, and Claude is told to ask you before it sends the task again.

Sometimes a computer is too busy to say whether the new chat started. The task then waits for the chat to show up in
that computer's list, and goes on from there. It fails when the computer has answered for 2 minutes without
the chat. The chat may still have run, so Claude is told to ask you before it sends the task again.

### How many work at a time

Chats can start many others, so there's a limit on how many work at once:

| Where | At a time |
|---|---|
| Started by one chat | 5 |
| On one computer | 5 |
| On all your computers | 12 |

A task over a limit waits in line and starts by itself, in order, once a chat before it is done. The chat that sent it is
told that it waits and why. A full computer or a busy chat doesn't hold up tasks that have room somewhere else. The line is
kept if the Switchboard server restarts.

[Chats a chat starts next to it](#chats-a-chat-starts-next-to-it) count too. The chats you start yourself don't. A sent
chat that asked something in its report doesn't count while it's quiet, but one that is paused at a prompt does. If a
computer goes offline, its chats count as they were last seen, since nobody knows whether they finished.

One chat can have 20 tasks in line, and all chats together 80, so there's always room for the chats you plan yourself. Over
that, nothing is sent and the chat is told why.

Switchboard keeps every task until it's over, and its report for a week after that. If you remove a computer from
Switchboard, its open tasks end an hour later with a note that nobody knows how they went.

### What the sending chat can do with its tasks

A chat can list the tasks it sent, write to one that has reported, and stop one, also one in line. It can't see or stop
what another chat sent. When you moved a sent chat to your own chats, the sender can't write to it or stop it anymore.

If the sent chat may do more than its sender, you're asked before a message goes out. A stop counts only once the
computer says that the chat has ended. If the computer is offline, the task stays open and Switchboard stops it when the
computer is back.

### When a sent chat needs you

A sent chat reports to the chat that sent it. If it ends with a question, it isn't done: it stays open, and the
question goes to the sending chat first. The sent chat moves to **Needs you** when:

- It is paused at a prompt in the middle of its work, such as a permission question.
- It ended with a question, and the sending chat passed the question on to you.
- It ended with a question, and the sending chat is closed, its computer is offline, or it sat idle for 5 minutes
  without reading the question.
- A message you sent to it is held.

In **Needs you** its card carries the **Sent by Claude** mark and the line that says who sent it. The top line
and the notification say that a task Claude sent is waiting.

### How a sent chat leaves

Two minutes after the report, Switchboard closes the chat's process. It never does this to a chat that ended with
a question, or to one whose report it couldn't read yet. It keeps trying to read it, and the task isn't done until
then. A finished chat moves to History 10 minutes after its report is read, or after a day if nobody read it. The report is kept, and the chat wakes up
when you open it. Your next message to it re-reads the whole chat. See
[Resume or start fresh](resume-or-start-fresh.md).

Switchboard leaves a finished chat's process running when:

- The chat is open in a terminal or a tab.
- Switchboard can't tell right now whether it's open. It looks again until it can.
- You marked it **Keep running** or starred it.
- It has a scheduled task, or is about to wake up on its own.
- You moved it to your own chats.
- It is working again, or was used after it reported.
- It is waiting at a prompt, or a message to it is held.

## Use chats sent by Claude

Before a chat can send a task, you need to:

- Have another computer on the board, and have it online. See [Add your computers](../machines.md).
- Allow the request when Claude Code asks. Sending a task starts work on another computer, so Claude Code
  asks for permission first unless your permission settings already allow it.

### Open the Sent by Claude line

Click **Sent by Claude** under a computer's row. The line opens into one row for each sent chat. Click it again
to fold it.

### Stop or clear a sent chat

Click **Stop** on a running chat's row, then click **Confirm stop**.

Click **Clear** on the row of a chat that is no longer running to take it off the board right away. A chat
that is open in a terminal on its own computer has neither button, because Switchboard didn't start it and
won't end it.

### Move a sent chat to your own chats

Right-click the sent chat, or open its details, and select **Move to my chats**. From then on it sits in the
columns and counts like any of your chats, and Switchboard doesn't close it two minutes after a report.

### Find a sent chat in History

Open History and set the filter that reads **All chats** to **Sent by Claude**. Select **Your chats** to hide
them. See [History](history.md).

### Send a task to a computer that's off

Ask Claude to send the task and to wait for the computer, for example "run the tests on Studio when it's back
on". The task starts by itself once that computer is online. It's kept if the Switchboard server restarts, and it
starts only once.

If the server or the connection stops right as the task starts, Switchboard asks the computer whether the task got
there. When it can't find out, it says so to the chat that sent the task and doesn't send it again.

The desktop app lists waiting tasks. See [Work that starts later](../board.md#work-that-starts-later). The phone apps
and the web app don't yet.

## Chats a chat starts next to it

Ask a Claude Code or Codex chat for a second opinion, or for another model, and it can start another chat with Claude
Code, Codex, Antigravity, OpenCode or GitHub Copilot. For example: "have Codex review this diff". The new chat belongs to the one that started it.
It isn't hidden like a sent task, and the apps can show it under its parent. Older apps show it as a normal chat.

- **Permissions**: it gets no more than its parent has at that moment. An OpenCode or GitHub Copilot chat always asks. An OpenCode chat
  doesn't start where your own OpenCode settings allow things without a question, nor a GitHub Copilot chat where you have hooks or plugins for it. An Antigravity chat asks before it changes files or runs commands. From
  0.9.31 on, Switchboard makes sure of that before each message, even if you picked Auto in Antigravity. From 0.9.32 on, you're
  asked before the chat starts if your own Antigravity settings could let it act without a question: a rule that allows something,
  **Tool Permission** on anything but Request Review or Strict, a hook or a plugin, or a file Switchboard can't make sense of. Your answer
  counts until those settings change. Then nothing more is sent to that chat until you say yes again. If a file or folder can't be opened at all, the chat doesn't start and says which one. A chat you start yourself
  follows your settings, and Switchboard never changes them. A Codex chat started
  from a chat that accepts edits can only read until you allow more, because Codex can't allow edits and still ask about commands.
- **Reading**: Codex can read any file you can read on that computer without asking. Claude asks before it reads outside its
  folder. A Codex chat started from Claude can do the same, and you get no extra question about it.
- **Rules**: Codex, Antigravity, OpenCode and GitHub Copilot don't follow Claude Code's settings, so they don't keep to its deny rules, ask rules or
  hooks. If the parent has any, or was started with blocked tools, you're asked first. The question in **Needs you** lists
  the rules, and you pick **Start it anyway** or **Don't start**. Your answer counts for that chat and that agent until the
  rules change. You're asked too when Switchboard can't read the rules.
  You answer in the Switchboard app on a computer. The phone apps and older versions show the chat in **Needs you** with a
  line that says so, and a reply you type there goes to the chat and doesn't answer the question.
- **Folder**: it works in its parent's folder unless you ask for another. You're asked first when that one isn't inside the
  parent's, or is on another computer. In the same folder both chats can change the same files, so the parent is told about it.
- **Limits**: 5 of a chat's own chats can work at a time, with the tasks it sent counted in, and they can't start their own. Quiet ones don't count. Usage
  counts as for any chat.
- **Questions**: a question goes to **Needs you** with the parent's name. The parent can answer one at the end of a report.
  Only you can answer a permission prompt, or a question that was put to you.
- **Follow-ups**: the parent can send it another message once it has reported. If the parent may do less by then, the
  message waits until you allow it. It can't write to your other chats.
- **Switched to another agent**: when you switch one of these chats, its parent reads and writes to the chat that took over,
  and is told which agent answers now. In an Antigravity, OpenCode or GitHub Copilot chat that you switched to, your own
  settings count, so you're asked about each message from the parent. If Switchboard can't tell for sure which chat took over,
  nothing is sent and the parent is told why.

If macOS may ask before it opens the program on that Mac, nothing starts. The chat is told what to do there: run the program
once in Terminal and choose Open.

Ask the same chat for the same thing twice within an hour and it finds the chat that's already there. Antigravity has to be
turned on in the settings, and on Windows it needs the Switchboard node. OpenCode and GitHub Copilot have to be turned on too, and
don't run on Windows yet. Chats with these three can't start other chats.

You can turn this off with the `chat_starts` setting. Chats then can't start or write to other chats. You can still start one under a chat yourself.
It stays on that chat's account when the agent is the same, unless you pick another account.

## Troubleshooting

### A sent chat disappeared from the board

It finished, and its time on the board ran out: 10 minutes after its report was read, or a day if nobody read
it. Open History and filter by **Sent by Claude** to find it.

### A sent chat is in Needs you

It is paused at a prompt, usually a permission question, or it ended with a question the sending chat couldn't
take. Double-click its card to open its terminal and answer there. See [Answer from the board](answer-from-the-board.md).

### A sent chat closed while I was reading it

Switchboard closes a finished sent chat two minutes after its report unless the chat is open in a tab, starred or
marked **Keep running**. Open the chat in a tab, select **Keep running** from its menu, or select
**Move to my chats**.
