---
description: The board shows every Claude Code chat on every computer, in a row for its computer and a column for what it needs from you.
---

# The board

<p class="sb-meta">Last validated: Nov 22, 2026</p>

The board is the app's main view. It shows every chat on every computer at once: each computer gets a row, and
each chat sits in the column for what it needs from you. This page explains what the columns, cards and rows
mean and how to act on a chat from the board.

## How it works

Each computer reports the state of its chats to the home computer, the one of your computers that runs
Switchboard itself. The home computer decides each chat's state once, and the board, the terminal tabs and the
phone apps all show that same answer. See [Chat states](concepts/chat-states.md).

<figure class="sb-fig" markdown="0">
--8<-- "docs/diagrams/board-anatomy.svg"
<figcaption>Figure 1. Computers are rows and states are columns. The chat that needs you is in the first column,
whichever computer it runs on.</figcaption>
</figure>

1. A row is one computer. Its label shows the computer's system and how many chats it has.
2. A column is one state. The number beside each column's name counts the chats in it across every computer.
3. A card is one chat. It sits in its computer's row and in the column of its state.
4. The longer a chat goes without a reply from you or Claude, the further right it moves, from **Working** to
   **Warm now**, and then to **Gone cold** or **Quiet**.

The figure leaves out the top line above the grid and the **Started by another chat** line under a row.

### The columns

| Column | What puts a chat there |
|---|---|
| <span class="sb-pill need">Needs you</span> | Claude has been waiting for your answer for less than a day, or Switchboard is holding a message you sent to a big cold chat. |
| <span class="sb-pill run">Working</span> | Claude is working. A chat with no progress for 6 hours says **Stalled**. |
| <span class="sb-pill warm">Warm now</span> | The chat is idle and a reply is still cheap. The chat that goes cold soonest is first. |
| <span class="sb-pill cold">Cache expired</span> | The chat is idle, a reply would read the whole chat again, and the chat is big (150k tokens or more). |
| <span class="sb-pill">Ready to resume</span> | Everything else, one line each, newest first: small chats that have gone cold, chats whose cost isn't known yet, and chats Switchboard has put to sleep. |

A chat in **Needs you** stays there when it goes cold, and its card then says what your answer costs. After a day
it moves to **Quiet**, or to **Gone cold** when it's big and cold, and its row says **Waiting 2 days**.

Each computer lists every chat that is still running, and its 60 newest chats that aren't. A running chat drops
off only when you clear it or a newer chat takes its place.

The **Quiet** column keeps each computer's 8 newest idle chats, however old they are. Older ones are in History,
and a link under the column says **N more in History**. A starred or parked chat stays on top of those 8.

### A card

A card in the first four columns shows:

- The chat's name, with a tag when the chat runs in a special mode, a dot in the colour of its tab group, and a
  star if you starred it.
- A pill: `warm`, `cold` or `cache ?` for what a reply costs, or `working`, `stalled` or `parked` when that
  says more.
- One line for where the chat stands, for example "Waiting 14m", "Message on hold", "Cache good for 4:12",
  "Resume 290k, fresh 91k" or "Working".
- The chat's size in tokens, replaced by **expensive** on a chat of 150k tokens or more, or by
  **Resuming reads 312k** once that chat is cold.
- **3 for you** when its agent needs something from you, with a red dot when it can't go on without it. Click it to
  open the list. See [What your agent needs from you](chats.md#what-your-agent-needs-from-you).
- The flags button at the right edge, with the number of launch flags the chat runs with. Click it to change
  them.

A card in **Needs you** also shows a short version of what Claude asked and one button to answer. The full
question is in the chat's details. See [Answer from the board](features/answer-from-the-board.md).

A row in **Quiet** shows only the name, a small `check` pill when the chat has a **Check**, and how long ago
the chat was last active.

When a computer hasn't reported for 45 seconds, its cards turn gray and say how old their state is, such as
"As of 2m ago".

### Sub-chats

A chat can start other chats to help it, and you can start one yourself from the button at the top right of a
chat. They show under the chat they belong to, joined to it by thin lines, one row each: the provider's mark, the
chat's name and how it's doing. In a narrow column a dot stands in for the word "working".

At most three show: first the ones that need you, then the ones at work, then the newest. In a small window it's one.
The line above them has the counts, such as **3 sub-chats, 1 working, 1 parked**, and folds the group. The board remembers
that for each chat. Once none of them
needs you or works, they fold on their own.

**Show all** opens a list of all of them beside the board. Search it, or choose **Needs you**, **Working** or
**Done**. Click one to see its details, and go back to the same place in the list. The arrow keys, ++enter++ and
++esc++ work there too, and a screen reader says which row and which filter you're on. If the sub-chat you have open
disappears, you're back in the list, on the next one. The chat's details and the button at its top right open the same
list.

A sub-chat that asks you something also gets a card in **Needs you**, with a line saying which chat it came from.
Click that line to go to that chat. When the chat above needs you too, the sub-chat has only that card. When more than
two from the same chat ask, two have a card, and a line such as **18 more sub-chats from Release notes** opens the list with the
rest. One on a computer that's offline has no card: it's part of that line, or a row under its chat, and the
offline computer's row says **1 needs you**.

A chat starts sub-chats without asking you. If you turned that off for a provider in **Settings**, Switchboard asks
you first. The chat's card in **Needs you** says which agent, model and folder it would be and why you're asked, and
has the buttons **Allow matching sub-chats** and **Decline matching sub-chats** (or **Allow sub-chat** and **Don't
start sub-chat** for one-time requests). The same question shows in the chat's details and at the top
of the open chat. The chat can keep working while it waits for your answer. Once you've answered on one computer,
the question is gone from the others too. See [what a sub-chat may do](features/chats-sent-by-claude.md).

A chat and its sub-chats stay together. While all of them are quiet, they count as one of the eight chats that **Quiet**
keeps for the computer of the chat above, and then go to History together. When one of them works, needs you, is warm,
starred or parked, they all stay on the board.

A sub-chat can run on another computer than its parent. When the parent's computer is offline, the parent stays with
its sub-chats, under the line that says so. If you hide the parent, each sub-chat shows as a chat of its own.

### The top line

Above the grid, one line tells you what to look at first. Switchboard picks the first of these that applies:

1. A chat that needs you, with **Open**, which selects that chat.
2. A big chat that goes cold within 5 minutes, with **Reply now**, which selects that chat.
3. Usage that is climbing much faster than usual.
4. A 5-hour window at 80% or more, or a week that is on pace to run out.
5. A chat that needs you on a computer that's offline. The line says so.
6. How the week is going.

"3 more need you too" counts chats on an offline computer as well, like the red number on the **Board** tab.

The lines about your plan have no button. The details are under the **Week** meter at the top of
the window and in **Settings**, under **Budget**. When none applies, the line says "Nothing needs you right
now."

### Scheduled work

When something waits to start, a button such as **3 waiting** shows at the right of the top line. It opens **Scheduled
work**, a list of tasks for a computer that's off and of chats that carry on at a reset. Each one says what it waits for.

- **Cancel** takes it off, so it never starts.
- **Edit task** opens its text. A task that another chat wrote can't be changed.
- **Move up** starts it before the one above it.
- **Clear** removes one that is over.

The button says **2 to check** when something needs a look. Either it didn't start, or Switchboard can't tell whether it
did. Switchboard never starts that one again by itself. **Retry** does, and warns you first when the work may be running
already. When a task only needs a yes for its folder, the button is **Allow this folder**.

### A computer's row

The label at the left of a row shows:

- The computer's name, with an arrow that folds the row and a window button that opens the row in a window of
  its own.
- Its system and chat count, for example "macOS, 4 chats". A computer that can't be reached says **Offline**,
  and its chats reappear when it's back. A line such as **2 need you** leads to the ones there that wait for you.
- How much memory Claude is using on that computer.
- The tools the computer reports, when it reports any.
- **New terminal**, which starts a new chat on that computer.

Under a row, the line **Started by another chat** holds the chats that Claude started there from another chat. They stay
out of the columns. See [Chats sent by Claude](features/chats-sent-by-claude.md).

The board shows the chats you started. A chat that Claude started, from another chat or from a script that
calls the server, stays off the board, the phone lists, the counts and the notifications. It still runs, and it
appears when it stops at a prompt that needs you. To see every chat, turn on **Show all chats**. The setting
is kept on the home computer, so every device follows it.

## Use the board

Before you can use the board, you need to:

- Install Switchboard on your home computer. See [Install Switchboard](install.md).
- Add at least one computer that runs Claude Code. See [Add your computers](machines.md).

### Open a chat's details

Click a card or a **Quiet** row. The details open in a sheet at the right, with the chat's state in a sentence,
what each next step would cost and every action.

### Open a chat's terminal

Double-click a card, or select it and press ++enter++. The chat opens in a terminal tab. A chat that's
asleep opens to read, and asks whether to start it. See [Terminals](terminals.md).

### Use a chat's menu

Right-click a card or a **Quiet** row. The menu lists every action for that chat, with what the costly ones
would use:

- **Open terminal**, or **Open chat** when it is asleep
- **Start fresh**
- **Start**
- **Continue on another computer**
- **Keep running**
- **Stop**
- **Dismiss**
- **Rename chat**

The menu leaves out an action that doesn't apply. For example, **Stop** appears only on a running background
chat.

### Use the keyboard

You can also move around the board from the keyboard. See [Keyboard shortcuts](shortcuts.md).

## Limitations

- Columns have a minimum width. In a narrow window, or beside the details sheet, the grid scrolls sideways
  instead of squeezing the columns.
- The board shows a computer's last known state, in gray, until that computer reports again.

## Troubleshooting

### A card is gray and says "As of 2m ago"

The chat's computer hasn't reported for 45 seconds or more, or the app has lost its link to the home computer.
The state on the card is the last one known.

1. Check that the computer is on and awake.
2. Wait for the card to get its usual colours back. That happens as soon as the computer reports again.
3. If the whole board is gray, check that the home computer is running.

### A chat I expect is missing

1. Look in the **Quiet** column for the link **N more in History**, and open it.
2. Look under the computer's row for **Started by another chat**. A chat that Claude started from another chat is
   listed there, not in the columns.
3. Check that the computer's row isn't folded.
