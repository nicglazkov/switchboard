---
description: Answer a waiting Claude Code chat from its card on the Switchboard board, without going to the computer it runs on.
---

# Answer from the board

<p class="sb-meta">Last validated: Nov 22, 2026</p>

!!! note ""
    The card instructions cover the desktop app. The section on matching permissions also covers iPhone. Sending an answer needs the chat's computer to be online.

This page shows how to reply to a Claude Code chat that is waiting for you, without going to the computer it
runs on. The board is the app's main view of every chat. A waiting chat's card sits in the **Needs you** column
and shows what Claude asked, as a choice, a short form, a checklist or a box to type in. If the chat shows a request
with buttons, answer it there. On desktop, choose the chat's computer in **Settings > Computers** and
turn on **Answer Claude Code questions** under **Agents** to get these requests. This needs Claude Code
2.1.358 or later. Anyone with access to your Switchboard can answer.

You can also answer a request in the chat on iPhone or Android. Check which chats your answer covers
before you send it. For an ordinary reply from a desktop board card, Switchboard types your answer
into the chat's terminal. The steps below show that route.

## How it works

A small helper on each computer watches that computer's chats and reports to the home computer, the one of your
computers that runs Switchboard itself, which keeps the board.

<figure class="sb-fig" markdown="0">
--8<-- "docs/diagrams/answer-flow.svg"
<figcaption>Figure 1. The question travels out to you along the top. Your answer travels back to the same chat
along the bottom.</figcaption>
</figure>

1. The chat pauses and asks. Claude Code records that it is waiting, and the helper on that computer notices
   within a few seconds.
2. The helper reports the chat's new state and the question to the home computer.
3. The board moves the chat to **Needs you** and shows the question on its card. For how you find out when the
   app isn't in front of you, see [Notifications](notifications.md).
4. You pick an answer on the card or in the chat's details.
5. The app opens the chat's terminal in a tab, types your answer and presses ++enter++. The chat returns to
   **Working**.

The figure leaves out the path the terminal takes between your computer and the chat's computer. See
[Terminals](../terminals.md).

### What a card shows

A card in **Needs you** shows how long the chat has waited, a tag for the kind of question, Claude's summary
on at most two lines, and one button.

| Tag | What the chat's details offer | The card's button |
|---|---|---|
| **Choose** | Claude's options, with **Claude recommends** on the one it prefers, and its assumptions to untick | The recommended option, when there is one and there are no assumptions to check. Otherwise **Answer...** |
| **Questions** | One row of choices for each question, and a field to type your own | **Answer...** |
| **Do this, then confirm** | Numbered steps to tick off, **Done** and **Hit a problem...** | **Done** |
| **Fix setup** | A button that fixes the problem, such as **Restart this chat with Chrome** | The same fix |
| **Open question** | A box to type your answer | **Answer...** |

**Answer...** doesn't send anything. It opens the chat's details, where the full controls are.

A question about you, such as what you own or prefer, never comes with an answer picked in advance.

### Where the question comes from

Switchboard builds the card from the first of these that applies:

1. When Claude asked with Claude Code's own question tool, the card shows those questions and options exactly.
2. With **Summarize waiting chats** turned on, Claude reads the chat's last message and turns it into one of
   the five kinds. This uses your Claude plan and sends that last message to Claude.
3. With the setting off, the card is an **Open question** that shows what the chat says it needs.

**Summarize waiting chats** is off on a new installation.

## Use answer from the board

Before you can answer from the board, you need:

- The chat's computer online. An offline computer's card says that you can't send answers right now.
- A chat that Switchboard can open in a terminal tab. A chat that is open in a terminal on its own computer
  can't be opened in a tab, so answer it at that terminal. See [Terminals](../terminals.md).

### Answer with the card's button

Click the button on the card when it names the answer you want: the recommended option, **Done**, or the fix.
Switchboard sends it right away.

A fix asks you to confirm first. **Restart this chat with Chrome** shows what the restart would re-read, with
**Restart with Chrome** and **Cancel**.

### Answer in the details

Click **Answer...**, or click the card itself, to open the chat's details. Then:

=== "Choose"

    1. Click the option you want.
    2. Untick any of Claude's assumptions that are wrong.
    3. Type a note in **Anything to change? (optional)** if you have one.
    4. Click **Send**.

=== "Questions"

    1. For each question, click a choice or type your own answer.
    2. Click **Send answer**. The button stays off until every question has an answer.

=== "Do this, then confirm"

    1. Do the steps. You can tick each one off as you go.
    2. Click **Done**.
    3. If a step fails, click **Hit a problem...**, type what went wrong and click **Send**.

=== "Open question"

    1. Type your answer in the box.
    2. Click **Send**.

### Check that the answer went in

The chat's terminal opens in a tab and your answer appears in it. Under the card, a line says "Sent:" followed by
what was typed. The chat then moves from **Needs you** to **Working**.

### Answer a permission question

When Claude Code pauses to ask permission for a tool, the chat moves to **Needs you** like any waiting chat.
If the chat shows the permission request, check the action and choose an answer there.
If it only shows a waiting message, use the terminal.

1. Double-click the card to open the chat's terminal.
2. Choose an option in Claude Code's prompt.

## What a chat still needs from you

The Mac, Windows and Linux app shows this list, the phone apps don't yet. How to use it is in
[What your agent needs from you](../chats.md#what-your-agent-needs-from-you).

A chat can keep a list of what it needs from you: signing in somewhere, running a command on another computer, a choice
between two names. The chat's agent adds and closes its own items. It can't tick them for you.

- **From a reply**: when a reply starts or ends by asking you for something in clear words, such as "Please run `make install`" or a list under
  "What I need from you", Switchboard adds it. It would rather miss a request than add a wrong one. You can dismiss what it adds.
- **Your part**: tick an item, answer it, or dismiss it. The agent reads that with your next message, or right away with
  **Send now**. A reply that is running isn't interrupted. A Codex chat that is open hears it with your next message.
  A message that starts with `/` doesn't take it along, and very long answers may need more than one message.
- **Items the chat waits for**: they show as the chat's card in **Needs you**, and once only.
- **Nothing runs by itself**: a command is only there to copy, and you see where a link goes. The list can't answer a
  permission question.
- **Secrets**: a key or password in a request is left out. A command that lost one can't be copied, because it wouldn't work.
  An answer you type goes to the agent as you wrote it, and it's kept on the home computer for a day after the chat got it.

A chat has at most 10 open items. The list stays through a restart, a switch to another model, and sleep. Finished items
go away after a day, or sooner when there are more than 50. If your whole message is "done" and the list has one open item, that item is ticked. Agents get the
tool when a chat starts, so chats that are already running get it the next time they start. Chats that Switchboard
starts may change this list without asking you first, unless you have a rule of your own that says otherwise. Claude Code in a
chat you start in a terminal decides for itself if it asks.

## Answer the questions of Antigravity, OpenCode and GitHub Copilot

This is off on every computer until you turn it on. While it's off, every permission question of a chat with one of these gets a no,
and the chat says so. To turn it on:

1. Open **Settings** in the desktop app, then **Computers**, and pick the computer the chats run on.
2. Turn on **Answer Antigravity's questions**, **Answer OpenCode's questions** or **Answer GitHub Copilot's questions**.

Then a question waits in the chat, and you can answer it in the desktop app on any of your computers. From iPhone app 1.17 on,
you can answer on an iPhone too. Anyone who can open your Switchboard can answer too. Unless it takes keys only, that's everyone
on your home network.

From 0.9.31 on, Switchboard puts an Antigravity chat in the mode that asks before every message, even if you picked Auto in
Antigravity. If Antigravity doesn't confirm that, the message isn't sent. If it leaves that mode during an answer, the chat is
stopped, and **Needs you** says why. What your own Antigravity rules or its **Tool Permission** setting allow still goes without a question.
For a chat that another chat starts, you're [asked about those settings first](chats-sent-by-claude.md#chats-a-chat-starts-next-to-it).

## Turn the summary on or off

1. Open **Settings**.
2. Select **AI and agent settings**.
3. Turn **Summarize waiting chats** on or off.

See [Settings](../settings.md).

## Limitations

- For an ordinary reply from a board card, Switchboard sends the answer by opening the chat's terminal and typing into it. If the terminal can't open,
  nothing is sent.
- On a card, the summary takes two lines and an option's label takes one. The details show all of it.
- A choice shows up to 4 options and 6 assumptions, a form up to 5 questions with up to 5 choices each, and a
  checklist up to 8 steps.
- The only setup problem the app can fix for you is a chat that needs Claude in Chrome and was started without
  it.
- Claude writes a summary only after the chat has been still for 20 seconds. Until then the card shows the
  chat's own words.
- A chat that has waited more than a day is muted. It stays in **Needs you** and you can still answer it, but
  it isn't counted in the column's number. See [Chat states](../concepts/chat-states.md).

## Troubleshooting

### "Not sent, its terminal didn't open. Try Send again."

The app waited for the chat's terminal and it never became ready, so nothing was typed.

1. Check that the chat's computer is online on the board.
2. Click **Send** again.
3. If it fails again, double-click the card to open the terminal yourself, and type the answer there.

### The card says the computer is offline

The chat's computer can't be reached, so there is no terminal to type into. The card keeps the question. Send
your answer when the computer is back on the board.

### The card shows the chat's words, not a choice

Turn **Summarize waiting chats** on, or type your answer in the box. See
[Where the question comes from](#where-the-question-comes-from).

## Review matching permissions together

On desktop and iPhone, **Review together** groups matching Bash permission requests. Check the command, folder, chat and computer for each one. Select only the chats you mean, then allow once or deny. Unselected questions stay open.

Check the result for each chat. If a question changed, review it again. If a reply was lost, refresh the board and check the chat before answering again.
