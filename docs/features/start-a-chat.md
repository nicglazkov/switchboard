---
description: Start a Claude Code chat on any of your computers from New chat. Pick the computer or let Auto pick, then the folder, model, effort, mode, permissions and tools.
---

# Start a chat

<p class="sb-meta">Last validated: Nov 22, 2026</p>

This page shows how to start a Claude Code chat on any of your computers from **New chat** in the Switchboard
app, without sitting at that computer. You pick the computer and the folder, or let Switchboard pick the
computer, and say what the chat should work on.

The chat runs in the background on that computer. It shows up right away on the board, the app's main view of
every chat, and you can open its terminal from any device.

## How it works

Switchboard sends your choices to the helper on the computer you picked. The helper is the small program on
each computer that reports its chats to the home computer, the one of your computers that runs Switchboard
itself. It starts Claude Code there, in the folder you chose, with your first message. Nothing runs on the
device you're using.

When you pick **Auto** instead of a computer, Switchboard compares the computers that are online and picks one
for you.

<figure class="sb-fig" markdown="0">
--8<-- "docs/diagrams/start-auto.svg"
<figcaption>Figure 1. Auto reads the first message for what the task needs, then picks the computer that has
it.</figcaption>
</figure>

Auto applies these rules, in order:

1. A computer with the tool your message points to. iOS words need Xcode, Android words need the Android SDK
   (software development kit), training and GPU (graphics card) words need CUDA, and Windows words need
   Windows.
2. Among computers with the right tool, one with your iPhone or Android device connected.
3. A computer that has the repository your message names.
4. Otherwise, the computer with the most free memory.

A chat that uses Claude in Chrome goes to its Chrome computer. Only computers that share what they can do take
part in Auto. You choose which ones in **Settings**, under **Computers**. See
[Settings](../settings.md#computers).

With **Let Claude pick for Auto** turned on in Settings, Claude makes the pick from your message, the folder
and what it can choose from: each computer's name, system, processor, graphics card, memory, tools, connected phones,
repository folders, how many chats are working on it, and what you wrote that it can do. If Claude can't answer, the
rules above decide. This option uses your plan and sends all of that to Claude.

## Start a chat

Before you can start a chat, you need Switchboard set up and at least one computer online. See
[Install Switchboard](../install.md) and [Add your computers](../machines.md).

### Open New chat

Press ++n++ on the board, or ++cmd+n++ on a Mac and ++ctrl+n++ on Windows or Linux from anywhere in the app.
The command palette has **New chat** too.

### Pick the computer and the folder

Under **Computer**, pick a computer that is online, or **Auto**.

Under **Folder**, pick where Claude works. The recent folders of that computer are one click away.
**Choose…** opens that computer's folders so you can browse to any of them, and typing a name in **New
folder** makes one. With **Auto**, the folder is optional: type a repository's name and Auto finds the computer
that has it.

See [Places and folders](../concepts/places-and-folders.md).

### Pick the mode and the model

**Mode** has three choices:

| Mode | What it does |
|---|---|
| **Normal** | Your usual effort. |
| **Max effort** | The deepest reasoning on every turn. |
| **UltraCode** | Multi-agent workflows for big builds, on Opus at extra high effort. It uses your plan faster. |

**Model** is **Default** or one of the models your computers' Claude Code offers. **Default** leaves the
choice to Claude Code on that computer.

For an Antigravity chat, **Model** lists what Antigravity offers on the computer you picked, and **Effort** shows
under it when the model has levels to choose from. With **Default**, Antigravity picks. If the list can't be read,
New chat says so, and you can try again or start with the default. On a Windows computer you can't pick
Antigravity's model yet, so its default runs. An OpenCode chat has **Model** the same way, without an effort.

### Set the options

You can leave any of these options as it is:

| Option | Choices |
|---|---|
| **Browser** | **Claude in Chrome**, on or off |
| **Tools** | **Auto**, or **Pick** to choose tools from your library |
| **Permissions** | **Computer default**, **Asks first**, **Accept edits**, **Plan**, **Auto**, **Bypass**, **Never asks** |
| **Effort** | **Default**, **Low**, **Medium**, **High**, **Extra high** |
| **Folders** | Up to 8 more folders Claude may also use |
| **Other flags** | More Claude Code flags, typed as on the command line |

**Computer default** starts the chat in whatever mode that computer's own Claude Code settings say, which may
not be one that asks first. **Asks first** makes Claude ask before each change.

**Max effort** and **UltraCode** set the effort themselves, so **Effort** is locked while one is picked.

Extra folders belong to the computer they were picked on. Changing the computer clears them.

### Start the chat in a worktree

A worktree is a separate copy of a repository's files, so two chats can work on the same project without
touching each other's changes. To start the chat in one, type the flag under **Other flags**:

```text
--worktree example-fix
```

Replace `example-fix` with a name for the worktree, or leave the name out and Claude Code picks one. A worktree
is set when a chat starts and can't be changed afterwards.

### Write the first message and start

Under **First message**, say what the chat should work on. Leave it empty to start a chat that waits for you.
Leave **Open its terminal** checked to watch it start, then select **Start**.

Switchboard keeps an unsent first message as a draft for a week.

## Save a setup

A setup is a named combination of these choices. To save one, set the choices, select **Save setup**, name it
and select **Save**.

Above the form, **Defaults** clears every choice, **Last used** fills in what you started the last chat with,
and each saved setup has its own button. To remove a setup, open **Settings**, then **Chats**, and find
it under **Saved setups**.

## Start later

To [start after a plan reset](scheduled-work.md#start-one-chat-after-a-plan-reset), choose a computer and check the account’s reset time. In Quick chat on iPhone with **Auto**, you can [pick attachments first](files.md#files-on-iphone) and then choose a computer.

## Start in a folder Claude hasn't worked in

Before Claude works in a folder outside the Claude folder for the first time, Switchboard asks **Let Claude
work in** followed by the folder's name. This is the same question Claude Code asks in a terminal.

If you say yes, Claude can read and change the files in that folder and the folders inside it, and run
commands there. If you select **Not now**, the chat isn't started.

New chat warns you ahead of time. Under the folder it says **Claude hasn't worked here yet. Start asks you
first.**

## Limitations

- On desktop and iPhone, choose a computer and schedule a chat for when it comes online, a time, or a plan reset.
  On desktop, check **Scheduled work** and the board before retrying a chat that may already have started. A chat can
  already do that with a task it sends: see [Send a task to a computer that's
  off](chats-sent-by-claude.md#send-a-task-to-a-computer-thats-off).
- With an empty first message, Auto has only free memory to go by.
- **Other flags** takes the flags Switchboard knows how to pass to Claude Code, and says so when a flag isn't
  one of them.
- A computer with an older Switchboard may ignore **Asks first** and start the chat in its own default mode.

## Troubleshooting

### Auto says no computer is online

New chat says **No computer is online for Auto to pick** when none of the computers Auto may use is online. The
server answers **Auto is off: no computer shares what it can do yet** when no computer shares what it can do.
Pick a computer by name, or turn sharing on in **Settings**, under **Computers**.

### The chat didn't start

New chat stays open and says **Didn't start** with the reason from that computer. The usual causes are a
folder that no longer exists and a flag that computer's Claude Code doesn't take.
