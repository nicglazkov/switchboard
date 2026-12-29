---
description: Every section and setting in Switchboard's Settings window, with what each one does, its default, and whether it applies to every computer or only the one you're at.
---

# Settings

Desktop 0.9.38 and [iPhone 1.23](#iphone-settings).

This page lists every section and setting in the Settings window of the Switchboard desktop app, with each
default. Press ++cmd+comma++ (++ctrl+comma++ on Windows and Linux) to open Settings.

Most settings are kept on your home computer (the computer running the Switchboard server), so they're the same on every computer you use the app on. A setting that is kept on one computer says **This computer only** in the app, and in the tables on this page. **Server** in Settings refers to the Switchboard software running on your home computer.

## Sections

| Group | Section | What it holds |
|---|---|---|
| **General** | [**Appearance**](#appearance) | Light or dark |
| | [**Notifications**](#notifications) | What reaches you, on this computer and on an iPhone |
| | [**Projects**](#projects) | Which folders belong together |
| **Chats** | [**Chats**](#chats) | Summaries, saved setups, **Put idle chats to sleep** |
| | [**Context window**](#context-window) | Where long chats are compacted |
| | [**Terminal**](#terminal) | Colors, shell, text size, cursor |
| | [**Budget**](#budget) | The daily budget and the hard limit |
| **Agents and tools** | [**Library**](#library) | Your shared skills and MCP servers |
| | [**Shared files**](#shared-files) | Instructions, rules and saved agents |
| | [**Chrome**](#chrome-machine) | Which computers have the Claude in Chrome connector |
| | [**AI and agent settings**](#ai-and-your-claude-setup) | Optional AI features and agent settings |
| **Home computer** | [**Connections**](#connections) | How paired devices reach home |
| | [**Devices**](#devices) | Paired computers and phones |
| | [**Server**](#server) | The home computer |
| **Computers** | [**Computers**](#computers) | Your computers and their folders, with a line for each computer under it |
| Bottom of the sidebar | [**Updates**](#updates) | New versions of the app |
| | [**About**](#about) | The version, the log and the licenses |

## Appearance

| Setting | Choices | Default | Applies to |
|---|---|---|---|
| **Theme** | **Light**, **System**, **Dark** | **System** | Shared across your devices; **System** follows each device's appearance |
| **Chat icons** | Show or hide | Show | This computer only. Hiding sends nothing. Choosing a new icon on a chat sends the icon and chat ID to the server |
| **Text size** | 100%, 115%, 130%, 150% | 100% | This computer only. Changes interface text without sending a preference to the server |
| **Seasonal themes** | Off, Automatic, Spring, Summer, Autumn, Winter | Off | This computer only. Changes the app and harbor. The preview and date check run locally |
| **Hemisphere** | Northern or Southern | Northern | Used with Automatic. Changes the season by six months. No location is requested or sent |

The desktop follows supported system motion settings. Screen reader labels do not require a separate account or send text to a speech service. See [Desktop controls](features/desktop-chat.md).

++cmd+shift+l++ switches between light and dark from anywhere.

## Notifications

| Setting | Group | Default | Applies to |
|---|---|---|---|
| **Desktop alerts** | **On this computer** | On | This computer only. Alerts appear for waiting chats and finished tasks while Switchboard is open in the background |
| **Keep alerts on when I close the window** | **On this computer** | Off | Minimizes the app and keeps its connection open. The local menu bar or tray item gets a count of chats that need you. Quit stops alerts |
| **Questions** | **On your iPhone** | Off on a new home computer | Every iPhone (and delays desktop question alerts during quiet hours when on) |
| **Finished chats** | **On your iPhone** | Off on a new home computer | Every iPhone (for your own chats that worked for at least 5 minutes) |
| **Held messages** | **On your iPhone** | Off on a new home computer | Every iPhone |
| **Finished tasks** | **On your iPhone** | Off on a new home computer | Every iPhone (includes scheduled-task alerts) |
| **Notify me about sub-chats too** | **On your iPhone** | Off | Every iPhone and computer. Off, sub-chats report to the chat that started them and send no alerts |
| **Messages between chats** | **On your iPhone** | Off | Every iPhone and computer. Sends an alert each time one chat writes to another. Turning it on asks a second time |
| **Hard limit** | **On your iPhone** | Off on a new home computer | Every iPhone (for both daily and 5-hour hard limits) |
| **Quiet hours** | **On your iPhone** | Off, 22:00 to 07:00 | Every iPhone, using your home computer's time zone. Alerts are skipped during quiet hours; pending questions wait until quiet hours end, including on your computers when **Questions** is on |
| **Hide text** | **On your iPhone** | Off | Every iPhone. Replaces titles and text and removes computer names from links before sending iPhone alerts. Computer alerts still show them |

A fresh home starts with phone alerts off. Saying yes in setup turns on questions and held messages. Finished chats, finished tasks and hard limits need separate choices. The server saves those choices. Alerts can include titles and message text unless you hide them. [Activity](features/scheduled-work.md#catch-up-in-activity) keeps its own shared read state and never sends alerts.

iPhone delivery needs either an Apple push key on your home computer or a configured push gateway. Notification
preferences also control desktop alerts independently of iPhone delivery. Until iPhone alerts are set up, the page
says **iPhone notifications aren't set up**. See [Notifications](features/notifications.md).

**Phones that aren't paired** lists unpaired phones that receive notifications or widget updates (ones that connect by
address, or older versions). It shows only when there are any. Notifications and widget updates are listed as
separate registrations; **Remove** stops only what that row names. If the app is still in use, it registers again
the next time it opens. Removing a paired phone under [Devices](#devices) stops its notifications too.

## Projects

The board starts grouped by computer. **Projects** on the board groups chats locally using project IDs from the server. Switching views sends no files.

In **Settings > Projects**, review matches between folders. **Join another project**, **Join here**, **Keep separate**, **Split off this folder** and **Undo last join** send the relevant project or folder choices to the server. These decisions affect all devices. No files move. **Prepare** on the board is a separate, manual [review of setup commands](features/working-together.md#prepare-a-copy).

## Chats

**Quick chat** can reuse the last computer, folder, agent, account, model and effort saved locally. There is no previous choice on first use. Check the destination before sending.

A supported terminal chat opens in Terminal first. Choosing **Chat** saves the view on this computer and requests the conversation. **Voice** starts only when opened. Its **Talk or pause** shortcut is F6 by default, with F7 and F8 available. The key choice stays here. Recognized words go to the server. Audio stays on the computer.

No schedules exist until someone creates one. The home computer saves the instructions, folder, agent and times. Missed starts are skipped by default. [Scheduled work](features/scheduled-work.md) can start a new chat without another prompt. Switching accounts at a limit always requires confirmation.

| Setting | Choices | Default | What it does |
|---|---|---|---|
| **Who writes them**, under **Summaries** | **Opus**, **Sonnet** | **Opus** | The Claude model that writes the summary when a chat starts fresh or a thread is compacted. Switchboard sends a shortened copy of the conversation to Claude, using your Claude plan |
| **Saved setups** | **Remove** for each | None saved | The setups you saved when starting a chat: a model, effort, mode and flags. **Remove** asks you to click again |
| **Put idle chats to sleep** | **Never**, **30 minutes**, **2 hours**, **6 hours**, **1 day** | **30 minutes** (automatic sleep waits until setup is finished on a new installation) | Puts a chat that finished its reply to sleep, at most this long after its cache expires. It can sleep sooner when its computer is short of memory, once the desktop app reports unsent text. Opening a sleeping chat lets you read it and choose how to resume, or send a message depending on the agent |
| **Put chats with unused commands to sleep** | **Never**, **6 hours**, **1 day**, **3 days**, **1 week** | **1 day** | Puts a chat to sleep after this long when only an unused command keeps it up, such as a dev server nobody uses. Requires **Check unused commands and scheduled tasks**, which uses your Claude plan. Chats stay open if the command is busy or the check fails |
| **Let chats start other chats**, under **Sub-chats** | On or off | On | Whether a chat may start another chat next to it. You can always start one yourself |
| **Working at a time**, for one chat, on one computer and on all | 1 to 1000, **No limit** | 100, 100 and 100 | How many sub-chats work at once. Each sub-chat uses its account's plan or API credit. Current work continues. At the limit, sent tasks wait in line and a new sub-chat must be requested again. See [Chats sent by Claude](features/chats-sent-by-claude.md#how-many-work-at-a-time) |
| **Tasks in line**, for one chat and for all | 1 to 1000, **No limit** | 100 and 300 | How many tasks past a limit can wait |

**Put idle chats to sleep** applies to every computer. It leaves alone a chat that is working, running a
command that is in use, running a scheduled task, starred, set to **Keep running**, attached to a terminal,
or at a permission prompt or a question with buttons. A chat whose finished reply ends with a question sleeps with the
question kept. A tab that is open in the tab row but isn't the
one in front doesn't keep its chat up. See [Tidy up](features/tidy-up.md).

## Context window

**Compact long chats at** is a slider. It sets when Claude Code summarizes older messages on computers where you
haven't set your own limit. Smaller model windows and your own local settings still apply. Saving this setting sends
no chat text and uses none of your plan; later summaries and rereading a chat can use your plan.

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
| **Older helper** | That computer's helper only supports the 300k setting or doesn't report its state yet. Update the helper there |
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
| **Stop a chat when its tab closes** | On or off | Off | This computer only. Stops supported background chats after their last tab closes and their reply finishes; **Keep running**, chats open elsewhere, and Antigravity, OpenCode and GitHub Copilot chats are excluded |

See [Terminals](terminals.md#look).

## Budget

| Setting | Range | Default | What it does |
|---|---|---|---|
| **Daily budget** | A percent of your weekly limit | 14.3%, which spreads the week evenly over 7 days | Switchboard tells you when a day goes over it, and each chat mentions it once a day |
| **5-hour cap** | A percent of the 5-hour window | Off | The same, for the 5-hour window |
| **Hard limit** | On or off | Off | Blocks new messages and tries to stop working background chats on eligible online computers once a day when a limit is reached. Some chats may keep running. Open a stopped chat to start it again |
| **Daily limit**, under **Hard limit** | A percent of the week for each day | 20% | The share of the week that triggers the hard limit |
| **5-hour limit**, under **Hard limit** | A percent of the 5-hour window | Off | The share of the 5-hour window that triggers the hard limit |
| **Continue my chats after a plan limit resets** | On or off | Off | After a known plan reset, Switchboard can send a message to eligible chats you started on online computers so they continue, subject to your budget and queue limits. The message uses your account. Does not automatically continue chats stopped by Switchboard's hard limit (you can schedule those individually). See [Continue a chat at the reset](features/daily-budget.md#continue-a-chat-at-the-reset) |

The minus and plus buttons move to whole numbers. When the hard limit has been reached, the page says so and
offers **Lift for today**, which holds until midnight. **Undo** puts the limit back.

See [Daily budget](features/daily-budget.md) and [Usage and budget](usage.md).

## Library

The library holds the tools you built (skills and MCP servers), kept on the home computer so a chat on any
computer can use them.

| Control | What it does |
|---|---|
| **Import...** | Imports a skill or MCP server from one of your computers to the Library. Skill imports skip files that may contain keys; MCP imports can copy the command, related code or a supported address while keeping environment values on the original computer |
| **Build a tool** | Starts a Claude Code chat with your tool's name and description to build, test and publish it to the Library, using your Claude account's plan or API credit |
| **On for every new chat** | Off by default. New chats on every computer start with the tool. When off, you can still attach it or include it through Auto |
| **Include in Auto** | On by default. Auto can include the tool unless required keys are missing. When off, Auto skips it unless **On for every new chat** is on |
| **When to use** | One line that tells Claude when to reach for the tool |
| **Keys it needs** | The names of the tool's keys and whether they are set. **Set key** stores the value locally in Keychain, Windows Credential Manager or Linux Secret Service. The value stays on the computer running the tool |
| **Computers** | Which computers have the tool, and which version |
| **Versions** | Every version, with **Use this version as latest** to go back |
| **Delete** | Removes the tool and all versions from the Library. Running chats keep their copy until they end; offline computers remove it when they reconnect |

See [Library](features/library.md).

## Shared files

Each eligible file starts at **Only here**. Opening or refreshing this page sends eligible file contents from online helpers to the home computer, even for **Only here** files. The setting controls copying to other computers. Choosing **Shared** saves that choice on the home computer. It does not start a background sync.

Preview shows the differences between copies. **Apply** writes the reviewed changes to the chosen computers and saves backups. **Undo** uses those backups. Check the text for private information. [Shared files](features/working-together.md#share-instruction-files) is separate from sharing instructions between Claude Code and Codex on one computer.

## Chrome {#chrome-machine}

This section has no settings. It checks whether Chrome, the Claude Code native connector and an active connection
are detected on each computer, for chats that use [Claude in Chrome](https://claude.ai/chrome). It doesn't inspect
browser profiles, history, cookies or sign-ins, and uses none of your plan.

Each chat picks its own Chrome computer, in the **Claude in Chrome** line when you start it or in the chat's
details. **Start fresh** and **Continue** keep that choice.

## AI and agent settings {#ai-and-your-claude-setup}

Everything here is off on a newly installed home computer until you turn it on. Setup goes through these too, and
you can run it again with `switchboard setup`.

An earlier version turned most of these on by mistake. If your home computer may have been set up then, the desktop app
asks once if you want to keep them on. Nothing changes until you answer, and closing the question isn't an answer. It
waits under **Notices** at the bottom of the window. When an update adds a setting here, the app says so once.

| Setting | Group | What it does when on |
|---|---|---|
| **Summarize waiting chats** | **Features that use your Claude plan** | Sends a waiting chat's last message, the command waiting for permission and what the chat says it needs to Claude to explain what it needs. Uses your Claude plan. When off, the card shows the chat's own words |
| **Name new chats** | **Features that use your Claude plan** | Sends a new chat's first message to Claude to suggest a name. Uses your Claude plan. When off, a new chat is named from its first few words |
| **Let Claude choose a computer for Auto** | **Features that use your Claude plan** | Sends Claude the first 4,000 characters of your task, the folder you chose, and each computer's ID, display name, system, processor, graphics card, total and free memory, available tools, connected phones, up to 40 repository folders, working chat count and capabilities you added. Uses your Claude plan. When off, or if Claude can't choose, Auto goes by rules |
| **Check unused commands and scheduled tasks** | **Features that use your Claude plan** | Uses a small Claude model (at most once a day per chat for each kind of check) on your Claude plan. For commands, sends idle time, idle limit, running process IDs, command lines, run times, processor use, open ports, and output file names, change times and last lines; puts the chat to sleep if unused. For scheduled tasks, sends current time, task text, schedule, creation time, recurrence, past runs, chat start time, recent messages and timed tool errors; leaves the task running and tells you if it needs attention. When off, neither check runs and these chats stay open |
| **Choose models for Claude Code subagents** | **Agent settings and shared information** | Adds a rule to `~/.claude/CLAUDE.md` on each computer (Haiku for single lookups, Sonnet for searches, reading and summaries, default model for design, judgment and code), leaving your own rule alone. Applying this uses none of your plan |
| **Use Sonnet for Claude Code's Explore agent** | **Agent settings and shared information** | Adds `~/.claude/agents/Explore.md` on each computer unless you already have one, asking Explore to search and read without editing and disabling several editing tools. Turning it off removes the file only if Switchboard added it and you haven't changed it. Applying this uses none of your plan |
| **Share instructions between Claude Code and Codex** | **Agent settings and shared information** | Sends a Codex chat your Claude Code instructions (`CLAUDE.md`, imports, `.claude/rules`, `~/.claude/CLAUDE.md`), folder memory and available skill info; sends a Claude Code chat your Codex instructions (`AGENTS.md`, `~/.codex/AGENTS.md`) and skill info. Large files may be shortened or omitted, MCP servers aren't shared, and extra text uses more of the receiving account's plan or API credit. Nothing is copied or changed. See [Shared context](features/shared-context.md) |
| **Show other Codex chats in History** | **Agent settings and shared information** | Reads chats you started outside Switchboard in `~/.codex` and sends their text and details to your home computer and connected apps. Uses none of your plan. When off, removes those outside chats from History while keeping chats started through Switchboard's Codex accounts. See [History](features/history.md#codex-chats) |

Turning a setup change off removes only what Switchboard added. Where long chats are compacted is also a change
to each computer's Claude Code settings. See [Context window](#context-window).

See [Privacy and security](privacy.md).

## Computers

The section lists every computer Switchboard watches, in board order. You can rename, reorder and remove
computers here, and **Add a computer**. See [Add your computers](machines.md). Open a computer for its own
page.

| Group | Setting | Default | What it does |
|---|---|---|---|
| **About this computer** | **Kind** | Detect | Sends the override to home. Choose Laptop, Desktop, Mini or Server to change the displayed kind. This does not make it the home computer |
| **About this computer** | **Keep awake when plugged in** | Off | Sends the choice to home. Home renews a request to the helper while chats work or the server runs here. Uses more energy and stops on battery |
| **Remote commands** | **Allow remote commands** | Off | Allows other chats to send a command and possibly a project snapshot here. Output and requested files can go back to the chat. Enable only on computers where you trust those commands |
| **Sleep handover** | **Carry on when this computer sleeps** | Off | Sends a project snapshot, title, progress and a summary when available to home between replies. Another computer can receive that copy. Automatic starts also require a separate per-chat permission, off by default |
| **About this computer** | **Rename** | The name it was added with | Changes the name shown on the board. Its **ID** never changes |
| **Agents** | **Install**, **Update**, **Sign in** | | Installs, updates or signs in to Claude Code, Codex, Antigravity, OpenCode and GitHub Copilot CLI where supported on that computer, in a terminal tab. Install and Update show the command first, and ask when chats are running there. On Windows, you can sign in from a terminal with `codex login`. If Switchboard asks for an update when you start a Codex chat, [update the helper on that PC](updates.md#update-the-helper-on-a-computer). When its install fails, the last line in the tab says why |
| **Agents** | **Install & sign in** | | Opens the window that installs an agent on the computers you pick and signs in to it on each, all from this one |
| **Agents** | **Antigravity chats** | Off | Allows Antigravity chats on all supported computers. A Windows computer has to be linked through the connection service, because SSH can't use its sign-in. When you turn it off, Antigravity chats stay in the list but take no new messages. Running chats finish their current replies, new permission requests are denied, and messages already waiting are still sent |
| **Agents** | **OpenCode chats** | Off | The same for [OpenCode](https://opencode.ai), on macOS and Linux. It needs OpenCode 2.6.7 or newer. It has free models, so it works without a sign-in. **Add a provider** opens OpenCode's own sign-in in a terminal tab. A folder with OpenCode settings of its own can start programs, so you're asked before the first chat there and again when those settings change. A rule of your own such as `git *` allows simple chained commands (such as `git status && git diff` or `git log 2>&1`) when every part matches; lines with file redirects, subshells, or command substitution still end the chat |
| **Agents** | **GitHub Copilot chats** | Off | The same for [GitHub Copilot CLI](https://github.com/github/copilot-cli), on macOS and Linux. It needs version 1.0.129 or newer, and a GitHub sign-in or [a model of your own](https://docs.github.com/en/copilot/how-tos/copilot-cli/customize-copilot/use-byok-models). Tested with a local model only; GitHub sign-in hasn't been tested yet. **Sign in** opens Copilot's own sign-in in a terminal tab. A folder with Copilot settings of its own is asked about, as with OpenCode. A chat doesn't start where you told Copilot earlier that it needn't ask, and it says which file to change. Copilot's own commands, such as `/allow-all`, aren't sent |
| **Agents** | **Answer Claude Code questions** / **Answer Antigravity's questions** / **Answer OpenCode's questions** / **Answer GitHub Copilot's questions** | Off | Lets you answer that agent's questions, permission requests (and plans for Claude Code) from Switchboard on this or another computer, or iPhone app 1.17 or later. Anyone with access to your Switchboard can answer. Questions and answers pass through your home computer and can let the agent continue using its account's plan or API credit. For Claude Code, requires Claude Code 2.1.358 or later and runs a small helper process on that computer while each question waits. An `answer.on` file on that computer keeps it enabled |
| **Sub-chats** | **Working sub-chats** | Same as in Chats | How many sub-chats may work on that computer at once |
| **Sub-chats** | **Never ask me before using** Claude Code, Codex, Antigravity, OpenCode, GitHub Copilot, Silk Compute | On | One switch for each provider. The server shares this provider choice with helpers. When on, sub-chats can run commands and change files without asking you. See [what it covers](features/chats-sent-by-claude.md#never-ask-me-before-using-this-provider) |
| **Start folder** | **Choose**, **Type a path** | Not picked, so chats start in the home folder | Sets where new chats and Files start on that computer. Other allowed folders are still available when you choose them |
| **Other folders** | **Allow home folder access** | On | Lets chats and Files use allowed folders in that computer's home folder; private folders remain blocked. Claude Code can still ask before working in a new folder |
| **Capabilities** | **Let Auto send work here** | | Lets Auto count this computer in, using enabled tools, available memory, repositories, chat activity and capabilities you add |
| **Capabilities** | **Other capabilities** | Empty | Anything detection missed, in your own words. Auto uses these descriptions when choosing a computer |
| **MCP servers** | **Add to Library** | | Reads Claude Code's personal, project and plugin settings (names, commands, filtered arguments and addresses, environment variable and header names; saved key values stay on this computer) and imports a server into the Library (which can copy related program code) |
| | **Remove this computer** | | Removes the computer from the board. Its chats and files stay on it, and you can add it again later. Separate from revoking a paired device's key under Devices |

For the start folder and other allowed folders, see [Places and folders](concepts/places-and-folders.md).

## Connections

For device keys, the initial route comes from pairing or the existing setup. Without a relay address the connection is direct. Changing it here affects this computer only. Address connections stay as they were.

| Choice | What travels where |
|---|---|
| **Use Tailscale** | Use the devices’ Tailscale addresses. Tailscale must already work. It can relay the traffic itself |
| **Use the same network** | Connect to home directly over a reachable network without a Switchboard relay |
| **Use Switchboard relay** | When available, use the configured relay for encrypted traffic. The relay sees connections and traffic sizes |
| **Use this relay** | Save the HTTPS relay address you enter and use that server for encrypted traffic |

Home can include its relay address in pairing information. Check each device after changing it. A phone can choose its own path without changing home. See [Connections](features/connections.md).

## Devices

The section shows on the home computer, and on any computer that is paired with one. Use it to turn device
keys on, pair a computer or a phone, and remove one. A device key is the key pair that identifies one device to
your home computer. See [Device keys and pairing](concepts/device-keys-and-pairing.md).

| Control | What it does |
|---|---|
| **Add a device** | Makes a pairing link, a QR code and (when a relay is configured) a short code for one device. They work once, for ten minutes |
| **Copy code**, **Copy link** | Copies what you carry to the other device |
| **Pair this computer** | On a computer that connects by address, requests a pairing invitation from the home computer and pairs using its link (or code as fallback), with nothing to type |
| **Rename** | Sends the new phone name to home for the paired device list. Its key stays the same |
| **Paired devices** | Every device the home computer accepts, with connection or recent activity status. **Remove** revokes the device's key (stopping a phone's notifications too); closing the network port also stops browser access from other devices |
| **While the home computer is away** | On a paired computer: its saved copy of the list (valid for up to seven days), with **Block** and **Unblock** for this computer while that list is current |

See [Pair a computer](features/pair-a-computer.md#pair-from-the-desktop-app) and
[When the home computer is away](features/when-home-is-away.md).

## Server

The section shows the home computer's version, whether each of its parts is running, free disk space and
logs.

| Control | What it does |
|---|---|
| **Check now** | Looks for a newer version of the home computer's software |
| **Update server** | Installs it, when one is ready |
| **Start at sign-in** | Off on a new Windows install unless you choose it during setup. Updates keep your choice. Sends your choice to the home server, which changes the scheduled sign-in triggers. Turning it off leaves the server running now. An unknown state means the tasks could not be checked |
| **Restart the server** | Restarts Switchboard on the home computer. Asks you to click again |
| **Show logs** | Shows what the home computer has been doing |
| **Copy server details** | Copies server details for a bug report (server address, computer name, system, versions, how the server runs, service status and available update info) |
| **Server addresses** | This computer only. The addresses this app tries when it looks for your home computer (last working address first). Remote access requires an address this computer can reach. You can add one and remove any |

See [Updates](updates.md) and [Install Switchboard](install.md).

## Updates

On supported Mac and Linux installations, **Remove Switchboard from this computer** shows what will move to the Trash. Nothing moves until you confirm. This is local. The helper, server and personal data stay. For a Debian package use [apt](features/computer-setup.md#install-the-desktop-app-on-debian-or-ubuntu) for updates and removal.

| Control | What it does |
|---|---|
| **Check now** | Looks for a new version of the app now. The app also checks shortly after opening, normally once a day after a successful check, and retries sooner after failures |
| **Check for this version again** | Clears the skip on a version that was rolled back because it didn't start, so Switchboard can offer it again |
| **Keep model notes up to date** | Lets the home computer check for newer [model notes](#model-notes) (normally once a day, retrying after an hour if no answer arrives). On unless you turn it off |

The daily check offers a new version. It only installs after you choose **Restart to update** or **Install on quit**. Updates keep your setup choices. A build that can't update
itself says so here. See [Updates](updates.md).

## Model notes {#model-notes}

The notes on what each model is good and bad at come with the home computer's software. Normally once a day (retrying after an hour if no answer arrives), the home computer also checks for newer ones and fetches one public file from GitHub:

`https://raw.githubusercontent.com/nicglazkov/switchboard/model-notes/v1/model_notes.json`

The request identifies Switchboard and GitHub can see the connection's IP address, as with any web request, but it sends no chat text, computer names or model selections. A file that is damaged, too big or older than the last one is ignored.

To turn the daily look off, open **Settings**, then **Updates**, and switch off **Keep model notes up to date**. The notes
the home computer has stay. The switch isn't there while the home computer runs a version that doesn't know it.

## About

**About** opens a window of its own with the version and build, **Copy version info**, **What's new**, **Show
log**, **Copy diagnostics and logs** (including up to 200 scrubbed log lines) and **Open source licenses**.


## iPhone settings

| Choice | Default and effect |
|---|---|
| Color themes | Forest by default. Seven Original themes and sixteen New themes. Adding choices leaves the selected colors alone. The color choice stays on the phone. Light, Dark and System sync with home |
| Chat icons | Shown. Hiding them is local. Changing a chat’s icon sends the new icon to home |
| Open new chats | On. Opens a chat after it starts. This preference stays on the phone |
| Skip actions that need approval | Off for Claude Code and Codex. Sends the selected agent’s approval mode with new chats started here. The agent skips actions that would need approval |
| Speak progress | On in the voice panel. Reads progress aloud on this phone. It does not turn on alerts |
| Projects and Connections | Project grouping decisions go to home. The connection choice stays with this phone’s pairing |
