---
description: Run Claude Code on more than one account on the same computer, such as a Personal plan and a Work plan, each with its own limits, budget and chats.
---

# Accounts

<p class="sb-meta">Last validated: Dec 27, 2026</p>

A computer can run Claude Code on more than one account, such as Personal and Work. Each account has its own
Claude folder, its own sign-in, its own chats and its own plan limits. Switchboard keeps them apart: a chat
started on Work stays on Work, and Work's hard limit stops only Work's chats.

Add, sign in and remove accounts in the Accounts window on the Mac, or with the helper on each computer, as
shown below.

## In the apps

### Check usage on Android

Open **Usage** and look under **Accounts**. The list shows where you’re signed in and any limits and reset times the provider reports. If no usage is available, the amount left is unknown. To add an account or sign in, open **Accounts** on desktop.

### The usage chip

The chip at the top right of the Mac app names the account the chat in front runs on, such as Personal Max,
then its limit meters. The tick on a weekly meter marks an even pace for the week. Other accounts that are
running chats, close to a limit (80% or higher), or at a limit show after a thin line. Each one shows as its
mark in the account's color, or with a dot in it, and a number. The chip turns amber when any account is close
to a limit and red when any account is at a limit. With only the default account, the chip shows that account
and nothing more.

When an account is at a limit, the chip says when it's back, such as "Limit, back Fri 2:00 PM". It also says
"Signed out" or names the problem when an account can't run chats.

A chat on an account that isn't in the list, such as one removed since, shows that account's name and "Not in
Accounts".

Click the chip for the usage panel. It lists every account of every agent (Claude Code, Codex, Silk Compute,
Google Antigravity, OpenCode and GitHub Copilot), the one in front first and tagged "This chat". Each row
shows the account's limits as meters, when they reset, how old the numbers are when they are old, and how many
chats run on it. Antigravity keeps its Gemini Models and Claude and GPT models limits apart, with one row per
computer. OpenCode and GitHub Copilot say in one line that they don't report usage. An installed agent that is
signed out says so and has a Sign in button. At the bottom, Add account opens the add-account flow and Open
Accounts opens the Accounts window.

On iPhone the chip is in the chat header and the inbox, and opens the same list as a sheet.

### The Accounts window

Open it from the usage panel, the Switchboard menu or the command palette. On iPhone it's under Settings.

Accounts are grouped by agent. Each row has the account's color on its left edge, its state, its main limit and
5-hour meters, when they reset, how many chats run on it and its share this week. An account that can't show
limits says why and has one button to fix it: Sign in, Replace key or Get it.

Click a row for its details: limits, use by day, today's use against the daily budget, the hard limit, chats
running now, tied folders and the computers it's on. A folder is tied on one computer: Tie a folder ties it on the
first computer the account is on that's online, and untying it changes only the computer it's tied on. Sign out runs Claude Code's own sign-out in a terminal
tab. Remove asks first, and can delete the account's folder too.

### Add an account

1. Click Add account and pick the agent: Claude Code, Codex CLI, Google Antigravity, OpenCode, GitHub Copilot or Silk
   Compute. Antigravity, OpenCode and GitHub Copilot have one sign-in for each computer and no accounts to name, so Next
   goes on in [Install & sign in](#install-and-sign-in-on-your-computers).
2. Name the account and pick one of eight colors. "Default" is taken by the default account. With more than one computer, pick the one it goes on. A Codex
   account needs a computer that runs Codex chats. If a Windows PC needs an update, update Switchboard there. A computer that can't take the account is
   listed with the reason. If the agent isn't on the computer you picked, the window shows the command that installs it and an
   Install button. A name can be used once on each computer, so the same
   account goes on a second computer by the same name.
3. Click Add and sign in. The agent's own sign-in opens in a terminal tab. Finish it there and the window shows
   the account signed in.

A Codex account signs in with ChatGPT, with a device code (for a computer that isn't in front of you), or with an
API key. For a key, paste it in the last step. The home computer forwards it to the selected computer.
Each destination stores the key in its own keychain. Check the list of destinations before confirming
**Replace key** on the account row. If a computer was offline, run **Replace key** again after it reconnects.

A Silk Compute account is Claude Code on Silk's models, paid from its credit. It has no sign-in: name it, then
paste its API key. Its row shows the balance and what is left of its plan in place of the limit meters. With no
plan limits there is no budget for it either. New chat lists its models when you pick it.

If the sign-in doesn't finish within five minutes, the window says so and offers Try again. If the connection
drops first, the tab says so and its Try again starts over. Closing the tab ends the sign-in. The account stays
added either way.

The list also has a row for each computer with Antigravity, OpenCode or GitHub Copilot on it, while that agent's chats
are turned on in Settings. The row says how its sign-in stands there. Signed-in Antigravity rows (with agy 1.5.22 or
newer) show the same Gemini Models and Claude and GPT models limit meters, reset times and age as the usage panel;
OpenCode and GitHub Copilot note that they don't report usage.

### Install and sign in on your computers

Click **Install & sign in** in the Accounts window, or under Agents in Settings, Computers. It works with one computer
too.

1. Pick Claude Code, Codex, Antigravity, OpenCode or GitHub Copilot and tick the computers. Each one says what it has now. The commands that will
   run show before you start.
2. The installers run on all of them at the same time. One that fails leaves the others alone and can be tried again.
   Antigravity, OpenCode and GitHub Copilot have to be turned on in Settings first, and the window says so. OpenCode and
   GitHub Copilot can't be set up on Windows.
3. You sign in on one computer after the other. The maker's page opens in the browser in front of you. Claude and
   Google give you a code to paste. For Codex you type the code from the window on ChatGPT's page, and the next
   computer has its turn as soon as this one says it's signed in. OpenCode and GitHub Copilot ask in their own terminal,
   which shows in the window. OpenCode has free models, so it needs no sign-in after it's installed.
4. A list at the end shows which ones are ready. A computer that was skipped or away can be finished from there.

For Codex, turn on device codes in ChatGPT's security settings first, or ChatGPT refuses the code
([how](https://learn.chatgpt.com/docs/auth)).

Switchboard only opens a page whose address is the maker's own. When a sign-in shows anything else, you get its terminal. Links
and codes stay in the window's memory until that sign-in is over. Cancelling or closing the window ends the sign-in on the
other computer too. Antigravity can't be signed in to on a Windows computer that's connected over SSH, so link that one with the node.

### Pick an account for a new chat

With more than one account, New chat shows one button for the account and model, such as Work, Opus 5.5. It
opens a menu with the accounts on the left and the model and effort on the right. Changing the model never
changes the account.

A folder tied to an account opens on it, and the button shows a lock. Picking another account there is for that
chat only.

Picking a Codex account moves the chat to a computer that runs Codex, and hides Auto, the modes and the Claude
Code options. The menu then lists Codex's models and efforts. A Codex chat with no first message shows on the
board once you send one. Start fresh, handoff and Continue on another computer are for Claude Code chats.

## How it works

The account you already use is the **default** account. It uses Claude Code as it is set up today, in
`~/.claude`, and nothing about it changes when you add another one.

Each other account gets its own Claude folder, `~/.claude-<id>` unless you pick another. Claude Code keeps that
account's sign-in, settings, chats and background service there. Switchboard adds its hooks, status line and
tools to the folder, the same as it does for `~/.claude`.

Switchboard never reads your sign-in. It doesn't open, copy or send Claude Code's credentials or keychain items.
To see whether an account is signed in, it runs `claude auth status` and keeps only yes or no and the kind of
sign-in.

It asks again right before a new chat starts. If the account is signed out, the chat doesn't start and the app says
to sign in first. When you switch a chat to another agent, the old chat is only stopped if the new account says it
is signed in. If that can't be checked, nothing changes and you can try again.

## Add an account

On the computer, run:

```
python3 ~/.claude/switchboard/sb.py account add Work
```

Then sign in to it with Claude Code's own login:

```
CLAUDE_CONFIG_DIR=~/.claude-work claude auth login
```

To use an API key instead of a plan, add the account with `--api-key`, then save the key:

```
python3 ~/.claude/switchboard/sb.py account add Work --api-key
python3 ~/.claude/switchboard/sb.py account key work
```

The key goes into the computer's keychain and nowhere else. Switchboard passes it to Claude Code when a chat on
that account starts. Replace key works for the next chat that starts.

That's the macOS Keychain on a Mac, Credential Manager on Windows and the Secret Service on Linux. A Linux computer
without the Secret Service (gnome-keyring and `secret-tool`), or a session with no desktop sign-in, can't keep an API
key, and Switchboard says so instead of saving it anywhere else.

## Tie a folder to an account

A new chat in a tied folder, or in any folder inside it, starts on that account:

```
python3 ~/.claude/switchboard/sb.py account tie work ~/work
```

A start that names an account uses that one, even in a tied folder.

## Which account a chat uses

- The account the start names, when it names one.
- Otherwise the account the folder is tied to.
- Otherwise the default account.

Switchboard never changes a chat's account because an account is near or over its limits. When a chat asks
another computer to run a task, or moves to another computer, it stays on its own account, the default one
included, even in a folder there that's tied to another account. That computer needs the same account, added with
the same name.

If an account is removed while a chat on it is waiting to start, the start fails with "That account isn't on this
computer any more." It never starts on another account instead.

After you sign in or save a key, the account's limits are read again at the next refresh of the list, so an
earlier "signed out" or "no key" message clears within a few minutes.

## Limits and budget

Each account has its own 5-hour session, week, daily budget and hard limit. An account with the same id on
several computers counts as one account, the way the default account always has.

## Remove an account

```
python3 ~/.claude/switchboard/sb.py account remove work
```

Stop the account's background chats first. Removing takes Switchboard out of the account's folder and off the
list, and the folder stays with its chats. Add `--delete` to delete the folder as well.

Adding a plan or API key account again with the same name reuses that folder. If the account was on Silk Compute
or another API, its API address, models and key helper come out of the folder's `settings.json`, so the new
account talks to Anthropic.

## Limitations

- Each computer's accounts are added on that computer.
- Codex CLI accounts work the same way with `--codex`. See [Codex](codex.md).
- A Claude Code account can use Silk Compute's API with `--silk`. See [Silk Compute](silk.md).
