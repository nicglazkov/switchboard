---
description: Files browses the folders on each of your computers from the Switchboard app, previews text files, and starts a chat in the folder you're looking at.
---

# Files

<p class="sb-meta">Last validated: Nov 22, 2026</p>

Files is a window in the Switchboard app that shows the folders on any of your computers without opening a
terminal there. You can read a text file, find the chats that work in a folder, and start a new chat in it.

![The Files window: places on the left, a folder's files in the middle, and the chats in that folder on the right](../screenshots/files-light.png){ .shot }
![The Files window: places on the left, a folder's files in the middle, and the chats in that folder on the right](../screenshots/files-dark.png){ .shot }

## How it works

Files shows what the helper on each computer reports. The helper is the small program on each computer that
reports its chats to the home computer, the one of your computers that runs Switchboard itself. It lists a
folder or reads the start of a file only when you ask for it. It doesn't copy anything to the home computer,
and it keeps nothing after you close the window.

The helper decides what to show. An app can name only a folder under one of that computer's places, and the
helper refuses hidden and private folders whatever the app asks for. See
[Places and folders](../concepts/places-and-folders.md).

## Use Files

### Prerequisites

The computer you want to browse has to be on the board and online. See [Add your computers](../machines.md).

### Open Files and pick a computer

1. Select **Files** in the footer of the board, or press ++cmd+k++ (++ctrl+k++ on Windows and Linux) and select
   **Files**. Files opens in a window of its own.
2. Pick the computer at the top of the sidebar.

### Pick a place and move through its folders

The sidebar lists the computer's places. A place is a folder that Switchboard may open on that computer.

| Place | When it shows |
|---|---|
| **Start folder** | Always |
| **Home**, **Desktop**, **Documents**, **Downloads** | While **Allow home folder access** is on for the computer, and the folder exists |
| **Developer**, **Projects**, **Code**, **src**, **repos** | The same, for the ones that exist in the home folder |
| **iCloud Drive** | The same, on a Mac |
| Places under **Added on this computer** | When someone added them at that computer |

The middle of the window lists the folder's folders first and then its files, with **Name**, **Size** and
**Changed**. Use the arrow keys to move and ++enter++ to open a folder. ++left++ or ++cmd+up++ goes to the folder
above.

Each folder also says whether Claude may work in it:

- **Claude can work here.**
- **Claude hasn't worked here yet. A new chat here asks you first.**
- **You said no to Claude here before. A new chat here asks again.**

### Preview a file

Select a file to read it on the right, or press ++space++ for a quick look. Files shows the first 64 KB of a
text file and says **Showing the start of the file** when there is more. A file that isn't text has no preview.

### Start or open a chat in the folder

- **New chat here** opens the new chat sheet with this computer and this folder already picked.
- **Chats in this folder** lists up to six chats that work in the folder, each with **Open terminal**. A line
  under them says how many more there are.
- **Paste the path** puts the selected file's path into one of those chats, in quotes when the path has a space.
  If the chat's terminal doesn't open within a couple of minutes, nothing is pasted and a notice shows the path.

## What Files never shows or opens

| What | What Files does |
|---|---|
| Files and folders whose names start with a dot, such as `.ssh`, `.config`, `.env` and `.claude` | Never listed |
| `~/Library` on a Mac, except iCloud Drive | Never listed |
| `AppData`, `Application Data` and `Local Settings` on Windows | Never listed |
| Symbolic links | Never listed and never followed |
| Files that look like keys or secrets | Listed, but never opened |

A file looks like a key or a secret when:

- its name starts with `id_rsa`, `id_dsa`, `id_ecdsa` or `id_ed25519`;
- its name ends in `.key`, `.pem`, `.p8`, `.p12`, `.pfx`, `.jks`, `.keystore`, `.kdbx`, `.ovpn`, `.asc` or `.gpg`;
- its name contains `secret`, `credential`, `password` or `token`;
- its contents start like a private key, whatever its name.

The computer that holds the files enforces these rules. If the app enforced them, another app could skip them.

## Limitations

- Files only reads. It can't edit, move, delete, upload or download a file.
- A folder lists up to 400 folders and 400 files.
- A folder outside the home folder shows only if someone added it as a place at that computer.
- You can't browse a computer that is offline.

## Troubleshooting

### A place says No permission

macOS hasn't let the helper read that folder.

1. Select **Open the switch on** followed by the Mac's name.
2. Turn the switch on at that Mac.
3. Select **Check again**.

See [Places and folders](../concepts/places-and-folders.md).

### A place says Missing

The folder was moved or renamed on that computer, or it's on a drive that isn't plugged in. Plug the drive in, or
select **Open start folder**.

### Only the start folder shows

**Allow home folder access** is off for that computer. Select **Open Settings** in Files and turn it on, or keep it off
and add the folders you need as places at that computer.

### A folder looks empty

Files says **This folder is empty** when everything in it is hidden, because dot files and private folders
don't show. On a Mac, a folder you haven't given permission for can also look empty, and Files says so.

## Files on iPhone

In Quick chat with **Auto** selected, tap **Attach files**. Pick **Photos and videos** or **Files**, then choose an online computer for the upload. You can also tap **Choose computer** first. Your message and folder stay in place. Check both before starting the chat.

When you return to Files, you may see a saved folder list while it refreshes. If the refresh fails, **Showing saved folder** means the contents may have changed on the computer.

With a keyboard, move between tabs with **Command+Shift+[** and **Command+Shift+]**. Press **Command+Shift+F** to open Files. From a chat, it uses the chat’s folder when known. From Chats, it uses the current computer filter. You can also search for “current folder” when the chat has a known folder.
