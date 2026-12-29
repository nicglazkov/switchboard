---
description: Start chats on any computer, and know what going back to a chat will cost before you do. Warm and cold, Resume, Start fresh, the guard and Continue.
---

# Chats and what they cost

<p class="sb-meta">Last validated: Dec 26, 2026</p>

A chat runs on the computer you choose. You can start it from another computer or a phone.
The cache times and costs below describe Claude Code.

## Your first chat with each agent

On the desktop, open **Settings → Computers**, choose the computer where you want the chat to run,
then look under **Agents**. Open [Install & sign in](features/accounts.md#install-and-sign-in-on-your-computers)
if a program is missing or needs a sign-in. Pick the agent and check which computers are selected
before you run the command shown. If the computer says **Ready**, close the window.

| Agent | What to do on first use |
|---|---|
| Claude Code (`claude`) | If asked to sign in, open Claude's page and paste the code back into the window. |
| Codex CLI (`codex`) | For device sign-in, enable device codes in ChatGPT's security settings and enter the code shown by Switchboard on ChatGPT's page. If Windows needs an update, update Switchboard on that PC. |
| Antigravity (`agy`) | Turn on **Antigravity chats** under **Agents**. This allows chats across supported computers. On Windows [link the PC with a code](machines.md#two-ways-to-add-a-computer) so the connection service runs there. Open Google's page and paste the code back into the window if asked. |

Press ++n++ on the board. Choose the computer you just checked, a folder there and the agent.
Check the account if you have several. Try “Which folder are we in? Please leave the files as they are.”
Start the chat and open its card on the board. Repeat with another agent when you want to use it.
Antigravity replies in the chat view without a terminal.

## Warm and cold

Claude keeps a ready copy of a recent chat, called the cache, for 5 minutes or 1 hour after each reply.

- A warm chat still has its cache. Your next message reads the chat from it, at about a tenth of the price.
- A cold chat's cache has run out. Your next message makes Claude read most of the chat again in full.

On [the board](board.md), the app's main view of every chat, a warm chat sits in
<span class="sb-pill warm">Warm now</span> and counts down. A cold chat of 150k tokens or more moves to
<span class="sb-pill cold">Cache expired</span>.

How much going cold matters depends on the size of the chat:

| Size of the chat | Going back to it cold |
|---|---|
| Under 80k tokens | Cheap anyway. Resume it. |
| 80k to 150k | Reads it all again. Start fresh is cheaper if you don't need the whole history. |
| 150k or more | Reads it all again at full price. The guard holds your message first. |

See [Warm and cold](concepts/warm-and-cold.md) and [What a chat costs](concepts/what-a-chat-costs.md).

## Resume or start fresh

There are two ways back into a quiet chat. **Resume** reopens it as it is. **Start fresh** writes a summary of
500 to 900 words and carries on in a new chat from that summary. A chat's details show what each would cost
and mark one as **Suggested**.

Start fresh pays off from about 80k tokens, where it makes a single cold message much cheaper.

See [Resume or start fresh](features/resume-or-start-fresh.md).

## The guard for big cold chats

When you type a message into a cold chat of 150k tokens or more, Switchboard holds it before it is sent. You
see what it would cost and choose **Send anyway** or **Start fresh**. Prompts that nobody typed, such as
scheduled ones, are never held.

See [The cold chat guard](features/cold-chat-guard.md).

## Start a new chat

Press ++n++ on the board to open **New chat**. Pick a computer, or **Auto** to let Switchboard pick, then the
folder and what the chat should work on.

**Auto** picks a computer with the tools your message asks for, then one with a connected phone, then one that
has the repository you name, then the one with the most free memory.

See [Start a chat](features/start-a-chat.md#how-it-works).

## Switch models, or start a sub-chat

The button at the top right of a chat shows the model it runs on. Click it, or press ++ctrl+shift+m++
(++cmd+shift+m++ on a Mac), and choose one of three things:

- **Keep going** leaves everything as it is.
- **Pick another model.** With a model from the same provider, on the same account, the chat keeps going with
  everything in it. With another provider or another account, a new chat gets the full transcript to read and a
  short note. You see the note first, you can change it, and you can say what to do next. The page also lists what
  carries over and what doesn't. The old chat stays in History.
- **Start a sub-chat** starts a second chat that works for this one. It shows under this chat on the board. It
  runs on this chat's account, unless you pick another. With another provider it's that provider's default account.
  A chat that has sub-chats also shows a line that opens [the list of them](board.md#sub-chats).

If you have more than one account with a provider, you pick which one to use. An account whose plan is used up says
so, and when it's back. While Claude is still replying, a switch waits until the reply is done. **Stop the reply
and switch now** doesn't wait.

What you type there stays when you go back or close the panel, and it's there when you open it again.

Point at a model, or move to it with the arrow keys, to see what it's good and bad at.

## What your agent needs from you

An agent often goes on working while it still needs something from you: a sign-in, a command only you can run, a
decision. Those things are kept on a list, so you don't have to find them in the chat again.

The button left of the model at the top right of a chat says how many there are, such as **3 for you**. A red dot
on it means the agent can't go on without one of them. Without anything on the list there is no button.

Tick a thing once you've done it. A link opens in your browser, and its button shows where it goes. **Copy** copies
a command exactly as it's shown, and Switchboard never runs it. If a password or key was hidden in the command,
there's no **Copy**. Questions have **Yes** and **No**, or a box where you type an answer and press ++enter++.
**Dismiss** takes something off the list that doesn't matter anymore.

If the agent changes a question while you type, your answer stays in the box and you see the new question. Press
++enter++ again if your answer still fits.

What you ticked and answered goes to the agent with your next message, or at once when you press **Send now**. A
line over the message box tells you when something goes along. You can undo a tick until it's sent.

When the agent can't go on, a line under the top of the chat also shows what it waits for. Fold the line away if
it's in your way; the button stays, and the line comes back when something else blocks the agent.

The line isn't shown while the list is open, or while a sleeping chat asks whether to start it. What it says is still
on the list.

Things a sub-chat needs are on its own list and on the list of the chat it belongs to.

On the board, a chat's card says **3 for you** as well. Click that to open the chat with its list. The button at
the top right of the board lists what all your chats need, grouped by chat. A chat that isn't running stays
asleep, but you can answer it from there. **Send now** asks first whether to start it. If you don't, your answers
stay on the list.

With the keyboard, ++cmd+shift+y++ (++ctrl+shift+y++ on Windows and Linux) opens and closes the list. The arrow
keys go from one thing to the next, and ++tab++ goes through the buttons.

An agent's permission questions are never on this list. Answer those in the chat. If a tick can't be saved, the
thing is open again with the reason and **Try again**. If something was answered on another device while you were
typing, your text stays until you remove it.

## See a chat's code changes {#changes}

An open chat in a project with Git history has a line under its header:

- The branch it's on. Hold the pointer over it to see the folder too.
- How many files changed since the branch began, with lines added and removed.
- The branch's pull request on GitHub, whether its checks passed and what the review says. Select it to open it in your
  browser. This uses the GitHub sign-in that's already on the chat's computer, through GitHub's `gh` program.
- A note when other running chats work in the same folder, because their changes mix.

Select the number of files to read the changes. The files are on the left, new ones too, and the lines of the one you
picked are beside them. ++up++ and ++down++ go through the files, ++page-up++ and ++page-down++ through the lines, and
++esc++ goes back to the chat. **Not committed** leaves out what's already in a commit. Above the files is the pull
request, with a link to each check that failed or is still running.

A very long change shows its first 3,000 lines and says how many are left out. A file that may hold a key or a password
is listed without its text.

The chat's computer is asked when you open the chat, and again after the agent finishes a turn. The changes you're
reading stay as they are until you select **Refresh changes**. A chat that isn't in a project has no line.

### Open a pull request

When the branch has no open pull request, **Open a pull request** is above the files. It opens a form with a title, a
description and a box for a draft. The form says which repository the pull request goes to, into which branch, and under
which GitHub name. Nothing is sent until you select **Open pull request**. If the branch or its commit changed meanwhile,
nothing is opened and the form says why.

Switchboard doesn't push. If the branch isn't on GitHub, **Ask the chat to push** writes that in the chat's box for you to
send. If only its newest commits are missing there, you can also open the pull request without them.

The branch, its code changes and opening a pull request are in the desktop app. The phone apps don't have them yet.

## Find text in a chat

Press ++cmd+f++ on a Mac, or ++ctrl+shift+f++ on Windows and Linux. Plain ++ctrl+f++ goes to the agent there.
**Find in chat or terminal** in the menu does the same.

A small bar opens at the top right. Type a word, and the bar says how many matches there are, such as **3 of 12**.
++enter++ goes to the next one, ++shift+enter++ to the previous one, and ++esc++ closes the bar. Capital and small
letters count as the same. Nothing you type in the bar reaches the agent.

A match on the screen is marked where it is. Claude Code and Codex keep only what's on the screen, so Switchboard
looks for the rest in the chat's saved messages. Those matches are in a list under the bar, with who wrote them, when,
and the words around them. They can't be shown in the terminal itself.

On the page of an Antigravity or OpenCode chat, or of a chat that is asleep, the page scrolls to the match and loads older
messages when it needs to. If a chat that is asleep asks whether to start it, the question goes away while you look.
**Start** stays beside the message box.

The whole chat is searched, the newest messages first. In a very long one the bar says **Looking through older
messages** until it's done, and you can already use the matches it has. A chat page shows very long output without its
middle, and there only the part you see is searched. The bar says when some text was only partly searched. A text with
more than 10,000 matches shows the newest 10,000.

The computer the chat is on does the searching. If its Switchboard is older than 0.9.31, only the newest part of a very
long chat is searched, about 4 million letters, and the bar says that.

This is in the desktop app. The phone apps don't have it yet.

## Continue on another computer

**Continue on another computer** writes a summary of a chat on the computer where it runs and starts a new chat
from it on a different computer, with the same model, effort and permissions.

See [Continue on another computer](features/continue-on-another-computer.md).

## Change a chat's flags

**Flags** shows what a chat runs with and lets you change it. You'll find it on a card, in the chat's details
and on its terminal's bar.

| Flag | What changing it does |
|---|---|
| The model, the effort, turning plan mode on, extra folders | Typed into the chat. Nothing restarts. |
| Permissions, Claude in Chrome, computer use and other flags | Read when Claude Code starts, so the chat relaunches and carries on with its history. |
| A worktree | Can't change. It is set when a chat starts. |

A relaunch can wait until Claude finishes. If you change something else in the meantime, the chat still relaunches
once, with your latest choices. It goes on waiting if Switchboard restarts.

## Names

A new chat is named from the first few words of its first message. With **Name new chats** turned on in
Settings, Claude names it from that message. **Rename chat** changes the name everywhere at once, including in
Claude Code's own `/resume` list.

See [Terminals](terminals.md#rename-a-chat).
