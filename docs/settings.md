---
description: Every section and setting in Switchboard's Settings window, with what each one does, its default, and whether it applies to every computer or only the one you're at.
---

# Settings

<p class="sb-meta">Last validated: Dec 1, 2026</p>

This page lists every section and setting in the Settings window of the Switchboard desktop app, with each
default. Press ++cmd+comma++ (++ctrl+comma++ on Windows and Linux) to open Settings.

Most settings are kept on the home computer, the one of your computers that runs Switchboard itself, so they're
the same on every computer you use the app on. A setting that is kept on one computer says **This computer
only** in the app, and in the tables on this page. Settings calls the home computer the **server**.

## Sections

| Group | Section | What it holds |
|---|---|---|
| **General** | [**Appearance**](#appearance) | Light or dark |
| | [**Notifications**](#notifications) | What reaches you, on this computer and on an iPhone |
| **Chats** | [**Chats**](#chats) | Summaries, saved setups, **Put idle chats to sleep** |
| | [**Context window**](#context-window) | Where long chats are compacted |
| | [**Terminal**](#terminal) | Colors, shell, text size, cursor |
| | [**Budget**](#budget) | The daily budget and the hard limit |
| **Claude** | [**Library**](#library) | Your shared skills and MCP servers |
| | [**Chrome**](#chrome-machine) | Which computers have Claude in Chrome |
| | [**AI and your Claude setup**](#ai-and-your-claude-setup) | The opt-in features |
| **Home computer** | [**Devices**](#devices) | Paired computers and phones |
| | [**Server**](#server) | The home computer |
| **Computers** | [**Computers**](#computers) | Your computers and their folders, with a line for each computer under it |
| Bottom of the sidebar | [**Updates**](#updates) | New versions of the app |
| | [**About**](#about) | The version, the log and the licenses |

## Appearance

| Setting | Choices | Default | Applies to |
|---|---|---|---|
| **Theme** | **Light**, **System**, **Dark** | **System** | Every computer, and the iPhone app |

++cmd+shift+l++ switches between light and dark from anywhere.

## Notifications

| Setting | Group | Default | Applies to |
|---|---|---|---|
| **When a chat needs you** | **On this Mac**, or **On this computer** | On | This computer only |
| **Held messages** | **On your iPhone** | Off on a new home computer | Every iPhone |
| **Finished tasks** | **On your iPhone** | Off on a new home computer | Every iPhone |
| **Hard limit** | **On your iPhone** | Off on a new home computer | Every iPhone |
| **Quiet hours** | **On your iPhone** | Off, 22:00 to 07:00 | Every iPhone. Questions on your computers wait too, while **Questions** is on |
| **Hide text** | **On your iPhone** | Off | Every iPhone |

Setup asks about phone notifications, with one answer for all of them. Home computers from before setup asked keep
what they had, which was on unless you turned it off. The desktop switch starts off if you set up the home computer
from the app and leave it off there.

The iPhone switches do nothing until the home computer has a push key. Until then the page says **iPhone
notifications aren't set up**. See [Notifications](features/notifications.md).

**Phones that aren't paired** lists the phones that get notifications or widget updates and aren't on the list of
paired devices: ones that connect by address, and old ones. It shows only when there are any. A phone that gets
both has a row for each. **Remove** asks you to click again, and stops what that row names. If the app is still in
use, it signs up again the next time it opens. Removing a paired phone under [Devices](#devices) stops its
notifications too.

## Chats

| Setting | Choices | Default | What it does |
|---|---|---|---|
| **Who writes them**, under **Summaries** | **Opus**, **Sonnet** | **Opus** | The model that writes the summary when a chat starts fresh or a thread is compacted. Opus is the most careful. Sonnet is quicker and uses less of your plan |
| **Saved setups** | **Remove** for each | None saved | The setups you saved when starting a chat: a model, effort, mode and flags. **Remove** asks you to click again |
| **Put idle chats to sleep** | **Never**, **30 minutes**, **2 hours**, **6 hours**, **1 day** | **30 minutes** | Puts a chat that finished its reply to sleep, at most this long after its cache went cold. It goes sooner when its computer is short of memory, once the desktop app reports unsent text. Open it to start it again, or reply to it |
| **Put chats with a leftover command to sleep** | **Never**, **6 hours**, **1 day**, **3 days**, **1 week** | **1 day** | Puts a chat to sleep after this long when only a leftover command keeps it up, such as a dev server nobody uses. A small model checks first that the command isn't in use. Needs **Check before putting a chat to sleep** |

**Put idle chats to sleep** applies to every computer. It leaves alone a chat that is working, running a
command that is in use, running a scheduled task, starred, set to **Keep running**, attached to a terminal,
or at a permission prompt or a question with buttons. A chat whose finished reply ends with a question sleeps with the
question kept. A tab that is open in the tab row but isn't the
one in front doesn't keep its chat up. See [Tidy up](features/tidy-up.md).

## Context window

**Compact long chats at** is a slider. It sets how much of a long chat Claude Code keeps word for word before
it compacts the chat, which means replacing the older part with a summary. The same value goes to every computer
and covers every model.

| Stop | Name | What it means |
|---|---|---|
| **150k** | Lean | Chats stay small, so coming back to a cold one costs the least. Compacts soonest |
| **200k** | Standard | The size of a model's window before the 1M models |
| **300k** | Balanced | The recommended value, and the default once the setting is on |
| **500k** | Long memory | Half a million tokens stay word for word, and a cold chat that size re-reads all of it |
| **Default** | Claude Code's default | Switchboard sets nothing, and Claude Code compacts where it normally would |

The setting is off on a newly installed home computer. A model with a smaller window than the value compacts
at its own window, so one value is safe for every model. To give each model its own window, pick **Default**
and use `/autocompact` in Claude Code.

**Follows from this** shows two values that move with the slider:

- **Context meters fill at** the value, or the model's window when that is smaller.
- **Start fresh is suggested from** nine tenths of the value: 270k at 300k.

**On each computer** lists what every computer has. Switchboard writes `CLAUDE_CODE_AUTO_COMPACT_WINDOW` to a
computer's Claude Code settings only where you haven't set a compact window yourself, and changes or removes
only what it wrote.

| Line | What it means |
|---|---|
| **Set on this computer: 500k, left alone.** | You set a window there yourself. The slider never touches it |
| **Older helper** | That computer's Switchboard helper is too old to take the setting. Update it there |
| **Offline. Changing to 300k when it is back.** | The computer follows when it's online again |

A chat picks the value up the next time it starts.

## Terminal

| Setting | Choices | Default | Applies to |
|---|---|---|---|
| Color scheme | Twelve schemes, or **Match the app** | Converge Dark | Every computer |
| **Default terminal** | Any shell found on this computer | The first in the list | This computer only |
| **Text size** | 9 to 24 | 13 | This computer only |
| **Cursor** | **Block**, **Bar**, **Underline** | **Block** | Every computer |
| **Blink** | On or off | On | Every computer |
| **Stop a chat when its tab closes** | On or off | Off | This computer only |

See [Terminals](terminals.md#look).

## Budget

| Setting | Range | Default | What it does |
|---|---|---|---|
| **Daily budget** | A percent of your weekly limit | 14.3%, which spreads the week evenly over 7 days | Switchboard tells you when a day goes over it, and a chat tells you once a day |
| **5-hour cap** | A percent of the 5-hour window | Off | The same, for the 5-hour window |
| **Hard limit** | On or off | Off | Blocks new messages and stops background chats that are working when a limit is reached. Open a stopped chat to start it again |
| **Daily limit**, under **Hard limit** | A percent of the week for each day | 20% | The share of the week that triggers the hard limit |
| **5-hour limit**, under **Hard limit** | A percent of the 5-hour window | Off | The share of the 5-hour window that triggers the hard limit |
| **Continue every chat at the reset** | On or off | Off | A chat of yours that stops at a plan limit carries on by itself after the reset. See [Continue a chat at the reset](features/daily-budget.md#continue-a-chat-at-the-reset) |

The minus and plus buttons move to whole numbers. When the hard limit has been reached, the page says so and
offers **Lift for today**, which holds until midnight. **Undo** puts the limit back.

See [Daily budget](features/daily-budget.md) and [Usage and budget](usage.md).

## Library

The library holds the tools you built (skills and MCP servers), kept on the home computer so a chat on any
computer can use them.

| Control | What it does |
|---|---|
| **Import...** | Adds a skill or an MCP server that one of your computers already has |
| **New tool...** | Starts a chat that builds a tool and publishes it |
| **On for every new chat** | Off by default. New chats on every computer start with the tool |
| **Include in Auto** | On by default. Chats that start with Auto tools get the tool |
| **When to use** | One line that tells Claude when to reach for the tool |
| **Keys it needs** | The names of the tool's keys. **Set key...** saves a value on one computer |
| **Computers** | Which computers have the tool, and which version |
| **Versions** | Every version, with **Make latest** to go back |
| **Delete** | Removes the tool from every computer and every chat. Asks you to click again |

See [Library](features/library.md).

## Chrome {#chrome-machine}

This section has no settings. It lists which of your computers have Chrome, the Claude in Chrome extension and a
live connection to it, for chats that use [Claude in Chrome](https://claude.ai/chrome).

Each chat picks its own Chrome computer, in the **Claude in Chrome** line when you start it or in the chat's
details. **Start fresh** and **Continue** keep that choice.

## AI and your Claude setup

Everything here is off on a newly installed home computer until you turn it on. Setup goes through these too, and
you can run it again with `switchboard setup`.

An earlier version turned most of these on by mistake. If your home computer may have been set up then, the desktop app
asks once if you want to keep them on. Nothing changes until you answer, and closing the question isn't an answer. It
waits under **Notices** at the bottom of the window. When an update adds a setting here, the app says so once.

| Setting | Group | What it does when on |
|---|---|---|
| **Summarize waiting chats** | **Sends chat text to Claude** | Uses your Claude plan to sum up what a waiting chat is asking. Its last message, the command it's waiting to run and what it says it needs go to Claude. When off, the card shows the chat's own words |
| **Name new chats** | **Sends chat text to Claude** | Uses your Claude plan to name a new chat from its first message. When off, a new chat is named from its first few words |
| **Let Claude pick for Auto** | **Sends chat text to Claude** | Uses your Claude plan to pick a computer for tasks sent to Auto. The task and the folder you picked go to Claude, with what it can choose from: each computer's name, system, processor, graphics card, total and free memory, tools, connected phones, repository folders, how many chats are working on it, and what you wrote that it can do. When off, Auto goes by rules |
| **Check before putting a chat to sleep** | **Sends chat text to Claude** | Uses your Claude plan to let a small model check before Switchboard puts a chat to sleep: whether the leftover command that keeps it up is in use, and whether a chat with a scheduled task needs you. At most once a day for each chat, this goes to Claude. For a leftover command: how long the chat has been idle, and each running program's number, command line, running time, processor use and open ports, with the names and last lines of the output files. For a scheduled task: its text, schedule and past runs, when the chat started, the chat's last messages and its recent tool errors. When off, such chats are left running |
| **Subagent model rule** | **Changes to each computer's Claude setup** | Adds a short rule to `~/.claude/CLAUDE.md` on each computer: Haiku for single lookups, Sonnet for search and reading, the default model for design and code |
| **Explore agent on Sonnet** | **Changes to each computer's Claude setup** | Writes `~/.claude/agents/Explore.md` on each computer, so the Explore agent runs on Sonnet and only reads. Your own `Explore.md` is left alone |
| **Share context between Claude and Codex** | **Changes to each computer's Claude setup** | A Codex chat starts with your Claude Code instructions, memory and skills for its folder, and a Claude Code chat with your Codex ones. Nothing is copied or changed. See [Shared context](features/shared-context.md) |
| **Show chats from your own Codex** | **Changes to each computer's Claude setup** | Lists the Codex chats you started outside Switchboard, in `~/.codex`, in History. Switchboard only reads them. See [History](features/history.md#codex-chats) |

Turning a setup change off removes only what Switchboard added. Where long chats are compacted is also a change
to each computer's Claude Code settings. See [Context window](#context-window).

See [Privacy and security](privacy.md).

## Computers

The section lists every computer Switchboard watches, in board order. You can rename, reorder and remove
computers here, and **Add a computer**. See [Add your computers](machines.md). Open a computer for its own
page.

| Group | Setting | Default | What it does |
|---|---|---|---|
| **About this computer** | **Rename** | The name it was added with | Changes the name shown on the board. Its **Id** never changes |
| **Agents** | **Install**, **Update**, **Sign in** | | Installs, updates or signs in to Claude Code, Codex, Antigravity, OpenCode and GitHub Copilot CLI on that computer, in a terminal tab. Install and Update show the command first, and ask when chats are running there |
| **Agents** | **Several computers** | | Opens the window that installs an agent on the computers you pick and signs in to each from this one. It's there once you have two computers |
| **Agents** | **Google Antigravity chats** | Off | Starts and follows chats with Google's Antigravity, on all your computers. A Windows computer has to be linked with the node for this, because SSH can't use its sign-in. When you turn it off, Antigravity chats stay in the list but take no new messages. A running answer goes on, but any question it asks gets a no. Messages that already wait in a chat still go out |
| **Agents** | **OpenCode chats** | Off | The same for [OpenCode](https://opencode.ai), on macOS and Linux. It needs OpenCode 2.6.7 or newer. It has free models, so it works without a sign-in. **Add a provider** opens OpenCode's own sign-in in a terminal tab. A folder with OpenCode settings of its own can start programs, so you're asked before the first chat there and again when those settings change. A rule of your own such as `git *` counts for a single command: a line with several, or one that sends its output somewhere, ends the chat |
| **Agents** | **GitHub Copilot chats** | Off | The same for [GitHub Copilot CLI](https://github.com/github/copilot-cli), on macOS and Linux. It needs version 1.0.129 or newer, and a GitHub sign-in or [a model of your own](https://docs.github.com/en/copilot/how-tos/copilot-cli/customize-copilot/use-byok-models). It hasn't been tried with a GitHub account yet. **Sign in** opens Copilot's own sign-in in a terminal tab. A folder with Copilot settings of its own is asked about, as with OpenCode. A chat doesn't start where you told Copilot earlier that it needn't ask, and it says which file to change. Copilot's own commands, such as `/allow-all`, aren't sent |
| **Claude folder** | **Choose**, **Type a path** | Not picked, so chats start in the home folder | Sets where new chats start on that computer |
| **Beyond the Claude folder** | **Anywhere in home** | On | Lets chats and Files use any folder in that computer's home folder. Claude still asks before it works in a folder for the first time |
| **Capabilities** | **Let Auto send work here** | | Lets Auto count this computer in, with the tools Switchboard found there |
| **Capabilities** | **This computer can also do** | Empty | Anything detection missed, in your own words. Auto reads these too |
| **MCP servers** | **Add to library** | | Shares one of that computer's MCP servers with every computer. Only names and commands show, and secrets never leave the computer |
| | **Remove this computer** | | Switchboard stops watching it. Its chats and files stay on it. Asks you to click again |

For the Claude folder and the places beyond it, see [Places and folders](concepts/places-and-folders.md).

## Devices

The section shows on the home computer, and on any computer that is paired with one. Use it to turn device
keys on, pair a computer or a phone, and remove one. A device key is the key pair that identifies one device to
your home computer. See [Device keys and pairing](concepts/device-keys-and-pairing.md).

| Control | What it does |
|---|---|
| **Add a device** | Makes a code, a link and a QR code for one device. They work once, for ten minutes |
| **Copy code**, **Copy link** | Copies what you carry to the other device |
| **Pair this computer** | On a computer that connects by address, gets a code from the home computer and uses it, with nothing to type |
| **Paired devices** | Every device the home computer accepts, with whether it is connected. **Remove** takes one off the list |
| **While the home computer is away** | On a paired computer: its copy of the list, with **Block** and **Unblock** for each device |

See [Pair a computer](features/pair-a-computer.md#pair-from-the-desktop-app) and
[When the home computer is away](features/when-home-is-away.md).

## Server

The section shows the home computer's version, whether each of its parts is running, free disk space and
logs.

| Control | What it does |
|---|---|
| **Check now** | Looks for a newer version of the home computer's software |
| **Update server** | Installs it, when one is ready |
| **Restart the server** | Restarts Switchboard on the home computer. Asks you to click again |
| **Show logs** | Shows what the home computer has been doing |
| **Copy details** | Copies the version, the system and how it runs, for a bug report |
| **Server addresses** | This computer only. The addresses this app tries when it looks for the home computer. You can add one and remove any |

See [Updates](updates.md) and [Install Switchboard](install.md).

## Updates

| Control | What it does |
|---|---|
| **Check now** | Looks for a new version of the app now. The app also checks on its own once a day |
| **Try it again** | Offers a version again after it was rolled back because it didn't start |
| **Keep model notes up to date** | Lets the home computer look for newer [model notes](#model-notes) once a day. On unless you turn it off |

Updates never change your settings or what you chose when you set Switchboard up. A build that can't update
itself says so here. See [Updates](updates.md).

## Model notes {#model-notes}

The notes on what each model is good and bad at come with the home computer's software. Once a day the home computer also
looks for newer ones and fetches one public file from GitHub:

`https://raw.githubusercontent.com/nicglazkov/switchboard/model-notes/v1/model_notes.json`

The request says nothing about you, your computers or the models you use. A file that is damaged, too big or older than
the last one is ignored.

To turn the daily look off, open **Settings**, then **Updates**, and switch off **Keep model notes up to date**. The notes
the home computer has stay. The switch isn't there while the home computer runs a version that doesn't know it.

## About

**About** opens a window of its own with the version and build, **Copy version info**, **What's new**, **Show
log**, **Copy diagnostics** and **Open source licenses**.
