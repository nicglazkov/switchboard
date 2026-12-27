---
description: Switchboard puts idle Claude Code chats to sleep, asks whether to start one when you open it, and leaves alone any chat that is working, starred or kept running.
---

# Tidy up

<p class="sb-meta">Last validated: Dec 1, 2026</p>

A Claude Code chat that sits open doing nothing still holds memory on its computer. This page explains how
Switchboard puts idle chats to sleep, how you start one again, which chats it never touches, and how to change
the wait.

A sleeping chat keeps its whole history. Open it to read it, and start it or write to it when you want to go on. Switchboard only puts a
chat to sleep once a reply to it would have to read the whole chat again anyway, so waking it costs what
replying would have cost.

## How it works

Switchboard puts a chat to sleep automatically when all of these are true:

- It runs in the background, not in a terminal that someone has open.
- It finished its reply.
- Its cache went cold, so a reply to it would read the whole chat again anyway. See
  [Warm and cold](../concepts/warm-and-cold.md).
- It has stayed that way for its wait, which is never longer than the one you set. The default is 30 minutes after the
  cache went cold.

How much of the wait it gets depends on its computer's memory and on how likely you are to use it again:

| When | The chat sleeps |
|---|---|
| Less than a tenth of the memory is free | As soon as its cache is cold, but never within 15 minutes of its last use |
| No app can say if something is typed in it: an app that has it open is too old for that, or no app has reported | After the whole wait |
| It woke up within a day of being put to sleep | After the whole wait, unless less than a tenth is free |
| Less than a quarter of the memory is free, or the chat holds a lot of what's left | After a quarter of the wait, and 15 minutes at least |
| Otherwise, or when the computer doesn't say how much memory it has | After the whole wait |

The shorter waits for a Claude Code chat only work once the desktop app reports which chats have unsent text. Until yours does,
each one gets the whole wait. They also need this version on the chat's computer. With an older one, a chat gets the whole wait,
and one that ended with a question stays up.

The same goes for a Codex chat, once its computer has this version. That computer sees for itself if something is typed in it. An
Antigravity chat ends its own process after 30 minutes without use.

A chat that was replaced by a newer chat, or archived in the Claude app, waits just as long.

Four more kinds are handled automatically. The first needs this version on the chat's computer, the others 0.9.6 or later.

| Kind | What happens |
|---|---|
| A chat whose finished reply ended with a question | It waits as long as a finished chat. Its computer saves the question first. The sleeping chat stays in **Needs you**, with its question, until it is a day old. When you answer, the chat wakes up and Claude is told what it had asked. |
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
and keeps the board) checks the chat, asks the chat's own computer for a fresh report, and checks again, for each chat right before its
turn. The chat's own computer then makes the final call: it only goes ahead if nothing would be cut off at that moment.

Switchboard closes at most two chats a minute, so a long backlog takes a while to clear.

A finished chat that Claude started from another chat goes sooner, two minutes after its report. See
[Chats sent by Claude](chats-sent-by-claude.md).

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

You turn the look on or off with the **Check unused commands and scheduled tasks** setting. When it is off, nothing
is sent to Claude, and a chat with an unused command or a scheduled task is left running.

### What is never put to sleep

Switchboard never puts a chat to sleep when:

- It is working, and something happened in it within the last day.
- A message you sent to it is held.
- Something is typed in it and not sent, as far as an app has said. If the app's computer isn't heard of for a week, that no longer counts.
- You starred it or marked it **Keep running**.
- A terminal is attached to it: the terminal tab in front in an app, or a terminal on its own computer. A
  tab that is only open in the tab row doesn't keep a chat up.
- It has a scheduled task.
- It stands at a permission prompt, at a question it asked with buttons to pick from, or at a sub-chat's question. Stopping
  it would cut that off. If its computer can't tell, the chat stays up.

A chat that is waiting for your answer is only put to sleep as described above, with its question kept.

Switchboard also never puts a chat to sleep automatically when:

- It runs a subagent or a background command that is in use, or holds a result it hasn't delivered. Subagents that
  other subagents or a workflow started count too, also in the middle of a long command.
- It set a timer to wake itself and the timer hasn't run out.
- Another chat is waiting for its report, or a chat it started is still working.
- It woke up or restarted within the wait.
- Its computer is offline or can't say what is running. Switchboard doesn't close a chat on a guess.

Switchboard never ends a Claude session that someone started outside Switchboard.

## Use tidy up

The chat's computer has to be online. A chat on an offline computer can't be stopped or woken up.

### Start a sleeping chat

A sleeping chat stays in the **Ready to resume** column and looks like any other quiet chat. Open it from anywhere. The
conversation is there to read at once, with a card over it that asks **How would you like to continue?** (or **Resume
this chat?** when only resuming is available).

| On the card | What it does |
|---|---|
| **Resume** | Starts the chat again with its whole conversation. |
| **Start fresh** | Starts a new chat from a summary of this one, in the same tab. **Original chat**, under the terminal, opens the old one. |

The card says which of the two is recommended and why. Press ++enter++ for that one. The card shows only what the
chat can do right now, so sometimes there is one button.

Press ++esc++ to put the card away. The chat stays asleep and you can read it. **Resume**, beside the text box,
brings the card back, or starts the chat when there is only one way to do it.

You can also write a message first. When you send it, the card asks how to start the chat, and your text stays in the
box until you have chosen. **Resume** sends it. With **Start fresh** it waits in the new chat's text box, so you
can check it and press ++enter++.

What you type in the box is kept until you send or delete it, also when you close the tab or quit the app. It's kept
for 30 days, in a file on this computer that only your user account can open. It isn't sent to your home computer.
Text over 1 MB can't be kept, and the box says so right away. If the chat is running when you open it again, the text goes into its prompt, not sent.
While the chat asks you something, or Switchboard can't tell, the text waits and a card says so.

If a chat doesn't start, the card says what happened and your text stays in the box. Click **Try again** for the
same start, or press ++esc++ to leave it asleep.

A message that may not have arrived stays in view over the terminal, with its text, until you close it.

Starting a chat with **Yes** costs nothing until you send a message. For what that message costs, see
[Resume or start fresh](resume-or-start-fresh.md).

#### On the iPhone

The iPhone app asks the same question, over the message box. The **X** on the card leaves the chat
asleep, and **Start** brings the card back. A photo you add to a sleeping chat waits until you start it. **Earlier chat**
is in the menu at the top right of the chat.

What you write is kept in that chat's message box on the phone. When you start the chat, text you haven't sent stays
there. With a home computer from before 0.9.27, the iPhone app starts a chat as soon as you open it.

#### On Android

The Android app asks the same question, over the message box and in the terminal. The **X** on the card leaves the
chat asleep, and **Start** brings the card back. If there's only one way to start it, **Start** starts it at once. A
photo you add to a sleeping chat waits until you start it. **Earlier chat** is in the menu at the top right of the
chat, until you close it.

What you write is kept in that chat's message box on the phone. When you start the chat, text you haven't sent stays
there. If the chat doesn't start, the card says why, and a message you sent is back in the message box. With a home
computer from before 0.9.27, the Android app starts a chat as soon as you open it.

#### With an older home computer

With a home computer on an older version, the card in the desktop app has **Yes** and **Start fresh** and recommends neither,
and a message can't wake a Codex chat, so start that one first.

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
| **Stop** | Ends a running background chat. Start it again from the chat itself. |
| **Dismiss** | Hides the chat from the board until it is used again. On a running background chat it stops the chat first, and the chat stays on the board if it can't be stopped. On a chat that is open in a terminal on its own computer it only hides the chat, and the terminal stays open. |

## Change the wait or turn it off

To change how long Switchboard leaves a finished chat alone before putting it to sleep:

1. Open **Settings**.
2. Select **Chats**.
3. Under **Put idle chats to sleep**, select **30 minutes**, **2 hours**, **6 hours** or **1 day**. The wait counts from
   when the chat's cache went cold.

Select **Never** to turn it off. The setting is kept on the home computer, so it applies to every computer.
See [Settings](../settings.md).

The wait for a chat that only an unused command keeps up is a setting of its own,
**Put chats with unused commands to sleep**: **6 hours**, **1 day**, **3 days**, **1 week** or **Never**. The
default is **1 day**.

## Limitations

- Switchboard never closes a chat that is open in a terminal on its own computer. Close it in that terminal.
- The shortest wait you can set is 30 minutes after the cache went cold. A warm chat is cheap to reply to, and closing it
  would throw that away.
- Text typed in a chat's own terminal, outside an app, isn't seen in a Claude Code chat before it's sent.
- A new home computer puts nothing to sleep until setup is finished or the wait is chosen in Settings.
- A sleeping chat isn't reachable from the Claude phone app. Start it in Switchboard first.

## Troubleshooting

### A chat I wanted was put to sleep

Open it from the **Ready to resume** column and click **Resume**. Then mark it **Keep running** or star it so that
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
