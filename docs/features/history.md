---
description: Find a chat by name or folder. Search chat messages across agents.
---

# History

<p class="sb-meta">Last validated: Nov 22, 2026</p>

History groups chats by day, newest first. It includes chats that have left the board. You can also open available Antigravity, OpenCode and Copilot conversations here. On a narrow desktop, the preview takes less space so you can read more of each title.

![History: every chat from every computer, with the selected chat's details on the right](../screenshots/history-light.png){ .shot }
![History: every chat from every computer, with the selected chat's details on the right](../screenshots/history-dark.png){ .shot }

## Shortcuts in iPhone Search

Choose **Actions** in Search to browse commands and settings without typing. From an open chat, tap **Actions** to see what you can do there. Use **Find** to look for words in that chat. Choose **Messages** in Search to look across chats.

Search for **Usage**, **Projects** or **Computers** to open that page. When the current chat has a known folder, search for **current folder** to open it in Files.

## Tabs and saved screens on iPhone

Choose **Open tabs** from a chat to switch chats. Use the tab menu to move a tab up or down or close other tabs. **Close group** closes its tabs on this iPhone. The chats keep running.

In **Settings**, find **Saved terminal screens**. **Clear saved screens** removes the screens of closed tabs saved on this iPhone for the current home computer. Open tabs, chats and drafts stay.

## Release notes and server details on iPhone

For offline release notes, open **Settings > About Switchboard > What’s new**. **Releases on GitHub** needs a connection.

Open **Chats and home computer** in Settings to check the server’s system, Python version and disk space when available. If space is low, free up room on the home computer for history and logs.

## Page timings on iPhone

Open **Settings > Page timings** to see the latest time for each action the app measured, including opening Search. Saved results count as soon as they appear. Live updates can arrive later. Quitting the app clears the times.

## How it works

Each computer keeps its own chats. The home computer, the one of your computers that runs Switchboard itself,
asks every computer for its list and keeps an index of names, folders, sizes and the first and latest message of
each chat. History searches that index.

Each computer also keeps an index of what was said in its own chats, by you and by the agent. A search of the messages
asks every computer that is on, and the answers come back as one list. The home computer keeps none of that text, and
neither the search nor what it finds is written to a log.

The text of a chat stays on its computer. When you select a row, Switchboard reads that chat's first message, its
latest messages, the last answer and its summary from the chat's computer, so that computer has to be
online for you to see them.

## Use History

### Open History

Press ++cmd+b++ (++ctrl+b++ on Windows and Linux), or select **History** in the footer of the board. History
opens as the tab next to the board.

### Search and filter the list

Type in **Search chat names, folders and prompts**. Every word you type has to match, in any order. A word can match a
chat's name, its folder, your first or latest message, its computer's name or its model.

The filters above the list narrow it further.

| Filter | Choices | Default |
|---|---|---|
| Computer | **All computers**, or one computer | **All computers** |
| Folder | **Every folder**, or one folder | **Every folder** |
| State | **All**, **Running**, **Quiet**, **Archived**, **Replaced** | **All** |
| Whose | **All chats**, **Your chats**, **Started by another chat** | **All chats** |
| **One row per thread** | On or off | On |

The states mean:

| State | Meaning |
|---|---|
| **Running** | The chat is running now, whether Claude is working, waiting or idle |
| **Archived** | The chat was archived in the Claude app |
| **Replaced** | A newer chat continues it, after **Start fresh** or after it moved to another computer |
| **Quiet** | Every other chat, including one that is asleep |

A thread is a chat together with the newer chats that continued it. With **One row per thread** on, a thread
shows as one row for its newest chat that matches your search. **Started by another chat** narrows the list to tasks that
chats sent to other computers.

The list loads a page at a time. **Show more** loads the next page, and **Refresh** reads the list again.

### Search everything that was said

1. Select **Messages** next to the search field, or press ++cmd+k++
   (++ctrl+k++), type what you remember and select **Search messages for ...** at the end of the list.
2. Type a word or two. Every word has to be in the same message. Words in quotes have to stand together.
3. Select any of the matches shown for a chat. On desktop, the chat opens beside the list. On iPhone, tap a match to see the conversation around it. The highlight can span line breaks.

A long text that was pasted into a message is cut to the part with the match. Choose **Show full message** to expand it. For pastes over 6,000 characters the helper keeps the start and end for display. **Show start and end** opens those two pieces with `[...]` between them. Find warns when it can only search part of a message.

Search names each computer where the oldest chats no longer fit and gives the cutoff date. If the disk is nearly full, it also tells you which computer needs space before it can add newer chats.

**Load earlier messages** and **Load later messages** read on in the chat. **Open terminal** goes back to the chat
itself. For an agent without a terminal, choose **Open chat**. Reading a match never starts work.

You can narrow the matches by computer, folder, agent and time.

Above the matches, History names every computer they may lack something of: one that is off, one that needs an update,
one where search is turned off, and one that is still reading its older chats. The list fills up by itself while a
computer is still reading.

### Select a chat to read about it

Select a row. The details on the right show:

- **Where**, **State**, **Model**, **Size** and **Started**: the computer and folder, when it was last active,
  how much context it holds and how large its transcript is.
- **First message** and **Recent messages**: your first message and your latest ones.
- **Last reply from Claude** (or the chat's agent).
- **Summary**: the summary Switchboard wrote for the chat, when there is one.
- **Additional history**: the earlier chats of its thread, newest first. Select one to open it the same way.

**Rename** changes the chat's name everywhere, and **Copy chat ID** copies the chat's ID.

### Go back to the chat

| Button | What it does |
|---|---|
| **Open terminal** | Opens the chat's terminal. A chat that's asleep opens to read, and asks whether to start it. Double-clicking a row does the same. Under the button, **Running** shows for a running chat, and **Resuming reads 290k** says how much Claude would read again in one that isn't |
| **Start chat from summary** | Opens a new chat from a summary of this one. The old chat stays in History |
| **Open in Claude** | Opens the chat's page on claude.ai, when it has one |
| **Compact into one chat** | For a thread: writes one summary of all its chats and opens a new chat from it. The old chats stay |

**Compact into one chat** shows what it will cost before it starts. Select **See what it costs**, then confirm.

To choose between going back into a chat and starting fresh, see
[Resume or start fresh](resume-or-start-fresh.md).

## Codex chats

Chats from your Codex accounts are listed next to Claude's. Tasks run with `codex exec` aren't listed.

Chats you started outside Switchboard, in your own `~/.codex`, are left out. To list them too, turn on **Show other
Codex chats in History** in **Settings**, **AI and agent settings**. You can read them here, but not reopen them: go on
with one in a terminal with `codex resume`. Switchboard doesn't write in that folder. Chats that Switchboard started on
the Default Codex account are always listed.

## Limitations

- **Start fresh** and **Compact into one chat** need a computer that supports them for Codex.
- Codex does not report a price per chat. Your plan or account can still incur charges.
- You can read a chat's messages and summary only while its computer is online. The list still shows the chat, and
  Switchboard says when the computer can't be reached.
- **Messages** covers what you and the agent wrote, not what tools printed. Current helpers also index Antigravity, OpenCode and GitHub Copilot messages while those agents are enabled. Older helpers search only Claude Code and Codex.
- Each chat shows its three newest matches, and how many older ones it has.
- **Compact into one chat** reads the 40 newest chats of a thread.
- History can't delete a chat.

## Troubleshooting

### A chat is missing from the list

1. Clear the search field and set every filter back to its default.
2. Turn off **One row per thread**. The chat may be an earlier part of a thread, listed under **Additional
   history** of a newer chat.
3. Select **Refresh**. A computer that was offline adds its chats once it's back online.

### "Couldn't load this chat"

The chat's computer didn't answer. Check that it's online on the board, then select the row again.
