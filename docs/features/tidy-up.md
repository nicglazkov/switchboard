---
description: Switchboard puts idle Claude Code chats to sleep, asks about the ones it isn't sure of, and leaves alone any chat that is working, waiting on you, starred or kept running.
---

# Tidy up

<p class="sb-meta">Last validated: Dec 1, 2026</p>

A Claude Code chat that sits open doing nothing still holds memory on its computer. This page explains how
Switchboard puts idle chats to sleep, which chats it asks you about, which it never touches, and how to change
the wait.

A sleeping chat keeps its whole history and wakes up when you open it or reply to it. Switchboard only puts a
chat to sleep once a reply to it would have to read the whole chat again anyway, so waking it costs what
replying would have cost.

## How it works

Switchboard tidies up in two ways. One is automatic, and the other waits for you.

### Put to sleep automatically

Switchboard puts a chat to sleep automatically when all of these are true:

- It runs in the background, not in a terminal that someone has open.
- It finished its reply.
- Its cache went cold, so a reply to it would read the whole chat again anyway. See
  [Warm and cold](../concepts/warm-and-cold.md).
- It has stayed that way for the wait you set. The default is 30 minutes after the cache went cold.

A chat that was replaced by a newer chat, or archived in the Claude app, waits just as long.

Four more kinds are handled automatically. Each needs version 0.9.6 or later on the chat's computer.

| Kind | What happens |
|---|---|
| A chat that asked you something | It waits as long as a finished chat. Its computer saves the question first. The sleeping chat stays in **Needs you**, with its question, until it is a day old. When you answer, the chat wakes up and Claude is told what it had asked. |
| A chat that says it is working | It is put to sleep after a day in which nothing was written in it or under it and none of its processes used the processor. If a command runs anywhere under the chat, or the processor use can't be read, the chat is left alone. When it wakes up, Claude is told that its work was cut off. |
| A chat held only by a leftover command | See below. |
| A leftover process that Claude started | A helper process that no chat owns, 6 hours old or more. Only a process that is certainly Claude's own counts: a background helper of Claude Code, or a run that Switchboard started itself. It is left alone while it uses the processor. |

A leftover command is a command, such as a dev server, that a chat started and never ended. Claude Code reports
such a chat as busy for as long as the command runs, even though Claude finished its reply long ago. After the
wait you set (one day by default), the chat's computer checks whether the command is in use:

- If the command wrote any output during the wait, it is in use.
- Otherwise a small model takes a look. See
  [Check before putting a chat to sleep](#check-before-putting-a-chat-to-sleep).
- If the command isn't in use, the chat is put to sleep and the command is ended.
- If it is in use, or the check can't tell, the chat is left alone and the model isn't asked again for a day.

Before it puts anything to sleep, the home computer (the one of your computers that runs Switchboard itself
and keeps the board) checks the chat, asks the chat's own computer for a fresh report, and checks again. The
chat's own computer then makes the final call: it only goes ahead if nothing would be cut off at that moment.

Switchboard closes at most two chats a minute, so a long backlog takes a while to clear.

A finished chat that Claude started from another chat goes sooner, two minutes after its report. See
[Chats sent by Claude](chats-sent-by-claude.md).

### Asked about

For other chats, a strip under the board's top line says how many chats are open but not in use, and how much
memory they hold. Nothing on the strip stops until you click **Stop**. The strip leaves out any chat that
**Put idle chats to sleep** will put to sleep automatically. It lists:

| On the strip | What it is |
|---|---|
| Idle chats | Background chats that have done nothing for 3 days. |
| Stuck chats | Chats that say they are working, with nothing happening for 12 hours. |
| Replaced chats | Chats that a newer chat took over from, an hour or more ago. |
| Archived chats | Chats you archived in the Claude app, an hour or more ago. |
| Chats held by a leftover command | The row says how long the command has been running. |
| Claude started outside Switchboard | A Claude session that someone started in a terminal that is now gone, or that a script or a scheduler started, 6 hours old or more. The row shows its command. It is never stopped without your click. Any Claude process that Switchboard can't prove is Claude's own is listed here. |
| Leftover Claude helpers | Processes that Claude started and no chat owns. Switchboard cleans these up automatically, so the strip lists them only when **Show sessions started by Claude** is on, or when **Put idle chats to sleep** is set to **Never**. |

### Check before putting a chat to sleep

Two decisions need a look at what a chat is doing. A small model on the chat's own computer takes that look,
on your Claude plan, at most once a day for each chat.

Is a leftover command in use?
:   The model reads the command lines under the chat, how much processor they use, whether they listen on a
    port, and the last lines of their output. Its answer holds only for the commands it looked at. If other
    commands run under the chat later that day, the chat is left alone.

Does a chat with a scheduled task need you?
:   Switchboard never puts a chat with a scheduled task to sleep, because the task lives only in the running
    chat. Once the chat has been quiet for a day, the model reads what the task did. If you need to do or know
    something, the chat's card says so and you get one notification. If the tasks look finished, the card says
    that too, and you decide whether to stop the chat. The model's answer never stops a chat with a scheduled
    task. This look happens even when **Put idle chats to sleep** is set to **Never**.

You turn the look on or off with the **Check before putting a chat to sleep** setting. When it is off, nothing
is sent to Claude, and a chat with a leftover command or a scheduled task is left running.

### What is never put to sleep

Switchboard never puts a chat to sleep, or offers to stop it, when:

- It is working, and something happened in it within the last day.
- A message you sent to it is held.
- You starred it or marked it **Keep running**.
- A terminal is attached to it: the terminal tab in front in an app, or a terminal on its own computer. A
  tab that is only open in the tab row doesn't keep a chat up.
- It has a scheduled task.

A chat that is waiting for your answer is never offered on the strip. Switchboard only puts it to sleep as
described above, with its question kept.

Switchboard also never puts a chat to sleep automatically when:

- It runs a subagent or a background command that is in use, or holds a result it hasn't delivered. Subagents that
  other subagents or a workflow started count too, also in the middle of a long command.
- It set a timer to wake itself and the timer hasn't run out.
- Another chat is waiting for its report.
- It woke up or restarted within the wait.
- Its computer is offline or can't say what is running. Switchboard doesn't close a chat on a guess.

A Claude session that someone started outside Switchboard is only ever offered on the strip. Switchboard never
ends it automatically.

## Use tidy up

The chat's computer has to be online. A chat on an offline computer can't be stopped or woken up.

### Review the chats that are not in use

1. Click **Review** on the strip that says "N chats are open but not in use."
2. Read each row. It names the chat, its computer and the reason, such as "Idle 4 days".
3. Click **Stop** on a row, then **Confirm stop**. The confirmation counts down for three seconds and then
   goes back to **Stop**. Press ++esc++ to cancel sooner.
4. Click **Keep** on a row to mark that chat **Keep running**.
5. Click **Stop all 3** (the button names how many) to stop every listed chat with one confirmation, or
   **Not now** to put the list away.

**Not now** puts the strip away for four hours, or until a new chat joins the list. Chats that are still not
in use after that show up on it again.

### Protect a chat

To keep one chat running, right-click its card and select **Keep running**. The menu then reads
**Kept running**. Select it again to let Switchboard put the chat to sleep when it is idle. **Keep running**
is offered only on a running background chat.

To star a chat, open its details and click the star beside its name, or right-click its terminal tab and select
**Star tab**. A starred chat is never put to sleep, its tab sits at the left of the tab row, and the tab is
there again when you next open the app.

### Stop or dismiss a chat yourself

Right-click a card and select one of:

| Action | What it does |
|---|---|
| **Stop** | Ends a running background chat. It wakes up when you open it. |
| **Dismiss** | Hides the chat from the board until it is used again. On a running background chat it stops the chat first, and the chat stays on the board if it can't be stopped. On a chat that is open in a terminal on its own computer it only hides the chat, and the terminal stays open. |

### Wake a chat up

A sleeping chat stays in the **Quiet** column and looks like any other quiet chat. Open it or reply to it, and
Switchboard wakes it up first. Waking a chat costs nothing until you send a message. For what that message
costs, see [Resume or start fresh](resume-or-start-fresh.md).

## Change the wait or turn it off

To change how long Switchboard leaves a finished chat alone before putting it to sleep:

1. Open **Settings**.
2. Select **Chats**.
3. Under **Put idle chats to sleep**, select **30 minutes**, **2 hours**, **6 hours** or **1 day**. The wait counts from
   when the chat's cache went cold.

Select **Never** to turn it off. The setting is kept on the home computer, so it applies to every computer.
See [Settings](../settings.md).

The wait for a chat that only a leftover command keeps up is a setting of its own,
**Put chats with a leftover command to sleep**: **6 hours**, **1 day**, **3 days**, **1 week** or **Never**. The
default is **1 day**.

## Limitations

- Switchboard never closes a chat that is open in a terminal on its own computer. Close it in that terminal.
- The shortest wait is 30 minutes after the cache went cold. A warm chat is cheap to reply to, and closing it
  would throw that away.
- A sleeping chat isn't reachable from the Claude phone app. Open it in Switchboard first.

## Troubleshooting

### A chat I wanted was put to sleep

Open it from the **Quiet** column, and it wakes up. Then mark it **Keep running** or star it so that
Switchboard leaves it alone from now on.

### An idle chat is never put to sleep

Check each of these in turn:

1. Open **Settings**, select **Chats** and check that **Put idle chats to sleep** isn't set to **Never**.
2. Check that the chat isn't starred or marked **Keep running**, and that no terminal is attached to it.
3. Check that the chat's computer is online. An offline computer's chats are left alone.
4. Check that the chat's computer runs version 0.9.6 or later. An older version never closes a chat that
   asked something, says it is working, or runs a leftover command.

If a chat still runs a background command, Switchboard leaves it alone until the command has run for the wait
you set, and then checks once a day whether it is in use. A chat with a scheduled task is never put to sleep.
A chat that is still watching a page for comments is left for three days after its last message, because
closing it ends the watch.

### No chats are suggested for a while

When Switchboard hasn't been able to check which chats are open for five minutes, it stops suggesting chats to
stop, because one of them could be open. The suggestions return once it can check again.

### The strip keeps coming back

The strip returns while any listed chat is still open and not in use. Stop the chats, or click **Keep** on the
ones you want.
