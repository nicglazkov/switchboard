---
description: A chat can send a task to another computer, where a new chat does it and reports back. Switchboard marks those chats Sent by Claude and keeps them apart from your own.
---

# Chats sent by Claude

<p class="sb-meta">Last validated: Nov 22, 2026</p>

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
2. The new chat finishes and its report goes back to your chat, which reads it and carries on.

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

The apps don't list waiting tasks yet, so you can't cancel one there.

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
