---
description: Open any Claude Code chat's terminal in the Switchboard app, whichever computer it runs on, next to your own shells, with tabs, groups, copy and paste, and files you drag in.
---

# Terminals

<p class="sb-meta">Last validated: Dec 26, 2026</p>

!!! note ""
    A chat's terminal needs a home computer with the hub installed. Your own shells work with any home computer.

This page covers the terminal tabs in the Switchboard desktop app. A tab holds either the terminal of a chat
(one Claude Code conversation), whichever of your computers it runs on, or a shell of your own on the computer
you're at.

## How it works

A chat runs on its own computer, and the tab in the app is a view of it. What you type goes to the chat, and
what the chat draws comes back.

<figure class="sb-fig" markdown="0">
--8<-- "docs/diagrams/term-keystroke.svg"
<figcaption>Figure 1. Keys go out and the screen comes back along the same path, through your home
computer.</figcaption>
</figure>

1. You press a key in a terminal tab. The app sends it to the home computer, the one of your computers that
   runs Switchboard itself.
2. The home computer passes the key to the chat's computer, where Claude Code receives it as if you had typed it
   there.
3. The chat's screen changes, and its computer sends the change to the home computer.
4. The home computer passes it to the app, and the tab redraws.

For how the computers reach each other, see [How the pieces fit](architecture.md).

Your own shells run on the computer you're at and never go through the home computer. They aren't on the
board, the app's main view of every chat, and they don't reopen the next time you start the app.

## Use terminals

On Windows and Linux, press ++ctrl++ where this page says ++cmd++. While a terminal has the keyboard there, add
++shift++ as well (++ctrl+shift+t++), because plain ++ctrl++ keys belong to the program in the terminal. See
[Keyboard shortcuts](shortcuts.md#in-a-terminal).

### Prerequisites

Before you can open a chat's terminal, you need to:

- Have the chat's computer on the board and online. See [Add your computers](machines.md).
- Run Switchboard on a Mac or Linux home computer, or on a Windows one installed with version 0.9.0 or later.
  A Windows home computer installed before that doesn't have the hub, the part that carries terminals. See
  [Install Switchboard](install.md#a-windows-server).

### Open a chat's terminal

Select a chat on the board, then choose where its terminal opens.

| What you do | Where the terminal opens |
|---|---|
| Press ++enter++, or double-click the card | A tab |
| Press ++shift+enter++ | A window of its own |
| Press ++alt+enter++ (++option+enter++ on a Mac) | A floating sheet over the board |
| Press ++cmd+o++, then type a few letters of a chat's name | A tab, for any chat |

A chat that is asleep wakes up first, in the background on its computer, and then its terminal opens. Typing
`exit`, `/exit`, `quit` or `/quit` on an empty line leaves the chat and closes the tab. The chat keeps running.

### Open your own shell

Press ++cmd+t++ to open your default shell on the computer you're at. The arrow beside **+** at the end of the tab
row lists every shell Switchboard found:

- On a Mac and on Linux: your login shell first, then the others listed in `/etc/shells`, such as zsh, bash and
  fish.
- On Windows: PowerShell 7 and Git Bash if they're installed, Windows PowerShell, Command Prompt, and one entry
  for each WSL distribution.

A shell you install while Switchboard is open is in the list the next time you open it.

A shell's tab says **This Mac** or **This PC** where a chat's tab names its computer. When the shell exits
cleanly, its tab closes.

While a program runs in the shell, closing its tab, floating sheet or window asks first on a Mac and on Linux.
Opening another terminal in the sheet moves that shell to a tab.

### Arrange tabs

Right-click a tab to open its menu.

| Menu item | What it does |
|---|---|
| **Star tab** | Keeps the tab first in the row. **Unstar tab** undoes it |
| **Rename chat** | Changes the chat's name everywhere |
| **Add to new group**, **Add to group** | Puts the tab in a group |
| **Move to a new window** | Gives the terminal a window of its own |
| **Show as a floating sheet** | Shows the terminal over the board |
| **Close tab** | Closes the tab. The item says in brackets what happens to the chat or the shell |

You can also drag a tab to reorder it, or drag it down out of the row to give it its own window. ++cmd+1++ shows
the board, ++cmd+2++ to ++cmd+8++ show the tabs in the row's order, and ++cmd+9++ shows the last one.

When the row is full it scrolls sideways. The **All tabs** button before **+** lists
every open tab, starred ones first, then each group under its name. Click a row to go to that tab, or its cross
to close it.

### Group tabs

1. Right-click a tab and select **Add to new group**. The group takes the next unused color: Blue, Red, Yellow,
   Green, Pink, Purple, Cyan or Grey.
2. Type the group's name on its chip and press ++enter++.
3. Click the chip to fold the group, and click it again to unfold it.

Right-click the chip to rename the group, pick another color, move it left or right, **Ungroup** it or **Close
group**. Groups are the same on every computer you use the app on. Which tabs are open, and which groups are
folded, stay on each computer.

### Rename a chat

1. Double-click a tab's title.
2. Type the new name.
3. Press ++enter++. ++esc++ puts the old name back.

The name changes everywhere the chat shows. See [Chats and what they cost](chats.md).

### Copy and paste

| To | Do this |
|---|---|
| Copy | Select text with the mouse. It's copied when you let go. ++cmd+c++ also copies on a Mac. ++ctrl+c++ copies while text is selected and interrupts the program when nothing is selected |
| Paste | Press ++cmd+v++ on a Mac, or ++ctrl+v++ on Windows and Linux |
| Copy or paste with the mouse | Right-click. It copies the selection, or pastes when nothing is selected |
| Paste an image | Paste as usual. The image is sent to the chat's computer, and its path there is pasted into the chat |

A program that uses the mouse gets your clicks and drags. Hold ++shift++ to select text and to right-click as
usual.

### Find text

Press ++cmd+f++ on a Mac, or ++ctrl+shift+f++ on Windows and Linux. In your own shell it looks through the lines the
terminal still has, up to 5,000 above the screen. In a chat it also looks through the older messages. See
[Find text in a chat](chats.md#find-text-in-a-chat).

### Drag files in

Drop a file on a chat's terminal to send it to the chat's computer. Switchboard copies the file there and pastes
its path into the chat. A file can be up to 20 MB, and folders can't be sent. **Attach** in the terminal does the
same through a file picker.

A file dropped on your own shell isn't copied anywhere. Switchboard types its path at the cursor.

## Change how terminals look {#look}

Open **Settings** and select **Terminal**.

| Setting | Choices | Default |
|---|---|---|
| Color scheme | Converge Dark, Converge Light, Tokyo Night, Tokyo Night Day, Nord, Dracula, Gruvbox Dark, Gruvbox Light, Solarized Dark, Solarized Light, GitHub Light, Catppuccin Latte, or **Match the app** | Converge Dark |
| **Default terminal** | Any shell found on this computer | The first shell in the list |
| **Text size** | 9 to 24 | 13 |
| **Cursor** | **Block**, **Bar**, **Underline** | **Block** |
| **Blink** | On or off | On |

Hover a color scheme to preview it in every open terminal. ++cmd+plus++ and ++cmd+minus++ change the text size
from inside a terminal, and ++cmd+0++ returns to the default.

The color scheme, cursor and blink are the same on every computer you use the app on. The default terminal and the
text size are kept on each computer.

Claude Code draws for a dark terminal. If you pick a light scheme, run `/theme` in Claude Code and pick a light
theme there too.

## Change what closing a tab does

Closing a chat's tab leaves the chat running, and you can open it again from anywhere. **Stop** on its card
ends it. To have a chat stop when its tab closes:

1. Open **Settings** and select **Terminal**.
2. Turn on **Stop a chat when its tab closes**. It's off by default and applies to this computer only.

With the setting on, closing a tab stops its chat once the reply is done. A chat set to **Keep running** stays
up, and **Close group** asks first when it would stop chats.

Closing your own shell always ends it. On a Mac and on Linux, Switchboard asks first when a program is still
running in the shell, and asks again if you quit the app. On Windows it can't tell, so it doesn't ask.

## Limitations

- A chat's terminal needs a Mac or Linux home computer, or a Windows one that has the hub. See
  [Prerequisites](#prerequisites). Without it you still get the board and your own shells.
- Only background chats open in the app. If a chat is open in a terminal on its own computer, you have to type
  into it there.
- A chat name can be in any language, with emoji and punctuation, up to 64 characters. It can't have line breaks or
  hidden characters. The iPhone app still takes English letters only.

## Troubleshooting

### The terminal says Reconnecting

The connection to the chat dropped. The chat itself is still running on its computer.

1. Wait. The terminal keeps trying on its own for about five minutes, and keeps what you could see and scroll
   back to.
2. To try right away, select **Reconnect now**, or press ++enter++ when you've typed nothing.

Keys you type while it reconnects are sent when it's back, if that happens within five seconds. After that
they're dropped and the bar says so, because the screen may have changed and an ++enter++ could land on
something you never saw. Text you paste waits the same way, in order with what you typed, up to about 250 KB. An
image or a file goes in once the terminal is back, and after a stopped chat starts, once it's ready for you to
type. When a paste can't be kept, a note over the terminal says so.

If the connection drops in the middle of a paste, the note **Paste cut off** shows once the terminal is back. The end
of the paste may be missing, so check it before you send.

### The screen looks wrong

Press ++cmd+shift+r++, or select **Redraw terminal** in the menu. Switchboard asks for a fresh copy of the
screen and draws it on a clean grid.

### "It's open in a terminal on" another computer

The chat is running in a terminal window on its own computer, not in the background. Type in it there, or select
**Open in Claude** when the chat has a page on claude.ai.
