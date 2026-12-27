---
description: Run OpenAI's Codex CLI from Switchboard on a Mac or Linux computer, on one or more Codex accounts, next to your Claude Code chats.
---

# Codex

<p class="sb-meta">Last validated: Dec 18, 2026</p>

Switchboard can run Codex CLI chats on a Mac or Linux computer. They show on the board with your Claude Code
chats and open in the same terminal. Codex gets its own accounts in Switchboard. Every one has its own sign-in,
limits and budget.

## What you need

- Codex CLI, installed the normal way: `npm i -g @openai/codex`. Switchboard finds it on your PATH, in Homebrew's
  folder, or under a Node version manager (nvm, fnm, mise, asdf, nodenv, n, Volta), and runs it with the Node
  it was installed with. If you installed it under nvm, your system Node can be older and that's fine.
- On Windows, Settings, Computers can install and update Codex with OpenAI's own installer. It's for a terminal
  there: Switchboard can't start Codex chats on Windows yet, so you sign in there too, with `codex login`.
- tmux (`brew install tmux` on a Mac). Codex has no background mode of its own, so Switchboard keeps each chat
  in a tmux session on its own socket. Your own tmux sessions are never touched.

## The Default account

If you already use Codex on a computer and it's signed in there, you have nothing to set up. Switchboard asks that Codex
whether it's signed in, and lists it as the computer's **Default** Codex account. It's the Codex in your own `~/.codex`,
so its chats use your own settings. Only `~/.codex` counts. If you set `CODEX_HOME` to another folder yourself, Switchboard
doesn't look there.

Switchboard doesn't write its settings into that folder. What it needs, such as its hooks and the trust for the folder a
chat starts in, goes along with each chat it starts. Codex itself saves its chats there, as always. Chats you started
outside Switchboard stay out of the lists unless you turn on [Show chats from your own Codex](history.md#codex-chats).

Removing the Default account only takes it off Switchboard's list. The folder and its sign-in stay. Switchboard doesn't
sign it out or put an API key on it either: use `codex logout` in a terminal, or add another account for a key.

## When a computer can't start one

With Codex picked, New chat lists every computer. Pick one that can't start a Codex chat and it says why: it's
offline, it runs Windows, Codex isn't installed, or it isn't signed in there. **Install** or **Sign in** opens the steps
for that computer. When Switchboard there is too old to say, New chat says it can't tell. This is in the desktop app.

## Add another Codex account

On the computer, run:

```
python3 ~/.claude/switchboard/sb.py account add Personal --codex
```

That makes a folder for the account, `~/.codex-personal`, and Codex uses it as its `CODEX_HOME`. Then sign
in with Codex's own login:

```
CODEX_HOME=~/.codex-personal codex login
```

Signing in to Codex in your own terminal signs in the Default account only, since every account you add has its own
folder. In the apps, Sign in on the account opens Codex's login for that folder. A chat on an account that
isn't signed in doesn't start, and the apps say to sign it in first.

To use an API key instead, add the account with `--api-key` and save the key:

```
python3 ~/.claude/switchboard/sb.py account add Work --codex --api-key
python3 ~/.claude/switchboard/sb.py account key work
```

The key goes into the computer's keychain and nowhere else. Switchboard hands it to Codex as
`OPENAI_API_KEY` when a chat on that account starts. On Linux the key is in the Secret Service, so the
computer needs a desktop sign-in and `secret-tool`.

Switchboard never reads your sign-in. The config of an account you add keeps it in a file inside the account folder, so two
accounts never share one, and Switchboard doesn't open that file. To see whether an account is signed in it runs
`codex login status` and keeps only yes or no and the kind of sign-in.

## Which account a chat uses

- The account the start names, when it names one.
- Otherwise the Codex account the folder is tied to.
- Otherwise the only Codex account you added on that computer, or the Default one if you added none. With more than one
  added, you pick.

A Codex chat is never moved to another account because of its limits.

## Start options

A new Codex chat can set the model, reasoning effort, approvals (asks first, never asks, or Codex reviews its own
requests), the sandbox, bypass (no approvals and no sandbox), web search, Claude in Chrome, a Codex profile, extra
folders and a new Git worktree.

## Claude in Chrome

Turn on **Claude in Chrome** in the New sheet and the Codex chat gets the same browser tools a Claude chat gets:
it can open tabs, read pages, click, type and fill forms in your own Chrome, with your sign-ins. Switchboard runs
Claude Code's browser tools server for that chat (`claude --claude-in-chrome-mcp`) and hands it to Codex as an MCP
server for that run only. Nothing is added to the account's `config.toml`.

It needs what a Claude chat needs: Claude Code on that computer, and the Claude extension in Chrome, signed in to
the same Claude account as Claude Code. The extension's own site permissions apply as they do for Claude. Codex
asks before a browser action the way it asks before any tool, unless approvals are off for the chat.

The models and reasoning efforts come from the account's own Codex (`model/list`), asked about once an hour and
whenever you refresh the account, so a model OpenAI adds shows up without a Switchboard update. Each model offers
only the efforts Codex lists for it.

The first time a chat starts in a folder, Switchboard trusts that folder in the account's Codex config, the same
as answering yes on Codex's "Trust this folder" screen. On the Default account the trust counts for that chat only. A folder outside your Claude folder asks you first.

## Warm and cold

Codex keeps a chat's cache for 30 minutes after its last request, on GPT-5.6 and newer. The chat shows as warm with
the time left, then cold with how much the next message re-reads. For older models Switchboard shows nothing, because
OpenAI doesn't give a fixed time for those.

## Limits and budget

Codex says how much of the plan is used, and Switchboard shows it for each account: the week, and the 5-hour
window when the plan has one. Some plans have no 5-hour window, and then the apps say so. Each Codex account has
its own daily budget and hard limit. Over the hard limit, a new message in a Codex chat is held and the
account's busy chats are stopped. A stopped chat can be resumed.

## Stop and resume

Stop ends Codex in that chat, and says so only once Codex has really ended. Hiding a chat stops it first. If
Switchboard can't confirm that it stopped, the chat stays on the board and you're told. A hidden
chat comes back when you use it again.

A stopped chat stays on the board and resumes with `codex resume`, in the same folder and with the same options. Codex
chats aren't stopped on their own when idle, even once their cache is cold. Leaving the terminal leaves the chat
running.

Typing `/new` in a chat starts a second one in the same terminal. Both stay on the board, and the first shows as
stopped and can be resumed.

A chat you started in your own terminal shows as stopped once Codex isn't running there any more, also after a
restart or a crash, and you can resume it from Switchboard. If you open a chat that ran in Switchboard in your own
terminal, it shows as running there, and Switchboard won't resume it until you close it. When tmux doesn't answer, the list keeps what it last
knew, and starting, stopping and removing an account wait until it does.

## Limitations

- macOS and Linux only for now.
- Start fresh, handoff, compact and Continue on another computer are for Claude Code chats.
- Of Switchboard's tools, a Codex chat has the ones to [start other chats](chats-sent-by-claude.md#chats-a-chat-starts-next-to-it).
  The others, such as run_on and continue_on, are for Claude Code. Chats you start in your own terminal have none.
- Claude in Chrome uses the Chrome on the chat's own computer. Picking another computer's Chrome is for Claude
  chats.
- Codex reads `AGENTS.md`, not `CLAUDE.md`. To give Codex chats your Claude instructions, memory and skills, turn on
  [Shared context](shared-context.md).
- A chat with no message yet shows as "New Codex chat". You can open, rename and stop it, and changing its settings
  or copying it works after the first message.
- If a chat's title ends in **(status not followed)**, Switchboard can't tell which program is the chat's Codex. The
  chat works, and you can open and stop it, but the board doesn't show when it's working or needs you. This happens
  when `codex` is a script of your own that stays running. End the script with `exec` and the real command, then start
  the chat again. The first message can also clear it.
