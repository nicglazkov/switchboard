---
description: Which folders Switchboard may open on each computer, the Claude folder, Anywhere in home, places added at a computer, the private folders that are never shown, and when Claude asks before working in a folder.
---

# Places and folders

<p class="sb-meta">Last validated: Nov 22, 2026</p>

This page explains which folders Switchboard may open on each of your computers, which it never shows, and when
Claude asks before working in a folder. Read it before you change a computer's folder settings.

A place is a folder on one of your computers that Switchboard may open: to start a chat in it, or to show it in
Files, the app's folder browser. Every computer has its own places and checks every request against them
before it answers, because a rule kept only in an app could be skipped by another app.

## The parts of a computer's disk

<figure class="sb-fig" markdown="0">
--8<-- "docs/diagrams/places-allowed.svg"
<figcaption>Figure 1. The Claude folder is always open. The rest of the home folder depends on one switch, private
folders never show, and a folder outside home has to be added at the computer.</figcaption>
</figure>

An app never names a folder by its full path. It names a folder under the Claude folder, a folder under the home
folder, or a folder under a place that was added by name. The helper, the small program that Switchboard runs
on each computer, turns that name into a real folder and refuses anything that falls outside the groups in the
figure.

## The start folder {#the-claude-folder}

The start folder (called the Claude folder in older versions) is the folder on a computer where new chats start unless
you pick another one. It's the first place in every list, and it's always open to the app.

You pick it for each computer in **Settings**, under **Computers**, on that computer's page. Until you pick one,
chats on that computer start in its home folder. A chat that starts inside the start folder starts without a
question.

## Allow home folder access {#anywhere-in-home}

**Allow home folder access** lets chats and Files use allowed folders in a computer's home folder, such as Documents,
Desktop or iCloud Drive. Private folders remain blocked. It's on for each computer unless you turn it off, in
**Settings**, under **Computers**, on that computer's page, in the group **Other folders**.

With it on, the computer's places also include **Home**, **Desktop**, **Documents**, **Downloads**, the usual code
folders (**Developer**, **Projects**, **Code**, **src** and **repos**) when they exist, and **iCloud Drive** on a
Mac. With it off, chats and Files stay in the start folder and the places added at that computer.

Settings can already move the Claude folder to any folder in home, so the switch only saves you from moving it
back and forth.

## Places added at a computer

A folder outside the home folder, such as a second drive, is reachable only as a place that someone added while
sitting at that computer. The home computer (the one of your computers that runs Switchboard itself) and the
apps can never add one. A place widens what every app can reach on that computer, so whoever is at its keyboard
decides.

You add a place with the helper's `places add` command and give it a short name. It then shows in that
computer's list under **Added on this computer**. See [Commands](../commands.md#sbpy-the-helper).

These settings are in one file on that computer. While Switchboard can't read it, because another program holds it
for example, the limits it last read stay in place. If it hasn't read them since it started, no chat starts there
until it can. After damage to the file, no chat starts there until the server has checked in again.

## Private folders

Some folders hold keys, tokens, mail and browser data. Switchboard never lists them and never opens them,
whatever an app asks for:

- Anything whose name starts with a dot, such as `.ssh`, `.aws`, `.config` and `.claude`, at any depth.
- `~/Library` on a Mac. The one exception is iCloud Drive, which lives inside it.
- `AppData`, `Application Data` and `Local Settings` on Windows.
- Anything behind a symbolic link. Links are never followed.

Files that look like keys or secrets, such as `id_rsa` or a name ending in `.pem`, are listed but never read.
For the full list, see [Files](../features/files.md).

## Trust for a folder Claude hasn't worked in

Claude Code asks before it works in a folder for the first time, and remembers the answer. Switchboard uses the
same answers.

Inside the Claude folder there's no question. Anywhere else, a chat starts without a question only in a folder
you already let Claude into, or in a folder inside one. For any other folder the app shows **Let Claude work in**
followed by the folder's name, and says what yes means: Claude can read and change the files there and run
commands there, in that folder and the ones inside it.

Saying yes records the same answer that accepting Claude Code's own prompt would, so Claude Code doesn't ask
again in its terminal. If you once said no to that folder in Claude Code, the app tells you, and it asks again
every time. It never opens that folder without asking.

OpenCode chats have one more question, also inside the Claude folder. A project can bring OpenCode settings of its own
(`opencode.json`, `opencode.jsonc` or a `.opencode` folder), and OpenCode starts the plugins and MCP servers in them right away. They
can do anything you can on that computer, and Switchboard can't ask you first. So say yes only if you trust who made the
project. Switchboard remembers the yes for that folder and asks again when those settings change.
GitHub Copilot chats ask the same way about Copilot's hooks and tool servers in a project, such as `.github/hooks`, `.mcp.json` and the helpers in `.claude/agents`. Such a hook
can also answer Copilot's questions for you.

Files shows where each folder stands before you start anything: **Claude can work here**, **Claude hasn't worked
here yet** or **You said no to Claude here before**.

## macOS privacy switches

On a Mac, macOS itself guards Desktop, Documents, Downloads and iCloud Drive. Each has a switch in System
Settings, under Privacy & Security, in Files and Folders, for the app that runs Claude Code on that Mac.

!!! note ""
    A place that macOS keeps closed says **No permission**. It doesn't show as an empty folder, and Switchboard
    can't turn the switch on for you.

To open a place that says **No permission**:

1. In Files, select **Open the switch on** followed by the Mac's name. System Settings opens at the right pane
   on that Mac's own screen.
2. At that Mac, turn the switch on.
3. Select **Check again**.

See [Privacy and security](../privacy.md).
