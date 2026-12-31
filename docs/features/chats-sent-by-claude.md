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
| No activity for 7h | It says it is working, but nothing has happened for 6 hours or more. |
| Waiting for you 12m | It is paused at a prompt, or it ended with a question that is now yours to answer. |
| Message on hold | A message you sent to it is held. |
| Finished 2h ago, report read | It finished, and the chat that sent it has read the report. |
| Finished 2h ago, report unread | It finished, and nobody has read the report. |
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

Chats can start many others, so there's a limit on how many work at once. You can set your own numbers in the desktop app
under **Settings > Chats > Sub-chats**. Until you do, they are:

| Where | At a time |
|---|---|
| Started by one chat and its descendants | 100 |
| On one computer | 100 |
| On all your computers | 100 |

A number can be 1 to 1000, or **No limit**. All these chats use your plan, so many at once use it up faster and can make a
computer slow. Your budget still counts. A computer can have its own number, on its page under **Settings > Computers**. A
new number counts at once. A higher one starts what waits. A lower one stops nothing that is working, it only makes new ones
wait. You change them in an app. Chats get no tool for that, but their tools name the numbers that are set.

A chat that wants to start another chat next to it over a limit is told so and tries again later.

A task over a limit waits in line and starts by itself, in order, once a chat before it is done. The chat that sent it is
told that it waits and why. A full computer or a busy chat doesn't hold up tasks that have room somewhere else. The line is
kept if the Switchboard server restarts.

[Chats a chat starts next to it](#chats-a-chat-starts-next-to-it) count too. The chats you start yourself don't. A sent
chat that asked something in its report doesn't count while it's quiet, but one that is paused at a prompt does. If a
computer goes offline, its chats count as they were last seen, since nobody knows whether they finished.

One chat can have 100 tasks in line, and all chats together 300. You can change these numbers in the same place. Over that,
nothing is sent and the chat is told why. The chats you plan yourself have places of their own.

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

Open History and set the filter that reads **All chats** to **Started by another chat**. Select **Your chats** to hide
them. See [History](history.md).

### Send a task to a computer that's off

Ask Claude to send the task and to wait for the computer, for example "run the tests on Studio when it's back
on". The task starts by itself once that computer is online. It's kept if the Switchboard server restarts, and it
starts only once.

If the server or the connection stops right as the task starts, Switchboard asks the computer whether the task got
there. When it can't find out, it says so to the chat that sent the task and doesn't send it again.

Open **Scheduled work** on desktop to see who sent each task and why it waits.
**Change start** changes the time without rewriting the task. **Stop** affects only that task.
Under **Sent by chats**, choose **Refresh** to check a stop. **Stopping** means the computer has yet to confirm.
See [Scheduled work](../board.md#scheduled-work).

## Chats a chat starts next to it

Ask a Claude Code or Codex chat for a second opinion, or for another model, and it can start another chat with Claude
Code, Codex, Antigravity, OpenCode or GitHub Copilot. For example: "have Codex review this diff". The new chat belongs to the one that started it.
It isn't hidden like a sent task, and the apps can show it under its parent. Older apps show it as a normal chat.

- **No extra limits by default**: starting a sub-chat and writing to it never asks you first, for every agent, as long
  as the folder is one the computer shares. Each sub-chat runs without permission prompts in the widest session-only mode
  its agent offers (Claude Code `bypassPermissions`, Codex `approval=never` with `danger-full-access`, Antigravity `auto`
  mode, OpenCode allow-all policy, GitHub Copilot `allow_all`), without changing your own settings files. Deny rules you
  wrote yourself in an agent's own settings still count.
- **Sub-chats of sub-chats**: a sub-chat can start sub-chats of its own and send tasks with `run_on`. Each shows under
  its own parent. Settings count active work across the whole tree. You can choose **No limit**.
- **Folder**: it works in its parent's folder unless asked for another shared folder. In the same folder both chats can
  change the same files, so the parent is told about it.
- **Limits**: 100 chats in a tree can work at a time unless you [set another number](#how-many-work-at-a-time), with tasks
  sent via `run_on` counted in. Quiet ones don't count. Usage counts as for any chat.
- **Notifications**: sub-chats send no phone alerts, desktop notifications or badges by default, including on existing
  installs after an update. They report to their parent. A question only you can answer (such as a permission prompt)
  still shows quietly on the parent's row. Turn on **Notify me about sub-chats too** in **Settings > Notifications** to
  get alerts and badges for sub-chats as well.
- **Questions**: a question at the end of a report goes to the parent. The parent can answer even a question passed on to you.
  Only you can approve a permission prompt. A parent reply declines it and gives new instructions.
- **Upward messages and automatic reports**: any sub-chat can call `tell_parent(text)` at any time (available to Claude
  Code, Codex, Antigravity, OpenCode and GitHub Copilot via Switchboard's MCP server). When a sub-chat finishes, fails,
  stops unexpectedly or asks something, Switchboard also delivers that up to the parent chat automatically so the parent
  never has to poll `check()`. Each update arrives once even across restarts, is skipped if the parent already read it
  with `check()`, wakes a sleeping parent, reaches a working Claude Code or Codex parent during its reply (other agents get
  it when the reply ends) without stopping its subagents or commands, waits while a question is open, batches updates that
  arrive close together into one message, marks the text as from the sub-chat and not from the user, never lets a parent
  answer a permission prompt by accident, and pauses automatic wakeups if two chats loop back and forth. If Switchboard can't confirm that an update
  arrived, it never sends it again: the parent is told so, with how it began, in its next message or after a minute.
- **Follow-ups**: the parent can send a working Claude Code or Codex chat another message at any time, and other agents once they've
  reported. If a message can't go in after 15 minutes, the parent is told why, and Switchboard keeps trying for 4 hours. If it never
  arrives, the parent gets the reason and the text back. It can't write to your other chats.
- **Switched to another agent**: when you switch one of these chats, its parent reads and writes to the chat that took over,
  and is told which agent answers now. If Switchboard can't tell for sure which chat took over, nothing is sent and the
  parent is told why.

### Never ask me before using this provider

Under **Settings > Chats > Sub-chats** (and beside each provider in **Settings > Computers**, as well as on the sign-in
screens during first setup and **Add account**), each provider has its own switch: **Never ask me before using
&lt;provider&gt;** (Claude Code, Codex, Antigravity, OpenCode, GitHub Copilot, Silk Compute). All six are on by default,
including for accounts already signed in, on every computer and in every folder.

On means: sub-chats with that provider can run any command and change any file on that computer without asking. Ordinary
chats you start yourself still keep the permission mode you pick.

Turn it off for a provider to bring back confirmation prompts and parent-permission limits for that provider only. Only
you can change it, in a Switchboard app. No tool, chat, hook or project file can, and every change is logged.

A person can always write to a chat even while a question or permission prompt is open (typing answers a question, or
tells a permission prompt "no, do this instead" with your text). A parent chat can also answer any question of its
sub-chats with `tell_chat`, including passed-on questions and permission prompts (always as "no, do this instead", never
a yes). Passing a question on to you with `pass_on` is the last resort.

If macOS may ask before it opens the program on that Mac, nothing starts. The chat is told what to do there: run the program
once in Terminal and choose Open.

Ask the same chat for the same thing twice within an hour and it finds the chat that's already there.
If a repeat request loses its reply, call `check` with the ID you received. Use the original ID it returns for follow-up messages. Antigravity has to be
turned on in the settings, and on Windows it needs the Switchboard node. OpenCode and GitHub Copilot have to be turned on too, and
don't run on Windows yet.

You can turn this off with the `chat_starts` setting. Chats then can't start or write to other chats. You can still start one under a chat yourself.
It stays on that chat's account when the agent is the same, unless you pick another account.

## Troubleshooting

### A sent chat disappeared from the board

It finished, and its time on the board ran out: 10 minutes after its report was read, or a day if nobody read
it. Open History and filter by **Started by another chat** to find it.

### A sent chat is in Needs you

It is paused at a prompt, usually a permission question, or it ended with a question the sending chat couldn't
take. Double-click its card to open its terminal and answer there. See [Answer from the board](answer-from-the-board.md).

### A sent chat closed while I was reading it

Switchboard closes a finished sent chat two minutes after its report unless the chat is open in a tab, starred or
marked **Keep running**. Open the chat in a tab, select **Keep running** from its menu, or select
**Move to my chats**.
