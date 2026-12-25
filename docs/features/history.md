---
description: History lists your Claude Code and Codex chats on every computer, with search, filters, a summary of each chat and one click to open it again or start fresh.
---

# History

<p class="sb-meta">Last validated: Nov 22, 2026</p>

History lists the Claude Code and Codex chats you've had on any of your computers, newest first and grouped by day,
including chats that have left the board, the app's main view of every chat. Use it to find an old chat and
go back to it.

![History: every chat from every computer, with the selected chat's details on the right](../screenshots/history-light.png){ .shot }
![History: every chat from every computer, with the selected chat's details on the right](../screenshots/history-dark.png){ .shot }

## How it works

Each computer keeps its own chats. The home computer, the one of your computers that runs Switchboard itself,
asks every computer for its list and keeps an index of names, folders, sizes and the first and latest message of
each chat. History searches that index.

The text of a chat stays on its computer. When you select a row, Switchboard reads that chat's first message, its
latest messages, the last answer and its summary from the chat's computer, so that computer has to be
online for you to see them.

## Use History

### Open History

Press ++cmd+b++ (++ctrl+b++ on Windows and Linux), or select **History** in the footer of the board. History
opens as the tab next to the board.

### Search and filter the list

Type in **Search names, folders, prompts**. Every word you type has to match, in any order. A word can match a
chat's name, its folder, your first or latest message, its computer's name or its model.

The filters above the list narrow it further.

| Filter | Choices | Default |
|---|---|---|
| Computer | **All computers**, or one computer | **All computers** |
| Folder | **Every folder**, or one folder | **Every folder** |
| State | **All**, **Running**, **Quiet**, **Archived**, **Replaced** | **All** |
| Whose | **All chats**, **Your chats**, **Sent by Claude** | **All chats** |
| **One row per thread** | On or off | On |

The states mean:

| State | Meaning |
|---|---|
| **Running** | The chat is running now, whether Claude is working, waiting or idle |
| **Archived** | The chat was archived in the Claude app |
| **Replaced** | A newer chat continues it, after **Start fresh** or after it moved to another computer |
| **Quiet** | Every other chat, including one that is asleep. It wakes up when you open it |

A thread is a chat together with the newer chats that continued it. With **One row per thread** on, a thread
shows as one row for its newest chat that matches your search. **Sent by Claude** narrows the list to tasks that
chats sent to other computers.

The list loads a page at a time. **Show more** loads the next page, and **Refresh** reads the list again.

### Select a chat to read about it

Select a row. The details on the right show:

- **Where**, **State**, **Model**, **Size** and **Started**: the computer and folder, when it was last active,
  how much context it holds and how large its transcript is.
- **First message** and **Lately**: your first message and your latest ones.
- **Claude's last answer**.
- **Summary**: the summary Switchboard wrote for the chat, when there is one.
- **Additional history**: the earlier chats of its thread, newest first. Select one to open it the same way.

**Rename** changes the chat's name everywhere, and **Copy its id** copies the chat's id.

### Go back to the chat

| Button | What it does |
|---|---|
| **Open terminal** | Opens the chat's terminal, and wakes the chat up first if it's asleep. Double-clicking a row does the same. Under the button, **It's running** shows for a running chat, and **Re-reads 290k** says how much Claude would read again in one that isn't |
| **Start fresh** | Opens a new chat from a summary of this one. The old chat stays in History |
| **Open in Claude** | Opens the chat's page on claude.ai, when it has one |
| **Compact into one chat** | For a thread: writes one summary of all its chats and opens a new chat from it. The old chats stay |

**Compact into one chat** shows what it will cost before it starts. Select **See what it costs**, then confirm.

To choose between going back into a chat and starting fresh, see
[Resume or start fresh](resume-or-start-fresh.md).

## Codex chats

Chats from your Codex accounts are listed next to Claude's. Tasks run with `codex exec` aren't listed.

Chats you started outside Switchboard, in your own `~/.codex`, are left out. To list them too, turn on **Show chats from
your own Codex** in **Settings**, **AI and your Claude setup**. You can read them here, but not reopen them: go on with
one in a terminal with `codex resume`. Switchboard never changes that folder.

## Limitations

- **Start fresh** and **Compact into one chat** aren't there for Codex chats yet.
- A Codex chat has no cost, because Codex doesn't write one down.
- You can read a chat's messages and summary only while its computer is online. The list still shows the chat, and
  Switchboard says when the computer can't be reached.
- Search covers a chat's name, folder, first message and latest message, not every message in between.
- **Compact into one chat** reads the 40 newest chats of a thread.
- History can't delete a chat.

## Troubleshooting

### A chat is missing from the list

1. Clear the search field and set every filter back to its default.
2. Turn off **One row per thread**. The chat may be an earlier part of a thread, listed under **Additional
   history** of a newer chat.
3. Select **Refresh**. A computer that was offline adds its chats once it's back online.

### "Couldn't read the chat"

The chat's computer didn't answer. Check that it's online on the board, then select the row again.
