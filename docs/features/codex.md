---
description: Run OpenAI's Codex CLI from Switchboard on a Mac, Windows or Linux computer, on one or more Codex accounts, next to your Claude Code chats.
---

# Codex

Switchboard can run Codex CLI chats on a Mac, Windows or Linux computer. They show on the board with your Claude Code
chats and open in the same terminal. Codex gets its own accounts in Switchboard. Every one has its own sign-in,
limits and budget.

## What you need

- On a Mac or Linux computer, install Codex CLI with `npm i -g @openai/codex`. Switchboard finds it on your PATH, in Homebrew's
  folder, or under a Node version manager (nvm, fnm, mise, asdf, nodenv, n, Volta), and runs it with the Node
  it was installed with. If you installed it under nvm, your system Node can be older and that's fine.
- On Windows, use Windows 10 version 1809 or later. Install the native `codex.exe` in Settings, Computers.
  If you already have an npm command ending in `.cmd`, put the native program first on PATH. Sign in with
  `codex login` in PowerShell or use the sign-in steps in Switchboard.
- On a Mac or Linux computer, install tmux (`brew install tmux` on a Mac). Switchboard keeps each chat in
  a tmux session on its own socket. Your own tmux sessions are never touched.

### On Windows

Update Switchboard on the computer that will run Codex. Older helpers could install it but could not host a chat.
Choose that computer and a Codex account in New chat. Open the chat's terminal to see prompts and type answers.

Each chat runs in its own Windows pseudoconsole. Closing the app or restarting the helper leaves it running.
Opening the terminal again replays recent output from memory and resizes the terminal to fit.
Stop ends the chat and the processes in its Windows job. Other chats and separate terminals stay open.
Resume uses the saved Codex chat ID. Send a first message before stopping if you want to resume later.
Signing out of Windows or restarting Windows ends the running processes.

If Switchboard cannot verify the terminal, check the computer and try again. It leaves the chat alone.
It also skips automatic idle stops on Windows because it cannot tell whether you have unsent text.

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
offline, the helper needs an update, Codex isn't installed, or it isn't signed in there. **Install** or **Sign in** opens the steps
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

## Changing approvals

After the first message, open the desktop inspector or tap **Change approvals** in chat details on iPhone. Choose **Ask first**, **Skip actions needing approval** or **Codex reviews (workspace only)**. Switchboard waits until Codex is idle, then restarts the same chat. The last choice requires a compatible workspace sandbox.

Answer any current question in Terminal first. If you started the chat with bypass, start a new chat to choose approvals. For a chat running in your own terminal, use `/permissions` there.

## Claude in Chrome

Turn on **Claude in Chrome** to request Claude Code's browser tools for this Codex run. Switchboard uses
`claude --claude-in-chrome-mcp` on the chat computer and leaves the account's `config.toml` alone. If Claude Code
is missing or blocked by the OS, Switchboard warns you when Codex starts without the requested bridge.

Open Chrome on that computer, enable the Claude extension and sign it in to the same Claude account as Claude Code.
Check the profile and site grants before giving the chat a task. A running connector cannot confirm sign-in.
Keep approvals on.
Whether Codex asks at the same points as Claude and whether the bridge consumes Claude plan usage remain unknown.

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

A stopped chat stays on the board and resumes with `codex resume`, in the same folder and with the same options. Leaving the terminal keeps the chat running. If you turned on **Stop idle chats**, Switchboard checks that a managed chat is idle before stopping it.

Typing `/new` in a chat starts a second one in the same terminal. Both stay on the board, and the first shows as
stopped and can be resumed.

A chat you started in your own terminal shows as stopped once Codex isn't running there any more, also after a
restart or a crash, and you can resume it from Switchboard. If you open a chat that ran in Switchboard in your own
terminal, it shows as running there, and Switchboard won't resume it until you close it. When the terminal host doesn't answer, the list keeps what it last
knew, and starting, stopping and removing an account wait until it does.

## Switchboard tools

A chat you open through Switchboard gets a private connection to Switchboard for that run.
Your own Codex settings stay as they were. If Codex can't load the tools, the chat still opens.
Look in Chat details for a warning. Update Codex, then stop and resume the chat to try again.
A chat you open yourself in a terminal doesn't get the connection.

- `machines` lists computers and accounts. `usage` checks this chat's account.
- `start_chat` and `run_on` start [sub-chats](chats-sent-by-claude.md#chats-a-chat-starts-next-to-it).
  The same approval settings apply to both. For Codex, Auto uses rules to pick an online
  computer with the selected account. Choose a computer yourself to work in a specific folder.
- `tell_chat` sends more work. A sub-chat can report back with `tell_parent`.
  Use `tasks`, `check` and `stop_task` to follow the work or stop it.
- `run_cmd` runs [one command elsewhere](working-together.md#run-one-command-elsewhere) if the destination allows it.
- `user_todo` can add a private reminder to [For you](for-you.md). Codex cannot read that list. `library` shows shared tools.
  Codex can't load a Claude Code plugin through Claude's plugin loader.
- `continue_on` moves the chat after this reply. Choose a summary or the whole chat.
  To change agents on the same computer, open Model and review the handoff first.

## Changing models

Choose Model on the board or the model name in the chat. The computer lists models and
effort levels for your account. Choosing a different model restarts Codex with the same history.
Switchboard waits for the reply unless you choose to stop it. The chat shows model changes
as Codex records new turns. If your account no longer lists the model, refresh the list and choose again.
If the new chat cannot sign in after a switch, choose **Open original chat**. Check the last message before sending it again.

## Limitations

- The terminal runs on macOS, Linux and supported Windows computers. Switchboard can attach only to terminals it started.
  A paired device that only asks for Claude's own sessions won't see the separate Codex list.
- **Start fresh** and **Compact** use a summary to start another chat. Resume the existing chat to keep the same transcript.
- Switchboard can't restore a model after exactly one message typed directly in the terminal.
- Plan usage and hard limits are available. Codex doesn't report a price for each chat or
  a guaranteed cache lifetime, so Switchboard can't give a spending total or protect a warm cache.
- Switchboard's computer control uses Claude Code's permission system. A Codex tool can't enable it.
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
