---
description: Switchboard puts idle Claude Code chats to sleep, asks about the ones it isn't sure of, and leaves alone any chat that is working, waiting on you, starred or kept running.
---

# Tidy up

<p class="sb-meta">Last validated: Dec 1, 2026</p>

Tidy up keeps idle chats from piling up on your computers. Switchboard puts to sleep the chats that cost
nothing to close, asks you about the rest, and leaves alone any chat that you starred, marked
**Keep running**, or that still has something to do. A chat that was waiting on you keeps its question while
it sleeps.

## Why it matters

A chat that sits open doing nothing still holds memory on its computer. A few of them are harmless. A week's
worth can slow a computer down, and a list of processes doesn't tell you which ones are safe to end.

## Benefits

- **Memory is given back automatically**: Switchboard puts a chat to sleep 30 minutes after its cache goes
  cold, once it has finished its reply.
- **Chats wake up on their own**: open a sleeping chat or reply to it, and it picks up where it was.
- **Nothing is lost**: a sleeping chat keeps its whole history.
- **No extra cost**: Switchboard only puts a chat to sleep once a reply to it would have to read the whole chat
  again anyway, so waking it costs what replying would have cost.
- **You decide**: a star or **Keep running** protects a chat for as long as you want.

## Use cases

- **A computer that stays on**: chats from last week don't pile up on the computer in the closet.
- **A long-running helper**: a chat that runs a server stays up because you marked it **Keep running**.
- **A chat that looks stuck**: a chat that has said "working" for half a day shows up for review, with
  **Stop** beside it. After a full day of nothing, Switchboard puts it to sleep.
- **A question you never answered**: the chat goes to sleep, its card still shows the question, and your answer
  wakes it up.
- **A forgotten dev server**: a chat that only a leftover command keeps up is put to sleep after a day, once a
  check finds that the command isn't in use.
- **A clean board**: you dismiss the chats you're done with, and they stay hidden until they're used again.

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

- **A chat that asked you something**: it waits as long as a finished chat. Its computer saves the question
  first. The sleeping chat still says **Asked**, with its question. When you answer, the chat wakes up and
  Claude is told what it had asked.
- **A chat that says it is working**: it is put to sleep after a day in which nothing was written in it or
  under it and none of its processes used the processor. If a command runs anywhere under the chat, or the
  processor use can't be read, the chat is left alone. When it wakes up, Claude is told that its work was cut
  off.
- **A chat held only by a leftover command**: a command such as a dev server that the chat started and never
  ended. Claude Code reports such a chat as busy for as long as the command runs, even though Claude finished
  its reply long ago. After the wait you set (one day by default), the chat's computer checks whether the
  command is in use. If the command wrote any output during the wait, it is in use. Otherwise a small model
  takes a look. If the command isn't in use, the chat is put to sleep and the command is ended. If it is in
  use, or the check can't tell, the chat is left alone and the model isn't asked again for a day. See
  [Check before putting a chat to sleep](#check-before-putting-a-chat-to-sleep).
- **A leftover process that Claude started**: a helper process that no chat owns, 6 hours old or more. Only a
  process that is certainly Claude's own counts: a background helper of Claude Code, or a run that Switchboard
  started itself. It is left alone while it uses the processor.

Before it puts anything to sleep, the home computer (the one computer that keeps the board) checks the chat,
asks the chat's own computer for a fresh report, and checks again. The chat's own computer then makes the
final call: it only goes ahead if nothing would be cut off at that moment.

A finished chat that Claude started from another chat goes sooner, two minutes after its report. See
[Chats sent by Claude](chats-sent-by-claude.md).

### Asked about

For other chats, a strip under the top line says how many chats are open but not in use, and how much memory
they hold. Nothing on the strip stops until you click **Stop**. The strip leaves out any chat that
**Put idle chats to sleep** will put to sleep automatically. It lists:

- **Idle chats**: background chats that have done nothing for 3 days.
- **Stuck chats**: chats that say they are working, with nothing happening for 12 hours.
- **Replaced chats**: chats that a newer chat took over from, an hour or more ago.
- **Archived chats**: chats you archived in the Claude app, an hour or more ago.
- **Chats held by a leftover command**: the row says how long the command has been running.
- **Claude started outside Switchboard**: a Claude session that someone started in a terminal that is now
  gone, or that a script or a scheduler started, 6 hours old or more. The row shows its command. It is never
  stopped without your click. Any Claude process that Switchboard can't prove is Claude's own is listed here.
- **Leftover Claude helpers**: processes that Claude started and no chat owns. Switchboard cleans these up
  automatically, so the strip lists them only when **Show sessions started by Claude** is on, or when
  **Put idle chats to sleep** is set to **Never**.

### Check before putting a chat to sleep

Two decisions need a look at what a chat is doing. A small model on the chat's own computer takes that look,
on your Claude plan, at most once a day for each chat.

- **Is a leftover command in use?** The model reads the command lines under the chat, how much processor
  they use, whether they listen on a port, and the last lines of their output. Its answer holds only for the
  commands it looked at. If other commands run under the chat later that day, the chat is left alone.
- **Does a chat with a scheduled task need you?** Switchboard never puts a chat with a scheduled task to
  sleep, because the task lives only in the running chat. Once the chat has been quiet for a day, the model
  reads what the task did. If you need to do or know something, the chat's card says so and you get one
  notification. If the tasks look finished, the card says that too, and you decide whether to stop the chat.
  The model's answer never stops a chat with a scheduled task. This look happens even when
  **Put idle chats to sleep** is set to **Never**.

You turn the look on or off with the **Check before putting a chat to sleep** setting. When it is off, nothing
is sent to Claude, and a chat with a leftover command or a scheduled task is left running.

### What is never put to sleep

Switchboard never puts a chat to sleep, or offers to stop it, when:

- It is working, and something happened in it within the last day.
- A message you sent to it is held.
- You starred it or marked it **Keep running**.
- A terminal is attached to it: the terminal tab in front in an app, or a terminal on its own computer. A
  tab that is only open in the tab row no longer keeps a chat up.
- It has a scheduled task.

A chat that is waiting for your answer is never offered on the strip. Switchboard only puts it to sleep as
described above, with its question kept.

Switchboard also never puts a chat to sleep automatically when:

- It runs a subagent or a background command that is in use, or holds a result it hasn't delivered.
- It set a timer to wake itself and the timer hasn't run out.
- Another chat is waiting for its report.
- It woke up or restarted within the wait.
- Its computer is offline or can't say what is running. Switchboard doesn't close a chat on a guess.

A Claude session that someone started outside Switchboard is only ever offered on the strip. Switchboard never
ends it automatically.

## Use tidy up

To keep your computers tidy:

1. Review the chats that are not in use.
2. Protect the chats you want to keep.
3. Stop or dismiss a chat yourself.
4. Wake a sleeping chat up.

### Prerequisites

Before you can tidy up, you need to:

- Have the chat's computer online. A chat on an offline computer can't be stopped or woken up.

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

- **Stop**: ends a running background chat. It wakes up when you open it.
- **Dismiss**: hides the chat from the board until it is used again. On a running background chat it also
  stops the chat. On a chat that is open in a terminal on its own computer it only hides the chat, and the
  terminal stays open.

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

- **Background chats only**: Switchboard never closes a chat that is open in a terminal on its own computer.
  Close it in that terminal.
- **Never while the cache is warm**: the shortest wait is 30 minutes after the cache went cold. A warm chat is
  cheap to reply to, and closing it would throw that away.
- **A sleeping chat isn't reachable from the Claude phone app**: open it in Switchboard first.
- **Waking reads the whole chat again**: by the time a chat is put to sleep, a reply to it would have done
  the same.
- **A few at a time**: Switchboard closes at most two chats a minute, so a long backlog takes a while to clear.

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

### The strip keeps coming back

The strip returns while any listed chat is still open and not in use. Stop the chats, or click **Keep** on the
ones you want. **Not now** only puts the list away.
