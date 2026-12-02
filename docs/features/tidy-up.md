---
description: Switchboard stops idle Claude Code chats to free memory, asks about the ones it isn't sure of, and never stops a chat that is working, waiting on you, starred or kept running.
---

# Tidy up

<p class="sb-meta">Last validated: Dec 1, 2026</p>

Tidy up lets you free the memory that idle chats hold. Switchboard stops the chats that cost nothing to stop,
asks you about the rest, and leaves alone any chat that you starred, marked **Keep running**, or that still
has something to do. A chat that was waiting on you keeps its question while it is stopped.

## Why it matters

A chat that sits open and does nothing still holds memory on its computer. A few of them are harmless. A week
of them can slow a computer down, and it is hard to tell from a list of processes which ones are safe to end.

## Benefits

- **Memory comes back by itself**: a chat that finished its reply is stopped 30 minutes after its cache goes cold.
- **Chats come back by themselves**: open a stopped chat or reply to it, and it starts again where it was.
- **Nothing is lost**: a stopped chat keeps its whole history, and **Resume** brings it back where it was.
- **No extra cost**: a chat is stopped by itself only once a reply to it would have to read the whole chat
  again anyway, so resuming it costs what replying would have cost.
- **You have the last word**: a star or **Keep running** protects a chat for as long as you want.

## Use cases

- **A computer that stays on**: chats from last week don't pile up on the computer in the closet.
- **A long-running helper**: a chat that runs a server stays up because you marked it **Keep running**.
- **A chat that looks stuck**: a chat that has said "working" for half a day shows up for review, with
  **Stop** beside it. After a full day of nothing it is stopped by itself.
- **A question you never answered**: the chat is stopped, its card still shows the question, and your answer
  brings it back.
- **A forgotten dev server**: a chat that only a leftover command keeps up is stopped after a day, once a
  check finds that the command isn't in use.
- **A clean board**: you dismiss the chats you are done with, and they stay hidden until they are used again.

## How it works

Switchboard tidies up in two ways. One happens by itself, and one waits for you.

### Stopped by itself

A chat is stopped by itself when all of these are true:

- It runs in the background, not in a terminal that someone has open.
- It finished its reply.
- Its cache went cold, so a reply to it would read the whole chat again anyway. Refer to
  [Warm and cold](../concepts/warm-and-cold.md).
- It has stayed that way for the wait you set. The default is 30 minutes after the cache went cold.

A chat that was replaced by a newer chat, or archived in the Claude app, waits just as long.

Four more kinds are stopped by themselves. Each needs version 0.9.6 or later on the chat's computer.

- **A chat that asked you something**: it waits as long as a finished chat. Its computer saves the question
  first. The stopped chat stays in **Needs you** with its question. When you answer, the chat comes back and
  Claude is told what it had asked.
- **A chat that says it is working**: it is stopped after a day in which nothing was written in it or under it
  and none of its processes used the processor. If a command runs anywhere under the chat, or the processor
  use can't be read, the chat is left. When it comes back, Claude is told that its work was cut off.
- **A chat held only by a leftover command**: a command such as a dev server that the chat started and never
  ended. Claude Code reports such a chat as busy for as long as the command runs, even though Claude finished
  its reply long ago. After the wait you set (one day by default), the chat's computer checks whether the
  command is in use. If the command wrote any output during the wait, it is in use. Otherwise a small model
  looks. If the command isn't in use, the chat and the command are stopped. If it is, or the check can't tell,
  the chat is left and the model isn't asked again for a day. Refer to
  [Check before stopping](#check-before-stopping).
- **A leftover process that Claude started**: a helper process that no chat owns, 6 hours old or more. Only a
  process that is certainly Claude's own counts: a background helper of Claude Code, or a run that Switchboard
  started itself. It is left while it uses the processor.

Before anything is stopped, the home computer (the one computer that keeps the board) checks the chat, asks
the chat's own computer for a fresh report, and checks again. The chat's own computer then has the last word:
it stops the chat only if nothing would be cut off at that moment.

A finished chat that Claude started from another chat is stopped sooner, two minutes after its report. For more
information, refer to [Chats sent by Claude](chats-sent-by-claude.md).

### Asked about

For other chats, a strip under the top line says how many chats are open but not in use, and how much memory
they hold. Nothing on the strip stops until you click **Stop**. The strip lists:

- **Idle chats**: background chats that have done nothing for 3 days.
- **Stuck chats**: chats that say they are working, with nothing happening for 12 hours.
- **Replaced chats**: chats that a newer chat took over from, an hour or more ago.
- **Archived chats**: chats you archived in the Claude app, an hour or more ago.
- **Chats held by a leftover command**: the row says how long the command has been running.
- **Claude started outside Switchboard**: a Claude session that someone started in a terminal that is now
  gone, or that a script or a scheduler started, 6 hours old or more. The row shows its command. It is never
  stopped without your click. Any Claude process that Switchboard can't prove is Claude's own is listed here.
- **Leftover Claude helpers**: processes that Claude started and no chat owns. They are cleaned up by
  themselves, so the strip lists them only when **Show sessions started by Claude** is on, or when
  **Stop idle chats** is set to **Never**.

### Check before stopping

Two decisions need a look at what a chat is doing. A small model on the chat's own computer makes that look,
on your Claude plan, at most once a day for each chat.

- **Is a leftover command in use?** The model reads the command lines under the chat, how much processor
  they use, whether they listen on a port, and the last lines of their output. Its answer holds only for the
  commands it looked at. If other commands run under the chat later that day, the chat is left.
- **Does a chat with a scheduled task need you?** A chat with a scheduled task is never stopped, because the
  task lives only in the running chat. Once the chat has been quiet for a day, the model reads what the task
  did. If you must do or know something, the chat's card says so and you get one notification. If the tasks
  look finished, the card says that too, and you decide whether to stop the chat. The model's answer never
  stops a chat with a scheduled task. This look is made even when **Stop idle chats** is set to **Never**.

The look is the **Check before stopping** setting. When it is off, nothing is sent to Claude, and a chat with
a leftover command or a scheduled task is left running.

### What is never stopped

Switchboard never stops or offers to stop a chat when:

- It is working, and something happened in it within the last day.
- A message you sent to it is held.
- You starred it or marked it **Keep running**.
- A terminal is attached to it: the terminal tab in front in an app, or a terminal on its own computer. A
  tab that is only open in the tab row no longer keeps a chat up.
- It has a scheduled task.

A chat that is waiting for your answer is never offered on the strip. It is stopped by itself only as described
above, with its question kept.

A chat is also never stopped by itself when:

- It runs a subagent or a background command that is in use, or holds a result it hasn't delivered.
- It set a timer to wake itself and the timer hasn't run out.
- Another chat is waiting for its report.
- It was resumed or restarted within the wait.
- Its computer is offline or can't say what is running. This is because Switchboard doesn't stop a chat on a
  guess.

A Claude session that someone started outside Switchboard is only ever offered on the strip. It is never
stopped by itself.

## Use tidy up

To keep your computers tidy:

1. Review the chats that are not in use.
2. Protect the chats you want to keep.
3. Stop or dismiss a chat yourself.
4. Bring a stopped chat back.

### Prerequisites

Before you can tidy up, you must:

- Have the chat's computer online. A chat on an offline computer can't be stopped or resumed.

### Review the chats that are not in use

1. Click **Review** on the strip that says "N chats are open but not in use."
2. Read each row. It names the chat, its computer and the reason, such as "Idle 4 days".
3. Click **Stop** on a row, then **Confirm stop**. The confirmation counts down for three seconds and then
   puts itself back. Press ++esc++ to cancel sooner.
4. Click **Keep** on a row to mark that chat **Keep running**.
5. Click **Stop all 3** (the button names how many) to stop every listed chat with one confirmation, or
   **Not now** to put the list away.

Chats you put off with **Not now** move under **Stopped today**, where **Show on the board** brings the strip
back.

### Protect a chat

To keep one chat running, right-click its card and select **Keep running**. The menu then reads
**Kept running**. Select it again to let Switchboard stop the chat when it is idle. **Keep running** is offered
only on a running background chat.

To star a chat, open its details and click the star beside its name, or right-click its terminal tab and select
**Star tab**. A starred chat is never stopped, its tab sits at the left of the tab row, and the tab comes back
when you open the app again.

### Stop or dismiss a chat yourself

Right-click a card and select one of:

- **Stop**: ends a running background chat. You can resume it later.
- **Dismiss**: hides the chat from the board until it is used again. On a running background chat it also
  stops the chat. On a chat that is open in a terminal on its own computer it only hides the chat, and the
  terminal stays open.

### Bring a stopped chat back

Click **Stopped today** at the right end of the top line. It lists every chat stopped in the last day, with how
long ago and how much memory was freed. Click **Resume** beside a chat.

A chat that was stopped by itself also stays in the **Quiet** column, with **Stopped** before its time. Open it
or reply to it, and Switchboard brings it back first. Bringing a chat back costs nothing until you send a message. For what a resume costs, refer to
[Resume or start fresh](resume-or-start-fresh.md).

## Change the wait or turn it off

To change how long a finished chat is left alone before it is stopped by itself:

1. Open **Settings**.
2. Select **Chats**.
3. Under **Stop idle chats**, select **30 minutes**, **2 hours**, **6 hours** or **1 day**. The wait counts from
   when the chat's cache went cold.

Select **Never** to turn it off. The setting is kept on the home computer, so it applies to every computer.
For more information, refer to [Settings](../settings.md).

The wait for a chat that only a leftover command keeps up is a setting of its own,
**Stop chats held by a leftover command**: **6 hours**, **1 day**, **3 days**, **1 week** or **Never**. The
default is **1 day**.

## Limitations

- **Background chats only**: a chat that is open in a terminal on its own computer is never stopped. Close it
  in that terminal.
- **Never while the cache is warm**: the shortest wait is 30 minutes after the cache went cold. This is because a
  warm chat is cheap to reply to, and stopping it would throw that away.
- **A stopped chat isn't reachable from the Claude phone app**: resume it in Switchboard first.
- **Resuming reads the whole chat again**: by the time a chat is stopped, a reply to it would have done the
  same.
- **A few at a time**: Switchboard stops at most two chats a minute, so a long backlog takes a while to clear.

## Troubleshooting

### A chat I wanted was stopped

Resume it from **Stopped today** or from the **Quiet** column. Then mark it **Keep running** or star it so that
it isn't stopped again.

### An idle chat is never stopped

Check each of these in turn:

1. Open **Settings**, select **Chats** and check that **Stop idle chats** isn't set to **Never**.
2. Check that the chat isn't starred or marked **Keep running**, and that no terminal is attached to it.
3. Check that the chat's computer is online. An offline computer's chats are left alone.
4. Check that the chat's computer runs version 0.9.6 or later. An older version never stops a chat that
   asked something, says it is working, or runs a leftover command.

If a chat still runs a background command, Switchboard leaves it alone until the command has run for the wait
you set, and then checks once a day whether it is in use. A chat with a scheduled task is never stopped. A chat that is still watching a page for comments is left for three days after its last
message, because stopping it ends the watch.

### The strip keeps coming back

The strip returns while any listed chat is still open and not in use. Stop the chats, or click **Keep** on the
ones you want. **Not now** only puts the list away.
