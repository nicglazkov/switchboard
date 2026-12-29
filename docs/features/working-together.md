# Projects across computers

## Find the same project

Desktop and iPhone start with **Projects** by default. On desktop, choose **Computers** to group chats by computer. On iPhone, choose **All chats** to leave the project list. On desktop, leave the harbor first. The grouping switch appears when there is more than one computer. Chats with the same project ID appear together even if the folders have different names. **Only on** means the server knows of just one copy. Chats without a match stay visible.

On Android, open **Computers > Projects** while connected to your home computer. Enter a folder and choose the computer it’s on. You can join projects, undo the last join or split off a folder. **Remove folder from list** leaves the folder on disk.

On desktop and iPhone, open **Settings > Projects**. Check which folders will change groups before joining, splitting or undoing a join. A Git worktree stays with its main folder. Grouping changes the list. Switchboard doesn’t compare, save or move the files.

- On desktop, choose **Join another project** on the project you want to keep. Find the other project and choose **Join into** followed by the name you picked. **Undo last join** appears on the project you kept when you can reverse the join.
- For two folders, choose **Make a separate project** under the folder you want to split off. For more, choose **Select to split** under each folder you want in the new project, then **Split off**. Leave at least one folder behind.
- When a Git address changes, a folder can appear in another project. Check the folder, computer and new project under the old one. Choose the button starting with **Join all of** to bring the projects together or **Keep separate** to dismiss the suggestion.
- If Switchboard couldn’t read a folder, its details may be out of date. Choose **Check computers** to try again.

## Prepare a copy

On desktop choose **Prepare** on the project. Check which computer and folder the app selected. On iPhone choose **Prepare**, find the copy you want and tap **Review commands**. The helper reads setup files such as lockfiles and checks for tools, accounts and required keys. Missing keys are listed by name. In New chat, check any warnings for the selected computer, folder and account. If a check fails, try it again before assuming everything is ready.

Read the folder and every command. Package installers can download dependencies and run scripts that change files and tools outside the folder. Only approve projects you trust. Choose **Approve and run** on desktop or **Run commands** on iPhone. Closing the preview without approving runs nothing.

The approval includes the exact arguments and a fingerprint of the setup files. If those files change, review a fresh plan. When copying a project, check the destination for missing tools after the copy. Even if commands finish, missing tools, keys or accounts can leave the folder unready.

## Carry on when a computer sleeps

Turn on **Carry on when this computer sleeps** in desktop **Settings > Computers** for the original computer. This makes saving between replies the default for that computer. On desktop or iPhone, use **Save after replies** in chat details to change it for one chat. Saving alone leaves pushes enabled. This needs a working home computer and helpers that support project snapshots.

When the original goes offline, look for **Carry on on** followed by a computer name. On iPhone open **Carry on elsewhere** in Chats or the conversation. Check the saved time. Work done after that point may exist only on the sleeping computer.

The destination opens a separate working copy and starts a chat. The original stays in place. If you see **Both copies kept**, compare the changes before choosing. After a move, Switchboard pauses pushes and deployments from both copies through its controls. On supported computers it also asks Git to pause direct pushes. The original can still push until it reconnects and the guard takes effect. Custom hooks and outside deployment tools can bypass the pause.

- Choose one computer to let that copy push or deploy. Files on both computers stay on disk.
- On desktop choose the **Keep both** button naming the computer that should push. On iPhone leave **Keep both chats** on and pick which computer may push.

Choosing a copy asks both computers to release their direct Git guards. Switchboard still restricts its own pushes to the chosen copy. To change that choice later, use **Switch pushes to** in chat details. **Release push guard** asks one computer to allow direct Git pushes without changing Switchboard’s choice.

For automatic continuation, also turn on **Safe to repeat** for the chat. Only do this if repeating work since the last save is safe. The server waits at least three minutes after losing contact and tries once per saved copy. For a linked computer, the hub must also have recently reported it offline. Losing contact with the hub alone won't start another copy. Turning on checkpoints alone does not mark chats safe.

## Read notes from other copies

Open chat details on desktop and look for **Notes on other computers**. Refresh to ask the other helpers for notes they have for this project. The server returns the notes to the app for reading. This does not write them into the current agent’s memory.

If two notes disagree, compare them side by side. Choose **Keep this** on desktop or **Keep this version** on iPhone. Switchboard saves that version for the project and forgets the other copy here. Both original files stay as they were.

## Run one command elsewhere

For a build or test, turn on **Allow remote commands** on the destination in **Settings > Computers**. Ask a chat with the `run_cmd` tool to run a specific command there. Specify the destination project folder if names could be confused. This uses the other computer without moving the conversation.

With a source chat, Switchboard sends a snapshot through the home computer. It can include uncommitted changes. Files recognized as secrets are excluded. Ignored files normally stay behind. Without a source snapshot the command can run in the destination folder itself.

A separate working copy does not confine what a command can do. The command runs with the destination user's access and must pass that computer's rules. Output and requested result files can return to the chat. Avoid printing credentials. If the connection drops, ask the chat to check with the same run ID before starting another command.

## Share instruction files

Opening or refreshing **Settings > Shared files** on desktop requests file details from online computers. Listing files doesn’t request their contents. A preview reads the selected files through the home computer. Choose **Shared** for a file, select the source copy and preview the differences. Review each destination before choosing **Apply selected changes**. **Undo** uses the saved backup. **Only here** is the default and stops sharing that file. It leaves previous copies in place.

To set up one computer on desktop or iPhone, choose **Preview shared setup** for that computer. Check the source and differences for each shared file. Choose **Apply all reviewed changes with backups**. Check the results for each file before retrying anything. Add missing keys separately.

Eligible files include Claude Code's personal `CLAUDE.md`, rules, saved agents and skill instructions, Codex's `AGENTS.md` and Gemini's `GEMINI.md`. Supported computers can also share selected Claude and Codex preferences. Hooks, sign-ins and permission settings are outside this list. The helper refuses files that look like they contain secrets. Keep private information out of these files. Instructions can change how future chats behave.
