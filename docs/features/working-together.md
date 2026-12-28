# Projects across computers

## Find the same project

Choose **Projects** on the desktop board or in **Chats** on iPhone. On desktop, leave the harbor first. The grouping switch appears when there is more than one computer. Chats with the same project ID appear together even if the folders have different names. **Only on** means the server knows of just one copy. Chats without a match stay visible.

In **Settings > Projects**, review the folders the server grouped. Join related folders, keep a suggested pair separate, split off one folder or undo the last join. This changes the list. It does not compare, copy or merge your work.

## Prepare a copy

On desktop choose **Prepare** on the project. Check which computer and folder the app selected. On iPhone choose **Prepare**, find the copy you want and tap **Review commands**. The helper reads setup files such as lockfiles and checks for tools, accounts and required keys. Missing keys are listed by name.

Read the folder and every command. Package installers can download dependencies and run project scripts. Only approve projects you trust. Choose **Approve and run** on desktop or **Run commands** on iPhone. Closing the preview without approving runs nothing.

The approval includes the exact arguments and a fingerprint of the setup files. If those files change, review a fresh plan. The server remembers a successful setup for that folder and computer. Check for missing items even after commands finish.

## Carry on when a computer sleeps

Turn on **Carry on when this computer sleeps** in desktop **Settings > Computers** for the original computer. The helper can now save a copy between replies. This needs a working home computer and helpers that support project snapshots.

When the original goes offline, look for **Carry on on** followed by a computer name. On iPhone open **Carry on elsewhere** in Chats or the conversation. Check the saved time. Work done after that point may exist only on the sleeping computer.

The destination opens a separate working copy and starts a chat. The original stays in place. If you see **Both copies kept**, compare the changes before choosing. Switchboard pauses pushing and deploying through its own controls. It cannot stop you from running Git yourself.

- Choose one computer to let that copy push or deploy. Files on both computers stay on disk.
- On desktop **Keep both** gives that permission to the new copy. On iPhone leave **Keep both chats** on and pick which computer may push.

Automatic continuation also requires that the chat was marked safe to repeat. This is a separate server permission. The desktop and iPhone controls described here let you start a copy by hand. The server waits at least three minutes after losing contact and tries once per saved copy. For a linked computer, the hub must also have recently reported it offline. Losing contact with the hub alone won't start another copy. Turning on checkpoints alone does not mark chats safe.

## Read notes from other copies

Open chat details on desktop and look for **Notes on other computers**. Refresh to ask the other helpers for notes they have for this project. The server returns the notes to the app for reading. This does not write them into the current agent’s memory.

If two notes disagree, compare them side by side. Choose **Keep this** on desktop or **Keep this version** on iPhone. Switchboard saves that version for the project and forgets the other copy here. Both original files stay as they were.

## Run one command elsewhere

For a build or test, turn on **Allow remote commands** on the destination in **Settings > Computers**. Ask a chat with the `run_cmd` tool to run a specific command there. Specify the destination project folder if names could be confused. This uses the other computer without moving the conversation.

With a source chat, Switchboard sends a snapshot through the home computer. It can include uncommitted changes. Files recognized as secrets are excluded. Ignored files normally stay behind. Without a source snapshot the command can run in the destination folder itself.

A separate working copy does not confine what a command can do. The command runs with the destination user's access and must pass that computer's rules. Output and requested result files can return to the chat. Avoid printing credentials. If the connection drops, ask the chat to check with the same run ID before starting another command.

## Share instruction files

Opening or refreshing **Settings > Shared files** on desktop asks online computers for eligible file contents. The home computer receives that text even for **Only here** files. That choice prevents copying to other computers. Choose **Shared** for a file, select the source copy and preview the differences. Review each destination before choosing **Apply**. **Undo** uses the saved backup. **Only here** is the default and stops sharing that file. It leaves previous copies in place.

Eligible files include Claude Code's personal `CLAUDE.md`, rules and saved agents, Codex's `AGENTS.md` and Gemini's `GEMINI.md`. Hooks, sign-ins and permission settings are outside this list. The helper refuses files that look like they contain secrets. Keep private information out of these files. Instructions can change how future chats behave.
