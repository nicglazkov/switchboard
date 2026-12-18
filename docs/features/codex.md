---
description: Run OpenAI's Codex CLI from Switchboard on a Mac or Linux computer, on one or more Codex accounts, next to your Claude Code chats.
---

# Codex

<p class="sb-meta">Last validated: Dec 16, 2026</p>

Switchboard can run Codex CLI chats on a Mac or Linux computer. They show on the board with your Claude Code
chats and open in the same terminal. Codex gets its own accounts in Switchboard. Every one has its own sign-in,
limits and budget.

## What you need

- Codex CLI, installed the normal way: `npm i -g @openai/codex`.
- tmux (`brew install tmux` on a Mac). Codex has no background mode of its own, so Switchboard keeps each chat
  in a tmux session on its own socket. Your own tmux sessions are never touched.

## Add a Codex account

On the computer, run:

```
python3 ~/.claude/switchboard/sb.py account add Personal --codex
```

That makes a folder for the account, `~/.codex-personal`, and Codex uses it as its `CODEX_HOME`. Your own
`~/.codex` is never used or changed. Then sign in with Codex's own login:

```
CODEX_HOME=~/.codex-personal codex login
```

To use an API key instead, add the account with `--api-key` and save the key:

```
python3 ~/.claude/switchboard/sb.py account add Work --codex --api-key
python3 ~/.claude/switchboard/sb.py account key work
```

The key goes into the computer's keychain and nowhere else. Switchboard hands it to Codex as
`OPENAI_API_KEY` when a chat on that account starts.

Switchboard never reads your sign-in. The account's config keeps it in a file inside the account folder, so two
accounts never share one, and Switchboard doesn't open that file. To see whether an account is signed in it runs
`codex login status` and keeps only yes or no and the kind of sign-in.

## Which account a chat uses

- The account the start names, when it names one.
- Otherwise the Codex account the folder is tied to.
- Otherwise the only Codex account on that computer. With more than one, you pick.

A Codex chat is never moved to another account because of its limits.

## Start options

A new Codex chat can set the model, reasoning effort, approvals (asks first, never asks, or Codex reviews its own
requests), the sandbox, bypass (no approvals and no sandbox), web search, a Codex profile, extra folders and a
new Git worktree.

The models and reasoning efforts come from the account's own Codex (`model/list`), asked about once an hour and
whenever you refresh the account, so a model OpenAI adds shows up without a Switchboard update. Each model offers
only the efforts Codex lists for it.

The first time a chat starts in a folder, Switchboard trusts that folder in the account's Codex config, the same
as answering yes on Codex's "Trust this folder" screen. A folder outside your Claude folder asks you first.

## Limits and budget

Codex says how much of the plan is used, and Switchboard shows it for each account: the week, and the 5-hour
window when the plan has one. Some plans have no 5-hour window, and then the apps say so. Each Codex account has
its own daily budget and hard limit. Over the hard limit, a new message in a Codex chat is held and the
account's busy chats are stopped. A stopped chat can be resumed.

## Stop and resume

Stop ends Codex in that chat. The chat stays on the board and resumes with `codex resume`, in the same folder and
with the same options. Codex chats aren't stopped on their own when idle. Leaving the terminal leaves the chat
running.

## Limitations

- macOS and Linux only for now.
- Start fresh, handoff, compact and Continue on another computer are for Claude Code chats.
- Switchboard's tools (run_on, continue_on and the others) aren't added to Codex.
- A chat shows on the board once Codex has started it, which is usually after the first message.
